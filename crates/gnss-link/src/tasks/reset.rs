//! Restarts the receiver: a hot, warm, or cold start, as in u-center.
//!
//! Owner: the reset slice.
//!
//! The task sends UBX-CFG-RST with the reset type "hardware reset
//! (watchdog) immediately", which works as a power cycle. A ZED-F9P with
//! HPG 1.51 on USB stops for good after the other type, "controlled software
//! reset (GNSS only)": it says "Stopping GNSS" and then sends nothing and
//! answers no poll until a hardware reset.
//!
//! After a hardware reset the USB port of the receiver enumerates again, so
//! the link drops and the receiver thread opens it again. The receiver
//! loads its configuration from flash and battery-backed RAM, so changes in
//! the RAM layer are gone.
//!
//! The receiver does not answer CFG-RST, so the task polls NAV-STATUS until
//! its `msss` (the time since the receiver started) starts again from 0.
//! Then the receiver has restarted and acquires the satellites again.

use std::time::{Duration, Instant};

use gnss_core::msg::Message;
use gnss_core::state::FrameCx;
use gnss_core::ubx::{self, MessageKey};

use crate::task::{LinkIo, LinkTask, TaskState};

const CFG_RST: MessageKey = MessageKey::new(0x06, 0x04);

/// CFG-RST `resetMode`: hardware reset (watchdog) immediately.
const HARDWARE_RESET: u8 = 0x00;

const POLL_INTERVAL: Duration = Duration::from_millis(250);

/// The receiver starts in about 1 s. The link opens again about 5 s after
/// the reset: its USB port must settle first (see `receiver.rs`).
const RESTART_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetKind {
    /// Keeps all navigation data, as after a short power cut.
    Hot,
    /// Clears the ephemeris and keeps the almanac, the position, and the
    /// time.
    Warm,
    /// Clears all navigation data: ephemeris, almanac, health, ionosphere
    /// model, position, clock drift, oscillator, UTC, RTC, and AssistNow
    /// Autonomous data. The receiver starts as if new.
    Cold,
}

impl ResetKind {
    pub const ALL: [Self; 3] = [Self::Cold, Self::Warm, Self::Hot];

    /// The name of the reset and of its task, such as "Cold start".
    pub fn label(self) -> &'static str {
        match self {
            Self::Hot => "Hot start",
            Self::Warm => "Warm start",
            Self::Cold => "Cold start",
        }
    }

    /// The name in the session timeline, such as "cold".
    pub fn key(self) -> &'static str {
        match self {
            Self::Hot => "hot",
            Self::Warm => "warm",
            Self::Cold => "cold",
        }
    }

    /// The reset whose key is `key`.
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.key() == key)
    }

    /// The reset whose task has this name.
    pub fn of_task(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.label() == name)
    }

    /// CFG-RST `navBbrMask`: the battery-backed data to clear.
    fn clear_mask(self) -> u16 {
        match self {
            Self::Hot => 0x0000,
            Self::Warm => 0x0001,
            Self::Cold => 0xFFFF,
        }
    }

    /// The CFG-RST frame of this reset.
    pub fn frame(self) -> Vec<u8> {
        let mask = self.clear_mask().to_le_bytes();
        ubx::encode(CFG_RST, &[mask[0], mask[1], HARDWARE_RESET, 0])
    }
}

/// Sends one reset and waits until the receiver has restarted.
#[derive(Debug)]
pub struct Reset {
    kind: ResetKind,
    sent: Instant,
    next_poll: Duration,
}

impl Reset {
    pub fn new(kind: ResetKind) -> Self {
        Self {
            kind,
            sent: Instant::now(),
            next_poll: POLL_INTERVAL,
        }
    }
}

impl LinkTask for Reset {
    fn name(&self) -> &'static str {
        self.kind.label()
    }

    fn start(&mut self, io: &mut dyn LinkIo) -> TaskState {
        self.sent = Instant::now();
        match io.send(&self.kind.frame()) {
            Ok(()) => TaskState::Running,
            Err(error) => TaskState::Failed(error.to_string()),
        }
    }

    fn on_frame(&mut self, cx: &FrameCx, _io: &mut dyn LinkIo) -> TaskState {
        match cx.msg {
            // The receiver started after the reset was sent. A NAV-STATUS
            // from before the reset has a larger msss.
            Message::NavStatus(status)
                if u128::from(status.msss_ms) <= self.sent.elapsed().as_millis() =>
            {
                TaskState::Done
            }
            _ => TaskState::Running,
        }
    }

    fn on_tick(&mut self, since_start: Duration, io: &mut dyn LinkIo) -> TaskState {
        if since_start > RESTART_TIMEOUT {
            return TaskState::Failed(
                "The receiver did not restart: NAV-STATUS did not count from 0 again.".to_owned(),
            );
        }
        if since_start >= self.next_poll {
            self.next_poll = since_start + POLL_INTERVAL;
            // A poll that the restart swallows, or that has no link while
            // the port enumerates again, is sent again at the next interval.
            let _ = io.send(&ubx::encode(MessageKey::NAV_STATUS, &[]));
        }
        TaskState::Running
    }
}
