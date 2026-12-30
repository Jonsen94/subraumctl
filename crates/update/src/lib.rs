//! Self-update from the GitHub releases of the repository.
//!
//! Every commit on `master` is published as a prerelease, so there is no
//! stable channel and no version ordering: the release published last is the
//! one on offer whenever its version differs from the running build's.
//!
//! Nothing here runs on its own. The `update` command and the TUI call
//! [`Client::check`] and [`Client::install`]; [`local_refusal`] tells up front
//! why a build cannot replace itself.

mod github;
mod install;
mod state;
#[cfg(test)]
mod testing;

use std::path::PathBuf;

pub use github::{Asset, Check, Client, Release, Source};
pub use install::{Refusal, local_refusal, resolve_executable};
pub use state::{CHECK_INTERVAL_SECS, State, state_path, unix_now};

/// The repository whose releases are used unless another one is configured.
pub const DEFAULT_REPO: &str = "matthiasbeyer/subraumctl";
pub const DEFAULT_API_URL: &str = "https://api.github.com";

/// One binary that is released as an archive of its own.
///
/// Only `subraumctl` exists. A second binary (the planned daemon) would get
/// its own constant and be installed from its own archive next to this one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Component {
    /// File name of the binary, and the prefix of its archive names.
    pub name: &'static str,
}

pub const SUBRAUMCTL: Component = Component { name: "subraumctl" };

impl Component {
    /// `<name>-<version>-<target>-<variant>`: the archive without `.tar.gz`
    /// and the directory inside it.
    pub fn archive_stem(&self, version: &str, target: &str, variant: &str) -> String {
        format!("{}-{version}-{target}-{variant}", self.name)
    }
}

/// What the running binary is: its version and the release archive it came
/// from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Build {
    pub version: String,
    /// Target triple, as in the archive names.
    pub target: String,
    /// Feature set of the release archive; `None` for a build that was not
    /// made by the release workflow.
    pub variant: Option<String>,
}

impl Build {
    /// This build, with the target and variant baked in at compile time.
    pub fn compiled(version: &str) -> Self {
        Self {
            version: version.to_owned(),
            target: env!("SUBRAUMCTL_TARGET").to_owned(),
            variant: option_env!("SUBRAUMCTL_VARIANT").map(str::to_owned),
        }
    }

    /// The archive of `component` for this target and variant in the release
    /// `version`.
    pub fn asset_name(&self, component: Component, version: &str) -> Result<String, Refusal> {
        let variant = self.variant.as_deref().ok_or(Refusal::NotReleaseBuild)?;
        Ok(format!(
            "{}.tar.gz",
            component.archive_stem(version, &self.target, variant)
        ))
    }
}

/// Why a check or an update failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Self-update cannot work here; nothing was attempted.
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error("GitHub request failed: {0}")]
    Request(&'static str),
    #[error("GitHub returned HTTP {0}")]
    Status(u16),
    #[error("invalid GitHub response: {0}")]
    InvalidResponse(String),
    #[error("refusing to use {0}: only HTTPS is allowed")]
    InsecureUrl(String),
    #[error("{name} is larger than the allowed {limit} bytes")]
    TooLarge { name: String, limit: u64 },
    #[error("SHA256SUMS has no entry for {0}")]
    MissingChecksum(String),
    #[error("checksum mismatch for {name}: expected {expected}, got {actual}")]
    ChecksumMismatch {
        name: String,
        expected: String,
        actual: String,
    },
    #[error("unexpected release archive: {0}")]
    Archive(String),
    #[error("could not {action} {}: {source}", path.display())]
    Io {
        action: &'static str,
        path: PathBuf,
        source: std::io::Error,
    },
}
