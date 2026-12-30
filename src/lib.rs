//! Control CLI and TUI for the subraum.
//!
//! The work is done by the packages under `crates/`: one base package per
//! transport (`edi` for AMQP, `mqtt`, `http`), one package per part on top of
//! them, and the `cli`, `tui` and `mcp` front ends. This package runs the
//! commands and re-exports the others under their short names.

#[cfg(feature = "audio-pulse")]
mod audio_cli;
pub mod commands;
#[cfg(feature = "user")]
mod presence_cli;
#[cfg(feature = "config")]
mod config_cli;
#[cfg(feature = "strichliste")]
mod strichliste_cli;
#[cfg(feature = "self-update")]
mod update_cli;

#[cfg(feature = "audio-pulse")]
pub use subraumctl_audio as audio;
pub use subraumctl_cli as cli;
pub use subraumctl_climate as climate;
#[cfg(feature = "config")]
pub use subraumctl_config as config;
pub use subraumctl_core::{APP_NAME, logging, output};
pub use subraumctl_edi as edi;
pub use subraumctl_heizung as heizung;
pub use subraumctl_history as history;
pub use subraumctl_http as http;
pub use subraumctl_influx as influx;
#[cfg(feature = "mcp")]
pub use subraumctl_mcp as mcp;
pub use subraumctl_mqtt::{self as mqtt, action, decode, white_light};
pub use subraumctl_music as music;
#[cfg(feature = "netdetect")]
pub use subraumctl_netdetect as netdetect;
pub use subraumctl_pizzamat as pizzamat;
pub use subraumctl_power as power;
#[cfg(feature = "user")]
pub use subraumctl_presence as presence;
pub use subraumctl_smoothiesaur as smoothiesaur;
pub use subraumctl_soundboard as soundboard;
#[cfg(feature = "strichliste")]
pub use subraumctl_strichliste as strichliste;
pub use subraumctl_theme::{color, theme_file};
pub use subraumctl_tui as tui;
#[cfg(feature = "self-update")]
pub use subraumctl_update as update;
