//! One recording session of three live receivers, as the Record button
//! starts it: TCP test receivers stream the run1 files and answer polls.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use gnss_core::frame::FrameReader;
use gnss_core::time_index::TimeIndex;
use gnss_core::ubx::{self, MessageKey};
use gnss_link::session::Session;
use gnss_link::tasks::identify::Identify;
use gnss_link::{Command, LinkState, ReceiverConfig, ReceiverHandle, Snapshot, SourceSpec};

const RUN1: [&str; 3] = [
    "rx1_usbmodem11301.ubx",
    "rx2_usbmodem21301.ubx",
    "rx3_usbmodem21401.ubx",
];

/// CFG-VALGET poll of CFG-RATE-MEAS in the RAM layer, and the answer that
/// this receiver gives: 1000 ms.
fn valget_poll() -> Vec<u8> {
    ubx::encode(
        MessageKey::CFG_VALGET,
        &[0, 0, 0, 0, 0x01, 0x00, 0x21, 0x30],
    )
}

fn valget_answer() -> Vec<u8> {
    ubx::encode(
        MessageKey::CFG_VALGET,
        &[1, 0, 0, 0, 0x01, 0x00, 0x21, 0x30, 0xE8, 0x03],
    )
}

fn mon_ver_answer(module: &str) -> Vec<u8> {
    let mut payload = Vec::new();
    for (text, len) in [
        ("EXT CORE 1.00 (0fa0ae)", 30),
        ("00190000", 10),
        ("FWVER=HPG 1.32", 30),
        (&format!("MOD={module}")[..], 30),
    ] {
        let mut field = text.as_bytes().to_vec();
        field.resize(len, 0);
        payload.extend_from_slice(&field);
    }
    ubx::encode(MessageKey::MON_VER, &payload)
}

/// A receiver behind a TCP socket. It sends the frames of a run1 file again
/// and again, 10 frames each 10 ms, and answers MON-VER and CFG-VALGET polls
/// between two frames, as a real receiver does. Returns the address and
/// every byte it sent.
fn tcp_test_receiver(file: &str) -> (String, Arc<Mutex<Vec<u8>>>) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/run1")
        .join(file);
    let mut frames = Vec::new();
    FrameReader::default().push(&std::fs::read(path).unwrap(), |frame| {
        frames.push(frame.bytes)
    });
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let sent = Arc::new(Mutex::new(Vec::new()));
    let log = sent.clone();
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let (answers, queued) = mpsc::channel::<Vec<u8>>();
        let mut polls = stream.try_clone().unwrap();
        thread::spawn(move || {
            let mut reader = FrameReader::default();
            let mut buf = [0; 256];
            while let Ok(len @ 1..) = polls.read(&mut buf) {
                reader.push(&buf[..len], |frame| match frame.ubx_key() {
                    Some(MessageKey::MON_VER) => answers.send(mon_ver_answer("ZED-F9P")).unwrap(),
                    Some(MessageKey::CFG_VALGET) => answers.send(valget_answer()).unwrap(),
                    _ => {}
                });
            }
        });
        for batch in frames.chunks(10).cycle() {
            let mut out: Vec<u8> = queued.try_iter().flatten().collect();
            out.extend(batch.iter().flat_map(|frame| frame.iter()));
            if stream.write_all(&out).is_err() {
                return;
            }
            log.lock().unwrap().extend_from_slice(&out);
            thread::sleep(Duration::from_millis(10));
        }
    });
    (address, sent)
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
        thread::sleep(Duration::from_millis(5));
    }
}

/// True when `part` is somewhere in `whole`, byte for byte.
fn contains(whole: &[u8], part: &[u8]) -> bool {
    whole.windows(part.len()).any(|window| window == part)
}

#[test]
fn one_session_records_each_receiver_with_its_header_and_every_byte() {
    let root = std::env::temp_dir().join(format!("eldir-session-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);

    let receivers: Vec<_> = RUN1
        .iter()
        .map(|file| {
            let (address, sent) = tcp_test_receiver(file);
            let source = SourceSpec::Tcp { address };
            (
                ReceiverHandle::spawn(ReceiverConfig::new(source.clone()), || {}),
                source,
                sent,
            )
        })
        .collect();

    // What the connect and message setup features do before a recording:
    // identify the receiver and read its configuration.
    for (handle, ..) in &receivers {
        handle.send(Command::Run(Box::new(Identify)));
        handle.send(Command::Send(valget_poll()));
    }
    for (handle, ..) in &receivers {
        wait_for(handle, "the header is known", |s| {
            s.state.health.header.mon_ver.is_some() && s.state.health.header.config_frames() == 1
        });
    }

    // The Record button: one session folder, one file for each receiver.
    let session = Session::new(&root, gnss_link::source::now());
    let files: Vec<PathBuf> = receivers
        .iter()
        .enumerate()
        .map(|(ix, (handle, source, _))| {
            let path = session.file_for(ix + 1, &source.label());
            handle.send(Command::StartRecording(path.clone()));
            path
        })
        .collect();
    for (handle, ..) in &receivers {
        let snapshot = wait_for(handle, "100 KB are recorded", |s| {
            s.link.recording.as_ref().is_some_and(|r| r.bytes > 100_000)
        });
        assert_eq!(snapshot.link.recording_error, None);
        let rate = snapshot
            .state
            .health
            .rate_at(gnss_link::source::now())
            .unwrap();
        // The test receiver sends about 50 KB/s; the machine sets the pace.
        assert!(rate.bytes_per_second > 10_000.0, "{rate:?}");
    }
    for (handle, ..) in &receivers {
        handle.send(Command::StopRecording);
    }
    for (handle, ..) in &receivers {
        wait_for(handle, "the recording stops", |s| {
            s.link.recording.is_none()
        });
    }

    let header = [mon_ver_answer("ZED-F9P"), valget_answer()].concat();
    for (file, (handle, _, sent)) in files.iter().zip(receivers) {
        handle.close();
        assert_eq!(file.parent(), Some(session.dir.as_path()));
        let recorded = std::fs::read(file).unwrap();

        // The file starts with MON-VER and the configuration, then holds a
        // run of the stream with no byte lost or changed.
        let (head, body) = recorded.split_at(header.len());
        assert_eq!(head, header);
        let sent = sent.lock().unwrap();
        assert!(
            contains(&sent, body),
            "the body is not a part of the stream"
        );

        let index = TimeIndex::decode(&std::fs::read(format!("{}.idx", file.display())).unwrap());
        let index = index.unwrap();
        assert_eq!(index.entries()[0].offset, 0);
        assert!(index.entries().last().unwrap().offset < recorded.len() as u64);

        // A replay reads the header as normal messages.
        let replay = ReceiverHandle::spawn(
            ReceiverConfig::new(SourceSpec::File {
                path: file.clone(),
                speed: 1000.0,
                looping: false,
            }),
            || {},
        );
        let end = wait_for(&replay, "the replay ends", |s| {
            s.link.state == LinkState::Ended
        });
        assert_eq!(end.state.device.module(), Some("ZED-F9P"));
        assert_eq!(end.state.health.header.config_frames(), 1);
        assert_eq!(end.state.health.framer.bad_checksums, 0);
    }
    std::fs::remove_dir_all(&root).unwrap();
}
