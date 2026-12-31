use super::tests::start;
use super::*;
use clap::Parser;
use serde_json::json;
use std::{sync::Arc, time::Duration};

#[tokio::test]
async fn only_the_list_is_exposed_and_no_permission_adds_a_login() {
    tokio::time::timeout(Duration::from_secs(10), async {
        for permission in [None, Some("r"), Some("w"), Some("x")] {
            let global = crate::cli::Cli::try_parse_from([
                "subraumctl",
                "--dry-run",
                "--user",
                "alice",
                "mcp",
                "--presence-amqp-url",
                "invalid://PRIVATE:SECRET@invalid",
            ])
            .unwrap()
            .resolved_global();
            let config: Config = permission
                .map(|p| toml::from_str(&format!("[tools]\npresence = '{p}'")).unwrap())
                .unwrap_or_default();
            // "w" is accepted but grants nothing: the group has no write tools.
            assert!(!config.allows(Group::Presence, Access::Write));
            let mut server = McpServer::new(config);
            tools::register(
                &mut server,
                Arc::new(backend::DeviceBackend::new(&global).unwrap()),
            )
            .unwrap();
            let (mut client, task) = start(server);
            client.initialize().await;
            let list = client.request("tools/list", json!({})).await;
            let names: Vec<&str> = list["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|tool| tool["name"].as_str().unwrap())
                .filter(|name| name.starts_with("presence"))
                .collect();
            let enabled = permission != Some("x");
            assert_eq!(
                names,
                if enabled {
                    vec!["presence_list"]
                } else {
                    vec![]
                }
            );
            let response = client
                .request(
                    "tools/call",
                    json!({"name": "presence_list", "arguments": {}}),
                )
                .await;
            if enabled {
                let result = &response["result"]["structuredContent"];
                assert_eq!(result["dry_run"], true, "{response}");
                assert_eq!(
                    result["payload"],
                    json!({"cmd": "ul", "args": null, "user": "alice"})
                );
                assert!(!response.to_string().contains("SECRET"));
            } else {
                assert_eq!(response["error"]["code"], -32601);
            }
            for name in ["presence_login", "presence_logout", "presence_eta"] {
                let response = client
                    .request("tools/call", json!({"name": name, "arguments": {}}))
                    .await;
                assert_eq!(response["error"]["code"], -32601);
            }
            drop(client);
            task.await.unwrap();
        }
    })
    .await
    .unwrap();
}
