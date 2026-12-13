//! One receiver, as the UI sees it.
//!
//! This is the only place where data crosses from a receiver thread to the
//! UI. The thread puts its newest [`Snapshot`] into a slot and sends a wake
//! signal. The signal channel holds one item, so many snapshots between two
//! frames become one wake. The UI then takes the newest snapshot and calls
//! `cx.notify()` once. The views that observe this entity draw again.

use std::sync::Arc;

use gnss_core::state::ReceiverState;
use gnss_link::{
    Command, LinkStatus, ReceiverConfig, ReceiverHandle, Snapshot, SnapshotReader, SourceSpec,
};
use gpui_kit::*;

pub struct Receiver {
    label: SharedString,
    handle: ReceiverHandle,
    snapshot: Arc<Snapshot>,
    _pump: Task<()>,
}

impl Receiver {
    pub fn new(config: ReceiverConfig, cx: &mut Context<Self>) -> Self {
        let label = config.source.label().into();
        let (wake, woken) = async_channel::bounded::<()>(1);
        let handle = ReceiverHandle::spawn(config, move || {
            // A full channel means the UI already knows there is news.
            let _ = wake.try_send(());
        });
        let pump = cx.spawn(async move |this, cx| {
            while woken.recv().await.is_ok() {
                if this.update(cx, |this, cx| this.take_newest(cx)).is_err() {
                    break;
                }
            }
        });
        Self {
            label,
            snapshot: handle.snapshot(),
            handle,
            _pump: pump,
        }
    }

    fn take_newest(&mut self, cx: &mut Context<Self>) {
        let newest = self.handle.snapshot();
        if newest.seq != self.snapshot.seq {
            self.snapshot = newest;
            cx.notify();
        }
    }

    /// The name of the tab, such as "usbmodem11301" or "rx2.ubx".
    pub fn label(&self) -> SharedString {
        self.label.clone()
    }

    pub fn source(&self) -> &SourceSpec {
        self.handle.source()
    }

    /// The newest snapshot. A view clones the `Arc` and reads from it while
    /// it builds its elements.
    pub fn snapshot(&self) -> &Arc<Snapshot> {
        &self.snapshot
    }

    /// A reader of the newest snapshot for a thread that is not the UI.
    pub fn reader(&self) -> SnapshotReader {
        self.handle.reader()
    }

    pub fn state(&self) -> &ReceiverState {
        &self.snapshot.state
    }

    pub fn link(&self) -> &LinkStatus {
        &self.snapshot.link
    }

    pub fn send(&self, command: Command) {
        self.handle.send(command);
    }
}
