//! The toasts at the bottom right of the window. Each one shows the result
//! of one action in full: the end of a task, such as "Turn on all
//! messages", the first fix after a restart, a failed command or
//! recording, and the actions for all receivers. The status bar keeps the
//! lasting state of the receiver on screen. A success hides after 5 s, and
//! an error stays until the user closes it.
//!
//! One action on many receivers, such as Record or a cold start from the
//! toolbar, gives one toast, not one for each receiver. The toast waits
//! for the other receivers, then shows a line for each different result,
//! and changes in place when a slow receiver ends later.

use std::collections::HashMap;
use std::time::{Duration, Instant};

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

/// A result goes into the toast of the same action on other receivers when
/// one of them still runs it, or when the toast changed less than this time
/// ago.
const JOIN: Duration = Duration::from_secs(5);

/// A toast shows when each of its receivers ended, or at the latest this
/// time after its newest change.
const SETTLE: Duration = Duration::from_secs(2);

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
    /// The toasts of the actions on the open receivers.
    batches: Batches,
    /// Toasts that wait for the next frame, which has the window.
    pending: Vec<Notification>,
}

#[derive(Default)]
struct Seen {
    /// The run of each task whose end has a toast.
    runs: HashMap<&'static str, u64>,
    /// The run of each task that is in a toast as running.
    started: HashMap<&'static str, u64>,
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
    /// A newer restart took over before this one found a fix.
    Superseded,
}

impl Toasts {
    /// Shows `note` in the next frame.
    pub fn push(&mut self, note: Notification) {
        self.pending.push(note);
    }

    /// Puts each task of the open receivers that started or ended, and
    /// each new error, since the last call into the toast of its action,
    /// and shows the toasts that are due. Each frame calls it, so it only
    /// compares run numbers and texts.
    pub fn show(&mut self, open: &[OpenReceiver], window: &Window, cx: &mut App) {
        let now = Instant::now();
        self.seen
            .retain(|id, _| open.iter().any(|tab| tab.receiver().entity_id() == *id));
        for tab in open {
            let id = tab.receiver().entity_id();
            let seen = self.seen.entry(id).or_default();
            let receiver = tab.receiver().read(cx);
            let snapshot = receiver.snapshot();
            let label = receiver.label();
            for (name, end) in ended(snapshot, &mut seen.runs) {
                let outcome = match end {
                    Ended::Done => Outcome::Done(done_text(name, tab, cx)),
                    Ended::Failed(why) => Outcome::Failed(with_setup(name, why, tab, cx)),
                    Ended::FirstFix(ttff) => {
                        Outcome::Done(format!("First fix in {:.1} s", ttff.as_secs_f64()))
                    }
                    Ended::Superseded => {
                        self.batches.withdraw(id, name);
                        continue;
                    }
                };
                self.batches.record(id, &label, name, outcome, now);
            }
            // The tasks that run, and the restarts that wait for their
            // first fix, keep the toast of their action open.
            for report in &snapshot.link.tasks {
                let ended = seen.runs.get(report.name) == Some(&report.run);
                if ended || seen.started.get(report.name) == Some(&report.run) {
                    continue;
                }
                seen.started.insert(report.name, report.run);
                let running = if ResetKind::of_task(report.name).is_some() {
                    "waiting for the first fix…"
                } else {
                    "running…"
                };
                let outcome = Outcome::Running(running);
                self.batches.record(id, &label, report.name, outcome, now);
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
            for (what, now_error, shown) in errors {
                if now_error != shown {
                    if let Some(why) = now_error {
                        let outcome = Outcome::Failed(why.clone());
                        self.batches.record(id, &label, what, outcome, now);
                    }
                    shown.clone_from(now_error);
                }
            }
        }
        let order: Vec<EntityId> = open.iter().map(|tab| tab.receiver().entity_id()).collect();
        self.batches.follow(&order);
        self.pending.extend(self.batches.due(now));
        // A toast that waits for its other receivers shows without a new
        // snapshot too.
        if self.batches.waiting() {
            window.request_animation_frame();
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

/// The result of an action on one receiver.
#[derive(Clone, Debug, PartialEq)]
enum Outcome {
    /// It runs, with the text of the toast line, such as "running…".
    Running(&'static str),
    Done(String),
    Failed(String),
}

impl Outcome {
    fn text(&self) -> &str {
        match self {
            Self::Running(text) => text,
            Self::Done(text) | Self::Failed(text) => text,
        }
    }

    /// Failures go first in a toast, then the receivers that still run.
    fn rank(&self) -> u8 {
        match self {
            Self::Failed(_) => 0,
            Self::Running(_) => 1,
            Self::Done(_) => 2,
        }
    }
}

/// The open toasts of the actions, one for each action.
#[derive(Default)]
struct Batches {
    open: Vec<Batch>,
    next_id: u64,
}

/// The results of one action on the receivers: one toast.
struct Batch {
    /// The toast of the batch keeps this ID, so each change replaces it.
    id: u64,
    /// The task, or "Recording" or "Command" for an error.
    action: &'static str,
    /// In the order the receivers joined.
    members: Vec<(EntityId, SharedString, Outcome)>,
    changed_at: Instant,
    /// A change waits to show.
    dirty: bool,
}

impl Batches {
    /// Puts the outcome of `action` on the receiver into the toast of the
    /// action, so that each action has one toast at a time. A new run on a
    /// receiver replaces its line, such as the messages that turn on again
    /// after a restart. A receiver that starts to run shows nothing new: the
    /// toast changes when a result comes.
    fn record(
        &mut self,
        receiver: EntityId,
        label: &SharedString,
        action: &'static str,
        outcome: Outcome,
        now: Instant,
    ) {
        let joins = |batch: &&mut Batch| {
            batch.action == action
                && (batch.running() || now.duration_since(batch.changed_at) < JOIN)
        };
        let batch = match self.open.iter_mut().find(joins) {
            Some(batch) => batch,
            None => {
                self.next_id += 1;
                self.open.push(Batch {
                    id: self.next_id,
                    action,
                    members: Vec::new(),
                    changed_at: now,
                    dirty: false,
                });
                self.open.last_mut().expect("just pushed")
            }
        };
        batch.dirty |= !matches!(outcome, Outcome::Running(_));
        match batch.members.iter_mut().find(|(id, ..)| *id == receiver) {
            Some(member) => member.2 = outcome,
            None => batch.members.push((receiver, label.clone(), outcome)),
        }
        batch.changed_at = now;
    }

    /// The toasts to show now: each one that changed, has a result, and
    /// waits for no receiver or waited long enough. Forgets the toasts that
    /// take no more results.
    fn due(&mut self, now: Instant) -> Vec<Notification> {
        let mut notes = Vec::new();
        for batch in &mut self.open {
            let settled = !batch.running() || now.duration_since(batch.changed_at) >= SETTLE;
            if batch.dirty && batch.has_result() && settled {
                notes.push(batch.note());
                batch.dirty = false;
            }
        }
        self.open.retain(|batch| {
            batch.dirty || batch.running() || now.duration_since(batch.changed_at) < JOIN
        });
        notes
    }

    /// Takes the receiver out of the toast of `action` where it runs, such
    /// as a restart that a newer restart replaced.
    fn withdraw(&mut self, receiver: EntityId, action: &'static str) {
        for batch in &mut self.open {
            let before = batch.members.len();
            batch.members.retain(|(id, _, outcome)| {
                *id != receiver || batch.action != action || !matches!(outcome, Outcome::Running(_))
            });
            batch.dirty |= batch.members.len() < before;
        }
        self.open.retain(|batch| !batch.members.is_empty());
    }

    /// True while a toast with a result waits to show.
    fn waiting(&self) -> bool {
        self.open
            .iter()
            .any(|batch| batch.dirty && batch.has_result())
    }

    /// Lists the receivers of each toast in the order of `open`, and drops
    /// the receivers that closed, so that no toast waits for them.
    fn follow(&mut self, open: &[EntityId]) {
        for batch in &mut self.open {
            batch.members.retain(|(id, ..)| open.contains(id));
            batch
                .members
                .sort_by_key(|(id, ..)| open.iter().position(|open| open == id));
        }
        self.open.retain(|batch| !batch.members.is_empty());
    }
}

impl Batch {
    fn running(&self) -> bool {
        self.members
            .iter()
            .any(|(.., outcome)| matches!(outcome, Outcome::Running(_)))
    }

    fn has_result(&self) -> bool {
        self.members
            .iter()
            .any(|(.., outcome)| !matches!(outcome, Outcome::Running(_)))
    }

    fn count(&self, rank: u8) -> usize {
        let outcomes = self.members.iter().map(|(.., outcome)| outcome);
        outcomes.filter(|outcome| outcome.rank() == rank).count()
    }

    /// Such as "Cold start · usbmodem212301" for one receiver, and "Cold
    /// start · 4 receivers" or "Cold start · 1 of 4 failed" for more.
    fn title(&self) -> String {
        let all = self.members.len();
        let (failed, running) = (self.count(0), self.count(1));
        let scope = match all {
            1 => self.members[0].1.to_string(),
            _ if failed > 0 && failed < all => format!("{failed} of {all} failed"),
            _ if running > 0 => format!("{} of {all} done", all - running),
            _ => format!("{all} receivers"),
        };
        format!("{} · {scope}", self.action)
    }

    /// The result of one receiver, or one line for each different result
    /// with the receivers that had it, such as "All 4: The saved output
    /// rates are back." or "usbmodem212301: First fix in 31.7 s".
    fn message(&self) -> String {
        if let [(_, _, outcome)] = self.members.as_slice() {
            return outcome.text().to_owned();
        }
        let mut lines: Vec<(&Outcome, Vec<&str>)> = Vec::new();
        for (_, label, outcome) in &self.members {
            match lines
                .iter_mut()
                .find(|(other, _)| other.text() == outcome.text())
            {
                Some((_, labels)) => labels.push(label),
                None => lines.push((outcome, vec![label])),
            }
        }
        lines.sort_by_key(|(outcome, _)| outcome.rank());
        let all = self.members.len();
        let line = |(outcome, labels): (&Outcome, Vec<&str>)| match labels.len() {
            len if len == all => format!("All {all}: {}", outcome.text()),
            _ => format!("{}: {}", labels.join(", "), outcome.text()),
        };
        lines.into_iter().map(line).collect::<Vec<_>>().join("\n")
    }

    fn note(&self) -> Notification {
        let (title, message) = (self.title(), self.message());
        let note = if self.count(0) > 0 {
            error(title, message)
        } else if self.running() {
            info(title, message)
        } else {
            success(title, message)
        };
        note.id1::<Batch>(ElementId::Integer(self.id))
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
            TaskState::Failed(why) => Ended::Failed(why.clone()),
            TaskState::Done if is_reset && newest_reset != Some(report.run) => Ended::Superseded,
            TaskState::Done if is_reset => match first_fix {
                Some(ttff) => Ended::FirstFix(ttff),
                None => continue,
            },
            TaskState::Done => Ended::Done,
        };
        runs.insert(report.name, report.run);
        ended.push((report.name, end));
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
    use super::{Batches, Ended, Outcome, ended};
    use gnss_core::msg::NavStatus;
    use gnss_link::Snapshot;
    use gnss_link::task::{TaskReport, TaskState};
    use gpui_kit::{EntityId, SharedString};
    use std::collections::HashMap;
    use std::time::{Duration, Instant};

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

    /// Records `outcome` of `action` on receiver `rx` (1 to 4), `ms` after
    /// the start.
    fn record(batches: &mut Batches, rx: u64, action: &'static str, outcome: Outcome, ms: u64) {
        let label = SharedString::from(format!("rx{rx}"));
        batches.record(EntityId::from(rx), &label, action, outcome, at(ms));
    }

    fn at(ms: u64) -> Instant {
        thread_local!(static START: Instant = Instant::now());
        START.with(|start| *start + Duration::from_millis(ms))
    }

    #[test]
    fn one_action_on_four_receivers_is_one_toast_that_changes_in_place() {
        let action = "Turn on all messages";
        let on = || Outcome::Done("82 messages on (USB), saved 865 values.".to_owned());
        let mut batches = Batches::default();
        for rx in 1..=4 {
            record(&mut batches, rx, action, Outcome::Running("running…"), 0);
        }
        // Three ended, and the toast waits for the fourth.
        for rx in [2, 1, 3] {
            record(&mut batches, rx, action, on(), 400);
        }
        assert!(batches.due(at(500)).is_empty());
        let why = "The receiver did not answer the CFG-VALSET.";
        record(
            &mut batches,
            4,
            action,
            Outcome::Failed(why.to_owned()),
            900,
        );
        batches.follow(&[1, 2, 3, 4].map(EntityId::from));
        assert_eq!(batches.due(at(900)).len(), 1);
        assert!(batches.due(at(1000)).is_empty(), "no change, no toast");
        let batch = &batches.open[0];
        let id = batch.id;
        assert_eq!(batch.title(), "Turn on all messages · 1 of 4 failed");
        assert_eq!(
            batch.message(),
            "rx4: The receiver did not answer the CFG-VALSET.\n\
             rx1, rx2, rx3: 82 messages on (USB), saved 865 values."
        );

        // The restart turns the messages on again: the same toast changes
        // once all four have the result.
        for rx in 1..=4 {
            record(
                &mut batches,
                rx,
                action,
                Outcome::Running("running…"),
                3_000,
            );
        }
        assert!(batches.due(at(3_100)).is_empty());
        for rx in 1..=4 {
            record(&mut batches, rx, action, on(), 4_000);
        }
        assert_eq!(batches.due(at(4_000)).len(), 1);
        let batch = &batches.open[0];
        assert_eq!((batches.open.len(), batch.id), (1, id));
        assert_eq!(batch.title(), "Turn on all messages · 4 receivers");
        assert_eq!(
            batch.message(),
            "All 4: 82 messages on (USB), saved 865 values."
        );
    }

    #[test]
    fn a_slow_receiver_does_not_hold_back_the_toast_of_the_others() {
        let fix = |text: &str| Outcome::Done(text.to_owned());
        let waiting = || Outcome::Running("waiting for the first fix…");
        let mut batches = Batches::default();
        for rx in 1..=3 {
            record(&mut batches, rx, "Cold start", waiting(), 0);
        }
        record(
            &mut batches,
            1,
            "Cold start",
            fix("First fix in 31.7 s"),
            31_700,
        );
        record(
            &mut batches,
            2,
            "Cold start",
            fix("First fix in 32.4 s"),
            32_400,
        );
        assert!(batches.due(at(34_000)).is_empty());
        // 2 s after the newest result it shows what it has.
        assert_eq!(batches.due(at(34_400)).len(), 1);
        let id = batches.open[0].id;
        assert_eq!(batches.open[0].title(), "Cold start · 2 of 3 done");
        assert_eq!(
            batches.open[0].message(),
            "rx3: waiting for the first fix…\n\
             rx1: First fix in 31.7 s\n\
             rx2: First fix in 32.4 s"
        );
        // The last fix comes much later and changes the same toast.
        record(
            &mut batches,
            3,
            "Cold start",
            fix("First fix in 75.0 s"),
            75_000,
        );
        assert_eq!(batches.due(at(75_000)).len(), 1);
        assert_eq!(batches.open[0].id, id);
        assert_eq!(batches.open[0].title(), "Cold start · 3 receivers");

        // A cold start long after is a new toast. One receiver shows its
        // name and its result alone, as before.
        assert!(batches.due(at(90_000)).is_empty());
        assert!(batches.open.is_empty());
        record(
            &mut batches,
            2,
            "Cold start",
            fix("First fix in 30.1 s"),
            120_000,
        );
        assert_eq!(batches.due(at(120_000)).len(), 1);
        assert_ne!(batches.open[0].id, id);
        assert_eq!(batches.open[0].title(), "Cold start · rx2");
        assert_eq!(batches.open[0].message(), "First fix in 30.1 s");
    }
}
