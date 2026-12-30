use super::*;
use crate::influx::Mode;
use choice::Choice;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ReadPower {
    /// average (default): last 15 minutes; latest: newest meter record with timestamp.
    mode: Option<Choice<Mode>>,
}

pub(super) fn register<B: super::super::backend::Backend>(
    server: &mut McpServer,
    backend: Arc<B>,
) -> Result<()> {
    add(
        server,
        "power_status",
        "Read meter power in watts (W) for L1, L2, L3 and total, the same unit as power_history. Optional mode: average (15 minutes, default) or latest (newest meter record with its Unix millisecond timestamp, possibly old). Missing readings are null. This is power, not energy in kWh.",
        Group::Power,
        Access::Read,
        move |args: ReadPower, context| {
            let backend = backend.clone();
            async move {
                backend
                    .power(args.mode.map_or_else(Mode::default, |mode| mode.0), context)
                    .await
            }
        },
    )
}
