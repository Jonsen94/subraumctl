//! The configuration file: `$XDG_CONFIG_HOME/subraumctl/config.toml`.
//!
//! Every option keeps one rule: command line flag > environment variable >
//! configuration file > built-in default.
//!
//! ```toml
//! broker = "tcp://mqtt.example:1883"
//! user = "joni"
//! mpd-address = "audiomaster:6600"
//!
//! [tui]
//! view = "lighting"
//! no-safe-mode = true
//! ```
//!
//! Top-level keys are the long names of the options every command accepts and
//! of the service options; a table holds the options of the subcommand it is
//! named after. `_` may be written for `-`.
//!
//! This package knows no option by name. [`Schema`] reads them from the clap
//! command, and a file value is handed to clap as if it had been typed (see
//! [`Schema::layer`]), so a new flag needs no code here and file values get
//! clap's own validation.

mod file;
mod schema;

use std::fmt;
use std::path::{Path, PathBuf};

pub use file::ConfigFile;
pub use schema::{Kind, MASK, OptionSpec, Schema, Setting, Source, describe};
pub use toml::Value;

/// File name inside the configuration directory.
pub const FILE_NAME: &str = "config.toml";

/// `$XDG_CONFIG_HOME/subraumctl/config.toml`, falling back to
/// `~/.config/subraumctl/config.toml`. `None` when neither variable is usable.
pub fn default_path() -> Option<PathBuf> {
    subraumctl_core::config_dir::config_file(FILE_NAME)
}

/// A problem with the configuration file. The message names the file and,
/// where there is one, the key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigError {
    pub path: PathBuf,
    /// The key as written in the file, with its table: `tui.view`.
    pub key: Option<String>,
    pub message: String,
}

impl ConfigError {
    pub(crate) fn file(path: &Path, message: impl Into<String>) -> Self {
        Self {
            path: path.to_owned(),
            key: None,
            message: message.into(),
        }
    }

    pub(crate) fn key(path: &Path, key: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            path: path.to_owned(),
            key: Some(key.into()),
            message: message.into(),
        }
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "config file {}: ", self.path.display())?;
        if let Some(key) = &self.key {
            write!(f, "{key}: ")?;
        }
        f.write_str(&self.message)
    }
}

impl std::error::Error for ConfigError {}

/// `tui.view` for a key in a table, the bare key otherwise.
pub fn qualified(table: Option<&str>, key: &str) -> String {
    match table {
        Some(table) => format!("{table}.{key}"),
        None => key.to_owned(),
    }
}

/// Keys are compared with `_` and `-` treated alike.
pub(crate) fn normalize(key: &str) -> String {
    key.replace('_', "-")
}
