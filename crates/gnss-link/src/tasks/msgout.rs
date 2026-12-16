//! Turns on every UBX and NMEA output message on one port, in the RAM layer
//! only, and puts the saved values back.
//!
//! [`EnableAllMessages`] runs these steps:
//!
//! 1. Poll MON-VER to choose the key profile: ZED-F9P or ZED-F9K.
//! 2. Read the RAM value of each key of the CFG-MSGOUT group with CFG-VALGET
//!    and a wild card, 64 keys at a time. Only this firmware's keys come back.
//! 3. Save those values in the [`OutputBackup`].
//! 4. Set each UBX and NMEA key of the port to 1 (once per navigation epoch)
//!    with CFG-VALSET, in one transaction, so the receiver applies all keys or
//!    none. A key must be in the firmware's answer and in the profile: a key
//!    that the profile does not know can be an undocumented output. When the
//!    receiver refuses the transaction, each key goes alone, and the keys it
//!    refuses stay as they are.
//! 5. Read the group again and check the new rates. The newest CFG-VALGET
//!    answer on the connection then shows the rates in use, and the recorder
//!    copies it to the start of the next file.
//!
//! [`RestoreMessages`] sets the changed keys back to their saved values. The
//! RAM layer is lost at a power cycle, so a receiver that is unplugged
//! before the restore also gets its old outputs back.
//!
//! The UI keeps one [`MessageSetup`] for each receiver. It makes the commands,
//! starts a recording after the setup, and restores the outputs when the
//! recording stops.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use gnss_core::cfg_keys::{self, Port, Product, Protocol};
use gnss_core::msg::Message;
use gnss_core::msg::cfg_val::{self, CfgItem, CfgValGet, LAYER_RAM, Layer, MAX_ITEMS, Transaction};
use gnss_core::state::FrameCx;
use gnss_core::ubx::{self, MessageKey};

use crate::receiver::{Command, LinkStatus};
use crate::source::SourceSpec;
use crate::source::serial::{self, PortKind};
use crate::task::{LinkIo, LinkTask, TaskState};

/// How long to wait for each answer of the receiver.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(1);

/// The rate that turns a message on: once per navigation epoch.
const ON: u64 = 1;

/// What [`EnableAllMessages`] read and changed, so that
/// [`RestoreMessages`] can put it back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedOutputs {
    pub product: Product,
    pub port: Port,
    /// The RAM value of each key of the CFG-MSGOUT group before the change.
    pub group: Vec<CfgItem>,
    /// The keys that were set to 1, with their saved values.
    pub changed: Vec<CfgItem>,
    /// Keys of the CFG-MSGOUT group that the receiver has but no profile
    /// lists. They stay as they are.
    pub unknown: usize,
    /// Keys that the receiver refused to set to 1. They stay as they are.
    pub refused: Vec<u32>,
}

/// The saved output rates of one receiver. The tasks and the UI share it.
#[derive(Clone, Debug, Default)]
pub struct OutputBackup(Arc<Mutex<Shared>>);

#[derive(Debug, Default)]
struct Shared {
    saved: Option<SavedOutputs>,
    /// Counts the runs of [`EnableAllMessages`] that ended, done or failed.
    runs_ended: u64,
}

impl OutputBackup {
    pub fn get(&self) -> Option<SavedOutputs> {
        self.lock().saved.clone()
    }

    fn lock(&self) -> MutexGuard<'_, Shared> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The receiver port at the other end of a source. A network bridge
/// connects to UART1. For a serial port, the USB vendor ID decides: the
/// u-blox ID is the receiver's own USB port, and any other port is a UART,
/// such as a USB-to-UART adapter (FTDI, CP210x, CH340) or a port of the
/// computer. Only the vendor ID tells a `COM5` on Windows apart.
pub fn port_for(source: &SourceSpec) -> Port {
    match source {
        SourceSpec::Serial { port, .. } => serial_port(port, serial::port_kind(port)),
        SourceSpec::Tcp { .. } => Port::Uart1,
        SourceSpec::File { .. } => Port::Usb,
    }
}

/// `kind` is None for a port that is not in the list, such as a typed
/// path. Then the name decides: an adapter (`ttyUSB`, `usbserial`, `SLAB`,
/// `wchusbserial`) is UART1, and any other name is USB, such as
/// `cu.usbmodem11301` or `ttyACM0`.
fn serial_port(name: &str, kind: Option<PortKind>) -> Port {
    match kind {
        Some(PortKind::UbloxUsb) => Port::Usb,
        Some(PortKind::UsbSerial | PortKind::Other) => Port::Uart1,
        None => {
            let bridges = ["ttyUSB", "usbserial", "SLAB", "wchusbserial"];
            if bridges.iter().any(|bridge| name.contains(bridge)) {
                Port::Uart1
            } else {
                Port::Usb
            }
        }
    }
}

/// The message setup of one receiver, as the UI keeps it.
#[derive(Debug)]
pub struct MessageSetup {
    backup: OutputBackup,
    port: Port,
    was_recording: bool,
    /// A recording to start when the run of [`EnableAllMessages`] after
    /// this count of ended runs ends.
    record_after: Option<(PathBuf, u64)>,
}

impl MessageSetup {
    pub fn new(source: &SourceSpec) -> Self {
        Self {
            backup: OutputBackup::default(),
            port: port_for(source),
            was_recording: false,
            record_after: None,
        }
    }

    pub fn port(&self) -> Port {
        self.port
    }

    /// The command that turns on all messages.
    pub fn enable_all(&self) -> Command {
        Command::Run(Box::new(EnableAllMessages::new(
            self.backup.clone(),
            self.port,
        )))
    }

    /// Turns on all messages, then records into `path`: [`Self::on_link`]
    /// returns the start command when the setup ended. A failed setup still
    /// records, and the task report says why it failed.
    pub fn enable_all_then_record(&mut self, path: PathBuf) -> Command {
        self.record_after = Some((path, self.backup.lock().runs_ended));
        self.enable_all()
    }

    /// The command that puts the saved output rates back.
    pub fn restore(&self) -> Command {
        Command::Run(Box::new(RestoreMessages::new(self.backup.clone())))
    }

    /// True while saved output rates wait to go back.
    pub fn has_saved(&self) -> bool {
        self.backup.lock().saved.is_some()
    }

    /// One line for the UI, such as "112 messages on (USB), saved 575
    /// values".
    pub fn summary(&self) -> Option<String> {
        let saved = self.backup.get()?;
        let mut line = format!(
            "{} messages on ({}), saved {} values",
            saved.changed.len(),
            saved.port.name(),
            saved.group.len()
        );
        if saved.unknown > 0 {
            line.push_str(&format!(
                ", {} unknown keys left as they are",
                saved.unknown
            ));
        }
        if !saved.refused.is_empty() {
            let names: Vec<String> = saved
                .refused
                .iter()
                .map(|&key| cfg_keys::key_name(key).unwrap_or(format!("{key:#010x}")))
                .collect();
            line.push_str(&format!(", the receiver refused {}", names.join(", ")));
        }
        Some(line)
    }

    /// Call with each new link status. Returns the command to start the
    /// recording after the setup, or to restore the saved output rates when
    /// a recording stopped.
    pub fn on_link(&mut self, link: &LinkStatus) -> Option<Command> {
        let recording = link.recording.is_some();
        let stopped = self.was_recording && !recording;
        self.was_recording = recording;
        if let Some((_, runs_before)) = &self.record_after
            && self.backup.lock().runs_ended > *runs_before
        {
            let (path, _) = self.record_after.take()?;
            return Some(Command::StartRecording(path));
        }
        (stopped && self.has_saved()).then(|| self.restore())
    }
}

/// Sends a list of items with VALSET to the RAM layer, 64 items in each
/// message, and waits for each ACK. More than one message makes one
/// transaction, which an empty message applies.
///
/// The receiver refuses a whole message, or a whole transaction, for one
/// key it does not take. The ZED-F9K with LAP 1.50 refuses
/// CFG-MSGOUT-UBX_RXM_RAWX, for example. After a refusal the writer sends
/// each item alone, keeps the refused ones in `refused`, and goes on.
#[derive(Debug, Default)]
struct Writer {
    batches: Vec<Vec<CfgItem>>,
    next: usize,
    sent_at: Duration,
    one_by_one: bool,
    refused: Vec<CfgItem>,
}

impl Writer {
    fn new(items: &[CfgItem]) -> Self {
        let mut batches: Vec<Vec<CfgItem>> = items.chunks(MAX_ITEMS).map(<[_]>::to_vec).collect();
        // The receiver ignores the items of the message that applies a
        // transaction (HPG 1.51 interface description, 6.6), so the
        // transaction ends with an empty message.
        if batches.len() > 1 {
            batches.push(Vec::new());
        }
        Self {
            batches,
            ..Self::default()
        }
    }

    fn send_next(&mut self, now: Duration, io: &mut dyn LinkIo) -> TaskState {
        let transaction = match (self.batches.len(), self.next) {
            _ if self.one_by_one => Transaction::None,
            (1, _) => Transaction::None,
            (_, 0) => Transaction::Start,
            (len, next) if next + 1 == len => Transaction::Apply,
            _ => Transaction::Continue,
        };
        let payload = cfg_val::valset(LAYER_RAM, transaction, &self.batches[self.next]);
        self.next += 1;
        self.sent_at = now;
        send(io, MessageKey::CFG_VALSET, &payload)
    }

    /// Returns Done when the receiver accepted the last message.
    fn on_frame(&mut self, msg: &Message, now: Duration, io: &mut dyn LinkIo) -> TaskState {
        let Message::Ack(ack) = msg else {
            return TaskState::Running;
        };
        if ack.request != MessageKey::CFG_VALSET {
            return TaskState::Running;
        }
        if !ack.accepted {
            if self.one_by_one {
                self.refused.push(self.batches[self.next - 1][0]);
            } else {
                // The receiver applied nothing. Try each item alone.
                self.batches = self
                    .batches
                    .concat()
                    .into_iter()
                    .map(|item| vec![item])
                    .collect();
                self.next = 0;
                self.one_by_one = true;
                return self.send_next(now, io);
            }
        }
        if self.next < self.batches.len() {
            self.send_next(now, io)
        } else if self.refused.len() == self.batches.len() {
            TaskState::Failed("The receiver refused the new output rates.".to_owned())
        } else {
            TaskState::Done
        }
    }

    fn was_refused(&self, key: u32) -> bool {
        self.refused.iter().any(|item| item.key == key)
    }
}

fn send(io: &mut dyn LinkIo, key: MessageKey, payload: &[u8]) -> TaskState {
    match io.send(&ubx::encode(key, payload)) {
        Ok(()) => TaskState::Running,
        Err(error) => TaskState::Failed(error.to_string()),
    }
}

fn timed_out(now: Duration, sent_at: Duration, what: &str) -> TaskState {
    if now.saturating_sub(sent_at) > ANSWER_TIMEOUT {
        TaskState::Failed(format!("The receiver did not answer the {what}."))
    } else {
        TaskState::Running
    }
}

#[derive(Debug)]
enum Step {
    AskModule,
    /// Reads the group: first to save it, then to check the new rates.
    ReadGroup {
        position: u16,
    },
    Write(Writer),
}

#[derive(Debug)]
pub struct EnableAllMessages {
    backup: OutputBackup,
    port: Port,
    step: Step,
    product: Option<Product>,
    /// The items of the group read so far.
    read: Vec<CfgItem>,
    /// The keys set to 1. Empty until the receiver accepted them; then the
    /// second read checks them.
    set: Vec<u32>,
    /// The time of the newest tick, so that a request knows when it left.
    now: Duration,
    sent_at: Duration,
    /// True when this task saved the backup and the receiver did not accept
    /// a change yet. A failure then removes the backup again.
    saved_here: bool,
}

impl EnableAllMessages {
    pub fn new(backup: OutputBackup, port: Port) -> Self {
        Self {
            backup,
            port,
            step: Step::AskModule,
            product: None,
            read: Vec::new(),
            set: Vec::new(),
            now: Duration::ZERO,
            sent_at: Duration::ZERO,
            saved_here: false,
        }
    }

    fn poll_group(&mut self, position: u16, io: &mut dyn LinkIo) -> TaskState {
        self.step = Step::ReadGroup { position };
        self.sent_at = self.now;
        let payload = CfgValGet::poll(Layer::Ram, position, &[cfg_keys::MSGOUT_ALL]);
        send(io, MessageKey::CFG_VALGET, &payload)
    }

    fn group_read(&mut self, io: &mut dyn LinkIo) -> TaskState {
        let group = std::mem::take(&mut self.read);
        if self.set.is_empty() {
            self.save_and_write(group, io)
        } else {
            let kept = self
                .set
                .iter()
                .filter(|&&key| !group.contains(&CfgItem { key, value: ON }))
                .count();
            match kept {
                0 => TaskState::Done,
                kept => {
                    TaskState::Failed(format!("The receiver kept {kept} output rates unchanged."))
                }
            }
        }
    }

    /// Saves the group and sends the new rates.
    fn save_and_write(&mut self, group: Vec<CfgItem>, io: &mut dyn LinkIo) -> TaskState {
        let product = self.product.expect("set before the group is read");
        let mut unknown = 0;
        let mut changed = Vec::new();
        for &item in &group {
            let Some((msg, port)) = cfg_keys::find_msgout(item.key) else {
                unknown += 1;
                continue;
            };
            let wanted = port == self.port
                && msg.is_in(product)
                && matches!(msg.protocol(), Protocol::Ubx | Protocol::Nmea);
            if wanted && item.value != ON {
                changed.push(item);
            }
        }
        let to_set: Vec<CfgItem> = changed
            .iter()
            .map(|item| CfgItem {
                key: item.key,
                value: ON,
            })
            .collect();

        let mut shared = self.backup.lock();
        match shared.saved.as_mut() {
            // A second run keeps the first saved values: the receiver now
            // holds the changed ones.
            Some(saved) => {
                for item in changed {
                    if !saved.changed.iter().any(|old| old.key == item.key) {
                        saved.changed.push(item);
                    }
                }
            }
            None => {
                shared.saved = Some(SavedOutputs {
                    product,
                    port: self.port,
                    group,
                    changed,
                    unknown,
                    refused: Vec::new(),
                });
                self.saved_here = true;
            }
        }
        drop(shared);

        if to_set.is_empty() {
            return TaskState::Done;
        }
        let mut writer = Writer::new(&to_set);
        let state = writer.send_next(self.now, io);
        self.step = Step::Write(writer);
        state
    }

    fn step(&mut self, cx: &FrameCx, io: &mut dyn LinkIo) -> TaskState {
        match (&mut self.step, cx.msg) {
            (Step::AskModule, Message::MonVer(version)) => {
                let module = version.extension("MOD").unwrap_or("unknown");
                let Some(product) = Product::from_module(module) else {
                    return TaskState::Failed(format!(
                        "No message profile for module {module}. Known: ZED-F9P, ZED-F9K."
                    ));
                };
                self.product = Some(product);
                self.poll_group(0, io)
            }
            (&mut Step::ReadGroup { position }, Message::CfgValGet(answer))
                if answer.position == position && is_msgout_answer(answer) =>
            {
                self.read.extend_from_slice(&answer.items);
                if answer.items.len() < MAX_ITEMS {
                    self.group_read(io)
                } else {
                    self.poll_group(position + MAX_ITEMS as u16, io)
                }
            }
            (&mut Step::ReadGroup { position }, Message::Ack(ack))
                if ack.request == MessageKey::CFG_VALGET && !ack.accepted =>
            {
                if position == 0 {
                    TaskState::Failed("The receiver refused to read CFG-MSGOUT.".to_owned())
                } else {
                    // The group has a multiple of 64 keys: there is no
                    // next item.
                    self.group_read(io)
                }
            }
            (Step::Write(writer), msg) => match writer.on_frame(msg, self.now, io) {
                TaskState::Done => {
                    self.set = writer
                        .batches
                        .iter()
                        .flatten()
                        .map(|item| item.key)
                        .filter(|&key| !writer.was_refused(key))
                        .collect();
                    // A refused key keeps its value, so the restore leaves
                    // it alone.
                    if let Some(saved) = self.backup.lock().saved.as_mut() {
                        saved.changed.retain(|item| !writer.was_refused(item.key));
                        for item in &writer.refused {
                            if !saved.refused.contains(&item.key) {
                                saved.refused.push(item.key);
                            }
                        }
                    }
                    self.saved_here = false;
                    self.poll_group(0, io)
                }
                state => state,
            },
            _ => TaskState::Running,
        }
    }

    /// Keeps the shared state right when the task ends.
    fn end(&mut self, state: TaskState) -> TaskState {
        if state == TaskState::Running {
            return state;
        }
        let mut shared = self.backup.lock();
        if matches!(state, TaskState::Failed(_)) && self.saved_here {
            shared.saved = None;
        }
        shared.runs_ended += 1;
        state
    }
}

impl LinkTask for EnableAllMessages {
    fn name(&self) -> &'static str {
        "Turn on all messages"
    }

    fn start(&mut self, io: &mut dyn LinkIo) -> TaskState {
        let state = send(io, MessageKey::MON_VER, &[]);
        self.end(state)
    }

    fn on_frame(&mut self, cx: &FrameCx, io: &mut dyn LinkIo) -> TaskState {
        let state = self.step(cx, io);
        self.end(state)
    }

    fn on_tick(&mut self, since_start: Duration, _io: &mut dyn LinkIo) -> TaskState {
        self.now = since_start;
        let state = match &self.step {
            Step::AskModule => timed_out(since_start, Duration::ZERO, "MON-VER poll"),
            Step::ReadGroup { .. } => timed_out(since_start, self.sent_at, "CFG-VALGET poll"),
            Step::Write(writer) => timed_out(since_start, writer.sent_at, "CFG-VALSET"),
        };
        self.end(state)
    }
}

/// True for a VALGET answer with keys of the CFG-MSGOUT group only, so that
/// an answer to another poll, such as a full configuration read, does not
/// count.
fn is_msgout_answer(answer: &CfgValGet) -> bool {
    answer.layer == Layer::Ram as u8
        && !answer.items.is_empty()
        && answer
            .items
            .iter()
            .all(|item| item.key & 0x0FFF_0000 == cfg_keys::MSGOUT_ALL & 0x0FFF_0000)
}

#[derive(Debug)]
pub struct RestoreMessages {
    backup: OutputBackup,
    writer: Writer,
    now: Duration,
}

impl RestoreMessages {
    pub fn new(backup: OutputBackup) -> Self {
        Self {
            backup,
            writer: Writer::default(),
            now: Duration::ZERO,
        }
    }
}

impl LinkTask for RestoreMessages {
    fn name(&self) -> &'static str {
        "Restore output messages"
    }

    fn start(&mut self, io: &mut dyn LinkIo) -> TaskState {
        let changed = match self.backup.get() {
            Some(saved) if !saved.changed.is_empty() => saved.changed,
            _ => {
                self.backup.lock().saved = None;
                return TaskState::Done;
            }
        };
        self.writer = Writer::new(&changed);
        self.writer.send_next(self.now, io)
    }

    fn on_frame(&mut self, cx: &FrameCx, io: &mut dyn LinkIo) -> TaskState {
        match self.writer.on_frame(cx.msg, self.now, io) {
            TaskState::Done => {
                self.backup.lock().saved = None;
                match self.writer.refused.len() {
                    0 => TaskState::Done,
                    refused => TaskState::Failed(format!(
                        "The receiver refused to restore {refused} output rates. A power cycle \
                         restores them."
                    )),
                }
            }
            TaskState::Failed(why) => {
                TaskState::Failed(format!("{why} A power cycle also restores them."))
            }
            TaskState::Running => TaskState::Running,
        }
    }

    fn on_tick(&mut self, since_start: Duration, _io: &mut dyn LinkIo) -> TaskState {
        self.now = since_start;
        timed_out(since_start, self.writer.sent_at, "CFG-VALSET")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_usb_to_uart_adapter_is_uart1_whatever_its_name() {
        // Windows gives no hint in the name: the vendor ID decides.
        assert_eq!(serial_port("COM7", Some(PortKind::UsbSerial)), Port::Uart1);
        assert_eq!(serial_port("COM5", Some(PortKind::UbloxUsb)), Port::Usb);
        assert_eq!(serial_port("COM1", Some(PortKind::Other)), Port::Uart1);
        // The list knows better than the name.
        assert_eq!(
            serial_port("/dev/cu.usbmodem1", Some(PortKind::UsbSerial)),
            Port::Uart1
        );
        // Not in the list: the name decides.
        assert_eq!(serial_port("/dev/ttyUSB0", None), Port::Uart1);
        assert_eq!(serial_port("/dev/ttyACM0", None), Port::Usb);
    }
}
