//! The whole pipeline of one receiver, without a window: source, recorder,
//! framer, decoder, state, and snapshots.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use gnss_core::state::FrameCx;
use gnss_core::time::StreamTime;
use gnss_core::time_index::TimeIndex;
use gnss_core::ubx::{self, MessageKey};
use gnss_link::task::{LinkIo, LinkTask, TaskState};
use gnss_link::tasks::identify::Identify;
use gnss_link::{
    Command, LinkState, ReceiverConfig, ReceiverHandle, ReplayCommand, Roster, RosterEntry,
    Snapshot, SourceSpec,
};

// rx2 of run1: 328525 bytes, 2438 UBX frames, 346 NAV-PVT at 1 Hz. The
// counts come from a separate Python scan, not from this code.
const RX2: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../testdata/run1/rx2_usbmodem21301.ubx"
);
const RX2_LEN: u64 = 328_525;
const RX2_UBX_FRAMES: u64 = 2438;
const RX2_NAV_PVT: u64 = 346;

fn replay(speed: f64, looping: bool) -> ReceiverConfig {
    ReceiverConfig::new(SourceSpec::File {
        path: RX2.into(),
        speed,
        looping,
    })
}

fn wait_for(
    handle: &ReceiverHandle,
    what: &str,
    done: impl Fn(&Snapshot) -> bool,
) -> Arc<Snapshot> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let snapshot = handle.snapshot();
        if done(&snapshot) {
            return snapshot;
        }
        assert!(
            Instant::now() < deadline,
            "timed out: {what}. Link: {:?}",
            snapshot.link
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn nav_pvt_count(snapshot: &Snapshot) -> u64 {
    snapshot
        .state
        .messages
        .get("NAV-PVT")
        .map_or(0, |stats| stats.count)
}

fn temp_dir(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ubloxide-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn records_the_exact_bytes_and_shows_the_same_state_with_few_snapshots() {
    let dir = temp_dir("record");
    let recording = dir.join("rx2.ubx");
    let wakes = Arc::new(AtomicU64::new(0));
    let started = Instant::now();

    let mut config = replay(1000.0, false);
    config.record_to = Some(recording.clone());
    let counter = wakes.clone();
    let handle = ReceiverHandle::spawn(config, move || {
        counter.fetch_add(1, Ordering::Relaxed);
    });
    let end = wait_for(&handle, "the replay ends", |s| {
        s.link.state == LinkState::Ended
    });
    let elapsed = started.elapsed();

    // The state is the one the recording gives.
    assert_eq!(end.state.health.bytes, RX2_LEN);
    assert_eq!(end.state.health.ubx_frames, RX2_UBX_FRAMES);
    assert_eq!(end.state.health.framer.bad_checksums, 0);
    assert_eq!(nav_pvt_count(&end), RX2_NAV_PVT);
    assert_eq!(
        end.state.pvt.pvt.as_ref().unwrap().utc,
        (2026, 12, 7, 0, 5, 6)
    );
    assert_eq!(end.state.sky.satellites.len(), 13);
    let replay_status = end.link.replay.unwrap();
    assert_eq!(
        (replay_status.start, replay_status.end),
        (StreamTime(0), StreamTime(345_000))
    );

    // The UI gets a snapshot at most each 50 ms, not one for each frame.
    let most = (elapsed.as_secs_f64() / 0.05) as u64 + 5;
    assert!(
        end.seq <= most,
        "{} snapshots in {elapsed:?} for 2438 frames",
        end.seq
    );

    // The recording has every byte, and its time index covers it.
    let status = end.link.recording.clone().unwrap();
    assert_eq!(
        (status.path.as_path(), status.bytes),
        (recording.as_path(), RX2_LEN)
    );
    assert_eq!(end.link.recording_error, None);
    handle.close();
    // The thread wakes the UI after it stores a snapshot, so count the
    // wakes only after the thread stopped.
    assert!(wakes.load(Ordering::Relaxed) >= end.seq);
    assert_eq!(
        std::fs::read(&recording).unwrap(),
        std::fs::read(RX2).unwrap()
    );
    let index = TimeIndex::decode(&std::fs::read(dir.join("rx2.ubx.idx")).unwrap()).unwrap();
    let entries = index.entries();
    assert_eq!(entries[0].offset, 0);
    assert!(entries.len() > 300, "{} index entries", entries.len());
    assert!(
        entries
            .windows(2)
            .all(|pair| pair[0].offset < pair[1].offset)
    );
    assert!(entries.windows(2).all(|pair| pair[0].time < pair[1].time));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn another_thread_reads_the_open_receivers_and_their_newest_snapshots() {
    let config = replay(1000.0, false);
    let source = config.source.clone();
    let handle = ReceiverHandle::spawn(config, || {});
    let roster = Roster::default();
    assert!(roster.entries().is_empty());
    roster.set(vec![RosterEntry {
        label: source.label(),
        source,
        reader: handle.reader(),
    }]);

    // The reader thread has the roster only. It waits for the end of the
    // replay as the test thread does through the handle.
    let shared = roster.clone();
    let reader = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let entries = shared.entries();
            let snapshot = entries[0].reader.snapshot();
            if snapshot.link.state == LinkState::Ended {
                return (entries[0].label.clone(), nav_pvt_count(&snapshot));
            }
            assert!(Instant::now() < deadline, "the reader saw no end");
            std::thread::sleep(Duration::from_millis(5));
        }
    });
    assert_eq!(
        reader.join().unwrap(),
        ("rx2_usbmodem21301.ubx".to_owned(), RX2_NAV_PVT)
    );

    // A reader that is older than the close of its receiver still gives
    // the last snapshot, and the roster no longer lists the receiver.
    let entries = roster.entries();
    roster.set(Vec::new());
    handle.close();
    assert!(roster.entries().is_empty());
    assert_eq!(nav_pvt_count(&entries[0].reader.snapshot()), RX2_NAV_PVT);
}

#[test]
fn a_seek_shows_the_stream_as_it_was_and_play_continues_from_there() {
    let handle = ReceiverHandle::spawn(replay(1000.0, false), || {});
    let end = wait_for(&handle, "the replay ends", |s| {
        s.link.state == LinkState::Ended
    });

    handle.send(Command::Replay(ReplayCommand::Pause));
    handle.send(Command::Replay(ReplayCommand::Seek(StreamTime(100_000))));
    // NAV-PVT comes each 1000 ms from time 0, so 100 are before 100 s.
    let at_seek = wait_for(&handle, "the seek is done", |s| {
        nav_pvt_count(s) == 100 && s.link.replay.is_some_and(|replay| !replay.playing)
    });
    std::thread::sleep(Duration::from_millis(150));
    let later = handle.snapshot();
    assert_eq!(nav_pvt_count(&later), 100, "a paused replay must not move");
    assert_eq!(later.link.state, LinkState::Open);
    let position = at_seek.link.replay.unwrap().position;
    assert!(
        (99_000..100_000).contains(&position.millis()),
        "{position:?}"
    );
    assert_eq!(at_seek.state.series.h_acc_m.len(), 100);

    handle.send(Command::Replay(ReplayCommand::Play));
    let again = wait_for(&handle, "the replay ends again", |s| {
        s.link.state == LinkState::Ended
    });
    assert_eq!(nav_pvt_count(&again), RX2_NAV_PVT);
    assert_eq!(again.state.health.ubx_frames, RX2_UBX_FRAMES);
    assert_eq!(again.state.pvt.pvt, end.state.pvt.pvt);
    assert_eq!(again.state.sky.satellites, end.state.sky.satellites);
}

#[test]
fn a_looping_replay_keeps_the_stream_clock_rising() {
    let handle = ReceiverHandle::spawn(replay(5000.0, true), || {});
    let snapshot = wait_for(&handle, "the third loop starts", |s| {
        nav_pvt_count(s) > 2 * RX2_NAV_PVT
    });

    let times: Vec<i64> = snapshot
        .state
        .series
        .h_acc_m
        .iter()
        .map(|sample| sample.time.millis())
        .collect();
    assert!(times.windows(2).all(|pair| pair[0] < pair[1]));
    // One loop is 346 epochs of 1 s.
    assert_eq!(times[346] - times[0], 346_000);
    assert_eq!(snapshot.link.state, LinkState::Open);
}

#[test]
fn a_seek_past_the_end_of_a_looping_replay_stops_at_the_last_epoch() {
    let handle = ReceiverHandle::spawn(replay(1.0, true), || {});
    handle.send(Command::Replay(ReplayCommand::Pause));
    handle.send(Command::Replay(ReplayCommand::Seek(StreamTime(10_000_000))));
    // NAV-PVT comes each 1000 ms from 0 to 345 000 ms. The seek shows the
    // last epoch and does not start the next loop.
    wait_for(&handle, "the seek is done", |s| nav_pvt_count(s) >= 346);
    std::thread::sleep(Duration::from_millis(150));
    let later = handle.snapshot();
    assert_eq!(nav_pvt_count(&later), 346, "the replay must not run on");
    let replay = later.link.replay.unwrap();
    assert!(!replay.playing);
    assert_eq!(replay.position, StreamTime(345_000));
}

#[test]
fn a_looping_file_with_no_nav_pvt_plays_one_time() {
    let dir = temp_dir("no-epochs");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("polls.ubx");
    // Three MON-VER poll frames. With no NAV-PVT the file is one epoch
    // with no length, so a loop would read it again without a pause.
    let polls = ubx::encode(MessageKey::MON_VER, &[]).repeat(3);
    std::fs::write(&path, polls).unwrap();

    let source = SourceSpec::File {
        path,
        speed: 1.0,
        looping: true,
    };
    let handle = ReceiverHandle::spawn(ReceiverConfig::new(source), || {});
    let end = wait_for(&handle, "the replay ends", |s| {
        s.link.state == LinkState::Ended
    });
    assert_eq!(end.state.health.ubx_frames, 3);
    handle.close();
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A task with a bug: it panics on the first frame it sees.
struct Faulty;

impl LinkTask for Faulty {
    fn name(&self) -> &'static str {
        "Faulty"
    }

    fn start(&mut self, _io: &mut dyn LinkIo) -> TaskState {
        TaskState::Running
    }

    fn on_frame(&mut self, _cx: &FrameCx, _io: &mut dyn LinkIo) -> TaskState {
        panic!("a bug in a task; the test output shows this message")
    }
}

#[test]
fn a_panic_in_a_task_fails_the_task_and_the_recording_stays_complete() {
    let dir = temp_dir("task-panic");
    let recording = dir.join("rx2.ubx");
    let mut config = replay(1000.0, false);
    config.record_to = Some(recording.clone());
    let handle = ReceiverHandle::spawn(config, || {});
    handle.send(Command::Run(Box::new(Faulty)));

    let end = wait_for(&handle, "the replay ends", |s| {
        s.link.state == LinkState::Ended
    });
    let task = end.link.task.as_ref().unwrap();
    assert_eq!(task.name, "Faulty");
    assert!(matches!(task.state, TaskState::Failed(_)), "{task:?}");
    // The views have every frame, also the one the task saw.
    assert_eq!(end.state.health.ubx_frames, RX2_UBX_FRAMES);
    assert_eq!(nav_pvt_count(&end), RX2_NAV_PVT);
    assert_eq!(end.state.health.panics, 0);
    assert_eq!(end.link.recording_error, None);

    handle.close();
    assert_eq!(
        std::fs::read(&recording).unwrap(),
        std::fs::read(RX2).unwrap()
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_tcp_receiver_answers_the_identify_task() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let receiver = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut poll = [0; 8];
        stream.read_exact(&mut poll).unwrap();

        let mut payload = Vec::new();
        for (text, len) in [("EXT CORE 1.00", 30), ("00190000", 10), ("MOD=ZED-F9P", 30)] {
            let mut field = text.as_bytes().to_vec();
            field.resize(len, 0);
            payload.extend_from_slice(&field);
        }
        stream
            .write_all(&ubx::encode(MessageKey::MON_VER, &payload))
            .unwrap();
        // Keep the connection open until the test has its answer.
        let _ = stream.read(&mut poll);
        poll
    });

    let handle = ReceiverHandle::spawn(ReceiverConfig::new(SourceSpec::Tcp { address }), || {});
    handle.send(Command::Run(Box::new(Identify)));
    let snapshot = wait_for(&handle, "the task is done", |s| {
        s.link
            .task
            .as_ref()
            .is_some_and(|task| task.state != TaskState::Running)
    });
    assert_eq!(snapshot.link.task.as_ref().unwrap().state, TaskState::Done);
    assert_eq!(snapshot.state.device.module(), Some("ZED-F9P"));
    assert_eq!(snapshot.link.state, LinkState::Open);

    handle.close();
    // The receiver got the MON-VER poll frame of the interface description.
    assert_eq!(
        receiver.join().unwrap(),
        [0xB5, 0x62, 0x0A, 0x04, 0x00, 0x00, 0x0E, 0x34]
    );
}

#[test]
fn a_source_that_does_not_open_reports_why() {
    let missing = SourceSpec::File {
        path: "no-such-file.ubx".into(),
        speed: 1.0,
        looping: false,
    };
    let handle = ReceiverHandle::spawn(ReceiverConfig::new(missing), || {});
    let snapshot = wait_for(&handle, "the open fails", |s| {
        s.link.state != LinkState::Connecting
    });
    assert!(
        matches!(snapshot.link.state, LinkState::Failed(_)),
        "{:?}",
        snapshot.link.state
    );
}

#[test]
fn a_live_link_that_drops_opens_again_and_keeps_its_commands() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let (dropped_tx, dropped_rx) = std::sync::mpsc::channel();
    let receiver = std::thread::spawn(move || {
        // The first link drops at once, as when the receiver restarts and
        // its USB port enumerates again.
        drop(listener.accept().unwrap());
        let dropped = Instant::now();
        dropped_tx.send(()).unwrap();
        let (mut stream, _) = listener.accept().unwrap();
        // A ZED-F9P stops its output when it is opened too soon after a
        // restart, so the thread waits before it opens the link again.
        let waited = dropped.elapsed();
        let mut sent = [0; 4];
        stream.read_exact(&mut sent).unwrap();
        stream
            .write_all(b"$GNGLL,,,,,,V,N*7A\r\n$GNGLL,,,,,,V,N*7A\r\n")
            .unwrap();
        let _ = stream.read(&mut [0; 1]);
        (sent, waited)
    });

    let handle = ReceiverHandle::spawn(ReceiverConfig::new(SourceSpec::Tcp { address }), || {});
    dropped_rx.recv().unwrap();
    wait_for(&handle, "the thread sees the drop", |s| {
        matches!(s.link.state, LinkState::Reconnecting(_))
    });
    // Sent while there is no link: it goes out on the new link.
    handle.send(Command::Send(b"ping".to_vec()));
    let snapshot = wait_for(&handle, "the link is open again with data", |s| {
        s.link.state == LinkState::Open && s.state.messages.rows().iter().any(|row| row.count > 0)
    });
    assert_eq!(snapshot.link.send_error, None);
    handle.close();
    let (sent, waited) = receiver.join().unwrap();
    assert_eq!(&sent, b"ping");
    assert!(waited >= Duration::from_millis(3900), "{waited:?}");
}
