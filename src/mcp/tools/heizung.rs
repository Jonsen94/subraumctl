use super::*;
use crate::heizung::{DEFAULT_DURATION, Request, Room};
use choice::Choice;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ReadRooms {
    /// Rooms to read; omitted or empty means all six rooms.
    #[serde(default)]
    rooms: Vec<Choice<Room>>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SetRooms {
    /// Explicit room selection; required unless all is true.
    #[serde(default)]
    rooms: Vec<Choice<Room>>,
    #[serde(default)]
    all: bool,
    /// Target in Celsius, 15..=25 in 0.1-degree steps.
    #[schemars(range(min = 15, max = 25))]
    temperature: f64,
    /// Minutes before returning to standby (default 180); 0 resets the timer.
    #[serde(default = "default_duration")]
    #[schemars(range(min = 0, max = 35791))]
    duration_minutes: u32,
}

fn default_duration() -> u32 {
    DEFAULT_DURATION
}

/// `heizung_set` takes minutes, so the read reports minutes as well.
fn remaining_minutes(mut status: Value) -> Value {
    let rooms = status.get_mut("rooms").and_then(Value::as_array_mut);
    for room in rooms.into_iter().flatten() {
        let Some(fields) = room.as_object_mut() else {
            continue;
        };
        if let Some(seconds) = fields.remove("remaining_seconds").and_then(|v| v.as_f64()) {
            fields.insert(
                "remaining_minutes".into(),
                json!((seconds / 6.0).round() / 10.0),
            );
        }
    }
    status
}

pub(super) fn register<B: super::super::backend::Backend>(
    server: &mut McpServer,
    backend: Arc<B>,
) -> Result<()> {
    add(
        server,
        "heizung_rooms",
        "List known heating rooms.",
        Group::Heizung,
        Access::Read,
        |_: Empty, _| async {
            Ok(json!({"rooms": Room::ALL.iter().map(|room| room.name()).collect::<Vec<_>>()}))
        },
    )?;
    {
        let backend = backend.clone();
        add(
            server,
            "heizung_status",
            "Read the heating target (target_celsius) and the time left until standby (remaining_minutes) for the selected rooms, all rooms when omitted. These are settings, not measured temperatures: use climate_status for those.",
            Group::Heizung,
            Access::Read,
            move |args: ReadRooms, context| {
                let backend = backend.clone();
                let request = Request::get(args.rooms.into_iter().map(|room| room.0).collect());
                async move {
                    backend
                        .heizung(request?, context)
                        .await
                        .map(remaining_minutes)
                }
            },
        )?;
    }
    add(
        server,
        "heizung_set",
        "Set the heating target in degrees Celsius (15 to 25, steps of 0.1) for the given rooms or all rooms, for duration_minutes (default 180). The acknowledgement is not a measured temperature.",
        Group::Heizung,
        Access::Write,
        move |args: SetRooms, context| {
            let backend = backend.clone();
            async move {
                eyre::ensure!(
                    args.all == args.rooms.is_empty(),
                    "set exactly one of `rooms` (names from heizung_rooms) and `all`: true"
                );
                let rooms = if args.all {
                    Room::ALL.to_vec()
                } else {
                    args.rooms.into_iter().map(|room| room.0).collect()
                };
                let request = Request::set(rooms, args.temperature, args.duration_minutes)?;
                backend.heizung(request, context).await
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remaining_time_is_reported_in_minutes_like_the_setting() {
        let status = json!({"rooms": [
            {"room": "hack", "target_celsius": 21.5, "remaining_seconds": 10798},
        ]});
        assert_eq!(
            remaining_minutes(status),
            json!({"rooms": [
                {"room": "hack", "target_celsius": 21.5, "remaining_minutes": 180.0},
            ]})
        );
    }
}
