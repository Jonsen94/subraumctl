//! `network status` against loopback: its output and exit statuses.
#![cfg(feature = "netdetect")]

#[path = "common/binary.rs"]
mod binary;

use std::net::TcpListener;
use std::process::Output;

use serde_json::Value;

fn network_status(args: &[&str]) -> Output {
    binary::subraumctl()
        // Where the tests run must not decide them: the checks of this
        // computer's own router and WiFi are off unless a test asks.
        .args(["--network-ssid", "", "--network-gateway-mac", ""])
        .args(["--json", "network", "status"])
        .args(args)
        .env_remove("SUBRAUMCTL_NETWORK_PROBE")
        .env_remove("SUBRAUMCTL_NETWORK_SSID")
        .env_remove("SUBRAUMCTL_NETWORK_GATEWAY_MAC")
        .env_remove("SUBRAUMCTL_NETWORK_TIMEOUT")
        .output()
        .unwrap()
}

fn json(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn the_exit_status_tells_inside_from_outside() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let open = listener.local_addr().unwrap().to_string();
    let closed = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().to_string()
    };

    // The broker is the default target.
    let inside = network_status(&["--broker", &format!("tcp://{open}")]);
    assert_eq!(inside.status.code(), Some(0), "{inside:?}");
    let value = json(&inside);
    assert_eq!(value["network"], "inside");
    assert_eq!(value["answered"], open.as_str());
    assert!(value["ssid"].is_null() && value["elapsed_ms"].is_u64());
    // Reached, but neither the router nor the WiFi was looked at.
    assert!(value["gateway"].is_null());
    assert_eq!(value["present"], false);

    let outside = network_status(&["--network-probe", &closed]);
    assert_eq!(outside.status.code(), Some(3), "{outside:?}");
    assert_eq!(json(&outside)["network"], "outside");
    assert!(outside.stderr.is_empty(), "{outside:?}");

    let off = network_status(&["--network-probe", &open, "--no-network-detect"]);
    assert_eq!(off.status.code(), Some(4), "{off:?}");
    assert_eq!(json(&off)["network"], "unknown");
}

#[test]
fn a_dry_run_lists_the_probes_without_connecting() {
    let output = network_status(&[
        "--dry-run",
        "--network-probe",
        "a.invalid:1,b.invalid:2",
        "--network-ssid",
        "subraum",
    ]);
    assert!(output.status.success(), "{output:?}");
    let lines: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let targets: Vec<&str> = lines
        .iter()
        .map(|line| line["target"].as_str().unwrap())
        .collect();
    assert_eq!(targets, ["a.invalid:1", "b.invalid:2", "nmcli"]);
    assert_eq!(lines[0]["transport"], "tcp");
    assert_eq!(lines[0]["action"], "connect");
}
