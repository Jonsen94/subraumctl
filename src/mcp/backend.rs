//! Device IO for MCP. No terminal output or backend response bodies are returned.
//!
//! Errors reach the model as fixed texts without endpoints, credentials or
//! library messages. The AMQP, InfluxDB and Strichliste transports already
//! produce such texts; everything else is mapped here and the detail goes to
//! the local log only.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use super::snapshot::Snapshot;
use eyre::{Result, ensure, eyre};
use rmcp::{RoleServer, service::RequestContext};
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::action::{Action, ControlCommand};
use crate::cli::GlobalArgs;
use crate::mqtt::{self, MqttOptions};

pub(super) trait Backend: Send + Sync + 'static {
    /// Reported in every tool result.
    fn dry_run(&self) -> bool {
        false
    }
    #[cfg(feature = "strichliste")]
    fn strichliste_mcp_writes(&self) -> bool {
        false
    }
    #[cfg(feature = "strichliste")]
    fn strichliste(
        &self,
        _request: crate::strichliste::Request,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<Value>> + Send {
        async { Err(eyre!("Strichliste is not configured")) }
    }
    fn history(
        &self,
        domain: crate::history::Domain,
        minutes: u64,
        context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<Value>> + Send;
    fn power(
        &self,
        mode: crate::influx::Mode,
        context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<Value>> + Send;
    fn climate(
        &self,
        mode: crate::influx::Mode,
        context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<Value>> + Send;
    fn heizung(
        &self,
        request: crate::heizung::Request,
        context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<Value>> + Send;
    fn pizzamat_user(&self) -> &str;
    fn pizzamat(
        &self,
        request: crate::pizzamat::Request,
        context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<Value>> + Send;
    fn music(
        &self,
        request: crate::music::Request,
        context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<Value>> + Send;
    fn send(
        &self,
        command: ControlCommand,
        context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<Value>> + Send;
    fn snapshot(
        &self,
        snapshot: Snapshot,
        context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<Value>> + Send;
}

/// Log the detailed error locally and return a fixed text for the model.
fn redacted(error: impl std::fmt::Display, public: &'static str) -> eyre::Report {
    tracing::warn!("MCP backend error ({public}): {error:#}");
    eyre!(public)
}

fn music_error(error: eyre::Report) -> eyre::Report {
    use crate::music::Error;
    let public = match error.downcast_ref::<Error>() {
        Some(Error::ConnectTimeout { .. }) => "MPD connection timed out",
        Some(Error::Connect { .. }) => "MPD connection failed",
        Some(Error::Timeout(_)) => "MPD did not answer in time; the command may have been applied",
        Some(Error::Rejected(_)) => "MPD rejected the command",
        Some(Error::Playlist(_)) => "station playlist could not be resolved",
        None => "music request failed",
    };
    redacted(error, public)
}

const MAX_REPLY_CHARS: usize = 4000;
const MAX_FIELD_CHARS: usize = 300;

/// Text from other services is untrusted: keep line breaks, drop every other
/// control character and cut it to `max` characters.
fn bounded_text(text: &str, max: usize) -> String {
    let mut clean: String = text
        .chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .take(max + 1)
        .collect();
    if clean.chars().count() > max {
        clean.pop();
        clean.push_str(" […truncated]");
    }
    clean
}

fn bound_strings(value: &mut Value, max: usize) {
    match value {
        Value::String(text) => *text = bounded_text(text, max),
        Value::Array(items) => items.iter_mut().for_each(|item| bound_strings(item, max)),
        Value::Object(fields) => fields
            .values_mut()
            .for_each(|item| bound_strings(item, max)),
        _ => {}
    }
}

pub(super) struct DeviceBackend {
    mqtt: MqttOptions,
    smoothie_url: String,
    // EDI clients connect on first use and keep their connection.
    heizung: crate::edi::Client,
    // One HTTP client per service for the lifetime of the server.
    influx: crate::influx::Client,
    pizzamat: crate::pizzamat::Options,
    pizzamat_edi: crate::edi::Client,
    // Keeps its MPD connection between calls; the gate already serializes them.
    music: Mutex<crate::music::Client>,
    #[cfg(feature = "strichliste")]
    strichliste: crate::strichliste::Options,
    // Built on first use, as it needs a configured user.
    #[cfg(feature = "strichliste")]
    strichliste_client: std::sync::OnceLock<crate::strichliste::Client>,
    #[cfg(feature = "strichliste")]
    strichliste_mcp_writes: bool,
    http: reqwest::Client,
    dry_run: bool,
    wait: Duration,
    // Serialize device operations, including blocking work after caller cancellation.
    gate: Arc<Mutex<()>>,
}

impl DeviceBackend {
    pub fn new(global: &GlobalArgs) -> Result<Self> {
        ensure!(!global.no_clean_session, "MCP requires clean MQTT sessions");
        let mut mqtt = MqttOptions::new(global.broker.clone());
        if let Some(id) = &global.client_id {
            mqtt.client_id = id.clone();
        }
        mqtt.username = global.username.clone();
        mqtt.password = global.password.clone();
        mqtt.keep_alive = Duration::from_secs(global.keep_alive.max(1));
        mqtt.connect_timeout = Duration::from_secs(global.connect_timeout.clamp(1, 30));
        let pizzamat = crate::pizzamat::Options::from_global(global);
        Ok(Self {
            mqtt,
            smoothie_url: global.services.smoothiesaur.smoothiesaur_url.clone(),
            heizung: crate::heizung::transport::client(&crate::heizung::Options::from_global(
                global,
            )),
            influx: crate::influx::Client::new(crate::influx::Options::from_global(global))?,
            pizzamat_edi: crate::pizzamat::transport::client(&pizzamat),
            pizzamat,
            music: Mutex::new(crate::music::Client::new(
                crate::music::Options::from_global(global),
            )),
            #[cfg(feature = "strichliste")]
            strichliste: crate::strichliste::Options::from_global(global),
            #[cfg(feature = "strichliste")]
            strichliste_client: std::sync::OnceLock::new(),
            #[cfg(feature = "strichliste")]
            strichliste_mcp_writes: global.strichliste_mcp_writes,
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(5))
                .build()?,
            dry_run: global.dry_run,
            wait: Duration::from_secs(global.wait.clamp(1, 30)),
            gate: Arc::new(Mutex::new(())),
        })
    }
}

impl Backend for DeviceBackend {
    fn dry_run(&self) -> bool {
        self.dry_run
    }

    #[cfg(feature = "strichliste")]
    fn strichliste_mcp_writes(&self) -> bool {
        self.strichliste_mcp_writes
    }

    #[cfg(feature = "strichliste")]
    async fn strichliste(
        &self,
        request: crate::strichliste::Request,
        context: RequestContext<RoleServer>,
    ) -> Result<Value> {
        ensure!(
            request.value()?.is_none() || self.strichliste_mcp_writes,
            "Strichliste MCP writes are disabled"
        );
        let _guard = tokio::select! {
            guard = self.gate.lock() => guard,
            _ = context.ct.cancelled() => return Err(eyre!("request cancelled")),
        };
        ensure!(!context.ct.is_cancelled(), "request cancelled");
        // Finish the bounded transaction once started; never replay a payment.
        if self.dry_run {
            return crate::strichliste::mcp_preview(&request);
        }
        let client = match self.strichliste_client.get() {
            Some(client) => client,
            None => {
                let client = crate::strichliste::Client::new(self.strichliste.clone())?;
                self.strichliste_client.get_or_init(|| client)
            }
        };
        client
            .execute(&request, crate::strichliste::MCP_COMMENT)
            .await
    }

    async fn history(
        &self,
        domain: crate::history::Domain,
        minutes: u64,
        context: RequestContext<RoleServer>,
    ) -> Result<Value> {
        crate::history::validate_minutes(minutes)?;
        let _guard = tokio::select! {
            guard = self.gate.lock() => guard,
            _ = context.ct.cancelled() => return Err(eyre!("request cancelled")),
        };
        ensure!(!context.ct.is_cancelled(), "request cancelled");
        if self.dry_run {
            return crate::history::preview(domain, minutes, crate::influx::now_ms()?);
        }
        tokio::select! {
            result = crate::history::read(&self.influx, domain, minutes) => result.map(|history| history.json()),
            _ = context.ct.cancelled() => Err(eyre!("request cancelled")),
        }
    }

    async fn power(
        &self,
        mode: crate::influx::Mode,
        context: RequestContext<RoleServer>,
    ) -> Result<Value> {
        let _guard = tokio::select! {
            guard = self.gate.lock() => guard,
            _ = context.ct.cancelled() => return Err(eyre!("request cancelled")),
        };
        ensure!(!context.ct.is_cancelled(), "request cancelled");
        if self.dry_run {
            return Ok(crate::power::preview(mode, crate::influx::now_ms()?));
        }
        tokio::select! {
            result = crate::power::read(&self.influx, mode) => result.map(|snapshot| snapshot.json()),
            _ = context.ct.cancelled() => Err(eyre!("request cancelled")),
        }
    }

    async fn climate(
        &self,
        mode: crate::influx::Mode,
        context: RequestContext<RoleServer>,
    ) -> Result<Value> {
        let _guard = tokio::select! {
            guard = self.gate.lock() => guard,
            _ = context.ct.cancelled() => return Err(eyre!("request cancelled")),
        };
        ensure!(!context.ct.is_cancelled(), "request cancelled");
        if self.dry_run {
            return Ok(crate::climate::preview(mode, crate::influx::now_ms()?));
        }
        tokio::select! {
            result = crate::climate::read(&self.influx, mode) => result.map(|snapshot| snapshot.json()),
            _ = context.ct.cancelled() => Err(eyre!("request cancelled")),
        }
    }

    async fn heizung(
        &self,
        request: crate::heizung::Request,
        context: RequestContext<RoleServer>,
    ) -> Result<Value> {
        let _guard = tokio::select! {
            guard = self.gate.lock() => guard,
            _ = context.ct.cancelled() => return Err(eyre!("request cancelled")),
        };
        ensure!(!context.ct.is_cancelled(), "request cancelled");
        // Finish the bounded exchange and remove its reply queue even if
        // the caller cancels after submission. Never replay a setting.
        crate::heizung::transport::execute_with(&self.heizung, &request, self.dry_run).await
    }

    fn pizzamat_user(&self) -> &str {
        &self.pizzamat.user
    }

    async fn pizzamat(
        &self,
        request: crate::pizzamat::Request,
        context: RequestContext<RoleServer>,
    ) -> Result<Value> {
        let _guard = tokio::select! {
            guard = self.gate.lock() => guard,
            _ = context.ct.cancelled() => return Err(eyre!("request cancelled")),
        };
        ensure!(!context.ct.is_cancelled(), "request cancelled");
        // Finish the bounded exchange and remove its private reply queue even if
        // the caller cancels after submission. Never replay order mutations.
        let mut reply = crate::pizzamat::transport::execute_with(
            &self.pizzamat_edi,
            &self.pizzamat,
            &request,
            self.dry_run,
        )
        .await?;
        // The reply is free text written by Pizzamat and its users.
        if let Some(message) = reply.get_mut("message") {
            bound_strings(message, MAX_REPLY_CHARS);
        }
        Ok(reply)
    }

    async fn music(
        &self,
        request: crate::music::Request,
        context: RequestContext<RoleServer>,
    ) -> Result<Value> {
        let _guard = tokio::select! {
            guard = self.gate.lock() => guard,
            _ = context.ct.cancelled() => return Err(eyre!("request cancelled")),
        };
        ensure!(!context.ct.is_cancelled(), "request cancelled");
        // MPD operations are bounded commands; finish the exchange before the
        // caller can observe cancellation, never replay a mutation.
        let mut reply = self
            .music
            .lock()
            .await
            .execute(&request, self.dry_run)
            .await
            .map(|outcome| outcome.json())
            .map_err(music_error)?;
        // Titles and stream names come from MPD and the played stream.
        bound_strings(&mut reply, MAX_FIELD_CHARS);
        Ok(reply)
    }

    async fn snapshot(
        &self,
        snapshot: Snapshot,
        context: RequestContext<RoleServer>,
    ) -> Result<Value> {
        if self.dry_run {
            return Ok(json!({"dry_run": true}));
        }
        let guard = tokio::select! {
            guard = self.gate.clone().lock_owned() => guard,
            _ = context.ct.cancelled() => return Err(eyre!("request cancelled")),
        };
        let options = self.mqtt.clone();
        let wait = self.wait;
        tokio::task::spawn_blocking(move || -> Result<Value> {
            let _guard = guard;
            ensure!(!context.ct.is_cancelled(), "request cancelled");
            let mut client = mqtt::connect_once(&options)
                .map_err(|error| redacted(error, "MQTT connection failed"))?;
            client.set_timeout(Duration::from_secs(5));
            let receiver = client.start_consuming();
            let topics = snapshot.topics();
            let result = (|| {
                client
                    .subscribe_many_same_qos(&topics, 0)
                    .map_err(|error| redacted(error, "MQTT subscription failed"))?;
                let deadline = std::time::Instant::now() + wait;
                let mut messages = std::collections::HashMap::new();
                let mut received = 0;
                while messages.len() < topics.len() && received < 512 {
                    ensure!(!context.ct.is_cancelled(), "request cancelled");
                    let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                    if remaining.is_zero() {
                        break;
                    }
                    match receiver.recv_timeout(remaining.min(Duration::from_millis(100))) {
                        Ok(Some(message)) => {
                            received += 1;
                            if !topics.iter().any(|topic| topic == message.topic())
                                || message.payload().len() > 4096
                            {
                                continue;
                            }
                            if let Ok(payload) = std::str::from_utf8(message.payload()) {
                                messages.insert(message.topic().to_string(), payload.to_string());
                            }
                        }
                        Ok(None) => return Err(eyre!("MQTT connection closed")),
                        Err(_) => ensure!(client.is_connected(), "MQTT connection closed"),
                    }
                }
                Ok(snapshot.decode(&messages))
            })();
            mqtt::disconnect(&client);
            result
        })
        .await
        .map_err(|_| eyre!("MQTT worker failed"))?
    }

    async fn send(
        &self,
        command: ControlCommand,
        context: RequestContext<RoleServer>,
    ) -> Result<Value> {
        let actions = command.expand(&self.smoothie_url)?;
        let count = actions.len();
        if self.dry_run {
            return Ok(json!({"dry_run": true, "actions": count, "submitted": false}));
        }
        let guard = tokio::select! {
            guard = self.gate.clone().lock_owned() => guard,
            _ = context.ct.cancelled() => return Err(eyre!("request cancelled")),
        };
        ensure!(!context.ct.is_cancelled(), "request cancelled");
        if actions
            .iter()
            .all(|action| matches!(action, Action::Publish { .. }))
        {
            let options = self.mqtt.clone();
            tokio::task::spawn_blocking(move || -> Result<()> {
                let _guard = guard;
                ensure!(!context.ct.is_cancelled(), "request cancelled");
                let mut client = mqtt::connect_once(&options)
                    .map_err(|error| redacted(error, "MQTT connection failed"))?;
                client.set_timeout(Duration::from_secs(5));
                let result = (|| {
                    for action in actions {
                        ensure!(
                            !context.ct.is_cancelled(),
                            "request cancelled; earlier actions may have been submitted"
                        );
                        if let Action::Publish {
                            topic,
                            payload,
                            retain,
                        } = action
                        {
                            mqtt::publish(&client, &topic, &payload, retain).map_err(|error| {
                                redacted(
                                    error,
                                    "MQTT publish failed; earlier actions may have been submitted",
                                )
                            })?;
                        }
                    }
                    Ok(())
                })();
                mqtt::disconnect(&client);
                result
            })
            .await
            .map_err(|_| eyre!("MQTT worker failed"))??;
        } else {
            let _guard = guard;
            for action in actions {
                ensure!(!context.ct.is_cancelled(), "request cancelled");
                let Action::Http { url, body } = action else {
                    return Err(eyre!("unsupported mixed transport operation"));
                };
                let response = self
                    .http
                    .post(url)
                    .header("Content-Type", "text/plain; charset=utf-8")
                    .body(body)
                    .send()
                    .await
                    .map_err(|error| redacted(error, "device HTTP request failed"))?;
                ensure!(
                    response.status().is_success(),
                    "device HTTP command rejected"
                );
            }
        }
        Ok(json!({"dry_run": false, "actions": count, "submitted": true}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreign_text_is_bounded_and_loses_control_characters() {
        assert_eq!(
            bounded_text("alice: pizza\r\n\u{1b}[31mbob\u{7}: pasta\t", 100),
            "alice: pizza\n[31mbob: pasta"
        );
        let long = bounded_text(&"ä".repeat(5000), MAX_REPLY_CHARS);
        assert!(long.starts_with("ää") && long.ends_with(" […truncated]"));
        assert_eq!(long.chars().count(), MAX_REPLY_CHARS + 13);
        let mut status = json!({"title": "x".repeat(400), "volume": 40});
        bound_strings(&mut status, MAX_FIELD_CHARS);
        assert_eq!(status["title"].as_str().unwrap().len(), 300 + 15);
        assert_eq!(status["volume"], 40);
    }
}
