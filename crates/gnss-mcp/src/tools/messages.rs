//! `messages` and `read_message`: what the receiver sends, and the content
//! of the newest frames of one type.

use gnss_core::frame::{Frame, Protocol};
use gnss_core::state::messages::{Decoded, MessageStats, decoded_fields, type_name};
use gnss_core::state::packets::PACKET_HISTORY;
use gnss_core::time::StreamTime;
use serde_json::{Value, json};

use crate::Context;
use crate::context::{Target, int_arg, round, stamp, target, text_arg};

/// The most bytes of one frame in hex. The largest messages of an F9
/// receiver, RXM-RAWX and NAV-SAT with all signals, are longer.
const HEX_LIMIT: usize = 512;

pub(crate) fn messages(cx: &Context, args: &Value) -> Result<Value, String> {
    let target = target(cx, args)?;
    let store = &target.snapshot.state.messages;
    let now = rate_time(&target);
    let rows: Vec<Value> = store
        .iter()
        .map(|(name, stats)| {
            json!([
                name,
                stats.count,
                round(stats.rate_hz(now), 2),
                round(now.seconds_since(stats.last_seen).max(0.0), 1),
                stats.last.bytes.len(),
            ])
        })
        .collect();
    let mut out = target.head();
    if rows.is_empty() {
        out["note"] = "The receiver sent no frame yet.".into();
    }
    out["columns"] = json!(["name", "count", "rate_hz", "age_s", "bytes"]);
    out["rows"] = rows.into();
    Ok(out)
}

/// The time for rates and ages. With the computer time, a type that a live
/// receiver stopped goes to 0 Hz. A replay has the time of its newest
/// frame, as the message monitor of the app.
fn rate_time(target: &Target) -> StreamTime {
    match target.snapshot.link.replay {
        Some(_) => target.snapshot.state.messages.now(),
        None => target.now(),
    }
}

pub(crate) fn read_message(cx: &Context, args: &Value) -> Result<Value, String> {
    let target = target(cx, args)?;
    let count = int_arg(args, "count", 1, (1, 50))? as usize;
    let state = &target.snapshot.state;
    let asked = text_arg(args, "name")?.unwrap_or_default();
    let stats = find(target.snapshot.state.messages.iter(), asked).ok_or_else(|| {
        let names: Vec<&str> = state.messages.iter().map(|(name, _)| name).collect();
        if names.is_empty() {
            format!("Receiver {} sent no frame yet.", target.number)
        } else {
            format!(
                "Receiver {} sent no message with the name \"{asked}\". It sent: {}.",
                target.number,
                names.join(", ")
            )
        }
    })?;

    let mut frames: Vec<(StreamTime, &Frame)> = state
        .packets
        .recent
        .iter()
        .rev()
        .filter(|packet| same_type(&packet.frame, stats))
        .take(count)
        .map(|packet| (packet.time, &packet.frame))
        .collect();
    // The newest frame of a rare type, such as the MON-VER answer, can be
    // older than the packet history.
    if frames.is_empty() {
        frames.push((stats.last_seen, &stats.last));
    }

    let mut out = target.head();
    out["name"] = (&*stats.name).into();
    if frames.len() < count {
        out["note"] = format!(
            "{} of the {count} frames asked for. The app keeps the newest {PACKET_HISTORY} frames of all types, and no more of this type are in them.",
            frames.len()
        )
        .into();
    }
    out["messages"] = frames
        .into_iter()
        .map(|(time, frame)| message(time, frame))
        .collect();
    Ok(out)
}

/// The type with this name. The case does not count, and "UBX-NAV-PVT" is
/// "NAV-PVT".
fn find<'a>(
    mut types: impl Iterator<Item = (&'a str, &'a MessageStats)>,
    asked: &str,
) -> Option<&'a MessageStats> {
    let short = asked
        .get(..4)
        .filter(|prefix| prefix.eq_ignore_ascii_case("UBX-"))
        .map_or(asked, |_| &asked[4..]);
    types
        .find(|(name, _)| name.eq_ignore_ascii_case(asked) || name.eq_ignore_ascii_case(short))
        .map(|(_, stats)| stats)
}

fn same_type(frame: &Frame, stats: &MessageStats) -> bool {
    match (frame.protocol, stats.last.protocol) {
        (Protocol::Ubx(a), Protocol::Ubx(b)) => a == b,
        // NMEA and RTCM types differ by their content.
        (a, b) if a == b => type_name(frame) == *stats.name,
        _ => false,
    }
}

fn message(time: StreamTime, frame: &Frame) -> Value {
    let mut message = stamp(json!({}), time);
    message["bytes"] = frame.bytes.len().into();
    match decoded_fields(frame) {
        // Pairs, because a message can have many fields with one name,
        // such as one `signal` for each signal of NAV-SIG.
        Decoded::Fields(fields) => {
            message["fields"] = fields
                .into_iter()
                .map(|(name, value)| json!([name, value]))
                .collect();
        }
        Decoded::NoDecoder => message["fields"] = Value::Null,
        Decoded::Malformed => {
            message["fields"] = Value::Null;
            message["malformed"] = true.into();
        }
    }
    let shown = frame.bytes.len().min(HEX_LIMIT);
    message["hex"] = hex(&frame.bytes[..shown]).into();
    if shown < frame.bytes.len() {
        message["hex_bytes_not_shown"] = (frame.bytes.len() - shown).into();
    }
    message
}

/// Bytes as "b5 62 01 07".
pub(crate) fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 3);
    for (index, byte) in bytes.iter().enumerate() {
        if index > 0 {
            text.push(' ');
        }
        text += &format!("{byte:02x}");
    }
    text
}
