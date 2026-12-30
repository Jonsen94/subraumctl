//! Requires an explicitly configured disposable RabbitMQ; run it with
//! `scripts/amqp-tests.sh`. Covers what only a kept connection can get wrong:
//! reuse, reply queue removal while the connection stays open, and reconnects.

use futures_lite::StreamExt;
use lapin::{
    BasicProperties, Connection, ConnectionProperties, ExchangeKind, options::*, types::FieldTable,
};
use serde_json::{Value, json};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use subraumctl::soundboard::{Options, Request, Response, transport};

/// A TCP relay in front of the broker, to cut or refuse client connections.
#[derive(Default)]
struct Relay {
    streams: Mutex<Vec<TcpStream>>,
    accepted: AtomicUsize,
    refuse: AtomicBool,
}

impl Relay {
    fn start(upstream: String) -> (Arc<Self>, String) {
        let relay = Arc::new(Self::default());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let state = relay.clone();
        std::thread::spawn(move || {
            for client in listener.incoming() {
                let client = client.unwrap();
                if state.refuse.load(Ordering::SeqCst) {
                    continue;
                }
                state.accepted.fetch_add(1, Ordering::SeqCst);
                let broker = TcpStream::connect(&upstream).unwrap();
                for (mut from, mut to) in [
                    (client.try_clone().unwrap(), broker.try_clone().unwrap()),
                    (broker.try_clone().unwrap(), client.try_clone().unwrap()),
                ] {
                    std::thread::spawn(move || {
                        let _ = std::io::copy(&mut from, &mut to);
                        let _ = to.shutdown(Shutdown::Both);
                    });
                }
                state.streams.lock().unwrap().extend([client, broker]);
            }
        });
        (relay, address)
    }

    fn cut(&self) {
        for stream in self.streams.lock().unwrap().drain(..) {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

#[tokio::test]
#[ignore = "requires an explicitly configured disposable AMQP broker"]
async fn kept_connection_is_reused_cleaned_up_and_reestablished() {
    tokio::time::timeout(Duration::from_secs(30), async {
        let address = std::env::var("SUBRAUMCTL_TEST_AMQP_URL")
            .expect("set SUBRAUMCTL_TEST_AMQP_URL to a disposable broker");
        let connection = Connection::connect(&address, ConnectionProperties::default())
            .await
            .unwrap();
        let channel = connection.create_channel().await.unwrap();
        for name in ["cmd", "msg"] {
            channel
                .exchange_declare(
                    name,
                    ExchangeKind::Topic,
                    ExchangeDeclareOptions {
                        durable: true,
                        ..Default::default()
                    },
                    FieldTable::default(),
                )
                .await
                .unwrap();
        }
        let queue = channel
            .queue_declare(
                "",
                QueueDeclareOptions {
                    exclusive: true,
                    auto_delete: true,
                    ..Default::default()
                },
                FieldTable::default(),
            )
            .await
            .unwrap();
        for command in ["sobfind", "sob"] {
            channel
                .queue_bind(
                    queue.name().as_str(),
                    "cmd",
                    command,
                    QueueBindOptions::default(),
                    FieldTable::default(),
                )
                .await
                .unwrap();
        }
        let mut consumer = channel
            .basic_consume(
                queue.name().as_str(),
                "",
                BasicConsumeOptions {
                    no_ack: true,
                    ..Default::default()
                },
                FieldTable::default(),
            )
            .await
            .unwrap();
        let server_channel = channel.clone();
        let fake_edi = tokio::spawn(async move {
            let mut reply_queues = Vec::new();
            for _ in 0..4 {
                let delivery = consumer.next().await.unwrap().unwrap();
                let value: Value = serde_json::from_slice(&delivery.data).unwrap();
                assert_eq!(value["cmd"], delivery.routing_key.as_str());
                let source = value["src"].as_str().unwrap();
                reply_queues.push(source.strip_prefix("subraumctl.recv.").unwrap().to_string());
                if value["cmd"] == "sob" {
                    assert_eq!(value["args"], "airhorn");
                    continue; // Play has no reply.
                }
                let body =
                    json!({"user": "subraumctl", "msg": "Matched 1 files:\nairhorn"}).to_string();
                server_channel
                    .basic_publish(
                        "msg",
                        &source.replace("recv", "send"),
                        BasicPublishOptions::default(),
                        body.as_bytes(),
                        BasicProperties::default(),
                    )
                    .await
                    .unwrap()
                    .await
                    .unwrap();
            }
            reply_queues
        });

        // amqp://[userinfo@]host:port/vhost, with the relay in place of host:port.
        let (scheme, rest) = address.split_once("://").unwrap();
        let (authority, vhost) = rest.split_once('/').unwrap();
        let (userinfo, upstream) = match authority.rsplit_once('@') {
            Some((userinfo, upstream)) => (format!("{userinfo}@"), upstream),
            None => (String::new(), authority),
        };
        let (relay, relay_address) = Relay::start(upstream.to_string());
        let options = Options {
            amqp_url: format!("{scheme}://{userinfo}{relay_address}/{vhost}"),
            user: "subraumctl".into(),
            timeout: Duration::from_secs(5),
        };
        let client = transport::client(&options);
        let search = Request::search("air").unwrap();
        let found = Response::Search {
            matches: vec!["airhorn".into()],
            truncated: false,
        };

        // Requests share one connection.
        assert_eq!(
            transport::execute_with(&client, &options, &search, false)
                .await
                .unwrap(),
            found
        );
        let play = Request::play("airhorn").unwrap();
        assert_eq!(
            transport::execute_with(&client, &options, &play, false)
                .await
                .unwrap(),
            Response::PlayPublished
        );
        assert_eq!(relay.accepted.load(Ordering::SeqCst), 1);

        // A dropped connection is replaced without the caller noticing.
        relay.cut();
        assert_eq!(
            transport::execute_with(&client, &options, &search, false)
                .await
                .unwrap(),
            found
        );
        assert_eq!(relay.accepted.load(Ordering::SeqCst), 2);

        // With the broker unreachable, the one attempt fails clearly.
        relay.refuse.store(true, Ordering::SeqCst);
        relay.cut();
        let error = transport::execute_with(&client, &options, &play, false)
            .await
            .unwrap_err();
        let error = format!("{error:?}");
        assert!(error.contains("was not published"), "{error}");
        assert!(!error.contains(&relay_address), "{error}");

        // The next request connects again by itself.
        relay.refuse.store(false, Ordering::SeqCst);
        assert_eq!(
            transport::execute_with(&client, &options, &search, false)
                .await
                .unwrap(),
            found
        );
        assert_eq!(relay.accepted.load(Ordering::SeqCst), 3);

        // Reply queues are gone although the client's connection is still open.
        for queue in fake_edi.await.unwrap() {
            let probe = connection.create_channel().await.unwrap();
            assert!(
                probe
                    .queue_declare(
                        &queue,
                        QueueDeclareOptions {
                            passive: true,
                            ..Default::default()
                        },
                        FieldTable::default()
                    )
                    .await
                    .is_err(),
                "reply queue leaked: {queue}"
            );
        }
        client.close().await;
        connection.close(200, "done").await.unwrap();
    })
    .await
    .unwrap();
}
