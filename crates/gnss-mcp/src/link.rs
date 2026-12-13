//! Carries a tool call from another process on this computer to the app.
//!
//! The app starts a [`Server`]. It listens on `127.0.0.1` only, on a port
//! that the system chooses. A client, such as `ubloxide mcp`, connects and
//! sends lines of JSON, and gets one line for each:
//!
//! ```text
//! -> {"token":"<the token of the app>"}
//! -> {"tool":"receiver_status","args":{"receiver":1}}
//! <- {"result":{"receiver":1,"label":"COM5", ...}}
//! -> {"tool":"signals","args":{"gnss":"Mars"}}
//! <- {"error":"`gnss` must be one of GPS, SBAS, ..."}
//! ```
//!
//! An agent that stays connected also holds one connection open, which
//! tells the app who it is (see [`crate::presence`]):
//!
//! ```text
//! -> {"token":"<the token of the app>"}
//! -> {"hello":{"name":"Claude Code","version":"2.1.0"}}
//! ```
//!
//! The app reports that agent as connected until the connection closes.
//!
//! The first line must be the token. For any other first line the server
//! closes the connection and sends nothing, so a program that does not know
//! the token learns nothing. A web page can make a browser send an HTTP
//! request to a local port, but not this line.
//!
//! The threads here sleep in the system until a connection or a line comes.
//! They have no timer, so the link costs no CPU while no agent calls.

use std::fmt;
use std::io::{self, BufRead as _, BufReader, Read as _, Write as _};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::{Value, json};

use crate::presence::{AgentInfo, Presence, Watch};
use crate::tools::{self, Error};
use crate::{Context, actions};

/// The longest line the server reads. A call is a tool name and a few
/// small arguments.
const MAX_LINE: u64 = 64 * 1024;

/// How long the server waits for the next line of a connection, and how
/// long a client waits for an answer. A client connects for each call, so
/// a connection that is silent this long is of no use.
const WAIT: Duration = Duration::from_secs(5);

/// The most connections at one time. More than a few agents at once is
/// not a use of the app; a program that opens many connections must not
/// make the app start a thread for each.
const MAX_CONNECTIONS: usize = 16;

/// The most agents that stay connected at one time. Each one holds a
/// thread that sleeps.
const MAX_SESSIONS: usize = 16;

/// The number of the next agent that connects. One app can start its link
/// several times, and an agent of the old link must not get the number of
/// an agent of the new one.
static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);

/// The listening side, in the app. Drop it to close the port and the
/// connections of the agents.
pub struct Server {
    port: u16,
    stop: Arc<AtomicBool>,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl fmt::Debug for Server {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Not the token.
        f.debug_struct("Server")
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

impl Server {
    /// Opens the port and starts the thread that accepts connections.
    /// `token` is the secret that each connection must send first. `watch`
    /// learns of each agent that connects and of each one that leaves.
    pub fn start(context: Context, token: String, watch: Option<Watch>) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Shared {
            context,
            token,
            connections: AtomicUsize::new(0),
            watch,
            sessions: Mutex::default(),
        });
        let thread = thread::Builder::new()
            .name("agent link".to_owned())
            .spawn({
                let (stop, shared) = (stop.clone(), shared.clone());
                move || accept(&listener, &stop, &shared)
            })?;
        Ok(Self {
            port,
            stop,
            shared,
            thread: Some(thread),
        })
    }

    /// The port on `127.0.0.1` that the server listens on.
    pub fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // The thread sleeps in `accept`. One connection wakes it.
        let _ = TcpStream::connect_timeout(&local(self.port), WAIT);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        // Each agent that stays connected sees its connection close, and
        // it left this app. The report does not wait for the thread of the
        // agent to wake.
        let mut sessions = self.shared.sessions();
        sessions.closed = true;
        for (id, stream) in sessions.open.drain(..) {
            let _ = stream.shutdown(Shutdown::Both);
            if let Some(watch) = &self.shared.watch {
                watch(Presence::Left { id });
            }
        }
    }
}

struct Shared {
    context: Context,
    token: String,
    connections: AtomicUsize,
    watch: Option<Watch>,
    sessions: Mutex<Sessions>,
}

impl Shared {
    fn sessions(&self) -> MutexGuard<'_, Sessions> {
        // A panic in another thread does not make the list wrong.
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The connections of the agents that stay connected.
#[derive(Default)]
struct Sessions {
    open: Vec<(u64, TcpStream)>,
    /// The server closed, so no agent can come.
    closed: bool,
}

fn local(port: u16) -> SocketAddr {
    (Ipv4Addr::LOCALHOST, port).into()
}

fn accept(listener: &TcpListener, stop: &AtomicBool, shared: &Arc<Shared>) {
    for stream in listener.incoming() {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let Ok(stream) = stream else { continue };
        if shared.connections.fetch_add(1, Ordering::Relaxed) >= MAX_CONNECTIONS {
            shared.connections.fetch_sub(1, Ordering::Relaxed);
            continue;
        }
        let shared_for_thread = shared.clone();
        let spawned = thread::Builder::new()
            .name("agent call".to_owned())
            .spawn(move || {
                // A connection that fails only ends; the client reports it.
                let hello = serve(&stream, &shared_for_thread);
                shared_for_thread
                    .connections
                    .fetch_sub(1, Ordering::Relaxed);
                if let Ok(Some(agent)) = hello {
                    stay(&stream, &shared_for_thread, agent);
                }
                let _ = stream.shutdown(Shutdown::Both);
            });
        if spawned.is_err() {
            shared.connections.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

/// Answers the calls of one connection. Returns the agent when the
/// connection is the one that an agent holds open.
fn serve(stream: &TcpStream, shared: &Shared) -> io::Result<Option<AgentInfo>> {
    stream.set_read_timeout(Some(WAIT))?;
    stream.set_write_timeout(Some(WAIT))?;
    stream.set_nodelay(true)?;
    let mut reader = BufReader::new(stream);
    let mut writer = stream;

    let first =
        read_line(&mut reader)?.and_then(|line| serde_json::from_slice::<Value>(&line).ok());
    let token = first.as_ref().and_then(|line| line["token"].as_str());
    if !token.is_some_and(|token| same(token.as_bytes(), shared.token.as_bytes())) {
        return Ok(None);
    }

    while let Some(line) = read_line(&mut reader)? {
        // A line that is not JSON is null, which is no call.
        let line: Value = serde_json::from_slice(&line).unwrap_or_default();
        if let Some(hello) = line.get("hello") {
            return Ok(Some(AgentInfo::from_json(hello)));
        }
        let answer = match line["tool"].as_str() {
            Some(tool) => run(&shared.context, tool, &line["args"]),
            None => {
                json!({"error": "A call is one line of JSON: {\"tool\": name, \"args\": {...}}."})
            }
        };
        let mut text = answer.to_string();
        text.push('\n');
        writer.write_all(text.as_bytes())?;
    }
    Ok(None)
}

/// Reports `agent` as connected until its connection closes. The agent
/// sends nothing more, so the thread sleeps in the system until then.
fn stay(mut stream: &TcpStream, shared: &Shared, agent: AgentInfo) {
    let Some(watch) = &shared.watch else { return };
    let Ok(peer) = stream.try_clone() else { return };
    let id = NEXT_SESSION.fetch_add(1, Ordering::Relaxed);
    {
        let mut sessions = shared.sessions();
        if sessions.closed || sessions.open.len() >= MAX_SESSIONS {
            return;
        }
        sessions.open.push((id, peer));
        // In the lock, so that a server that closes now reports that the
        // agent left after this.
        watch(Presence::Joined { id, agent });
    }
    if stream.set_read_timeout(None).is_ok() {
        // The end of the stream, or a byte that no agent sends.
        let _ = stream.read(&mut [0u8; 1]);
    }
    let mut sessions = shared.sessions();
    let open = sessions.open.len();
    sessions.open.retain(|(session, _)| *session != id);
    // A server that closed has reported this agent already.
    if sessions.open.len() < open {
        watch(Presence::Left { id });
    }
}

/// Runs one tool. A panic in a tool fails that call and nothing else.
fn run(context: &Context, tool: &str, args: &Value) -> Value {
    let called = panic::catch_unwind(AssertUnwindSafe(|| tools::call(context, tool, args)));
    match called {
        Ok(Ok(result)) => json!({"result": result}),
        Ok(Err(Error::Failed(text))) => json!({"error": text}),
        Ok(Err(Error::UnknownTool(name))) => json!({"unknown_tool": name}),
        Err(_) => json!({
            "error": format!("`{tool}` stopped on an internal error of ubloxide. The receivers are not affected. Other tools still work.")
        }),
    }
}

/// The next line without its end, or None at the end of the stream and for
/// a line that is too long.
fn read_line(reader: &mut BufReader<&TcpStream>) -> io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    reader.take(MAX_LINE).read_until(b'\n', &mut line)?;
    if line.pop() != Some(b'\n') {
        return Ok(None);
    }
    Ok(Some(line))
}

/// Compares in a time that does not depend on where the two differ.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |diff, (a, b)| diff | (a ^ b)) == 0
}

/// The connection that an agent holds open, at the side of the agent. The
/// app shows the agent as connected until this drops or its process ends.
#[derive(Debug)]
pub struct Session {
    _stream: TcpStream,
}

impl Session {
    /// Tells the app that listens on `port` of this computer who the agent
    /// is. An app that does not accept the token closes the connection.
    pub fn open(port: u16, token: &str, agent: &AgentInfo) -> io::Result<Self> {
        let mut stream = TcpStream::connect_timeout(&local(port), WAIT)?;
        stream.set_write_timeout(Some(WAIT))?;
        stream.set_nodelay(true)?;
        let lines = format!(
            "{}\n{}\n",
            json!({"token": token}),
            json!({"hello": agent.to_json()})
        );
        stream.write_all(lines.as_bytes())?;
        Ok(Self { _stream: stream })
    }
}

/// Why a call did not reach the app or gave no answer.
#[derive(Debug)]
pub enum CallError {
    /// Nothing listens on the port: the app does not run, or its link is
    /// off.
    NotRunning(io::Error),
    /// The app closed the connection with no answer. The token is not the
    /// one of the app that listens.
    Refused,
    /// The connection failed after it opened.
    Io(io::Error),
}

/// Calls one tool of the app that listens on `port` of this computer. The
/// inner result is what the tool gave.
pub fn call(
    port: u16,
    token: &str,
    tool: &str,
    args: &Value,
) -> Result<Result<Value, Error>, CallError> {
    let mut stream =
        TcpStream::connect_timeout(&local(port), WAIT).map_err(CallError::NotRunning)?;
    // An action can wait for the user to allow it.
    let answer_wait = if tools::ACTIONS.contains(&tool) {
        actions::ASK_WAIT + actions::RUN_WAIT + WAIT
    } else {
        WAIT
    };
    let exchange = |stream: &mut TcpStream| -> io::Result<Vec<u8>> {
        stream.set_read_timeout(Some(answer_wait))?;
        stream.set_write_timeout(Some(WAIT))?;
        stream.set_nodelay(true)?;
        let lines = format!(
            "{}\n{}\n",
            json!({"token": token}),
            json!({"tool": tool, "args": args})
        );
        stream.write_all(lines.as_bytes())?;
        let mut answer = Vec::new();
        BufReader::new(&*stream).read_until(b'\n', &mut answer)?;
        Ok(answer)
    };
    let answer = match exchange(&mut stream) {
        Ok(answer) => answer,
        // The app closes a connection with a wrong token at once, which
        // can reset it while this side still writes.
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::ConnectionReset
                    | io::ErrorKind::ConnectionAborted
                    | io::ErrorKind::BrokenPipe
            ) =>
        {
            return Err(CallError::Refused);
        }
        Err(error) => return Err(CallError::Io(error)),
    };
    if answer.is_empty() {
        return Err(CallError::Refused);
    }
    let mut answer: Value = serde_json::from_slice(&answer)
        .map_err(|error| CallError::Io(io::Error::new(io::ErrorKind::InvalidData, error)))?;
    if let Some(result) = answer.get_mut("result") {
        return Ok(Ok(result.take()));
    }
    Ok(Err(match answer["unknown_tool"].as_str() {
        Some(name) => Error::UnknownTool(name.to_owned()),
        None => Error::Failed(
            answer["error"]
                .as_str()
                .unwrap_or("ubloxide gave an answer with no result.")
                .to_owned(),
        ),
    }))
}
