//! The timeline of a recording session: what the user did and what
//! followed. Owner: the recorder slice.
//!
//! A session folder holds `timeline.jsonl` next to the `.ubx` files: one
//! JSON object on each line, in time order. The first line names the
//! format. Each other line is one event of one receiver, with `rx` (the
//! number in its file name) and `offset`, the length of its `.ubx` file
//! when the event occurred. A script can cut a `.ubx` file into runs at the
//! `reset` offsets, without the time index.
//!
//! ```text
//! {"time":"2026-12-13T07:02:10.412Z","event":"session","format":1}
//! {"time":"2026-12-13T07:02:10.412Z","rx":1,"offset":0,"event":"record_start","file":"rx1_usbmodem11301.ubx","model":"ZED-F9P"}
//! {"time":"2026-12-13T07:02:41.208Z","rx":1,"offset":631904,"event":"reset","start":"cold"}
//! {"time":"2026-12-13T07:02:59.731Z","rx":1,"offset":812455,"event":"first_fix","start":"cold","ttff_ms":17312}
//! {"time":"2026-12-13T07:02:59.731Z","rx":1,"offset":812455,"event":"start_check","start":"cold","fresh":true,"eph_sats":0,"alm_sats":0,"leap_known":false}
//! ```
//!
//! The start check is the proof that the receiver kept no navigation data:
//! no satellite with ephemeris or almanac in the first NAV-SAT after the
//! restart, unknown leap seconds in the first RXM-RAWX, and no first fix
//! before 10 s. A value is left out when its message did not come in time.
//!
//! The receiver thread writes the lines of its receiver through its
//! [`Recorder`], so the offset is exact: all bytes before it arrived before
//! the event. Each line is one write to a file opened to append, so the
//! lines of several receiver threads do not mix.

use std::fs::{File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gnss_core::msg::{Message, SatInfo};
use gnss_core::state::FrameCx;
use gnss_core::state::events::{EventKind, StartType};
use gnss_core::time::StreamTime;

use crate::recorder::Recorder;
use crate::session;
use crate::task::{TaskReport, TaskState};
use crate::tasks::reset::ResetKind;

pub const FILE_NAME: &str = "timeline.jsonl";

/// The version of the line format, in the first line.
pub const FORMAT: u32 = 1;

/// The names of the message setup tasks, as `tasks::msgout` names them.
const MESSAGES_ON_TASK: &str = "Turn on all messages";
const MESSAGES_RESTORED_TASK: &str = "Restore output messages";

/// A link that drops this soon after a reset drops because of the reset.
/// It is the time the reset task waits for the restart.
const RESET_DROPS_LINK: Duration = Duration::from_secs(15);

/// The start check reads NAV-SAT and RXM-RAWX only this soon after the
/// restart. Most satellites send their ephemeris over 18 to 30 s, so in
/// this time what the receiver knows is what the reset kept.
const CHECK_WINDOW_MS: u32 = 15_000;

/// A first fix sooner than this used kept ephemeris. The ZED-F9P data sheet
/// gives about 2 s for a hot start and about 25 s for a cold start.
const FRESH_TTFF_MIN: Duration = Duration::from_secs(10);

/// One event of one receiver, as a line of the timeline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    RecordStart {
        model: Option<String>,
    },
    /// The app sent CFG-RST.
    Reset(ResetKind),
    /// The first NAV-STATUS with a time to first fix after that reset.
    FirstFix {
        kind: ResetKind,
        ttff_ms: u32,
    },
    ResetFailed {
        kind: ResetKind,
        why: String,
    },
    /// What the receiver knew just after the restart, and whether it
    /// started without saved navigation data. Follows the first fix.
    StartCheck {
        kind: ResetKind,
        check: StartCheck,
        fresh: bool,
    },
    /// The link dropped, not because of a reset.
    LinkLost {
        why: String,
    },
    LinkBack,
    MessagesOn,
    MessagesRestored,
    RecordStop,
}

impl Note {
    fn event(&self) -> &'static str {
        match self {
            Self::RecordStart { .. } => "record_start",
            Self::Reset(_) => "reset",
            Self::FirstFix { .. } => "first_fix",
            Self::ResetFailed { .. } => "reset_failed",
            Self::StartCheck { .. } => "start_check",
            Self::LinkLost { .. } => "link_lost",
            Self::LinkBack => "link_back",
            Self::MessagesOn => "messages_on",
            Self::MessagesRestored => "messages_restored",
            Self::RecordStop => "record_stop",
        }
    }
}

/// The timeline of the session that a recording is part of.
pub struct TimelineWriter {
    file: File,
    /// The file name of the recording, such as `rx1_usbmodem11301.ubx`.
    recording: String,
    rx: Option<usize>,
}

impl TimelineWriter {
    /// Opens the timeline in the folder of `recording`, when the session
    /// has one. A recording outside a session has no timeline.
    pub fn open(recording: &Path) -> Option<Self> {
        let path = recording.parent()?.join(FILE_NAME);
        let file = OpenOptions::new().append(true).open(path).ok()?;
        Some(Self {
            file,
            recording: recording.file_name()?.to_string_lossy().into_owned(),
            rx: session::receiver_number(recording),
        })
    }

    /// Writes one line. `offset` is the length of the `.ubx` file now.
    pub fn write(&mut self, time: StreamTime, offset: u64, note: &Note) -> io::Result<()> {
        let line = self.line(time, offset, note);
        self.file.write_all(line.as_bytes())
    }

    pub fn sync(&self) -> io::Result<()> {
        self.file.sync_data()
    }

    fn line(&self, time: StreamTime, offset: u64, note: &Note) -> String {
        let mut line = format!(r#"{{"time":{}"#, json(&session::utc_iso(time)));
        if let Some(rx) = self.rx {
            line += &format!(r#","rx":{rx}"#);
        }
        line += &format!(r#","offset":{offset},"event":"{}""#, note.event());
        match note {
            Note::RecordStart { model } => {
                line += &format!(r#","file":{}"#, json(&self.recording));
                if let Some(model) = model {
                    line += &format!(r#","model":{}"#, json(model));
                }
            }
            Note::Reset(kind) => line += &format!(r#","start":"{}""#, kind.key()),
            Note::FirstFix { kind, ttff_ms } => {
                line += &format!(r#","start":"{}","ttff_ms":{ttff_ms}"#, kind.key());
            }
            Note::ResetFailed { kind, why } => {
                line += &format!(r#","start":"{}","why":{}"#, kind.key(), json(why));
            }
            Note::StartCheck { kind, check, fresh } => {
                line += &format!(r#","start":"{}","fresh":{fresh}"#, kind.key());
                if let Some(count) = check.sats_with_ephemeris {
                    line += &format!(r#","eph_sats":{count}"#);
                }
                if let Some(count) = check.sats_with_almanac {
                    line += &format!(r#","alm_sats":{count}"#);
                }
                if let Some(known) = check.leap_seconds_known {
                    line += &format!(r#","leap_known":{known}"#);
                }
            }
            Note::LinkLost { why } => line += &format!(r#","why":{}"#, json(why)),
            Note::LinkBack | Note::MessagesOn | Note::MessagesRestored | Note::RecordStop => {}
        }
        line + "}\n"
    }
}

/// Creates the timeline of a new session in `dir`, with its first line.
/// Fails when the file exists.
pub fn create(dir: &Path, start: StreamTime) -> io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(FILE_NAME);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    let line = format!(
        r#"{{"time":{},"event":"session","format":{FORMAT}}}"#,
        json(&session::utc_iso(start))
    );
    file.write_all(format!("{line}\n").as_bytes())?;
    file.sync_data()?;
    Ok(path)
}

/// The restarts and first fixes of `recording` in the timeline of its
/// session folder, at their offsets in the file, for a replay. Empty when
/// the folder has no timeline or the timeline does not name the file. A
/// reset that did not restart the receiver is left out. A last line that a
/// crash cut is ignored.
pub fn read_runs(recording: &Path) -> Vec<(u64, EventKind)> {
    let (Some(dir), Some(name)) = (recording.parent(), recording.file_name()) else {
        return Vec::new();
    };
    let Ok(text) = std::fs::read_to_string(dir.join(FILE_NAME)) else {
        return Vec::new();
    };
    let lines: Vec<serde_json::Value> = text
        .split_inclusive('\n')
        .filter(|line| line.ends_with('\n'))
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let name = name.to_string_lossy();
    let Some(rx) = lines.iter().find_map(|line| {
        (line["event"] == "record_start" && line["file"] == *name).then(|| line["rx"].as_u64())?
    }) else {
        return Vec::new();
    };
    let mut events = Vec::new();
    for line in lines.iter().filter(|line| line["rx"].as_u64() == Some(rx)) {
        let Some(offset) = line["offset"].as_u64() else {
            continue;
        };
        let start = line["start"].as_str().and_then(StartType::from_key);
        match line["event"].as_str() {
            Some("reset") => events.push((offset, EventKind::Restart(start))),
            Some("reset_failed") => {
                let last = events
                    .iter()
                    .rposition(|(_, kind)| matches!(kind, EventKind::Restart(_)));
                if let Some(last) = last {
                    events.remove(last);
                }
            }
            Some("first_fix") => {
                if let Some(ttff) = line["ttff_ms"]
                    .as_u64()
                    .and_then(|ms| u32::try_from(ms).ok())
                {
                    events.push((offset, EventKind::FirstFix(ttff)));
                }
            }
            _ => {}
        }
    }
    events
}

/// A JSON string.
fn json(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if u32::from(c) < 0x20 => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// One restart of a receiver and what followed, as a row of the Runs view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    /// None for a restart that the app did not send, or one in a recording
    /// without a timeline.
    pub kind: Option<ResetKind>,
    /// When the app sent the reset, or when the receiver restarted.
    pub at: StreamTime,
    pub outcome: Outcome,
    /// A recording ran when the app sent the reset.
    pub recorded: bool,
    pub check: StartCheck,
}

impl Run {
    /// Whether the receiver started without saved navigation data, as a
    /// cold start must. None until the receiver gives enough proof.
    pub fn freshness(&self) -> Option<Freshness> {
        let check = &self.check;
        let not_fresh = |why: String| Some(Freshness::NotFresh(why));
        let satellites = |count: usize| {
            if count == 1 {
                "satellite"
            } else {
                "satellites"
            }
        };
        if let Some(count) = check.sats_with_ephemeris.filter(|&count| count > 0) {
            return not_fresh(format!("{count} {} had ephemeris", satellites(count)));
        }
        if let Some(count) = check.sats_with_almanac.filter(|&count| count > 0) {
            return not_fresh(format!("{count} {} had almanac", satellites(count)));
        }
        if check.leap_seconds_known == Some(true) {
            return not_fresh("Leap seconds were known".to_owned());
        }
        match self.outcome {
            Outcome::FirstFix(ttff) if ttff < FRESH_TTFF_MIN => {
                not_fresh(format!("First fix in {:.1} s", ttff.as_secs_f64()))
            }
            Outcome::FirstFix(_) => Some(Freshness::Fresh),
            _ => None,
        }
    }
}

/// What the receiver knew in its first seconds after a restart. Each value
/// is None until the receiver sent the message in time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StartCheck {
    /// The satellites with ephemeris in the first NAV-SAT.
    pub sats_with_ephemeris: Option<usize>,
    /// The satellites with almanac in the first NAV-SAT.
    pub sats_with_almanac: Option<usize>,
    /// The first RXM-RAWX says that the receiver knew the leap seconds. A
    /// cold start clears them with the UTC parameters.
    pub leap_seconds_known: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Freshness {
    Fresh,
    /// Why the receiver kept data, such as "12 satellites had ephemeris".
    NotFresh(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// No fix yet.
    Acquiring,
    /// The time to first fix, as the receiver measured it from its start.
    FirstFix(Duration),
    /// The next reset came before a fix.
    NoFix,
    Failed(String),
}

/// Follows the restarts of one receiver on its thread: it keeps the runs
/// for the UI and writes the timeline lines through the recorder.
#[derive(Debug, Default)]
pub(crate) struct RunTracker {
    /// Shared, because the state is copied 20 times per second.
    pub runs: Arc<Vec<Run>>,
    /// The newest task run in the reports so far.
    seen: u64,
    /// The newest reset: its task run and when the app sent it.
    last_reset: Option<(u64, Instant)>,
    /// The newest run waits for its first fix.
    awaiting_fix: bool,
    /// The time since the restart in the newest NAV-STATUS after the newest
    /// reset. None until the receiver restarted.
    since_restart_ms: Option<u32>,
    /// A `link_lost` line waits for its `link_back` line.
    lost_logged: bool,
}

impl RunTracker {
    /// Notes the tasks that started or ended since the last call. Call it
    /// after each step that can start or end a task, so that the offset of
    /// a reset is the length of the file when the CFG-RST went out.
    pub fn on_tasks(&mut self, reports: &[TaskReport], recorder: Option<&mut Recorder>) {
        let mut notes = Vec::new();
        let mut started: Vec<&TaskReport> = reports.iter().filter(|r| r.run > self.seen).collect();
        started.sort_by_key(|report| report.run);
        for report in started {
            self.seen = report.run;
            if let Some(kind) = ResetKind::of_task(report.name) {
                self.end_waiting_run(Outcome::NoFix);
                self.last_reset = Some((report.run, Instant::now()));
                self.awaiting_fix = true;
                self.since_restart_ms = None;
                Arc::make_mut(&mut self.runs).push(Run {
                    kind: Some(kind),
                    at: crate::source::now(),
                    outcome: Outcome::Acquiring,
                    recorded: recorder.is_some(),
                    check: StartCheck::default(),
                });
                notes.push(Note::Reset(kind));
            } else if report.name == MESSAGES_ON_TASK {
                notes.push(Note::MessagesOn);
            } else if report.name == MESSAGES_RESTORED_TASK {
                notes.push(Note::MessagesRestored);
            }
        }
        let failed = self.last_reset.and_then(|(run, _)| {
            let report = reports.iter().find(|report| report.run == run)?;
            match &report.state {
                TaskState::Failed(why) => Some(why.clone()),
                _ => None,
            }
        });
        if let Some(why) = failed.filter(|_| self.awaiting_fix)
            && let Some(kind) = self.end_waiting_run(Outcome::Failed(why.clone()))
        {
            notes.push(Note::ResetFailed { kind, why });
        }
        write(recorder, &notes);
    }

    /// Notes what the receiver knew just after a reset, and the first fix:
    /// the first NAV-STATUS with a time to first fix from after the restart.
    pub fn on_frame(&mut self, cx: &FrameCx, recorder: Option<&mut Recorder>) {
        let Some((_, sent)) = self.last_reset.filter(|_| self.awaiting_fix) else {
            return;
        };
        let in_check_window = self
            .since_restart_ms
            .is_some_and(|ms| ms <= CHECK_WINDOW_MS);
        let check = self.runs.last().map(|run| run.check).unwrap_or_default();
        match cx.msg {
            Message::NavStatus(status) => {
                // A NAV-STATUS from before the restart has a larger msss, as
                // in the reset task.
                if u128::from(status.msss_ms) > sent.elapsed().as_millis() {
                    return;
                }
                self.since_restart_ms = Some(status.msss_ms);
                if status.ttff_ms > 0 {
                    self.on_first_fix(status.ttff_ms, recorder);
                }
            }
            Message::NavSat(sky) if in_check_window && check.sats_with_ephemeris.is_none() => {
                let count = |has: fn(&SatInfo) -> bool| {
                    sky.satellites.iter().filter(|&sat| has(sat)).count()
                };
                self.set_check(StartCheck {
                    sats_with_ephemeris: Some(count(|sat| sat.eph_avail)),
                    sats_with_almanac: Some(count(|sat| sat.alm_avail)),
                    ..check
                });
            }
            Message::RxmRawx(raw) if in_check_window && check.leap_seconds_known.is_none() => {
                self.set_check(StartCheck {
                    leap_seconds_known: Some(raw.leap_sec_known),
                    ..check
                });
            }
            _ => {}
        }
    }

    fn on_first_fix(&mut self, ttff_ms: u32, recorder: Option<&mut Recorder>) {
        let ttff = Duration::from_millis(ttff_ms.into());
        let Some(kind) = self.end_waiting_run(Outcome::FirstFix(ttff)) else {
            return;
        };
        let mut notes = vec![Note::FirstFix { kind, ttff_ms }];
        if let Some(run) = self.runs.last() {
            notes.push(Note::StartCheck {
                kind,
                check: run.check,
                fresh: run.freshness() == Some(Freshness::Fresh),
            });
        }
        write(recorder, &notes);
    }

    /// Sets the check of the newest run. The runs are shared with the
    /// snapshots, so call it only for a change.
    fn set_check(&mut self, check: StartCheck) {
        if let Some(run) = Arc::make_mut(&mut self.runs).last_mut() {
            run.check = check;
        }
    }

    /// The link dropped. A drop soon after a reset is part of the restart
    /// and gets no line.
    pub fn on_link_lost(&mut self, why: &str, recorder: Option<&mut Recorder>) {
        let restarting = self
            .last_reset
            .is_some_and(|(_, sent)| sent.elapsed() < RESET_DROPS_LINK);
        if restarting || recorder.is_none() {
            return;
        }
        self.lost_logged = true;
        let note = Note::LinkLost {
            why: why.to_owned(),
        };
        write(recorder, &[note]);
    }

    pub fn on_link_back(&mut self, recorder: Option<&mut Recorder>) {
        if std::mem::take(&mut self.lost_logged) {
            write(recorder, &[Note::LinkBack]);
        }
    }

    /// Ends the run that waits for its first fix, and returns its kind.
    fn end_waiting_run(&mut self, outcome: Outcome) -> Option<ResetKind> {
        if !std::mem::take(&mut self.awaiting_fix) {
            return None;
        }
        let run = Arc::make_mut(&mut self.runs).last_mut()?;
        run.outcome = outcome;
        run.kind
    }
}

fn write(recorder: Option<&mut Recorder>, notes: &[Note]) {
    if let Some(recorder) = recorder {
        for note in notes {
            recorder.note(note);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_each_event_as_one_json_line() {
        let dir = std::env::temp_dir().join(format!("eldir-timeline-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let start = StreamTime(1_797_145_330_412);
        create(&dir, start).unwrap();
        assert!(create(&dir, start).is_err(), "a second create overwrote it");

        let mut writer = TimelineWriter::open(&dir.join("rx2_usbmodem11401.ubx")).unwrap();
        let notes = [
            Note::RecordStart {
                model: Some("ZED-F9K".to_owned()),
            },
            Note::Reset(ResetKind::Cold),
            Note::FirstFix {
                kind: ResetKind::Cold,
                ttff_ms: 24_086,
            },
            Note::StartCheck {
                kind: ResetKind::Cold,
                check: StartCheck {
                    sats_with_ephemeris: Some(0),
                    sats_with_almanac: Some(0),
                    leap_seconds_known: Some(false),
                },
                fresh: true,
            },
            Note::LinkLost {
                why: "Port \"COM3\" is gone\n".to_owned(),
            },
            Note::RecordStop,
        ];
        for (ix, note) in notes.iter().enumerate() {
            writer
                .write(StreamTime(start.0 + ix as i64), ix as u64 * 1000, note)
                .unwrap();
        }
        let text = std::fs::read_to_string(dir.join(FILE_NAME)).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines,
            [
                r#"{"time":"2026-12-13T07:02:10.412Z","event":"session","format":1}"#,
                r#"{"time":"2026-12-13T07:02:10.412Z","rx":2,"offset":0,"event":"record_start","file":"rx2_usbmodem11401.ubx","model":"ZED-F9K"}"#,
                r#"{"time":"2026-12-13T07:02:10.413Z","rx":2,"offset":1000,"event":"reset","start":"cold"}"#,
                r#"{"time":"2026-12-13T07:02:10.414Z","rx":2,"offset":2000,"event":"first_fix","start":"cold","ttff_ms":24086}"#,
                r#"{"time":"2026-12-13T07:02:10.415Z","rx":2,"offset":3000,"event":"start_check","start":"cold","fresh":true,"eph_sats":0,"alm_sats":0,"leap_known":false}"#,
                r#"{"time":"2026-12-13T07:02:10.416Z","rx":2,"offset":4000,"event":"link_lost","why":"Port \"COM3\" is gone\u000a"}"#,
                r#"{"time":"2026-12-13T07:02:10.417Z","rx":2,"offset":5000,"event":"record_stop"}"#,
            ]
        );
        assert!(TimelineWriter::open(&dir.join("elsewhere").join("rx1_a.ubx")).is_none());

        // A replay reads the runs of its file back. A failed reset and the
        // lines of another receiver are left out, and so is a line that a
        // crash cut.
        let mut rx1 = TimelineWriter::open(&dir.join("rx1_usbmodem11301.ubx")).unwrap();
        rx1.write(start, 0, &Note::RecordStart { model: None })
            .unwrap();
        rx1.write(start, 500, &Note::Reset(ResetKind::Warm))
            .unwrap();
        let why = "no restart".to_owned();
        let failed = Note::ResetFailed {
            kind: ResetKind::Warm,
            why,
        };
        rx1.write(start, 900, &failed).unwrap();
        rx1.write(start, 1200, &Note::Reset(ResetKind::Hot))
            .unwrap();
        let fix = Note::FirstFix {
            kind: ResetKind::Hot,
            ttff_ms: 1_786,
        };
        rx1.write(start, 1300, &fix).unwrap();
        let mut file = OpenOptions::new()
            .append(true)
            .open(dir.join(FILE_NAME))
            .unwrap();
        file.write_all(br#"{"time":"2026-12-13T07:02:10.420Z","rx":1,"offset":1400,"event":"res"#)
            .unwrap();
        assert_eq!(
            read_runs(&dir.join("rx1_usbmodem11301.ubx")),
            [
                (1200, EventKind::Restart(Some(StartType::Hot))),
                (1300, EventKind::FirstFix(1_786)),
            ]
        );
        assert_eq!(
            read_runs(&dir.join("rx2_usbmodem11401.ubx")),
            [
                (1000, EventKind::Restart(Some(StartType::Cold))),
                (2000, EventKind::FirstFix(24_086)),
            ]
        );
        assert_eq!(read_runs(&dir.join("rx3_other.ubx")), []);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Feeds one decoded message to the tracker, as the receiver thread
    /// does.
    fn feed(tracker: &mut RunTracker, msg: Message) {
        let frame = gnss_core::frame::Frame {
            protocol: gnss_core::frame::Protocol::Nmea,
            offset: 0,
            bytes: Arc::from([]),
        };
        let cx = FrameCx {
            time: StreamTime(0),
            frame: &frame,
            msg: &msg,
        };
        tracker.on_frame(&cx, None);
    }

    fn reset(tracker: &mut RunTracker, run: u64) {
        let report = TaskReport {
            name: ResetKind::Cold.label(),
            state: TaskState::Running,
            run,
        };
        tracker.on_tasks(&[report], None);
    }

    fn nav_status(msss_ms: u32, ttff_ms: u32) -> Message {
        Message::NavStatus(gnss_core::msg::NavStatus {
            msss_ms,
            ttff_ms,
            ..Default::default()
        })
    }

    /// A NAV-SAT with `eph` satellites that have ephemeris and `alm` that
    /// have almanac, of 6.
    fn nav_sat(eph: usize, alm: usize) -> Message {
        let satellites = (0..6)
            .map(|ix| SatInfo {
                gnss: gnss_core::msg::Gnss::Gps,
                sv_id: ix as u8 + 1,
                cno_dbhz: 40,
                elevation_deg: Some(45),
                azimuth_deg: 90,
                used: false,
                eph_avail: ix < eph,
                alm_avail: ix < alm,
            })
            .collect();
        Message::NavSat(gnss_core::msg::NavSat {
            itow_ms: 0,
            satellites,
        })
    }

    fn rawx(leap_sec_known: bool) -> Message {
        Message::RxmRawx(gnss_core::msg::RxmRawx {
            leap_sec_known,
            ..Default::default()
        })
    }

    fn freshness(tracker: &RunTracker) -> Option<Freshness> {
        tracker.runs.last().unwrap().freshness()
    }

    #[test]
    fn a_cold_start_is_fresh_only_when_the_receiver_kept_nothing() {
        let mut tracker = RunTracker::default();
        reset(&mut tracker, 1);
        // Frames from before the restart show the old sky, with ephemeris
        // for all satellites. They do not count.
        feed(&mut tracker, nav_sat(6, 6));
        feed(&mut tracker, rawx(true));
        // The receiver restarted: the first NAV-SAT and RXM-RAWX count, and
        // later ones do not.
        feed(&mut tracker, nav_status(0, 0));
        feed(&mut tracker, nav_sat(0, 0));
        feed(&mut tracker, rawx(false));
        feed(&mut tracker, nav_sat(2, 0));
        feed(&mut tracker, rawx(true));
        assert_eq!(freshness(&tracker), None, "no verdict before the fix");
        feed(&mut tracker, nav_status(0, 26_400));
        let run = tracker.runs.last().unwrap();
        assert_eq!(
            run.check,
            StartCheck {
                sats_with_ephemeris: Some(0),
                sats_with_almanac: Some(0),
                leap_seconds_known: Some(false),
            }
        );
        assert_eq!(freshness(&tracker), Some(Freshness::Fresh));

        // Kept ephemeris makes the start not fresh, even with a slow fix.
        reset(&mut tracker, 2);
        feed(&mut tracker, nav_status(0, 0));
        feed(&mut tracker, nav_sat(1, 0));
        let kept = Some(Freshness::NotFresh("1 satellite had ephemeris".to_owned()));
        assert_eq!(
            freshness(&tracker),
            kept,
            "the verdict comes before the fix"
        );
        feed(&mut tracker, nav_status(0, 30_000));
        assert_eq!(freshness(&tracker), kept);

        // Kept almanac or UTC parameters, as after a warm start.
        reset(&mut tracker, 3);
        feed(&mut tracker, nav_status(0, 0));
        feed(&mut tracker, nav_sat(0, 6));
        let almanac = Some(Freshness::NotFresh("6 satellites had almanac".to_owned()));
        assert_eq!(freshness(&tracker), almanac);
        reset(&mut tracker, 4);
        feed(&mut tracker, nav_status(0, 0));
        feed(&mut tracker, rawx(true));
        let leap = Some(Freshness::NotFresh("Leap seconds were known".to_owned()));
        assert_eq!(freshness(&tracker), leap);

        // Without NAV-SAT and RXM-RAWX, only the time to first fix tells:
        // a fix in 9.9 s used kept ephemeris, and one in 10 s can be fresh.
        reset(&mut tracker, 5);
        feed(&mut tracker, nav_status(0, 9_900));
        let fast = Some(Freshness::NotFresh("First fix in 9.9 s".to_owned()));
        assert_eq!(freshness(&tracker), fast);
        reset(&mut tracker, 6);
        feed(&mut tracker, nav_status(0, 10_000));
        assert_eq!(freshness(&tracker), Some(Freshness::Fresh));
    }
}
