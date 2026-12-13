//! The toasts at the bottom right of the window. Each one shows the result
//! of one action in full: the end of a task of a receiver, such as "Turn on
//! all messages", the first fix after a restart, a failed command or
//! recording, and the actions for all receivers. The status bar keeps the
//! lasting state of the receiver on screen. A success hides after 5 s, and
//! an error stays until the user closes it.

use std::collections::HashMap;
use std::time::Duration;

use gnss_link::Snapshot;
use gnss_link::task::TaskState;
use gnss_link::tasks::reset::ResetKind;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Theme, WindowExt as _};
use gpui_kit::*;

use super::reset::{self, Phase};
use super::tab::OpenReceiver;
use super::{connect, status_bar};

/// The task whose result also has the summary of the message setup.
const ALL_MESSAGES_ON: &str = "Turn on all messages";

/// Puts the toasts above the status bar at the right, where the results of
/// the tasks were before.
pub fn init(cx: &mut App) {
    let settings = &mut Theme::global_mut(cx).notification;
    settings.placement = Anchor::BottomRight;
    settings.margins.bottom = status_bar::HEIGHT + px(12.);
}

pub fn info(title: impl Into<SharedString>, message: impl Into<SharedString>) -> Notification {
    Notification::info(message).title(title)
}

pub fn success(title: impl Into<SharedString>, message: impl Into<SharedString>) -> Notification {
    Notification::success(message).title(title)
}

pub fn warning(title: impl Into<SharedString>, message: impl Into<SharedString>) -> Notification {
    Notification::warning(message).title(title)
}

/// An error stays until the user closes it.
pub fn error(title: impl Into<SharedString>, message: impl Into<SharedString>) -> Notification {
    Notification::error(message).title(title).autohide(false)
}

#[derive(Default)]
pub struct Toasts {
    /// What each open receiver already showed.
    seen: HashMap<EntityId, Seen>,
    /// Toasts that wait for the next frame, which has the window.
    pending: Vec<Notification>,
}

#[derive(Default)]
struct Seen {
    /// The run of each task whose end has a toast.
    runs: HashMap<&'static str, u64>,
    recording_error: Option<String>,
    send_error: Option<String>,
}

/// How a task ended.
#[derive(Clone, Debug, PartialEq)]
enum Ended {
    Done,
    Failed(String),
    /// A restart found its first fix after this time.
    FirstFix(Duration),
}

impl Toasts {
    /// Shows `note` in the next frame.
    pub fn push(&mut self, note: Notification) {
        self.pending.push(note);
    }

    /// Shows a toast for each task of the open receivers that ended, and
    /// for each new error, since the last call. Each frame calls it, so it
    /// only compares run numbers and texts.
    pub fn show(&mut self, open: &[OpenReceiver], window: &Window, cx: &mut App) {
        self.seen
            .retain(|id, _| open.iter().any(|tab| tab.receiver().entity_id() == *id));
        for tab in open {
            let seen = self.seen.entry(tab.receiver().entity_id()).or_default();
            let receiver = tab.receiver().read(cx);
            let snapshot = receiver.snapshot();
            let label = receiver.label();
            for (name, end) in ended(snapshot, &mut seen.runs) {
                let title = format!("{name} · {label}");
                let note = match end {
                    Ended::Done => success(title, done_text(name, tab, cx)),
                    Ended::Failed(why) => error(title, with_setup(name, why, tab, cx)),
                    Ended::FirstFix(ttff) => {
                        success(title, format!("First fix in {:.1} s", ttff.as_secs_f64()))
                    }
                };
                self.pending.push(note);
            }
            let link = &snapshot.link;
            let errors = [
                (
                    "Recording",
                    &link.recording_error,
                    &mut seen.recording_error,
                ),
                ("Command", &link.send_error, &mut seen.send_error),
            ];
            for (what, now, shown) in errors {
                if now != shown {
                    if let Some(why) = now {
                        self.pending
                            .push(error(format!("{what} · {label}"), why.clone()));
                    }
                    shown.clone_from(now);
                }
            }
        }
        if self.pending.is_empty() {
            return;
        }
        // The window is in use while it draws, so the toasts go in after.
        let notes = std::mem::take(&mut self.pending);
        window.defer(cx, move |window, cx| {
            for note in notes {
                window.push_notification(note, cx);
            }
        });
    }
}

/// The tasks of `snapshot` that ended and are not in `runs` yet, with how
/// they ended. Adds them to `runs`. A restart counts as ended at its first
/// fix, so the status bar shows it while the receiver acquires.
fn ended(snapshot: &Snapshot, runs: &mut HashMap<&'static str, u64>) -> Vec<(&'static str, Ended)> {
    let tasks = &snapshot.link.tasks;
    let newest_reset = tasks
        .iter()
        .rev()
        .find(|report| ResetKind::of_task(report.name).is_some())
        .map(|report| report.run);
    let first_fix = reset::status(snapshot).and_then(|status| match status.phase {
        Phase::FirstFix(ttff) => Some(ttff),
        _ => None,
    });
    let mut ended = Vec::new();
    for report in tasks {
        if runs.get(report.name) == Some(&report.run) {
            continue;
        }
        let is_reset = ResetKind::of_task(report.name).is_some();
        let end = match &report.state {
            TaskState::Running => continue,
            TaskState::Failed(why) => Some(Ended::Failed(why.clone())),
            // A newer restart took over before this one found a fix.
            TaskState::Done if is_reset && newest_reset != Some(report.run) => None,
            TaskState::Done if is_reset => match first_fix {
                Some(ttff) => Some(Ended::FirstFix(ttff)),
                None => continue,
            },
            TaskState::Done => Some(Ended::Done),
        };
        runs.insert(report.name, report.run);
        ended.extend(end.map(|end| (report.name, end)));
    }
    ended
}

fn done_text(name: &'static str, tab: &OpenReceiver, cx: &App) -> String {
    match name {
        "Identify receiver" => connect::identity(tab.receiver().read(cx))
            .map_or_else(|| "The receiver answered.".to_owned(), String::from),
        "Restore output messages" => "The saved output rates are back.".to_owned(),
        _ => with_setup(name, "Done.".to_owned(), tab, cx),
    }
}

/// Adds the summary of the message setup to the result of "Turn on all
/// messages", such as "82 messages on (USB), saved 865 values".
fn with_setup(name: &'static str, text: String, tab: &OpenReceiver, cx: &App) -> String {
    let summary = (name == ALL_MESSAGES_ON)
        .then(|| tab.setup().read(cx).summary())
        .flatten();
    match summary {
        Some(summary) if text == "Done." => format!("{summary}."),
        Some(summary) => format!("{text} {summary}."),
        None => text,
    }
}

#[cfg(test)]
mod tests {
    // Not `use super::*`: it brings in GPUI's `test` macro, which then
    // shadows `#[test]`.
    use super::{Ended, ended};
    use gnss_core::msg::NavStatus;
    use gnss_link::Snapshot;
    use gnss_link::task::{TaskReport, TaskState};
    use std::collections::HashMap;
    use std::time::Duration;

    fn report(name: &'static str, state: TaskState, run: u64) -> TaskReport {
        TaskReport { name, state, run }
    }

    #[test]
    fn shows_each_end_of_a_task_once_and_a_restart_at_its_first_fix() {
        let mut snapshot = Snapshot::default();
        let mut runs = HashMap::new();
        snapshot.link.tasks = vec![
            report("Identify receiver", TaskState::Done, 1),
            report("Turn on all messages", TaskState::Running, 2),
        ];
        assert_eq!(
            ended(&snapshot, &mut runs),
            [("Identify receiver", Ended::Done)]
        );
        // The next snapshot has the same reports: nothing new.
        assert_eq!(ended(&snapshot, &mut runs), []);

        // A second identify ends as the first one did. It is a new result.
        let why = "The receiver kept 18 output rates unchanged.".to_owned();
        snapshot.link.tasks = vec![
            report("Turn on all messages", TaskState::Failed(why.clone()), 2),
            report("Identify receiver", TaskState::Done, 3),
        ];
        assert_eq!(
            ended(&snapshot, &mut runs),
            [
                ("Turn on all messages", Ended::Failed(why)),
                ("Identify receiver", Ended::Done),
            ]
        );

        // The restart is done when the receiver is back, but the status bar
        // shows it until the first fix.
        snapshot
            .link
            .tasks
            .push(report("Cold start", TaskState::Done, 4));
        snapshot.state.security.nav_status = Some(NavStatus {
            ttff_ms: 0,
            msss_ms: 5_000,
            ..NavStatus::default()
        });
        assert_eq!(ended(&snapshot, &mut runs), []);
        snapshot.state.security.nav_status = Some(NavStatus {
            ttff_ms: 12_300,
            msss_ms: 13_000,
            ..NavStatus::default()
        });
        let ttff = Duration::from_millis(12_300);
        assert_eq!(
            ended(&snapshot, &mut runs),
            [("Cold start", Ended::FirstFix(ttff))]
        );
        assert_eq!(ended(&snapshot, &mut runs), []);
    }
}
