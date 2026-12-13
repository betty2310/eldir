//! What an agent can make the app do, and the door to the app.
//!
//! A read tool makes its result on the thread of the call. An action is
//! different: the app must run it on its UI thread, with the function that
//! the button of the user already calls, so that the window shows what the
//! agent did. The tools of [`crate::tools`] check the arguments and make an
//! [`Action`]. The app gives a [`Host`], which carries the action to the UI
//! thread, asks the user when the setting says so, and returns the answer.

use std::fmt::Debug;
use std::time::Duration;

use gnss_link::tasks::reset::ResetKind;
use serde_json::Value;

/// How long the app waits for the user to answer its question about one
/// action. No answer is a refusal.
pub const ASK_WAIT: Duration = Duration::from_secs(60);

/// How long an action can take after the user allowed it. The longest is a
/// connect that must find the baud rate of a UART.
pub const RUN_WAIT: Duration = Duration::from_secs(30);

/// What an agent reads when the action tools are off.
pub const OFF: &str = "Agent actions are off in ubloxide, so nothing changed. Tell the user to set Settings > Agents > Agent actions to \"Ask me\" or \"Allow\" in the ubloxide window, then call again. The tools that only read still work.";

/// What an agent reads when the user clicked Deny.
pub const DENIED: &str = "The user denied this action in the ubloxide window, so nothing changed. Do not call it again unless the user asks for it.";

/// What an agent reads when the user did not answer in [`ASK_WAIT`].
pub const NO_ANSWER: &str = "ubloxide asked the user to allow this action, and the user did not answer in 60 seconds, so nothing changed. Tell the user to look at the ubloxide window, then call again.";

/// What an agent reads when the app shows the question of another action.
pub const BUSY: &str = "ubloxide still waits for the user to answer the question of an earlier action, so this one did not run. Call again after the user answered.";

/// What an agent reads when the app did not answer in time.
pub const NO_REPLY: &str = "ubloxide did not finish the action in time. Call `list_receivers` to see the state of the receivers before you call again.";

/// One open receiver, as the tool found it in the list of open receivers.
/// The app checks the label, because the user can close a receiver between
/// the call and the action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReceiverRef {
    /// The position in the list, from 0.
    pub index: usize,
    pub label: String,
}

impl ReceiverRef {
    /// The number that `list_receivers` gives this receiver.
    pub fn number(&self) -> usize {
        self.index + 1
    }
}

/// Where a new receiver is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Endpoint {
    /// With no baud rate, the app finds it first, which takes some seconds.
    Serial {
        port: String,
        baud: Option<u32>,
    },
    Tcp {
        address: String,
    },
}

impl Endpoint {
    /// The port name or the address.
    pub fn name(&self) -> &str {
        match self {
            Self::Serial { port, .. } => port,
            Self::Tcp { address } => address,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Opens a new receiver at each endpoint.
    Connect(Vec<Endpoint>),
    /// Turns on all messages of a live receiver, or restores the outputs
    /// that the app saved before it turned them on.
    SetMessages {
        receiver: ReceiverRef,
        all_on: bool,
    },
    StartRecording,
    StopRecording,
    /// Sends a cold, warm, or hot start to these live receivers.
    Restart {
        receivers: Vec<ReceiverRef>,
        kind: ResetKind,
    },
}

/// The app, as the action tools see it.
pub trait Host: Debug + Send + Sync {
    /// Runs one action in the app and waits for its result. The text of an
    /// error is for the agent: it says why nothing changed and what to do.
    fn run(&self, action: Action) -> Result<Value, String>;
}
