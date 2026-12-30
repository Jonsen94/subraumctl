//! Soundboard commands over the shared EDI transport.

use eyre::{Result, eyre};

use super::{MAX_REPLY_BYTES, MAX_RESULTS, Options, Request, Response, validate_text};
use subraumctl_edi::{Call, Client, Service};

const SERVICE: Service = Service {
    label: "soundboard",
    max_reply_bytes: MAX_REPLY_BYTES,
    unrouted_hint: "check service",
    recheck: "do not retry blindly",
};

/// A lazily connecting client that keeps its connection between requests.
pub fn client(options: &Options) -> Client {
    Client::new(SERVICE, options.amqp_url.clone(), options.timeout)
}

/// One request on its own connection, for one-shot callers.
pub async fn execute(options: &Options, request: &Request, dry_run: bool) -> Result<Response> {
    let client = client(options);
    let result = execute_with(&client, options, request, dry_run).await;
    client.close().await;
    result
}

/// Execute once, without retries. Dry runs perform no I/O, even with invalid options.
/// Search waits for one bounded EDI JSON `msg` string; Play waits only for a
/// mandatory publisher confirmation. Errors never include backend text or URLs.
pub async fn execute_with(
    client: &Client,
    options: &Options,
    request: &Request,
    dry_run: bool,
) -> Result<Response> {
    if dry_run {
        return Ok(Response::DryRun {
            command: request.command(),
            args: request.args().to_owned(),
        });
    }
    let reply = client
        .request(Call {
            routing_key: request.command(),
            payload: &|source| request.payload(&options.user, source),
            expect_reply: request.read_only(),
        })
        .await?;
    match reply {
        Some(reply) => decode_matches(&reply.message),
        None => Ok(Response::PlayPublished),
    }
}

fn decode_matches(message: &str) -> Result<Response> {
    let mut matches = Vec::new();
    let mut truncated = false;
    for (index, line) in message
        .lines()
        .filter(|line| !line.trim().is_empty())
        .enumerate()
    {
        // sobfind prefixes its results with a summary, not a sample name.
        if index == 0
            && line
                .trim()
                .strip_prefix("Matched ")
                .and_then(|text| text.strip_suffix(" files:"))
                .is_some_and(|count| {
                    !count.is_empty() && count.bytes().all(|byte| byte.is_ascii_digit())
                })
        {
            continue;
        }
        if matches.len() == MAX_RESULTS {
            truncated = true;
            break;
        }
        // Keep literal names (including surrounding spaces) playable through
        // Request::play, and reject terminal controls or oversized names.
        validate_text(line).map_err(|_| eyre!("invalid soundboard sample in reply"))?;
        matches.push(line.to_owned());
    }
    Ok(Response::Search { matches, truncated })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const DESTINATION: &str = "subraumctl.send.test";

    fn decode_message(message: &str) -> Result<Response> {
        let bytes = json!({"user": "subraumctl", "msg": message, "data": "PRIVATE"}).to_string();
        decode_reply(bytes.as_bytes(), "msg", DESTINATION, DESTINATION)
    }

    fn decode_reply(
        bytes: &[u8],
        exchange: &str,
        route: &str,
        destination: &str,
    ) -> Result<Response> {
        let known = [destination.to_string()];
        decode_matches(
            &subraumctl_edi::decode_reply(&SERVICE, bytes, exchange, route, &known)?.message,
        )
    }

    #[test]
    fn matches_are_literal_lines_and_empty_lines_are_skipped() {
        assert_eq!(
            decode_message("\n a  sample \r\n\n\r\nother\n  \n").unwrap(),
            Response::Search {
                matches: vec![" a  sample ".into(), "other".into()],
                truncated: false,
            }
        );
        assert_eq!(
            decode_message("").unwrap(),
            Response::Search {
                matches: vec![],
                truncated: false,
            }
        );
    }

    #[test]
    fn search_summary_is_not_a_playable_sample() {
        for message in [
            "Matched 2 files:\nfirst\nsecond\n",
            "\r\nMatched 2 files:\r\nfirst\r\nsecond\r\n",
        ] {
            assert_eq!(
                decode_message(message).unwrap(),
                Response::Search {
                    matches: vec!["first".into(), "second".into()],
                    truncated: false,
                }
            );
        }
        assert_eq!(
            decode_message("Matched 0 files:\n").unwrap(),
            Response::Search {
                matches: vec![],
                truncated: false,
            }
        );
        // Only the leading numeric summary is special; preserve literal names.
        assert_eq!(
            decode_message("Matched n files:\nMatched 1 files:").unwrap(),
            Response::Search {
                matches: vec!["Matched n files:".into(), "Matched 1 files:".into()],
                truncated: false,
            }
        );
        let message = format!(
            "Matched {MAX_RESULTS} files:\n{}",
            "sample\n".repeat(MAX_RESULTS)
        );
        let Response::Search { matches, truncated } = decode_message(&message).unwrap() else {
            panic!("expected search result");
        };
        assert_eq!(matches.len(), MAX_RESULTS);
        assert!(!truncated);
    }

    #[test]
    fn reply_route_not_json_user_correlates_the_request() {
        for user in ["subraumctl", DESTINATION, "other"] {
            let bytes = json!({"user": user, "msg": "sample"}).to_string();
            assert!(decode_reply(bytes.as_bytes(), "msg", DESTINATION, DESTINATION).is_ok());
            assert!(decode_reply(bytes.as_bytes(), "msg", "other", DESTINATION).is_err());
            assert!(decode_reply(bytes.as_bytes(), "other", DESTINATION, DESTINATION).is_err());
        }
    }

    #[test]
    fn replies_are_bounded_and_extra_matches_are_visible() {
        for count in [MAX_RESULTS - 1, MAX_RESULTS, MAX_RESULTS + 1] {
            let message = "sample\n".repeat(count) + "\n  \n";
            let Response::Search { matches, truncated } = decode_message(&message).unwrap() else {
                panic!("expected search result");
            };
            assert_eq!(matches.len(), count.min(MAX_RESULTS));
            assert_eq!(truncated, count > MAX_RESULTS);
        }
        assert!(decode_message(&"x".repeat(super::super::MAX_ARGUMENT_BYTES)).is_ok());
        assert!(decode_message(&"x".repeat(super::super::MAX_ARGUMENT_BYTES + 1)).is_err());
        for message in ["a\tb", "a\0b", "a\u{1b}[31m"] {
            assert!(decode_message(message).is_err());
        }
        for bytes in [
            b"not JSON".as_slice(),
            b"{}",
            b"{\"msg\":null}",
            b"{\"msg\":[]}",
            b"\xff",
        ] {
            assert!(decode_reply(bytes, "msg", DESTINATION, DESTINATION).is_err());
        }
        // Whitespace makes otherwise valid JSON exactly the wire-size limit.
        let mut bytes = br#"{"msg":""}"#.to_vec();
        bytes.resize(MAX_REPLY_BYTES, b' ');
        assert!(decode_reply(&bytes, "msg", DESTINATION, DESTINATION).is_ok());
        bytes.push(b' ');
        assert!(decode_reply(&bytes, "msg", DESTINATION, DESTINATION).is_err());
        let error = decode_reply(b"PRIVATE", "msg", DESTINATION, DESTINATION).unwrap_err();
        assert!(!format!("{error:?}").contains("PRIVATE"));
    }

    #[tokio::test]
    async fn dry_runs_do_not_connect_or_validate_connection_options() {
        let options = Options {
            amqp_url: "invalid://PRIVATE:SECRET@invalid".into(),
            user: "subraumctl".into(),
            timeout: std::time::Duration::ZERO,
        };
        for request in [
            Request::search("a query").unwrap(),
            Request::play(" a  sample ").unwrap(),
        ] {
            let response = execute(&options, &request, true).await.unwrap();
            assert_eq!(
                response,
                Response::DryRun {
                    command: request.command(),
                    args: request.args().into(),
                }
            );
            assert!(!format!("{response:?}").contains("SECRET"));
        }
    }
}
