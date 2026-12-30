//! The saved TUI theme: `$XDG_CONFIG_HOME/subraumctl/theme.toml`.
//!
//! The file holds the preset name and only the roles that differ from that
//! preset:
//!
//! ```toml
//! preset = "dark"
//!
//! [colors]
//! accent = "#ff8800"
//! ```
//!
//! Precedence on start is preset < theme file < command-line flags, see
//! [`resolve`].

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};

use clap::ValueEnum;
use ratatui::style::Color;
use serde::Deserialize;

use crate::color::{Theme, ThemePreset, ThemeRole, parse_color};

/// Value that stands for the terminal's own default colour.
const TERMINAL_DEFAULT: &str = "default";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredTheme {
    pub preset: ThemePreset,
    /// Roles that differ from `preset`, in role order.
    pub overrides: Vec<(ThemeRole, Color)>,
}

impl StoredTheme {
    /// The difference between `theme` and `preset`.
    pub fn from_theme(preset: ThemePreset, theme: &Theme) -> Self {
        let base = Theme::preset(preset);
        Self {
            preset,
            overrides: ThemeRole::ALL
                .into_iter()
                .filter(|role| theme.get(*role) != base.get(*role))
                .map(|role| (role, theme.get(role)))
                .collect(),
        }
    }

    pub fn theme(&self) -> Theme {
        let mut theme = Theme::preset(self.preset);
        for (role, color) in &self.overrides {
            theme.set(*role, *color);
        }
        theme
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    preset: String,
    #[serde(default)]
    colors: BTreeMap<String, String>,
}

/// `$XDG_CONFIG_HOME/subraumctl/theme.toml`, falling back to
/// `~/.config/subraumctl/theme.toml`. `None` when neither variable is usable.
pub fn default_path() -> Option<PathBuf> {
    path_from(
        std::env::var_os("XDG_CONFIG_HOME"),
        std::env::var_os("HOME"),
    )
}

fn path_from(xdg_config_home: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    // The XDG specification says a relative `XDG_CONFIG_HOME` is invalid and
    // must be ignored.
    let config = xdg_config_home
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            home.filter(|home| !home.is_empty())
                .map(|home| PathBuf::from(home).join(".config"))
        })?;
    Some(config.join("subraumctl").join("theme.toml"))
}

/// Parse the contents of a theme file. The error is a one-line description.
pub fn parse(text: &str) -> Result<StoredTheme, String> {
    let document: Document = toml::from_str(text).map_err(|error| {
        // toml errors span several lines; the status bar has one.
        error.message().to_string()
    })?;
    let preset = ThemePreset::from_str(&document.preset, true)
        .map_err(|_| format!("unknown preset '{}'", document.preset))?;
    let mut overrides = Vec::new();
    for role in ThemeRole::ALL {
        if let Some(value) = document.colors.get(role.title()) {
            let color = if value.trim().eq_ignore_ascii_case(TERMINAL_DEFAULT) {
                Color::Reset
            } else {
                parse_color(value)
                    .map_err(|error| format!("{}: {error}", role.title()))?
                    .color
            };
            if color != Theme::preset(preset).get(role) {
                overrides.push((role, color));
            }
        }
    }
    if let Some(unknown) = document
        .colors
        .keys()
        .find(|key| ThemeRole::ALL.iter().all(|role| role.title() != *key))
    {
        return Err(format!("unknown color role '{unknown}'"));
    }
    Ok(StoredTheme { preset, overrides })
}

/// The file contents for `theme`, stored relative to `preset`.
pub fn render(preset: ThemePreset, theme: &Theme) -> Result<String, String> {
    let stored = StoredTheme::from_theme(preset, theme);
    let mut text = String::from(
        "# subraumctl TUI theme, written by `s` on the Theme tab.\n\
         # `preset` is dark, light or high-contrast; [colors] lists only the roles\n\
         # that differ from it, as \"#rrggbb\" (or \"default\" for the terminal's own\n\
         # color). Command-line flags override this file.\n",
    );
    let _ = writeln!(text, "preset = \"{}\"", preset.as_str());
    if !stored.overrides.is_empty() {
        text.push_str("\n[colors]\n");
    }
    for (role, color) in stored.overrides {
        let value = match color {
            Color::Rgb(red, green, blue) => format!("#{red:02x}{green:02x}{blue:02x}"),
            Color::Reset => TERMINAL_DEFAULT.to_string(),
            other => {
                return Err(format!(
                    "{} color {other} cannot be stored as a hex color",
                    role.title()
                ));
            }
        };
        let _ = writeln!(text, "{} = \"{value}\"", role.title());
    }
    Ok(text)
}

/// Read the theme file. A missing file is `Ok(None)`.
pub fn load(path: &Path) -> Result<Option<StoredTheme>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text).map(Some),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

/// Write the theme file atomically (temporary file in the same directory,
/// then rename), creating the directory first.
pub fn save(path: &Path, preset: ThemePreset, theme: &Theme) -> io::Result<()> {
    let text = render(preset, theme).map_err(io::Error::other)?;
    if let Some(directory) = path.parent() {
        std::fs::create_dir_all(directory)?;
    }
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(format!(".tmp{}", std::process::id()));
    let temporary = PathBuf::from(temporary);
    let written = std::fs::write(&temporary, text).and_then(|()| std::fs::rename(&temporary, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

/// The theme the TUI starts with, before the per-role command-line flags.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolved {
    pub preset: ThemePreset,
    pub theme: Theme,
    /// Something the user should be told once: a malformed file, or saved
    /// colors that were skipped.
    pub notice: Option<String>,
}

/// Combine `--theme` (if given) with the result of [`load`].
///
/// The base preset is `--theme` when given, otherwise the file's preset,
/// otherwise dark. The file's colors apply only on top of the preset they
/// were saved for, so `--theme` with a different preset skips them. The
/// per-role flags are applied by the caller afterwards and always win.
pub fn resolve(
    cli_preset: Option<ThemePreset>,
    loaded: Result<Option<StoredTheme>, String>,
    path: &Path,
) -> Resolved {
    let plain = |notice| {
        let preset = cli_preset.unwrap_or(ThemePreset::Dark);
        Resolved {
            preset,
            theme: Theme::preset(preset),
            notice,
        }
    };
    match loaded {
        Ok(None) => plain(None),
        Err(error) => plain(Some(format!(
            "ignoring theme file {}: {error}",
            path.display()
        ))),
        Ok(Some(stored)) => match cli_preset {
            Some(preset) if preset != stored.preset => {
                plain((!stored.overrides.is_empty()).then(|| {
                    format!(
                        "saved theme colors skipped: {} was saved for the {} preset, not {}",
                        path.display(),
                        stored.preset.as_str(),
                        preset.as_str()
                    )
                }))
            }
            _ => Resolved {
                preset: stored.preset,
                theme: stored.theme(),
                notice: None,
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh directory under the system temp dir, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("subraumctl-theme-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn save_then_load_gives_the_same_theme() {
        let directory = TempDir::new("round-trip");
        // The directory below does not exist yet: saving creates it.
        let path = directory.0.join("subraumctl").join("theme.toml");
        let mut theme = Theme::preset(ThemePreset::HighContrast);
        theme.set(ThemeRole::Accent, Color::Rgb(255, 136, 0));
        theme.set(ThemeRole::Background, Color::Reset);

        save(&path, ThemePreset::HighContrast, &theme).unwrap();

        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("preset = \"high-contrast\""), "{text}");
        assert!(text.contains("accent = \"#ff8800\""), "{text}");
        // Only the roles that differ from the preset are stored.
        assert!(!text.contains("error"), "{text}");
        let stored = load(&path).unwrap().unwrap();
        assert_eq!(stored.preset, ThemePreset::HighContrast);
        assert_eq!(stored.theme(), theme);
        // No temporary file is left behind.
        assert_eq!(
            std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
            1
        );
    }

    #[test]
    fn precedence_is_preset_then_file_and_only_for_the_saved_preset() {
        let path = Path::new("/nonexistent/theme.toml");
        let stored = parse("preset = \"light\"\n[colors]\naccent = \"#010203\"\n").unwrap();
        let mut saved = Theme::preset(ThemePreset::Light);
        saved.set(ThemeRole::Accent, Color::Rgb(1, 2, 3));

        // No file: the preset from the command line, or dark.
        let none = resolve(None, Ok(None), path);
        assert_eq!(none.theme, Theme::preset(ThemePreset::Dark));
        assert_eq!(none.notice, None);

        // File only, or the same preset on the command line: the file wins
        // over the preset.
        for cli in [None, Some(ThemePreset::Light)] {
            let resolved = resolve(cli, Ok(Some(stored.clone())), path);
            assert_eq!(resolved.preset, ThemePreset::Light);
            assert_eq!(resolved.theme, saved);
            assert_eq!(resolved.notice, None);
        }

        // Another preset on the command line: the saved colors are skipped
        // and the user is told.
        let other = resolve(Some(ThemePreset::Dark), Ok(Some(stored)), path);
        assert_eq!(other.preset, ThemePreset::Dark);
        assert_eq!(other.theme, Theme::preset(ThemePreset::Dark));
        assert!(other.notice.unwrap().contains("light preset"));
    }

    #[test]
    fn a_malformed_file_is_ignored_with_a_notice_and_a_missing_one_silently() {
        let directory = TempDir::new("malformed");
        let path = directory.0.join("theme.toml");
        assert_eq!(load(&path), Ok(None));

        for text in [
            "preset = ",
            "preset = \"neon\"",
            "preset = \"dark\"\n[colors]\naccent = \"not-a-color\"",
            "preset = \"dark\"\n[colors]\nacent = \"#112233\"",
        ] {
            std::fs::write(&path, text).unwrap();
            let loaded = load(&path);
            assert!(loaded.is_err(), "{text}");
            let resolved = resolve(Some(ThemePreset::Light), loaded, &path);
            assert_eq!(resolved.theme, Theme::preset(ThemePreset::Light));
            let notice = resolved.notice.unwrap();
            assert!(notice.contains("ignoring theme file"), "{notice}");
            assert!(!notice.contains('\n'), "{notice}");
        }
    }

    #[test]
    fn the_path_follows_xdg_config_home_then_home() {
        assert_eq!(
            path_from(Some("/xdg".into()), Some("/home/user".into())),
            Some(PathBuf::from("/xdg/subraumctl/theme.toml"))
        );
        // A relative or empty XDG_CONFIG_HOME is invalid and ignored.
        for xdg in [None, Some(OsString::new()), Some("relative".into())] {
            assert_eq!(
                path_from(xdg, Some("/home/user".into())),
                Some(PathBuf::from("/home/user/.config/subraumctl/theme.toml"))
            );
        }
        assert_eq!(path_from(None, None), None);
    }
}
