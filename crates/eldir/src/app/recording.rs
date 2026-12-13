//! Recording all live receivers into one session. Owner: the recorder slice.
//!
//! One Record button in the shell's top bar covers all receivers. It
//! dispatches [`ToggleRecording`], and the shell handles the actions with
//! these functions:
//!
//! ```ignore
//! .on_action(cx.listener(|this, _: &ToggleRecording, _, cx| {
//!     this.notice = recording::toggle(&this.receivers(cx), &this.record_root, cx);
//!     cx.notify();
//! }))
//! ```
//!
//! A session is a new folder below the recording root with one `.ubx` file
//! for each live receiver, named by its number and its port. A file replay
//! is not recorded again.

// The shell calls `is_recording` and `stop`. It starts each recording
// through `ReceiverSetup::all_messages_on_then_record`, so that the file
// header has the configuration, and does not call `start` or `toggle`.
#![allow(dead_code)]

use std::path::Path;

use gnss_link::Command;
use gnss_link::session::Session;
use gpui_kit::*;

use super::receiver::Receiver;

actions!(recording, [StartRecording, StopRecording, ToggleRecording]);

/// True while any receiver records.
pub fn is_recording(receivers: &[Entity<Receiver>], cx: &App) -> bool {
    receivers
        .iter()
        .any(|receiver| receiver.read(cx).link().recording.is_some())
}

/// Starts one session in a new folder below `root` for all live receivers.
/// The file of each receiver starts with its MON-VER and configuration.
/// Fails when no receiver is live.
pub fn start(
    receivers: &[Entity<Receiver>],
    root: &Path,
    cx: &App,
) -> Result<Session, SharedString> {
    let session = Session::new(root, gnss_link::source::now());
    let mut live = 0;
    for (ix, receiver) in receivers.iter().enumerate() {
        let receiver = receiver.read(cx);
        if receiver.source().is_live() {
            live += 1;
            let path = session.file_for(ix + 1, &receiver.label());
            receiver.send(Command::StartRecording(path));
        }
    }
    if live == 0 {
        return Err("No live receiver to record.".into());
    }
    Ok(session)
}

/// Stops the recording of all receivers. Each receiver puts its last bytes
/// on the disk before it closes its file.
pub fn stop(receivers: &[Entity<Receiver>], cx: &App) {
    for receiver in receivers {
        receiver.read(cx).send(Command::StopRecording);
    }
}

/// Stops a running recording, or starts a new session. Returns a notice for
/// the top bar, such as the session folder.
pub fn toggle(receivers: &[Entity<Receiver>], root: &Path, cx: &App) -> Option<SharedString> {
    if is_recording(receivers, cx) {
        stop(receivers, cx);
        return None;
    }
    Some(match start(receivers, root, cx) {
        Ok(session) => format!("Recording to {}", session.dir.display()).into(),
        Err(notice) => notice,
    })
}
