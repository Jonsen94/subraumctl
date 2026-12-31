//! Tracing setup for the TUI.
//!
//! `tui-logger`'s tracing subscriber layer makes application logs and
//! paho-mqtt's bridged `log` records appear in the in-app log pane. Nothing is
//! written to stderr while the alternate screen is active.

use eyre::Result;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::prelude::*;

pub fn init_tui(verbose: u8) -> Result<()> {
    let level = match verbose {
        0 => LevelFilter::WARN,
        1 => LevelFilter::INFO,
        2 => LevelFilter::DEBUG,
        _ => LevelFilter::TRACE,
    };
    tracing_subscriber::registry()
        .with(level)
        .with(tui_logger::TuiTracingSubscriberLayer)
        .try_init()
        .map_err(|err| eyre::eyre!("failed to initialize TUI logging: {err}"))?;
    Ok(())
}
