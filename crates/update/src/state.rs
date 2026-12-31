//! The small state file that makes the TUI's start check run at most once a
//! day and remembers a skipped version.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::Check;

/// Automatic checks are at least this far apart.
pub const CHECK_INTERVAL_SECS: u64 = 24 * 60 * 60;

/// What is remembered between runs. A missing or unreadable file is the same
/// as an empty state: the next check simply runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// Unix time of the last successful check.
    pub last_check: Option<u64>,
    /// Version of the newest release seen by that check.
    pub latest: Option<String>,
    /// The version the user chose not to be offered again.
    pub skipped: Option<String>,
}

/// `$XDG_STATE_HOME/subraumctl/update.json`, falling back to
/// `~/.local/state/subraumctl/update.json`. `None` when neither variable is
/// usable.
pub fn state_path() -> Option<PathBuf> {
    path_from(std::env::var_os("XDG_STATE_HOME"), std::env::var_os("HOME"))
}

fn path_from(xdg_state_home: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    // The XDG specification says a relative `XDG_STATE_HOME` is invalid and
    // must be ignored.
    let state = xdg_state_home
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            home.filter(|home| !home.is_empty())
                .map(|home| PathBuf::from(home).join(".local").join("state"))
        })?;
    Some(state.join("subraumctl").join("update.json"))
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

impl State {
    pub fn load(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            return Self::default();
        };
        let text = |key: &str| value[key].as_str().map(str::to_owned);
        Self {
            last_check: value["last_check_unix"].as_u64(),
            latest: text("latest_version"),
            skipped: text("skipped_version"),
        }
    }

    /// Written next to the target and renamed, so a concurrent reader never
    /// sees half a file.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(directory) = path.parent() {
            std::fs::create_dir_all(directory)?;
        }
        let value = json!({
            "last_check_unix": self.last_check,
            "latest_version": self.latest,
            "skipped_version": self.skipped,
        });
        let temporary = path.with_extension(format!("json.{}", std::process::id()));
        std::fs::write(&temporary, format!("{value}\n"))?;
        std::fs::rename(&temporary, path).inspect_err(|_| {
            let _ = std::fs::remove_file(&temporary);
        })
    }

    /// Whether an automatic check may run at `now`. A check dated in the
    /// future (the clock was set back) does not block checks forever.
    pub fn check_due(&self, now: u64) -> bool {
        self.last_check
            .is_none_or(|last| now < last || now - last >= CHECK_INTERVAL_SECS)
    }

    /// Remember a successful check.
    pub fn record(&mut self, check: &Check, now: u64) {
        self.last_check = Some(now);
        self.latest = check.latest.as_ref().map(|release| release.version.clone());
    }

    /// Whether `version` may be offered without being asked for.
    pub fn offers(&self, version: &str) -> bool {
        self.skipped.as_deref() != Some(version)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_path_follows_xdg_and_falls_back_to_home() {
        let path = |xdg: Option<&str>, home: Option<&str>| {
            path_from(xdg.map(OsString::from), home.map(OsString::from))
        };
        assert_eq!(
            path(Some("/state"), Some("/home/u")),
            Some("/state/subraumctl/update.json".into())
        );
        assert_eq!(
            path(Some("relative"), Some("/home/u")),
            Some("/home/u/.local/state/subraumctl/update.json".into())
        );
        assert_eq!(path(None, Some("")), None);
    }

    #[test]
    fn automatic_checks_run_once_a_day_and_survive_a_bad_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("nested").join("update.json");
        assert!(State::load(&path).check_due(1_000_000));

        let state = State {
            last_check: Some(1_000_000),
            latest: Some("0.1.0-gbbbbbbbbbbbb".into()),
            skipped: Some("0.1.0-gbbbbbbbbbbbb".into()),
        };
        state.save(&path).unwrap();
        let loaded = State::load(&path);
        assert_eq!(loaded, state);
        assert!(!loaded.check_due(1_000_000 + CHECK_INTERVAL_SECS - 1));
        assert!(loaded.check_due(1_000_000 + CHECK_INTERVAL_SECS));
        assert!(loaded.check_due(999_999), "clock set back");
        assert!(!loaded.offers("0.1.0-gbbbbbbbbbbbb"));
        assert!(loaded.offers("0.1.0-gcccccccccccc"));

        std::fs::write(&path, "not json").unwrap();
        assert_eq!(State::load(&path), State::default());
    }
}
