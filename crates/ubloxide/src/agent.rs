//! The agent slice in the app. `docs/ARCHITECTURE.md` shows the path of a
//! call ("How an agent reads a receiver").
//!
//! - The app starts the link of `gnss-mcp` and writes the agent file, so
//!   that a tool call can read the open receivers.
//! - `ubloxide mcp` is the command that an agent starts. It opens no
//!   window: it speaks MCP on stdin and stdout and sends each tool call to
//!   the app that wrote the agent file.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gnss_link::Roster;
use gnss_mcp::agent_file::{self, AgentFile};
use gnss_mcp::link::Server;
use gnss_mcp::tools::Error;
use gnss_mcp::{Context, stdio};
use gpui_kit::{App, Global};
use serde_json::json;

use crate::settings;

/// The first argument of the command that an agent starts.
pub const COMMAND: &str = "mcp";

/// The name of the server in the config of an agent.
const SERVER_NAME: &str = "ubloxide";

fn file_path() -> Option<PathBuf> {
    Some(settings::folder()?.join(agent_file::FILE_NAME))
}

/// The agent file of a measurement run. It is in the temp folder, so that
/// `ubloxide mcp` still finds the app that the user runs.
fn measurement_file_path() -> PathBuf {
    let name = format!("ubloxide-measurement-{}-agent.json", std::process::id());
    std::env::temp_dir().join(name)
}

/// Runs `ubloxide mcp` until the agent closes stdin. It reads the agent
/// file for each call, so it finds an app that started after it.
pub fn serve_stdio() -> io::Result<()> {
    let path = file_path();
    let call = |tool: &str, args: &serde_json::Value| {
        match &path {
        Some(path) => agent_file::call(path, tool, args),
        None => Err(Error::Failed(
            "ubloxide mcp cannot find the config folder of the user, so it cannot find the app. Start it as the user who runs ubloxide.".to_owned(),
        )),
    }
    };
    stdio::serve(io::stdin().lock(), io::stdout().lock(), call)
}

/// What Settings shows for the link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Off,
    On,
    /// The link is on but did not start, and why.
    Failed(String),
}

/// The link of this run. The workspace makes it; Settings turns it on and
/// off.
struct AgentLink {
    context: Context,
    /// Where the agent file goes. None when the user has no config folder.
    path: Option<PathBuf>,
    /// False in a measurement run, which keeps the choices of the user as
    /// they are.
    saves: bool,
    on: bool,
    running: Option<Running>,
    problem: Option<String>,
    /// How long the start of the link took when the app started.
    start_cost: Duration,
}

impl Global for AgentLink {}

/// The open port and the file that names it. Drop it to close both.
struct Running {
    file: AgentFile,
    path: PathBuf,
    _server: Server,
}

impl Running {
    fn start(context: &Context, path: Option<&Path>) -> io::Result<Self> {
        let path = path.ok_or(io::ErrorKind::NotFound)?.to_owned();
        let token = AgentFile::new_token()?;
        let server = Server::start(context.clone(), token.clone())?;
        let file = AgentFile {
            port: server.port(),
            token,
        };
        file.write(&path)?;
        Ok(Self {
            file,
            path,
            _server: server,
        })
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.file.remove(&self.path);
    }
}

impl AgentLink {
    /// Makes the link agree with `on`.
    fn apply(&mut self) {
        // The old port closes before a new one opens.
        self.running = None;
        self.problem = None;
        if self.on {
            match Running::start(&self.context, self.path.as_deref()) {
                Ok(running) => self.running = Some(running),
                Err(error) => self.problem = Some(error.to_string()),
            }
        }
    }
}

/// Starts the link when the user did not turn it off.
///
/// A measurement run starts it too, so that the proof measures the app as
/// the user runs it: the start of the link is in the startup time, and its
/// thread is in the idle CPU. Such a run reads and writes no settings, and
/// its agent file is in the temp folder.
pub fn init(roster: Roster, record_root: PathBuf, measurement: bool, cx: &mut App) {
    let on = measurement
        || settings::load_agents().unwrap_or_default()["link"]
            .as_bool()
            .unwrap_or(true);
    let mut link = AgentLink {
        context: Context {
            roster,
            record_root,
        },
        path: if measurement {
            Some(measurement_file_path())
        } else {
            file_path()
        },
        saves: !measurement,
        on,
        running: None,
        problem: None,
        start_cost: Duration::ZERO,
    };
    let start = Instant::now();
    link.apply();
    link.start_cost = start.elapsed();
    cx.set_global(link);
    // The file must not name a port that is closed.
    cx.on_app_quit(|cx| {
        cx.global_mut::<AgentLink>().running = None;
        async {}
    })
    .detach();
}

/// How long the start of the link took when the app started: the token,
/// the port, the thread, and the agent file. It is a part of the startup
/// time, so the measurement reports it.
pub fn start_cost(cx: &App) -> Option<Duration> {
    Some(cx.try_global::<AgentLink>()?.start_cost)
}

/// None before the workspace started the link.
pub fn status(cx: &App) -> Option<Status> {
    let link = cx.try_global::<AgentLink>()?;
    Some(match (&link.problem, link.on) {
        (Some(problem), _) => Status::Failed(problem.clone()),
        (None, true) => Status::On,
        (None, false) => Status::Off,
    })
}

/// Turns the link on or off, and keeps the choice for the next run.
pub fn set_on(on: bool, cx: &mut App) {
    if !cx.has_global::<AgentLink>() {
        return;
    }
    let link = cx.global_mut::<AgentLink>();
    link.on = on;
    link.apply();
    if link.saves {
        let _ = settings::save_agents(json!({ "link": on }));
    }
}

/// How the user adds this app to an agent: the name of the agent, and the
/// text to copy.
pub fn setups() -> Vec<(&'static str, String)> {
    // The agent starts the same program that runs now.
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from(SERVER_NAME));
    setups_for(&exe, cfg!(windows))
}

fn setups_for(exe: &Path, windows: bool) -> Vec<(&'static str, String)> {
    let exe = exe.to_string_lossy();
    let word = shell_word(&exe, windows);
    let config = json!({
        "mcpServers": { SERVER_NAME: { "command": exe, "args": [COMMAND] } }
    });
    vec![
        (
            "Amp",
            format!("amp mcp add {SERVER_NAME} -- {word} {COMMAND}"),
        ),
        (
            // User scope: the server is not part of one project.
            "Claude",
            format!("claude mcp add --scope user {SERVER_NAME} -- {word} {COMMAND}"),
        ),
        ("Other", format!("{config:#}")),
    ]
}

/// `text` as one word of a command line. Quotes go around a path that a
/// shell splits or changes, such as one with a space.
fn shell_word(text: &str, windows: bool) -> String {
    let plain = |c: char| c.is_alphanumeric() || "/\\:._-+@".contains(c);
    if !text.is_empty() && text.chars().all(plain) {
        text.to_owned()
    } else if windows {
        // A Windows path cannot have a double quote.
        format!("\"{text}\"")
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::{Value, json};

    use super::setups_for;

    #[test]
    fn the_setup_lines_start_this_program_with_mcp() {
        let lines = setups_for(Path::new("/opt/ubloxide/ubloxide"), false);
        assert_eq!(
            lines[0],
            (
                "Amp",
                "amp mcp add ubloxide -- /opt/ubloxide/ubloxide mcp".to_owned()
            )
        );
        assert_eq!(
            lines[1].1,
            "claude mcp add --scope user ubloxide -- /opt/ubloxide/ubloxide mcp"
        );
        let config: Value = serde_json::from_str(&lines[2].1).unwrap();
        assert_eq!(
            config,
            json!({"mcpServers": {"ubloxide": {
                "command": "/opt/ubloxide/ubloxide", "args": ["mcp"]
            }}})
        );
    }

    #[test]
    fn a_path_that_a_shell_splits_is_one_quoted_word() {
        let windows = setups_for(Path::new(r"C:\Program Files\ubloxide\ubloxide.exe"), true);
        assert_eq!(
            windows[0].1,
            r#"amp mcp add ubloxide -- "C:\Program Files\ubloxide\ubloxide.exe" mcp"#
        );
        // JSON has its own escapes and no shell quotes.
        let config: Value = serde_json::from_str(&windows[2].1).unwrap();
        assert_eq!(
            config["mcpServers"]["ubloxide"]["command"],
            r"C:\Program Files\ubloxide\ubloxide.exe"
        );

        let unix = setups_for(Path::new("/home/o'neil/my apps/ubloxide"), false);
        assert_eq!(
            unix[0].1,
            r"amp mcp add ubloxide -- '/home/o'\''neil/my apps/ubloxide' mcp"
        );
        let plain = setups_for(Path::new(r"C:\Users\betty\ubloxide.exe"), true);
        assert_eq!(
            plain[0].1,
            r"amp mcp add ubloxide -- C:\Users\betty\ubloxide.exe mcp"
        );
    }
}
