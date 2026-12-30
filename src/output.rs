//! Human and JSON output helpers.
//!
//! Data goes to stdout; tracing logs go to stderr. `--quiet` suppresses human
//! output but not JSON.

use eyre::Result;
use serde_json::json;

use crate::action::Action;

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

pub fn print_action(action: &Action, json: bool, quiet: bool) -> Result<()> {
    if json {
        let value = match action {
            Action::Publish {
                topic,
                payload,
                retain,
            } => json!({
                "transport": "mqtt",
                "topic": topic,
                "payload": payload,
                "retain": retain,
            }),
            Action::Http { url, body } => json!({
                "transport": "http",
                "url": url,
                "body": body,
            }),
        };
        println!("{}", serde_json::to_string(&value)?);
    } else if !quiet {
        match action {
            Action::Publish { .. } => println!("publish {}", action.describe()),
            Action::Http { .. } => println!("send {}", action.describe()),
        }
    }
    Ok(())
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

pub fn print_decoded(topic: &str, text: &str, json: bool, quiet: bool) -> Result<()> {
    if json {
        println!(
            "{}",
            serde_json::to_string(&json!({
                "topic": topic,
                "decoded": text,
            }))?
        );
    } else if !quiet {
        println!("{text}");
    }
    Ok(())
}

pub fn print_info(text: &str, json: bool, quiet: bool) -> Result<()> {
    if json {
        println!(
            "{}",
            serde_json::to_string(&json!({
                "info": text,
            }))?
        );
    } else if !quiet {
        println!("{text}");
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
}
