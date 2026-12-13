//! `security_status`: the jamming and spoofing state in full.

use gnss_core::msg::{SecSig, SecSigLog};
use gnss_core::state::security::{Level, SecurityStore, Threat};
use serde_json::{Value, json};

use super::receivers::level_text;
use crate::Context;
use crate::context::{Target, round, stamp, target};

/// The most level changes in one result. The newest are kept.
const MAX_CHANGES: usize = 50;

pub(crate) fn security_status(cx: &Context, args: &Value) -> Result<Value, String> {
    let target = target(cx, args)?;
    let security = &target.snapshot.state.security;
    let mut out = target.head();
    out["jamming"] = level(security, Threat::Jamming, security.jamming);
    out["spoofing"] = level(security, Threat::Spoofing, security.spoofing);
    out["sec_sig"] = match &security.sec_sig {
        Some(SecSig::Decoded {
            version,
            security: sig,
        }) => {
            let freqs: Vec<Value> = sig
                .center_freqs
                .iter()
                .map(|freq| json!({"khz": freq.khz, "jammed": freq.jammed}))
                .collect();
            json!({
                "age_s": target.age_of(&["SEC-SIG"]),
                "version": version,
                "jam_detection": sig.jam_detection,
                "jam_state": sig.jam_state.label().to_lowercase(),
                "spoof_detection": sig.spoof_detection,
                "spoof_state": sig.spoof_state.label().to_lowercase(),
                "center_freqs": freqs,
            })
        }
        Some(SecSig::Unsupported { version, raw }) => no_decoder(*version, raw),
        None => Value::Null,
    };
    out["sec_siglog"] = match &security.sec_siglog {
        Some(SecSigLog::Decoded { version, events }) => {
            let events: Vec<Value> = events
                .iter()
                .map(|event| {
                    json!({
                        "seconds_ago": event.seconds_ago,
                        "detection": event.detection.label().to_lowercase(),
                        "event": event.kind.label(),
                    })
                })
                .collect();
            json!({
                "age_s": target.age_of(&["SEC-SIGLOG"]),
                "version": version,
                "events": events,
            })
        }
        Some(SecSigLog::Unsupported { version, raw }) => no_decoder(*version, raw),
        None => Value::Null,
    };
    out["nav_status"] = nav_status(&target);
    let rf_age = target.age_of(&["MON-RF"]);
    out["rf"] = match &security.mon_rf {
        Some(rf) => rf
            .blocks
            .iter()
            .map(|block| {
                json!({
                    "band": block.band(),
                    "age_s": rf_age,
                    "agc_percent": round(f64::from(block.agc_percent()), 1),
                    "cw_jam_ind": block.cw_suppression,
                    "noise_per_ms": block.noise_per_ms,
                    "jam_state": block.jam_state.label().to_lowercase(),
                    "antenna": block.ant_status.label(),
                    "antenna_power": block.ant_power.label(),
                })
            })
            .collect(),
        None => Value::Null,
    };
    let changes = &security.changes;
    let not_shown = changes.len().saturating_sub(MAX_CHANGES);
    out["changes"] = changes
        .iter()
        .skip(not_shown)
        .map(|change| {
            let threat = match change.threat {
                Threat::Jamming => "jamming",
                Threat::Spoofing => "spoofing",
            };
            stamp(
                json!({"threat": threat, "level": level_text(change.level)}),
                change.time,
            )
        })
        .collect();
    if not_shown > 0 {
        out["older_changes_not_shown"] = not_shown.into();
    }
    Ok(out)
}

/// One combined level and when it started.
fn level(security: &SecurityStore, threat: Threat, level: Level) -> Value {
    let value = json!({"level": level_text(level), "alert": level.is_alert()});
    match security.since(threat) {
        Some(since) => {
            let mut value = stamp(value, since);
            // `stamp` names the time `utc` or `stream_s`; here it is the
            // start of the level.
            for (from, to) in [("utc", "since_utc"), ("stream_s", "since_stream_s")] {
                if let Some(time) = value.as_object_mut().and_then(|map| map.remove(from)) {
                    value[to] = time;
                }
            }
            value
        }
        None => value,
    }
}

/// The NAV-STATUS spoofing flag, with its age: a receiver with NAV-STATUS
/// off keeps the answer to one old poll.
fn nav_status(target: &Target) -> Value {
    let security = &target.snapshot.state.security;
    let (Some(status), Some(at)) = (&security.nav_status, security.nav_status_time) else {
        return Value::Null;
    };
    json!({
        "age_s": round(target.now().seconds_since(at).max(0.0), 1),
        "spoofing": status.spoof_det.label().to_lowercase(),
    })
}

/// A version of a message that the app cannot decode. The raw bytes, and
/// never a guessed value.
fn no_decoder(version: u8, raw: &[u8]) -> Value {
    json!({
        "version": version,
        "decoded": false,
        "note": "ubloxide has no decoder for this version of the message, so its state is unknown. `payload_hex` is the payload.",
        "payload_hex": super::messages::hex(raw),
    })
}
