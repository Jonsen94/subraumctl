//! The one EDI request/reply transport, shared by every AMQP service.
//!
//! EDI takes commands on the `cmd` exchange and answers on `msg`, routed by
//! the command's `src` with `recv` replaced by `send`. It has no correlation
//! IDs, so every request gets a private reply queue of its own: a late reply
//! to an abandoned request can then never be mistaken for the next answer.
//!
//! A [`Client`] connects lazily and keeps its connection, so TUI workers and
//! the MCP backend pay the TCP and AMQP handshake once instead of per request.
//! lapin keeps an idle connection alive with heartbeats and reports its loss
//! through the connection status; a lost connection is replaced by at most
//! one connection attempt per request. Only connection and reply queue setup
//! are ever repeated. Nothing is retried once the command has been published:
//! a write whose reply was lost must not be sent twice.
//!
//! Errors never contain the AMQP URL, lapin's error text or reply bodies; the
//! URL may hold credentials.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use eyre::{Result, ensure, eyre};
use futures_lite::StreamExt;
use lapin::{
    BasicProperties, Channel, Connection, ConnectionProperties, Consumer, options::*,
    types::FieldTable,
};
use serde_json::Value;
use tokio::sync::Mutex;
use tokio::time::{Instant, timeout, timeout_at};

/// Deleting the reply queue is one round trip on a healthy connection.
const CLEANUP_TIMEOUT: Duration = Duration::from_millis(500);
/// A polite close is one round trip too; never hold up a finished command.
const CLOSE_TIMEOUT: Duration = Duration::from_millis(250);

/// What differs between the services apart from the request itself.
#[derive(Clone, Copy)]
pub struct Service {
    /// Names the service in error messages.
    pub label: &'static str,
    pub max_reply_bytes: usize,
    /// What to look at when a command reached no consumer.
    pub unrouted_hint: &'static str,
    /// What to do before repeating a command whose outcome is unknown.
    pub recheck: &'static str,
}

/// One command. `payload` receives the `src` address of the reply queue.
pub struct Call<'a> {
    pub routing_key: &'a str,
    pub payload: &'a (dyn Fn(&str) -> Value + Sync),
    /// Without a reply, a mandatory publisher confirmation completes the call.
    pub expect_reply: bool,
}

/// The parts of an EDI reply callers may use; other fields are dropped here.
pub struct Reply {
    pub message: String,
    /// EDI implementations disagree on `user`: the caller or the reply address.
    pub user: Option<String>,
    /// The structured `data` some commands add to their text, undecoded. It
    /// is as untrusted as `message` and bounded by the same reply size limit.
    pub data: Option<Value>,
    /// The private address the reply arrived on, which correlates it.
    pub routing_key: String,
}

// Written by hand to leave `data` out: a reply is formatted into logs and
// errors by callers, and the service's data must not follow it there.
impl std::fmt::Debug for Reply {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Reply")
            .field("message", &self.message)
            .field("user", &self.user)
            .field("has_data", &self.data.is_some())
            .field("routing_key", &self.routing_key)
            .finish()
    }
}

pub struct Client {
    service: Service,
    url: String,
    timeout: Duration,
    connection: Mutex<Option<Arc<Connection>>>,
}

/// One request's channel and private reply queue.
struct Session {
    connection: Arc<Connection>,
    channel: Channel,
    consumer: Consumer,
    queue: String,
    source: String,
    destinations: Vec<String>,
}

impl Client {
    /// Performs no I/O; the first request connects.
    pub fn new(service: Service, url: impl Into<String>, timeout: Duration) -> Self {
        Self {
            service,
            url: url.into(),
            timeout,
            connection: Mutex::new(None),
        }
    }

    /// Send one command and wait for its reply. The timeout is one deadline
    /// for connecting, setup, publication and the reply; removing the reply
    /// queue afterwards may take up to half a second more on a failing link.
    pub async fn request(&self, call: Call<'_>) -> Result<Option<Reply>> {
        let Service { label, recheck, .. } = self.service;
        ensure!(!self.timeout.is_zero(), "{label} timeout must be positive");
        let deadline = Instant::now()
            .checked_add(self.timeout)
            .ok_or_else(|| eyre!("{label} timeout is too large"))?;
        let mut session = None;
        let published = AtomicBool::new(false);
        let outcome = timeout_at(
            deadline,
            self.exchange(&call, deadline, &mut session, &published),
        )
        .await;
        let result = match outcome {
            Ok(result) => result,
            Err(_) if published.load(Ordering::Relaxed) => Err(eyre!(
                "{label} reply timed out; command may have been applied; {recheck}"
            )),
            Err(_) => {
                // Setup hung, so the connection is suspect. Let the next
                // request start from a new one.
                if let Ok(mut cached) = self.connection.try_lock() {
                    *cached = None;
                }
                Err(eyre!(
                    "{label} request timed out; command was not published"
                ))
            }
        };
        if let Some(session) = session {
            self.finish(session).await;
        }
        result
    }

    /// Close politely, without holding up the caller. Dropping the client
    /// closes the connection as well, without waiting for the broker.
    pub async fn close(&self) {
        let Some(connection) = self.connection.lock().await.take() else {
            return;
        };
        if connection.status().connected() {
            let _ = timeout(CLOSE_TIMEOUT, connection.close(200, "done")).await;
        }
    }

    async fn exchange(
        &self,
        call: &Call<'_>,
        deadline: Instant,
        slot: &mut Option<Session>,
        published: &AtomicBool,
    ) -> Result<Option<Reply>> {
        let Service {
            label,
            unrouted_hint,
            recheck,
            ..
        } = self.service;
        let (connection, reused) = self.connection(deadline).await?;
        let session = match Session::open(connection.clone(), label).await {
            Ok(session) => session,
            Err(error) => {
                // A setup failure leaves the channel and queue in an unknown
                // state; closing the connection removes both.
                self.discard(&connection).await;
                if !reused {
                    return Err(error);
                }
                // The kept connection had dropped unnoticed. Nothing has been
                // published, so one new connection may take its place.
                let (connection, _) = self.connection(deadline).await?;
                match Session::open(connection.clone(), label).await {
                    Ok(session) => session,
                    Err(error) => {
                        self.discard(&connection).await;
                        return Err(error);
                    }
                }
            }
        };
        let session = slot.insert(session);
        let payload = serde_json::to_vec(&(call.payload)(&session.source))
            .map_err(|_| eyre!("{label} request encoding failed; command was not published"))?;
        // From here on the service may have acted: no retries, and every
        // failure has to say so.
        published.store(true, Ordering::Relaxed);
        let confirmation = session
            .channel
            .basic_publish(
                "cmd",
                call.routing_key,
                BasicPublishOptions {
                    mandatory: true,
                    ..Default::default()
                },
                &payload,
                BasicProperties::default().with_content_type("application/json".into()),
            )
            .await
            .map_err(|_| eyre!("{label} publish failed; command may have been applied; {recheck}"))?
            .await
            .map_err(|_| {
                eyre!(
                    "{label} publish confirmation failed; command may have been applied; {recheck}"
                )
            })?;
        ensure!(
            confirmation.is_ack() && confirmation.take_message().is_none(),
            "{label} command was not routed or acknowledged ({unrouted_hint})"
        );
        if !call.expect_reply {
            return Ok(None);
        }
        let delivery = session
            .consumer
            .next()
            .await
            .ok_or_else(|| {
                eyre!("{label} connection lost while waiting for the reply; command may have been applied; {recheck}")
            })?
            .map_err(|_| {
                eyre!("{label} connection lost while waiting for the reply; command may have been applied; {recheck}")
            })?;
        decode_reply(
            &self.service,
            &delivery.data,
            delivery.exchange.as_str(),
            delivery.routing_key.as_str(),
            &session.destinations,
        )
        .map(Some)
    }

    /// The kept connection if it is alive, otherwise a new one. The lock is
    /// held while connecting so concurrent requests share one attempt.
    async fn connection(&self, deadline: Instant) -> Result<(Arc<Connection>, bool)> {
        let label = self.service.label;
        let mut cached = self.connection.lock().await;
        match cached.take() {
            Some(connection) if connection.status().connected() => {
                *cached = Some(connection.clone());
                return Ok((connection, true));
            }
            // Dropping a dead connection releases what is left of it.
            _ => {}
        }
        let properties =
            ConnectionProperties::default().with_connection_name(subraumctl_core::APP_NAME.into());
        let connection = timeout_at(deadline, Connection::connect(&self.url, properties))
            .await
            .map_err(|_| eyre!("{label} connection timed out; command was not published"))?
            .map_err(|_| eyre!("{label} AMQP connection failed; command was not published"))?;
        let connection = Arc::new(connection);
        *cached = Some(connection.clone());
        Ok((connection, false))
    }

    /// Forget `connection`, unless a concurrent request already replaced it.
    /// Dropping the last reference closes it.
    async fn discard(&self, connection: &Arc<Connection>) {
        let mut cached = self.connection.lock().await;
        if cached
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, connection))
        {
            *cached = None;
        }
    }

    /// Remove the reply queue. The connection outlives the request, so the
    /// broker would otherwise keep the exclusive queue until it closes.
    async fn finish(&self, session: Session) {
        let deleted = session.connection.status().connected()
            && matches!(
                timeout(
                    CLEANUP_TIMEOUT,
                    session
                        .channel
                        .queue_delete(&session.queue, QueueDeleteOptions::default()),
                )
                .await,
                Ok(Ok(_))
            );
        if !deleted {
            self.discard(&session.connection).await;
        }
        // Dropping the session closes its channel without waiting.
    }
}

impl Session {
    async fn open(connection: Arc<Connection>, label: &str) -> Result<Self> {
        let channel = connection
            .create_channel()
            .await
            .map_err(|_| eyre!("{label} AMQP channel failed; command was not published"))?;
        let declared = channel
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
            .map_err(|_| eyre!("{label} reply queue failed; command was not published"))?;
        // Server-generated queue names are unique across clients and processes.
        let queue = declared.name().as_str().to_owned();
        let source = format!("subraumctl.recv.{queue}");
        // EDI implementations replace either the first `recv` or every one,
        // which differs when the generated name happens to contain it. Both
        // addresses contain the unique queue name, so accept either.
        let mut destinations = vec![format!("subraumctl.send.{queue}")];
        let replaced = source.replace("recv", "send");
        if replaced != destinations[0] {
            destinations.push(replaced);
        }
        for destination in &destinations {
            channel
                .queue_bind(
                    &queue,
                    "msg",
                    destination,
                    QueueBindOptions::default(),
                    FieldTable::default(),
                )
                .await
                .map_err(|_| {
                    eyre!("{label} reply binding failed (EDI msg exchange required); command was not published")
                })?;
        }
        // Consume before publishing so fast replies are safe. A consumer also
        // lets auto-delete remove the queue if the request is abandoned.
        let consumer = channel
            .basic_consume(
                &queue,
                "",
                BasicConsumeOptions {
                    no_ack: true,
                    ..Default::default()
                },
                FieldTable::default(),
            )
            .await
            .map_err(|_| eyre!("{label} reply consumer failed; command was not published"))?;
        channel
            .confirm_select(ConfirmSelectOptions::default())
            .await
            .map_err(|_| {
                eyre!("{label} publisher confirmation setup failed; command was not published")
            })?;
        Ok(Self {
            connection,
            channel,
            consumer,
            queue,
            source,
            destinations,
        })
    }
}

/// Bound, correlate and parse a reply without echoing any of it in errors.
pub fn decode_reply(
    service: &Service,
    bytes: &[u8],
    exchange: &str,
    routing_key: &str,
    destinations: &[String],
) -> Result<Reply> {
    let Service {
        label,
        max_reply_bytes,
        ..
    } = *service;
    ensure!(
        bytes.len() <= max_reply_bytes,
        "{label} reply exceeds {max_reply_bytes} bytes"
    );
    // The private queue's AMQP route correlates the reply with this request;
    // the JSON `user` field is not reliable for that.
    ensure!(
        exchange == "msg" && destinations.iter().any(|known| known == routing_key),
        "unexpected {label} reply destination"
    );
    let mut value: Value =
        serde_json::from_slice(bytes).map_err(|_| eyre!("invalid {label} reply JSON"))?;
    let message = value["msg"]
        .as_str()
        .ok_or_else(|| eyre!("{label} reply has no message"))?;
    Ok(Reply {
        message: message.to_owned(),
        user: value["user"].as_str().map(str::to_owned),
        data: value
            .get_mut("data")
            .map(Value::take)
            .filter(|data| !data.is_null()),
        routing_key: routing_key.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERVICE: Service = Service {
        label: "test",
        max_reply_bytes: 64,
        unrouted_hint: "check service",
        recheck: "check before retrying",
    };

    #[test]
    fn replies_are_bounded_correlated_by_route_and_reduced() {
        let known = ["subraumctl.send.a".to_string(), "subraumctl.send.b".into()];
        let body = br#"{"user":"alice","msg":"hello","data":"PRIVATE"}"#;
        for route in &known {
            let reply = decode_reply(&SERVICE, body, "msg", route, &known).unwrap();
            assert_eq!(reply.message, "hello");
            assert_eq!(reply.user.as_deref(), Some("alice"));
            assert_eq!(&reply.routing_key, route);
            // Callers get the data, but it stays out of anything formatted.
            assert_eq!(reply.data, Some(Value::from("PRIVATE")));
            assert!(!format!("{reply:?}").contains("PRIVATE"));
        }
        for body in [br#"{"msg":""}"#.as_slice(), br#"{"msg":"","data":null}"#] {
            let reply = decode_reply(&SERVICE, body, "msg", &known[0], &known).unwrap();
            assert_eq!(reply.data, None);
        }
        assert!(decode_reply(&SERVICE, body, "msg", "subraumctl.send.c", &known).is_err());
        assert!(decode_reply(&SERVICE, body, "cmd", &known[0], &known).is_err());
        for body in [b"PRIVATE".as_slice(), b"{}", br#"{"msg":null}"#, b"\xff"] {
            let error = decode_reply(&SERVICE, body, "msg", &known[0], &known).unwrap_err();
            assert!(!format!("{error:?}").contains("PRIVATE"));
        }
        let mut padded = br#"{"msg":""}"#.to_vec();
        padded.resize(SERVICE.max_reply_bytes, b' ');
        assert!(decode_reply(&SERVICE, &padded, "msg", &known[0], &known).is_ok());
        padded.push(b' ');
        assert!(decode_reply(&SERVICE, &padded, "msg", &known[0], &known).is_err());
    }

    #[tokio::test]
    async fn failures_before_publication_say_so_and_hide_the_url() {
        for (url, timeout) in [
            ("invalid://PRIVATE:SECRET@invalid", Duration::from_secs(5)),
            (
                "amqp://PRIVATE:SECRET@127.0.0.1:1/%2f",
                Duration::from_secs(5),
            ),
            ("amqp://PRIVATE:SECRET@127.0.0.1:1/%2f", Duration::ZERO),
        ] {
            let client = Client::new(SERVICE, url, timeout);
            let error = client
                .request(Call {
                    routing_key: "test",
                    payload: &|_| Value::Null,
                    expect_reply: true,
                })
                .await
                .unwrap_err();
            let text = format!("{error:?}");
            assert!(
                !text.contains("SECRET") && !text.contains("127.0.0.1"),
                "{text}"
            );
            if !timeout.is_zero() {
                assert!(text.contains("was not published"), "{text}");
            }
            client.close().await;
        }
    }
}
