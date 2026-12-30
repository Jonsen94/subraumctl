//! Convert timestamped sensor history into gap-preserving chart segments.

use super::Domain;
use crate::{history, influx::Client};
use eyre::Result;
use std::cell::RefCell;

#[cfg(test)]
pub use history::query;

#[derive(Debug)]
pub struct Series {
    pub name: String,
    pub humidity: bool,
    pub segments: Vec<Vec<(f64, f64)>>,
}

#[derive(Debug)]
pub struct History {
    pub minutes: u64,
    pub end_ms: u64,
    pub bucket_ms: u64,
    pub series: Vec<Series>,
    // A history snapshot is immutable after conversion. Replacing it also drops
    // its plot cache, including when two reads have the same end timestamp.
    pub(super) plot: RefCell<Option<super::view::PlotCache>>,
}

impl From<history::History> for History {
    fn from(history: history::History) -> Self {
        Self {
            minutes: history.minutes,
            end_ms: history.end_ms,
            bucket_ms: history.bucket_ms,
            plot: RefCell::new(None),
            series: history
                .series
                .into_iter()
                .map(|series| Series {
                    segments: segments(&series.samples, history.end_ms, history.bucket_ms),
                    name: series.name,
                    humidity: series.humidity,
                })
                .collect(),
        }
    }
}

/// Two consecutive samples further apart than this many times the series'
/// typical interval are not connected: the sensor was silent in between.
const GAP_FACTOR: u64 = 2;

/// Split a series into runs of samples that are drawn as connected lines.
///
/// Empty buckets alone say nothing: a sensor that reports every five minutes
/// leaves most short buckets empty without ever being offline. The gap
/// threshold therefore follows each series' own cadence, the median interval
/// between its samples (never less than one bucket). Slow sensors render as
/// lines, and an outage still breaks the line of fast and slow sensors alike.
pub(super) fn segments(
    samples: &[history::Sample],
    end_ms: u64,
    bucket_ms: u64,
) -> Vec<Vec<(f64, f64)>> {
    let points: Vec<(u64, f64)> = samples
        .iter()
        .filter_map(|sample| Some((sample.time_ms, sample.value?)))
        .collect();
    let mut intervals: Vec<u64> = points
        .windows(2)
        .map(|pair| pair[1].0.saturating_sub(pair[0].0))
        .collect();
    intervals.sort_unstable();
    let cadence = intervals
        .get(intervals.len() / 2)
        .copied()
        .unwrap_or(bucket_ms)
        .max(bucket_ms);
    let limit = cadence.saturating_mul(GAP_FACTOR);

    let mut segments: Vec<Vec<(f64, f64)>> = Vec::new();
    let mut previous = None;
    for (time_ms, value) in points {
        let point = (-(end_ms.saturating_sub(time_ms) as f64) / 60_000.0, value);
        match segments.last_mut() {
            Some(segment) if previous.is_some_and(|at| time_ms.saturating_sub(at) <= limit) => {
                segment.push(point);
            }
            _ => segments.push(vec![point]),
        }
        previous = Some(time_ms);
    }
    segments
}

pub async fn read(client: &Client, domain: Domain, minutes: u64) -> Result<History> {
    history::read(client, domain, minutes).await.map(Into::into)
}

#[cfg(test)]
pub fn decode(
    value: &serde_json::Value,
    domain: Domain,
    minutes: u64,
    now: u64,
) -> Result<History> {
    history::decode(value, domain, minutes, now).map(Into::into)
}
