//! The tools: what an agent reads about each one, and the call of each.
//!
//! A tool is a function from the [`Context`] and the arguments to a JSON
//! value. A read tool reads the newest snapshot of a receiver and sends
//! nothing to it. An action tool (`actions.rs`) gives one
//! [`Action`](crate::actions::Action) to the app. The texts here are what
//! the agent reads to choose a tool, so each one says first what the tool
//! does and when to use it.
//!
//! The results follow the same rules in all tools:
//!
//! - A name ends with its unit, such as `h_acc_m` or `cno_dbhz`.
//! - `age_s` is the time since the newest data, so an agent sees a value
//!   that is old.
//! - `utc` is the computer time. The time that the receiver reports is a
//!   separate field, because an attack can move it.
//! - A long list is `columns` and `rows`, and it says what it left out.

mod actions;
mod events;
mod history;
mod messages;
mod receivers;
mod security;
mod signals;

use std::sync::OnceLock;

use serde_json::{Value, json};

use crate::Context;

/// What an agent reads about the server before it sees the tools.
pub const INSTRUCTIONS: &str = "ubloxide is a desktop app that shows u-blox ZED-F9P and ZED-F9K GNSS receivers. These tools work on the receivers that are open in the app now: live receivers on serial or TCP, and .ubx recordings in replay. Start with `list_receivers`. With one receiver open, `receiver_status` with no arguments gives its full state. Most tools only read and send nothing to a receiver. Five tools are actions: `connect_receiver`, `set_messages`, `start_recording`, `stop_recording`, and `restart_receiver`. An action shows in the app window, and it runs only when the user turned on Agent actions in the app; the result of a call says so when they are off. In a result, a name ends with its unit, `age_s` is the seconds since the newest data of that receiver, and null means the receiver did not report the value. `utc` is the time of the computer; `receiver_utc` is the time the receiver reports, which an attack can move. A recording with no time index has `stream_s`, the seconds since its start, in place of `utc`.";

/// The tools that change something. The app runs them only when the user
/// allows it, and a call can wait for the answer of the user.
pub const ACTIONS: [&str; 5] = [
    "connect_receiver",
    "set_messages",
    "start_recording",
    "stop_recording",
    "restart_receiver",
];

/// What the description of each action tool ends with.
const ACTION: &str = "This tool is an action. It runs only when the user set Agent actions to \"Ask me\" or \"Allow\" in ubloxide (Settings > Agents). With \"Ask me\" the app asks the user to allow each call, and the call waits up to 60 seconds for the answer.";

/// Why a call gave no result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// No tool has this name.
    UnknownTool(String),
    /// The tool ran and has this to tell the agent, such as an argument to
    /// correct. The text says what to do next.
    Failed(String),
}

const RECEIVER: &str = "The `receiver` number from `list_receivers`, such as \"1\", or the label of the receiver, such as \"COM5\". Omit it when one receiver is open.";

/// The definition of each tool in the form of the MCP `tools/list` result.
pub fn definitions() -> &'static [Value] {
    static DEFINITIONS: OnceLock<Vec<Value>> = OnceLock::new();
    DEFINITIONS.get_or_init(|| {
        // Text, because some agents cannot load a tool whose argument has
        // two types. A call with a JSON number works too.
        let receiver = || json!({"type": "string", "description": RECEIVER});
        vec![
            tool(
                "list_receivers",
                "List receivers",
                "Lists the receivers that are open in the ubloxide app, each with its link state, firmware, fix, horizontal accuracy, jamming and spoofing level, and the seconds since its newest data. Call it first: the other tools take its `receiver` numbers. An empty list means that no receiver is open in the app.",
                json!({}),
                &[],
            ),
            tool(
                "receiver_status",
                "Receiver status",
                "Returns the full state of one receiver now: link, firmware, fix and position, accuracy, time, a signal summary, the jamming and spoofing levels, the recording, the newest restart with its time to first fix, and the health of the stream. Use it to answer what a receiver does now. For the detail of one part use `signals`, `security_status`, or `read_message`.",
                json!({"receiver": receiver()}),
                &[],
            ),
            tool(
                "signals",
                "Satellites and signals",
                "Lists each signal that one receiver tracks, from the newest NAV-SIG and NAV-SAT: satellite, signal name, C/N0, quality, used in the solution or not, elevation, azimuth, and pseudorange residual. Use it to see which satellites the receiver uses and how strong they are. A tracked signal that is not used and has a large residual can be a rejected or false signal.",
                json!({
                    "receiver": receiver(),
                    "used_only": {"type": "boolean", "description": "True lists only the signals that the receiver uses in its solution. Default false."},
                    "min_cno_dbhz": {"type": "integer", "minimum": 0, "maximum": 99, "description": "Lists only the signals with at least this C/N0, such as 30. Default 0, which also lists the signals the receiver only searches for."},
                    "gnss": {"type": "string", "enum": ["GPS", "SBAS", "Galileo", "BeiDou", "QZSS", "GLONASS", "NavIC"], "description": "Lists only the signals of this constellation. Default all."},
                }),
                &[],
            ),
            tool(
                "security_status",
                "Jamming and spoofing",
                "Returns the jamming and spoofing state of one receiver in full: the combined levels and since when, SEC-SIG, the SEC-SIGLOG events, the NAV-STATUS spoofing flag, the AGC and CW jamming indicator of each RF band from MON-RF, and each change of level. Use it when `receiver_status` shows a level other than \"not detected\", or to explain why a level is what it is. Each part has its own `age_s`: a level from a message that is minutes old says nothing about now. \"not detected\" does not prove that there is no attack.",
                json!({"receiver": receiver()}),
                &[],
            ),
            tool(
                "messages",
                "Message types",
                "Lists each message type that one receiver sent (UBX, NMEA, RTCM) with its count, rate, age, and size. Use it to see which messages are on, and to get the exact `name` for `read_message`. A type that the other tools need and that is not in the list is off in the receiver.",
                json!({"receiver": receiver()}),
                &[],
            ),
            tool(
                "read_message",
                "Read a message",
                "Returns the newest frames of one message type of one receiver, newest first, each with its decoded fields and its bytes in hex. Use it for a value that the other tools do not return, or to check a value at its source. `fields` is null for a type with no decoder; the hex is then the only content.",
                json!({
                    "name": {"type": "string", "description": "The message type as `messages` names it, such as \"NAV-PVT\", \"SEC-SIG\", or \"NMEA GNGGA\"."},
                    "receiver": receiver(),
                    "count": {"type": "integer", "minimum": 1, "maximum": 50, "description": "How many of the newest frames to return. Default 1."},
                }),
                &["name"],
            ),
            tool(
                "history",
                "History of a value",
                "Returns how one value of one receiver changed in the last seconds: its minimum, mean, maximum, and newest value, and at most 60 rows in time order. Use it to see a trend or a sudden change, such as a C/N0 drop when jamming starts. A long time span gives rows that are each the mean of `step_s` seconds; null is a gap where the receiver had no value.",
                json!({
                    "metric": {"type": "string", "enum": history::METRICS, "description": "`h_acc_m`: horizontal accuracy. `cno_mean_used_dbhz`: mean C/N0 of the signals in use. `agc_percent`: gain of each RF band; a drop can be jamming. `cw_jam_ind`: CW jamming indicator of each RF band, 0 to 255. `clock_bias_ns` and `clock_drift_ns_per_s`: the receiver clock; a jump can be spoofing."},
                    "receiver": receiver(),
                    "seconds": {"type": "integer", "minimum": 1, "maximum": 3600, "description": "The time span before now. Default 300."},
                }),
                &["metric"],
            ),
            tool(
                "events",
                "Events",
                "Lists what occurred on the open receivers in time order, oldest first: fix gained and lost, each start and end of a jamming or spoofing alert, each cold, warm, or hot start that the app sent and how it ended, each restart that the receiver showed in NAV-STATUS with the first fix after it, and the events of the recording that runs now. Use it to answer what changed and when. It starts when the app opened the receiver; `recordings` has the events of older sessions.",
                json!({
                    "receiver": {"type": "string", "description": "The `receiver` number from `list_receivers`, such as \"1\", or the label of the receiver. Omit it for the events of all open receivers."},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 200, "description": "The most events to return; the newest are kept. Default 50."},
                }),
                &[],
            ),
            tool(
                "recordings",
                "Recordings",
                "Lists the recording sessions in the recordings folder of the app, newest first, each with its .ubx files and their sizes. With `session` it returns one session with its timeline: recording start and stop, each restart and its time to first fix, and link drops. Use it to find what was recorded and what occurred in a session. It does not return the content of a .ubx file.",
                json!({
                    "session": {"type": "string", "description": "The name of one session folder, as the list names it, such as \"20261213-052001\". Omit it for the list."},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 50, "description": "The most sessions to list. Default 10."},
                }),
                &[],
            ),
            tool(
                "list_ports",
                "Serial ports",
                "Lists the serial ports of this computer, each with its kind (\"u-blox USB\", \"USB serial adapter\", or \"Serial port\"), its USB product text, and its receiver number when it is open in the app. Use it to find the `port` for `connect_receiver`. It opens no port and sends nothing.",
                json!({}),
                &[],
            ),
            action(
                "connect_receiver",
                "Connect receivers",
                &format!("Opens receivers in the ubloxide app: each one gets a row in the sidebar and a tab, and the app asks it for its firmware version (MON-VER). Use it when the user asks to open or connect receivers. Set one of `all`, `port`, or `tcp`. The result lists the new `receiver` numbers. A serial port opens in one program at a time, so a port that u-center holds fails; `list_receivers` then shows the link state \"failed\" with the reason. It opens no .ubx file. {ACTION}"),
                json!({
                    "all": {"type": "boolean", "description": "True opens each u-blox USB port that is not open in the app yet. Use it for \"open all receivers\"."},
                    "port": {"type": "string", "description": "One serial port by its name in `list_ports`, such as \"COM5\" or \"/dev/ttyACM0\"."},
                    "baud": {"type": "integer", "minimum": 1, "description": "The baud rate for `port`, such as 38400. Omit it: the USB port of a receiver ignores it, and for a UART adapter the app finds the rate, which takes some seconds."},
                    "tcp": {"type": "string", "description": "A receiver behind a TCP socket, as HOST:PORT, such as \"192.168.1.20:2101\"."},
                }),
                &[],
                false,
            ),
            action(
                "set_messages",
                "Set output messages",
                &format!("Turns on all UBX and NMEA output messages of one live receiver (`all_on`), or puts back the outputs that the receiver had before the app turned them on (`restore`). Use `all_on` when `receiver_status` has types in `not_received`, so that the other tools get the signals and the jamming and spoofing state. The change is in the RAM of the receiver: a restart or a power cycle undoes it. {ACTION}"),
                json!({
                    "mode": {"type": "string", "enum": ["all_on", "restore"], "description": "`all_on` turns on all messages. `restore` works only after `all_on` or a recording of this run of the app."},
                    "receiver": receiver(),
                }),
                &["mode"],
                true,
            ),
            action(
                "start_recording",
                "Start recording",
                &format!("Starts one recording session for all live receivers: a new session folder with one .ubx file for each receiver and a timeline. Each receiver first turns on all messages. It fails when a recording already runs or when no live receiver is open. {ACTION}"),
                json!({}),
                &[],
                false,
            ),
            action(
                "stop_recording",
                "Stop recording",
                &format!("Stops the recording of all receivers and returns the files that it wrote. It fails when no recording runs. Use it only when the user asks to stop, because a recording that stops early loses the rest of a test. {ACTION}"),
                json!({}),
                &[],
                true,
            ),
            action(
                "restart_receiver",
                "Restart receivers",
                &format!("Sends a cold, warm, or hot start (UBX-CFG-RST) to one live receiver, or to all live receivers when `receiver` is omitted. Use it only when the user asks for a restart, for example to measure the time to first fix. The receiver loses its fix, its link drops, and the app connects again. The call returns when the command is sent, not when the fix is back. {ACTION}"),
                json!({
                    "kind": {"type": "string", "enum": ["cold", "warm", "hot"], "description": "`cold` clears all navigation data: ephemeris, almanac, position, and time. `warm` clears the ephemeris. `hot` keeps all, as after a short power cut."},
                    "receiver": {"type": "string", "description": "The `receiver` number from `list_receivers`, such as \"1\", or the label of the receiver. Omit it to restart all live receivers."},
                }),
                &["kind"],
                true,
            ),
        ]
    })
}

/// A tool that changes something. `destructive` is for a change that is
/// more than an addition: one that takes something away, such as the fix
/// of a receiver.
fn action(
    name: &str,
    title: &str,
    description: &str,
    properties: Value,
    required: &[&str],
    destructive: bool,
) -> Value {
    let mut definition = tool(name, title, description, properties, required);
    definition["annotations"] = json!({
        "readOnlyHint": false,
        "destructiveHint": destructive,
        "idempotentHint": false,
        "openWorldHint": false,
    });
    definition
}

fn tool(name: &str, title: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "title": title,
        "description": description,
        "inputSchema": {
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        },
        "annotations": {
            "readOnlyHint": true,
            "destructiveHint": false,
            "idempotentHint": true,
            "openWorldHint": false,
        },
    })
}

/// Runs the tool `name` with `args`, which is an object or null.
pub fn call(cx: &Context, name: &str, args: &Value) -> Result<Value, Error> {
    let Some(definition) = definitions().iter().find(|tool| tool["name"] == name) else {
        return Err(Error::UnknownTool(name.to_owned()));
    };
    let none = json!({});
    let args = if args.is_null() { &none } else { args };
    check_args(definition, args).map_err(Error::Failed)?;
    let result = match name {
        "list_receivers" => receivers::list_receivers(cx),
        "receiver_status" => receivers::receiver_status(cx, args),
        "signals" => signals::signals(cx, args),
        "security_status" => security::security_status(cx, args),
        "messages" => messages::messages(cx, args),
        "read_message" => messages::read_message(cx, args),
        "history" => history::history(cx, args),
        "events" => events::events(cx, args),
        "recordings" => events::recordings(cx, args),
        "list_ports" => actions::list_ports(cx),
        "connect_receiver" => actions::connect_receiver(cx, args),
        "set_messages" => actions::set_messages(cx, args),
        "start_recording" => actions::start_recording(cx),
        "stop_recording" => actions::stop_recording(cx),
        "restart_receiver" => actions::restart_receiver(cx, args),
        _ => return Err(Error::UnknownTool(name.to_owned())),
    };
    result.map_err(Error::Failed)
}

/// Rejects arguments that the tool does not have, with a text that names
/// them and lists the ones it has.
fn check_args(definition: &Value, args: &Value) -> Result<(), String> {
    let name = definition["name"].as_str().unwrap_or_default();
    let schema = &definition["inputSchema"];
    let known: Vec<&str> = schema["properties"]
        .as_object()
        .map(|properties| properties.keys().map(String::as_str).collect())
        .unwrap_or_default();
    let takes = if known.is_empty() {
        "It takes no arguments.".to_owned()
    } else {
        format!("Its arguments are {}.", known.join(", "))
    };
    let Some(args) = args.as_object() else {
        return Err(format!(
            "The arguments of `{name}` must be a JSON object. {takes}"
        ));
    };
    let unknown: Vec<&str> = args
        .keys()
        .map(String::as_str)
        .filter(|key| !known.contains(key))
        .collect();
    let missing: Vec<&str> = schema["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|key| args.get(*key).is_none_or(Value::is_null))
        .collect();
    if unknown.is_empty() && missing.is_empty() {
        return Ok(());
    }
    let mut text = String::new();
    if !unknown.is_empty() {
        text += &format!("`{name}` does not take {}. ", unknown.join(", "));
    }
    if !missing.is_empty() {
        text += &format!("Missing required: {}. ", missing.join(", "));
    }
    Err(text + &takes)
}
