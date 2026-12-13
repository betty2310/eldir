//! What a tool call can read, and the helpers that the tools share.

use std::path::PathBuf;
use std::sync::Arc;

use gnss_core::time::StreamTime;
use gnss_link::{LinkState, Roster, RosterEntry, Snapshot, SourceSpec, session};
use serde_json::{Value, json};

use crate::actions::Host;

/// What the tools read. A copy shares the list of open receivers.
#[derive(Clone, Debug)]
pub struct Context {
    /// The open receivers, which the UI keeps current.
    pub roster: Roster,
    /// The folder that holds the recording sessions.
    pub record_root: PathBuf,
    /// The app, for the tools that change something. None when the tools
    /// can only read, as in a test of the read tools.
    pub actions: Option<Arc<dyn Host>>,
}

/// A stream time before this is not a date: a recording with no time index
/// replays on a clock that starts at 0.
const FIRST_DATE: StreamTime = StreamTime(946_684_800_000);

/// What to tell an agent that asks while no receiver is open.
pub(crate) const NONE_OPEN: &str = "No receiver is open in ubloxide. Connect a receiver or open a .ubx recording in the app window, then call again.";

/// One open receiver and its newest snapshot.
pub(crate) struct Target {
    /// Its number in `list_receivers`, from 1.
    pub number: usize,
    pub entry: RosterEntry,
    pub snapshot: Arc<Snapshot>,
}

impl Target {
    fn new(index: usize, entry: &RosterEntry) -> Self {
        Self {
            number: index + 1,
            entry: entry.clone(),
            snapshot: entry.reader.snapshot(),
        }
    }

    /// The time on the stream clock of this receiver now: the computer
    /// time for a live receiver, and the replay position for a file.
    pub fn now(&self) -> StreamTime {
        match &self.snapshot.link.replay {
            Some(replay) => replay.position,
            None => gnss_link::source::now(),
        }
    }

    /// Seconds since the newest frame. Null before the first frame.
    pub fn age_s(&self) -> Value {
        match self.snapshot.state.health.last_frame {
            Some(last) => round(self.now().seconds_since(last).max(0.0), 1),
            None => Value::Null,
        }
    }

    /// Seconds since the newest message of one of these types, such as
    /// "SEC-SIG". Null when none of them arrived. A receiver keeps the
    /// answer to one old poll for a type that is off, so a value from such
    /// a message needs its age.
    pub fn age_of(&self, names: &[&str]) -> Value {
        let messages = &self.snapshot.state.messages;
        let newest = names
            .iter()
            .filter_map(|name| Some(messages.get(name)?.last_seen))
            .max();
        match newest {
            Some(newest) => round(self.now().seconds_since(newest).max(0.0), 1),
            None => Value::Null,
        }
    }

    /// The fields that start each result about one receiver.
    pub fn head(&self) -> Value {
        json!({
            "receiver": self.number,
            "label": self.entry.label,
            "age_s": self.age_s(),
        })
    }
}

/// Each open receiver, in the order of the sidebar.
pub(crate) fn targets(cx: &Context) -> Vec<Target> {
    let entries = cx.roster.entries();
    entries
        .iter()
        .enumerate()
        .map(|(index, entry)| Target::new(index, entry))
        .collect()
}

/// The receiver that the `receiver` argument names: its number, or its
/// label. With no argument, the one receiver that is open.
pub(crate) fn target(cx: &Context, args: &Value) -> Result<Target, String> {
    let entries = cx.roster.entries();
    if entries.is_empty() {
        return Err(NONE_OPEN.to_owned());
    }
    let open = || {
        let list: Vec<String> = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| format!("{} ({})", index + 1, entry.label))
            .collect();
        format!("Open receivers: {}.", list.join(", "))
    };
    let by_number = |number: u64| {
        usize::try_from(number)
            .ok()
            .and_then(|number| number.checked_sub(1))
            .and_then(|index| Some(Target::new(index, entries.get(index)?)))
            .ok_or_else(|| format!("No receiver has the number {number}. {}", open()))
    };
    match args.get("receiver") {
        None | Some(Value::Null) => match &*entries {
            [entry] => Ok(Target::new(0, entry)),
            _ => Err(format!(
                "{} receivers are open. Set `receiver` to a number or a label. {}",
                entries.len(),
                open()
            )),
        },
        Some(Value::Number(number)) => match number.as_u64() {
            Some(number) => by_number(number),
            None => Err(format!("No receiver has the number {number}. {}", open())),
        },
        Some(Value::String(text)) => {
            let text = text.trim();
            let named: Vec<usize> = (0..entries.len())
                .filter(|&index| entries[index].label.eq_ignore_ascii_case(text))
                .collect();
            match (named.as_slice(), text.parse::<u64>()) {
                ([index], _) => Ok(Target::new(*index, &entries[*index])),
                ([], Ok(number)) => by_number(number),
                ([], Err(_)) => Err(format!("No receiver has the label \"{text}\". {}", open())),
                (several, _) => Err(format!(
                    "{} receivers have the label \"{text}\". Set `receiver` to the number of one. {}",
                    several.len(),
                    open()
                )),
            }
        }
        Some(_) => Err(format!(
            "`receiver` must be a number or a label. {}",
            open()
        )),
    }
}

/// The source in a few words, such as "serial COM5 at 115200 baud".
pub(crate) fn source_text(source: &SourceSpec) -> String {
    match source {
        SourceSpec::Serial { port, baud } => format!("serial {port} at {baud} baud"),
        SourceSpec::Tcp { address } => format!("tcp {address}"),
        SourceSpec::File { path, .. } => format!("file replay of {}", path.display()),
    }
}

/// The link state as one word, and why for a link that has a problem.
pub(crate) fn link_state(state: &LinkState) -> (&'static str, Option<&str>) {
    match state {
        LinkState::Connecting => ("connecting", None),
        LinkState::Open => ("open", None),
        LinkState::Reconnecting(why) => ("reconnecting", Some(why)),
        LinkState::Ended => ("ended", None),
        LinkState::Failed(why) => ("failed", Some(why)),
    }
}

/// Adds the time of something to `value`: `utc` from the computer clock,
/// or `stream_s`, the seconds since the start of a recording that has no
/// time index.
pub(crate) fn stamp(mut value: Value, time: StreamTime) -> Value {
    if time >= FIRST_DATE {
        value["utc"] = session::utc_iso(time).into();
    } else {
        value["stream_s"] = round(time.millis() as f64 / 1000.0, 3);
    }
    value
}

/// A number with at most `digits` decimals. Null for a value that is not
/// finite, such as a gap in a series.
pub(crate) fn round(value: f64, digits: i32) -> Value {
    if !value.is_finite() {
        return Value::Null;
    }
    let scale = 10f64.powi(digits);
    let rounded = (value * scale).round() / scale;
    // A whole number prints as "5", not "5.0".
    if rounded.fract() == 0.0 && rounded.abs() < 1e15 {
        json!(rounded as i64)
    } else {
        json!(rounded)
    }
}

/// An accuracy estimate in meters. The receiver sends the largest value
/// of the field while it has no estimate, which is null here.
pub(crate) fn accuracy_m(value: f64) -> Value {
    const NO_ESTIMATE_M: f64 = 400_000.0;
    if value >= NO_ESTIMATE_M {
        Value::Null
    } else {
        round(value, 3)
    }
}

/// An optional whole number argument within limits. A value outside the
/// limits moves to the nearest limit.
pub(crate) fn int_arg(
    args: &Value,
    name: &str,
    default: u64,
    (least, most): (u64, u64),
) -> Result<u64, String> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(default),
        Some(value) => value
            .as_u64()
            .or_else(|| value.as_f64().map(|number| number.max(0.0) as u64))
            .or_else(|| value.as_str()?.trim().parse().ok())
            .map(|number| number.clamp(least, most))
            .ok_or_else(|| format!("`{name}` must be a whole number from {least} to {most}.")),
    }
}

/// An optional text argument.
pub(crate) fn text_arg<'a>(args: &'a Value, name: &str) -> Result<Option<&'a str>, String> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.trim())),
        Some(_) => Err(format!("`{name}` must be text.")),
    }
}

/// An optional true or false argument.
pub(crate) fn bool_arg(args: &Value, name: &str) -> Result<bool, String> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        Some(Value::String(text)) if text.eq_ignore_ascii_case("true") => Ok(true),
        Some(Value::String(text)) if text.eq_ignore_ascii_case("false") => Ok(false),
        Some(_) => Err(format!("`{name}` must be true or false.")),
    }
}
