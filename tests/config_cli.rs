//! The `config` command and the configuration file under a dry run. Nothing
//! connects.
#![cfg(feature = "config")]

use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::Value;

/// A config file path in a fresh directory under the system temp dir.
fn config_path(name: &str) -> PathBuf {
    let directory = std::env::temp_dir().join(format!(
        "subraumctl-config-cli-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&directory);
    directory.join("subraumctl").join("config.toml")
}

fn run(path: &PathBuf, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_subraumctl"))
        .arg("--config-file")
        .arg(path)
        .args(args)
        .env_remove("SUBRAUMCTL_NO_CONFIG")
        .env_remove("SUBRAUMCTL_BROKER")
        .env_remove("SUBRAUMCTL_MQTT_KEEP_ALIVE")
        .env_remove("SUBRAUMCTL_PASSWORD")
        .output()
        .unwrap()
}

fn stdout(path: &PathBuf, args: &[&str]) -> String {
    let output = run(path, args);
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn set_show_and_unset_round_trip_through_the_file() {
    let path = config_path("round-trip");
    assert_eq!(
        stdout(&path, &["config", "path"]).trim(),
        path.to_str().unwrap()
    );

    // A dry run and a rejected value write nothing.
    let preview = stdout(&path, &["--dry-run", "config", "set", "keep-alive", "30"]);
    assert_eq!(
        preview.trim(),
        format!("dry-run: file write {} keep-alive = 30", path.display())
    );
    let invalid = run(&path, &["config", "set", "keep-alive", "0"]);
    assert_eq!(invalid.status.code(), Some(1));
    assert!(stderr(&invalid).contains("keep-alive: invalid value '0'"));
    let unknown = run(&path, &["config", "set", "keep-alife", "30"]);
    assert!(stderr(&unknown).contains("unknown option 'keep-alife'"));
    assert!(!path.exists());

    stdout(&path, &["config", "set", "keep-alive", "30"]);
    stdout(&path, &["config", "set", "password", "hunter2"]);
    stdout(&path, &["config", "set", "tui.view", "audio"]);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "keep-alive = 30\npassword = \"hunter2\"\n\n[tui]\nview = \"audio\"\n"
    );

    // Flag > file > default, and the password never appears.
    let shown = stdout(&path, &["--json", "--wait", "9", "config", "show"]);
    assert!(!shown.contains("hunter2"));
    let rows: Vec<Value> = shown
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let row = |key: &str| {
        let row = rows.iter().find(|row| row["key"] == key).unwrap();
        (
            row["value"].as_str().unwrap().to_owned(),
            row["source"].as_str().unwrap().to_owned(),
        )
    };
    assert_eq!(row("wait"), ("9".into(), "flag".into()));
    assert_eq!(row("keep-alive"), ("30".into(), "file".into()));
    assert_eq!(row("connect-timeout"), ("5".into(), "default".into()));
    assert_eq!(row("tui.view"), ("audio".into(), "file".into()));
    assert_eq!(row("password"), ("********".into(), "file".into()));
    let text = stdout(&path, &["config", "show"]);
    assert!(
        text.contains("keep-alive") && !text.contains("hunter2"),
        "{text}"
    );

    stdout(&path, &["config", "unset", "tui.view"]);
    assert_eq!(
        run(&path, &["config", "unset", "tui.view"]).status.code(),
        Some(1)
    );
    assert!(!std::fs::read_to_string(&path).unwrap().contains("view"));
}

#[test]
fn a_broken_file_stops_commands_but_can_be_repaired() {
    let path = config_path("broken");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    // A key this build has no option for is skipped with a warning: the
    // same file serves builds with other features.
    std::fs::write(&path, "brokr = \"tcp://x:1\"\n").unwrap();
    let warned = run(&path, &["--dry-run", "status"]);
    assert_eq!(warned.status.code(), Some(0));
    assert!(
        stderr(&warned).contains(&format!(
            "warning: config file {}: brokr is not an option of this build",
            path.display()
        )),
        "{warned:?}"
    );
    assert!(stderr(&run(&path, &["--quiet", "--dry-run", "status"])).is_empty());

    std::fs::write(&path, "keep-alive = 0\n").unwrap();
    let failed = run(&path, &["--dry-run", "status"]);
    assert_eq!(failed.status.code(), Some(2));
    assert!(
        stderr(&failed).contains(&format!("config file {}: keep-alive: ", path.display())),
        "{failed:?}"
    );
    assert_eq!(run(&path, &["config", "show"]).status.code(), Some(1));
    stdout(&path, &["config", "unset", "keep-alive"]);
    stdout(&path, &["--dry-run", "status"]);
    // --no-config ignores even a file named on the command line.
    std::fs::write(&path, "nonsense").unwrap();
    stdout(&path, &["--no-config", "--dry-run", "status"]);
}

#[cfg(feature = "user")]
#[test]
fn the_user_from_the_file_is_sent_unless_a_flag_or_variable_names_another() {
    let path = config_path("user");
    stdout(&path, &["config", "set", "user", "joni"]);
    let payload = |envs: &[(&str, &str)], args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_subraumctl"))
            .arg("--config-file")
            .arg(&path)
            .args(["--dry-run", "--json"])
            .args(args)
            .args(["audio", "mute", "hack"])
            .env_remove("SUBRAUMCTL_USER")
            .env_remove("SUBRAUMCTL_NO_CONFIG")
            .envs(envs.iter().copied())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let value: Value = serde_json::from_slice(&output.stdout).unwrap();
        value["payload"].as_str().unwrap().to_owned()
    };
    assert_eq!(payload(&[], &[]), r#"{"args":"hack","user":"joni"}"#);
    assert_eq!(
        payload(&[("SUBRAUMCTL_USER", "env")], &[]),
        r#"{"args":"hack","user":"env"}"#
    );
    assert_eq!(
        payload(&[("SUBRAUMCTL_USER", "env")], &["--user", "flag"]),
        r#"{"args":"hack","user":"flag"}"#
    );
}
