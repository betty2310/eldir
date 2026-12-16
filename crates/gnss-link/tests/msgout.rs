//! Message setup against a test receiver on TCP. The test receiver keeps a
//! CFG-MSGOUT table in RAM and answers MON-VER, CFG-VALGET, and CFG-VALSET as
//! the u-blox interface description says.

use std::collections::BTreeMap;
use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gnss_core::cfg_keys::{self, Port, Product, Protocol};
use gnss_core::frame::FrameReader;
use gnss_core::ubx::{self, MessageKey};
use gnss_link::task::TaskState;
use gnss_link::tasks::msgout::MessageSetup;
use gnss_link::{Command, ReceiverConfig, ReceiverHandle, SourceSpec};

/// Two keys of the group that no interface description lists.
const UNDOCUMENTED: [u32; 2] = [0x2091_0ff0, 0x2091_0ff1];
const STANDARD_NMEA: [&str; 6] = [
    "NMEA_ID_GGA",
    "NMEA_ID_GLL",
    "NMEA_ID_GSA",
    "NMEA_ID_GSV",
    "NMEA_ID_RMC",
    "NMEA_ID_VTG",
];

#[derive(Default)]
struct TestReceiver {
    module: &'static str,
    ram: BTreeMap<u32, u8>,
    refuse_valset: bool,
    /// A VALSET with one of these keys is refused, as the ZED-F9K with LAP
    /// 1.50 refuses CFG-MSGOUT-UBX_RXM_RAWX.
    refuse_keys: Vec<u32>,
    /// Items of a transaction that is not applied yet.
    pending: Vec<(u32, u8)>,
    /// The layers byte and transaction byte of each VALSET.
    valsets: Vec<(u8, u8, usize)>,
    valget_polls: usize,
}

impl TestReceiver {
    /// The default output rates of `product`: the standard NMEA sentences on
    /// UART1 and USB. The user had also set NAV-PVT to every 5th epoch on
    /// USB.
    fn new(product: Product) -> Self {
        let mut ram = BTreeMap::new();
        for msg in cfg_keys::profile(product) {
            for port in Port::ALL {
                let on =
                    STANDARD_NMEA.contains(&msg.name) && matches!(port, Port::Uart1 | Port::Usb);
                ram.insert(msg.key(port), u8::from(on));
            }
        }
        let nav_pvt = cfg_keys::MSGOUT.iter().find(|m| m.name == "UBX_NAV_PVT");
        ram.insert(nav_pvt.unwrap().key(Port::Usb), 5);
        for key in UNDOCUMENTED {
            ram.insert(key, 0);
        }
        Self {
            module: match product {
                Product::F9p => "ZED-F9P",
                Product::F9k => "ZED-F9K",
            },
            ram,
            ..Self::default()
        }
    }

    fn answer(&mut self, key: MessageKey, p: &[u8], out: &mut Vec<u8>) {
        let ack = |accepted: bool| {
            let id = if accepted {
                MessageKey::ACK_ACK
            } else {
                MessageKey::ACK_NAK
            };
            ubx::encode(id, &[key.class, key.id])
        };
        match key {
            MessageKey::MON_VER => {
                let mut payload = Vec::new();
                let module = format!("MOD={}", self.module);
                for (text, len) in [("EXT CORE 1.00", 30), ("00190000", 10), (&*module, 30)] {
                    let mut field = text.as_bytes().to_vec();
                    field.resize(len, 0);
                    payload.extend_from_slice(&field);
                }
                out.extend(ubx::encode(MessageKey::MON_VER, &payload));
            }
            MessageKey::CFG_VALGET => {
                self.valget_polls += 1;
                let position = usize::from(u16::from_le_bytes([p[2], p[3]]));
                let wildcard = u32::from_le_bytes(p[4..8].try_into().unwrap());
                assert_eq!((p[0], p[1], p.len()), (0, 0, 8), "one key, RAM layer");
                assert_eq!(wildcard & 0x0FFF_FFFF, 0x0091_FFFF);
                let page: Vec<_> = self.ram.iter().skip(position).take(64).collect();
                if page.is_empty() {
                    out.extend(ack(false));
                    return;
                }
                let mut payload = vec![0x01, 0x00];
                payload.extend_from_slice(&(position as u16).to_le_bytes());
                for (key, value) in page {
                    payload.extend_from_slice(&key.to_le_bytes());
                    payload.push(*value);
                }
                out.extend(ubx::encode(MessageKey::CFG_VALGET, &payload));
                out.extend(ack(true));
            }
            MessageKey::CFG_VALSET => {
                assert_eq!(p[0], 0x01, "VALSET version 1");
                let (layers, transaction) = (p[1], p[2] & 0x3);
                let items: Vec<(u32, u8)> = p[4..]
                    .chunks(5)
                    .map(|c| (u32::from_le_bytes(c[..4].try_into().unwrap()), c[4]))
                    .collect();
                self.valsets.push((layers, transaction, items.len()));
                let known = items
                    .iter()
                    .all(|(key, _)| self.ram.contains_key(key) && !self.refuse_keys.contains(key));
                if self.refuse_valset || !known {
                    self.pending.clear();
                    out.extend(ack(false));
                    return;
                }
                if matches!(transaction, 0 | 1) {
                    self.pending.clear();
                }
                // The receiver ignores the items of the message that applies
                // a transaction (HPG 1.51 interface description, 6.6).
                if transaction != 3 {
                    self.pending.extend(items);
                }
                if matches!(transaction, 0 | 3) {
                    for (key, value) in self.pending.drain(..) {
                        self.ram.insert(key, value);
                    }
                }
                out.extend(ack(true));
            }
            _ => {}
        }
    }
}

/// Serves `receiver` to one client. Before the first CFG-MSGOUT answer it
/// also sends the answer to another VALGET poll, as when the recorder reads
/// the configuration at the same time.
fn serve(receiver: Arc<Mutex<TestReceiver>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        let (mut stream, _): (TcpStream, _) = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_millis(20)))
            .unwrap();
        let mut reader = FrameReader::default();
        let mut buf = [0; 4096];
        let mut other_answer_sent = false;
        loop {
            let len = match stream.read(&mut buf) {
                Ok(0) => return,
                Ok(len) => len,
                Err(_) => 0,
            };
            let mut out = Vec::new();
            reader.push(&buf[..len], |frame| {
                let Some(key) = frame.ubx_key() else { return };
                if key == MessageKey::CFG_VALGET && !other_answer_sent {
                    let other = [0x01, 0x00, 0x00, 0x00, 0x01, 0x00, 0x11, 0x10, 0x01];
                    out.extend(ubx::encode(MessageKey::CFG_VALGET, &other));
                    other_answer_sent = true;
                }
                receiver
                    .lock()
                    .unwrap()
                    .answer(key, frame.payload(), &mut out);
            });
            if !out.is_empty() && stream.write_all(&out).is_err() {
                return;
            }
        }
    });
    address
}

/// Runs the pipeline and calls `step` with each new snapshot until it
/// returns true.
fn run_until(
    handle: &ReceiverHandle,
    what: &str,
    mut step: impl FnMut(&gnss_link::Snapshot) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut seen = 0;
    loop {
        let snapshot = handle.snapshot();
        if snapshot.seq != seen {
            seen = snapshot.seq;
            if step(&snapshot) {
                return;
            }
        }
        assert!(
            Instant::now() < deadline,
            "timed out: {what}. Link: {:?}",
            snapshot.link
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn task_ended(snapshot: &gnss_link::Snapshot, name: &str) -> Option<TaskState> {
    let task = snapshot.link.tasks.iter().find(|task| task.name == name)?;
    (task.state != TaskState::Running).then(|| task.state.clone())
}

/// The keys that "all messages on" must set to 1: the UBX and NMEA outputs
/// of the profile on the port.
fn expected_on(product: Product, port: Port) -> Vec<u32> {
    cfg_keys::profile(product)
        .filter(|msg| msg.protocol() != Protocol::Rtcm)
        .map(|msg| msg.key(port))
        .collect()
}

fn turns_all_on_and_restores_when_the_recording_stops(
    product: Product,
    changed: usize,
    valgets: usize,
) {
    let receiver = Arc::new(Mutex::new(TestReceiver::new(product)));
    let before = receiver.lock().unwrap().ram.clone();
    let source = SourceSpec::Tcp {
        address: serve(receiver.clone()),
    };
    let mut setup = MessageSetup::new(&SourceSpec::Serial {
        port: "/dev/cu.usbmodem11301".into(),
        baud: 38_400,
    });
    assert_eq!(setup.port(), Port::Usb);
    let dir = std::env::temp_dir().join(format!("eldir-msgout-{product:?}-{}", std::process::id()));
    let handle = ReceiverHandle::spawn(ReceiverConfig::new(source), || {});

    // The setup reads the configuration before the recording starts, so the
    // recorder can copy the answers to the start of the file.
    handle.send(setup.enable_all_then_record(dir.join("rx1.ubx")));
    run_until(&handle, "the recording starts after the setup", |s| {
        if s.link.recording.is_some() {
            assert_eq!(task_ended(s, "Turn on all messages"), Some(TaskState::Done));
            return true;
        }
        // The setup ended on the receiver thread. This snapshot can be older
        // than that, so the check of the task report waits for the
        // recording.
        if let Some(command) = setup.on_link(&s.link) {
            assert!(matches!(command, Command::StartRecording(_)));
            handle.send(command);
        }
        false
    });

    // Every UBX and NMEA output of the profile is on, on USB only.
    let on = receiver.lock().unwrap().ram.clone();
    let wanted = expected_on(product, Port::Usb);
    for (key, value) in &on {
        let expected = if wanted.contains(key) { 1 } else { before[key] };
        assert_eq!(
            *value,
            expected,
            "{}",
            cfg_keys::key_name(*key).unwrap_or(format!("{key:#x}"))
        );
    }
    let rtcm_usb = cfg_keys::profile(product)
        .filter(|m| m.protocol() == Protocol::Rtcm)
        .count();
    assert_eq!(wanted.len(), cfg_keys::profile(product).count() - rtcm_usb);
    // All in the RAM layer, in one transaction of two messages. An empty
    // message applies it.
    assert_eq!(
        receiver.lock().unwrap().valsets,
        [(0x01, 1, 64), (0x01, 2, changed - 64), (0x01, 3, 0)]
    );
    let saved = setup.summary().unwrap();
    assert_eq!(
        saved,
        format!(
            "{changed} messages on (USB), saved {} values, 2 unknown keys left as they are",
            before.len()
        )
    );
    // A VALGET poll went out for each page of 64, to save the group and
    // again to check the new rates. The last page is short or answered with
    // a NAK.
    assert_eq!(receiver.lock().unwrap().valget_polls, valgets);

    // Stopping the recording restores the saved rates.
    handle.send(Command::StopRecording);
    let mut restore_sent = false;
    run_until(&handle, "the outputs are restored", |s| {
        if let Some(restore) = setup.on_link(&s.link) {
            assert!(!restore_sent, "one restore for one stop");
            handle.send(restore);
            restore_sent = true;
        }
        task_ended(s, "Restore output messages").is_some_and(|state| {
            assert_eq!(state, TaskState::Done);
            true
        })
    });
    assert_eq!(receiver.lock().unwrap().ram, before);
    assert!(!setup.has_saved());
    handle.close();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn turns_all_f9p_messages_on_and_restores_them() {
    // 115 messages on 5 ports and 2 undocumented keys: 577 keys, 10 pages.
    // 103 UBX and NMEA messages, of which 6 NMEA sentences were on.
    turns_all_on_and_restores_when_the_recording_stops(Product::F9p, 97, 20);
}

#[test]
fn turns_all_f9k_messages_on_and_restores_them() {
    // 102 messages on 5 ports and 2 undocumented keys: 512 keys, exactly 8
    // pages, so the 9th poll of each read gets a NAK.
    turns_all_on_and_restores_when_the_recording_stops(Product::F9k, 96, 18);
}

#[test]
fn a_refused_key_stays_off_and_the_others_turn_on() {
    let rawx = cfg_keys::MSGOUT
        .iter()
        .find(|m| m.name == "UBX_RXM_RAWX")
        .unwrap()
        .key(Port::Usb);
    let mut test_receiver = TestReceiver::new(Product::F9k);
    test_receiver.refuse_keys = vec![rawx];
    let receiver = Arc::new(Mutex::new(test_receiver));
    let before = receiver.lock().unwrap().ram.clone();
    let source = SourceSpec::Tcp {
        address: serve(receiver.clone()),
    };
    let setup = MessageSetup::new(&SourceSpec::Serial {
        port: "/dev/cu.usbmodem11301".into(),
        baud: 38_400,
    });
    let handle = ReceiverHandle::spawn(ReceiverConfig::new(source), || {});

    handle.send(setup.enable_all());
    run_until(&handle, "the setup ends", |s| {
        task_ended(s, "Turn on all messages").is_some_and(|state| {
            assert_eq!(state, TaskState::Done);
            true
        })
    });
    let on = receiver.lock().unwrap().ram.clone();
    for key in expected_on(Product::F9k, Port::Usb) {
        let expected = if key == rawx { before[&key] } else { 1 };
        assert_eq!(on[&key], expected, "{}", cfg_keys::key_name(key).unwrap());
    }
    let summary = setup.summary().unwrap();
    assert!(
        summary.starts_with("95 messages on (USB)")
            && summary.ends_with("the receiver refused CFG-MSGOUT-UBX_RXM_RAWX_USB"),
        "{summary}"
    );

    handle.send(setup.restore());
    run_until(&handle, "the outputs are restored", |s| {
        task_ended(s, "Restore output messages").is_some_and(|state| {
            assert_eq!(state, TaskState::Done);
            true
        })
    });
    assert_eq!(receiver.lock().unwrap().ram, before);
    handle.close();
}

#[test]
fn a_refused_change_keeps_nothing_to_restore() {
    let mut test_receiver = TestReceiver::new(Product::F9p);
    test_receiver.refuse_valset = true;
    let receiver = Arc::new(Mutex::new(test_receiver));
    let before = receiver.lock().unwrap().ram.clone();
    let source = SourceSpec::Tcp {
        address: serve(receiver.clone()),
    };
    let setup = MessageSetup::new(&source);
    let handle = ReceiverHandle::spawn(ReceiverConfig::new(source), || {});

    handle.send(setup.enable_all());
    let mut ended = None;
    run_until(&handle, "the task ends", |s| {
        ended = task_ended(s, "Turn on all messages");
        ended.is_some()
    });
    assert_eq!(
        ended,
        Some(TaskState::Failed(
            "The receiver refused the new output rates.".to_owned()
        ))
    );
    assert_eq!(receiver.lock().unwrap().ram, before);
    assert!(!setup.has_saved());
    handle.close();
}
