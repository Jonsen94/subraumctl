//! Pizzamat commands over the shared EDI transport.

use eyre::{Result, ensure, eyre};
use serde_json::{Value, json};

use super::{Options, Request};
use subraumctl_edi::{Call, Client, Reply, Service};

const SERVICE: Service = Service {
    label: "Pizzamat",
    max_reply_bytes: 1024 * 1024,
    unrouted_hint: "check server and debug mode",
    recheck: "check orders before retrying",
};

/// A lazily connecting client that keeps its connection between requests.
pub fn client(options: &Options) -> Client {
    Client::new(SERVICE, options.amqp_url.clone(), options.timeout)
}

/// One request on its own connection, for one-shot callers.
pub async fn execute(options: &Options, request: &Request, dry_run: bool) -> Result<Value> {
    let client = client(options);
    let result = execute_with(&client, options, request, dry_run).await;
    client.close().await;
    result
}

/// Dry runs perform no I/O. Requests are never retried once published.
pub async fn execute_with(
    client: &Client,
    options: &Options,
    request: &Request,
    dry_run: bool,
) -> Result<Value> {
    let command = request.command(options.debug);
    if dry_run {
        return Ok(
            json!({"dry_run": true, "submitted": false, "command": command,
            "user": request.user, "args": request.args}),
        );
    }
    let reply = client
        .request(Call {
            routing_key: &command,
            payload: &|source| request.payload(options.debug, source),
            expect_reply: true,
        })
        .await?;
    let message = decode(reply)?;
    Ok(json!({"dry_run": false, "submitted": true,
        "command": command, "message": message}))
}

// Pizzamat's Rust EDI echoes the reply address as `user`.
fn decode(reply: Option<Reply>) -> Result<String> {
    let reply = reply.ok_or_else(|| eyre!("Pizzamat reply missing"))?;
    ensure!(
        reply.user.as_deref() == Some(reply.routing_key.as_str()),
        "unexpected Pizzamat reply destination"
    );
    Ok(reply.message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_reply(bytes: &[u8], destination: &str) -> Result<String> {
        let known = [destination.to_string()];
        decode(Some(subraumctl_edi::decode_reply(
            &SERVICE,
            bytes,
            "msg",
            destination,
            &known,
        )?))
    }

    #[test]
    fn edi_reply_is_scoped_and_only_message_is_returned() {
        let reply = br#"{"msg":"alice: pizza","user":"subraumctl.send.test","data":null}"#;
        assert_eq!(
            decode_reply(reply, "subraumctl.send.test").unwrap(),
            "alice: pizza"
        );
        assert!(decode_reply(reply, "other").is_err());
        assert!(decode_reply(br#"{"user":"other"}"#, "other").is_err());
        assert!(decode_reply(b"not json", "other").is_err());
    }
}
