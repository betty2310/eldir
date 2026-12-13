//! `ubloxide mcp` as an agent sees it: MCP on a pair of byte streams, in
//! both forms of the protocol, down to the app through the agent file and
//! the link.
//!
//! The message shapes come from the MCP specification (revision 2026-07-28
//! and, for the handshake, 2025-11-25), not from the code under test.

use std::path::PathBuf;

use gnss_link::{LinkState, ReceiverConfig, ReceiverHandle, Roster, RosterEntry, SourceSpec};
use gnss_mcp::agent_file::{self, AgentFile, NOT_RUNNING};
use gnss_mcp::link::Server;
use gnss_mcp::tools::Error;
use gnss_mcp::{Context, stdio};
use serde_json::{Value, json};

const VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
const SERVER_INFO: &str = "io.modelcontextprotocol/serverInfo";

/// Sends these messages, one on each line, and returns the lines that the
/// server wrote. `call` stands for the app.
fn exchange(
    messages: &[Value],
    call: impl FnMut(&str, &Value) -> Result<Value, Error>,
) -> Vec<Value> {
    let input: String = messages
        .iter()
        .map(|message| format!("{message}\n"))
        .collect();
    exchange_text(&input, call)
}

fn exchange_text(
    input: &str,
    call: impl FnMut(&str, &Value) -> Result<Value, Error>,
) -> Vec<Value> {
    let mut output = Vec::new();
    stdio::serve(input.as_bytes(), &mut output, call).unwrap();
    let text = String::from_utf8(output).unwrap();
    assert!(text.is_empty() || text.ends_with('\n'), "{text:?}");
    text.lines()
        .map(|line| serde_json::from_str(line).expect("each line is one JSON message"))
        .collect()
}

/// An app with no receiver open.
fn no_app(_: &str, _: &Value) -> Result<Value, Error> {
    Err(Error::Failed(NOT_RUNNING.to_owned()))
}

/// A request of the revision with no handshake.
fn modern(id: impl Into<Value>, method: &str, mut params: Value) -> Value {
    params["_meta"] = json!({
        VERSION: "2026-07-28",
        "io.modelcontextprotocol/clientInfo": {"name": "ExampleClient", "version": "1.0.0"},
        CAPABILITIES: {},
    });
    json!({"jsonrpc": "2.0", "id": id.into(), "method": method, "params": params})
}

fn legacy(id: impl Into<Value>, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id.into(), "method": method, "params": params})
}

fn tool_names(result: &Value) -> Vec<&str> {
    result["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect()
}

const TOOLS: [&str; 15] = [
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
];

#[test]
fn a_modern_client_needs_no_handshake() {
    let mut calls = Vec::new();
    let answers = exchange(
        &[
            modern("discover-1", "server/discover", json!({})),
            modern(1, "tools/list", json!({})),
            modern(
                2,
                "tools/call",
                json!({"name": "receiver_status", "arguments": {"receiver": "2"}}),
            ),
            modern(3, "tools/call", json!({"name": "signals"})),
        ],
        |tool, args| {
            calls.push((tool.to_owned(), args.clone()));
            match tool {
                "receiver_status" => Ok(json!({"receiver": 2, "label": "COM5"})),
                _ => Err(Error::Failed("No receiver is open.".to_owned())),
            }
        },
    );
    assert_eq!(answers.len(), 4);
    for answer in &answers {
        assert_eq!(answer["jsonrpc"], "2.0", "{answer}");
        let result = &answer["result"];
        // Each result of this revision names its type and the server.
        assert_eq!(result["resultType"], "complete", "{answer}");
        let info = &result["_meta"][SERVER_INFO];
        assert_eq!(info["name"], "ubloxide", "{answer}");
        assert_eq!(info["version"], env!("CARGO_PKG_VERSION"), "{answer}");
    }

    let discover = &answers[0];
    assert_eq!(discover["id"], "discover-1");
    let result = &discover["result"];
    let versions = result["supportedVersions"].as_array().unwrap();
    assert_eq!(versions[0], "2026-07-28");
    assert!(versions.contains(&json!("2025-11-25")));
    assert!(result["capabilities"]["tools"].is_object());
    assert!(
        result["instructions"]
            .as_str()
            .unwrap()
            .contains("list_receivers")
    );
    // The caching hints that the revision requires.
    assert!(result["ttlMs"].as_u64().is_some());
    assert_eq!(result["cacheScope"], "public");

    let list = &answers[1];
    assert_eq!(list["id"], 1);
    assert_eq!(tool_names(&list["result"]), TOOLS);
    assert!(list["result"]["ttlMs"].as_u64().is_some());
    assert_eq!(list["result"]["cacheScope"], "public");
    assert_eq!(list["result"].get("nextCursor"), None);
    for tool in list["result"]["tools"].as_array().unwrap() {
        assert_eq!(tool["inputSchema"]["type"], "object", "{tool}");
    }

    // The result of a tool is its JSON as one text block.
    let status = &answers[2]["result"];
    assert_eq!(status["isError"], false);
    let content = status["content"].as_array().unwrap();
    assert_eq!(content.len(), 1);
    assert_eq!(content[0]["type"], "text");
    let text: Value = serde_json::from_str(content[0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(text, json!({"receiver": 2, "label": "COM5"}));

    // What a tool has to tell the agent is a result with `isError`, so
    // that the model sees it. It is not a protocol error.
    let failed = &answers[3];
    assert_eq!(failed.get("error"), None);
    assert_eq!(failed["result"]["isError"], true);
    assert_eq!(
        failed["result"]["content"][0]["text"],
        "No receiver is open."
    );

    // The app got the arguments as the client sent them, and no `_meta`.
    assert_eq!(
        calls,
        [
            ("receiver_status".to_owned(), json!({"receiver": "2"})),
            ("signals".to_owned(), Value::Null),
        ]
    );
}

#[test]
fn a_legacy_client_starts_with_the_initialize_handshake() {
    let initialize = |version: &str| {
        legacy(
            1,
            "initialize",
            json!({
                "protocolVersion": version,
                "capabilities": {},
                "clientInfo": {"name": "ExampleClient", "version": "1.0.0"},
            }),
        )
    };
    let answers = exchange(
        &[
            initialize("2025-06-18"),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            legacy(2, "tools/list", json!({})),
            // No `params` at all, as some clients send.
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"}),
            legacy(
                "call-1",
                "tools/call",
                json!({"name": "list_receivers", "arguments": {}}),
            ),
            json!({"jsonrpc": "2.0", "id": 5, "method": "ping"}),
        ],
        |tool, _| Ok(json!({"tool": tool})),
    );
    // The notification gets no answer.
    assert_eq!(answers.len(), 5);
    let ids: Vec<&Value> = answers.iter().map(|answer| &answer["id"]).collect();
    assert_eq!(
        ids,
        [&json!(1), &json!(2), &json!(3), &json!("call-1"), &json!(5)]
    );

    let result = &answers[0]["result"];
    assert_eq!(result["protocolVersion"], "2025-06-18");
    assert!(result["capabilities"]["tools"].is_object());
    assert_eq!(result["serverInfo"]["name"], "ubloxide");
    assert_eq!(result["serverInfo"]["version"], env!("CARGO_PKG_VERSION"));
    assert!(result["instructions"].is_string());

    assert_eq!(tool_names(&answers[1]["result"]), TOOLS);
    assert_eq!(answers[2]["result"], answers[1]["result"]);
    // The older revisions have no caching hints.
    assert_eq!(answers[1]["result"].get("ttlMs"), None);
    let call = &answers[3]["result"];
    assert_eq!(call["isError"], false);
    assert_eq!(call["content"][0]["text"], "{\"tool\":\"list_receivers\"}");
    assert_eq!(answers[4]["result"], json!({}));

    // A version that the server does not have: it answers with its newest
    // handshake version, and the client decides.
    for asked in ["2099-01-01", "2026-07-28"] {
        let answers = exchange(&[initialize(asked)], no_app);
        assert_eq!(
            answers[0]["result"]["protocolVersion"], "2025-11-25",
            "{asked}"
        );
    }
    let answers = exchange(&[initialize("2024-11-05")], no_app);
    assert_eq!(answers[0]["result"]["protocolVersion"], "2024-11-05");
}

#[test]
fn refuses_what_it_cannot_serve_with_the_error_of_the_specification() {
    let mut with_version = modern(1, "tools/list", json!({}));
    with_version["params"]["_meta"][VERSION] = "1900-01-01".into();
    let mut no_capabilities = modern(2, "tools/list", json!({}));
    no_capabilities["params"]["_meta"]
        .as_object_mut()
        .unwrap()
        .remove(CAPABILITIES);
    let mut called = 0;
    let answers = exchange(
        &[
            with_version,
            no_capabilities,
            // No handshake and no version: a legacy request that came
            // before `initialize`.
            legacy(3, "tools/list", json!({})),
            legacy(4, "tools/call", json!({"name": "list_receivers"})),
            modern(
                5,
                "tools/call",
                json!({"name": "show_view", "arguments": {}}),
            ),
            modern(6, "tools/call", json!({"arguments": {}})),
            modern(7, "resources/list", json!({})),
            modern(8, "tools/list", json!({"cursor": "abc"})),
            json!({"jsonrpc": "2.0", "id": null, "method": "tools/list"}),
            json!({"jsonrpc": "2.0", "id": 10}),
        ],
        |_, _| {
            called += 1;
            Ok(json!({}))
        },
    );
    let errors: Vec<(&Value, i64)> = answers
        .iter()
        .map(|answer| {
            assert_eq!(answer.get("result"), None, "{answer}");
            assert!(answer["error"]["message"].is_string(), "{answer}");
            (&answer["id"], answer["error"]["code"].as_i64().unwrap())
        })
        .collect();
    assert_eq!(
        errors,
        [
            (&json!(1), -32022),
            (&json!(2), -32602),
            (&json!(3), -32602),
            (&json!(4), -32602),
            (&json!(5), -32602),
            (&json!(6), -32602),
            (&json!(7), -32601),
            (&json!(8), -32602),
            (&Value::Null, -32600),
            (&Value::Null, -32600),
        ]
    );
    assert_eq!(called, 0, "a refused request must not reach the app");

    // The client reads the versions it can use from the error.
    let unsupported = &answers[0]["error"];
    assert_eq!(unsupported["message"], "Unsupported protocol version");
    assert_eq!(unsupported["data"]["requested"], "1900-01-01");
    let supported = unsupported["data"]["supported"].as_array().unwrap();
    assert!(supported.contains(&json!("2026-07-28")) && supported.contains(&json!("2025-11-25")));
    assert_eq!(answers[4]["error"]["message"], "Unknown tool: show_view");
}

#[test]
fn keeps_to_one_message_on_each_line() {
    // Text that is not JSON gets a parse error, and the server reads on.
    // Empty lines and Windows line ends are not messages.
    let list = modern(1, "tools/list", json!({}));
    let input = format!(
        "this is not json\n\n   \r\n{list}\r\n{}",
        modern(2, "ping", json!({}))
    );
    let answers = exchange_text(&input, no_app);
    assert_eq!(answers.len(), 3);
    assert_eq!(
        (&answers[0]["id"], &answers[0]["error"]["code"]),
        (&Value::Null, &json!(-32700))
    );
    assert_eq!(tool_names(&answers[1]["result"]), TOOLS);
    // The last line has no line end, and still gets its answer.
    assert_eq!(answers[2]["id"], 2);
    assert_eq!(answers[2]["result"]["resultType"], "complete");

    // A result with line breaks in its text stays one line.
    let answers = exchange(
        &[modern(1, "tools/call", json!({"name": "events"}))],
        |_, _| Err(Error::Failed("line 1\nline 2\r\nline 3".to_owned())),
    );
    assert_eq!(answers.len(), 1);
    assert_eq!(
        answers[0]["result"]["content"][0]["text"],
        "line 1\nline 2\r\nline 3"
    );

    // Answers of the client and its notifications get no answer.
    let answers = exchange(
        &[
            json!({"jsonrpc": "2.0", "id": 7, "result": {}}),
            json!({"jsonrpc": "2.0", "id": 8, "error": {"code": -1, "message": "x"}}),
            json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 1}}),
        ],
        no_app,
    );
    assert_eq!(answers, Vec::<Value>::new());
    assert_eq!(exchange_text("", no_app), Vec::<Value>::new());
}

/// A folder for the files of one test.
fn temp_dir(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ubloxide-stdio-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn reaches_the_running_app_through_the_agent_file() {
    let dir = temp_dir("app");
    let path = dir.join("config").join(agent_file::FILE_NAME);
    let call = |tool: &str, args: &Value| agent_file::call(&path, tool, args);
    let status = modern(
        1,
        "tools/call",
        json!({"name": "receiver_status", "arguments": {}}),
    );
    let text_of = |answers: &[Value]| {
        assert_eq!(answers.len(), 1);
        let result = &answers[0]["result"];
        (
            result["isError"].as_bool().unwrap(),
            result["content"][0]["text"].as_str().unwrap().to_owned(),
        )
    };

    // No app: the tool list still works, and a call says what to do.
    let answers = exchange(&[modern(1, "tools/list", json!({}))], call);
    assert_eq!(tool_names(&answers[0]["result"]), TOOLS);
    assert_eq!(
        text_of(&exchange(std::slice::from_ref(&status), call)),
        (true, NOT_RUNNING.to_owned())
    );

    // The app starts: it opens a recording and writes the agent file.
    let handle = ReceiverHandle::spawn(
        ReceiverConfig::new(SourceSpec::File {
            path: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../testdata/run1/rx2_usbmodem21301.ubx"),
            speed: 1000.0,
            looping: false,
        }),
        || {},
    );
    while handle.snapshot().link.state != LinkState::Ended {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let roster = Roster::default();
    roster.set(vec![RosterEntry {
        label: handle.source().label(),
        source: handle.source().clone(),
        reader: handle.reader(),
    }]);
    let context = Context {
        roster,
        record_root: dir.join("recordings"),
        actions: None,
    };
    let token = AgentFile::new_token().unwrap();
    let server = Server::start(context.clone(), token.clone(), None).unwrap();
    let file = AgentFile {
        port: server.port(),
        token,
    };
    file.write(&path).unwrap();

    // rx2 of run1 at its end: 2438 UBX frames, by a separate Python scan.
    let (is_error, text) = text_of(&exchange(std::slice::from_ref(&status), call));
    assert!(!is_error, "{text}");
    let result: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(result["label"], "rx2_usbmodem21301.ubx");
    assert_eq!(result["health"]["ubx_frames"], 2438);
    assert_eq!(result["time"]["receiver_utc"], "2026-12-07T00:05:06Z");
    // The text of a tool error comes through as the tool wrote it.
    let bad = modern(
        2,
        "tools/call",
        json!({"name": "history", "arguments": {"metric": "speed"}}),
    );
    let (is_error, text) = text_of(&exchange(&[bad], call));
    assert!(
        is_error && text.starts_with("`metric` must be one of h_acc_m,"),
        "{text}"
    );

    // The app closes and another starts: a new port and a new token. The
    // command finds it with no restart, because it reads the file for
    // each call.
    drop(server);
    file.remove(&path);
    assert!(!path.exists());
    assert_eq!(
        text_of(&exchange(std::slice::from_ref(&status), call)).1,
        NOT_RUNNING
    );
    let second = AgentFile {
        port: Server::start(context.clone(), "second".to_owned(), None)
            .unwrap()
            .port(),
        token: "second".to_owned(),
    };
    // That server is gone already; only its file stays, as after a crash.
    second.write(&path).unwrap();
    assert_eq!(
        text_of(&exchange(std::slice::from_ref(&status), call)).1,
        NOT_RUNNING
    );
    let token = AgentFile::new_token().unwrap();
    let third = Server::start(context, token.clone(), None).unwrap();
    let third_file = AgentFile {
        port: third.port(),
        token,
    };
    third_file.write(&path).unwrap();
    assert!(!text_of(&exchange(std::slice::from_ref(&status), call)).0);
    // An old file must not remove the file of the app that runs now.
    file.remove(&path);
    second.remove(&path);
    assert_eq!(AgentFile::read(&path), Some(third_file));

    handle.close();
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_agent_file_holds_a_new_secret_that_only_the_user_can_read() {
    let dir = temp_dir("file");
    let path = dir.join(agent_file::FILE_NAME);
    assert_eq!(AgentFile::read(&path), None);

    // 256 bits as 64 hex characters, and new each time.
    let tokens: Vec<String> = (0..3).map(|_| AgentFile::new_token().unwrap()).collect();
    for token in &tokens {
        assert_eq!(token.len(), 64);
        assert!(token.bytes().all(|b| b.is_ascii_hexdigit()), "{token}");
    }
    assert!(tokens[0] != tokens[1] && tokens[1] != tokens[2] && tokens[0] != tokens[2]);

    let file = AgentFile {
        port: 49_152,
        token: tokens[0].clone(),
    };
    file.write(&path).unwrap();
    assert_eq!(AgentFile::read(&path), Some(file.clone()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "other users can read the token");
    }
    // A second write replaces the file and leaves no part file.
    let newer = AgentFile {
        port: 50_000,
        token: tokens[1].clone(),
    };
    newer.write(&path).unwrap();
    assert_eq!(AgentFile::read(&path), Some(newer));
    let names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, [agent_file::FILE_NAME]);

    // A file that is not what the app writes is no file.
    for text in [
        "",
        "{",
        "{\"port\":70000,\"token\":\"x\"}",
        "{\"port\":1}",
        "[1,2]",
    ] {
        std::fs::write(&path, text).unwrap();
        assert_eq!(AgentFile::read(&path), None, "{text}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
