//! What the file may contain, read from the clap command, and how its values
//! reach clap.

use std::any::TypeId;
use std::ffi::{OsStr, OsString};

use clap::parser::ValueSource;
use clap::{ArgAction, ArgMatches, Command};
use toml::Value;

use crate::{ConfigError, ConfigFile, normalize, qualified};

/// A subcommand that exists only to complete a command line being checked.
const PROBE: &str = "__config-probe";

/// Shown instead of a secret.
pub const MASK: &str = "********";

/// How an option takes its value.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `--flag`: `true` or `false` in the file.
    Flag,
    /// A repeatable flag such as `-v`: a whole number in the file.
    Count,
    /// `--option <value>`.
    Value,
    /// `--option <value>`, repeatable: a list in the file.
    List,
}

/// One option the file may set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OptionSpec {
    /// The long name without the dashes, which is the key in the file.
    pub key: String,
    /// The subcommand table the key lives in; `None` for a top-level key.
    pub table: Option<String>,
    pub kind: Kind,
    /// Shown masked, never in clear.
    pub secret: bool,
    pub env: Option<OsString>,
    pub default: Option<String>,
    /// What the program uses when the option has no value and no fixed
    /// default, as the help text words it: "(default: subraumctl-<8 hex>)".
    pub fallback: Option<String>,
    /// The heading the option stands under in `--help`, without "options".
    pub group: String,
    pub help: String,
    /// The accepted values, for options that have a fixed set.
    pub possible: Vec<String>,
    id: String,
    /// Stored as a TOML number rather than a string.
    number: bool,
    /// The subcommands that define the option; empty for the root command.
    homes: Vec<String>,
}

impl OptionSpec {
    /// `tui.view` for a table key, the bare key otherwise.
    pub fn name(&self) -> String {
        qualified(self.table.as_deref(), &self.key)
    }

    pub fn flag(&self) -> String {
        format!("--{}", self.key)
    }
}

/// Where an option's effective value comes from, strongest first.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Flag,
    Env,
    File,
    Default,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Flag => "flag",
            Self::Env => "env",
            Self::File => "file",
            Self::Default => "default",
        }
    }
}

/// An option with its effective value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Setting {
    pub option: OptionSpec,
    /// `None` for an option that is not set and has no default.
    pub value: Option<String>,
    pub source: Source,
    /// What the file says, whether or not it is the effective value.
    pub file_value: Option<String>,
}

impl Setting {
    /// The effective value as it may be shown: secrets and the credentials
    /// of URLs are masked.
    pub fn shown(&self) -> Option<String> {
        self.value.as_deref().map(|value| mask(&self.option, value))
    }

    /// [`Setting::file_value`], masked like [`Setting::shown`].
    pub fn file_shown(&self) -> Option<String> {
        self.file_value
            .as_deref()
            .map(|value| mask(&self.option, value))
    }
}

fn mask(option: &OptionSpec, value: &str) -> String {
    option.mask(value)
}

impl OptionSpec {
    /// `value` as it may be shown: a secret is replaced, and so are the
    /// credentials of a URL.
    pub fn mask(&self, value: &str) -> String {
        if self.secret {
            return MASK.to_owned();
        }
        // `scheme://user:password@host/…` keeps scheme and host. A password
        // may hold an unescaped `/`, `?` or `#`, so everything up to the last
        // `@` goes; a URL with an `@` further back loses more than needed,
        // which is the safe side.
        match value.split_once("://") {
            Some((scheme, rest)) => match rest.rfind('@') {
                Some(at) => format!("{scheme}://{MASK}{}", &rest[at..]),
                None => value.to_owned(),
            },
            None => value.to_owned(),
        }
    }
}

/// The options of a clap command that the file may set.
pub struct Schema {
    command: Command,
    /// `command` with [`PROBE`] accepted in place of any subcommand.
    probe: Command,
    tables: Vec<String>,
    options: Vec<OptionSpec>,
}

impl Schema {
    /// `tables` names the subcommands whose own options go into a table of
    /// the same name. `reserved` are options the file cannot set, such as the
    /// one that selects the file.
    pub fn new(command: Command, tables: &[&str], reserved: &[&str]) -> Self {
        let mut options: Vec<OptionSpec> = Vec::new();
        // A hidden option is for tests and has no place among the settings.
        let allowed = |arg: &clap::Arg| {
            arg.get_long()
                .filter(|long| !reserved.contains(long) && !arg.is_hide_set())
                .map(str::to_owned)
        };
        for arg in command.get_arguments() {
            if let Some(key) = allowed(arg) {
                options.push(spec(arg, key, None, None));
            }
        }
        for subcommand in command.get_subcommands() {
            let name = subcommand.get_name();
            for arg in subcommand.get_arguments() {
                let Some(key) = allowed(arg) else { continue };
                if arg.is_global_set() {
                    // A service option: the same definition on every command
                    // that uses the service.
                    match options
                        .iter_mut()
                        .find(|option| option.table.is_none() && option.key == key)
                    {
                        Some(option) if !option.homes.is_empty() => {
                            option.homes.push(name.to_owned());
                        }
                        Some(_) => {}
                        None => options.push(spec(arg, key, None, Some(name))),
                    }
                } else if tables.contains(&name) {
                    options.push(spec(arg, key, Some(name), Some(name)));
                }
            }
        }
        let names: Vec<String> = command
            .get_subcommands()
            .map(|subcommand| subcommand.get_name().to_owned())
            .collect();
        let hidden = || Command::new(PROBE).hide(true);
        let mut probe = command.clone().subcommand(hidden());
        for name in names {
            probe = probe.mut_subcommand(name, |subcommand| subcommand.subcommand(hidden()));
        }
        Self {
            command,
            probe,
            tables: tables.iter().map(|table| (*table).to_owned()).collect(),
            options,
        }
    }

    /// Every option the file may set: top-level keys first, then the tables.
    pub fn options(&self) -> &[OptionSpec] {
        &self.options
    }

    /// The option for a key as written in a file or on the command line:
    /// `user`, `mpd_address`, `tui.view`.
    pub fn find(&self, name: &str) -> Option<&OptionSpec> {
        let (table, key) = match name.split_once('.') {
            Some((table, key)) => (Some(table), key),
            None => (None, name),
        };
        self.option(table, key)
    }

    fn option(&self, table: Option<&str>, key: &str) -> Option<&OptionSpec> {
        let key = normalize(key);
        self.options
            .iter()
            .find(|option| option.table.as_deref() == table && option.key == key)
    }

    /// The file value for text typed by a person, as for `config set`:
    /// `true`/`false` for flags, numbers for numeric options. The value is
    /// checked with [`Schema::check`].
    pub fn parse_value(&self, option: &OptionSpec, text: &str) -> Result<Value, String> {
        let scalar = |text: &str| match text.trim().parse::<i64>() {
            Ok(number) if option.number => Value::Integer(number),
            _ => Value::String(text.to_owned()),
        };
        let value = match option.kind {
            Kind::Flag => match text.trim().to_ascii_lowercase().as_str() {
                "true" | "yes" | "on" | "1" => Value::Boolean(true),
                "false" | "no" | "off" | "0" => Value::Boolean(false),
                _ => return Err(format!("{} is a flag: use true or false", option.flag())),
            },
            Kind::Count => Value::Integer(
                text.trim()
                    .parse()
                    .map_err(|_| format!("{} takes a whole number", option.flag()))?,
            ),
            Kind::Value => scalar(text),
            // Several values are separated by commas, the way a list is
            // shown; a single one stays a plain value.
            Kind::List => {
                let mut items: Vec<Value> = text
                    .split(',')
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                    .map(scalar)
                    .collect();
                match items.len() {
                    0 => return Err(format!("{} needs a value", option.flag())),
                    1 => items.remove(0),
                    _ => Value::Array(items),
                }
            }
        };
        self.check(option, &value)?;
        Ok(value)
    }

    /// Whether clap accepts `value` for `option`. The error is clap's own
    /// description, on one line.
    pub fn check(&self, option: &OptionSpec, value: &Value) -> Result<(), String> {
        let tokens = tokens(option, value)?;
        let mut args = vec![OsString::from(self.command.get_name())];
        args.extend(option.homes.first().map(OsString::from));
        args.extend(tokens);
        args.push(PROBE.into());
        match self.probe.clone().try_get_matches_from(args) {
            Ok(_) => Ok(()),
            Err(error) => Err(describe(&error)),
        }
    }

    /// Keys of the file that are no option of this build. One file serves
    /// every build on a computer, and a build without a feature does not
    /// know that feature's options, so these are skipped and reported
    /// instead of refused. A misspelt key lands here as well.
    pub fn unknown_keys(&self, file: &ConfigFile) -> Vec<String> {
        file.entries()
            .filter(|(table, key, _)| {
                self.known_table(*table) && self.option(*table, key).is_none()
            })
            .map(|(table, key, _)| qualified(table, key))
            .collect()
    }

    fn known_table(&self, table: Option<&str>) -> bool {
        table.is_none_or(|table| self.tables.iter().any(|known| known == table))
    }

    /// Check every key this build knows: it must have the right type and
    /// hold a value clap accepts. See [`Self::unknown_keys`] for the others.
    pub fn validate(&self, file: &ConfigFile) -> Result<(), ConfigError> {
        for (table, key, value) in file.entries() {
            let name = qualified(table, key);
            let Some(option) = self.option(table, key) else {
                match table {
                    Some(table) if !self.known_table(Some(table)) => {
                        let message = format!("unknown table [{table}]");
                        return Err(ConfigError::key(file.path(), name, message));
                    }
                    _ => continue,
                }
            };
            self.check(option, value)
                .map_err(|message| ConfigError::key(file.path(), name, message))?;
        }
        Ok(())
    }

    /// The command line with the file's values added.
    ///
    /// `matches` is the result of parsing `args` without the file. A key is
    /// added as `--key=value` unless its option was given on the command line
    /// or by its environment variable, so those two keep winning. Options of
    /// the root command go right after the program name, options of a
    /// subcommand right after its name, and only if that subcommand is the
    /// one being run.
    pub fn layer(
        &self,
        args: &[OsString],
        matches: &ArgMatches,
        file: &ConfigFile,
    ) -> Result<Vec<OsString>, ConfigError> {
        self.validate(file)?;
        let subcommand = matches.subcommand_name();
        let mut root = Vec::new();
        let mut nested = Vec::new();
        for (table, key, value) in file.entries() {
            let Some(option) = self.option(table, key) else {
                continue;
            };
            if !option.homes.is_empty()
                && !option.homes.iter().any(|home| Some(&**home) == subcommand)
            {
                continue;
            }
            if given(option, matches).is_some() {
                continue;
            }
            let tokens = tokens(option, value).expect("validated above");
            if option.homes.is_empty() {
                root.extend(tokens);
            } else {
                nested.extend(tokens);
            }
        }
        let mut layered = Vec::with_capacity(args.len() + root.len() + nested.len());
        layered.extend(args.first().cloned());
        layered.extend(root);
        let rest = args.get(1..).unwrap_or_default();
        if nested.is_empty() {
            layered.extend_from_slice(rest);
            return Ok(layered);
        }
        let split = self
            .subcommand_index(args, subcommand.unwrap_or_default())
            .unwrap_or(rest.len());
        layered.extend_from_slice(&rest[..split]);
        layered.extend(nested);
        layered.extend_from_slice(&rest[split..]);
        Ok(layered)
    }

    /// How many arguments after the program name belong to the root command
    /// and the subcommand's name: the subcommand's own arguments start there.
    fn subcommand_index(&self, args: &[OsString], name: &str) -> Option<usize> {
        (1..args.len()).find(|&index| {
            let named = self
                .command
                .find_subcommand(&args[index])
                .is_some_and(|subcommand| subcommand.get_name() == name);
            // The same word may be the value of an option before it. It is
            // the subcommand only if what precedes it is complete without it.
            named && {
                let mut probe = args[..index].to_vec();
                probe.push(PROBE.into());
                self.probe.clone().try_get_matches_from(probe).is_ok()
            }
        })
    }

    /// Every option with its effective value and where that comes from.
    ///
    /// `matches` is the result of parsing the command line without the file.
    /// An option the running command does not accept cannot have been given
    /// as a flag; its environment variable, the file and the default still
    /// apply.
    pub fn settings(&self, matches: &ArgMatches, file: Option<&ConfigFile>) -> Vec<Setting> {
        self.options
            .iter()
            .map(|option| {
                let file_value =
                    file.and_then(|file| file.get_text(option.table.as_deref(), &option.key));
                let (source, value) = if let Some(value) = given(option, matches) {
                    value
                } else if let Some(value) = &file_value {
                    (Source::File, Some(value.clone()))
                } else {
                    (Source::Default, default_value(option))
                };
                Setting {
                    option: option.clone(),
                    value,
                    source,
                    file_value,
                }
            })
            .collect()
    }
}

/// The text after "default:" inside brackets in a help line, such as
/// `--user` in "Pizzamat order identity [default: --user]; …".
fn stated_default(help: &str) -> Option<String> {
    let (before, after) = help.split_once("default: ")?;
    let close = match before.chars().last()? {
        '(' => ')',
        '[' => ']',
        _ => return None,
    };
    let text = after.split(close).next()?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn spec(arg: &clap::Arg, key: String, table: Option<&str>, home: Option<&str>) -> OptionSpec {
    let kind = match arg.get_action() {
        ArgAction::SetTrue | ArgAction::SetFalse => Kind::Flag,
        ArgAction::Count => Kind::Count,
        ArgAction::Append => Kind::List,
        _ => Kind::Value,
    };
    let parser = arg.get_value_parser().type_id();
    let number = [
        TypeId::of::<u8>(),
        TypeId::of::<u16>(),
        TypeId::of::<u32>(),
        TypeId::of::<u64>(),
        TypeId::of::<usize>(),
        TypeId::of::<i8>(),
        TypeId::of::<i16>(),
        TypeId::of::<i32>(),
        TypeId::of::<i64>(),
        TypeId::of::<isize>(),
    ]
    .iter()
    .any(|id| parser == *id);
    let defaults: Vec<String> = arg
        .get_default_values()
        .iter()
        .map(|value| value.to_string_lossy().into_owned())
        .collect();
    let help = arg
        .get_help()
        .map(|help| help.to_string())
        .unwrap_or_default();
    let default = (!defaults.is_empty() && kind != Kind::Flag).then(|| defaults.join(", "));
    let group = match (arg.get_help_heading(), table) {
        (Some(heading), _) => heading.trim_end_matches(" options").to_owned(),
        (None, Some(table)) => table.to_uppercase(),
        (None, None) => "General".to_owned(),
    };
    OptionSpec {
        fallback: default.is_none().then(|| stated_default(&help)).flatten(),
        group,
        key,
        table: table.map(str::to_owned),
        kind,
        // clap's marker for "do not print this option's environment value".
        secret: arg.is_hide_env_values_set(),
        env: arg.get_env().map(OsStr::to_owned),
        default,
        help,
        possible: arg
            .get_possible_values()
            .iter()
            .filter(|value| !value.is_hide_set())
            .map(|value| value.get_name().to_owned())
            .collect(),
        id: arg.get_id().to_string(),
        number,
        homes: home.into_iter().map(str::to_owned).collect(),
    }
}

/// The command line arguments that set `option` to the file's `value`.
fn tokens(option: &OptionSpec, value: &Value) -> Result<Vec<OsString>, String> {
    let flag = option.flag();
    let scalar = |value: &Value| match value {
        Value::String(text) => Ok(text.clone()),
        Value::Integer(_) | Value::Float(_) | Value::Boolean(_) => Ok(value.to_string()),
        _ => Err(format!("{flag} takes a string or a number")),
    };
    // One argument per value, so a value starting with `-` stays a value.
    let assign = |text: String| OsString::from(format!("{flag}={text}"));
    match option.kind {
        Kind::Flag => match value {
            Value::Boolean(true) => Ok(vec![flag.clone().into()]),
            Value::Boolean(false) => Ok(Vec::new()),
            _ => Err(format!("{flag} is a flag: use true or false")),
        },
        Kind::Count => match value {
            Value::Integer(count @ 0..=255) => Ok(vec![flag.clone().into(); *count as usize]),
            _ => Err(format!("{flag} takes a whole number from 0 to 255")),
        },
        Kind::Value => Ok(vec![assign(scalar(value)?)]),
        Kind::List => match value {
            Value::Array(values) => values
                .iter()
                .map(|value| scalar(value).map(assign))
                .collect(),
            value => Ok(vec![assign(scalar(value)?)]),
        },
    }
}

fn default_value(option: &OptionSpec) -> Option<String> {
    match option.kind {
        Kind::Flag => Some("false".into()),
        Kind::Count => Some("0".into()),
        Kind::Value | Kind::List => option.default.clone(),
    }
}

/// The value of an option given on the command line or by its environment
/// variable, which both rank above the file.
fn given(option: &OptionSpec, matches: &ArgMatches) -> Option<(Source, Option<String>)> {
    // A global option is recorded at the level it was typed at and below, so
    // look at the root, the subcommand, and so on down.
    let mut level = Some(matches);
    while let Some(matches) = level {
        // Asking a level about an option it does not have would panic.
        if matches.try_contains_id(&option.id).is_ok()
            && matches.value_source(&option.id) == Some(ValueSource::CommandLine)
        {
            let value = match option.kind {
                Kind::Flag => Some("true".to_owned()),
                Kind::Count => Some(matches.get_count(&option.id).to_string()),
                Kind::Value | Kind::List => matches.get_raw(&option.id).map(|values| {
                    values
                        .map(|value| value.to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join(", ")
                }),
            };
            return Some((Source::Flag, value));
        }
        level = matches.subcommand().map(|(_, matches)| matches);
    }
    // Read the variable itself: the running command may not have the option.
    let value = std::env::var_os(option.env.as_ref()?)?;
    let value = value.to_string_lossy().into_owned();
    Some((
        Source::Env,
        Some(match option.kind {
            // clap accepts `true` and `false` in a flag's variable.
            Kind::Flag => (value == "true").to_string(),
            _ => value,
        }),
    ))
}

/// clap's description of an error on one line, without the usage and help
/// lines.
pub fn describe(error: &clap::Error) -> String {
    let text = error.render().to_string();
    let description = text.split("\n\n").next().unwrap_or_default();
    let description = description.strip_prefix("error: ").unwrap_or(description);
    description.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use clap::{Arg, ArgAction, value_parser};

    use super::*;

    fn command() -> Command {
        let service = || {
            Arg::new("mpd_address")
                .long("mpd-address")
                .global(true)
                .default_value("audiomaster")
        };
        Command::new("subraumctl")
            .subcommand_required(true)
            .arg(
                Arg::new("broker")
                    .long("broker")
                    .short('b')
                    .global(true)
                    .default_value("tcp://default"),
            )
            .arg(
                Arg::new("keep_alive")
                    .long("keep-alive")
                    .global(true)
                    .default_value("60")
                    .value_parser(value_parser!(u64).range(1..=3600)),
            )
            .arg(
                Arg::new("password")
                    .long("password")
                    .global(true)
                    .env("SUBRAUMCTL_CONFIG_TEST_PASSWORD")
                    .hide_env_values(true),
            )
            .arg(
                Arg::new("verbose")
                    .long("verbose")
                    .short('v')
                    .global(true)
                    .action(ArgAction::Count),
            )
            .arg(Arg::new("config_file").long("config-file").global(true))
            .subcommand(Command::new("status"))
            .subcommand(
                Command::new("music")
                    .arg(service())
                    .subcommand_required(true)
                    .subcommand(Command::new("play")),
            )
            .subcommand(
                Command::new("tui")
                    .arg(service())
                    .arg(
                        Arg::new("view")
                            .long("view")
                            .default_value("overview")
                            .value_parser(["overview", "tui", "audio"]),
                    )
                    .arg(
                        Arg::new("no_safe_mode")
                            .long("no-safe-mode")
                            .action(ArgAction::SetTrue),
                    ),
            )
    }

    fn schema() -> Schema {
        Schema::new(command(), &["tui"], &["config-file"])
    }

    fn file(text: &str) -> ConfigFile {
        ConfigFile::parse(Path::new("/c.toml"), text).unwrap()
    }

    fn layer(args: &[&str], text: &str) -> Result<Vec<String>, String> {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let matches = command().try_get_matches_from(&args).unwrap();
        schema()
            .layer(&args, &matches, &file(text))
            .map(|args| {
                args.iter()
                    .map(|arg| arg.to_string_lossy().into_owned())
                    .collect()
            })
            .map_err(|error| error.to_string())
    }

    const FILE: &str = "broker = \"tcp://file\"\nkeep_alive = 30\nverbose = 2\n\
        mpd-address = \"file-mpd\"\n\n[tui]\nview = \"audio\"\nno-safe-mode = true\n";

    #[test]
    fn options_are_read_from_the_command() {
        let schema = schema();
        let names: Vec<String> = schema.options().iter().map(OptionSpec::name).collect();
        assert_eq!(
            names,
            [
                "broker",
                "keep-alive",
                "password",
                "verbose",
                "mpd-address",
                "tui.view",
                "tui.no-safe-mode"
            ]
        );
        assert!(schema.find("password").unwrap().secret);
        assert_eq!(schema.find("tui.view").unwrap().possible.len(), 3);
        assert_eq!(schema.find("mpd_address").unwrap().homes, ["music", "tui"]);
    }

    #[test]
    fn file_values_go_where_their_option_is_accepted() {
        // A command without the service: only the global keys apply.
        assert_eq!(
            layer(&["subraumctl", "status"], FILE).unwrap(),
            [
                "subraumctl",
                "--broker=tcp://file",
                "--keep-alive=30",
                "--verbose",
                "--verbose",
                "status"
            ]
        );
        // The service key follows the subcommand's name; [tui] is not for it.
        assert_eq!(
            layer(
                &["subraumctl", "music", "play"],
                "mpd_address = \"m\"\n[tui]\nview = \"tui\""
            )
            .unwrap(),
            ["subraumctl", "music", "--mpd-address=m", "play"]
        );
        assert_eq!(
            layer(
                &["subraumctl", "tui"],
                "mpd-address = \"m\"\n[tui]\nview = \"audio\"\nno-safe-mode = true"
            )
            .unwrap(),
            [
                "subraumctl",
                "tui",
                "--mpd-address=m",
                "--no-safe-mode",
                "--view=audio"
            ]
        );
    }

    #[test]
    fn flags_and_environment_win_over_the_file() {
        // The first `tui` is the broker, not the subcommand.
        let layered = layer(
            &["subraumctl", "-b", "tui", "tui", "--view", "tui", "-v"],
            FILE,
        )
        .unwrap();
        assert_eq!(
            layered,
            [
                "subraumctl",
                "--keep-alive=30",
                "-b",
                "tui",
                "tui",
                "--mpd-address=file-mpd",
                "--no-safe-mode",
                "--view",
                "tui",
                "-v"
            ]
        );
        // The second parse agrees with the rule for every layer.
        let matches = command().try_get_matches_from(&layered).unwrap();
        let tui = matches.subcommand_matches("tui").unwrap();
        assert_eq!(tui.get_one::<String>("broker").unwrap(), "tui");
        assert_eq!(*tui.get_one::<u64>("keep_alive").unwrap(), 30);
        assert_eq!(tui.get_one::<String>("view").unwrap(), "tui");
        assert_eq!(tui.get_count("verbose"), 1);
        assert!(tui.get_flag("no_safe_mode"));

        // Only this test has `password` in its file, so the variable cannot
        // disturb the others.
        let text = "password = \"file\"";
        assert_eq!(
            layer(&["subraumctl", "status"], text).unwrap(),
            ["subraumctl", "--password=file", "status"]
        );
        // SAFETY: no other test reads the environment for this option.
        unsafe { std::env::set_var("SUBRAUMCTL_CONFIG_TEST_PASSWORD", "env") };
        assert_eq!(
            layer(&["subraumctl", "status"], text).unwrap(),
            ["subraumctl", "status"]
        );
        let matches = command()
            .try_get_matches_from(["subraumctl", "status"])
            .unwrap();
        let settings = schema().settings(&matches, Some(&file(text)));
        let password = settings
            .iter()
            .find(|setting| setting.option.key == "password")
            .unwrap();
        assert_eq!(
            (password.source, password.value.as_deref()),
            (Source::Env, Some("env"))
        );
        unsafe { std::env::remove_var("SUBRAUMCTL_CONFIG_TEST_PASSWORD") };
    }

    #[test]
    fn keys_this_build_does_not_know_are_skipped_and_listed() {
        let file = file(
            "brokr = 1\nview = \"audio\"\nconfig-file = \"x\"\nkeep-alive = 30\n\
             [tui]\nbroker = \"x\"\nupdate-chek = true\n",
        );
        let schema = schema();
        assert!(schema.validate(&file).is_ok());
        assert_eq!(
            schema.unknown_keys(&file),
            [
                "brokr",
                "config-file",
                "view",
                "tui.broker",
                "tui.update-chek"
            ]
        );
    }

    #[test]
    fn file_errors_name_the_key_the_file_and_the_reason() {
        for (text, expected) in [
            (
                "[music]\nx = 1",
                "config file /c.toml: music.x: unknown table [music]",
            ),
            (
                "[tui]\nno-safe-mode = \"yes\"",
                "config file /c.toml: tui.no-safe-mode: --no-safe-mode is a flag: use true or false",
            ),
            (
                "broker = [1]",
                "config file /c.toml: broker: --broker takes a string or a number",
            ),
            (
                "keep-alive = 0",
                "config file /c.toml: keep-alive: invalid value '0' for '--keep-alive <keep_alive>': 0 is not in 1..=3600",
            ),
        ] {
            assert_eq!(
                layer(&["subraumctl", "status"], text).unwrap_err(),
                expected
            );
        }
        let view = layer(&["subraumctl", "status"], "[tui]\nview = \"nope\"").unwrap_err();
        assert!(
            view.starts_with(
                "config file /c.toml: tui.view: invalid value 'nope' for '--view <view>'"
            ) && view.contains("possible values: overview, tui, audio"),
            "{view}"
        );
    }

    #[test]
    fn settings_report_value_and_source_and_mask_secrets() {
        let args = ["subraumctl", "tui", "--password", "hunter2", "--view=audio"];
        let matches = command().try_get_matches_from(args).unwrap();
        let text =
            "broker = \"tcp://me:pw@host:1883/x\"\npassword = \"other\"\n[tui]\nview = \"tui\"";
        let settings = schema().settings(&matches, Some(&file(text)));
        let get = |name: &str| {
            let setting = settings
                .iter()
                .find(|setting| setting.option.name() == name)
                .unwrap();
            (setting.source, setting.shown())
        };
        assert_eq!(
            get("broker"),
            (Source::File, Some("tcp://********@host:1883/x".into()))
        );
        assert_eq!(get("password"), (Source::Flag, Some(MASK.into())));
        assert_eq!(get("keep-alive"), (Source::Default, Some("60".into())));
        assert_eq!(get("tui.view"), (Source::Flag, Some("audio".into())));
        assert_eq!(
            get("tui.no-safe-mode"),
            (Source::Default, Some("false".into()))
        );
        let password = settings
            .iter()
            .find(|s| s.option.key == "password")
            .unwrap();
        assert_eq!(password.file_shown(), Some(MASK.into()));
    }

    #[test]
    fn a_default_the_help_text_states_is_the_fallback() {
        assert_eq!(
            stated_default("MQTT client id (default: subraumctl-<8 hex>)").as_deref(),
            Some("subraumctl-<8 hex>")
        );
        assert_eq!(
            stated_default("Order identity [default: --user]; use the same").as_deref(),
            Some("--user")
        );
        assert_eq!(stated_default("MPD address; port defaults to 6600"), None);
        assert_eq!(stated_default("the default: none"), None);
    }

    #[test]
    fn typed_values_become_the_right_toml_type() {
        let schema = schema();
        let parse = |name: &str, text: &str| schema.parse_value(schema.find(name).unwrap(), text);
        assert_eq!(parse("keep-alive", "30"), Ok(Value::Integer(30)));
        assert_eq!(parse("broker", "30"), Ok(Value::String("30".into())));
        assert_eq!(parse("tui.no-safe-mode", "on"), Ok(Value::Boolean(true)));
        assert_eq!(parse("verbose", "2"), Ok(Value::Integer(2)));
        assert!(parse("keep-alive", "0").unwrap_err().contains("1..=3600"));
        assert!(
            parse("tui.view", "nope")
                .unwrap_err()
                .contains("possible values")
        );
        assert!(parse("tui.no-safe-mode", "maybe").is_err());
    }
}
