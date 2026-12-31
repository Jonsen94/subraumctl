use std::sync::Arc;

use eyre::{Result, ensure};
use rmcp::schemars::{self, JsonSchema};
use serde::Deserialize;

use super::super::backend::Backend;
use super::{Access, Group, McpServer, add, choice::Choice};
use crate::action::{ControlCommand, DmxAnimation, DmxGroup};
use crate::white_light;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Dmx {
    group: Choice<DmxGroup>,
    animation: Choice<DmxAnimation>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct WhiteLight {
    /// Warm white level, 0..=255.
    warm: u8,
    /// Cold white level, 0..=255.
    cold: u8,
    /// Known cell IDs; select these or set all=true.
    #[serde(default)]
    cells: Vec<String>,
    #[serde(default)]
    all: bool,
}

pub(super) fn register<B: Backend>(server: &mut McpServer, backend: Arc<B>) -> Result<()> {
    let dmx = backend.clone();
    add(
        server,
        "dmx",
        "Select a DMX animation for a known lighting group.",
        Group::Dmx,
        Access::Write,
        move |args: Dmx, context| {
            let backend = dmx.clone();
            async move {
                backend
                    .send(
                        ControlCommand::Dmx {
                            group: args.group.0,
                            animation: args.animation.0,
                        },
                        context,
                    )
                    .await
            }
        },
    )?;
    add(
        server,
        "white_light_apply",
        "Set the warm and cold white levels (each 0 to 255, 0 is off) on the given cells, or on all cells.",
        Group::WhiteLight,
        Access::Write,
        move |args: WhiteLight, context| {
            let backend = backend.clone();
            async move {
                ensure!(
                    args.all == args.cells.is_empty(),
                    "set exactly one of `cells` (ids from white_light_cells) and `all`: true"
                );
                let mut cells = if args.all {
                    white_light::ids().map(str::to_string).collect()
                } else {
                    args.cells
                };
                if let Some(unknown) = cells.iter().find(|id| white_light::find(id).is_none()) {
                    eyre::bail!(
                        "unknown id {unknown:?} in `cells`; white_light_cells lists the valid ids"
                    );
                }
                cells.sort();
                cells.dedup();
                backend
                    .send(
                        ControlCommand::WhiteLight {
                            warm: args.warm,
                            cold: args.cold,
                            cells,
                        },
                        context,
                    )
                    .await
            }
        },
    )
}
