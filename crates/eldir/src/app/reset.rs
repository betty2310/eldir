//! The restarts of a live receiver: a cold, warm, or hot start of one
//! receiver from the menu of its sidebar row, or of all live receivers
//! from the floating toolbar.
//!
//! The receiver thread runs the reset task (`gnss_link::tasks::reset`) and
//! reports it in the snapshot. [`status`] reads that report and the newest
//! NAV-STATUS, so each place that shows a receiver can show that it
//! restarts, that it acquires again, and its time to first fix.

use std::time::Duration;

use gnss_core::ubx::{self, MessageKey};
use gnss_link::task::TaskState;
use gnss_link::tasks::reset::{Reset, ResetKind};
use gnss_link::{Command, Snapshot};
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::*;

use super::receiver::Receiver;
use crate::theme::{self, icons};

/// How often to poll NAV-STATUS while the receiver acquires.
const POLL_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The reset is sent, and the receiver did not restart yet.
    Restarting,
    /// The receiver restarted and has no fix yet. The time since the
    /// restart.
    Acquiring(Duration),
    /// The time to first fix after the restart, as the receiver measured it.
    FirstFix(Duration),
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResetStatus {
    pub kind: ResetKind,
    pub phase: Phase,
}

impl ResetStatus {
    /// Such as "Cold start: acquiring, 12 s".
    pub fn text(&self) -> String {
        let name = self.kind.label();
        match &self.phase {
            Phase::Restarting => format!("{name}: restarting…"),
            Phase::Acquiring(since) => format!("{name}: acquiring, {} s", since.as_secs()),
            Phase::FirstFix(ttff) => {
                format!("{name}: first fix in {:.1} s", ttff.as_secs_f64())
            }
            Phase::Failed(why) => format!("{name}: {why}"),
        }
    }
}

/// What a reset clears, in a few words for its menu item or tooltip.
pub fn clears(kind: ResetKind) -> &'static str {
    match kind {
        ResetKind::Cold => "Clears ephemeris, almanac, position, and time",
        ResetKind::Warm => "Clears ephemeris, keeps almanac",
        ResetKind::Hot => "Keeps all navigation data",
    }
}

/// The icon of a reset in its color: a snowflake for cold, a sun for warm,
/// and a flame for hot.
pub fn icon(kind: ResetKind, cx: &App) -> Icon {
    let (svg, color) = match kind {
        ResetKind::Cold => (icons::COLD, theme::palette(cx).ice),
        ResetKind::Warm => (icons::WARM, cx.theme().warning),
        ResetKind::Hot => (icons::HOT, cx.theme().danger),
    };
    theme::icon(svg).text_color(color)
}

/// The menu item of a reset: its icon and name, and below the name what it
/// clears.
pub fn menu_item(
    kind: ResetKind,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> PopupMenuItem {
    PopupMenuItem::element(move |_, cx| {
        h_flex()
            .gap_2()
            .items_start()
            .child(div().pt_0p5().child(icon(kind, cx).size_4()))
            .child(
                v_flex().py_0p5().child(kind.label()).child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(clears(kind)),
                ),
            )
    })
    .on_click(on_click)
}

/// The newest reset of the receiver and how far it is.
pub fn status(snapshot: &Snapshot) -> Option<ResetStatus> {
    let (kind, report) = snapshot
        .link
        .tasks
        .iter()
        .rev()
        .find_map(|report| Some((ResetKind::of_task(report.name)?, report)))?;
    let phase = match &report.state {
        TaskState::Running => Phase::Restarting,
        TaskState::Failed(why) => Phase::Failed(why.clone()),
        // The task ended on a NAV-STATUS from after the restart, so the
        // newest NAV-STATUS is from after it too.
        TaskState::Done => match &snapshot.state.security.nav_status {
            Some(status) if status.ttff_ms > 0 => {
                Phase::FirstFix(Duration::from_millis(status.ttff_ms.into()))
            }
            Some(status) => Phase::Acquiring(Duration::from_millis(status.msss_ms.into())),
            None => Phase::Acquiring(Duration::ZERO),
        },
    };
    Some(ResetStatus { kind, phase })
}

/// Sends the reset. Keep the returned task while the receiver is open:
/// until the first fix it polls NAV-STATUS each second, so the status has
/// the time since the restart and the time to first fix also when the
/// receiver does not send NAV-STATUS by itself. Dropping the task stops the
/// polls.
pub fn start(receiver: &Entity<Receiver>, kind: ResetKind, cx: &mut App) -> Task<()> {
    receiver
        .read(cx)
        .send(Command::Run(Box::new(Reset::new(kind))));
    let receiver = receiver.downgrade();
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(POLL_INTERVAL).await;
            let polling = receiver.read_with(cx, |receiver, _| {
                let phase = status(receiver.snapshot()).map(|status| status.phase);
                match phase {
                    // The reset task polls by itself.
                    Some(Phase::Restarting) => true,
                    Some(Phase::Acquiring(_)) => {
                        let poll = ubx::encode(MessageKey::NAV_STATUS, &[]);
                        receiver.send(Command::Send(poll));
                        true
                    }
                    _ => false,
                }
            });
            if !matches!(polling, Ok(true)) {
                return;
            }
        }
    })
}

#[cfg(test)]
mod tests {
    // Not `use super::*`: it brings in GPUI's `test` macro, which then
    // shadows `#[test]`.
    use super::{Phase, status};
    use gnss_core::msg::NavStatus;
    use gnss_link::Snapshot;
    use gnss_link::task::{TaskReport, TaskState};
    use std::time::Duration;

    fn report(name: &'static str, state: TaskState) -> TaskReport {
        TaskReport {
            name,
            state,
            run: 0,
        }
    }

    #[test]
    fn follows_the_newest_reset_from_restart_to_first_fix() {
        let mut snapshot = Snapshot::default();
        // The NAV-STATUS of the run before the reset.
        snapshot.state.security.nav_status = Some(NavStatus {
            ttff_ms: 28_000,
            msss_ms: 3_600_000,
            ..NavStatus::default()
        });
        snapshot.link.tasks = vec![
            report("Hot start", TaskState::Done),
            report("Cold start", TaskState::Running),
            report("Identify receiver", TaskState::Done),
        ];
        let phase = |snapshot: &Snapshot| status(snapshot).map(|s| (s.kind.label(), s.phase));
        assert_eq!(phase(&snapshot), Some(("Cold start", Phase::Restarting)));

        snapshot.link.tasks[1].state = TaskState::Done;
        snapshot.state.security.nav_status = Some(NavStatus {
            ttff_ms: 0,
            msss_ms: 12_400,
            ..NavStatus::default()
        });
        let acquiring = Phase::Acquiring(Duration::from_millis(12_400));
        assert_eq!(phase(&snapshot), Some(("Cold start", acquiring)));

        snapshot.state.security.nav_status = Some(NavStatus {
            ttff_ms: 31_240,
            msss_ms: 32_000,
            ..NavStatus::default()
        });
        let fixed = status(&snapshot).unwrap();
        assert_eq!(fixed.phase, Phase::FirstFix(Duration::from_millis(31_240)));
        assert_eq!(fixed.text(), "Cold start: first fix in 31.2 s");

        snapshot.link.tasks = vec![report("Identify receiver", TaskState::Done)];
        assert_eq!(status(&snapshot), None);
    }
}
