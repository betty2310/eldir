//! Moves bytes between a receiver and the rest of the app.
//!
//! One thread for each receiver runs the same steps for every source:
//!
//! ```text
//! source (serial, TCP, or file replay)
//!   -> recorder   raw bytes go to disk before anything reads them
//!   -> framer     gnss_core::frame::FrameReader
//!   -> decoder    gnss_core::msg::decode
//!   -> state      gnss_core::state::ReceiverState
//!   -> snapshot   a copy of the state for the UI, at most 20 times per second
//! ```
//!
//! [`ReceiverHandle::spawn`] starts the thread. The UI reads the newest
//! [`Snapshot`] and sends [`Command`]s. This crate has no UI code, so the
//! whole pipeline runs in tests without a window.

pub mod receiver;
pub mod recorder;
pub mod roster;
pub mod session;
pub mod source;
pub mod task;
pub mod tasks;
pub mod timeline;

pub use receiver::{
    Command, LinkState, LinkStatus, ReceiverConfig, ReceiverHandle, RecordingStatus, Snapshot,
    SnapshotReader,
};
pub use roster::{Roster, RosterEntry};
pub use source::{ReplayCommand, ReplayStatus, SourceSpec};
