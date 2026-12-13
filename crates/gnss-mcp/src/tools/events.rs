//! `events` and `recordings`: what occurred, and what is on disk.
//!
//! The events of the open receivers come from their snapshots: the fix,
//! restart, jamming, and spoofing events that the replay timeline marks,
//! and the restarts that the app sent. The events of a recording session come from its
//! `timeline.jsonl` (see [`gnss_link::timeline`]), which is also there
//! after the app closed.

use std::path::{Component, Path, PathBuf};

use gnss_core::state::events::EventKind;
use gnss_core::time::StreamTime;
use gnss_link::{session, timeline};
use serde_json::{Value, json};

use super::receivers::{add_outcome, level_text};
use crate::Context;
use crate::context::{NONE_OPEN, Target, int_arg, round, stamp, target, targets, text_arg};

/// The most timeline lines of one session in a result. The newest are
/// kept.
const MAX_TIMELINE: usize = 200;

pub(crate) fn events(cx: &Context, args: &Value) -> Result<Value, String> {
    let limit = int_arg(args, "limit", 50, (1, 200))? as usize;
    let targets = match args.get("receiver") {
        None | Some(Value::Null) => targets(cx),
        Some(_) => vec![target(cx, args)?],
    };
    if targets.is_empty() {
        return Ok(json!({"events": [], "note": NONE_OPEN}));
    }
    let mut all: Vec<(StreamTime, Value)> = Vec::new();
    for target in &targets {
        of_receiver(target, &mut all);
    }
    // In time order. Events at one time keep the order of their source.
    all.sort_by_key(|(time, _)| *time);
    let not_shown = all.len().saturating_sub(limit);
    let events: Vec<Value> = all
        .into_iter()
        .skip(not_shown)
        .map(|(_, event)| event)
        .collect();
    let mut out = json!({"events": events});
    if not_shown > 0 {
        out["older_events_not_shown"] = not_shown.into();
    }
    Ok(out)
}

fn of_receiver(target: &Target, all: &mut Vec<(StreamTime, Value)>) {
    let event = |time: StreamTime, name: String| {
        let mut event = stamp(json!({}), time);
        event["receiver"] = target.number.into();
        event["event"] = name.into();
        event
    };
    let snapshot = &target.snapshot;
    for found in snapshot.state.events.events.iter() {
        // What the receiver showed. A restart that the app sent is also in
        // the runs below, with the time the app sent it and its start type.
        let mut extra = json!({});
        let name = match found.kind {
            EventKind::FixGained => "fix gained".to_owned(),
            EventKind::FixLost => "fix lost".to_owned(),
            EventKind::Restart(start) => {
                if let Some(start) = start {
                    extra["start"] = start.label().to_lowercase().into();
                }
                "receiver restarted".to_owned()
            }
            EventKind::FirstFix(ttff_ms) => {
                extra["ttff_s"] = round(f64::from(ttff_ms) / 1000.0, 1);
                "first fix after the restart".to_owned()
            }
            EventKind::Jamming(level) if level.is_alert() => {
                format!("jamming {}", level_text(level))
            }
            EventKind::Jamming(_) => "jamming ended".to_owned(),
            EventKind::Spoofing(level) if level.is_alert() => {
                format!("spoofing {}", level_text(level))
            }
            EventKind::Spoofing(_) => "spoofing ended".to_owned(),
        };
        let mut event = event(found.time, name);
        for (key, value) in extra.as_object().into_iter().flatten() {
            event[key] = value.clone();
        }
        all.push((found.time, event));
    }
    // What the app sent, and how it ended.
    for run in snapshot.link.runs.iter() {
        let name = match run.kind {
            Some(kind) => format!("{} sent", kind.label().to_lowercase()),
            None => "restart".to_owned(),
        };
        let mut event = event(run.at, name);
        add_outcome(&mut event, run);
        all.push((run.at, event));
    }
    // The timeline of the recording that runs now. Its reset lines are the
    // restarts above.
    let Some(recording) = &snapshot.link.recording else {
        return;
    };
    let (Some(dir), Some(rx)) = (
        recording.path.parent(),
        session::receiver_number(&recording.path),
    ) else {
        return;
    };
    let session = dir.file_name().map(|name| name.to_string_lossy());
    for line in timeline_lines(dir).unwrap_or_default() {
        let name = match line["event"].as_str() {
            Some("record_start") => "recording started",
            Some("record_stop") => "recording stopped",
            Some("link_lost") => "link lost",
            Some("link_back") => "link back",
            Some("messages_on") => "all messages turned on",
            Some("messages_restored") => "messages restored",
            _ => continue,
        };
        let time = line["time"].as_str().and_then(parse_utc);
        let (true, Some(time)) = (line["rx"] == rx, time) else {
            continue;
        };
        let mut event = event(time, name.to_owned());
        event["session"] = session.as_deref().into();
        for key in ["file", "why"] {
            if let Some(value) = line.get(key) {
                event[key] = value.clone();
            }
        }
        all.push((time, event));
    }
}

pub(crate) fn recordings(cx: &Context, args: &Value) -> Result<Value, String> {
    let limit = int_arg(args, "limit", 10, (1, 50))? as usize;
    let root = &cx.record_root;
    // The session folders that a receiver records into now.
    let active: Vec<PathBuf> = targets(cx)
        .iter()
        .filter_map(|target| {
            let recording = target.snapshot.link.recording.as_ref()?;
            Some(recording.path.parent()?.to_path_buf())
        })
        .collect();
    let mut out = json!({"root": root.display().to_string()});

    if let Some(name) = text_arg(args, "session")? {
        let dir = root.join(name);
        // One folder name, not a path: the tool reads only in the root.
        // "C:x" on Windows is a path too, with no separator in it.
        let mut parts = Path::new(name).components();
        let plain = matches!(
            (parts.next(), parts.next()),
            (Some(Component::Normal(part)), None) if part == name
        );
        if !plain || !dir.is_dir() {
            return Err(format!(
                "No session \"{name}\" is in the recordings folder {}. Call `recordings` with no `session` for the list.",
                root.display()
            ));
        }
        out["session"] = name.into();
        out["recording_now"] = active.contains(&dir).into();
        out["files"] = files(&dir).into();
        match timeline_lines(&dir) {
            Some(mut lines) => {
                let not_shown = lines.len().saturating_sub(MAX_TIMELINE);
                lines.drain(..not_shown);
                // The other tools name the computer time `utc`.
                for line in &mut lines {
                    if let Some(time) = line.as_object_mut().and_then(|map| map.remove("time")) {
                        let mut renamed = json!({"utc": time});
                        for (key, value) in line.as_object().into_iter().flatten() {
                            renamed[key] = value.clone();
                        }
                        *line = renamed;
                    }
                }
                if not_shown > 0 {
                    out["older_timeline_lines_not_shown"] = not_shown.into();
                }
                out["timeline_note"] = "`rx` is the number in the file name, and `offset` is the length in bytes of that .ubx file when the event occurred.".into();
                out["timeline"] = lines.into();
            }
            None => {
                out["timeline"] = Value::Null;
                out["timeline_note"] = "This session has no timeline file. A version of ubloxide before the session timeline made it.".into();
            }
        }
        return Ok(out);
    }

    let mut names: Vec<String> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    // A session name is its start time, so the newest is first.
    names.sort_unstable_by(|a, b| b.cmp(a));
    let not_shown = names.len().saturating_sub(limit);
    if names.is_empty() {
        out["note"] = "The recordings folder has no session.".into();
    }
    out["sessions"] = names
        .iter()
        .take(limit)
        .map(|name| {
            let dir = root.join(name);
            json!({
                "session": name,
                "recording_now": active.contains(&dir),
                "files": files(&dir),
                "timeline_lines": timeline_lines(&dir).map(|lines| lines.len()),
            })
        })
        .collect();
    if not_shown > 0 {
        out["older_sessions_not_shown"] = not_shown.into();
    }
    Ok(out)
}

/// The `.ubx` files of a session with their sizes, sorted by name.
fn files(dir: &Path) -> Vec<Value> {
    let mut files: Vec<(String, u64)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            // The size from the file, not from the folder entry: Windows
            // updates the entry of a file only when the file closes, so a
            // recording that runs would have 0 bytes.
            let metadata = std::fs::metadata(entry.path()).ok()?;
            (metadata.is_file() && name.ends_with(".ubx")).then_some((name, metadata.len()))
        })
        .collect();
    files.sort();
    files
        .into_iter()
        .map(|(file, bytes)| json!({"file": file, "bytes": bytes}))
        .collect()
}

/// The lines of the timeline of a session, without the first line that
/// names the format. None when the session has no timeline.
fn timeline_lines(dir: &Path) -> Option<Vec<Value>> {
    let text = std::fs::read_to_string(dir.join(timeline::FILE_NAME)).ok()?;
    Some(
        text.lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|line| line["event"] != "session")
            .collect(),
    )
}

/// The time of a timeline line, such as `2026-12-13T07:02:10.412Z`.
fn parse_utc(text: &str) -> Option<StreamTime> {
    let number = |range: std::ops::Range<usize>| text.get(range)?.parse::<i64>().ok();
    if text.len() != 24 || !text.ends_with('Z') {
        return None;
    }
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    let millis = number(20..23)?;
    // The day count since 1970-01-01, by Howard Hinnant's algorithm.
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let day_of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    Some(StreamTime(
        ((days * 24 + hour) * 60 + minute) * 60_000 + second * 1000 + millis,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_time_of_a_timeline_line() {
        // The stamp that the tests of the timeline writer use.
        let time = StreamTime(1_797_145_330_412);
        assert_eq!(parse_utc(&session::utc_iso(time)), Some(time));
        assert_eq!(parse_utc("1970-01-01T00:00:00.000Z"), Some(StreamTime(0)));
        // A leap day, and the last millisecond of a year.
        assert_eq!(
            parse_utc("2028-02-29T12:00:00.000Z"),
            Some(StreamTime(1_835_438_400_000))
        );
        for text in ["2027-12-31T23:59:59.999Z", "2000-03-01T00:00:00.001Z"] {
            let time = parse_utc(text).unwrap();
            assert_eq!(session::utc_iso(time), text);
        }
        assert_eq!(parse_utc("2026-12-13 07:02:10"), None);
        assert_eq!(parse_utc(""), None);
    }
}
