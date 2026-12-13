//! `history`: one value of a receiver in time.

use gnss_core::state::series::{Series, first_at_or_after};
use gnss_core::time::StreamTime;
use serde_json::{Value, json};

use crate::Context;
use crate::context::{int_arg, round, target, text_arg};

pub(crate) const METRICS: [&str; 6] = [
    "h_acc_m",
    "cno_mean_used_dbhz",
    "agc_percent",
    "cw_jam_ind",
    "clock_bias_ns",
    "clock_drift_ns_per_s",
];

/// The most rows of one line. A window with more samples gives the mean of
/// each of this many equal steps.
const MAX_ROWS: usize = 60;

/// The receiver sends the largest hAcc of the field, 4 294 967 m, while it
/// has no estimate. That is a gap, not an accuracy.
const NO_ACCURACY_M: f32 = 400_000.0;

pub(crate) fn history(cx: &Context, args: &Value) -> Result<Value, String> {
    let target = target(cx, args)?;
    let metric = text_arg(args, "metric")?.unwrap_or_default();
    let seconds = int_arg(args, "seconds", 300, (1, 3600))?;
    let series = &target.snapshot.state.series;
    let band = |block_id: u8| match block_id {
        0 => "L1",
        1 => "L2/L5",
        _ => "Other",
    };
    // The unit, the decimals, and each line with the RF band it is for.
    let (unit, digits, lines): (&str, i32, Vec<(Option<&str>, &Series)>) = match metric {
        "h_acc_m" => ("m", 3, vec![(None, &series.h_acc_m)]),
        "cno_mean_used_dbhz" => ("dB-Hz", 1, vec![(None, &series.cno_mean_used)]),
        "clock_bias_ns" => ("ns", 0, vec![(None, &series.clock_bias_ns)]),
        "clock_drift_ns_per_s" => ("ns/s", 0, vec![(None, &series.clock_drift_ns_per_s)]),
        "agc_percent" => (
            "%",
            1,
            series
                .rf
                .iter()
                .map(|rf| (Some(band(rf.block_id)), &rf.agc_percent))
                .collect(),
        ),
        "cw_jam_ind" => (
            "0 (none) to 255 (strong)",
            1,
            series
                .rf
                .iter()
                .map(|rf| (Some(band(rf.block_id)), &rf.jam_ind))
                .collect(),
        ),
        other => {
            return Err(format!(
                "`metric` must be one of {}. \"{other}\" is not one of them.",
                METRICS.join(", ")
            ));
        }
    };
    let clean = |value: f32| match metric {
        "h_acc_m" if value >= NO_ACCURACY_M => f32::NAN,
        _ => value,
    };

    let now = target.now();
    let from = StreamTime(now.millis() - seconds as i64 * 1000);
    let mut out = target.head();
    out["metric"] = metric.into();
    out["unit"] = unit.into();
    out["seconds"] = seconds.into();
    let lines: Vec<Value> = lines
        .into_iter()
        .map(|(band, series)| {
            let mut line = match band {
                Some(band) => json!({"band": band}),
                None => json!({}),
            };
            summarize(&mut line, series, from, now, digits, clean);
            line
        })
        .collect();
    if lines.iter().all(|line| line["samples"] == 0) {
        out["note"] = format!(
            "The receiver sent no value for {metric} in the last {seconds} s. The message it comes from is off, or the receiver did not start yet. Call `messages` to see what it sends."
        )
        .into();
    }
    out["series"] = lines.into();
    Ok(out)
}

/// Adds the samples of `series` since `from` to `line`: how many, the
/// least, mean, largest, and newest value, and at most [`MAX_ROWS`] rows.
fn summarize(
    line: &mut Value,
    series: &Series,
    from: StreamTime,
    now: StreamTime,
    digits: i32,
    clean: impl Fn(f32) -> f32,
) {
    // (seconds before now, value)
    let samples: Vec<(f64, f64)> = (first_at_or_after(series, from)..series.len())
        .filter_map(|index| series.get(index))
        .map(|sample| {
            (
                now.seconds_since(sample.time).max(0.0),
                f64::from(clean(sample.value)),
            )
        })
        .collect();
    let values: Vec<f64> = samples
        .iter()
        .map(|(_, value)| *value)
        .filter(|value| value.is_finite())
        .collect();
    line["samples"] = samples.len().into();
    line["gaps"] = (samples.len() - values.len()).into();
    let fold = |pick: fn(f64, f64) -> f64| values.iter().copied().reduce(pick);
    let number = |value: Option<f64>| value.map_or(Value::Null, |value| round(value, digits));
    line["min"] = number(fold(f64::min));
    line["mean"] = number(match values.len() {
        0 => None,
        count => Some(values.iter().sum::<f64>() / count as f64),
    });
    line["max"] = number(fold(f64::max));
    line["last"] = number(samples.last().map(|(_, value)| *value));

    let rows: Vec<Value> = if samples.len() <= MAX_ROWS {
        samples
            .iter()
            .map(|(ago, value)| json!([round(*ago, 1), round(*value, digits)]))
            .collect()
    } else {
        // Equal steps of time from the oldest sample to now. A row is the
        // mean of the values in its step, and null when all are gaps.
        let span = samples[0].0.max(1.0);
        let step = span / MAX_ROWS as f64;
        line["step_s"] = round(step, 1);
        // (sum of the times, samples, sum of the values, values)
        let mut steps = vec![(0.0, 0u32, 0.0, 0u32); MAX_ROWS];
        for (ago, value) in &samples {
            let index = (((span - ago) / step) as usize).min(MAX_ROWS - 1);
            let step = &mut steps[index];
            step.0 += ago;
            step.1 += 1;
            if value.is_finite() {
                step.2 += value;
                step.3 += 1;
            }
        }
        steps
            .into_iter()
            .filter(|step| step.1 > 0)
            .map(|(ago_sum, count, sum, values)| {
                let mean = match values {
                    0 => Value::Null,
                    values => round(sum / f64::from(values), digits),
                };
                json!([round(ago_sum / f64::from(count), 1), mean])
            })
            .collect()
    };
    line["columns"] = json!(["seconds_ago", "value"]);
    line["rows"] = rows.into();
}
