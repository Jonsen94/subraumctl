//! Human and JSON output helpers.
//!
//! Data goes to stdout; tracing logs go to stderr. `--quiet` suppresses human
//! output but not JSON.

use eyre::Result;
use serde_json::{Value, json};

/// One-line error for stderr: `subraumctl: <message>: <cause>: …`.
///
/// A cause is skipped when the message above it already quotes it.
pub fn error_line(report: &eyre::Report, color: bool) -> String {
    let mut message = String::new();
    for cause in report.chain() {
        let cause = cause.to_string().replace(['\n', '\r'], " ");
        let cause = cause.trim();
        if cause.is_empty() || message.contains(cause) {
            continue;
        }
        if !message.is_empty() {
            message.push_str(": ");
        }
        message.push_str(cause);
    }
    if color {
        format!("\x1b[1;31m{}:\x1b[0m {message}", crate::APP_NAME)
    } else {
        format!("{}: {message}", crate::APP_NAME)
    }
}

/// One previewed wire action. Every `--dry-run` prints exactly this shape and
/// sends nothing.
///
/// Text: `dry-run: <transport> <action> <target> [<payload>]`.
/// JSON: `{"dry_run":true,"transport":…,"action":…,"target":…,"payload":…}`,
/// with `"retain"` added for MQTT publishes.
#[derive(Clone, Debug, PartialEq)]
pub struct DryRun {
    transport: &'static str,
    action: &'static str,
    target: String,
    payload: Value,
    retain: Option<bool>,
}

impl DryRun {
    fn new(transport: &'static str, action: &'static str, target: String, payload: Value) -> Self {
        Self {
            transport,
            action,
            target,
            payload,
            retain: None,
        }
    }

    pub fn mqtt_publish(topic: &str, payload: &str, retain: bool) -> Self {
        Self {
            retain: Some(retain),
            ..Self::new("mqtt", "publish", topic.into(), json!(payload))
        }
    }

    pub fn mqtt_subscribe(topic: &str) -> Self {
        Self::new("mqtt", "subscribe", topic.into(), Value::Null)
    }

    /// `method` is the HTTP method; credentials in the URL are not shown.
    pub fn http(method: &'static str, url: &str, payload: Value) -> Self {
        Self::new("http", method, redact_url(url), payload)
    }

    /// The target is `<exchange>/<routing key>`, never the broker URL.
    pub fn amqp(exchange: &str, routing_key: &str, payload: Value) -> Self {
        Self::new(
            "amqp",
            "publish",
            format!("{exchange}/{routing_key}"),
            payload,
        )
    }

    /// A change to a local file: `change` is what would be written.
    pub fn file(path: &std::path::Path, change: &str) -> Self {
        Self::new("file", "write", path.display().to_string(), json!(change))
    }

    pub fn mpd(address: &str, command: &str) -> Self {
        Self::new("mpd", "command", address.into(), json!(command))
    }

    /// A plain TCP connection to `host:port` that sends nothing.
    pub fn tcp_connect(address: &str) -> Self {
        Self::new("tcp", "connect", address.into(), Value::Null)
    }

    /// A program run on this computer; `arguments` is its command line
    /// after the program name.
    pub fn local(program: &str, arguments: &str) -> Self {
        Self::new("local", "exec", program.into(), json!(arguments))
    }

    pub fn json(&self) -> Value {
        let mut value = json!({
            "dry_run": true,
            "transport": self.transport,
            "action": self.action,
            "target": self.target,
            "payload": self.payload,
        });
        if let Some(retain) = self.retain {
            value["retain"] = json!(retain);
        }
        value
    }

    pub fn text(&self) -> String {
        let mut text = format!("dry-run: {} {}", self.transport, self.action);
        if self.retain == Some(true) {
            text.push_str(" (retain)");
        }
        text.push(' ');
        text.push_str(&self.target);
        match &self.payload {
            Value::Null => {}
            Value::String(payload) => {
                text.push(' ');
                text.push_str(payload);
            }
            payload => {
                text.push(' ');
                text.push_str(&payload.to_string());
            }
        }
        text
    }

    pub fn print(&self, json: bool, quiet: bool) -> Result<()> {
        if json {
            println!("{}", self.json());
        } else if !quiet {
            println!("{}", self.text());
        }
        Ok(())
    }
}

/// Text from a server or another user, safe to print on a terminal: control
/// characters are escaped, everything else (umlauts, emoji) is kept.
pub fn escape_control(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        if character.is_control() {
            escaped.extend(character.escape_default());
        } else {
            escaped.push(character);
        }
    }
    escaped
}

/// [`escape_control`] for multi-line replies: line breaks are kept.
pub fn escape_control_lines(text: &str) -> String {
    text.lines()
        .map(escape_control)
        .collect::<Vec<_>>()
        .join("\n")
}

/// The URL without user name and password.
pub fn redact_url(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(mut parsed) => {
            let _ = parsed.set_username("");
            let _ = parsed.set_password(None);
            parsed.to_string()
        }
        Err(_) => "<invalid URL>".into(),
    }
}

pub fn print_published(
    topic: &str,
    payload: &str,
    retain: bool,
    json: bool,
    quiet: bool,
) -> Result<()> {
    if json {
        println!(
            "{}",
            serde_json::to_string(&json!({
                "transport": "mqtt",
                "topic": topic,
                "payload": payload,
                "retain": retain,
                "status": "sent",
            }))?
        );
    } else if !quiet {
        println!("published {topic}: {payload}");
    }
    Ok(())
}

pub fn print_http_sent(url: &str, body: &str, json: bool, quiet: bool) -> Result<()> {
    if json {
        println!(
            "{}",
            serde_json::to_string(&json!({
                "transport": "http",
                "url": url,
                "body": body,
                "status": "sent",
            }))?
        );
    } else if !quiet {
        println!("sent {} to {url}", body.trim_end());
    }
    Ok(())
}

pub fn print_message(topic: &str, payload: &str, json: bool, quiet: bool) -> Result<()> {
    if json {
        println!(
            "{}",
            serde_json::to_string(&json!({
                "topic": topic,
                "payload": payload,
            }))?
        );
    } else if !quiet {
        println!("{topic} {payload}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use eyre::WrapErr;

    #[test]
    fn errors_are_one_line_with_the_cause_chain() {
        let report = Err::<(), _>(std::io::Error::other("disk on fire"))
            .wrap_err("failed to read payload file x")
            .unwrap_err();
        assert_eq!(
            error_line(&report, false),
            "subraumctl: failed to read payload file x: disk on fire"
        );
        let quoted = Err::<(), _>(std::io::Error::other("inner"))
            .wrap_err("outer: inner")
            .unwrap_err();
        assert_eq!(error_line(&quoted, false), "subraumctl: outer: inner");
        assert!(error_line(&quoted, true).starts_with("\x1b[1;31msubraumctl:\x1b[0m "));
    }

    #[test]
    fn only_control_characters_are_escaped() {
        assert_eq!(
            escape_control("Käse 🍕\x1b[31m\n\u{9b}"),
            "Käse 🍕\\u{1b}[31m\\n\\u{9b}"
        );
    }

    #[test]
    fn dry_runs_share_one_text_and_json_shape() {
        let publish = DryRun::mqtt_publish("a/b", "on", true);
        assert_eq!(publish.text(), "dry-run: mqtt publish (retain) a/b on");
        assert_eq!(
            publish.json(),
            json!({"dry_run": true, "transport": "mqtt", "action": "publish",
                "target": "a/b", "payload": "on", "retain": true})
        );
        let http = DryRun::http("POST", "http://user:secret@host/x", json!({"value": 1}));
        assert_eq!(
            http.text(),
            r#"dry-run: http POST http://host/x {"value":1}"#
        );
        assert_eq!(
            DryRun::mqtt_subscribe("a/#").json(),
            json!({"dry_run": true, "transport": "mqtt", "action": "subscribe",
                "target": "a/#", "payload": null})
        );
        assert_eq!(
            DryRun::local("pactl", "-s tcp:gretel list sinks").text(),
            "dry-run: local exec pactl -s tcp:gretel list sinks"
        );
        assert_eq!(
            DryRun::amqp("cmd", "heizung", json!({"args": "get hack"})).text(),
            r#"dry-run: amqp publish cmd/heizung {"args":"get hack"}"#
        );
    }
}
