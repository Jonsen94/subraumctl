//! The Settings tab: every option with its value and source. Editing a value
//! writes the configuration file; the running session keeps the values it
//! started with.

use crossterm::event::{KeyCode, KeyEvent};
use subraumctl_config::{ConfigFile, Kind, Setting};
use tui_input::Input;

use super::app::{App, StatusKind, TextInputMode, TextInputState};

const PAGE: usize = 10;

pub struct State {
    pub focus: usize,
    /// The options as resolved at start. Only `file_value` changes afterwards.
    pub rows: Vec<Setting>,
}

impl State {
    /// Options of one group follow each other; the groups keep the order in
    /// which the command line defines them.
    pub fn new(mut rows: Vec<Setting>) -> Self {
        let mut groups: Vec<String> = Vec::new();
        for row in &rows {
            if !groups.contains(&row.option.group) {
                groups.push(row.option.group.clone());
            }
        }
        rows.sort_by_key(|row| groups.iter().position(|group| *group == row.option.group));
        Self { focus: 0, rows }
    }

    /// The lines of the table: `None` is the heading of the group that the
    /// following options belong to, `Some` an index into [`Self::rows`].
    pub fn lines(&self) -> Vec<Option<usize>> {
        let mut lines = Vec::with_capacity(self.rows.len() + 16);
        let mut group = None;
        for (index, row) in self.rows.iter().enumerate() {
            if group != Some(&row.option.group) {
                group = Some(&row.option.group);
                lines.push(None);
            }
            lines.push(Some(index));
        }
        lines
    }
}

impl App {
    pub(super) fn handle_settings_key(&mut self, key: KeyEvent) {
        let last = self.settings.rows.len().saturating_sub(1);
        let focus = self.settings.focus;
        match key.code {
            KeyCode::Up => self.settings.focus = focus.checked_sub(1).unwrap_or(last),
            KeyCode::Down => self.settings.focus = if focus >= last { 0 } else { focus + 1 },
            KeyCode::PageUp => self.settings.focus = focus.saturating_sub(PAGE),
            KeyCode::PageDown => self.settings.focus = (focus + PAGE).min(last),
            KeyCode::Enter | KeyCode::Char(' ') => self.edit_setting(),
            KeyCode::Char('x') | KeyCode::Delete => self.unset_setting(),
            _ => {}
        }
    }

    #[cfg(feature = "tui-mouse")]
    pub(super) fn handle_settings_click(
        &mut self,
        mouse: crossterm::event::MouseEvent,
        double_click: bool,
    ) {
        let row = self
            .hits
            .row(super::hits::Hit::SettingsRows, mouse.column, mouse.row);
        // A click on a group heading selects nothing.
        let lines = self.settings.lines();
        if let Some(index) = row.and_then(|line| lines.get(line).copied().flatten()) {
            self.settings.focus = index;
            if double_click {
                self.edit_setting();
            }
        }
    }

    /// Flags toggle at once; everything else opens a text field.
    fn edit_setting(&mut self) {
        let index = self.settings.focus;
        let Some(setting) = self.settings.rows.get(index) else {
            return;
        };
        if setting.option.kind == Kind::Flag {
            let on = setting.file_value.as_deref() == Some("true");
            self.store_setting(index, Some(if on { "false" } else { "true" }));
            return;
        }
        // Start from what the file says, unless that holds a secret: a
        // password or the credentials of a URL are never put on screen.
        let text = if setting.file_shown() == setting.file_value {
            setting.file_value.clone().unwrap_or_default()
        } else {
            String::new()
        };
        self.text_input = Some(TextInputState {
            mode: TextInputMode::Setting {
                index,
                input: Input::new(text),
            },
        });
    }

    fn unset_setting(&mut self) {
        let index = self.settings.focus;
        match self.settings.rows.get(index) {
            Some(setting) if setting.file_value.is_some() => {
                self.store_setting(index, None);
            }
            Some(setting) => self.set_status(
                format!("{} is not set in the config file", setting.option.name()),
                StatusKind::Info,
            ),
            None => {}
        }
    }

    /// Write one option to the configuration file (`None` removes it) and
    /// report the outcome. `false` if nothing was written.
    pub(super) fn store_setting(&mut self, index: usize, text: Option<&str>) -> bool {
        match self.write_setting(index, text) {
            Ok(message) => {
                self.set_status(message, StatusKind::Success);
                true
            }
            Err(message) => {
                self.set_status(message, StatusKind::Error);
                false
            }
        }
    }

    fn write_setting(&mut self, index: usize, text: Option<&str>) -> Result<String, String> {
        let context = &self.options.config;
        if context.disabled {
            return Err("Not saved: started with --no-config".into());
        }
        let path = context
            .path
            .clone()
            .ok_or("Not saved: neither XDG_CONFIG_HOME nor HOME is set")?;
        let option = self.settings.rows[index].option.clone();
        let name = option.name();
        let table = option.table.as_deref();
        // Read the file again: it may have been edited since the start.
        let mut file = ConfigFile::load_or_empty(&path).map_err(|error| error.to_string())?;
        match text {
            Some(text) => {
                let value = crate::cli::config::schema()
                    .parse_value(&option, text)
                    .map_err(|error| format!("{name}: {error}"))?;
                file.set(table, &option.key, value);
            }
            None => {
                file.unset(table, &option.key);
            }
        }
        file.save()
            .map_err(|error| format!("Not saved to {}: {error}", path.display()))?;
        self.settings.rows[index].file_value = file.get_text(table, &option.key);
        Ok(match text {
            Some(_) => format!(
                "{name} saved to {} — applies at the next start",
                path.display()
            ),
            None => format!(
                "{name} removed from {} — applies at the next start",
                path.display()
            ),
        })
    }

    /// Read the file again and show what it says now.
    pub(super) fn refresh_settings(&mut self) {
        let context = &self.options.config;
        let Some(path) = context.path.clone().filter(|_| !context.disabled) else {
            self.set_status("No config file to read", StatusKind::Info);
            return;
        };
        match ConfigFile::load_or_empty(&path) {
            Ok(file) => {
                for row in &mut self.settings.rows {
                    row.file_value = file.get_text(row.option.table.as_deref(), &row.option.key);
                }
                self.set_status(
                    format!("Config file {} read again", path.display()),
                    StatusKind::Success,
                );
            }
            Err(error) => self.set_status(error.to_string(), StatusKind::Error),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::PathBuf;

    use crossterm::event::KeyCode;

    use crate::TuiOptions;
    use crate::app::{App, Section, TextInputMode};
    use crate::cli::TuiView;
    use crate::testing::{self, press};

    /// A Settings tab over a config file in a fresh temporary directory,
    /// started as `subraumctl tui <args>`.
    fn app(name: &str, text: &str, args: &[&str]) -> (App, PathBuf) {
        let directory = std::env::temp_dir().join(format!(
            "subraumctl-tui-settings-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("config.toml");
        std::fs::write(&path, text).unwrap();
        let mut all: Vec<OsString> = vec!["subraumctl".into(), "--config-file".into()];
        all.push(path.clone().into());
        all.push("tui".into());
        all.extend(args.iter().map(OsString::from));
        // The variable would switch off the file these tests are about.
        std::env::remove_var("SUBRAUMCTL_NO_CONFIG");
        let cli = crate::cli::config::parse_from(all).unwrap();
        let app = testing::app(TuiOptions {
            config: cli.global.config,
            ..testing::options(TuiView::Settings)
        });
        (app, path)
    }

    fn focus(app: &mut App, name: &str) {
        app.settings.focus = app
            .settings
            .rows
            .iter()
            .position(|row| row.option.name() == name)
            .unwrap();
    }

    fn type_text(app: &mut App, text: &str) {
        for character in text.chars() {
            press(app, KeyCode::Char(character));
        }
    }

    #[test]
    fn the_tab_lists_values_with_their_source_and_masks_secrets() {
        let (mut app, path) = app(
            "list",
            "client-id = \"joni\"\npassword = \"hunter2\"\nbroker = \"tcp://file:1\"\n",
            &["--broker", "tcp://me:pw@flag:1"],
        );
        assert_eq!(app.section, Section::Settings);
        let screen = testing::screen(&mut app, 120, 40);
        assert!(screen.contains("next start"), "{screen}");
        assert!(screen.contains(&path.display().to_string()), "{screen}");
        assert!(
            !screen.contains("hunter2") && !screen.contains("pw@"),
            "{screen}"
        );
        // The words of the table row that starts with `name`.
        let row = |name: &str| {
            let start = screen
                .find(&format!("│ {name} "))
                .unwrap_or_else(|| panic!("{name} is not listed:\n{screen}"));
            let cells = screen[start..].trim_start_matches('│');
            let cells = cells.split('│').next().unwrap();
            cells.split_whitespace().collect::<Vec<_>>().join(" ")
        };
        assert_eq!(row("client-id"), "client-id joni file joni");
        assert_eq!(row("keep-alive"), "keep-alive 60 default -");
        assert_eq!(
            row("broker"),
            "broker tcp://********@flag:1 flag tcp://file:1"
        );
        assert_eq!(row("password"), "password ******** file ********");
        // Options stand under the heading they have in --help, and one
        // without a value shows what the program then uses.
        assert!(screen.contains("│MQTT "), "{screen}");
        assert_eq!(row("username"), "username - default -");
        let lines = app.settings.lines();
        assert_eq!(lines[0], None);
        assert_eq!(lines[1], Some(0));
        assert_eq!(app.settings.rows[0].option.group, "MQTT");
    }

    #[test]
    fn an_unset_option_shows_the_default_its_help_states() {
        let (mut app, _path) = app("fallback", "", &[]);
        let screen = testing::screen(&mut app, 120, 40);
        assert!(
            screen.contains(" client-id               subraumctl-<8 hex>"),
            "{screen}"
        );
    }

    #[test]
    fn editing_writes_the_config_file_after_clap_checked_the_value() {
        let (mut app, path) = app("edit", "# mine\nclient-id = \"joni\"\n", &[]);
        let read = || std::fs::read_to_string(&path).unwrap();

        // An invalid value keeps the field open and the file untouched.
        focus(&mut app, "keep-alive");
        press(&mut app, KeyCode::Enter);
        type_text(&mut app, "0");
        press(&mut app, KeyCode::Enter);
        assert!(matches!(
            app.text_input.as_ref().map(|input| &input.mode),
            Some(TextInputMode::Setting { .. })
        ));
        assert!(app.status.as_ref().unwrap().text.contains("1..=3600"));
        assert_eq!(read(), "# mine\nclient-id = \"joni\"\n");
        press(&mut app, KeyCode::Backspace);
        type_text(&mut app, "30");
        press(&mut app, KeyCode::Enter);
        assert!(app.text_input.is_none());
        assert_eq!(read(), "# mine\nclient-id = \"joni\"\nkeep-alive = 30\n");
        assert!(app.status.as_ref().unwrap().text.contains("next start"));
        // The session keeps the value it started with.
        let row = &app.settings.rows[app.settings.focus];
        assert_eq!(row.value.as_deref(), Some("60"));
        assert_eq!(row.file_value.as_deref(), Some("30"));

        // Flags toggle, x removes, and a [tui] option lands in its table.
        focus(&mut app, "tui.no-safe-mode");
        press(&mut app, KeyCode::Enter);
        focus(&mut app, "client-id");
        press(&mut app, KeyCode::Char('x'));
        assert_eq!(
            read(),
            "# mine\nkeep-alive = 30\n\n[tui]\nno-safe-mode = true\n"
        );
        // Safe mode itself is untouched until the next start.
        assert!(app.safe_mode);
    }

    #[cfg(feature = "tui-mouse")]
    #[test]
    fn a_click_selects_the_row_under_the_pointer() {
        use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
        let (mut app, _) = app("click", "", &[]);
        let (column, row) = testing::locate(&mut app, 120, 40, "keep-alive");
        app.handle_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row,
            modifiers: KeyModifiers::NONE,
        });
        let focused = &app.settings.rows[app.settings.focus];
        assert_eq!(focused.option.name(), "keep-alive");
    }
}
