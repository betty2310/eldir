//! `list_receivers` and `receiver_status`: what each receiver does now.

use gnss_core::msg::{CarrierSolution, NavPvt};
use gnss_core::state::security::Level;
use gnss_link::Snapshot;
use gnss_link::task::TaskState;
use gnss_link::timeline::{Outcome, Run};
use serde_json::{Value, json};

use crate::Context;
use crate::context::{
    NONE_OPEN, Target, accuracy_m, link_state, round, source_text, stamp, target, targets,
};

/// The messages that the tools read. One that did not arrive is off in the
/// receiver, and the agent must know why a part of a result is null.
const NEEDED: [&str; 7] = [
    "MON-VER",
    "NAV-PVT",
    "NAV-SAT",
    "NAV-SIG",
    "NAV-STATUS",
    "SEC-SIG",
    "MON-RF",
];

/// The messages that the jamming and spoofing levels come from.
const SECURITY_MESSAGES: [&str; 4] = ["SEC-SIG", "SEC-SIGLOG", "NAV-STATUS", "MON-RF"];

pub(crate) fn list_receivers(cx: &Context) -> Result<Value, String> {
    let receivers: Vec<Value> = targets(cx).iter().map(summary).collect();
    if receivers.is_empty() {
        return Ok(json!({"receivers": [], "note": NONE_OPEN}));
    }
    Ok(json!({"receivers": receivers}))
}

/// One receiver in one line.
fn summary(target: &Target) -> Value {
    let snapshot = &target.snapshot;
    let state = &snapshot.state;
    let pvt = state.pvt.pvt.as_ref();
    let (link, problem) = link_state(&snapshot.link.state);
    let mut row = json!({
        "receiver": target.number,
        "label": target.entry.label,
        "source": source_text(&target.entry.source),
        "link": link,
    });
    if let Some(problem) = problem {
        row["link_problem"] = problem.into();
    }
    row["device"] = state.device.identity().into();
    row["fix"] = pvt.map(fix_text).into();
    row["rtk"] = pvt.map(rtk_text).into();
    row["sats_used"] = pvt.map(|pvt| pvt.num_sv).into();
    row["h_acc_m"] = state
        .pvt
        .position()
        .map_or(Value::Null, |position| accuracy_m(position.h_acc_m));
    row["jamming"] = level_text(state.security.jamming).into();
    row["spoofing"] = level_text(state.security.spoofing).into();
    row["recording"] = snapshot.link.recording.is_some().into();
    row["age_s"] = target.age_s();
    row
}

pub(crate) fn receiver_status(cx: &Context, args: &Value) -> Result<Value, String> {
    let target = target(cx, args)?;
    let snapshot = &target.snapshot;
    let state = &snapshot.state;
    let mut out = target.head();
    out["link"] = link(&target);
    out["device"] = match &state.device.version {
        Some(version) => json!({
            "module": version.module(),
            "firmware": version.firmware(),
            "protocol": version.extension("PROTVER"),
            "software": version.sw_version,
            "hardware": version.hw_version,
        }),
        None => Value::Null,
    };
    out["fix"] = fix(snapshot);
    out["time"] = time(&target);
    out["signals"] = signal_summary(snapshot);
    out["security"] = json!({
        "jamming": level_text(state.security.jamming),
        "spoofing": level_text(state.security.spoofing),
        // The levels are as new as the newest message they come from.
        "age_s": target.age_of(&SECURITY_MESSAGES),
    });
    out["recording"] = match &snapshot.link.recording {
        Some(recording) => json!({
            "file": recording.path.display().to_string(),
            "bytes": recording.bytes,
        }),
        None => Value::Null,
    };
    if let Some(error) = &snapshot.link.recording_error {
        out["recording_error"] = error.as_str().into();
    }
    out["restart"] = snapshot.link.runs.last().map(run).into();
    if let Some(task) = &snapshot.link.task {
        let (state, why) = match &task.state {
            TaskState::Running => ("running", None),
            TaskState::Done => ("done", None),
            TaskState::Failed(why) => ("failed", Some(why.as_str())),
        };
        out["task"] = json!({"name": task.name, "state": state});
        if let Some(why) = why {
            out["task"]["why"] = why.into();
        }
    }
    let health = &state.health;
    out["health"] = json!({
        "bytes": health.bytes,
        "ubx_frames": health.ubx_frames,
        "nmea_frames": health.nmea_frames,
        "rtcm_frames": health.rtcm_frames,
        "malformed": health.malformed,
        "bad_checksums": health.framer.bad_checksums,
        "tx_overflows": health.tx_overflows,
    });
    let not_received: Vec<&str> = NEEDED
        .into_iter()
        .filter(|name| state.messages.get(name).is_none())
        .collect();
    if !not_received.is_empty() {
        out["not_received"] = not_received.into();
        out["note"] = "The receiver did not send the messages in `not_received`, so the values that come from them are null. They are off in the receiver, or it did not start yet.".into();
    }
    Ok(out)
}

fn link(target: &Target) -> Value {
    let snapshot = &target.snapshot;
    let health = &snapshot.state.health;
    let (state, problem) = link_state(&snapshot.link.state);
    let mut link = json!({
        "state": state,
        "source": source_text(&target.entry.source),
    });
    if let Some(problem) = problem {
        link["problem"] = problem.into();
    }
    // The rate of a live receiver falls to 0 when its data stops. A replay
    // has the rate of its newest data.
    let rate_time = match &snapshot.link.replay {
        Some(_) => health.last_frame.unwrap_or_default(),
        None => target.now(),
    };
    let rate = health.rate_at(rate_time);
    link["bytes_per_s"] = rate.map_or(Value::Null, |rate| round(rate.bytes_per_second, 0));
    link["frames_per_s"] = rate.map_or(Value::Null, |rate| round(rate.frames_per_second, 1));
    if let Some(replay) = &snapshot.link.replay {
        link["replay"] = json!({
            "position_s": round(replay.position.seconds_since(replay.start), 1),
            "length_s": round(replay.end.seconds_since(replay.start), 1),
            "playing": replay.playing,
            "speed": round(replay.speed, 2),
        });
    }
    link
}

fn fix(snapshot: &Snapshot) -> Value {
    let Some(pvt) = snapshot.state.pvt.pvt.as_ref() else {
        return Value::Null;
    };
    let mut fix = json!({
        "type": fix_text(pvt),
        "ok": pvt.gnss_fix_ok,
        "rtk": rtk_text(pvt),
        "sats_used": pvt.num_sv,
    });
    if let Some(position) = snapshot.state.pvt.position() {
        fix["lat_deg"] = round(position.lat_deg, 9);
        fix["lon_deg"] = round(position.lon_deg, 9);
        fix["height_msl_m"] = round(position.height_msl_m, 4);
        fix["h_acc_m"] = accuracy_m(position.h_acc_m);
        fix["v_acc_m"] = accuracy_m(position.v_acc_m);
        fix["position_valid"] = (!position.invalid).into();
        fix["high_precision"] = position.high_precision.into();
    }
    fix["pdop"] = round(pvt.pdop, 2);
    fix["speed_mps"] = round(pvt.ground_speed_mps, 3);
    if let Some(age) = pvt.correction_age.label() {
        fix["correction_age"] = age.into();
    }
    fix
}

fn time(target: &Target) -> Value {
    let state = &target.snapshot.state;
    let mut time = json!({});
    if let Some(pvt) = &state.pvt.pvt {
        let (year, month, day, hour, minute, second) = pvt.utc;
        time["receiver_utc"] =
            format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z").into();
        time["valid"] = (pvt.valid_date && pvt.valid_time).into();
        time["fully_resolved"] = pvt.fully_resolved.into();
        time["t_acc_ns"] = pvt.t_acc_ns.into();
    }
    // A receiver with NAV-STATUS off keeps the answer to one old poll, so
    // the age of these two values is part of them.
    if let (Some(status), Some(at)) = (&state.security.nav_status, state.security.nav_status_time) {
        time["up_s"] = round(f64::from(status.msss_ms) / 1000.0, 1);
        time["ttff_s"] = match status.ttff_ms {
            0 => Value::Null,
            ms => round(f64::from(ms) / 1000.0, 1),
        };
        time["up_and_ttff_age_s"] = round(target.now().seconds_since(at).max(0.0), 1);
    }
    if time.as_object().is_some_and(serde_json::Map::is_empty) {
        Value::Null
    } else {
        time
    }
}

fn signal_summary(snapshot: &Snapshot) -> Value {
    let signals = &snapshot.state.signals;
    if !signals.received {
        return Value::Null;
    }
    let tracked = signals.signals.iter().filter(|sig| sig.cno_dbhz > 0);
    let used: Vec<f64> = signals
        .signals
        .iter()
        .filter(|sig| sig.used && sig.cno_dbhz > 0)
        .map(|sig| f64::from(sig.cno_dbhz))
        .collect();
    let mean = match used.len() {
        0 => Value::Null,
        count => round(used.iter().sum::<f64>() / count as f64, 1),
    };
    json!({
        "tracked": tracked.clone().count(),
        "used": signals.signals.iter().filter(|sig| sig.used).count(),
        "cno_mean_used_dbhz": mean,
        "cno_max_dbhz": tracked.map(|sig| sig.cno_dbhz).max(),
    })
}

/// One restart and what followed.
pub(crate) fn run(run: &Run) -> Value {
    let kind = run.kind.map_or("restart", |kind| kind.key());
    let mut value = stamp(json!({"kind": kind}), run.at);
    add_outcome(&mut value, run);
    value
}

/// Adds how a restart ended: `outcome`, and `ttff_s` or `why`.
pub(crate) fn add_outcome(value: &mut Value, run: &Run) {
    match &run.outcome {
        Outcome::Acquiring => value["outcome"] = "acquiring".into(),
        Outcome::FirstFix(ttff) => {
            value["outcome"] = "first fix".into();
            value["ttff_s"] = round(ttff.as_secs_f64(), 1);
        }
        Outcome::NoFix => value["outcome"] = "no fix before the next restart".into(),
        Outcome::Failed(why) => {
            value["outcome"] = "failed".into();
            value["why"] = why.as_str().into();
        }
    }
}

/// The fix type. A fix that the receiver does not trust (`gnssFixOK` is 0)
/// is no fix, as in the app.
fn fix_text(pvt: &NavPvt) -> &'static str {
    if pvt.gnss_fix_ok {
        pvt.fix_type.label()
    } else {
        "no fix"
    }
}

fn rtk_text(pvt: &NavPvt) -> &'static str {
    match (pvt.gnss_fix_ok, pvt.carrier) {
        (false, _) | (true, CarrierSolution::None) => "none",
        (true, CarrierSolution::Float) => "float",
        (true, CarrierSolution::Fixed) => "fixed",
    }
}

/// A level as the app names it, in lower case: "not detected".
pub(crate) fn level_text(level: Level) -> String {
    level.label().to_lowercase()
}
