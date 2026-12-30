#![cfg(feature = "mcp")]

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn real_stdio_keeps_warnings_and_paho_trace_off_the_protocol_stream() {
    let mut child = ChildGuard(
        Command::new(env!("CARGO_BIN_EXE_subraumctl"))
            // Nothing listens on port 1: a paho client is created, no IO follows.
            .args([
                "--quiet",
                "--broker",
                "tcp://127.0.0.1:1",
                "mcp",
                "--config",
            ])
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/mcp-warnings.toml"
            ))
            .env("RUST_LOG", "off")
            // paho would write its trace to stdout, into the protocol stream.
            .env("MQTT_C_CLIENT_TRACE", "ON")
            .env("MQTT_C_CLIENT_TRACE_LEVEL", "PROTOCOL")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let stdout = child.0.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            if tx.send(line.unwrap()).is_err() {
                break;
            }
        }
    });
    let mut stdin = child.0.stdin.take().unwrap();
    writeln!(
        stdin,
        "{}",
        json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": "2025-11-25", "capabilities": {},
                "clientInfo": {"name": "stdio-test", "version": "1"}
            }
        })
    )
    .unwrap();
    let response: Value =
        serde_json::from_str(&rx.recv_timeout(Duration::from_secs(5)).unwrap()).unwrap();
    assert_eq!(response["result"]["serverInfo"]["name"], "subraumctl");
    writeln!(
        stdin,
        "{}",
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"})
    )
    .unwrap();
    writeln!(
        stdin,
        "{}",
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})
    )
    .unwrap();
    let response: Value =
        serde_json::from_str(&rx.recv_timeout(Duration::from_secs(5)).unwrap()).unwrap();
    assert_eq!(response["id"], 2);
    let names: Vec<_> = response["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "alert_led",
            "climate_history",
            "climate_status",
            "heizung_rooms",
            "heizung_status",
            "music_stations",
            "music_status",
            "outlet",
            "pizzamat_list",
            "pizzamat_services",
            "power_history",
            "power_status",
            #[cfg(feature = "user")]
            "presence_list",
            "publish",
            "smoothiesaur_status",
            "status",
            #[cfg(feature = "strichliste")]
            "strichliste_balance",
            #[cfg(feature = "strichliste")]
            "strichliste_rank",
            "white_light_cells",
            "white_light_status"
        ]
    );
    writeln!(
        stdin,
        "{}",
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "status"}})
    )
    .unwrap();
    let response: Value =
        serde_json::from_str(&rx.recv_timeout(Duration::from_secs(10)).unwrap()).unwrap();
    assert_eq!(response["id"], 3);
    assert_eq!(response["result"]["isError"], true);
    drop(stdin);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        assert!(Instant::now() < deadline, "MCP did not exit on EOF");
        std::thread::sleep(Duration::from_millis(10));
    }
    reader.join().unwrap();
    assert!(rx.try_recv().is_err(), "unexpected stdout output");
    let mut stderr = String::new();
    child
        .0
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();
    assert!(stderr.contains("'outlet' is write-enabled: this is dangerous and might break things"));
    assert!(stderr.contains("'publish' is write-enabled: ANY MQTT topic and payload"));
    assert!(stderr.contains("'dmx' is write-only; permission 'r' disables it"));
    assert_eq!(stderr.lines().count(), 3, "{stderr}");
}

#[test]
fn missing_config_fails_before_writing_protocol_output() {
    let output = Command::new(env!("CARGO_BIN_EXE_subraumctl"))
        .args(["mcp", "--config"])
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/Cargo.toml/missing-config.toml"
        ))
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("failed to read MCP config"));
}
