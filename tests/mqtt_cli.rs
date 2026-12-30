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
