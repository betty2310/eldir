//! `ubloxide mcp` as an agent starts it: the real program, with pipes on
//! stdin and stdout, and the config folder of each system.
//!
//! `gnss-mcp/tests/` checks each tool and each part of the protocol. This
//! file checks what only the program has: the argument, the place of the
//! agent file, and that the command opens no window and ends with stdin.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use gnss_core::time::StreamTime;
use gnss_link::{
    Command as LinkCommand, ReceiverConfig, ReceiverHandle, ReplayCommand, Roster, RosterEntry,
    SourceSpec,
};
use gnss_mcp::Context;
use gnss_mcp::agent_file::AgentFile;
use gnss_mcp::link::Server;
use gnss_mcp::presence::Presence;
use serde_json::{Value, json};

const RX2: &str = "rx2_usbmodem21301.ubx";

/// A config folder for one test: the variable that moves the config folder
/// of this system, its value, and where the app then writes its agent
/// file. The places are those of `settings.rs`, written again here.
struct Config {
    root: PathBuf,
    variable: &'static str,
    agent_file: PathBuf,
}

impl Config {
    fn new(test: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("ubloxide-mcp-cmd-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let (variable, folder) = if cfg!(target_os = "macos") {
            ("HOME", root.join("Library/Application Support"))
        } else if cfg!(target_os = "windows") {
            ("APPDATA", root.clone())
        } else {
            ("XDG_CONFIG_HOME", root.clone())
        };
        Self {
            agent_file: folder.join("ubloxide").join("agent.json"),
            variable,
            root,
        }
    }
}

impl Drop for Config {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// Starts `ubloxide mcp`, sends these messages, one on each line, closes
/// stdin, and returns the lines that the command wrote before it ended.
fn exchange(config: &Config, messages: &[Value]) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ubloxide"))
        .arg("mcp")
        .env(config.variable, &config.root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for message in messages {
        writeln!(stdin, "{message}").unwrap();
    }
    drop(stdin);

    let (sender, receiver) = mpsc::channel();
    let mut stdout = child.stdout.take().unwrap();
    thread::spawn(move || {
        let mut text = String::new();
        let _ = stdout.read_to_string(&mut text);
        let _ = sender.send(text);
    });
    // A command that opens a window does not end by itself.
    let Ok(text) = receiver.recv_timeout(Duration::from_secs(60)) else {
        let _ = child.kill();
        panic!("ubloxide mcp did not end after stdin closed");
    };
    let status = child.wait().unwrap();
    let mut errors = String::new();
    let _ = child.stderr.take().unwrap().read_to_string(&mut errors);
    assert!(status.success(), "{status}: {errors}");
    // An MCP server writes only its messages to stdout.
    text.lines()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|_| panic!("not JSON: {line}")))
        .collect()
}

/// The JSON that a tool call answered, and whether it is an error.
fn tool_result(answer: &Value) -> (Value, bool) {
    let result = &answer["result"];
    let text = result["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("no text in {answer}"));
    let value = serde_json::from_str(text).unwrap_or_else(|_| json!(text));
    (value, result["isError"] == true)
}

#[test]
fn with_no_app_the_command_still_lists_the_tools_and_says_to_start_the_app() {
    let config = Config::new("no-app");
    let answers = exchange(
        &config,
        &[
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "test", "version": "1"},
            }}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {
                "name": "list_receivers", "arguments": {},
            }}),
        ],
    );
    assert_eq!(answers.len(), 3, "{answers:?}");
    assert_eq!(answers[0]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(answers[0]["result"]["serverInfo"]["name"], "ubloxide");
    let tools = answers[1]["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"receiver_status"), "{names:?}");

    let (text, is_error) = tool_result(&answers[2]);
    assert!(is_error, "{answers:?}");
    let text = text.as_str().unwrap();
    assert!(text.contains("ubloxide is not running"), "{text}");
}

// rx2 of run1 after its first 200 epochs, as `gnss-mcp/tests/tools.rs` has
// it: 1443 UBX frames and a 3D fix with 5 satellites. The values come from
// a separate Python decoder of the recording.
#[test]
fn a_tool_call_reads_the_receivers_of_the_app_that_wrote_the_agent_file() {
    let config = Config::new("app");
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/run1")
        .join(RX2);
    let handle = ReceiverHandle::spawn(
        ReceiverConfig::new(SourceSpec::File {
            path,
            speed: 1.0,
            looping: false,
        }),
        || {},
    );
    handle.send(LinkCommand::Replay(ReplayCommand::Pause));
    handle.send(LinkCommand::Replay(ReplayCommand::Seek(StreamTime(
        200_000,
    ))));
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let snapshot = handle.reader().snapshot();
        let epochs = snapshot.state.messages.get("NAV-PVT").map(|s| s.count);
        if epochs == Some(200) && snapshot.link.replay.is_some_and(|replay| !replay.playing) {
            break;
        }
        assert!(Instant::now() < deadline, "the seek did not end");
        thread::sleep(Duration::from_millis(5));
    }

    // What the app does when its window opens.
    let roster = Roster::default();
    roster.set(vec![RosterEntry {
        label: handle.source().label(),
        source: handle.source().clone(),
        reader: handle.reader(),
    }]);
    let context = Context {
        roster,
        record_root: config.root.join("sessions"),
        actions: None,
    };
    let token = AgentFile::new_token().unwrap();
    let server = Server::start(context, token.clone(), None).unwrap();
    let file = AgentFile {
        port: server.port(),
        token,
    };
    file.write(&config.agent_file).unwrap();

    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {},
    });
    let answers = exchange(
        &config,
        &[
            json!({"jsonrpc": "2.0", "id": "a", "method": "tools/call", "params": {
                "name": "list_receivers", "_meta": meta,
            }}),
            json!({"jsonrpc": "2.0", "id": "b", "method": "tools/call", "params": {
                "name": "receiver_status", "arguments": {"receiver": "1"}, "_meta": meta,
            }}),
        ],
    );
    assert_eq!(answers.len(), 2, "{answers:?}");
    assert_eq!(
        (&answers[0]["id"], &answers[1]["id"]),
        (&json!("a"), &json!("b"))
    );

    let (list, is_error) = tool_result(&answers[0]);
    assert!(!is_error, "{list}");
    assert!(list.to_string().contains(RX2), "{list}");

    let (status, is_error) = tool_result(&answers[1]);
    assert!(!is_error, "{status}");
    assert_eq!(status["label"], RX2, "{status}");
    assert_eq!(status["health"]["ubx_frames"], 1443, "{status}");
    assert_eq!(status["fix"]["type"], "3D", "{status}");
    assert_eq!(status["fix"]["sats_used"], 5, "{status}");

    // After the app quits, the same command says that it is not running.
    file.remove(&config.agent_file);
    drop(server);
    let answers = exchange(
        &config,
        &[
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
                "name": "list_receivers", "_meta": meta,
            }}),
        ],
    );
    let (text, is_error) = tool_result(&answers[0]);
    assert!(
        is_error && text.as_str().unwrap().contains("not running"),
        "{text}"
    );
    handle.close();
}

#[test]
fn the_command_tells_the_app_which_agent_is_connected_until_it_ends() {
    let config = Config::new("presence");
    let context = Context {
        roster: Roster::default(),
        record_root: config.root.join("sessions"),
        actions: None,
    };
    let (sender, events) = mpsc::channel();
    let watch = Arc::new(move |presence| {
        let _ = sender.send(presence);
    });
    let token = AgentFile::new_token().unwrap();
    let server = Server::start(context, token.clone(), Some(watch)).unwrap();
    let file = AgentFile {
        port: server.port(),
        token,
    };
    file.write(&config.agent_file).unwrap();

    let answers = exchange(
        &config,
        &[
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "claude-code", "title": "Claude Code", "version": "2.1.0"},
            }}),
        ],
    );
    assert_eq!(answers.len(), 1, "{answers:?}");

    let next = || events.recv_timeout(Duration::from_secs(10)).unwrap();
    let Presence::Joined { id, agent } = next() else {
        panic!("the app did not learn of the agent");
    };
    assert_eq!(
        (agent.label(), agent.version.as_deref()),
        ("Claude Code", Some("2.1.0"))
    );
    // The command ended when its input closed.
    assert_eq!(next(), Presence::Left { id });
}
