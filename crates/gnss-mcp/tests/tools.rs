//! Each tool, called as an agent calls it: through the link on 127.0.0.1,
//! with receivers that replay `testdata/run1`.
//!
//! The expected values come from a separate Python `struct` decoder of the
//! recordings, not from the crates of this project.

use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use gnss_core::time::StreamTime;
use gnss_core::ubx::{self, MessageKey};
use gnss_link::session::Session;
use gnss_link::tasks::reset::ResetKind;
use gnss_link::timeline::{self, Note, TimelineWriter};
use gnss_link::{
    Command, LinkState, ReceiverConfig, ReceiverHandle, ReplayCommand, Roster, RosterEntry,
    Snapshot, SourceSpec,
};
use gnss_mcp::link::{self, CallError, Server};
use gnss_mcp::tools::{self, Error};
use gnss_mcp::{Context, tools::definitions};
use serde_json::{Value, json};

const RX1: &str = "rx1_usbmodem11301.ubx";
const RX2: &str = "rx2_usbmodem21301.ubx";
const TOKEN: &str = "c4f1a9d27b3e58606d1f0a92e47cb5381f6e2d09a7b4c3e5f8091a2b3c4d5e6f";

/// The app as an agent sees it: open receivers and the link.
struct App {
    server: Server,
    roster: Roster,
    root: PathBuf,
    handles: Vec<ReceiverHandle>,
}

impl App {
    fn new(test: &str) -> Self {
        let root = std::env::temp_dir().join(format!("ubloxide-mcp-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let roster = Roster::default();
        let context = Context {
            roster: roster.clone(),
            record_root: root.clone(),
            actions: None,
        };
        Self {
            server: Server::start(context, TOKEN.to_owned(), None).unwrap(),
            roster,
            root,
            handles: Vec::new(),
        }
    }

    /// Opens a recording of run1 as the app does, and waits until it shows
    /// the first `epochs` seconds, or all of it.
    fn open(&mut self, file: &str, epochs: Option<u64>, record_to: Option<PathBuf>) {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../testdata/run1")
            .join(file);
        let mut config = ReceiverConfig::new(SourceSpec::File {
            path,
            speed: if epochs.is_some() { 1.0 } else { 1000.0 },
            looping: false,
        });
        config.record_to = record_to;
        let handle = ReceiverHandle::spawn(config, || {});
        match epochs {
            // NAV-PVT comes each 1000 ms from time 0.
            Some(epochs) => {
                handle.send(Command::Replay(ReplayCommand::Pause));
                let time = StreamTime(epochs as i64 * 1000);
                handle.send(Command::Replay(ReplayCommand::Seek(time)));
                wait_for(&handle, "the seek is done", |snapshot| {
                    let count = snapshot.state.messages.get("NAV-PVT").map(|s| s.count);
                    count == Some(epochs) && snapshot.link.replay.is_some_and(|r| !r.playing)
                });
            }
            None => wait_for(&handle, "the replay ends", |snapshot| {
                snapshot.link.state == LinkState::Ended
            }),
        }
        self.add(handle);
    }

    /// Puts a receiver in the list of open receivers, as the workspace does.
    fn add(&mut self, handle: ReceiverHandle) {
        self.handles.push(handle);
        let entries = self.handles.iter().map(|handle| RosterEntry {
            label: handle.source().label(),
            source: handle.source().clone(),
            reader: handle.reader(),
        });
        self.roster.set(entries.collect());
    }

    fn call(&self, tool: &str, args: Value) -> Result<Value, Error> {
        link::call(self.server.port(), TOKEN, tool, &args).unwrap()
    }

    fn ok(&self, tool: &str, args: Value) -> Value {
        match self.call(tool, args) {
            Ok(result) => result,
            Err(error) => panic!("{tool} failed: {error:?}"),
        }
    }

    /// The text of a call that must fail.
    fn failed(&self, tool: &str, args: Value) -> String {
        match self.call(tool, args) {
            Err(Error::Failed(text)) => text,
            other => panic!("{tool} did not fail: {other:?}"),
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        for handle in self.handles.drain(..) {
            handle.close();
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn wait_for(handle: &ReceiverHandle, what: &str, done: impl Fn(&Snapshot) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done(&handle.snapshot()) {
        assert!(Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn near(value: &Value, expected: f64) -> bool {
    value
        .as_f64()
        .is_some_and(|value| (value - expected).abs() < 1e-9)
}

/// The row of a `columns` and `rows` result whose first cell is `key`.
fn row<'a>(result: &'a Value, key: &str) -> &'a Value {
    result["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row[0] == key)
        .unwrap_or_else(|| panic!("no row {key} in {result}"))
}

// rx2 of run1 after its first 200 epochs: the receiver has a 3D fix with 5
// GPS L1 signals from an SDR, and it rejects 3 more.
#[test]
fn one_open_receiver_answers_with_no_arguments() {
    let mut app = App::new("one");
    app.open(RX2, Some(200), None);

    let status = app.ok("receiver_status", json!({}));
    assert_eq!(status["health"]["ubx_frames"], 1443, "{status}");
    assert_eq!(
        (&status["receiver"], &status["label"]),
        (&json!(1), &json!(RX2))
    );
    assert_eq!(status["age_s"], 0);
    assert_eq!(status["link"]["state"], "open");
    assert_eq!(
        status["link"]["replay"],
        json!({"position_s": 199, "length_s": 345, "playing": false, "speed": 1})
    );
    let fix = &status["fix"];
    assert_eq!(
        (&fix["type"], &fix["ok"], &fix["rtk"], &fix["sats_used"]),
        (&json!("3D"), &json!(true), &json!("none"), &json!(5))
    );
    assert!(near(&fix["lat_deg"], 21.004_502_4), "{fix}");
    assert!(near(&fix["lon_deg"], 105.846_466_9), "{fix}");
    assert!(near(&fix["height_msl_m"], 25.399), "{fix}");
    assert!(near(&fix["h_acc_m"], 6.369), "{fix}");
    assert!(near(&fix["v_acc_m"], 3.966), "{fix}");
    assert!(near(&fix["pdop"], 3.01), "{fix}");
    assert!(near(&fix["speed_mps"], 0.014), "{fix}");
    assert_eq!(
        status["time"],
        json!({
            "receiver_utc": "2026-12-07T00:02:40Z",
            "valid": true,
            "fully_resolved": true,
            "t_acc_ns": 31,
        })
    );
    assert_eq!(
        status["signals"],
        json!({"tracked": 9, "used": 5, "cno_mean_used_dbhz": 49.2, "cno_max_dbhz": 53})
    );
    assert_eq!(
        status["security"],
        json!({"jamming": "no data", "spoofing": "no data", "age_s": null})
    );
    assert_eq!(status["recording"], Value::Null);
    assert_eq!(status["restart"], Value::Null);
    // This receiver sent only navigation and raw messages.
    assert_eq!(
        status["not_received"],
        json!(["MON-VER", "NAV-STATUS", "SEC-SIG", "MON-RF"])
    );

    // The signals in use, with the direction of each from NAV-SAT.
    let used = app.ok("signals", json!({"used_only": true}));
    assert_eq!(
        used["rows"],
        json!([
            ["G2", "L1C/A", 45, "carrier lock", true, 12, 299, -1.4],
            ["G12", "L1C/A", 46, "carrier lock", true, 13, 47, 1.7],
            ["G25", "L1C/A", 51, "carrier lock", true, 46, 80, -4.1],
            ["G28", "L1C/A", 53, "carrier lock", true, 62, 281, 0.8],
            ["G32", "L1C/A", 51, "carrier lock", true, 46, 356, 3.3],
        ])
    );
    assert_eq!(used["filtered_out"], 19);
    assert_eq!(used["columns"].as_array().unwrap().len(), 8);

    // A strong signal that the receiver tracks and does not use.
    let strong = app.ok("signals", json!({"min_cno_dbhz": 42, "gnss": "gps"}));
    assert_eq!(strong["rows"].as_array().unwrap().len(), 8, "{strong}");
    assert_eq!(
        row(&strong, "G13"),
        &json!(["G13", "L1C/A", 42, "carrier lock", false, 21, 50, 404.8])
    );
    // QZSS: the receiver searches, and does not know where the satellites
    // are (NAV-SAT elevation -91).
    let qzss = app.ok("signals", json!({"gnss": "QZSS"}));
    let rows = qzss["rows"].as_array().unwrap();
    assert!(!rows.is_empty());
    for row in rows {
        assert_eq!(
            (&row[2], &row[4], &row[5], &row[6]),
            (&json!(0), &json!(false), &Value::Null, &Value::Null),
            "{row}"
        );
    }
    assert!(
        app.failed("signals", json!({"gnss": "Mars"}))
            .contains("GPS, SBAS, Galileo, BeiDou, QZSS, GLONASS, NavIC")
    );

    // 200 NAV-PVT: 63 before the first position have no accuracy.
    let h_acc = app.ok("history", json!({"metric": "h_acc_m", "seconds": 3600}));
    let line = &h_acc["series"][0];
    assert_eq!(
        (&line["samples"], &line["gaps"]),
        (&json!(200), &json!(63)),
        "{line}"
    );
    assert!(
        near(&line["min"], 4.37) && near(&line["max"], 82.131),
        "{line}"
    );
    assert!(
        near(&line["mean"], 10.116) && near(&line["last"], 6.369),
        "{line}"
    );
    let rows = line["rows"].as_array().unwrap();
    assert!(rows.len() <= 60 && rows.len() > 30, "{} rows", rows.len());
    assert!(line["step_s"].as_f64().is_some_and(|step| step > 3.0));
    assert_eq!(rows[0][1], Value::Null, "no accuracy at the start");
    // A short span gives each sample.
    let h_acc = app.ok("history", json!({"metric": "h_acc_m", "seconds": 4}));
    assert_eq!(
        h_acc["series"][0]["rows"],
        json!([[4, 5.867], [3, 7.004], [2, 7.059], [1, 6.695], [0, 6.369]])
    );
    assert_eq!(h_acc["series"][0].get("step_s"), None);
    let cno = app.ok(
        "history",
        json!({"metric": "cno_mean_used_dbhz", "seconds": 3600}),
    );
    let line = &cno["series"][0];
    assert_eq!(
        (&line["samples"], &line["gaps"]),
        (&json!(199), &json!(85)),
        "{line}"
    );
    assert!(
        near(&line["min"], 46.8) && near(&line["max"], 49.4),
        "{line}"
    );
    assert!(near(&line["last"], 49.2), "{line}");
    // No MON-RF: no line, and the result says why.
    let agc = app.ok("history", json!({"metric": "agc_percent"}));
    assert_eq!(agc["series"], json!([]));
    assert!(agc["note"].as_str().unwrap().contains("agc_percent"));
    assert!(
        app.failed("history", json!({"metric": "speed"}))
            .contains("h_acc_m, cno_mean_used_dbhz")
    );

    let types = app.ok("messages", json!({}));
    assert_eq!(row(&types, "NAV-PVT"), &json!(["NAV-PVT", 200, 1, 0, 100]));
    assert_eq!(row(&types, "NAV-SIG")[1], 199);
    assert_eq!(row(&types, "RXM-RAWX")[1], 201);

    // The newest first. The name can have the "UBX-" prefix in any case.
    let pvt = app.ok("read_message", json!({"name": "ubx-nav-pvt", "count": 3}));
    assert_eq!(pvt["name"], "NAV-PVT");
    let messages = pvt["messages"].as_array().unwrap();
    let field = |message: &Value, name: &str| -> Value {
        let fields = message["fields"].as_array().unwrap();
        fields.iter().find(|field| field[0] == name).unwrap()[1].clone()
    };
    let itows: Vec<Value> = messages.iter().map(|m| field(m, "iTOW")).collect();
    assert_eq!(itows, ["86578000 ms", "86577000 ms", "86576000 ms"]);
    let times: Vec<&Value> = messages.iter().map(|m| &m["stream_s"]).collect();
    assert_eq!(times, [199, 198, 197]);
    assert_eq!(field(&messages[0], "numSV"), "5");
    assert_eq!(field(&messages[0], "hAcc"), "6.369 m");
    assert_eq!(messages[0]["bytes"], 100);
    assert!(
        messages[0]["hex"]
            .as_str()
            .unwrap()
            .starts_with("b5 62 01 07 5c 00 50 13 29 05")
    );
    // One ACK-NAK in the recording, and 3 asked for.
    let nak = app.ok("read_message", json!({"name": "ACK-NAK", "count": 3}));
    assert_eq!(nak["messages"].as_array().unwrap().len(), 1);
    assert!(
        nak["note"]
            .as_str()
            .unwrap()
            .starts_with("1 of the 3 frames")
    );
    let unknown = app.failed("read_message", json!({"name": "NAV-XYZ"}));
    assert!(
        unknown.contains("\"NAV-XYZ\"") && unknown.contains("NAV-PVT, NAV-SAT"),
        "{unknown}"
    );
    assert!(
        app.failed("read_message", json!({}))
            .contains("Missing required: name")
    );

    // The fix came with the 64th NAV-PVT and went 8 times before 200 s.
    // The iTOW of that NAV-PVT is 1011 ms after the one before it, and a
    // replay with no time index paces its epochs by the iTOW steps.
    let events = app.ok("events", json!({}));
    let all = events["events"].as_array().unwrap();
    assert_eq!(all.len(), 17);
    assert_eq!(
        all[0],
        json!({"stream_s": 63.011, "receiver": 1, "event": "fix gained"})
    );
    assert_eq!(
        all[1],
        json!({"stream_s": 100, "receiver": 1, "event": "fix lost"})
    );
    let newest = app.ok("events", json!({"limit": 3}));
    assert_eq!(
        newest,
        json!({
            "events": [
                {"stream_s": 179, "receiver": 1, "event": "fix gained"},
                {"stream_s": 196, "receiver": 1, "event": "fix lost"},
                {"stream_s": 197, "receiver": 1, "event": "fix gained"},
            ],
            "older_events_not_shown": 14,
        })
    );
}

// rx1 and rx2 of run1 at their ends. rx1 has every message on, with SEC-SIG
// version 2 (flags 0x9B: both detectors on, no jamming, no spoofing).
#[test]
fn two_open_receivers_are_told_apart_by_number_or_label() {
    let mut app = App::new("two");
    app.open(RX1, None, None);
    app.open(RX2, None, None);

    let list = app.ok("list_receivers", json!({}));
    let receivers = list["receivers"].as_array().unwrap();
    assert_eq!(receivers.len(), 2);
    let (rx1, rx2) = (&receivers[0], &receivers[1]);
    assert_eq!((&rx1["receiver"], &rx1["label"]), (&json!(1), &json!(RX1)));
    assert_eq!((&rx2["receiver"], &rx2["label"]), (&json!(2), &json!(RX2)));
    for rx in [rx1, rx2] {
        assert_eq!(
            (
                &rx["link"],
                &rx["fix"],
                &rx["rtk"],
                &rx["sats_used"],
                &rx["recording"]
            ),
            (
                &json!("ended"),
                &json!("no fix"),
                &json!("none"),
                &json!(0),
                &json!(false)
            ),
            "{rx}"
        );
        assert!(
            rx["source"]
                .as_str()
                .unwrap()
                .starts_with("file replay of ")
        );
    }
    assert!(near(&rx1["h_acc_m"], 37.802) && near(&rx2["h_acc_m"], 21.865));
    assert_eq!(
        (&rx1["jamming"], &rx1["spoofing"]),
        (&json!("not detected"), &json!("not detected"))
    );
    assert_eq!(
        (&rx2["jamming"], &rx2["spoofing"]),
        (&json!("no data"), &json!("no data"))
    );

    let which = app.failed("receiver_status", json!({}));
    assert_eq!(
        which,
        format!(
            "2 receivers are open. Set `receiver` to a number or a label. Open receivers: 1 ({RX1}), 2 ({RX2})."
        )
    );
    for (receiver, number) in [(json!(2), 2), (json!("2"), 2), (json!(RX1), 1)] {
        let status = app.ok("receiver_status", json!({"receiver": receiver}));
        assert_eq!(status["receiver"], number);
    }
    assert!(
        app.failed("receiver_status", json!({"receiver": 3}))
            .starts_with("No receiver has the number 3. Open receivers: 1 (")
    );
    assert!(
        app.failed("signals", json!({"receiver": "COM9"}))
            .starts_with("No receiver has the label \"COM9\".")
    );

    let status = app.ok("receiver_status", json!({"receiver": 1}));
    let fix = &status["fix"];
    assert_eq!(
        (&fix["type"], &fix["ok"]),
        (&json!("no fix"), &json!(false))
    );
    assert!(near(&fix["lat_deg"], 20.998_756_5) && near(&fix["height_msl_m"], 449.27));
    // One NAV-STATUS, the answer to a poll 2 s after the start.
    let time = &status["time"];
    assert_eq!(
        (&time["up_s"], &time["ttff_s"]),
        (&json!(2), &Value::Null),
        "{time}"
    );
    assert!(
        time["up_and_ttff_age_s"].as_f64().unwrap() > 300.0,
        "{time}"
    );
    assert_eq!(status["not_received"], json!(["MON-VER"]));
    assert_eq!(
        status["security"],
        json!({"jamming": "not detected", "spoofing": "not detected", "age_s": 345})
    );

    let security = app.ok("security_status", json!({"receiver": 1}));
    for threat in ["jamming", "spoofing"] {
        let level = &security[threat];
        assert_eq!(
            (&level["level"], &level["alert"]),
            (&json!("not detected"), &json!(false))
        );
        // The level is from the poll answers at the start of the file.
        assert!(
            level["since_stream_s"]
                .as_f64()
                .is_some_and(|since| since < 10.0),
            "{level}"
        );
    }
    assert_eq!(
        security["sec_sig"],
        json!({
            // One SEC-SIG, the answer to a poll at the start of the 345 s.
            "age_s": 345,
            "version": 2,
            "jam_detection": true,
            "jam_state": "no jamming",
            "spoof_detection": true,
            "spoof_state": "no spoofing",
            "center_freqs": [],
        })
    );
    assert_eq!(
        security["sec_siglog"],
        json!({"age_s": 345, "version": 1, "events": []})
    );
    assert_eq!(
        security["nav_status"],
        json!({"age_s": 345, "spoofing": "no spoofing"})
    );
    assert_eq!(security["rf"][1]["age_s"], 345);
    let bands: Vec<&str> = security["rf"]
        .as_array()
        .unwrap()
        .iter()
        .map(|rf| rf["band"].as_str().unwrap())
        .collect();
    assert_eq!(bands, ["L1", "L2/L5"]);
    // Each level changed one time, from "no data".
    let mut changes: Vec<(&Value, &Value)> = security["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|change| (&change["threat"], &change["level"]))
        .collect();
    changes.sort_by_key(|(threat, _)| threat.to_string());
    assert_eq!(
        changes,
        [
            (&json!("jamming"), &json!("not detected")),
            (&json!("spoofing"), &json!("not detected"))
        ]
    );
    // rx2 sent none of the security messages.
    let none = app.ok("security_status", json!({"receiver": 2}));
    assert_eq!(none["jamming"], json!({"level": "no data", "alert": false}));
    assert_eq!(
        (&none["sec_sig"], &none["rf"], &none["changes"]),
        (&Value::Null, &Value::Null, &json!([]))
    );

    // The events of both, in time order, and of one.
    let events = app.ok("events", json!({}));
    let all = events["events"].as_array().unwrap();
    assert_eq!(all.len(), 4 + 18);
    let times: Vec<f64> = all
        .iter()
        .map(|e| e["stream_s"].as_f64().unwrap())
        .collect();
    assert!(times.is_sorted(), "{times:?}");
    let of_rx1 = app.ok("events", json!({"receiver": RX1}));
    assert_eq!(
        of_rx1["events"],
        json!([
            {"stream_s": 63.011, "receiver": 1, "event": "fix gained"},
            {"stream_s": 207, "receiver": 1, "event": "fix lost"},
            {"stream_s": 219, "receiver": 1, "event": "fix gained"},
            {"stream_s": 342, "receiver": 1, "event": "fix lost"},
        ])
    );
}

// A live receiver behind a TCP socket. It sends three NAV-STATUS: one from
// before a restart, and two from after it, the second with a first fix.
#[test]
fn a_live_receiver_has_computer_times_and_shows_its_restart() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    // The receiver keeps its link open until the test ends.
    let (end, ended) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        // (time to first fix, time since the start), in ms.
        for (ttff_ms, msss_ms) in [(31_000u32, 100_000u32), (0, 500), (1_500, 2_000)] {
            let mut payload = [0u8; 16];
            payload[8..12].copy_from_slice(&ttff_ms.to_le_bytes());
            payload[12..16].copy_from_slice(&msss_ms.to_le_bytes());
            let frame = ubx::encode(MessageKey::NAV_STATUS, &payload);
            stream.write_all(&frame).unwrap();
            std::thread::sleep(Duration::from_millis(30));
        }
        let _ = ended.recv();
    });

    let mut app = App::new("live");
    let source = SourceSpec::Tcp {
        address: address.clone(),
    };
    let handle = ReceiverHandle::spawn(ReceiverConfig::new(source), || {});
    wait_for(&handle, "the three frames came", |snapshot| {
        snapshot.state.health.ubx_frames == 3
    });
    app.add(handle);
    let started = gnss_link::source::now();

    let list = app.ok("list_receivers", json!({}));
    let rx = &list["receivers"][0];
    assert_eq!(
        (&rx["label"], &rx["source"], &rx["link"], &rx["fix"]),
        (
            &json!(address),
            &json!(format!("tcp {address}")),
            &json!("open"),
            &Value::Null
        ),
        "{rx}"
    );
    // NAV-STATUS says "unknown or off" for spoofing; nothing says jamming.
    assert_eq!(
        (&rx["jamming"], &rx["spoofing"]),
        (&json!("no data"), &json!("unknown"))
    );
    let age = rx["age_s"].as_f64().unwrap();
    assert!((0.0..20.0).contains(&age), "{rx}");

    let status = app.ok("receiver_status", json!({"receiver": address}));
    let time = &status["time"];
    assert_eq!((&time["up_s"], &time["ttff_s"]), (&json!(2), &json!(1.5)));
    assert_eq!(
        (&status["fix"], &status["signals"]),
        (&Value::Null, &Value::Null)
    );
    assert_eq!(status["link"].get("replay"), None);

    // The times are the time of the computer, in UTC.
    let events = app.ok("events", json!({}));
    let all = events["events"].as_array().unwrap();
    let names: Vec<&Value> = all.iter().map(|event| &event["event"]).collect();
    assert_eq!(names, ["receiver restarted", "first fix after the restart"]);
    assert_eq!(all[1]["ttff_s"], 1.5);
    assert_eq!(all[0].get("ttff_s"), None);
    // ISO 8601 times of one length sort as text.
    let minute = |offset: i64| gnss_link::session::utc_iso(StreamTime(started.0 + offset * 60_000));
    for event in all {
        let utc = event["utc"].as_str().unwrap();
        assert!(
            minute(-1).as_str() < utc && utc < minute(1).as_str(),
            "{utc}"
        );
        assert_eq!(event.get("stream_s"), None);
    }
    let read = app.ok("read_message", json!({"name": "NAV-STATUS", "count": 5}));
    let messages = read["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 3);
    assert!(messages[0]["utc"].is_string());
    drop(end);
}

#[test]
fn lists_the_sessions_on_disk_and_the_timeline_of_one() {
    let mut app = App::new("sessions");

    // No folder and no receiver yet.
    let empty = app.ok("recordings", json!({}));
    assert_eq!(empty["sessions"], json!([]));
    assert!(empty["note"].as_str().is_some());
    let none_open = "No receiver is open in ubloxide.";
    assert!(
        app.ok("list_receivers", json!({}))["note"]
            .as_str()
            .unwrap()
            .starts_with(none_open)
    );
    assert!(
        app.ok("events", json!({}))["note"]
            .as_str()
            .unwrap()
            .starts_with(none_open)
    );
    assert!(
        app.failed("receiver_status", json!({}))
            .starts_with(none_open)
    );

    // A session of an old version, with no timeline.
    let old = app.root.join("20261201-000000");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join("rx1_COM5.ubx"), vec![0; 1234]).unwrap();
    std::fs::write(old.join("rx1_COM5.ubx.idx"), [0; 16]).unwrap();
    // A session that ended, with a cold start in it.
    let start = StreamTime(1_797_145_330_412);
    let ended = app.root.join("20261213-070210");
    timeline::create(&ended, start).unwrap();
    std::fs::write(ended.join("rx2_usbmodem11401.ubx"), vec![0; 5000]).unwrap();
    let mut writer = TimelineWriter::open(&ended.join("rx2_usbmodem11401.ubx")).unwrap();
    let cold = ResetKind::Cold;
    let notes = [
        Note::RecordStart {
            model: Some("ZED-F9K".to_owned()),
        },
        Note::Reset(cold),
        Note::FirstFix {
            kind: cold,
            ttff_ms: 24_086,
        },
        Note::RecordStop,
    ];
    for (ix, note) in notes.iter().enumerate() {
        let time = StreamTime(start.0 + ix as i64 * 1000);
        writer.write(time, ix as u64 * 1000, note).unwrap();
    }
    // A session that a receiver records into now.
    let session = Session::new(&app.root, StreamTime(1_797_200_000_000));
    session
        .start_timeline(StreamTime(1_797_200_000_000))
        .unwrap();
    let recording = session.file_for(1, RX2);
    app.open(RX2, None, Some(recording.clone()));
    let now = session
        .dir
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    assert_eq!(now, "20261213-221320");

    let list = app.ok("recordings", json!({}));
    assert_eq!(list["root"], app.root.display().to_string());
    assert_eq!(
        list["sessions"],
        json!([
            {
                "session": now,
                "recording_now": true,
                "files": [{"file": "rx1_rx2_usbmodem21301_ubx.ubx", "bytes": 328_525}],
                "timeline_lines": 1,
            },
            {
                "session": "20261213-070210",
                "recording_now": false,
                "files": [{"file": "rx2_usbmodem11401.ubx", "bytes": 5000}],
                "timeline_lines": 4,
            },
            {
                "session": "20261201-000000",
                "recording_now": false,
                "files": [{"file": "rx1_COM5.ubx", "bytes": 1234}],
                "timeline_lines": null,
            },
        ])
    );
    let newest = app.ok("recordings", json!({"limit": 1}));
    assert_eq!(newest["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(newest["older_sessions_not_shown"], 2);

    let one = app.ok("recordings", json!({"session": "20261213-070210"}));
    assert_eq!(one["recording_now"], false);
    assert_eq!(
        one["timeline"],
        json!([
            {"utc": "2026-12-13T07:02:10.412Z", "rx": 2, "offset": 0, "event": "record_start", "file": "rx2_usbmodem11401.ubx", "model": "ZED-F9K"},
            {"utc": "2026-12-13T07:02:11.412Z", "rx": 2, "offset": 1000, "event": "reset", "start": "cold"},
            {"utc": "2026-12-13T07:02:12.412Z", "rx": 2, "offset": 2000, "event": "first_fix", "start": "cold", "ttff_ms": 24086},
            {"utc": "2026-12-13T07:02:13.412Z", "rx": 2, "offset": 3000, "event": "record_stop"},
        ])
    );
    let old = app.ok("recordings", json!({"session": "20261201-000000"}));
    assert_eq!(old["timeline"], Value::Null);
    assert!(
        old["timeline_note"]
            .as_str()
            .unwrap()
            .contains("no timeline file")
    );

    // A session is a name in the recordings folder, never a path.
    let outside = app.root.parent().unwrap().display().to_string();
    for path in ["..", ".", "", "../", "20261213-070210/..", outside.as_str()] {
        let refused = app.failed("recordings", json!({"session": path}));
        assert!(
            refused.starts_with(&format!("No session \"{path}\" is in")),
            "{refused}"
        );
    }

    // The receiver that records: its file, and the start in its events.
    let status = app.ok("receiver_status", json!({}));
    assert_eq!(
        status["recording"],
        json!({"file": recording.display().to_string(), "bytes": 328_525})
    );
    let events = app.ok("events", json!({"limit": 200}));
    let started: Vec<&Value> = events["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|event| event["event"] == "recording started")
        .collect();
    assert_eq!(started.len(), 1, "{events}");
    assert_eq!(
        (
            &started[0]["receiver"],
            &started[0]["session"],
            &started[0]["file"]
        ),
        (
            &json!(1),
            &json!(now),
            &json!("rx1_rx2_usbmodem21301_ubx.ubx")
        )
    );
    assert_eq!(events["events"].as_array().unwrap().len(), 18 + 1);
}

#[test]
fn the_link_answers_only_a_connection_that_starts_with_the_token() {
    let app = App::new("link");
    let port = app.server.port();
    let connect = || {
        let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        stream
    };
    // What the server sends until it closes the connection.
    let answer_to = |request: &str| {
        let mut stream = connect();
        // The server can close before it took all of a long request, and
        // a reset is also "closed with no answer".
        let _ = stream.write_all(request.as_bytes());
        let mut answer = String::new();
        let _ = stream.read_to_string(&mut answer);
        answer
    };

    // A wrong token, of the right length and of another length.
    let mut wrong = TOKEN.to_owned();
    wrong.replace_range(63.., "0");
    for token in [wrong.as_str(), "", &TOKEN[..63]] {
        let refused = link::call(port, token, "list_receivers", &json!({}));
        assert!(matches!(refused, Err(CallError::Refused)), "{refused:?}");
    }
    // What a web page can make a browser send.
    let http = "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n";
    assert_eq!(answer_to(http), "");
    let post = format!(
        "POST / HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: text/plain\r\n\r\n{{\"token\":\"{TOKEN}\"}}\n{{\"tool\":\"list_receivers\"}}\n"
    );
    assert_eq!(answer_to(&post), "");
    // A call with no token before it.
    assert_eq!(answer_to("{\"tool\":\"list_receivers\",\"args\":{}}\n"), "");
    // A first line that is too long to be a token.
    assert_eq!(answer_to(&"x".repeat(100_000)), "");

    // With the token, one connection takes many calls. A line that is not
    // a call gets an error and does not end the connection.
    let mut stream = connect();
    let lines = format!(
        "{{\"token\":\"{TOKEN}\"}}\nnot json\n{{\"args\":{{}}}}\n{{\"tool\":\"list_receivers\"}}\n"
    );
    stream.write_all(lines.as_bytes()).unwrap();
    stream.shutdown(std::net::Shutdown::Write).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    let answers: Vec<Value> = answer
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(answers.len(), 3, "{answer}");
    assert!(answers[0]["error"].is_string() && answers[1]["error"].is_string());
    assert_eq!(answers[2]["result"]["receivers"], json!([]));

    assert_eq!(
        app.call("show_view", json!({"panel": "sky"})),
        Err(Error::UnknownTool("show_view".to_owned()))
    );
    assert_eq!(
        app.failed("receiver_status", json!({"rx": 1, "verbose": true})),
        "`receiver_status` does not take rx, verbose. Its arguments are receiver."
    );
    assert_eq!(
        app.failed("list_receivers", json!({"receiver": 1})),
        "`list_receivers` does not take receiver. It takes no arguments."
    );
    assert_eq!(
        app.failed("signals", json!([1])),
        "The arguments of `signals` must be a JSON object. Its arguments are receiver, used_only, min_cno_dbhz, gnss."
    );

    // The port closes with the server.
    let context = Context {
        roster: Roster::default(),
        record_root: app.root.clone(),
        actions: None,
    };
    let server = Server::start(context, TOKEN.to_owned(), None).unwrap();
    let port = server.port();
    drop(server);
    let closed = link::call(port, TOKEN, "list_receivers", &json!({}));
    assert!(
        matches!(closed, Err(CallError::NotRunning(_))),
        "{closed:?}"
    );
}

#[test]
fn each_listed_tool_can_be_called_and_says_what_it_is_for() {
    let context = Context {
        roster: Roster::default(),
        record_root: std::env::temp_dir().join("ubloxide-mcp-no-such-folder"),
        actions: None,
    };
    let names: Vec<&str> = definitions()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "list_receivers",
            "receiver_status",
            "signals",
            "security_status",
            "messages",
            "read_message",
            "history",
            "events",
            "recordings",
            "list_ports",
            "connect_receiver",
            "set_messages",
            "start_recording",
            "stop_recording",
            "restart_receiver",
        ]
    );
    for tool in definitions() {
        let name = tool["name"].as_str().unwrap();
        assert!(tool["description"].as_str().unwrap().len() > 80, "{name}");
        assert_eq!(tool["inputSchema"]["type"], "object", "{name}");
        // An agent asks its user before a tool that is not read-only.
        let action = tools::ACTIONS.contains(&name);
        assert_eq!(tool["annotations"]["readOnlyHint"], !action, "{name}");
        // With the required arguments, the tool runs. With no receiver
        // open it has nothing to return, which is not "unknown tool".
        let mut args = json!({});
        for required in tool["inputSchema"]["required"].as_array().unwrap() {
            let property = &tool["inputSchema"]["properties"][required.as_str().unwrap()];
            args[required.as_str().unwrap()] = match property["enum"].get(0) {
                Some(first) => first.clone(),
                None => "NAV-PVT".into(),
            };
        }
        let result = tools::call(&context, name, &args);
        assert!(
            !matches!(result, Err(Error::UnknownTool(_))),
            "{name}: {result:?}"
        );
        // Null arguments are no arguments.
        if tool["inputSchema"]["required"] == json!([]) {
            assert_eq!(tools::call(&context, name, &Value::Null), result, "{name}");
        }
    }
}
