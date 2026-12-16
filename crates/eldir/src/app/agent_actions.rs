//! Runs the actions of an agent in the workspace: connect, set messages,
//! record, and restart. Each one calls the function that the button of the
//! user calls, so the window shows what the agent did.
//!
//! An action comes from the link thread as an [`agent::Request`]. With
//! Agent actions set to "Ask me", the workspace first asks the user in a
//! dialog. The user has 60 seconds; no answer is a refusal. One question
//! shows at a time, and an action that comes while it shows fails at once.
//!
//! The window also shows which agents are connected: a toast when one
//! connects, and a mark in the status bar until it leaves.

use gnss_link::source::serial::{self, BAUD_RATES};
use gnss_link::tasks::reset::ResetKind;
use gnss_link::{ReceiverConfig, SourceSpec};
use gnss_mcp::actions::{self, Action, Endpoint, ReceiverRef};
use gnss_mcp::presence::AgentInfo;
use gpui_kit::component::dialog::DialogId;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, IconName, Sizable as _, WindowExt as _, h_flex};
use gpui_kit::*;
use serde_json::{Value, json};

use super::workspace::Workspace;
use super::{connect, recording, reset, toasts};
use crate::agent::{self, ActionMode, Event, Reply, Request};

/// The agent actions of one workspace.
pub struct AgentActions {
    /// The action that waits for the answer of the user.
    question: Option<Question>,
    /// Takes the actions, and the agents that connect or leave, as they
    /// come from the link threads. It sleeps until one comes.
    _events: Task<()>,
}

struct Question {
    request: Request,
    dialog: DialogId,
    /// Refuses the action when the user does not answer in time.
    _no_answer: Task<()>,
}

impl AgentActions {
    pub fn new(
        events: async_channel::Receiver<Event>,
        window: &Window,
        cx: &mut Context<Workspace>,
    ) -> Self {
        let task = cx.spawn_in(window, async move |workspace, cx| {
            while let Ok(event) = events.recv().await {
                let handled = workspace.update_in(cx, |workspace, window, cx| match event {
                    Event::Action(request) => workspace.on_agent_request(request, window, cx),
                    Event::Presence(presence) => {
                        if let Some(agent) = agent::note_presence(presence, cx) {
                            workspace.show_agent_connected(&agent, cx);
                        }
                        // The mark in the status bar.
                        cx.notify();
                    }
                });
                if handled.is_err() {
                    return;
                }
            }
        });
        Self {
            question: None,
            _events: task,
        }
    }
}

/// What the dialog asks: one line that names the action, and one line that
/// says what it changes.
fn question_text(action: &Action) -> (String, &'static str) {
    let names = |receivers: &[ReceiverRef]| {
        let labels: Vec<&str> = receivers.iter().map(|r| r.label.as_str()).collect();
        labels.join(", ")
    };
    match action {
        Action::Connect(endpoints) => {
            let list: Vec<&str> = endpoints.iter().map(Endpoint::name).collect();
            let serial = endpoints
                .iter()
                .any(|endpoint| matches!(endpoint, Endpoint::Serial { .. }));
            (
                format!("An agent wants to connect to {}.", list.join(", ")),
                if serial {
                    "The app opens each one in a new tab and asks the receiver for its version. A serial port opens in one program at a time."
                } else {
                    "The app opens each one in a new tab and asks the receiver for its version."
                },
            )
        }
        Action::SetMessages {
            receiver,
            all_on: true,
        } => (
            format!(
                "An agent wants to turn on all messages of {}.",
                receiver.label
            ),
            "The receiver sends all UBX and NMEA messages until it restarts or you restore its outputs.",
        ),
        Action::SetMessages {
            receiver,
            all_on: false,
        } => (
            format!(
                "An agent wants to restore the output messages of {}.",
                receiver.label
            ),
            "The receiver gets back the outputs that it had before the app turned on all messages.",
        ),
        Action::StartRecording => (
            "An agent wants to start a recording.".to_owned(),
            "Each live receiver turns on all messages and records into a new session folder.",
        ),
        Action::StopRecording => (
            "An agent wants to stop the recording.".to_owned(),
            "The files of all receivers close.",
        ),
        Action::Restart { receivers, kind } => (
            format!(
                "An agent wants to send a {} to {}.",
                kind.label().to_lowercase(),
                names(receivers)
            ),
            match kind {
                ResetKind::Cold => {
                    "The receiver restarts and loses its fix. A cold start clears ephemeris, almanac, position, and time."
                }
                ResetKind::Warm => {
                    "The receiver restarts and loses its fix. A warm start clears the ephemeris."
                }
                ResetKind::Hot => {
                    "The receiver restarts and loses its fix. A hot start keeps all navigation data."
                }
            },
        ),
    }
}

/// The title of the toast that shows an action of an agent.
const TOAST_TITLE: &str = "Agent action";

/// What the toast says when an agent connects: who it is, and what the
/// setting lets it do.
fn connected_text(agent: &AgentInfo, mode: ActionMode) -> String {
    let name = agent.label();
    match mode {
        ActionMode::Off => {
            format!("{name} can read the open receivers. Agent actions are off.")
        }
        ActionMode::Ask => format!(
            "{name} can read the open receivers. The app asks you before the agent changes something."
        ),
        ActionMode::Allow => format!(
            "{name} can read the open receivers. It can also connect, record, set messages, and restart receivers with no question."
        ),
    }
}

/// The mark in the status bar while an agent is connected: its name, or
/// how many there are. The tooltip names each one.
pub fn status_mark(cx: &App) -> Option<Stateful<Div>> {
    let agents: Vec<&AgentInfo> = agent::connected(cx).collect();
    let text = match agents.as_slice() {
        [] => return None,
        [agent] => agent.label().to_owned(),
        agents => format!("{} agents", agents.len()),
    };
    let names: Vec<String> = agents
        .iter()
        .map(|agent| match &agent.version {
            Some(version) => format!("{} {version}", agent.label()),
            None => agent.label().to_owned(),
        })
        .collect();
    let tip = format!("Connected agents: {}", names.join(", "));
    Some(
        h_flex()
            .id("status-agents")
            .flex_shrink_0()
            .gap_1()
            .child(Icon::new(IconName::Bot).xsmall())
            .child(text)
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)),
    )
}

impl Workspace {
    /// The question that shows now.
    fn agent_question(&mut self) -> &mut Option<Question> {
        let actions = self.agent_actions.as_mut();
        &mut actions.expect("the workspace made it").question
    }

    fn show_agent_connected(&mut self, agent: &AgentInfo, cx: &App) {
        let mode = agent::action_mode(cx);
        let text = connected_text(agent, mode);
        // An agent that can act with no question is worth a second look.
        self.toast(match mode {
            ActionMode::Allow => toasts::warning("Agent connected", text),
            ActionMode::Off | ActionMode::Ask => toasts::info("Agent connected", text),
        });
    }

    /// Runs the action, or asks the user first when the setting says so.
    fn on_agent_request(&mut self, request: Request, window: &mut Window, cx: &mut Context<Self>) {
        // An action that cannot work fails with no question.
        if let Err(why) = self.agent_check(&request.action, cx) {
            return request.reply.send(Err(why));
        }
        match agent::action_mode(cx) {
            // The user turned the actions off after the tool call started.
            ActionMode::Off => request.reply.send(Err(actions::OFF.to_owned())),
            ActionMode::Allow => self.run_agent_action(request, window, cx),
            ActionMode::Ask if self.agent_question().is_some() => {
                request.reply.send(Err(actions::BUSY.to_owned()));
            }
            ActionMode::Ask => self.ask_about(request, window, cx),
        }
    }

    fn ask_about(&mut self, request: Request, window: &mut Window, cx: &mut Context<Self>) {
        let (what, effect) = question_text(&request.action);
        let workspace = cx.entity().downgrade();
        let dialog = window.open_alert_dialog(cx, move |alert, _, _| {
            let answer = |allow: bool| {
                let workspace = workspace.clone();
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    let _ = workspace.update(cx, |this, cx| this.answer_agent(allow, window, cx));
                    true
                }
            };
            alert
                .confirm()
                .title("Allow this agent action?")
                .description(format!("{what} {effect}"))
                .ok_text("Allow")
                .cancel_text("Deny")
                .on_ok(answer(true))
                .on_cancel(answer(false))
        });
        let no_answer = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(actions::ASK_WAIT).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(question) = this.agent_question().take() {
                    window.close_dialog_by_id(question.dialog, cx);
                    question
                        .request
                        .reply
                        .send(Err(actions::NO_ANSWER.to_owned()));
                }
            });
        });
        *self.agent_question() = Some(Question {
            request,
            dialog,
            _no_answer: no_answer,
        });
    }

    /// The user clicked Allow or Deny. Escape is Deny.
    fn answer_agent(&mut self, allow: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(question) = self.agent_question().take() else {
            return;
        };
        if allow {
            self.run_agent_action(question.request, window, cx);
        } else {
            question.request.reply.send(Err(actions::DENIED.to_owned()));
        }
    }

    fn run_agent_action(&mut self, request: Request, window: &mut Window, cx: &mut Context<Self>) {
        let Request { action, reply } = request;
        // The receivers can change while the question shows.
        if let Err(why) = self.agent_check(&action, cx) {
            return reply.send(Err(why));
        }
        let result = match action {
            Action::Connect(endpoints) => return self.agent_connect(endpoints, reply, window, cx),
            Action::SetMessages { receiver, all_on } => {
                self.agent_set_messages(&receiver, all_on, cx)
            }
            Action::StartRecording => self.agent_start_recording(cx),
            Action::StopRecording => self.agent_stop_recording(cx),
            Action::Restart { receivers, kind } => self.agent_restart(&receivers, kind, cx),
        };
        reply.send(result);
        cx.notify();
    }

    /// Why the action cannot work now, with what the agent can do.
    fn agent_check(&self, action: &Action, cx: &App) -> Result<(), String> {
        let recording = recording::is_recording(&self.receivers(), cx);
        match action {
            Action::Connect(_) => Ok(()),
            Action::SetMessages { receiver, all_on } => {
                let ix = self.agent_receiver(receiver, cx)?;
                let saved = self
                    .setup(ix)
                    .is_some_and(|setup| setup.read(cx).has_saved());
                if *all_on || saved {
                    Ok(())
                } else {
                    Err(format!(
                        "The app has no saved outputs for receiver {} ({}), so nothing changed. `restore` works only after `all_on` or a recording in this run of the app.",
                        receiver.number(),
                        receiver.label
                    ))
                }
            }
            Action::StartRecording if recording => {
                Err("A recording already runs, so nothing changed.".to_owned())
            }
            Action::StartRecording => {
                let live = self
                    .receivers()
                    .iter()
                    .any(|r| r.read(cx).source().is_live());
                if live {
                    Ok(())
                } else {
                    Err("No live receiver is open, so nothing changed.".to_owned())
                }
            }
            Action::StopRecording if recording => Ok(()),
            Action::StopRecording => Err("No recording runs, so nothing changed.".to_owned()),
            // All or none: a restart of some of the receivers is not what
            // the agent asked for.
            Action::Restart { receivers, .. } => receivers
                .iter()
                .try_for_each(|receiver| self.agent_receiver(receiver, cx).map(|_| ())),
        }
    }

    /// The position of the receiver, when it is still the open, live
    /// receiver that the tool call named. The user can close a receiver
    /// while the question shows.
    fn agent_receiver(&self, receiver: &ReceiverRef, cx: &App) -> Result<usize, String> {
        let open = self.receivers();
        let found = open.get(receiver.index).map(|entity| entity.read(cx));
        match found {
            Some(found) if found.label() == receiver.label && found.source().is_live() => {
                Ok(receiver.index)
            }
            _ => Err(format!(
                "Receiver {} ({}) is not open any more, so nothing changed. Call `list_receivers` for the open receivers.",
                receiver.number(),
                receiver.label
            )),
        }
    }

    /// Opens each endpoint in a new tab, in the order of the call. For a
    /// serial port with no baud rate it first finds the rate on a thread.
    fn agent_connect(
        &mut self,
        endpoints: Vec<Endpoint>,
        reply: Reply,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.spawn_in(window, async move |this, cx| {
            let (mut connected, mut failed) = (Vec::new(), Vec::new());
            for endpoint in endpoints {
                let source = match endpoint {
                    Endpoint::Tcp { address } => Ok(SourceSpec::Tcp { address }),
                    Endpoint::Serial {
                        port,
                        baud: Some(baud),
                    } => Ok(SourceSpec::Serial { port, baud }),
                    Endpoint::Serial { port, baud: None } => {
                        let probing = port.clone();
                        let probe =
                            connect::off_thread(move || serial::detect_baud(&probing, &BAUD_RATES));
                        match probe.recv().await {
                            Ok(Ok(probe)) => Ok(SourceSpec::Serial {
                                port,
                                baud: probe.baud,
                            }),
                            Ok(Err(error)) => Err((port, error.to_string())),
                            Err(_) => Err((port, "The search for the baud rate stopped.".into())),
                        }
                    }
                };
                match source {
                    Ok(source) => {
                        let opened = this.update(cx, |this, cx| {
                            let text = match &source {
                                SourceSpec::Serial { port, baud } => {
                                    format!("serial {port} at {baud} baud")
                                }
                                other => format!("tcp {}", other.label()),
                            };
                            this.add(ReceiverConfig::new(source), cx);
                            let number = this.receivers().len();
                            let label = this.receivers()[number - 1].read(cx).label();
                            this.toast(toasts::info(TOAST_TITLE, format!("Connected {label}.")));
                            json!({"receiver": number, "label": label.as_ref(), "source": text})
                        });
                        match opened {
                            Ok(row) => connected.push(row),
                            // The window closed.
                            Err(_) => return,
                        }
                    }
                    Err((port, why)) => failed.push(json!({"port": port, "why": why})),
                }
            }
            let mut result = json!({ "connected": connected });
            if !failed.is_empty() {
                result["not_connected"] = failed.into();
            }
            reply.send(Ok(result));
        })
        .detach();
    }

    fn agent_set_messages(
        &mut self,
        receiver: &ReceiverRef,
        all_on: bool,
        cx: &mut Context<Self>,
    ) -> Result<Value, String> {
        let ix = self.agent_receiver(receiver, cx)?;
        let setup = self.setup(ix).ok_or(actions::NO_REPLY)?.read(cx);
        let sent = if all_on {
            setup.all_messages_on(cx);
            "all_on"
        } else {
            setup.restore(cx);
            "restore"
        };
        let what = if all_on {
            "Turns on all messages of"
        } else {
            "Restores the output messages of"
        };
        self.toast(toasts::info(
            TOAST_TITLE,
            format!("{what} {}.", receiver.label),
        ));
        Ok(json!({"receiver": receiver.number(), "label": receiver.label, "sent": sent}))
    }

    fn agent_start_recording(&mut self, cx: &mut Context<Self>) -> Result<Value, String> {
        let receivers = self.receivers();
        let live: Vec<Value> = receivers
            .iter()
            .enumerate()
            .filter(|(_, receiver)| receiver.read(cx).source().is_live())
            .map(|(ix, receiver)| json!({"receiver": ix + 1, "label": receiver.read(cx).label().as_ref()}))
            .collect();
        // A restart is an action of its own that the user approves, so the
        // recording of an agent sends none.
        self.toggle_recording(false, cx);
        Ok(json!({"recording": "starting", "receivers": live}))
    }

    fn agent_stop_recording(&mut self, cx: &mut Context<Self>) -> Result<Value, String> {
        let receivers = self.receivers();
        let files: Vec<Value> = receivers
            .iter()
            .filter_map(|receiver| {
                let recording = receiver.read(cx).link().recording.clone()?;
                Some(json!({
                    "file": recording.path.display().to_string(),
                    "bytes": recording.bytes,
                }))
            })
            .collect();
        self.toggle_recording(false, cx);
        Ok(json!({"recording": "stopped", "files": files}))
    }

    fn agent_restart(
        &mut self,
        receivers: &[ReceiverRef],
        kind: ResetKind,
        cx: &mut Context<Self>,
    ) -> Result<Value, String> {
        let positions = receivers
            .iter()
            .map(|receiver| self.agent_receiver(receiver, cx))
            .collect::<Result<Vec<usize>, String>>()?;
        for ix in positions {
            self.reset_receivers(Some(ix), kind, cx);
        }
        let rows: Vec<Value> = receivers
            .iter()
            .map(|receiver| json!({"receiver": receiver.number(), "label": receiver.label}))
            .collect();
        let labels: Vec<&str> = receivers.iter().map(|r| r.label.as_str()).collect();
        self.toast(toasts::info(
            TOAST_TITLE,
            format!(
                "{} sent to {}. {}.",
                kind.label(),
                labels.join(", "),
                reset::clears(kind)
            ),
        ));
        Ok(json!({"restart": kind.key(), "sent_to": rows}))
    }
}

#[cfg(test)]
mod tests {
    use gnss_link::tasks::reset::ResetKind;
    use gnss_mcp::actions::{Action, Endpoint, ReceiverRef};

    use super::question_text;

    fn receiver(index: usize, label: &str) -> ReceiverRef {
        ReceiverRef {
            index,
            label: label.to_owned(),
        }
    }

    #[test]
    fn the_question_names_the_receivers_and_what_the_user_loses() {
        let (what, effect) = question_text(&Action::Restart {
            receivers: vec![receiver(0, "COM5"), receiver(2, "COM7")],
            kind: ResetKind::Cold,
        });
        assert_eq!(what, "An agent wants to send a cold start to COM5, COM7.");
        assert!(effect.contains("loses its fix") && effect.contains("almanac"));

        let (_, hot) = question_text(&Action::Restart {
            receivers: vec![receiver(0, "COM5")],
            kind: ResetKind::Hot,
        });
        assert!(hot.contains("keeps all navigation data"), "{hot}");

        let (what, effect) = question_text(&Action::Connect(vec![
            Endpoint::Serial {
                port: "COM5".into(),
                baud: Some(115_200),
            },
            Endpoint::Tcp {
                address: "10.0.0.2:2101".into(),
            },
        ]));
        assert_eq!(what, "An agent wants to connect to COM5, 10.0.0.2:2101.");
        assert!(effect.contains("one program at a time"));
        let (_, tcp_only) = question_text(&Action::Connect(vec![Endpoint::Tcp {
            address: "10.0.0.2:2101".into(),
        }]));
        assert!(!tcp_only.contains("serial"), "{tcp_only}");

        let (on, _) = question_text(&Action::SetMessages {
            receiver: receiver(1, "COM7"),
            all_on: true,
        });
        let (restore, _) = question_text(&Action::SetMessages {
            receiver: receiver(1, "COM7"),
            all_on: false,
        });
        assert!(on.contains("turn on all messages of COM7"), "{on}");
        assert!(restore.contains("restore the output messages of COM7"));
    }
}
