//! The agent slice in the app. `docs/ARCHITECTURE.md` shows the path of a
//! call ("How an agent reads and operates a receiver").
//!
//! - The app starts the link of `gnss-mcp` and writes the agent file, so
//!   that a tool call can read the open receivers.
//! - `ubloxide mcp` is the command that an agent starts. It opens no
//!   window: it speaks MCP on stdin and stdout and sends each tool call to
//!   the app that wrote the agent file.
//! - An action of an agent, such as a restart, goes from the link thread
//!   to the workspace as a [`Request`]. `app/agent_actions.rs` runs it on
//!   the UI thread, after the user allowed it.
//! - An agent that connects or leaves goes the same way as a
//!   [`Presence`], so that the window shows who is connected.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use gnss_link::Roster;
use gnss_mcp::actions::{self, Action, Host};
use gnss_mcp::agent_file::{self, AgentFile, Client};
use gnss_mcp::link::Server;
use gnss_mcp::presence::{AgentInfo, Presence, Watch};
use gnss_mcp::tools::Error;
use gnss_mcp::{Context, stdio};
use gpui_kit::{App, Global};
use serde_json::{Value, json};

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
/// file for each call, so it finds an app that started after it, and it
/// tells that app which agent is connected.
pub fn serve_stdio() -> io::Result<()> {
    let (input, output) = (io::stdin().lock(), io::stdout().lock());
    match file_path() {
        Some(path) => stdio::serve(input, output, Client::new(path)),
        None => stdio::serve(input, output, |_: &str, _: &Value| {
            Err(Error::Failed(
                "ubloxide mcp cannot find the config folder of the user, so it cannot find the app. Start it as the user who runs ubloxide.".to_owned(),
            ))
        }),
    }
}

/// What Settings shows for the link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Off,
    On,
    /// The link is on but did not start, and why.
    Failed(String),
}

/// Whether an agent can change something: connect a receiver, set its
/// messages, record, or restart it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ActionMode {
    /// Each action call fails and says how the user turns the actions on.
    #[default]
    Off,
    /// The app asks the user to allow each action.
    Ask,
    /// Each action runs with no question, until the app closes.
    Allow,
}

impl ActionMode {
    pub const ALL: [Self; 3] = [Self::Off, Self::Ask, Self::Allow];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Ask => "Ask me",
            Self::Allow => "Allow",
        }
    }

    /// The text in the settings file. `Allow` does not last from one run
    /// to the next: an app that starts must not act with no question
    /// because of a choice of last week.
    fn saved_key(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Ask | Self::Allow => "ask",
        }
    }

    fn from_saved(key: Option<&str>) -> Self {
        match key {
            Some("ask") => Self::Ask,
            _ => Self::Off,
        }
    }

    fn from_u8(value: u8) -> Self {
        Self::ALL
            .into_iter()
            .find(|mode| *mode as u8 == value)
            .unwrap_or_default()
    }
}

/// Where the result of one action goes: back to the tool call that waits
/// on the link thread.
pub struct Reply(mpsc::SyncSender<Result<Value, String>>);

impl Reply {
    /// The text of an error is for the agent.
    pub fn send(self, result: Result<Value, String>) {
        // The call gave up when nobody listens.
        let _ = self.0.try_send(result);
    }
}

/// One action of an agent, on its way to the workspace.
pub struct Request {
    pub action: Action,
    pub reply: Reply,
}

/// What the link threads send to the workspace.
pub enum Event {
    Action(Request),
    Presence(Presence),
}

/// The app, as the action tools see it from the link thread.
#[derive(Debug)]
struct AppHost {
    mode: Arc<AtomicU8>,
    events: async_channel::Sender<Event>,
}

impl Host for AppHost {
    fn run(&self, action: Action) -> Result<Value, String> {
        if ActionMode::from_u8(self.mode.load(Ordering::Relaxed)) == ActionMode::Off {
            return Err(actions::OFF.to_owned());
        }
        let (reply, answer) = mpsc::sync_channel(1);
        let request = Request {
            action,
            reply: Reply(reply),
        };
        // The workspace is gone while the app quits.
        if self.events.send_blocking(Event::Action(request)).is_err() {
            return Err(actions::NO_REPLY.to_owned());
        }
        answer
            .recv_timeout(actions::ASK_WAIT + actions::RUN_WAIT)
            .unwrap_or_else(|_| Err(actions::NO_REPLY.to_owned()))
    }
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
    /// The [`ActionMode`], which the link thread reads too.
    actions: Arc<AtomicU8>,
    /// Sends each agent that connects or leaves to the workspace.
    watch: Watch,
    /// The agents that are connected now, each with its number.
    agents: Vec<(u64, AgentInfo)>,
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
    fn start(context: &Context, path: Option<&Path>, watch: &Watch) -> io::Result<Self> {
        let path = path.ok_or(io::ErrorKind::NotFound)?.to_owned();
        let token = AgentFile::new_token()?;
        let server = Server::start(context.clone(), token.clone(), Some(watch.clone()))?;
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
            match Running::start(&self.context, self.path.as_deref(), &self.watch) {
                Ok(running) => self.running = Some(running),
                Err(error) => self.problem = Some(error.to_string()),
            }
        }
    }

    fn action_mode(&self) -> ActionMode {
        ActionMode::from_u8(self.actions.load(Ordering::Relaxed))
    }

    /// Keeps the choices for the next run. A failure only loses them, so
    /// it has no report.
    fn save(&self) {
        if self.saves {
            let _ = settings::save_agents(json!({
                "link": self.on,
                "actions": self.action_mode().saved_key(),
            }));
        }
    }
}

/// Starts the link when the user did not turn it off.
///
/// A measurement run starts it too, so that the proof measures the app as
/// the user runs it: the start of the link is in the startup time, and its
/// thread is in the idle CPU. Such a run reads and writes no settings, and
/// its agent file is in the temp folder.
///
/// Returns the actions of agents, and the agents that connect or leave, as
/// they come. The workspace runs and shows them.
pub fn init(
    roster: Roster,
    record_root: PathBuf,
    measurement: bool,
    cx: &mut App,
) -> async_channel::Receiver<Event> {
    let saved = if measurement {
        Value::Null
    } else {
        settings::load_agents().unwrap_or_default()
    };
    let on = saved["link"].as_bool().unwrap_or(true);
    let mode = ActionMode::from_saved(saved["actions"].as_str());
    let actions = Arc::new(AtomicU8::new(mode as u8));
    let (events, incoming) = async_channel::unbounded();
    let watch: Watch = Arc::new({
        let events = events.clone();
        move |presence| {
            // The channel has no limit, so this does not wait. The
            // workspace is gone while the app quits.
            let _ = events.send_blocking(Event::Presence(presence));
        }
    });
    let host = AppHost {
        mode: actions.clone(),
        events,
    };
    let mut link = AgentLink {
        context: Context {
            roster,
            record_root,
            actions: Some(Arc::new(host)),
        },
        path: if measurement {
            Some(measurement_file_path())
        } else {
            file_path()
        },
        saves: !measurement,
        on,
        actions,
        watch,
        agents: Vec::new(),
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
    incoming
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
    link.save();
}

/// Off before the workspace started the link.
pub fn action_mode(cx: &App) -> ActionMode {
    cx.try_global::<AgentLink>()
        .map_or(ActionMode::Off, AgentLink::action_mode)
}

/// Sets whether an agent can change something. The next action call sees
/// the new value.
pub fn set_action_mode(mode: ActionMode, cx: &mut App) {
    if let Some(link) = cx.try_global::<AgentLink>() {
        link.actions.store(mode as u8, Ordering::Relaxed);
        link.save();
    }
}

/// Keeps the list of the connected agents current. Returns the agent that
/// connected, which the workspace then shows.
pub fn note_presence(presence: Presence, cx: &mut App) -> Option<AgentInfo> {
    if !cx.has_global::<AgentLink>() {
        return None;
    }
    let agents = &mut cx.global_mut::<AgentLink>().agents;
    match presence {
        Presence::Joined { id, agent } => {
            agents.push((id, agent.clone()));
            Some(agent)
        }
        Presence::Left { id } => {
            agents.retain(|(connected, _)| *connected != id);
            None
        }
    }
}

/// The agents that are connected now, in the order in which they came.
pub fn connected(cx: &App) -> impl Iterator<Item = &AgentInfo> {
    let link = cx.try_global::<AgentLink>();
    link.into_iter()
        .flat_map(|link| link.agents.iter().map(|(_, agent)| agent))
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
