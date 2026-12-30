//! Dry runs of the presence commands. Nothing connects.
#![cfg(feature = "user")]

#[path = "common/binary.rs"]
mod binary;

use std::process::Output;

use serde_json::{Value, json};

fn run(args: &[&str]) -> Output {
    binary::subraumctl()
        .args(["--dry-run", "--json"])
        .args(args)
        .env_remove("SUBRAUMCTL_USER")
        .env("SUBRAUMCTL_PRESENCE_AMQP_URL", "invalid://PRIVATE")
        .output()
        .unwrap()
}

#[test]
fn commands_preview_the_edi_payload_with_the_literal_name() {
    let name = "Alice B.";
    for (args, command, wire) in [
        (vec!["login"], "login", Value::Null),
        (vec!["logout"], "logout", Value::Null),
        (vec!["list"], "ul", Value::Null),
        (vec!["ul"], "ul", Value::Null),
        (vec!["eta", "18:30"], "eta", json!("18:30")),
        (vec!["uneta"], "uneta", Value::Null),
    ] {
        let output = run(&[&["--user", name, "presence"], args.as_slice()].concat());
        assert!(output.status.success(), "{args:?}: {output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        let value: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(value["transport"], "amqp");
        assert_eq!(value["target"], format!("cmd/{command}"));
        assert_eq!(
            value["payload"],
            json!({"cmd": command, "args": wire, "user": name})
        );
        assert!(!value.to_string().contains("PRIVATE"));
    }
    assert_eq!(
        run(&["--user", name, "presence", "eta", "25:00"])
            .status
            .code(),
        Some(1)
    );
}

#[test]
fn only_the_list_runs_without_a_configured_name() {
    for args in [
        vec!["login"],
        vec!["logout"],
        vec!["eta", "18:30"],
        vec!["uneta"],
    ] {
        let output = run(&[&["presence"], args.as_slice()].concat());
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert!(output.stdout.is_empty());
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            error.contains("--user") && error.contains("SUBRAUMCTL_USER"),
            "{error}"
        );
    }
    let output = run(&["presence", "list"]);
    assert!(output.status.success());
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["payload"]["user"], "subraumctl");
}

#[test]
fn a_name_the_greeting_scripts_reject_still_logs_in_with_a_warning() {
    let output = run(&["--user", "Zoë", "presence", "login"]);
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("greeting scripts"));
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["payload"]["user"], "Zoë");
    // The list is not announced, so there is nothing to warn about.
    assert!(
        run(&["--user", "Zoë", "presence", "list"])
            .stderr
            .is_empty()
    );
}
