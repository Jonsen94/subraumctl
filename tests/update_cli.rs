//! The `update` command against a local stand-in for the GitHub API. Nothing
//! here contacts GitHub or installs anything.
#![cfg(feature = "self-update")]

#[path = "common/binary.rs"]
mod binary;

use std::process::Command;
use std::time::Duration;

use serde_json::{Value, json};

mod common;
use common::server;

const NEWER: &str = "0.1.0-gffffffffffff";

fn subraumctl() -> Command {
    binary::subraumctl()
}

#[test]
fn check_reports_the_release_published_last_and_remembers_it() {
    let version = subraumctl().arg("--version").output().unwrap();
    let version = String::from_utf8(version.stdout).unwrap();
    let version = version.trim().strip_prefix("subraumctl ").unwrap();
    // No assets: whatever this test binary is, nothing matches it.
    let releases = json!([
        {"tag_name": format!("v{version}"), "published_at": "2026-01-01T00:00:00Z", "assets": []},
        {"tag_name": format!("v{NEWER}"), "published_at": "2026-01-02T00:00:00Z", "assets": []},
    ]);
    let (options, server) = server(200, releases.to_string(), Duration::ZERO);
    let api = options.url.trim_end_matches("/query");
    let state = tempfile::tempdir().unwrap();

    let output = subraumctl()
        .args(["update", "--check", "--json", "--update-repo", "o/r"])
        .args(["--update-api-url", api])
        .env("XDG_STATE_HOME", state.path())
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["current"], version);
    assert_eq!(report["latest"], NEWER);
    assert_eq!(report["update_available"], true);
    assert_eq!(report["current_is_release"], true);
    assert_eq!(report["can_self_update"], false);
    assert_eq!(report["updated"], false);
    assert!(report["refusal"].is_string());
    let request = server.join().unwrap();
    assert!(request.starts_with("GET /repos/o/r/releases?per_page=10 "));
    let saved = std::fs::read_to_string(state.path().join("subraumctl/update.json")).unwrap();
    assert!(saved.contains(NEWER));
}

#[test]
fn dry_run_and_bad_sources_contact_nothing() {
    let output = subraumctl()
        .args(["--dry-run", "update", "--update-repo", "o/r"])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "dry-run: http GET https://api.github.com/repos/o/r/releases?per_page=10\n"
    );

    for source in [
        ["--update-repo", "not-a-repository"],
        ["--update-api-url", "http://api.github.com"],
    ] {
        let output = subraumctl()
            .args(["update", "--check"])
            .args(source)
            .output()
            .unwrap();
        assert!(!output.status.success(), "{source:?}");
    }
}
