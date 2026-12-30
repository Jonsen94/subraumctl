//! Heating commands over the shared EDI transport.

use eyre::Result;
use serde_json::{Value, json};

use super::{Options, Request};
use subraumctl_edi::{Call, Client, Reply, Service};

const SERVICE: Service = Service {
    label: "heizung",
    max_reply_bytes: 4096,
    unrouted_hint: "check service",
    recheck: "check status before retrying",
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
    if dry_run {
        return Ok(
            json!({"dry_run": true, "submitted": false, "command": "heizung", "args": request.args()}),
        );
    }
    let reply = client
        .request(Call {
            routing_key: "heizung",
            payload: &|source| request.payload(&options.user, source),
            expect_reply: true,
        })
        .await?;
    let mut value = decode(reply, request)?;
    value["dry_run"] = json!(false);
    value["submitted"] = json!(true);
    Ok(value)
}

// Python EDI passes the caller's identity as `user`, separately from the
// route, so `user` is not compared with the reply address as Pizzamat does.
fn decode(reply: Option<Reply>, request: &Request) -> Result<Value> {
    let reply = reply.ok_or_else(|| eyre::eyre!("heizung reply missing"))?;
    request.decode(&reply.message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_reply(bytes: &[u8], exchange: &str, route: &str, request: &Request) -> Result<Value> {
        let known = ["subraumctl.send.test".to_string()];
        let reply = subraumctl_edi::decode_reply(&SERVICE, bytes, exchange, route, &known)?;
        decode(Some(reply), request)
    }

    #[test]
    fn replies_are_bounded_scoped_and_redacted() {
        let request = Request::get(vec![super::super::Room::Hack]).unwrap();
        let destination = "subraumctl.send.test";
        // Heating passes the original caller's identity to Python edi.emit.msg_reply.
        let reply = json!({"user": "subraumctl", "msg": "hack: 21.0, 00:01:02 remaining", "data": "PRIVATE"}).to_string();
        let decoded = decode_reply(reply.as_bytes(), "msg", destination, &request).unwrap();
        assert_eq!(decoded["rooms"][0]["remaining_seconds"], 62);
        assert!(!decoded.to_string().contains("PRIVATE"));
        assert!(decode_reply(reply.as_bytes(), "msg", "other", &request).is_err());
        assert!(decode_reply(reply.as_bytes(), "other", destination, &request).is_err());
        for reply in [b"not JSON".as_slice(), b"{}", &[b' '; 4097]] {
            assert!(decode_reply(reply, "msg", destination, &request).is_err());
        }
    }

    #[test]
    fn json_user_cannot_substitute_for_the_amqp_reply_route() {
        let request = Request::get(vec![super::super::Room::Hack]).unwrap();
        let destination = "subraumctl.send.test";
        let reply =
            json!({"user": destination, "msg": "hack: 21.0, 00:01:02 remaining"}).to_string();
        assert!(decode_reply(reply.as_bytes(), "msg", "subraumctl.send.other", &request).is_err());
        assert!(decode_reply(reply.as_bytes(), "msg", destination, &request).is_ok());
    }
}
