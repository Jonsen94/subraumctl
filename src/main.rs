use std::io::IsTerminal;
use std::process::ExitCode;

use color_eyre::config::{HookBuilder, Theme};

#[tokio::main]
async fn main() -> ExitCode {
    let color = std::io::stderr().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    // The full report is only shown with -v; it is coloured on terminals only.
    let theme = if color { Theme::dark() } else { Theme::new() };
    if let Err(error) = HookBuilder::default().theme(theme).install() {
        eprintln!("subraumctl: {error}");
        return ExitCode::FAILURE;
    }
    // `subraumctl … | head` closes stdout early. println! panics on that;
    // exit quietly like other command line tools instead.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let broken_pipe = info
            .payload_as_str()
            .is_some_and(|message| message.starts_with("failed printing to std"));
        if broken_pipe {
            std::process::exit(141);
        }
        default_hook(info);
    }));
    // With the `config` feature the configuration file is read underneath
    // the command line.
    #[cfg(feature = "config")]
    let cli = subraumctl::cli::config::parse();
    #[cfg(not(feature = "config"))]
    let cli = <subraumctl::cli::Cli as clap::Parser>::parse();
    if let Err(error) = cli.validate() {
        error.exit();
    }
    let verbose = cli.global.verbose > 0;
    match subraumctl::commands::run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(report) => {
            if let Some(status) = report.downcast_ref::<subraumctl::commands::ExitStatus>() {
                return ExitCode::from(status.0);
            }
            if verbose {
                eprintln!("Error: {report:?}");
            } else {
                eprintln!("{}", subraumctl::output::error_line(&report, color));
            }
            ExitCode::FAILURE
        }
    }
}
