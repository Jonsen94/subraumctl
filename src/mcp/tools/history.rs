use super::*;
use crate::history::{self, Domain};

const MAX_POINTS: u64 = 600;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ReadHistory {
    /// History window in whole minutes, 1..=43200 (30 days). Default: 60.
    #[serde(default = "default_minutes")]
    #[schemars(range(min = 1, max = 43200))]
    minutes: u64,
    /// Most samples returned per series, 1..=600. Default: 60. Neighbouring
    /// buckets are averaged to fit; 600 returns the full resolution.
    #[serde(default = "default_max_points")]
    #[schemars(range(min = 1, max = 600))]
    max_points: u64,
}

fn default_minutes() -> u64 {
    history::DEFAULT_MINUTES
}

fn default_max_points() -> u64 {
    60
}

/// Average groups of neighbouring buckets so that no series has more than
/// `max_points` samples. A group without any reading stays null.
fn downsample(history: &mut Value, max_points: usize) {
    let Some(series) = history.get_mut("series").and_then(Value::as_array_mut) else {
        return;
    };
    let longest = series
        .iter()
        .filter_map(|line| line["samples"].as_array())
        .map(Vec::len)
        .max()
        .unwrap_or(0);
    let group = longest.div_ceil(max_points);
    if group <= 1 {
        return;
    }
    for line in series {
        let Some(samples) = line.get_mut("samples").and_then(Value::as_array_mut) else {
            continue;
        };
        *samples = samples
            .chunks(group)
            .map(|chunk| {
                let values: Vec<f64> = chunk
                    .iter()
                    .filter_map(|sample| sample["value"].as_f64())
                    .collect();
                let mean =
                    (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64);
                json!({"time_ms": chunk[0]["time_ms"], "value": mean})
            })
            .collect();
    }
    if let Some(bucket) = history["bucket_ms"].as_u64() {
        history["bucket_ms"] = json!(bucket * group as u64);
    }
}

pub(super) fn register<B: super::super::backend::Backend>(
    server: &mut McpServer,
    backend: Arc<B>,
) -> Result<()> {
    for (name, description, group, domain) in [
        (
            "climate_history",
            "Read room temperature (degrees Celsius) and humidity (percent) history by location, in the same units as climate_status. Optional minutes: window of 1..43200, default 60. Optional max_points: most samples per series, 1..600, default 60. Each sample is the mean of one time bucket: time_ms is the bucket start in Unix milliseconds, bucket_ms its length in milliseconds, value is null where no reading exists. Indoor climate, not an outdoor weather forecast.",
            Group::Climate,
            Domain::Climate,
        ),
        (
            "power_history",
            "Read meter power history for L1, L2, L3 and Total in watts (W), the same unit as power_status. Optional minutes: window of 1..43200, default 60. Optional max_points: most samples per series, 1..600, default 60. Each sample is the mean of one time bucket: time_ms is the bucket start in Unix milliseconds, bucket_ms its length in milliseconds, value is null where no reading exists; negative values are kept. Total comes from the meter, not the sum of phases. This is power, not energy in kWh.",
            Group::Power,
            Domain::Power,
        ),
    ] {
        let backend = backend.clone();
        add(
            server,
            name,
            description,
            group,
            Access::Read,
            move |args: ReadHistory, context| {
                let backend = backend.clone();
                async move {
                    history::validate_minutes(args.minutes)?;
                    eyre::ensure!(
                        (1..=MAX_POINTS).contains(&args.max_points),
                        "invalid argument `max_points`: must be between 1 and {MAX_POINTS}"
                    );
                    let mut history = backend.history(domain, args.minutes, context).await?;
                    downsample(&mut history, args.max_points as usize);
                    Ok(history)
                }
            },
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downsampling_averages_neighbours_and_keeps_gaps() {
        let sample = |time: u64, value: Option<f64>| json!({"time_ms": time, "value": value});
        let mut history = json!({"bucket_ms": 1000, "series": [{"name": "L1", "samples": [
            sample(0, Some(1.0)), sample(1000, Some(3.0)), sample(2000, None),
            sample(3000, None), sample(4000, Some(5.0)),
        ]}]});
        let full = history.clone();
        downsample(&mut history, 5);
        assert_eq!(history, full);
        downsample(&mut history, 3);
        assert_eq!(history["bucket_ms"], 2000);
        assert_eq!(
            history["series"][0]["samples"],
            json!([
                sample(0, Some(2.0)),
                sample(2000, None),
                sample(4000, Some(5.0))
            ])
        );
    }
}
