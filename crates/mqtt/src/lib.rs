//! The MQTT side of subraumctl: the broker client, the control commands every
//! front end builds, and the decoding of status payloads.
//!
//! The CLI, TUI and MCP server build the same [`action::ControlCommand`]
//! values, so all of them send byte-identical wire messages.

pub mod action;
mod client;
pub mod decode;
pub mod white_light;

pub use client::*;
