//! The binary under test, as every integration test starts it.
use std::process::Command;

/// `subraumctl`, cut off from the configuration file of whoever runs the
/// tests: their settings must not change what a test sends or expects.
pub fn subraumctl() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_subraumctl"));
    command.env("SUBRAUMCTL_NO_CONFIG", "true");
    command
}
