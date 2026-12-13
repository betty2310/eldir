//! The action tools, with a stand-in for the app that keeps each action
//! it gets. The tools must refuse a call that cannot work before the app
//! asks the user about it, and must give the app exactly what the agent
//! asked for.

use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gnss_link::tasks::reset::ResetKind;
use gnss_link::{LinkState, ReceiverConfig, ReceiverHandle, Roster, RosterEntry, SourceSpec};
use gnss_mcp::Context;
use gnss_mcp::actions::{Action, Endpoint, Host, OFF, ReceiverRef};
use gnss_mcp::link::{self, Server};
use gnss_mcp::tools::{self, Error};
use serde_json::{Value, json};

const RX2: &str = "rx2_usbmodem21301.ubx";

/// The app: it keeps each action, and answers after `delay`.
#[derive(Debug, Default)]
struct FakeApp {
    seen: Mutex<Vec<Action>>,
    delay: Duration,
}

impl Host for FakeApp {
    fn run(&self, action: Action) -> Result<Value, String> {
        std::thread::sleep(self.delay);
        self.seen.lock().unwrap().push(action);
        Ok(json!({"done": true}))
    }
}

/// Open receivers and the tools, with or without the app behind them.
struct Bench {
    app: Arc<FakeApp>,
    context: Context,
    handles: Vec<ReceiverHandle>,
    /// Keeps the TCP side of each live receiver open.
    _listeners: Vec<TcpListener>,
}

impl Bench {
    fn new(actions_on: bool) -> Self {
        Self::with_app(FakeApp::default(), actions_on)
    }

    fn with_app(app: FakeApp, actions_on: bool) -> Self {
        let app = Arc::new(app);
        let host: Arc<dyn Host> = app.clone();
        Self {
            context: Context {
                roster: Roster::default(),
                record_root: std::env::temp_dir().join("ubloxide-mcp-actions-none"),
                actions: actions_on.then_some(host),
            },
            app,
            handles: Vec::new(),
            _listeners: Vec::new(),
        }
    }

    /// Opens a recording of run1, as a receiver that is not live.
    fn open_file(&mut self) {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../testdata/run1")
            .join(RX2);
        self.add(SourceSpec::File {
            path,
            speed: 1.0,
            looping: false,
        });
    }

    /// Opens a live receiver behind a TCP socket of this computer. Returns
    /// its address, which is also its label.
    fn open_live(&mut self) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        self._listeners.push(listener);
        self.add(SourceSpec::Tcp {
            address: address.clone(),
        });
        address
    }

    fn add(&mut self, source: SourceSpec) {
        self.handles
            .push(ReceiverHandle::spawn(ReceiverConfig::new(source), || {}));
        let entries = self.handles.iter().map(|handle| RosterEntry {
            label: handle.source().label(),
            source: handle.source().clone(),
            reader: handle.reader(),
        });
        self.context.roster.set(entries.collect());
    }

    fn ok(&self, tool: &str, args: Value) -> Value {
        match tools::call(&self.context, tool, &args) {
            Ok(result) => result,
            Err(error) => panic!("{tool} failed: {error:?}"),
        }
    }

    fn failed(&self, tool: &str, args: Value) -> String {
        match tools::call(&self.context, tool, &args) {
            Err(Error::Failed(text)) => text,
            other => panic!("{tool} did not fail: {other:?}"),
        }
    }

    /// The actions that reached the app since the last call of this.
    fn seen(&self) -> Vec<Action> {
        std::mem::take(&mut self.app.seen.lock().unwrap())
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        for handle in self.handles.drain(..) {
            handle.close();
        }
    }
}

#[test]
fn connect_gives_the_app_the_port_or_the_address_that_the_agent_named() {
    let mut bench = Bench::new(true);
    let open = bench.open_live();

    let result = bench.ok("connect_receiver", json!({"tcp": "192.168.1.20:2101"}));
    assert_eq!(result["done"], true, "{result}");
    assert!(result["note"].as_str().unwrap().contains("list_receivers"));
    assert_eq!(
        bench.seen(),
        [Action::Connect(vec![Endpoint::Tcp {
            address: "192.168.1.20:2101".into()
        }])]
    );

    // A baud rate from the agent goes to the app. With none, and a port
    // that is not the USB port of a receiver, the app finds the rate.
    bench.ok(
        "connect_receiver",
        json!({"port": "/dev/no-such-uart-7", "baud": 38400}),
    );
    bench.ok("connect_receiver", json!({"port": "/dev/no-such-uart-7"}));
    let serial = |baud| {
        Action::Connect(vec![Endpoint::Serial {
            port: "/dev/no-such-uart-7".into(),
            baud,
        }])
    };
    assert_eq!(bench.seen(), [serial(Some(38400)), serial(None)]);

    // Calls that cannot work do not reach the app, so it asks nothing.
    let text = bench.failed("connect_receiver", json!({"tcp": open}));
    assert!(
        text.contains("already open as receiver 1") && text.contains("nothing changed"),
        "{text}"
    );
    for (args, part) in [
        (json!({}), "Set one of"),
        (json!({"all": true, "tcp": "10.0.0.2:2101"}), "Set one of"),
        (json!({"tcp": "10.0.0.2"}), "HOST:PORT"),
        (json!({"tcp": "10.0.0.2:0"}), "HOST:PORT"),
        (
            json!({"tcp": "10.0.0.2:2101", "baud": 9600}),
            "`baud` goes with `port`",
        ),
        (json!({"port": "COM5", "baud": "fast"}), "`baud` must be"),
        (json!({"file": "/etc/passwd"}), "does not take file"),
    ] {
        let text = bench.failed("connect_receiver", args.clone());
        assert!(text.contains(part), "{args}: {text}");
    }
    assert_eq!(bench.seen(), []);

    // `all` opens only the USB ports of u-blox receivers. The computer of
    // a test run has none as a rule; when it has, each one is a serial
    // endpoint with a baud rate.
    let all = bench.ok("connect_receiver", json!({"all": true}));
    match bench.seen().as_slice() {
        [] => assert_eq!(all["connected"], json!([]), "{all}"),
        [Action::Connect(endpoints)] => assert!(
            endpoints
                .iter()
                .all(|endpoint| matches!(endpoint, Endpoint::Serial { baud: Some(_), .. })),
            "{endpoints:?}"
        ),
        other => panic!("{other:?}"),
    }
}

// The app does not try a failed link again, and the agent has no tool to
// close a receiver. So the text must send the agent to the user.
#[test]
fn a_connect_to_a_receiver_whose_link_failed_says_that_the_user_must_close_it() {
    let mut bench = Bench::new(true);
    // A port of this computer where nothing listens.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    drop(listener);
    bench.add(SourceSpec::Tcp {
        address: address.clone(),
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    while !matches!(
        bench.handles[0].reader().snapshot().link.state,
        LinkState::Failed(_)
    ) {
        assert!(Instant::now() < deadline, "the link did not fail");
        std::thread::sleep(Duration::from_millis(10));
    }

    let text = bench.failed("connect_receiver", json!({"tcp": address}));
    assert!(
        text.contains("already open as receiver 1")
            && text.contains("its link failed")
            && text.contains("close that receiver"),
        "{text}"
    );
    assert_eq!(bench.seen(), []);
}

#[test]
fn a_restart_goes_only_to_live_receivers() {
    let mut bench = Bench::new(true);
    bench.open_file();
    let live = bench.open_live();
    let live_ref = || ReceiverRef {
        index: 1,
        label: live.clone(),
    };

    // With no `receiver`: each live receiver, and not the file replay.
    let result = bench.ok("restart_receiver", json!({"kind": "cold"}));
    assert!(result["note"].as_str().unwrap().contains("restart"));
    bench.ok("restart_receiver", json!({"kind": "hot", "receiver": "2"}));
    bench.ok(
        "restart_receiver",
        json!({"kind": "warm", "receiver": live}),
    );
    let restart = |kind| Action::Restart {
        receivers: vec![live_ref()],
        kind,
    };
    assert_eq!(
        bench.seen(),
        [
            restart(ResetKind::Cold),
            restart(ResetKind::Hot),
            restart(ResetKind::Warm)
        ]
    );

    let text = bench.failed("restart_receiver", json!({"kind": "cold", "receiver": "1"}));
    assert!(text.contains("file replay") && text.contains(RX2), "{text}");
    for (args, part) in [
        (json!({}), "Missing required: kind"),
        (
            json!({"kind": "freezing"}),
            "\"cold\", \"warm\", or \"hot\"",
        ),
        (
            json!({"kind": "cold", "receiver": "9"}),
            "No receiver has the number 9",
        ),
    ] {
        let text = bench.failed("restart_receiver", args.clone());
        assert!(text.contains(part), "{args}: {text}");
    }

    // The same rule for the messages of a receiver.
    bench.ok("set_messages", json!({"mode": "all_on", "receiver": "2"}));
    bench.ok("set_messages", json!({"mode": "restore", "receiver": "2"}));
    let set = |all_on| Action::SetMessages {
        receiver: live_ref(),
        all_on,
    };
    assert_eq!(bench.seen(), [set(true), set(false)]);
    let text = bench.failed("set_messages", json!({"mode": "all_on", "receiver": "1"}));
    assert!(text.contains("file replay"), "{text}");
    let text = bench.failed("set_messages", json!({"mode": "on", "receiver": "2"}));
    assert!(text.contains("\"all_on\" or \"restore\""), "{text}");
    // Two receivers are open, so the tool must know which one.
    let text = bench.failed("set_messages", json!({"mode": "all_on"}));
    assert!(text.contains("2 receivers are open"), "{text}");
    assert_eq!(bench.seen(), []);
}

#[test]
fn a_recording_needs_a_live_receiver_and_stops_only_when_one_runs() {
    let mut bench = Bench::new(true);
    bench.open_file();
    let text = bench.failed("start_recording", json!({}));
    assert!(text.contains("No live receiver is open"), "{text}");
    let text = bench.failed("stop_recording", json!({}));
    assert_eq!(text, "No recording runs, so nothing changed.");
    let text = bench.failed("restart_receiver", json!({"kind": "hot"}));
    assert!(text.contains("No live receiver is open"), "{text}");
    assert_eq!(bench.seen(), []);

    bench.open_live();
    let result = bench.ok("start_recording", json!({}));
    assert!(result["note"].as_str().unwrap().contains("recordings"));
    assert_eq!(bench.seen(), [Action::StartRecording]);
}

#[test]
fn with_actions_off_each_action_says_how_the_user_turns_them_on() {
    let mut bench = Bench::new(false);
    bench.open_live();
    for (tool, args) in [
        ("connect_receiver", json!({"tcp": "10.0.0.2:2101"})),
        ("set_messages", json!({"mode": "all_on"})),
        ("start_recording", json!({})),
        ("restart_receiver", json!({"kind": "cold"})),
    ] {
        let text = bench.failed(tool, args);
        assert_eq!(text, OFF, "{tool}");
        assert!(tools::ACTIONS.contains(&tool));
    }
    assert!(OFF.contains("Settings > Agents") && OFF.contains("nothing changed"));
    // The tools that only read still work.
    let ports = bench.ok("list_ports", json!({}));
    assert!(ports["ports"].is_array(), "{ports}");
    let list = bench.ok("list_receivers", json!({}));
    assert_eq!(list["receivers"].as_array().unwrap().len(), 1);
    assert_eq!(bench.seen(), []);
}

// The user needs time to read the question of the app. A read call gives
// up after 5 s; an action call must not.
#[test]
fn an_action_call_through_the_link_waits_for_the_answer_of_the_user() {
    let app = FakeApp {
        delay: Duration::from_secs(7),
        ..FakeApp::default()
    };
    let mut bench = Bench::with_app(app, true);
    bench.open_live();
    let token = "0f".repeat(32);
    let server = Server::start(bench.context.clone(), token.clone(), None).unwrap();

    let start = Instant::now();
    let answer = link::call(
        server.port(),
        &token,
        "restart_receiver",
        &json!({"kind": "hot"}),
    );
    assert!(start.elapsed() >= Duration::from_secs(7));
    let result = answer.expect("the link waits").expect("the tool ran");
    assert_eq!(result["done"], true, "{result}");
    assert_eq!(bench.seen().len(), 1);
}
