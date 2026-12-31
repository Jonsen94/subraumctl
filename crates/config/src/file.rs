//! Reading and editing the file.
//!
//! Edits change the one line they are about and keep comments, order and
//! spacing of the rest. A file too unusual for that (dotted keys, inline
//! tables, multi-line values) is rewritten in a plain layout instead.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use toml::Value;

use crate::{ConfigError, normalize, qualified};

/// Table (if any) and normalized key.
type Key = (Option<String>, String);

#[derive(Clone, Debug, PartialEq)]
pub struct ConfigFile {
    path: PathBuf,
    text: String,
    values: BTreeMap<Key, Value>,
}

impl ConfigFile {
    /// A file that does not exist yet; [`ConfigFile::save`] creates it.
    pub fn empty(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            text: String::new(),
            values: BTreeMap::new(),
        }
    }

    /// Read the file. A missing file is `Ok(None)`.
    pub fn load(path: &Path) -> Result<Option<Self>, ConfigError> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(path, &text).map(Some),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(ConfigError::file(path, error.to_string())),
        }
    }

    /// [`ConfigFile::load`], with an empty file in place of a missing one.
    pub fn load_or_empty(path: &Path) -> Result<Self, ConfigError> {
        Ok(Self::load(path)?.unwrap_or_else(|| Self::empty(path)))
    }

    /// Check the shape of `text`: values at the top level and one level of
    /// tables. Which keys exist is the [`Schema`](crate::Schema)'s business.
    pub fn parse(path: &Path, text: &str) -> Result<Self, ConfigError> {
        Ok(Self {
            path: path.to_owned(),
            text: text.to_owned(),
            values: flatten(path, text)?,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn get(&self, table: Option<&str>, key: &str) -> Option<&Value> {
        self.values.get(&(table.map(str::to_owned), normalize(key)))
    }

    /// A value as text, without TOML quoting; the items of a list are joined
    /// with `, `.
    pub fn get_text(&self, table: Option<&str>, key: &str) -> Option<String> {
        self.get(table, key).map(text)
    }

    /// Every value with its table and key, top-level keys first.
    pub fn entries(&self) -> impl Iterator<Item = (Option<&str>, &str, &Value)> {
        self.values
            .iter()
            .map(|((table, key), value)| (table.as_deref(), key.as_str(), value))
    }

    /// Set a value in memory; [`ConfigFile::save`] writes it.
    pub fn set(&mut self, table: Option<&str>, key: &str, value: Value) {
        let mut values = self.values.clone();
        values.insert((table.map(str::to_owned), normalize(key)), value.clone());
        self.replace(table, key, Some(&value), values);
    }

    /// Remove a value in memory. `false` if the file does not have it.
    pub fn unset(&mut self, table: Option<&str>, key: &str) -> bool {
        let mut values = self.values.clone();
        if values
            .remove(&(table.map(str::to_owned), normalize(key)))
            .is_none()
        {
            return false;
        }
        self.replace(table, key, None, values);
        true
    }

    fn replace(
        &mut self,
        table: Option<&str>,
        key: &str,
        value: Option<&Value>,
        expected: BTreeMap<Key, Value>,
    ) {
        let edited = edit_line(&self.text, table, &normalize(key), value);
        // The line edit only counts if the file then says exactly what was
        // asked for; anything else means the layout was not understood.
        self.text = match flatten(&self.path, &edited) {
            Ok(values) if values == expected => edited,
            _ => render(&expected),
        };
        self.values = expected;
    }

    /// Write the file atomically (temporary file in the same directory, then
    /// rename), creating the directory first. The file may hold passwords, so
    /// it is created readable by its owner only.
    pub fn save(&self) -> io::Result<()> {
        if let Some(directory) = self.path.parent() {
            std::fs::create_dir_all(directory)?;
        }
        // A file managed elsewhere and linked here (stow, a dotfiles
        // checkout) stays a link: the file it points to is replaced.
        let target = std::fs::canonicalize(&self.path).unwrap_or_else(|_| self.path.clone());
        let mut temporary = target.as_os_str().to_owned();
        temporary.push(format!(".tmp{}", std::process::id()));
        let temporary = PathBuf::from(temporary);
        let written = write_private(&temporary, &self.text)
            .and_then(|()| std::fs::rename(&temporary, &target));
        if written.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        written
    }
}

fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(values) => values.iter().map(text).collect::<Vec<_>>().join(", "),
        other => other.to_string(),
    }
}

fn write_private(path: &Path, text: &str) -> io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)?.write_all(text.as_bytes())
}

fn flatten(path: &Path, text: &str) -> Result<BTreeMap<Key, Value>, ConfigError> {
    let document: toml::Table = text
        .parse()
        // toml errors span several lines; keep the description.
        .map_err(|error: toml::de::Error| ConfigError::file(path, error.message()))?;
    let mut values = BTreeMap::new();
    let mut insert = |table: Option<&str>, key: &str, value: Value| {
        if matches!(value, Value::Table(_)) {
            return Err(ConfigError::key(
                path,
                qualified(table, key),
                "tables cannot be nested here",
            ));
        }
        let previous = values.insert((table.map(str::to_owned), normalize(key)), value);
        if previous.is_some() {
            return Err(ConfigError::key(
                path,
                qualified(table, key),
                "given twice (`_` and `-` are the same in a key)",
            ));
        }
        Ok(())
    };
    for (key, value) in document {
        match value {
            Value::Table(table) => {
                for (inner, value) in table {
                    insert(Some(&key), &inner, value)?;
                }
            }
            value => insert(None, &key, value)?,
        }
    }
    Ok(values)
}

/// The header of a `[table]` line, or `Some("")` for a header this editor
/// does not handle (such as `[[array]]` or `[a.b]`).
fn header(line: &str) -> Option<&str> {
    let line = line.split('#').next().unwrap_or_default().trim();
    let inner = line.strip_prefix('[')?.strip_suffix(']')?.trim();
    let bare = !inner.is_empty()
        && inner
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
    Some(if bare { inner } else { "" })
}

/// The bare key of a `key = value` line.
fn line_key(line: &str) -> Option<&str> {
    let (key, _) = line.split_once('=')?;
    let key = key.trim();
    let bare = !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
    bare.then_some(key)
}

/// Replace, remove or add the line of one key, leaving every other line as it
/// is. The caller checks the result.
fn edit_line(text: &str, table: Option<&str>, key: &str, value: Option<&Value>) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let mut section: Option<String> = None;
    let mut section_seen = table.is_none();
    // Where a new line of the section goes: after its last key, else after
    // its header.
    let mut insert_at = 0;
    let mut found = None;
    for (index, line) in lines.iter().enumerate() {
        if let Some(name) = header(line) {
            section = Some(name.to_owned());
            if section.as_deref() == table {
                section_seen = true;
                insert_at = index + 1;
            }
            continue;
        }
        if section.as_deref() != table {
            continue;
        }
        if let Some(name) = line_key(line) {
            insert_at = index + 1;
            if normalize(name) == key {
                found = Some((index, name.to_owned()));
            }
        }
    }
    match (found, value) {
        (Some((index, name)), Some(value)) => lines[index] = format!("{name} = {value}"),
        (Some((index, _)), None) => {
            lines.remove(index);
        }
        (None, Some(value)) => {
            let line = format!("{key} = {value}");
            if section_seen {
                lines.insert(insert_at, line);
            } else {
                if lines.last().is_some_and(|last| !last.trim().is_empty()) {
                    lines.push(String::new());
                }
                lines.push(format!("[{}]", table.unwrap_or_default()));
                lines.push(line);
            }
        }
        (None, None) => {}
    }
    let mut text = lines.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    text
}

/// The whole file in a plain layout, for files [`edit_line`] cannot edit.
fn render(values: &BTreeMap<Key, Value>) -> String {
    let mut text = String::new();
    let mut current: Option<&str> = None;
    // Top-level keys sort first, so they are written before any table.
    for ((table, key), value) in values {
        if table.as_deref() != current {
            current = table.as_deref();
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&format!("[{}]\n", current.unwrap_or_default()));
        }
        text.push_str(&format!("{key} = {value}\n"));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> ConfigFile {
        ConfigFile::parse(Path::new("/etc/config.toml"), text).unwrap()
    }

    #[test]
    fn edits_keep_comments_order_and_spelling() {
        let mut file = parse(
            "# my settings\nbroker = \"tcp://a:1\"  # home\nmpd_address = \"old\"\n\n\
             # the TUI\n[tui]\nview = \"audio\"\n",
        );
        file.set(None, "mpd-address", Value::String("new".into()));
        file.set(None, "keep-alive", Value::Integer(30));
        file.set(Some("tui"), "no-safe-mode", Value::Boolean(true));
        assert!(file.unset(Some("tui"), "view"));
        assert!(!file.unset(None, "user"));
        assert_eq!(
            file.text(),
            "# my settings\nbroker = \"tcp://a:1\"  # home\nmpd_address = \"new\"\n\
             keep-alive = 30\n\n# the TUI\n[tui]\nno-safe-mode = true\n"
        );
        assert_eq!(parse(file.text()), file);
    }

    #[test]
    fn a_table_is_added_when_missing_and_strings_are_escaped() {
        let mut file = parse("user = \"joni\"");
        file.set(Some("tui"), "view", Value::String("a \"b\" # c".into()));
        assert_eq!(
            file.text(),
            "user = \"joni\"\n\n[tui]\nview = 'a \"b\" # c'\n"
        );
        assert_eq!(
            parse(file.text()).get(Some("tui"), "view"),
            Some(&Value::String("a \"b\" # c".into()))
        );
    }

    #[test]
    fn unusual_layouts_are_rewritten_instead_of_corrupted() {
        let mut file = parse("tui.view = \"audio\"\nuser = \"\"\"\njoni\"\"\"\n");
        file.set(Some("tui"), "view", Value::String("power".into()));
        file.set(None, "user", Value::String("ada".into()));
        assert_eq!(file.text(), "user = \"ada\"\n\n[tui]\nview = \"power\"\n");
    }

    #[test]
    fn shape_errors_name_the_key_and_the_file() {
        let error = |text| {
            ConfigFile::parse(Path::new("/etc/config.toml"), text)
                .unwrap_err()
                .to_string()
        };
        assert_eq!(
            error("[tui.colors]\naccent = 1"),
            "config file /etc/config.toml: tui.colors: tables cannot be nested here"
        );
        assert!(error("a_b = 1\na-b = 2").contains(": given twice"));
        let syntax = error("broker = ");
        assert!(
            syntax.starts_with("config file /etc/config.toml: "),
            "{syntax}"
        );
        assert!(!syntax.contains('\n'), "{syntax}");
    }

    #[test]
    fn save_creates_the_directory_and_load_reads_it_back() {
        let directory =
            std::env::temp_dir().join(format!("subraumctl-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        let path = directory.join("subraumctl").join("config.toml");
        assert_eq!(ConfigFile::load(&path), Ok(None));
        let mut file = ConfigFile::load_or_empty(&path).unwrap();
        file.set(None, "user", Value::String("joni".into()));
        file.save().unwrap();
        assert_eq!(ConfigFile::load(&path).unwrap(), Some(file));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&directory);
    }
}
