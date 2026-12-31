//! Tracing setup for one-shot commands: logs go to stderr.

use std::io::IsTerminal;

use tracing_subscriber::EnvFilter;

pub fn init_cli(verbose: u8, quiet: bool) {
    let level = if quiet {
        "error"
    } else {
        match verbose {
            0 => "warn",
            1 => "info",
            2 => "debug",
            _ => "trace",
        }
    };
    // The AMQP library logs routine events (returned messages, channels closing
    // during shutdown) as warnings and errors. Failures are reported through the
    // command's own error, so its log is only shown from -vv on.
    let directives = if verbose >= 2 && !quiet {
        level.to_string()
    } else {
        format!("{level},lapin=off")
    };
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(directives));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(std::io::stderr().is_terminal() && std::env::var_os("NO_COLOR").is_none())
        .with_target(false)
        .try_init();
}
