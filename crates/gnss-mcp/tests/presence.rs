//! The app learns which agent is connected and when it leaves, through the
//! real link. An agent is a client of `stdio::serve` with the backend of
//! `ubloxide mcp`, or that backend alone.

use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use gnss_link::Roster;
use gnss_mcp::agent_file::{AgentFile, Client, NOT_RUNNING};
use gnss_mcp::link::{Server, Session};
use gnss_mcp::presence::{AgentInfo, Presence};
use gnss_mcp::stdio::Backend;
use gnss_mcp::tools::Error;
use gnss_mcp::{Context, stdio};
use serde_json::{Value, json};

/// An app with no receiver open. It writes its agent file to `path`.
struct App {
    /// Drop it to quit the app.
    server: Server,
    file: AgentFile,
    events: mpsc::Receiver<Presence>,
}

impl App {
    fn start(path: &Path) -> Self {
        let context = Context {
            roster: Roster::default(),
            record_root: std::env::temp_dir().join("ubloxide-presence-no-such-folder"),
            actions: None,
        };
        let (sender, events) = mpsc::channel();
        let token = AgentFile::new_token().unwrap();
        let watch = Arc::new(move |presence| {
            let _ = sender.send(presence);
        });
        let server = Server::start(context, token.clone(), Some(watch)).unwrap();
        let file = AgentFile {
            port: server.port(),
            token,
        };
        file.write(path).unwrap();
        Self {
            server,
            file,
            events,
        }
    }

    /// The next agent that connects: its number and who it is.
    fn joined(&self) -> (u64, AgentInfo) {
        match self.next() {
            Presence::Joined { id, agent } => (id, agent),
            other => panic!("not a join: {other:?}"),
        }
    }

    fn next(&self) -> Presence {
        self.events
            .recv_timeout(Duration::from_secs(10))
            .expect("the app got no event")
    }

    /// True when no event comes in a time that is long for this computer.
    fn is_quiet(&self) -> bool {
        self.events
            .recv_timeout(Duration::from_millis(300))
            .is_err()
    }
}

fn agent_file_path(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ubloxide-presence-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("agent.json")
}

fn named(name: &str, version: &str) -> AgentInfo {
    AgentInfo {
        name: Some(name.to_owned()),
        version: Some(version.to_owned()),
    }
}

/// Runs `ubloxide mcp` for an agent that sends these messages and then
/// closes its side.
fn run_agent(path: &Path, messages: &[Value]) -> Vec<Value> {
    let input: String = messages
        .iter()
        .map(|message| format!("{message}\n"))
        .collect();
    let mut output = Vec::new();
    stdio::serve(input.as_bytes(), &mut output, Client::new(path.to_owned())).unwrap();
    String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn an_agent_with_the_handshake_shows_with_its_title_until_its_command_ends() {
    let path = agent_file_path("legacy");
    let app = App::start(&path);
    let answers = run_agent(
        &path,
        &[
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "claude-code", "title": "Claude Code", "version": "2.1.0"},
            }}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {
                "name": "list_receivers",
            }}),
        ],
    );
    assert_eq!(answers[1]["result"]["isError"], false, "{answers:?}");

    let (id, agent) = app.joined();
    assert_eq!(agent, named("Claude Code", "2.1.0"));
    // The command ended, so the agent left. The tool call made no second
    // agent.
    assert_eq!(app.next(), Presence::Left { id });
    assert!(app.is_quiet());
}

#[test]
fn an_agent_with_no_handshake_shows_one_time_for_many_requests() {
    let path = agent_file_path("modern");
    let app = App::start(&path);
    let request = |id: u64, method: &str, mut params: Value| {
        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": "2026-07-28",
            "io.modelcontextprotocol/clientInfo": {"name": "ExampleClient", "version": "1.0.0"},
            "io.modelcontextprotocol/clientCapabilities": {},
        });
        json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
    };
    let answers = run_agent(
        &path,
        &[
            request(1, "server/discover", json!({})),
            request(2, "tools/list", json!({})),
            request(3, "tools/call", json!({"name": "list_receivers"})),
        ],
    );
    assert_eq!(answers.len(), 3, "{answers:?}");

    let (id, agent) = app.joined();
    assert_eq!(agent, named("ExampleClient", "1.0.0"));
    assert_eq!(app.next(), Presence::Left { id });
    assert!(app.is_quiet());
}

#[test]
fn an_app_that_starts_after_the_agent_learns_of_it_with_the_next_call() {
    let path = agent_file_path("late");
    let mut client = Client::new(path.clone());
    let failed = |result: Result<Value, Error>| match result {
        Err(Error::Failed(text)) => text,
        other => panic!("not a failed call: {other:?}"),
    };

    // The agent starts its command while no app runs.
    client.agent(named("Amp", "1.0"));
    assert_eq!(
        failed(client.call("list_receivers", &json!({}))),
        NOT_RUNNING
    );

    let first = App::start(&path);
    assert!(first.is_quiet());
    client.call("list_receivers", &json!({})).unwrap();
    let (first_id, agent) = first.joined();
    assert_eq!(agent, named("Amp", "1.0"));
    // The app knows the agent now, so a call tells it nothing new.
    client.call("list_receivers", &json!({})).unwrap();
    assert!(first.is_quiet());

    // The app quits, and each agent leaves it. Its agent file stays, as
    // after a crash.
    let App { server, events, .. } = first;
    drop(server);
    assert_eq!(
        events.recv_timeout(Duration::from_secs(10)),
        Ok(Presence::Left { id: first_id })
    );

    // The app starts again, with a new port and a new token.
    let second = App::start(&path);
    client.call("list_receivers", &json!({})).unwrap();
    let (second_id, agent) = second.joined();
    assert_eq!(agent, named("Amp", "1.0"));
    assert_ne!(second_id, first_id);

    // The agent closes its command.
    drop(client);
    assert_eq!(second.next(), Presence::Left { id: second_id });
}

#[test]
fn only_a_connection_with_the_token_shows_an_agent() {
    let path = agent_file_path("token");
    let app = App::start(&path);
    let port = app.server.port();

    let _stranger = Session::open(port, "not the token", &named("Stranger", "1")).unwrap();
    assert!(app.is_quiet());

    let known = Session::open(port, &app.file.token, &AgentInfo::default()).unwrap();
    let (id, agent) = app.joined();
    // An agent that gave no name.
    assert_eq!(agent.label(), "An agent");
    drop(known);
    assert_eq!(app.next(), Presence::Left { id });
}
