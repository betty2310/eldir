//! The file that tells `ubloxide mcp` where the running app listens.
//!
//! The app writes `agent.json` to its config folder when it starts its
//! link: the port and the token of this run. Only the user can read the
//! file, so only programs of the user can call the link. The command reads
//! the file for each call, so it finds the app again after a restart.
//!
//! [`Client`] is the side of the command: it sends each tool call to the
//! app of the file, and it tells that app which agent is connected.

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::link::{self, CallError, Session};
use crate::presence::AgentInfo;
use crate::stdio::Backend;
use crate::tools::Error;

pub const FILE_NAME: &str = "agent.json";

/// What an agent reads when the app does not answer.
pub const NOT_RUNNING: &str = "ubloxide is not running, or its agent link is off (Settings > Agents). Start ubloxide, then call again.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentFile {
    /// The port of the link on 127.0.0.1.
    pub port: u16,
    /// The secret that each connection sends first.
    pub token: String,
}

impl AgentFile {
    /// A new token of 256 bits from the random source of the system.
    pub fn new_token() -> io::Result<String> {
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).map_err(io::Error::other)?;
        Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
    }

    pub fn read(path: &Path) -> Option<Self> {
        let value: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        Some(Self {
            port: u16::try_from(value["port"].as_u64()?).ok()?,
            token: value["token"].as_str()?.to_owned(),
        })
    }

    /// Writes the file so that only the user can read it. A reader sees
    /// the old file or the new one, never a part.
    pub fn write(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut part = path.as_os_str().to_owned();
        part.push(format!(".{}.part", std::process::id()));
        let part = Path::new(&part);
        let _ = fs::remove_file(part);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        // On Windows the config folder is in the profile of the user,
        // which other users cannot read.
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let written = options.open(part).and_then(|mut file| {
            let text = json!({"port": self.port, "token": self.token}).to_string();
            file.write_all(text.as_bytes())
        });
        let moved = written.and_then(|()| fs::rename(part, path));
        if moved.is_err() {
            let _ = fs::remove_file(part);
        }
        moved
    }

    /// Removes the file when it is still the one this run wrote. A second
    /// app that started later has written its own.
    pub fn remove(&self, path: &Path) {
        if Self::read(path).as_ref() == Some(self) {
            let _ = fs::remove_file(path);
        }
    }
}

/// Calls one tool of the app that wrote the file at `path`. When the app
/// does not answer, the error says what the user must do.
pub fn call(path: &Path, tool: &str, args: &Value) -> Result<Value, Error> {
    call_app(AgentFile::read(path).as_ref(), tool, args)
}

fn call_app(file: Option<&AgentFile>, tool: &str, args: &Value) -> Result<Value, Error> {
    let Some(file) = file else {
        return Err(Error::Failed(NOT_RUNNING.to_owned()));
    };
    match link::call(file.port, &file.token, tool, args) {
        Ok(result) => result,
        Err(CallError::NotRunning(_)) => Err(Error::Failed(NOT_RUNNING.to_owned())),
        Err(CallError::Refused) => Err(Error::Failed(
            "ubloxide did not accept the call: the app that listens is not the one that wrote the agent file. Start ubloxide again, then call again.".to_owned(),
        )),
        Err(CallError::Io(error)) => Err(Error::Failed(format!(
            "The call did not get an answer from ubloxide ({error}). Call again."
        ))),
    }
}

/// What `ubloxide mcp` gives to [`crate::stdio::serve`]. It sends each tool
/// call to the app that wrote the file at `path`, and it keeps that app
/// informed that the agent is connected.
#[derive(Debug)]
pub struct Client {
    path: PathBuf,
    /// None before the agent sent its first request.
    agent: Option<AgentInfo>,
    /// The connection that shows the agent in the app, and the app that
    /// has it.
    session: Option<(AgentFile, Session)>,
}

impl Client {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            agent: None,
            session: None,
        }
    }

    /// Tells the app of `file` that the agent is here, unless that app
    /// knows it. An app that started after the agent thus learns of the
    /// agent with the next request. Each start of an app or of its link
    /// has a new token, so the same file is the same link.
    fn announce(&mut self, file: Option<&AgentFile>) {
        let Some(agent) = &self.agent else { return };
        let known = matches!((&self.session, file), (Some((app, _)), Some(file)) if app == file);
        if !known {
            // The old connection closes here, so an app that still has it
            // sees the agent leave.
            self.session = file.and_then(|file| {
                let session = Session::open(file.port, &file.token, agent).ok()?;
                Some((file.clone(), session))
            });
        }
    }
}

impl Backend for Client {
    fn agent(&mut self, agent: AgentInfo) {
        // A request with no name does not hide a name that the app shows.
        let same = match &self.agent {
            Some(known) => *known == agent || agent.name.is_none(),
            None => false,
        };
        if !same {
            self.agent = Some(agent);
            self.session = None;
        }
        self.announce(AgentFile::read(&self.path).as_ref());
    }

    fn call(&mut self, tool: &str, args: &Value) -> Result<Value, Error> {
        let file = AgentFile::read(&self.path);
        self.announce(file.as_ref());
        call_app(file.as_ref(), tool, args)
    }
}
