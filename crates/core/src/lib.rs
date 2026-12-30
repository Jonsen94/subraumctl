//! Output, dry-run and logging helpers shared by every subraumctl package.

pub mod config_dir;
pub mod logging;
pub mod output;

pub const APP_NAME: &str = "subraumctl";

/// The user sent with commands while no personal name is configured.
pub const DEFAULT_USER: &str = APP_NAME;
