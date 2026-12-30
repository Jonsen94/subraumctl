//! The `update` command, and the update settings the TUI is started with.

use std::io::{self, BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::time::Duration;

use eyre::{Result, eyre};
use serde_json::{Value, json};

use crate::cli::{GlobalArgs, UpdateArgs, UpdateOpts};
use crate::output::DryRun;
use crate::update::{Build, Check, Client, Refusal, Source, State};

const CHECK_TIMEOUT: Duration = Duration::from_secs(15);

fn source(options: &UpdateOpts) -> Result<Source> {
    Source::new(&options.update_repo, &options.update_api_url).map_err(|error| eyre!(error))
}

/// The executable an update would replace, or why this build cannot be
/// updated in place.
fn executable(build: &Build) -> Result<PathBuf, Refusal> {
    let path = crate::update::resolve_executable()?;
    match crate::update::local_refusal(build, &path) {
        Some(refusal) => Err(refusal),
        None => Ok(path),
    }
}

pub fn tui_options(args: &crate::cli::TuiArgs) -> Result<crate::tui::UpdateOptions> {
    Ok(crate::tui::UpdateOptions {
        build: Build::compiled(crate::cli::VERSION),
        source: source(&args.update)?,
        check_on_start: args.update_check,
        state_file: crate::update::state_path(),
        executable: crate::update::resolve_executable(),
    })
}

pub async fn run(global: &GlobalArgs, args: UpdateArgs) -> Result<()> {
    let source = source(&args.source)?;
    if global.dry_run {
        // Which files an update downloads is only known from this answer.
        return DryRun::http("GET", &source.check_url(), Value::Null)
            .print(global.json, global.quiet);
    }
    let build = Build::compiled(crate::cli::VERSION);
    let executable = executable(&build);
    if !args.check {
        // Known without asking GitHub: say so instead of failing later.
        if let Err(refusal) = &executable {
            return Err(refusal.clone().into());
        }
    }

    let client = Client::new(source)?;
    let check = client.check(&build, CHECK_TIMEOUT).await?;
    remember(&check);

    let release = check.update(&build);
    let refusal = executable
        .as_ref()
        .err()
        .cloned()
        .or_else(|| release.and_then(|release| release.refusal(&build)));
    let report = Report {
        global,
        repo: client.source().repo(),
        build: &build,
        check: &check,
        refusal: refusal.as_ref(),
    };
    let (Some(release), false) = (release, args.check) else {
        report.print(false, release.is_some());
        return Ok(());
    };
    let executable = match (executable, refusal.clone()) {
        (Ok(executable), None) => executable,
        (Err(refusal), _) | (Ok(_), Some(refusal)) => return Err(refusal.into()),
    };

    let interactive =
        !global.json && !global.quiet && io::stdin().is_terminal() && io::stdout().is_terminal();
    if !args.yes {
        if !interactive {
            report.print(false, true);
            return Ok(());
        }
        report.print(false, false);
        if !confirm(&format!("Install {} now?", release.version))? {
            println!("Not updated");
            return Ok(());
        }
    }
    client.install(&build, release, &executable).await?;
    if global.json {
        report.print(true, false);
    } else if !global.quiet {
        println!(
            "Updated {} from {} to {}; the new version runs from the next start",
            executable.display(),
            build.version,
            release.version
        );
    }
    Ok(())
}

/// The explicit check also counts for the TUI: it shows this result and does
/// not check again within a day. Failing to write the file is not an error
/// of the command.
fn remember(check: &Check) {
    if let Some(path) = crate::update::state_path() {
        let mut state = State::load(&path);
        state.record(check, crate::update::unix_now());
        let _ = state.save(&path);
    }
}

fn confirm(question: &str) -> Result<bool> {
    print!("{question} [y/N] ");
    io::stdout().flush()?;
    let mut answer = String::new();
    io::stdin().lock().read_line(&mut answer)?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes" | "Yes"))
}

struct Report<'a> {
    global: &'a GlobalArgs,
    repo: &'a str,
    build: &'a Build,
    check: &'a Check,
    /// Why an update cannot be installed here, if it cannot.
    refusal: Option<&'a Refusal>,
}

impl Report<'_> {
    /// `hint` adds how to install an available update.
    fn print(&self, updated: bool, hint: bool) {
        let current = &self.build.version;
        let update = self.check.update(self.build);
        if self.global.json {
            let latest = self.check.latest.as_ref();
            println!(
                "{}",
                json!({
                    "current": current,
                    "current_is_release": self.check.current_is_release,
                    "latest": latest.map(|release| &release.version),
                    "published_at": latest.map(|release| &release.published_at),
                    "update_available": update.is_some() && !updated,
                    "can_self_update": self.refusal.is_none(),
                    "refusal": self.refusal.map(ToString::to_string),
                    "updated": updated,
                })
            );
            return;
        }
        if self.global.quiet {
            return;
        }
        let Some(release) = update else {
            match &self.check.latest {
                Some(_) => println!("subraumctl {current} is the latest release"),
                None => println!("{} has no releases", self.repo),
            }
            return;
        };
        println!(
            "subraumctl {} is available (published {}); this is {current}",
            release.version, release.published_at
        );
        if !self.check.current_is_release {
            println!(
                "{current} is not a release of {}, so it may be newer than that",
                self.repo
            );
        }
        match self.refusal {
            Some(refusal) => println!("It cannot be installed by subraumctl: {refusal}"),
            None if hint => println!("Run `subraumctl update --yes` to install it"),
            None => {}
        }
    }
}
