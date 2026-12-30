//! Parsing the command line with the configuration file underneath it.
//!
//! [`parse`] is what `main` calls instead of `Cli::parse`. Every option keeps
//! one rule: a command line flag wins over the environment variable, which
//! wins over the configuration file, which wins over the built-in default.
//! See `subraumctl_config` for how the file's values reach clap.

use std::ffi::OsString;
use std::path::PathBuf;

use clap::error::ErrorKind;
use clap::{CommandFactory, FromArgMatches, Parser};
use subraumctl_config::{ConfigError, ConfigFile, Schema, Setting};

use crate::{Cli, CliCommand};

/// The subcommands whose own options have a table in the file.
const TABLES: &[&str] = &["tui"];

/// Options that decide which file is read cannot come from a file.
const RESERVED: &[&str] = &["config-file", "no-config"];

/// What the configuration file contributed to this run.
#[derive(Clone, Debug, Default)]
pub struct Context {
    /// The file that is read and edited: `--config-file`, else the default
    /// path. `None` without a config directory.
    pub path: Option<PathBuf>,
    /// The path was named with `--config-file` or `SUBRAUMCTL_CONFIG`.
    pub explicit: bool,
    /// `--no-config` was given: the file is not read.
    pub disabled: bool,
    /// The file, if it exists and was read.
    pub file: Option<ConfigFile>,
    /// Why the file could not be used. Only the `config` command runs with
    /// this set; every other command fails instead.
    pub error: Option<ConfigError>,
    /// Every option with its effective value and source.
    pub settings: Vec<Setting>,
    /// Keys of the file that this build has no option for; they are skipped.
    pub ignored: Vec<String>,
}

/// The options the file may set, read from the command line definition.
pub fn schema() -> Schema {
    Schema::new(Cli::command(), TABLES, RESERVED)
}

/// Parse the process arguments; print the error and exit on failure.
pub fn parse() -> Cli {
    let cli = parse_from(std::env::args_os().collect()).unwrap_or_else(|error| error.exit());
    let config = &cli.global.config;
    if let (false, Some(path)) = (cli.global.quiet, &config.path) {
        for key in &config.ignored {
            eprintln!(
                "subraumctl: warning: config file {}: {key} is not an option of this build \
                 and is ignored (see `subraumctl config show`)",
                path.display()
            );
        }
    }
    cli
}

/// Parse `args` (with the program name first) on top of the configuration
/// file.
pub fn parse_from(args: Vec<OsString>) -> Result<Cli, clap::Error> {
    // Without the file first: this shows which options the command line and
    // the environment set, and which file to read.
    let matches = Cli::command().try_get_matches_from(&args)?;
    let mut cli = Cli::from_arg_matches(&matches)?;
    let schema = schema();
    let mut context = Context {
        explicit: cli.global.config_file.is_some(),
        path: cli
            .global
            .config_file
            .clone()
            .or_else(subraumctl_config::default_path),
        disabled: cli.global.no_config,
        ..Context::default()
    };

    let loaded = match &context.path {
        Some(path) if !context.disabled => match ConfigFile::load(path) {
            // Only a file somebody asked for has to exist.
            Ok(None) if context.explicit => Err(ConfigError {
                path: path.clone(),
                key: None,
                message: "file not found".into(),
            }),
            other => other,
        },
        _ => Ok(None),
    };
    let layered = loaded.and_then(|file| match file {
        Some(file) => schema
            .layer(&args, &matches, &file)
            .map(|layered| Some((file, layered))),
        None => Ok(None),
    });
    match layered {
        Ok(Some((file, layered))) => {
            cli = Cli::try_parse_from(&layered).map_err(|error| {
                // Each value was accepted on its own, so this is a rule
                // between options, at least one of them from the file.
                Cli::command().error(
                    error.kind(),
                    format!(
                        "{} (with the options from the config file {})",
                        subraumctl_config::describe(&error),
                        file.path().display()
                    ),
                )
            })?;
            context.ignored = schema.unknown_keys(&file);
            context.file = Some(file);
        }
        Ok(None) => {}
        // `config` is the command that repairs a broken file.
        Err(error) if matches!(cli.command, CliCommand::Config(_)) => context.error = Some(error),
        Err(error) => return Err(Cli::command().error(ErrorKind::ValueValidation, error)),
    }
    context.settings = schema.settings(&matches, context.file.as_ref());
    cli.global.config = context;
    Ok(cli)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TuiArgs, TuiView};

    /// A config file in a fresh directory under the system temp dir.
    fn file(name: &str, text: &str) -> String {
        let directory = std::env::temp_dir().join(format!(
            "subraumctl-cli-config-{name}-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("config.toml");
        std::fs::write(&path, text).unwrap();
        path.to_string_lossy().into_owned()
    }

    fn parse(path: &str, args: &[&str]) -> Result<Cli, String> {
        // The variable would switch off the file these tests are about.
        std::env::remove_var("SUBRAUMCTL_NO_CONFIG");
        let mut all = vec!["subraumctl", "--config-file", path];
        all.extend(args);
        parse_from(all.into_iter().map(OsString::from).collect()).map_err(|e| e.to_string())
    }

    #[test]
    fn the_file_fills_in_what_the_command_line_leaves_open() {
        let path = file(
            "layers",
            "broker = \"tcp://file:1883\"\nkeep_alive = 30\nheizung-timeout = 7\n\
             mpd-address = \"file-mpd\"\n\n[tui]\nview = \"audio\"\nno-safe-mode = true\n",
        );
        // A flag wins; the service key reaches the command that has it.
        let cli = parse(&path, &["heizung", "status", "--broker", "tcp://flag:1"]).unwrap();
        let global = cli.resolved_global();
        assert_eq!(global.broker, "tcp://flag:1");
        assert_eq!(global.keep_alive, 30);
        assert_eq!(global.services.heizung.heizung_timeout, 7);
        let source = |key: &str| {
            let settings = &global.config.settings;
            let setting = settings.iter().find(|s| s.option.name() == key).unwrap();
            (setting.source.as_str(), setting.value.clone().unwrap())
        };
        assert_eq!(source("broker"), ("flag", "tcp://flag:1".into()));
        assert_eq!(source("keep-alive"), ("file", "30".into()));
        assert_eq!(source("wait"), ("default", "3".into()));
        assert_eq!(source("tui.view"), ("file", "audio".into()));

        // The [tui] table applies to `tui` only, under its own flags.
        let cli = parse(&path, &["tui", "--view", "power"]).unwrap();
        match &cli.command {
            CliCommand::Tui(TuiArgs {
                view, no_safe_mode, ..
            }) => {
                assert_eq!(*view, TuiView::Power);
                assert!(no_safe_mode);
            }
            other => panic!("unexpected command: {other:?}"),
        }
        assert_eq!(cli.resolved_global().services.mpd.mpd_address, "file-mpd");

        // --no-config leaves the built-in defaults.
        let cli = parse(&path, &["--no-config", "status"]).unwrap();
        assert_eq!(cli.global.keep_alive, 60);
        assert!(cli.global.config.file.is_none());
    }

    #[cfg(feature = "netdetect")]
    #[test]
    fn a_typed_list_is_stored_as_a_list_the_way_it_is_shown() {
        use subraumctl_config::Value;

        let schema = schema();
        let parse = |name: &str, text: &str| schema.parse_value(schema.find(name).unwrap(), text);
        let text = |item: &str| Value::String(item.into());
        assert_eq!(
            parse("network-ssid", "Subraum, Gast"),
            Ok(Value::Array(vec![text("Subraum"), text("Gast")]))
        );
        assert_eq!(parse("network-ssid", "Subraum"), Ok(text("Subraum")));
        assert_eq!(
            parse("network-probe", "10.0.0.1:22, 10.0.0.2:80"),
            Ok(Value::Array(vec![text("10.0.0.1:22"), text("10.0.0.2:80")]))
        );
        assert!(parse("network-ssid", " , ").is_err());
    }

    #[test]
    fn file_problems_are_usage_errors_that_name_file_and_key() {
        let path = file("errors", "keep-alive = 0\n");
        let error = parse(&path, &["status"]).unwrap_err();
        assert!(
            error.contains(&format!(
                "config file {path}: keep-alive: invalid value '0' for '--keep-alive <KEEP_ALIVE>'"
            )),
            "{error}"
        );
        let path = file("unknown", "[tui]\nvieww = \"audio\"\n");
        // A key of another build (or a misspelt one) is skipped, not fatal.
        let cli = parse(&path, &["status"]).unwrap();
        assert_eq!(cli.global.config.ignored, ["tui.vieww"]);
        // The command that edits the file still starts with a broken file.
        let path = file("broken", "keep-alive = 0\n");
        let cli = parse(&path, &["config", "path"]).unwrap();
        assert!(cli.global.config.error.is_some());

        let missing = parse("/nonexistent/subraumctl.toml", &["status"]).unwrap_err();
        assert!(
            missing.contains("config file /nonexistent/subraumctl.toml: file not found"),
            "{missing}"
        );

        // Rules checked after parsing see file values like flags.
        let path = file("session", "no-clean-session = true\nclient-id = \"me\"\n");
        assert!(parse(&path, &["status"]).unwrap().validate().is_ok());
    }
}
