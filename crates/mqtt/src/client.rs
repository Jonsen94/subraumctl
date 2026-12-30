//! Normal TCP MQTT transport: one [`Session`] helper for every caller and the
//! TUI reconnect supervisor built on it.
//!
//! WebSockets are intentionally not supported. Everything here is driven by
//! paho's `AsyncClient` on the tokio runtime: paho's C threads complete the
//! tokens and push incoming messages (and a `None` on connection loss) into a
//! channel, so nothing polls and nothing blocks a thread.

use std::collections::HashSet;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use paho_mqtt as paho;
use thiserror::Error;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::time::Instant;

use crate::action::TOPIC_ALERT_CONDITION;

/// Topics the TUI subscribes to after every (re)connect.
pub const STATUS_TOPICS: &[&str] = &[
    TOPIC_ALERT_CONDITION,
    "light/esp/status/#",
    "light/esp/state",
    "smoothie/#",
];

pub const DEFAULT_BROKER: &str = "tcp://mqtt.subraum.c3pb.de:1883";

#[derive(Clone, Debug)]
pub struct MqttOptions {
    pub broker: String,
    pub client_id: String,
    pub username: Option<String>,
    pub password: Option<String>,
    pub keep_alive: Duration,
    pub connect_timeout: Duration,
    pub clean_session: bool,
}

impl MqttOptions {
    pub fn new(broker: impl Into<String>) -> Self {
        Self {
            broker: broker.into(),
            client_id: generate_client_id(),
            username: None,
            password: None,
            keep_alive: Duration::from_secs(60),
            connect_timeout: Duration::from_secs(5),
            clean_session: true,
        }
    }
}

fn generate_client_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id() as u128;
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed) as u128;
    let mixed = (nanos ^ (pid << 32) ^ (counter << 16) ^ 0x9e37_79b9_7f4a_7c15) as u64;
    format!("subraumctl-{:08x}", mixed & 0xffff_ffff)
}

#[derive(Debug, Error)]
pub enum MqttError {
    #[error("failed to create MQTT client: {0}")]
    Create(String),
    #[error("failed to connect: {0}")]
    Connect(String),
    #[error("failed to publish: {0}")]
    Publish(String),
    #[error("failed to subscribe: {0}")]
    Subscribe(String),
    #[error("connection to the MQTT broker was lost")]
    Lost,
}

#[derive(Debug)]
pub enum MqttCommand {
    Connect,
    Disconnect,
    Reconnect,
    Publish {
        topic: String,
        payload: String,
        retain: bool,
    },
}

#[derive(Debug)]
pub enum MqttEvent {
    Connecting {
        attempt: u32,
    },
    Connected {
        generation: u64,
    },
    ConnectionLost {
        generation: u64,
        reason: String,
    },
    Disconnected {
        reason: String,
    },
    ConnectFailed {
        attempt: u32,
        reason: String,
    },
    Reconnecting {
        attempt: u32,
        delay: Duration,
    },
    Message {
        generation: u64,
        topic: String,
        payload: String,
    },
    Published {
        topic: String,
        payload: String,
        retain: bool,
    },
    PublishFailed {
        topic: String,
        payload: String,
        reason: String,
    },
    PublishRejected {
        topic: String,
        payload: String,
        reason: String,
    },
}

/// How long a one-shot read waits for another message after the last one.
pub const QUIET: Duration = Duration::from_millis(300);

/// A one-shot read never holds more messages than this.
const MAX_COLLECTED: usize = 512;

/// Wait for a paho token, but never longer than `limit`.
async fn bounded<T>(
    limit: Duration,
    operation: impl Future<Output = paho::Result<T>>,
) -> Result<T, String> {
    match tokio::time::timeout(limit, operation).await {
        Ok(result) => result.map_err(|err| err.to_string()),
        Err(_) => Err(format!("timed out after {} s", limit.as_secs())),
    }
}

/// One connection to the broker, used by the CLI, the MCP backend and the
/// TUI supervisor.
///
/// The rules live here: incoming messages are consumed from before the
/// connection exists, so nothing a broker sends right behind a SUBACK is
/// lost; a refused subscription is an error; a lost connection is an error
/// for whoever is waiting for messages; and every broker operation is bounded
/// by a timeout.
///
/// Dropping a session without [`Session::disconnect`] also closes the
/// connection, just without waiting for it.
pub struct Session {
    // `None` only once `disconnect` or `drop` has handed it to `destroy`.
    client: Option<paho::AsyncClient>,
    incoming: paho::AsyncReceiver<Option<paho::Message>>,
    timeout: Duration,
}

impl Session {
    /// Connect without subscribing. Every later operation is bounded by
    /// `options.connect_timeout` unless [`Session::set_timeout`] changes it.
    pub async fn connect(options: &MqttOptions) -> Result<Self, MqttError> {
        // Let paho finish stopping its threads for an earlier session first.
        drop(TEARDOWN.lock().await);
        let (client, incoming, connecting) = Self::start(options)?;
        let timeout = options.connect_timeout;
        // From here on dropping the session cleans up, also on failure.
        let session = Self {
            client: Some(client),
            incoming,
            timeout,
        };
        // paho gives up after `connect_timeout` itself and then names the
        // reason; the extra second only covers a token that never completes.
        bounded(timeout + Duration::from_secs(1), connecting)
            .await
            .map_err(MqttError::Connect)?;
        Ok(session)
    }

    /// Create the client, start consuming and start connecting. Kept out of
    /// the async code because paho's option builders are not `Send`.
    #[allow(clippy::type_complexity)]
    fn start(
        options: &MqttOptions,
    ) -> Result<
        (
            paho::AsyncClient,
            paho::AsyncReceiver<Option<paho::Message>>,
            paho::ConnectToken,
        ),
        MqttError,
    > {
        let scheme = options
            .broker
            .split_once("://")
            .map_or("", |(scheme, _)| scheme);
        if matches!(scheme, "ws" | "wss") {
            return Err(MqttError::Create(
                "WebSocket brokers are not supported; use tcp:// or ssl://".into(),
            ));
        }

        let create = paho::CreateOptionsBuilder::new()
            .server_uri(options.broker.as_str())
            .client_id(options.client_id.as_str())
            .persistence(paho::PersistenceType::None)
            .finalize();
        let mut client =
            paho::AsyncClient::new(create).map_err(|err| MqttError::Create(err.to_string()))?;
        // Consume first: paho drops messages that arrive while no message
        // callback is installed, and a broker sends retained messages right
        // behind the SUBACK. The stream also yields `None` when the
        // connection is lost.
        let incoming = client.get_stream(None);

        let mut connect = paho::ConnectOptionsBuilder::new();
        if matches!(scheme, "ssl" | "mqtts" | "tls") {
            // Verify the server against the system trust store.
            connect.ssl_options(paho::SslOptionsBuilder::new().finalize());
        }
        connect
            .keep_alive_interval(options.keep_alive)
            .clean_session(options.clean_session)
            .connect_timeout(options.connect_timeout);
        if let Some(username) = &options.username {
            connect.user_name(username.as_str());
        }
        if let Some(password) = &options.password {
            connect.password(password.as_str());
        }

        let connecting = client.connect(connect.finalize());
        Ok((client, incoming, connecting))
    }

    /// Connect and subscribe to `topics`.
    pub async fn open<T: AsRef<str>>(
        options: &MqttOptions,
        topics: &[T],
    ) -> Result<Self, MqttError> {
        let session = Self::connect(options).await?;
        session.subscribe(topics).await?;
        Ok(session)
    }

    /// Bound every later publish, subscribe and disconnect by `timeout`.
    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
    }

    fn client(&self) -> &paho::AsyncClient {
        self.client.as_ref().expect("client is present until drop")
    }

    /// Subscribe to all `topics` at QoS 0 with one SUBSCRIBE packet.
    pub async fn subscribe<T: AsRef<str>>(&self, topics: &[T]) -> Result<(), MqttError> {
        if topics.is_empty() {
            return Ok(());
        }
        let response = bounded(
            self.timeout,
            self.client().subscribe_many_same_qos(topics, 0),
        )
        .await
        .map_err(MqttError::Subscribe)?;
        // paho fails the token only when a single topic is refused. For
        // several topics it succeeds and passes the return codes on.
        let refused = response
            .subscribe_many_response()
            .is_some_and(|granted| granted.iter().any(|code| *code >= 0x80));
        if refused {
            return Err(MqttError::Subscribe(
                "the broker refused the subscription".into(),
            ));
        }
        Ok(())
    }

    pub async fn publish(&self, topic: &str, payload: &str, retain: bool) -> Result<(), MqttError> {
        let payload = payload.as_bytes().to_vec();
        let message = if retain {
            paho::Message::new_retained(topic, payload, 0)
        } else {
            paho::Message::new(topic, payload, 0)
        };
        bounded(self.timeout, self.client().publish(message))
            .await
            .map_err(MqttError::Publish)
    }

    /// The next message, however long it takes. Cancel safe.
    pub async fn recv(&mut self) -> Result<paho::Message, MqttError> {
        match self.incoming.recv().await {
            Ok(Some(message)) => Ok(message),
            // paho sends `None` when the connection drops.
            Ok(None) | Err(_) => Err(MqttError::Lost),
        }
    }

    /// The next message, or `None` once `deadline` has passed.
    pub async fn next(
        &mut self,
        deadline: Option<Instant>,
    ) -> Result<Option<paho::Message>, MqttError> {
        match deadline {
            Some(deadline) => match tokio::time::timeout_at(deadline, self.recv()).await {
                Ok(message) => message.map(Some),
                Err(_) => Ok(None),
            },
            None => self.recv().await.map(Some),
        }
    }

    /// Collect the messages of a one-shot read.
    ///
    /// The read is complete as soon as every topic in `expected` has been
    /// seen. It also ends once nothing arrived for [`QUIET`] after the first
    /// message: a broker sends its retained messages in one burst, so what
    /// is still missing then is not retained. `deadline` is the upper bound
    /// and the only limit while nothing has arrived at all.
    pub async fn collect<T: AsRef<str>>(
        &mut self,
        expected: &[T],
        deadline: Instant,
    ) -> Result<Vec<paho::Message>, MqttError> {
        let mut missing: HashSet<&str> = expected.iter().map(AsRef::as_ref).collect();
        let mut messages = Vec::new();
        let mut wait_until = deadline;
        while messages.len() < MAX_COLLECTED {
            let Some(message) = self.next(Some(wait_until)).await? else {
                break;
            };
            missing.remove(message.topic());
            messages.push(message);
            if missing.is_empty() && !expected.is_empty() {
                break;
            }
            wait_until = deadline.min(Instant::now() + QUIET);
        }
        Ok(messages)
    }

    /// Send DISCONNECT and wait until it is on the wire or the timeout hits.
    pub async fn disconnect(mut self) {
        let _ = bounded(self.timeout, self.client().disconnect(None)).await;
        if let Some(client) = self.client.take() {
            destroy(client, TEARDOWN.clone().lock_owned().await);
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Not disconnected: an error path, a cancelled caller or the runtime
        // shutting down. Destroying the client closes the connection.
        if let Some(client) = self.client.take() {
            match TEARDOWN.clone().try_lock_owned() {
                Ok(guard) => destroy(client, guard),
                // Another teardown is running; this one is not serialized
                // against the next connect, which then at worst times out.
                Err(_) => drop(std::thread::spawn(move || drop(client))),
            }
        }
    }
}

/// Held while a paho client is destroyed, and taken by every connect.
///
/// Destroying the last client makes paho stop its two worker threads and
/// wait for them, which takes up to a second. That wait runs on a detached
/// thread so that it neither blocks the runtime nor delays a process that is
/// about to exit. A connect that started in the middle of it could find the
/// threads half stopped, so connects wait for this lock first.
static TEARDOWN: LazyLock<Arc<tokio::sync::Mutex<()>>> = LazyLock::new(Arc::default);

fn destroy(client: paho::AsyncClient, guard: tokio::sync::OwnedMutexGuard<()>) {
    client.stop_stream();
    std::thread::spawn(move || {
        drop(client);
        drop(guard);
    });
}

/// One bounded read: connect, subscribe, collect, disconnect. See
/// [`Session::collect`] for when it ends.
pub async fn read<T: AsRef<str>, E: AsRef<str>>(
    options: &MqttOptions,
    topics: &[T],
    expected: &[E],
    deadline: Instant,
) -> Result<Vec<paho::Message>, MqttError> {
    let mut session = Session::open(options, topics).await?;
    let result = session.collect(expected, deadline).await;
    session.disconnect().await;
    result
}

const FIRST_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(30);

/// Spawn the MQTT supervisor task on the current tokio runtime.
///
/// The task sleeps until a command, an incoming message, a connection loss
/// or the next reconnect time wakes it. It reconnects with exponential
/// backoff (1 s … 30 s) after a connection loss; a manual disconnect pauses
/// that until a `Connect`/`Reconnect` command arrives. `Connected` is always
/// sent before the first `Message` of its generation. The task ends when the
/// command sender is dropped.
pub fn spawn_supervisor(
    options: MqttOptions,
    command_rx: UnboundedReceiver<MqttCommand>,
    event_tx: UnboundedSender<MqttEvent>,
) {
    tokio::spawn(supervise(options, command_rx, event_tx));
}

async fn supervise(
    options: MqttOptions,
    mut command_rx: UnboundedReceiver<MqttCommand>,
    event_tx: UnboundedSender<MqttEvent>,
) {
    let mut session: Option<Session> = None;
    let mut generation: u64 = 0;
    let mut attempt: u32 = 0;
    let mut backoff = FIRST_BACKOFF;
    // Set only while disconnected and allowed to connect.
    let mut next_retry: Option<Instant> = None;
    let send = |event| {
        let _ = event_tx.send(event);
    };

    loop {
        tokio::select! {
            // Commands first: a flood of messages must not delay a publish.
            biased;
            command = command_rx.recv() => match command {
                None => break,
                Some(MqttCommand::Connect) => {
                    if session.is_some() {
                        // Re-announce the current generation so the UI can
                        // leave its optimistic connecting state.
                        send(MqttEvent::Connected { generation });
                    } else {
                        next_retry = Some(Instant::now());
                    }
                }
                Some(MqttCommand::Disconnect) => {
                    next_retry = None;
                    if let Some(session) = session.take() {
                        session.disconnect().await;
                    }
                    send(MqttEvent::Disconnected {
                        reason: "disconnected by user".to_string(),
                    });
                }
                Some(MqttCommand::Reconnect) => {
                    if let Some(session) = session.take() {
                        session.disconnect().await;
                    }
                    attempt = 0;
                    backoff = FIRST_BACKOFF;
                    next_retry = Some(Instant::now());
                }
                Some(MqttCommand::Publish { topic, payload, retain }) => {
                    send(match &session {
                        Some(session) => match session.publish(&topic, &payload, retain).await {
                            Ok(()) => MqttEvent::Published { topic, payload, retain },
                            Err(err) => MqttEvent::PublishFailed {
                                topic,
                                payload,
                                reason: err.to_string(),
                            },
                        },
                        None => MqttEvent::PublishRejected {
                            topic,
                            payload,
                            reason: "not connected".to_string(),
                        },
                    });
                }
            },
            incoming = incoming(&mut session) => match incoming {
                Ok(message) => send(MqttEvent::Message {
                    generation,
                    topic: message.topic().to_string(),
                    payload: message.payload_str().into_owned(),
                }),
                Err(_) => {
                    session = None;
                    send(MqttEvent::ConnectionLost {
                        generation,
                        reason: "connection lost".to_string(),
                    });
                    let delay = backoff;
                    next_retry = Some(Instant::now() + delay);
                    send(MqttEvent::Reconnecting { attempt, delay });
                    backoff = backoff.saturating_mul(2).min(MAX_BACKOFF);
                }
            },
            () = retry_time(next_retry) => {
                attempt = attempt.saturating_add(1);
                send(MqttEvent::Connecting { attempt });
                // A connection without its subscriptions would look healthy
                // and never show any status, so `open` fails as a whole.
                match Session::open(&options, STATUS_TOPICS).await {
                    Ok(new_session) => {
                        generation = generation.wrapping_add(1);
                        // Announce the new generation before the next loop
                        // turn forwards the first retained message.
                        send(MqttEvent::Connected { generation });
                        session = Some(new_session);
                        attempt = 0;
                        backoff = FIRST_BACKOFF;
                        next_retry = None;
                    }
                    Err(err) => {
                        let reason = err.to_string();
                        send(MqttEvent::ConnectFailed { attempt, reason });
                        let delay = backoff;
                        next_retry = Some(Instant::now() + delay);
                        send(MqttEvent::Reconnecting { attempt, delay });
                        backoff = backoff.saturating_mul(2).min(MAX_BACKOFF);
                    }
                }
            }
        }
    }

    if let Some(session) = session {
        session.disconnect().await;
    }
}

/// The session's next message; never resolves while disconnected.
async fn incoming(session: &mut Option<Session>) -> Result<paho::Message, MqttError> {
    match session {
        Some(session) => session.recv().await,
        None => std::future::pending().await,
    }
}

/// Resolves at the next reconnect time; never if none is scheduled.
async fn retry_time(next_retry: Option<Instant>) {
    match next_retry {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_client_ids_are_prefixed_and_unique_enough() {
        let first = generate_client_id();
        let second = generate_client_id();
        assert!(first.starts_with("subraumctl-"));
        assert!(second.starts_with("subraumctl-"));
        assert_ne!(first, second);
    }
}
