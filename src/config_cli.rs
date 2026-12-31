//! The `config` command: show and edit the configuration file.

use std::path::Path;

use eyre::{Result, bail, ensure, eyre};
use serde_json::json;

use crate::cli::{ConfigCommand, GlobalArgs};
use crate::config::ConfigFile;
use crate::output::DryRun;

pub fn run(global: &GlobalArgs, command: ConfigCommand) -> Result<()> {
    let context = &global.config;
    let path = context.path.as_deref().ok_or_else(|| {
        eyre!(
            "no configuration directory: neither XDG_CONFIG_HOME nor HOME is set; \
             name a file with --config-file"
        )
    });
    match command {
        ConfigCommand::Path => {
            let path = path?;
            if global.json {
                println!("{}", json!({"path": path, "exists": path.exists()}));
            } else if !global.quiet {
                println!("{}", path.display());
            }
            Ok(())
        }
        ConfigCommand::Show => {
            if let Some(error) = &context.error {
                bail!("{error}");
            }
            for setting in &context.settings {
                let name = setting.option.name();
                if global.json {
                    println!(
                        "{}",
                        json!({
                            "key": name,
                            "value": setting.shown(),
                            "source": setting.source.as_str(),
                            "secret": setting.option.secret,
                        })
                    );
                } else if !global.quiet {
                    println!(
                        "{name:<24} {:<8} {}",
                        setting.source.as_str(),
                        // Without a value the program decides; say how, if known.
                        setting
                            .shown()
                            .unwrap_or_else(|| match &setting.option.fallback {
                                Some(fallback) => format!("({fallback})"),
                                None => "-".into(),
                            })
                    );
                }
            }
            // Keys of the file that this build has no option for.
            for key in &context.ignored {
                if global.json {
                    println!("{}", json!({"key": key, "source": "file", "ignored": true}));
                } else if !global.quiet {
                    println!(
                        "{key:<24} {:<8} (not an option of this build, ignored)",
                        "file"
                    );
                }
            }
            Ok(())
        }
        ConfigCommand::Set { key, value } => {
            let path = editable(global, path?)?;
            let schema = crate::cli::config::schema();
            let option = schema.find(&key).ok_or_else(|| unknown(&key))?;
            let value = schema
                .parse_value(option, &value)
                .map_err(|error| eyre!("{}: {error}", option.name()))?;
            let mut file = ConfigFile::load_or_empty(path)?;
            file.set(option.table.as_deref(), &option.key, value.clone());
            // Never print a password, not even the one just typed, nor the
            // credentials inside a URL.
            let shown = option.mask(&value.to_string());
            write(global, &file, &format!("{} = {shown}", option.name()))
        }
        ConfigCommand::Unset { key } => {
            let path = editable(global, path?)?;
            let mut file = ConfigFile::load_or_empty(path)?;
            // A key the file should not have had is removed by the name it
            // has there, so a typo can be repaired with this command.
            let (table, name) = match key.split_once('.') {
                Some((table, name)) => (Some(table), name),
                None => (None, key.as_str()),
            };
            ensure!(
                file.unset(table, name),
                "{key} is not set in {}",
                path.display()
            );
            write(global, &file, &format!("remove {key}"))
        }
    }
}

fn editable<'a>(global: &GlobalArgs, path: &'a Path) -> Result<&'a Path> {
    ensure!(
        !global.config.disabled,
        "--no-config: there is no configuration file to edit"
    );
    Ok(path)
}

fn unknown(key: &str) -> eyre::Report {
    eyre!("unknown option '{key}'; `subraumctl config show` lists the options")
}

fn write(global: &GlobalArgs, file: &ConfigFile, change: &str) -> Result<()> {
    let path = file.path();
    if global.dry_run {
        return DryRun::file(path, change).print(global.json, global.quiet);
    }
    file.save()
        .map_err(|error| eyre!("failed to write {}: {error}", path.display()))?;
    if global.json {
        println!("{}", json!({"path": path, "change": change}));
    } else if !global.quiet {
        println!("{}: {change}", path.display());
    }
    Ok(())
}
