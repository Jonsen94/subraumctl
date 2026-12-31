//! One way to show the things every tab shows: ages and durations, unknown
//! and absent values, empty states and stale data. Tabs format these here so
//! the same thing looks the same everywhere.

use std::time::Instant;

/// A value that exists but is not known (yet).
pub const UNKNOWN: &str = "?";

/// A value that does not exist, as opposed to one that is unknown.
pub const NONE: &str = "—";

/// Marks data that is older than the last, failed, attempt to read it.
pub const STALE: &str = "STALE";

/// A compact duration with at most two units: `45s`, `12m`, `1h 05m`, `3d 4h`.
pub fn duration(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 if seconds.is_multiple_of(60) => format!("{}m", seconds / 60),
        60..600 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        600..3600 => format!("{}m", seconds / 60),
        3600..86_400 => format!("{}h {:02}m", seconds / 3600, seconds / 60 % 60),
        _ => format!("{}d {}h", seconds / 86_400, seconds / 3600 % 24),
    }
}

/// How long ago something happened: `12s ago`.
pub fn ago(seconds: u64) -> String {
    format!("{} ago", duration(seconds))
}

/// When a tab's data was last read: `refreshed 12s ago` or `not read yet`.
pub fn refreshed(updated: Option<Instant>) -> String {
    match updated {
        Some(at) => format!("refreshed {}", ago(at.elapsed().as_secs())),
        None => "not read yet".to_string(),
    }
}

/// A running timer: `01:00:00`.
pub fn countdown(seconds: u64) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

/// The formatted value, or [`UNKNOWN`].
pub fn or_unknown<T>(value: Option<T>, format: impl FnOnce(T) -> String) -> String {
    value.map_or_else(|| UNKNOWN.to_string(), format)
}

/// The last read failed and older data is still shown.
pub fn stale(error: &str) -> String {
    format!("{STALE} — refresh failed: {error}")
}

/// Appended to a label whose value survived a failed read.
#[cfg(feature = "strichliste")]
pub fn stale_suffix(stale: bool) -> &'static str {
    if stale { " (STALE)" } else { "" }
}

/// Nothing to show because nothing was read: `No history yet — press r to read`.
pub fn unread(what: &str) -> String {
    format!("No {what} yet — press r to read")
}

/// Nothing to show although a read succeeded: `No history`.
pub fn empty(what: &str) -> String {
    format!("No {what}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_use_at_most_two_units() {
        for (seconds, text) in [
            (0, "0s"),
            (59, "59s"),
            (60, "1m"),
            (185, "3m 05s"),
            (900, "15m"),
            (930, "15m"),
            (3900, "1h 05m"),
            (273_600, "3d 4h"),
        ] {
            assert_eq!(duration(seconds), text);
        }
        assert_eq!(ago(12), "12s ago");
        assert_eq!(countdown(3725), "01:02:05");
        assert_eq!(refreshed(None), "not read yet");
        assert_eq!(or_unknown(None::<u8>, |value| value.to_string()), "?");
    }
}
