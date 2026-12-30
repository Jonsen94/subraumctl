//! Run the real CLI against the in-process MQTT broker fixture.
use std::process::{Command, Output};

#[path = "common/mqtt.rs"]
mod mqtt;
use mqtt::{Broker, Config, Published};

fn cli(broker: &Broker, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_subraumctl"))
        .args(["--broker", &broker.url, "--connect-timeout", "3"])
        .args(args)
        .env_remove("SUBRAUMCTL_BROKER")
        .output()
        .unwrap()
}

#[test]
fn publish_reaches_the_broker() {
    let broker = Broker::start(Config::default());
    let output = cli(&broker, &["publish", "test/topic", "hello"]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        broker.published(),
        [Published {
            topic: "test/topic".into(),
            payload: "hello".into(),
            retain: false,
        }]
    );
}

#[test]
fn retained_messages_sent_with_the_suback_are_not_lost() {
    let broker = Broker::start(Config {
        retained: vec![("heimdallr/alert/condition".into(), "green".into())],
        ..Config::default()
    });
    let output = cli(&broker, &["--wait", "2", "status"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{output:?}");
    assert!(stdout.contains("Green"), "{stdout}");
}

#[test]
fn refused_subscriptions_and_websocket_brokers_fail_clearly() {
    let broker = Broker::start(Config {
        refuse_subscribe: true,
        ..Config::default()
    });
    let output = cli(&broker, &["--wait", "1", "subscribe", "x"]);
    assert!(!output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("failed to subscribe"));

    let output = Command::new(env!("CARGO_BIN_EXE_subraumctl"))
        .args(["--broker", "ws://127.0.0.1:1", "status"])
        .output()
        .unwrap();
    // Errors are one plain line and exit 1; the full report needs -v.
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("WebSocket brokers are not supported"));
    assert!(stderr.starts_with("subraumctl: ") && stderr.trim_end().lines().count() == 1);
    assert!(!stderr.contains('\x1b'), "{stderr}");
}

#[test]
fn lost_connections_and_empty_reads_exit_non_zero() {
    // A watch must not exit 0 when the broker goes away.
    let broker = Broker::start(Config {
        drop_after_subscribe: true,
        ..Config::default()
    });
    let output = cli(&broker, &["alert", "led", "--watch"]);
    assert!(!output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("broker was lost"));

    let broker = Broker::start(Config::default());
    let output = cli(&broker, &["--wait", "1", "subscribe", "nothing/here"]);
    assert!(!output.status.success(), "{output:?}");

    // Out-of-range waits are usage errors, not panics or hangs.
    for wait in ["0", "18446744073709551615"] {
        let output = cli(&broker, &["--wait", wait, "--dry-run", "subscribe", "x"]);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
    }
}
