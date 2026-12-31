//! Readers for what `pactl` prints.

use serde_json::Value;

use crate::SinkState;
use crate::pactl::Error;

/// 100% in PulseAudio's volume scale (`PA_VOLUME_NORM`).
const VOLUME_NORM: u64 = 65536;

fn percent(value: u64) -> u16 {
    // Rounded like pactl's own percent column.
    ((value * 100 + VOLUME_NORM / 2) / VOLUME_NORM).min(u64::from(u16::MAX)) as u16
}

fn leading_number(text: &str) -> Option<u64> {
    let digits = text.trim().trim_end_matches('%').trim();
    digits.parse().ok()
}

/// `pactl --format=json list sinks`: name, mute and the loudest channel of
/// every sink. Sinks without these fields are skipped, not an error.
pub fn sinks_json(text: &str) -> Result<Vec<(String, SinkState)>, Error> {
    let value: Value =
        serde_json::from_str(text).map_err(|error| Error::Unexpected(error.to_string()))?;
    let sinks = value
        .as_array()
        .ok_or_else(|| Error::Unexpected("the sink list is not a JSON array".into()))?;
    Ok(sinks
        .iter()
        .filter_map(|sink| {
            let name = sink.get("name")?.as_str()?;
            let muted = sink.get("mute")?.as_bool()?;
            let volume = sink
                .get("volume")?
                .as_object()?
                .values()
                .filter_map(|channel| {
                    channel
                        .get("value")
                        .and_then(Value::as_u64)
                        .map(percent)
                        .or_else(|| {
                            let text = channel.get("value_percent")?.as_str()?;
                            leading_number(text).map(|value| value as u16)
                        })
                })
                .max()?;
            Some((name.to_string(), SinkState { volume, muted }))
        })
        .collect())
}

/// `pactl list sinks` in the C locale, for a pactl that cannot print JSON.
pub fn sinks_text(text: &str) -> Vec<(String, SinkState)> {
    let mut sinks = Vec::new();
    let mut name: Option<&str> = None;
    let mut muted = None;
    for line in text.lines().map(str::trim) {
        if let Some(value) = line.strip_prefix("Name: ") {
            name = Some(value.trim());
            muted = None;
        } else if let Some(value) = line.strip_prefix("Mute: ") {
            muted = Some(value.trim() == "yes");
        } else if let Some(channels) = line.strip_prefix("Volume: ") {
            // front-left: 42290 /  65% / -11.41 dB,   front-right: …
            let volume = channels
                .split(',')
                .filter_map(|channel| leading_number(channel.split('/').nth(1)?))
                .max();
            if let (Some(name), Some(muted), Some(volume)) = (name.take(), muted, volume) {
                sinks.push((
                    name.to_string(),
                    SinkState {
                        volume: volume as u16,
                        muted,
                    },
                ));
            }
        }
    }
    sinks
}

/// One line of `pactl list short modules`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Module {
    pub index: u32,
    pub name: String,
    pub arguments: String,
}

impl Module {
    /// The value of `key=` in the module arguments.
    pub fn argument(&self, key: &str) -> Option<&str> {
        self.arguments
            .split_whitespace()
            .find_map(|argument| argument.strip_prefix(key)?.strip_prefix('='))
    }
}

/// `pactl list short modules`: tab-separated index, name and arguments. The
/// JSON form is not used because it carries no module index.
pub fn modules(text: &str) -> Vec<Module> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            Some(Module {
                index: fields.next()?.trim().parse().ok()?,
                name: fields.next()?.trim().to_string(),
                arguments: fields.next().unwrap_or("").trim().to_string(),
            })
        })
        .collect()
}

/// Whether a `pactl subscribe` line (`Event 'change' on sink #1`) reports
/// something a status shows: a sink, a module or a sink input.
pub fn is_state_event(line: &str) -> bool {
    line.split_once(" on ")
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .is_some_and(|facility| matches!(facility, "sink" | "sink-input" | "module"))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Synthetic, in the shape pactl 17.0 printed for a local test server
    // (trimmed to the fields that are read plus a few that are not).
    const SINKS_JSON: &str = r#"[
      {"index": 0, "state": "RUNNING", "name": "alsa_output.usb", "mute": false,
       "volume": {"front-left": {"value": 65536, "value_percent": "100%", "db": "0.00 dB"}},
       "balance": 0.0, "active_port": null},
      {"index": 1, "state": "RUNNING", "name": "audio.hack", "driver": "module-remap-sink.c",
       "mute": false,
       "volume": {"front-left": {"value": 42290, "value_percent": "65%", "db": "-11.41 dB"},
                  "front-right": {"value": 42290, "value_percent": "65%", "db": "-11.41 dB"}}},
      {"index": 2, "name": "notify.hack", "mute": true,
       "volume": {"mono": {"value_percent": "73%"}}},
      {"index": 3, "name": "broken"}
    ]"#;

    #[test]
    fn json_sinks_give_volume_and_mute_and_skip_incomplete_entries() {
        let sinks = sinks_json(SINKS_JSON).unwrap();
        assert_eq!(sinks.len(), 3);
        assert_eq!(
            sinks[1],
            (
                "audio.hack".to_string(),
                SinkState {
                    volume: 65,
                    muted: false
                }
            )
        );
        assert_eq!(
            sinks[2].1,
            SinkState {
                volume: 73,
                muted: true
            }
        );
        assert!(sinks_json("{}").is_err());
        assert!(sinks_json("Connection failure").is_err());
    }

    #[test]
    fn text_sinks_match_the_output_captured_from_a_room_host() {
        // As captured from gretel (PulseAudio 12.2), shortened to two channels.
        let text = "Sink #1\n\tState: RUNNING\n\tName: audio.hack\n\tMute: no\n\
            \tVolume: front-left: 42290 /  65% / -11.41 dB,   front-right: 42290 /  65% / -11.41 dB\n\
            \t        balance 0.00\n\tBase Volume: 65536 / 100% / 0.00 dB\n\
            Sink #2\n\tName: notify.hack\n\tMute: yes\n\tVolume: mono: 48000 /  73% / -8.11 dB\n";
        assert_eq!(
            sinks_text(text),
            vec![
                (
                    "audio.hack".to_string(),
                    SinkState {
                        volume: 65,
                        muted: false
                    }
                ),
                (
                    "notify.hack".to_string(),
                    SinkState {
                        volume: 73,
                        muted: true
                    }
                ),
            ]
        );
    }

    #[test]
    fn short_modules_are_split_on_tabs() {
        // As captured from gretel.
        let text = "6\tmodule-remap-sink\tsink_name=audio.hack master=alsa_output.usb channels=6\t\n\
            7\tmodule-rtp-recv\tsink=audio.hack sap_address=239.1.0.56 latency_msec=500\t\n\
            12\tmodule-native-protocol-unix\t\t\n";
        let modules = modules(text);
        assert_eq!(modules.len(), 3);
        assert_eq!(modules[1].index, 7);
        assert_eq!(modules[1].name, "module-rtp-recv");
        assert_eq!(modules[1].argument("sink"), Some("audio.hack"));
        assert_eq!(modules[0].argument("sink"), None);
        assert_eq!(modules[2].arguments, "");
    }

    #[test]
    fn only_sink_module_and_sink_input_events_count() {
        assert!(is_state_event("Event 'change' on sink #1"));
        assert!(is_state_event("Event 'remove' on module #5"));
        assert!(is_state_event("Event 'new' on sink-input #4"));
        // Every pactl call, including our own reads, shows up as a client.
        assert!(!is_state_event("Event 'new' on client #9"));
        assert!(!is_state_event("Event 'change' on source #0"));
        assert!(!is_state_event("Got SIGINT, exiting."));
    }
}
