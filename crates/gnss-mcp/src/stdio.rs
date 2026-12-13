//! MCP for an agent, on a pair of byte streams such as stdin and stdout.
//!
//! [`serve`] reads one JSON-RPC message from each line and writes one line
//! for each answer. It offers the tools of [`crate::tools`] and gives each
//! tool call to a [`Backend`], which `ubloxide mcp` connects to the app.
//!
//! MCP changed how a client starts. The server speaks both forms, and the
//! first messages of the client select one:
//!
//! - **Modern** (revision 2026-07-28): there is no handshake. Each request
//!   has the protocol version and the client capabilities in
//!   `params._meta`, and the server keeps no state between two requests.
//! - **Legacy** (2025-11-25 and earlier): the client sends `initialize`
//!   first. The requests after it have no version.
//!
//! This is the part of MCP that a server with only tools needs, written
//! here so that the app gets no async runtime and no HTTP stack. The tests
//! check it against the examples of the specification.

use std::io::{self, BufRead, Write};

use serde_json::{Value, json};

use crate::presence::AgentInfo;
use crate::tools::{self, Error};

/// The revision with no handshake.
pub const MODERN: &str = "2026-07-28";

/// The revisions with the `initialize` handshake, newest first.
pub const LEGACY: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const PROTOCOL_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const CLIENT_CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
const CLIENT_INFO: &str = "io.modelcontextprotocol/clientInfo";
const SERVER_INFO: &str = "io.modelcontextprotocol/serverInfo";

/// How long a client can keep the tool list. The list of one build does
/// not change, but an update of the app can change it.
const LIST_TTL_MS: u64 = 300_000;

// JSON-RPC and MCP error codes.
const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const UNSUPPORTED_VERSION: i64 = -32022;

/// What the server needs from the app. A function that runs one tool with
/// its arguments is a backend that does not use the name of the agent.
pub trait Backend {
    /// The agent said who it is: once in the handshake, or with each
    /// request of the revision that has none. An agent that gives no name
    /// has an [`AgentInfo`] with no name.
    fn agent(&mut self, _agent: AgentInfo) {}

    /// Runs one tool with its arguments.
    fn call(&mut self, tool: &str, args: &Value) -> Result<Value, Error>;
}

impl<F: FnMut(&str, &Value) -> Result<Value, Error>> Backend for F {
    fn call(&mut self, tool: &str, args: &Value) -> Result<Value, Error> {
        self(tool, args)
    }
}

/// Serves one client until `input` ends.
pub fn serve(
    mut input: impl BufRead,
    mut output: impl Write,
    backend: impl Backend,
) -> io::Result<()> {
    let mut server = Server {
        backend,
        legacy: false,
    };
    let mut line = Vec::new();
    loop {
        line.clear();
        if input.read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        if let Some(answer) = server.answer(&line) {
            // One message on one line: the JSON text has no line break.
            let mut text = answer.to_string();
            text.push('\n');
            output.write_all(text.as_bytes())?;
            output.flush()?;
        }
    }
}

struct Server<B> {
    backend: B,
    /// The client sent `initialize`, so its requests have no version.
    legacy: bool,
}

/// A JSON-RPC error: its code, its message, and its data.
type Refusal = (i64, String, Option<Value>);

fn refusal(code: i64, message: impl Into<String>) -> Refusal {
    (code, message.into(), None)
}

fn server_info() -> Value {
    json!({
        "name": "ubloxide",
        "title": "ubloxide",
        "version": env!("CARGO_PKG_VERSION"),
    })
}

fn versions() -> Vec<&'static str> {
    std::iter::once(MODERN).chain(LEGACY).collect()
}

impl<B: Backend> Server<B> {
    /// The answer to one message, or None for a message that gets none.
    fn answer(&mut self, line: &[u8]) -> Option<Value> {
        let error = |id: Value, (code, message, data): Refusal| {
            let mut error = json!({"code": code, "message": message});
            if let Some(data) = data {
                error["data"] = data;
            }
            Some(json!({"jsonrpc": "2.0", "id": id, "error": error}))
        };
        let Ok(message) = serde_json::from_slice::<Value>(line) else {
            let why = "Parse error: the line is not JSON.";
            return error(Value::Null, refusal(PARSE_ERROR, why));
        };
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            // An answer to a request. This server sends no requests.
            if message.get("result").is_some() || message.get("error").is_some() {
                return None;
            }
            let why = "Invalid request: one JSON-RPC message with a `method` on each line.";
            return error(Value::Null, refusal(INVALID_REQUEST, why));
        };
        let id = match message.get("id") {
            // A notification gets no answer.
            None => return None,
            Some(id) if id.is_string() || id.is_number() => id.clone(),
            Some(_) => {
                let why = "Invalid request: `id` must be a string or a number.";
                return error(Value::Null, refusal(INVALID_REQUEST, why));
            }
        };
        let none = json!({});
        let params = message.get("params").unwrap_or(&none);
        match self.request(method, params) {
            Ok(result) => Some(json!({"jsonrpc": "2.0", "id": id, "result": result})),
            Err(refused) => error(id, refused),
        }
    }

    fn request(&mut self, method: &str, params: &Value) -> Result<Value, Refusal> {
        if method == "initialize" {
            self.legacy = true;
            self.backend
                .agent(AgentInfo::from_json(&params["clientInfo"]));
            // The version of the client when the server has it, else the
            // newest that the server has. The client then decides.
            let asked = params["protocolVersion"].as_str();
            let version = LEGACY
                .into_iter()
                .find(|version| Some(*version) == asked)
                .unwrap_or(LEGACY[0]);
            return Ok(json!({
                "protocolVersion": version,
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": server_info(),
                "instructions": tools::INSTRUCTIONS,
            }));
        }
        let meta = &params["_meta"];
        match meta[PROTOCOL_VERSION].as_str() {
            Some(MODERN) => {
                if !meta[CLIENT_CAPABILITIES].is_object() {
                    return Err(refusal(
                        INVALID_PARAMS,
                        format!(
                            "Invalid params: `params._meta` has no `{CLIENT_CAPABILITIES}` object."
                        ),
                    ));
                }
                self.backend.agent(AgentInfo::from_json(&meta[CLIENT_INFO]));
                let mut result = self.dispatch(method, params, true)?;
                result["resultType"] = "complete".into();
                result["_meta"] = json!({SERVER_INFO: server_info()});
                Ok(result)
            }
            Some(other) => Err((
                UNSUPPORTED_VERSION,
                "Unsupported protocol version".to_owned(),
                Some(json!({"supported": versions(), "requested": other})),
            )),
            None if self.legacy || method == "ping" => self.dispatch(method, params, false),
            None => Err(refusal(
                INVALID_PARAMS,
                format!(
                    "Invalid params: `params._meta` has no `{PROTOCOL_VERSION}`. Send it with each request ({MODERN}), or send `initialize` first ({}).",
                    LEGACY.join(", ")
                ),
            )),
        }
    }

    fn dispatch(&mut self, method: &str, params: &Value, modern: bool) -> Result<Value, Refusal> {
        match method {
            "ping" => Ok(json!({})),
            "server/discover" if modern => Ok(json!({
                "supportedVersions": versions(),
                "capabilities": {"tools": {"listChanged": false}},
                "instructions": tools::INSTRUCTIONS,
                "ttlMs": LIST_TTL_MS,
                "cacheScope": "public",
            })),
            "tools/list" => {
                // The list is one page, so the server gave no cursor.
                if !params["cursor"].is_null() {
                    let why = "Invalid params: this server gave no `cursor`. Send `tools/list` with no cursor.";
                    return Err(refusal(INVALID_PARAMS, why));
                }
                let mut result = json!({"tools": tools::definitions()});
                if modern {
                    result["ttlMs"] = LIST_TTL_MS.into();
                    result["cacheScope"] = "public".into();
                }
                Ok(result)
            }
            "tools/call" => self.call_tool(params),
            other => Err(refusal(
                METHOD_NOT_FOUND,
                format!("Method not found: {other}"),
            )),
        }
    }

    fn call_tool(&mut self, params: &Value) -> Result<Value, Refusal> {
        let Some(name) = params["name"].as_str() else {
            let why = "Invalid params: `tools/call` needs `name`, the name of a tool.";
            return Err(refusal(INVALID_PARAMS, why));
        };
        let unknown = || refusal(INVALID_PARAMS, format!("Unknown tool: {name}"));
        // A tool that is not in the list is unknown also when the app does
        // not run.
        if !tools::definitions().iter().any(|tool| tool["name"] == name) {
            return Err(unknown());
        }
        let (text, is_error) = match self.backend.call(name, &params["arguments"]) {
            // The result as compact JSON text. It is not also in
            // `structuredContent`: a client that gives both to its model
            // would send each result two times.
            Ok(result) => (result.to_string(), false),
            Err(Error::Failed(text)) => (text, true),
            Err(Error::UnknownTool(_)) => return Err(unknown()),
        };
        Ok(json!({
            "content": [{"type": "text", "text": text}],
            "isError": is_error,
        }))
    }
}
