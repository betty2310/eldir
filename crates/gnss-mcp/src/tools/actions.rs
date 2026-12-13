//! The tools that change something: they open receivers, set the messages,
//! record, and restart. Each one checks its arguments, then gives one
//! [`Action`] to the app, which asks the user when the setting says so.
//!
//! A call that cannot work, such as a restart of a file replay, fails here
//! with its reason, so that the app does not ask the user about it.

use gnss_link::SourceSpec;
use gnss_link::source::serial::{self, PortInfo};
use gnss_link::tasks::reset::ResetKind;
use serde_json::{Value, json};

use crate::Context;
use crate::actions::{Action, Endpoint, OFF, ReceiverRef};
use crate::context::{self, Target};

/// The baud rate for the USB port of a u-blox receiver, which ignores it.
const USB_BAUD: u32 = 115_200;

/// The receiver number of the open receiver on this serial port or TCP
/// address.
fn open_as(cx: &Context, name: &str) -> Option<usize> {
    let entries = cx.roster.entries();
    let position = entries.iter().position(|entry| match &entry.source {
        SourceSpec::Serial { port, .. } => port.eq_ignore_ascii_case(name),
        SourceSpec::Tcp { address } => address.eq_ignore_ascii_case(name),
        SourceSpec::File { .. } => false,
    })?;
    Some(position + 1)
}

fn run(cx: &Context, action: Action) -> Result<Value, String> {
    match &cx.actions {
        Some(host) => host.run(action),
        None => Err(OFF.to_owned()),
    }
}

pub(super) fn list_ports(cx: &Context) -> Result<Value, String> {
    let ports = serial::list_ports()
        .map_err(|error| format!("The system did not list its serial ports: {error}"))?;
    let rows: Vec<Value> = ports
        .iter()
        .map(|port| {
            json!({
                "port": port.name,
                "kind": port.kind.label(),
                "product": port.product,
                "open_as_receiver": open_as(cx, &port.name),
            })
        })
        .collect();
    Ok(json!({ "ports": rows }))
}

pub(super) fn connect_receiver(cx: &Context, args: &Value) -> Result<Value, String> {
    let all = context::bool_arg(args, "all")?;
    let port = context::text_arg(args, "port")?.filter(|port| !port.is_empty());
    let tcp = context::text_arg(args, "tcp")?.filter(|tcp| !tcp.is_empty());
    let baud = baud_arg(args)?;
    let chosen = usize::from(all) + usize::from(port.is_some()) + usize::from(tcp.is_some());
    if chosen != 1 {
        return Err(
            "Set one of `all` (true), `port` (a serial port name from `list_ports`), or `tcp` (HOST:PORT)."
                .to_owned(),
        );
    }
    if baud.is_some() && port.is_none() {
        return Err("`baud` goes with `port`. Omit it with `all` and `tcp`.".to_owned());
    }
    let already = |name: &str| {
        let number = open_as(cx, name)?;
        let entries = cx.roster.entries();
        let snapshot = entries[number - 1].reader.snapshot();
        Some(match context::link_state(&snapshot.link.state) {
            // The app does not try a failed link again.
            ("failed", why) => format!(
                "{name} is already open as receiver {number}, and its link failed ({}), so nothing changed. Tell the user to close that receiver in the ubloxide window, then call again.",
                why.unwrap_or("no reason given")
            ),
            _ => format!("{name} is already open as receiver {number}, so nothing changed."),
        })
    };

    let endpoints = if let Some(address) = tcp {
        check_address(address)?;
        if let Some(text) = already(address) {
            return Err(text);
        }
        vec![Endpoint::Tcp {
            address: address.to_owned(),
        }]
    } else if let Some(port) = port {
        if let Some(text) = already(port) {
            return Err(text);
        }
        // A port that the system does not list can still open, such as a
        // pseudo terminal, so the list only tells whether it is USB.
        let usb = serial::list_ports()
            .unwrap_or_default()
            .iter()
            .any(|known| known.is_ublox() && known.name.eq_ignore_ascii_case(port));
        vec![Endpoint::Serial {
            port: port.to_owned(),
            baud: baud.or(usb.then_some(USB_BAUD)),
        }]
    } else {
        let ports = serial::list_ports()
            .map_err(|error| format!("The system did not list its serial ports: {error}"))?;
        let waiting = waiting_ublox(cx, &ports);
        if waiting.is_empty() {
            let ublox = ports.iter().filter(|port| port.is_ublox()).count();
            let note = if ublox == 0 {
                "This computer has no u-blox USB port now, so nothing changed. `list_ports` shows the ports it has; a receiver on a UART adapter needs `port`."
            } else {
                "Each u-blox USB port is already open, so nothing changed."
            };
            return Ok(json!({"connected": [], "note": note}));
        }
        waiting
    };

    let mut result = run(cx, Action::Connect(endpoints))?;
    result["note"] = "A new link opens in about a second. Call `list_receivers` to see the link state and the firmware of each receiver.".into();
    Ok(result)
}

/// The u-blox USB ports that are not open in the app.
fn waiting_ublox(cx: &Context, ports: &[PortInfo]) -> Vec<Endpoint> {
    ports
        .iter()
        .filter(|port| port.is_ublox() && open_as(cx, &port.name).is_none())
        .map(|port| Endpoint::Serial {
            port: port.name.clone(),
            baud: Some(USB_BAUD),
        })
        .collect()
}

fn baud_arg(args: &Value) -> Result<Option<u32>, String> {
    let value = match args.get("baud") {
        None | Some(Value::Null) => return Ok(None),
        Some(value) => value,
    };
    value
        .as_u64()
        .or_else(|| value.as_str()?.trim().parse().ok())
        .and_then(|baud| u32::try_from(baud).ok())
        .filter(|baud| *baud > 0)
        .map(Some)
        .ok_or_else(|| {
            "`baud` must be a baud rate, such as 38400. Omit it and the app finds the rate."
                .to_owned()
        })
}

/// HOST:PORT with a port number.
fn check_address(address: &str) -> Result<(), String> {
    let valid = address.rsplit_once(':').is_some_and(|(host, port)| {
        !host.is_empty() && port.parse::<u16>().is_ok_and(|port| port != 0)
    });
    if valid {
        Ok(())
    } else {
        Err(format!(
            "`tcp` must be HOST:PORT, such as \"192.168.1.20:2101\", not \"{address}\"."
        ))
    }
}

/// The receiver of `args` when it is live. An action does nothing to a
/// file replay.
fn live(target: &Target, tool: &str) -> Result<ReceiverRef, String> {
    if target.entry.source.is_live() {
        Ok(ReceiverRef {
            index: target.number - 1,
            label: target.entry.label.clone(),
        })
    } else {
        Err(format!(
            "Receiver {} ({}) is a file replay. `{tool}` works only on a live receiver, on serial or TCP.",
            target.number, target.entry.label
        ))
    }
}

pub(super) fn set_messages(cx: &Context, args: &Value) -> Result<Value, String> {
    let all_on = match context::text_arg(args, "mode")? {
        Some("all_on") => true,
        Some("restore") => false,
        _ => return Err("`mode` must be \"all_on\" or \"restore\".".to_owned()),
    };
    let receiver = live(&context::target(cx, args)?, "set_messages")?;
    let mut result = run(cx, Action::SetMessages { receiver, all_on })?;
    result["note"] = if all_on {
        "The receiver gets the new outputs in a few seconds. Then `messages` lists the types that arrive, and `receiver_status` has no `not_received`."
    } else {
        "The receiver gets its earlier outputs back in a few seconds. Then `messages` shows the lower rates."
    }
    .into();
    Ok(result)
}

pub(super) fn start_recording(cx: &Context) -> Result<Value, String> {
    let targets = context::targets(cx);
    if let Some(recording) = targets
        .iter()
        .find_map(|target| target.snapshot.link.recording.as_ref())
    {
        return Err(format!(
            "A recording already runs ({}), so nothing changed. Call `stop_recording` first to start a new session.",
            recording.path.display()
        ));
    }
    if !targets.iter().any(|target| target.entry.source.is_live()) {
        return Err(
            "No live receiver is open, so there is nothing to record. Open one with `connect_receiver`, then call again."
                .to_owned(),
        );
    }
    let mut result = run(cx, Action::StartRecording)?;
    result["note"] = "Each live receiver turns on all messages first, then its file opens, which takes a few seconds. `receiver_status` then shows the `recording` file of a receiver, and `recordings` lists the session.".into();
    Ok(result)
}

pub(super) fn stop_recording(cx: &Context) -> Result<Value, String> {
    let recording = context::targets(cx)
        .iter()
        .any(|target| target.snapshot.link.recording.is_some());
    if !recording {
        return Err("No recording runs, so nothing changed.".to_owned());
    }
    run(cx, Action::StopRecording)
}

pub(super) fn restart_receiver(cx: &Context, args: &Value) -> Result<Value, String> {
    let kind = context::text_arg(args, "kind")?
        .and_then(|key| ResetKind::ALL.into_iter().find(|kind| kind.key() == key))
        .ok_or("`kind` must be \"cold\", \"warm\", or \"hot\".")?;
    let receivers = match args.get("receiver") {
        None | Some(Value::Null) => {
            let live: Vec<ReceiverRef> = context::targets(cx)
                .iter()
                .filter_map(|target| live(target, "restart_receiver").ok())
                .collect();
            if live.is_empty() {
                return Err(
                    "No live receiver is open, so there is nothing to restart. A file replay does not restart."
                        .to_owned(),
                );
            }
            live
        }
        Some(_) => vec![live(&context::target(cx, args)?, "restart_receiver")?],
    };
    let mut result = run(cx, Action::Restart { receivers, kind })?;
    result["note"] = "The receiver restarts now, its link drops, and the app connects again. `receiver_status` shows `restart` with its outcome and its time to first fix; a cold start can need minutes. Wait for that outcome before another restart.".into();
    Ok(result)
}
