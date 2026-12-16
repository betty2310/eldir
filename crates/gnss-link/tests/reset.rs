//! A cold start against a test receiver on TCP. The test receiver answers
//! NAV-STATUS polls with the time since it started. A hardware reset with
//! CFG-RST drops the link and starts that time again from 0, as a ZED-F9P
//! on USB does.
//!
//! A cold start during a recording also goes into the session timeline,
//! at the byte where the restart cuts the `.ubx` file.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gnss_core::frame::FrameReader;
use gnss_core::msg::{Message, NavStatus};
use gnss_core::ubx::{self, MessageKey};
use gnss_link::session::Session;
use gnss_link::task::{TaskReport, TaskState};
use gnss_link::tasks::reset::{Reset, ResetKind};
use gnss_link::timeline::{self, Outcome};
use gnss_link::{Command, ReceiverConfig, ReceiverHandle, SourceSpec};
use serde_json::Value;

/// The time to first fix in NAV-STATUS before the reset: the receiver had
/// a fix for an hour.
const TTFF_BEFORE_MS: u32 = 28_000;
/// The time to first fix the receiver reports after the reset.
const TTFF_AFTER_MS: u32 = 1_234;

struct TestReceiver {
    started: Instant,
    /// The receiver ran this long before the test.
    uptime_before: Duration,
    obeys_reset: bool,
    /// The payload of each CFG-RST.
    resets: Vec<Vec<u8>>,
}

impl TestReceiver {
    fn new(obeys_reset: bool) -> Self {
        Self {
            started: Instant::now(),
            uptime_before: Duration::from_secs(3600),
            obeys_reset,
            resets: Vec::new(),
        }
    }

    /// Returns true when the receiver restarts, which drops the link.
    fn answer(&mut self, key: MessageKey, payload: &[u8], out: &mut Vec<u8>) -> bool {
        if key == MessageKey::NAV_STATUS {
            let msss = (self.uptime_before + self.started.elapsed()).as_millis() as u32;
            let ttff = if self.uptime_before.is_zero() {
                TTFF_AFTER_MS
            } else {
                TTFF_BEFORE_MS
            };
            let mut status = vec![0; 16];
            status[8..12].copy_from_slice(&ttff.to_le_bytes());
            status[12..16].copy_from_slice(&msss.to_le_bytes());
            out.extend(ubx::encode(MessageKey::NAV_STATUS, &status));
        } else if key == MessageKey::new(0x06, 0x04) {
            self.resets.push(payload.to_vec());
            if self.obeys_reset && payload[2] == 0x00 {
                self.started = Instant::now();
                self.uptime_before = Duration::ZERO;
                return true;
            }
        }
        false
    }
}

/// Serves the receiver, one link after the other: a restart drops the link,
/// and the receiver takes the next one.
fn serve(receiver: Arc<Mutex<TestReceiver>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            stream
                .set_read_timeout(Some(Duration::from_millis(20)))
                .unwrap();
            let mut reader = FrameReader::default();
            let mut buf = [0; 4096];
            let mut restarted = false;
            while !restarted {
                let len = match stream.read(&mut buf) {
                    Ok(0) => return,
                    Ok(len) => len,
                    Err(_) => 0,
                };
                let mut out = Vec::new();
                reader.push(&buf[..len], |frame| {
                    if let Some(key) = frame.ubx_key() {
                        let mut receiver = receiver.lock().unwrap();
                        restarted |= receiver.answer(key, frame.payload(), &mut out);
                    }
                });
                if stream.write_all(&out).is_err() {
                    return;
                }
            }
        }
    });
    address
}

/// Runs `kind` against the receiver and returns how its task ended, and
/// the outcome of its run.
fn reset(receiver: &Arc<Mutex<TestReceiver>>, kind: ResetKind) -> (TaskReport, Outcome) {
    let address = serve(receiver.clone());
    let handle = ReceiverHandle::spawn(ReceiverConfig::new(SourceSpec::Tcp { address }), || {});
    handle.send(Command::Run(Box::new(Reset::new(kind))));
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let snapshot = handle.snapshot();
        let report = snapshot.link.task.clone();
        if let Some(report) = report.filter(|report| report.state != TaskState::Running) {
            return (report, snapshot.link.runs[0].outcome.clone());
        }
        assert!(Instant::now() < deadline, "the reset did not end");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_cold_start_clears_all_navigation_data_and_ends_when_the_receiver_is_back() {
    let receiver = Arc::new(Mutex::new(TestReceiver::new(true)));
    let (report, run) = reset(&receiver, ResetKind::Cold);
    assert_eq!((report.name, report.state), ("Cold start", TaskState::Done));
    // The NAV-STATUS that showed the restart already has the new time to
    // first fix.
    let ttff = Duration::from_millis(TTFF_AFTER_MS.into());
    assert_eq!(run, Outcome::FirstFix(ttff));
    // navBbrMask 0xFFFF (all navigation data), resetMode 0 (hardware reset).
    assert_eq!(
        receiver.lock().unwrap().resets,
        [vec![0xFF, 0xFF, 0x00, 0x00]]
    );
}

#[test]
fn a_reset_fails_when_the_receiver_keeps_running() {
    // The receiver answers NAV-STATUS, but its msss keeps counting, as when
    // the port does not take UBX input.
    let receiver = Arc::new(Mutex::new(TestReceiver::new(false)));
    let (report, run) = reset(&receiver, ResetKind::Warm);
    assert_eq!(report.name, "Warm start");
    let TaskState::Failed(why) = &report.state else {
        panic!("{report:?}");
    };
    assert!(why.contains("did not restart"), "{why}");
    // The old time to first fix in NAV-STATUS is not a first fix.
    assert_eq!(run, Outcome::Failed(why.clone()));
    assert_eq!(
        receiver.lock().unwrap().resets,
        [vec![0x01, 0x00, 0x00, 0x00]]
    );
}

fn wait_for(handle: &ReceiverHandle, what: &str, done: impl Fn(&gnss_link::Snapshot) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done(&handle.snapshot()) {
        assert!(Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The NAV-STATUS frames of a recording: where each starts and ends.
fn nav_statuses(ubx: &[u8]) -> Vec<(u64, u64, NavStatus)> {
    let mut found = Vec::new();
    FrameReader::default().push(ubx, |frame| {
        if let Message::NavStatus(status) = gnss_core::msg::decode(&frame) {
            let end = frame.offset + frame.bytes.len() as u64;
            found.push((frame.offset, end, status));
        }
    });
    found
}

#[test]
fn a_cold_start_during_a_recording_cuts_the_file_where_the_timeline_says() {
    let root = std::env::temp_dir().join(format!("eldir-reset-log-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let start = gnss_link::source::now();
    let session = Session::new(&root, start);
    session.start_timeline(start).unwrap();
    let file = session.file_for(3, "127.0.0.1");

    let receiver = Arc::new(Mutex::new(TestReceiver::new(true)));
    let address = serve(receiver.clone());
    let handle = ReceiverHandle::spawn(
        ReceiverConfig {
            record_to: Some(file.clone()),
            ..ReceiverConfig::new(SourceSpec::Tcp { address })
        },
        || {},
    );
    let poll = || handle.send(Command::Send(ubx::encode(MessageKey::NAV_STATUS, &[])));
    // NAV-STATUS from before the reset, with the old time to first fix,
    // must not count as the first fix after it.
    poll();
    wait_for(&handle, "a NAV-STATUS before the reset", |s| {
        s.state.security.nav_status.is_some()
    });
    handle.send(Command::Run(Box::new(Reset::new(ResetKind::Cold))));
    // The app polls NAV-STATUS each second until the first fix.
    let deadline = Instant::now() + Duration::from_secs(20);
    while !matches!(
        handle.snapshot().link.runs.last().map(|run| &run.outcome),
        Some(Outcome::FirstFix(_))
    ) {
        assert!(Instant::now() < deadline, "no first fix after the reset");
        poll();
        std::thread::sleep(Duration::from_secs(1));
    }
    let runs = handle.snapshot().link.runs.clone();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].kind, Some(ResetKind::Cold));
    assert!(runs[0].recorded);
    assert_eq!(
        runs[0].outcome,
        Outcome::FirstFix(Duration::from_millis(TTFF_AFTER_MS.into()))
    );
    handle.send(Command::StopRecording);
    handle.close();

    let text = std::fs::read_to_string(session.dir.join(timeline::FILE_NAME)).unwrap();
    let lines: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let field = |ix: usize, key: &str| lines[ix][key].clone();
    let events: Vec<Value> = (0..lines.len()).map(|ix| field(ix, "event")).collect();
    // The link drop of the restart is part of the reset, so no link_lost.
    assert_eq!(
        events,
        [
            "session",
            "record_start",
            "reset",
            "first_fix",
            "start_check",
            "record_stop"
        ]
    );
    assert_eq!(field(1, "rx"), 3);
    assert_eq!(field(1, "file"), "rx3_127_0_0_1.ubx");
    assert_eq!(field(2, "start"), "cold");
    assert_eq!(field(3, "start"), "cold");
    assert_eq!(field(3, "ttff_ms"), TTFF_AFTER_MS);
    // A first fix in 1.2 s used kept ephemeris: the test receiver does not
    // clear what a real one does.
    assert_eq!(field(4, "fresh"), false);

    let ubx = std::fs::read(&file).unwrap();
    let offset = |ix: usize| field(ix, "offset").as_u64().unwrap();
    let (reset_at, fix_at) = (offset(2), offset(3));
    assert_eq!(offset(5), ubx.len() as u64);
    let statuses = nav_statuses(&ubx);
    let before_restart = |status: &NavStatus| status.ttff_ms == TTFF_BEFORE_MS;
    // Every NAV-STATUS before the reset offset is from before the restart,
    // and every one after it is from after.
    assert!(statuses.iter().any(|(start, ..)| *start < reset_at));
    for (start, end, status) in &statuses {
        assert_eq!(
            before_restart(status),
            *end <= reset_at,
            "NAV-STATUS at {start}..{end}, reset at {reset_at}: {status:?}"
        );
    }
    // The first fix line follows the first NAV-STATUS from after the
    // restart.
    let first_after = statuses.iter().find(|(.., s)| !before_restart(s)).unwrap();
    assert!(first_after.1 <= fix_at && reset_at < fix_at);
    std::fs::remove_dir_all(&root).unwrap();
}
