//! Moments the replay timeline marks: the fix comes or goes, a jamming or
//! spoofing alert starts, changes, or ends, and the receiver restarts and
//! gets its first fix after the restart. Owner: the replay slice.
//!
//! A restart shows in NAV-STATUS: its `msss`, the time since the receiver
//! started, is less than the time that went by since an earlier NAV-STATUS
//! or since the stream started. The first NAV-STATUS after it with a time
//! to first fix gives that time.
//!
//! [`EventDetector`] finds the events in a stream of frames. The store uses
//! it for the frames seen so far, and the replay index uses it for the whole
//! file, so the timeline can mark events that did not play yet.

use std::sync::Arc;

use super::FrameCx;
use super::security::{Level, SecurityStore};
use crate::msg::Message;
use crate::ring::Ring;
use crate::time::StreamTime;

pub const EVENT_HISTORY: usize = 2000;

/// How far `msss` may fall behind the stream clock without a restart: the
/// two clocks drift, and the frames arrive late by different times.
const RESTART_SLACK_MS: i64 = 3_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventKind {
    FixGained,
    FixLost,
    /// The receiver restarted. The start type, when the session timeline
    /// of the recording names it.
    Restart(Option<StartType>),
    /// The first fix after a restart, with the time to first fix in ms
    /// that the receiver measured from its start.
    FirstFix(u32),
    /// The jamming level changed to or from an alert. The new level.
    Jamming(Level),
    /// The spoofing level changed to or from an alert. The new level.
    Spoofing(Level),
}

impl EventKind {
    pub fn label(self) -> String {
        match self {
            Self::FixGained => "Fix".to_owned(),
            Self::FixLost => "Fix lost".to_owned(),
            Self::Restart(Some(start)) => start.label().to_owned(),
            Self::Restart(None) => "Restart".to_owned(),
            Self::FirstFix(ttff_ms) => {
                format!("First fix in {:.1} s", f64::from(ttff_ms) / 1000.0)
            }
            Self::Jamming(level) if level.is_alert() => {
                format!("Jamming {}", level.label().to_lowercase())
            }
            Self::Jamming(_) => "Jamming ended".to_owned(),
            Self::Spoofing(level) if level.is_alert() => {
                format!("Spoofing {}", level.label().to_lowercase())
            }
            Self::Spoofing(_) => "Spoofing ended".to_owned(),
        }
    }
}

/// What a restart cleared, as the session timeline names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartType {
    Cold,
    Warm,
    Hot,
}

impl StartType {
    /// The start type of a `start` field in the session timeline, such as
    /// "cold".
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "cold" => Some(Self::Cold),
            "warm" => Some(Self::Warm),
            "hot" => Some(Self::Hot),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Cold => "Cold start",
            Self::Warm => "Warm start",
            Self::Hot => "Hot start",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    pub time: StreamTime,
    pub kind: EventKind,
}

/// Finds events in frames, in stream order.
#[derive(Clone, Debug, Default)]
pub struct EventDetector {
    had_fix: bool,
    /// When the receiver had run at least this many ms: the newest
    /// NAV-STATUS, or the first frame of the stream with 0 ms.
    uptime: Option<(StreamTime, i64)>,
    /// A restart waits for its first fix.
    restarted: bool,
    /// The jamming and spoofing levels, computed as the security panel
    /// computes them. Shared, so that a copy of the state is cheap.
    threats: Arc<SecurityStore>,
}

impl EventDetector {
    /// Calls `on_event` for each event that this frame starts.
    pub fn apply(&mut self, cx: &FrameCx, mut on_event: impl FnMut(EventKind)) {
        self.uptime.get_or_insert((cx.time, 0));
        match cx.msg {
            Message::NavPvt(pvt) => {
                if pvt.gnss_fix_ok != self.had_fix {
                    self.had_fix = pvt.gnss_fix_ok;
                    on_event(if pvt.gnss_fix_ok {
                        EventKind::FixGained
                    } else {
                        EventKind::FixLost
                    });
                }
            }
            Message::SecSig(_)
            | Message::SecSigLog(_)
            | Message::NavStatus(_)
            | Message::MonRf(_) => {
                if let Message::NavStatus(status) = cx.msg {
                    let msss = i64::from(status.msss_ms);
                    // A stream without a time index has no clock, so only
                    // an msss that counts back shows a restart there.
                    let restarted = self.uptime.is_some_and(|(at, before)| {
                        let elapsed = cx.time.millis() - at.millis();
                        msss < before || (elapsed > 0 && msss + RESTART_SLACK_MS < before + elapsed)
                    });
                    if restarted {
                        self.restarted = true;
                        on_event(EventKind::Restart(None));
                    }
                    self.uptime = Some((cx.time, msss));
                    if self.restarted && status.ttff_ms > 0 {
                        self.restarted = false;
                        on_event(EventKind::FirstFix(status.ttff_ms));
                    }
                }
                let threats = Arc::make_mut(&mut self.threats);
                let before = (threats.jamming, threats.spoofing);
                threats.apply(cx);
                // A change between two quiet levels, such as "No data" to
                // "Not detected" at the first message, is not worth a mark.
                let marks =
                    |old: Level, new: Level| old != new && (old.is_alert() || new.is_alert());
                if marks(before.0, threats.jamming) {
                    on_event(EventKind::Jamming(threats.jamming));
                }
                if marks(before.1, threats.spoofing) {
                    on_event(EventKind::Spoofing(threats.spoofing));
                }
            }
            _ => {}
        }
    }
}

#[derive(Clone, Debug)]
pub struct EventStore {
    pub events: Ring<Event>,
    detector: EventDetector,
}

impl Default for EventStore {
    fn default() -> Self {
        Self {
            events: Ring::new(EVENT_HISTORY),
            detector: EventDetector::default(),
        }
    }
}

impl EventStore {
    pub fn apply(&mut self, cx: &FrameCx) {
        let events = &mut self.events;
        self.detector.apply(cx, |kind| {
            events.push(Event {
                time: cx.time,
                kind,
            })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{Frame, Protocol};
    use crate::msg::{NavStatus, SecSig};

    fn apply(store: &mut EventStore, ms: i64, msg: Message) {
        let frame = Frame {
            protocol: Protocol::Nmea,
            offset: 0,
            bytes: Vec::new().into(),
        };
        store.apply(&FrameCx {
            time: StreamTime(ms),
            frame: &frame,
            msg: &msg,
        });
    }

    /// SEC-SIG version 2 with both detectors on.
    fn sec_sig(jam_state: u8, spoof_state: u8) -> Message {
        let flags = 0b1001 | jam_state << 1 | spoof_state << 4;
        Message::SecSig(SecSig::decode(&[2, flags, 0, 0]).unwrap())
    }

    fn nav_status(spoof_det: u8) -> Message {
        let mut p = [0u8; 16];
        p[7] = spoof_det << 3;
        // A receiver that runs for an hour, so no restart.
        p[12..16].copy_from_slice(&3_600_000u32.to_le_bytes());
        Message::NavStatus(NavStatus::decode(&p).unwrap())
    }

    fn uptime(ttff_ms: u32, msss_ms: u32) -> Message {
        let mut p = [0u8; 16];
        p[8..12].copy_from_slice(&ttff_ms.to_le_bytes());
        p[12..16].copy_from_slice(&msss_ms.to_le_bytes());
        Message::NavStatus(NavStatus::decode(&p).unwrap())
    }

    #[test]
    fn marks_a_restart_where_msss_counts_from_0_again_and_the_first_fix_after_it() {
        let mut store = EventStore::default();
        // A receiver that ran for an hour, with its old time to first fix.
        apply(&mut store, 1_000, uptime(28_000, 3_600_000));
        apply(&mut store, 2_000, uptime(28_000, 3_601_000));
        // The restart: msss starts again, no fix yet.
        apply(&mut store, 9_000, uptime(0, 4_000));
        apply(&mut store, 10_000, uptime(0, 5_000));
        apply(&mut store, 23_000, uptime(17_312, 18_000));
        apply(&mut store, 24_000, uptime(17_312, 19_000));
        // A second restart whose first NAV-STATUS already has the fix.
        apply(&mut store, 30_000, uptime(1_786, 2_100));
        // A third restart 12 s later, with no NAV-STATUS in between: msss
        // does not count back, but it is 12 s behind the clock.
        apply(&mut store, 42_000, uptime(0, 2_500));
        // Without a restart, msss keeps up with the clock, 1 s late or not.
        apply(&mut store, 52_000, uptime(0, 11_600));

        let events: Vec<_> = store
            .events
            .iter()
            .map(|e| (e.time.millis(), e.kind))
            .collect();
        assert_eq!(
            events,
            vec![
                (9_000, EventKind::Restart(None)),
                (23_000, EventKind::FirstFix(17_312)),
                (30_000, EventKind::Restart(None)),
                (30_000, EventKind::FirstFix(1_786)),
                (42_000, EventKind::Restart(None)),
            ]
        );
        assert_eq!(events[1].1.label(), "First fix in 17.3 s");

        // A recording that starts before the receiver restarts, with no
        // NAV-STATUS before the restart: msss is less than the time since
        // the first frame.
        let mut store = EventStore::default();
        apply(&mut store, 1_000, sec_sig(1, 1));
        apply(&mut store, 20_000, uptime(0, 4_000));
        let first: Vec<_> = store.events.iter().map(|e| e.kind).collect();
        assert_eq!(first, [EventKind::Restart(None)]);
        // A receiver that ran before the recording started is no restart.
        let mut store = EventStore::default();
        apply(&mut store, 1_000, sec_sig(1, 1));
        apply(&mut store, 20_000, uptime(28_000, 3_600_000));
        assert_eq!(store.events.len(), 0);
    }

    #[test]
    fn marks_the_start_change_and_end_of_alerts_but_not_quiet_changes() {
        let mut store = EventStore::default();
        // No data to "not detected": no mark.
        apply(&mut store, 1_000, sec_sig(1, 1));
        apply(&mut store, 2_000, sec_sig(2, 1)); // jamming indicated
        apply(&mut store, 3_000, sec_sig(2, 2)); // spoofing indicated
        apply(&mut store, 4_000, sec_sig(2, 3)); // spoofing affirmed
        apply(&mut store, 5_000, nav_status(2)); // the worse level stays
        // Jamming ends; NAV-STATUS still indicates spoofing.
        apply(&mut store, 6_000, sec_sig(1, 1));
        apply(&mut store, 7_000, nav_status(1)); // spoofing ends
        apply(&mut store, 8_000, sec_sig(0, 0)); // unknown: still quiet

        let events: Vec<_> = store
            .events
            .iter()
            .map(|e| (e.time.millis(), e.kind))
            .collect();
        assert_eq!(
            events,
            vec![
                (2_000, EventKind::Jamming(Level::Warning)),
                (3_000, EventKind::Spoofing(Level::Warning)),
                (4_000, EventKind::Spoofing(Level::Critical)),
                (6_000, EventKind::Jamming(Level::Clear)),
                (6_000, EventKind::Spoofing(Level::Warning)),
                (7_000, EventKind::Spoofing(Level::Clear)),
            ]
        );
        assert_eq!(events[2].1.label(), "Spoofing critical");
        assert_eq!(events[3].1.label(), "Jamming ended");
    }
}
