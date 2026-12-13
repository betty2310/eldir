//! The receivers that are open now, for a reader on another thread.
//!
//! Owner: the agent slice.
//!
//! The UI owns the receivers and puts the list here when one opens or
//! closes. A thread that answers an agent reads the list and the newest
//! snapshot of each receiver. It never waits for the UI, and the UI and the
//! receiver threads do no work for it.

use std::sync::{Arc, Mutex, PoisonError};

use crate::receiver::SnapshotReader;
use crate::source::SourceSpec;

/// One open receiver.
#[derive(Clone, Debug)]
pub struct RosterEntry {
    /// The name of its row in the sidebar, such as "usbmodem11301".
    pub label: String,
    pub source: SourceSpec,
    pub reader: SnapshotReader,
}

/// The open receivers in the order of the sidebar. A copy shares the list.
#[derive(Clone, Debug, Default)]
pub struct Roster(Arc<Mutex<Arc<[RosterEntry]>>>);

impl Roster {
    /// Replaces the list.
    pub fn set(&self, entries: Vec<RosterEntry>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = entries.into();
    }

    /// The list now. This only copies a pointer.
    pub fn entries(&self) -> Arc<[RosterEntry]> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}
