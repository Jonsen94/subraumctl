//! Where subraumctl keeps its files: `$XDG_CONFIG_HOME/subraumctl`, falling
//! back to `~/.config/subraumctl`.

use std::ffi::OsString;
use std::path::PathBuf;

use crate::APP_NAME;

/// The path of `name` in the configuration directory. `None` when neither
/// `XDG_CONFIG_HOME` nor `HOME` is usable.
pub fn config_file(name: &str) -> Option<PathBuf> {
    config_file_from(
        std::env::var_os("XDG_CONFIG_HOME"),
        std::env::var_os("HOME"),
        name,
    )
}

/// [`config_file`] for the given values of the two variables.
pub fn config_file_from(
    xdg_config_home: Option<OsString>,
    home: Option<OsString>,
    name: &str,
) -> Option<PathBuf> {
    // The XDG specification says a relative `XDG_CONFIG_HOME` is invalid and
    // must be ignored.
    let config = xdg_config_home
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            home.filter(|home| !home.is_empty())
                .map(|home| PathBuf::from(home).join(".config"))
        })?;
    Some(config.join(APP_NAME).join(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_path_follows_xdg_config_home_then_home() {
        let file = |xdg: Option<&str>, home: Option<&str>| {
            config_file_from(xdg.map(Into::into), home.map(Into::into), "theme.toml")
        };
        assert_eq!(
            file(Some("/xdg"), Some("/home/user")),
            Some(PathBuf::from("/xdg/subraumctl/theme.toml"))
        );
        // A relative or empty XDG_CONFIG_HOME is invalid and ignored.
        for xdg in [None, Some(""), Some("relative")] {
            assert_eq!(
                file(xdg, Some("/home/user")),
                Some(PathBuf::from("/home/user/.config/subraumctl/theme.toml"))
            );
        }
        assert_eq!(file(None, None), None);
        assert_eq!(file(None, Some("")), None);
    }
}
