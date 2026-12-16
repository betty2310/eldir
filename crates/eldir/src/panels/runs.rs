//! The cold, warm, and hot starts of a receiver and the time to first fix
//! after each. Owner: the reset slice.
//!
//! One row for each restart, newest first, and above the rows the count,
//! median, and range of the times to first fix for each start type. Compare
//! shows the runs of all receivers side by side.
//!
//! A live receiver's thread follows its restarts (`gnss_link::timeline`),
//! whether a recording runs or not. A replay takes them from the markers of
//! its file (`app/sync.rs`): the restarts that the session timeline names,
//! and in a file without one, each restart that NAV-STATUS shows, with no
//! start type.

use std::sync::Arc;
use std::time::Duration;

use gnss_core::state::events::{Event, EventKind, StartType};
use gnss_core::time::StreamTime;
use gnss_link::tasks::reset::ResetKind;
use gnss_link::timeline::{Freshness, Outcome, Run, StartCheck};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::*;

use super::redraw_on_snapshot;
use crate::app::receiver::Receiver;
use crate::app::sync::{self, ReplaySync};
use crate::widgets::layout::{chip, heading, panel_body, placeholder};

/// Stream times from this on are Unix milliseconds.
const UNIX_TIME_MIN_MS: i64 = 1_000_000_000_000;

pub struct RunsPanel {
    receiver: Entity<Receiver>,
    _redraw: [Subscription; 2],
}

impl RunsPanel {
    pub fn new(receiver: Entity<Receiver>, cx: &mut Context<Self>) -> Self {
        // A file is scanned once for its markers, off the UI thread.
        sync::join(&receiver, cx);
        Self {
            _redraw: [
                redraw_on_snapshot(&receiver, cx),
                cx.observe_global::<ReplaySync>(|_, cx| cx.notify()),
            ],
            receiver,
        }
    }
}

/// The runs of a replayed file, from the markers of its scan. A run whose
/// first fix the file does not hold has no fix.
fn runs_of_file(markers: &[Event]) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    for marker in markers {
        let waiting = runs
            .last_mut()
            .filter(|run| run.outcome == Outcome::Acquiring);
        match marker.kind {
            EventKind::Restart(start) => {
                if let Some(run) = waiting {
                    run.outcome = Outcome::NoFix;
                }
                runs.push(Run {
                    kind: start.map(|start| match start {
                        StartType::Cold => ResetKind::Cold,
                        StartType::Warm => ResetKind::Warm,
                        StartType::Hot => ResetKind::Hot,
                    }),
                    at: marker.time,
                    outcome: Outcome::Acquiring,
                    recorded: true,
                    check: StartCheck::default(),
                });
            }
            EventKind::FirstFix(ttff_ms) => {
                if let Some(run) = waiting {
                    run.outcome = Outcome::FirstFix(Duration::from_millis(ttff_ms.into()));
                }
            }
            _ => {}
        }
    }
    if let Some(run) = runs
        .last_mut()
        .filter(|run| run.outcome == Outcome::Acquiring)
    {
        run.outcome = Outcome::NoFix;
    }
    runs
}

/// The times to first fix of one start type.
#[derive(Clone, Debug, PartialEq)]
struct Spread {
    kind: Option<ResetKind>,
    fixes: usize,
    median: Duration,
    min: Duration,
    max: Duration,
}

/// One [`Spread`] for each start type that has a first fix: cold, warm,
/// hot, then restarts of no known type.
fn spreads(runs: &[Run]) -> Vec<Spread> {
    let kinds = ResetKind::ALL.map(Some).into_iter().chain([None]);
    kinds
        .filter_map(|kind| {
            let mut ttffs: Vec<Duration> = runs
                .iter()
                .filter(|run| run.kind == kind)
                .filter_map(|run| match run.outcome {
                    Outcome::FirstFix(ttff) => Some(ttff),
                    _ => None,
                })
                .collect();
            ttffs.sort();
            let n = ttffs.len();
            let median = match n {
                0 => return None,
                n if n % 2 == 1 => ttffs[n / 2],
                n => (ttffs[n / 2 - 1] + ttffs[n / 2]) / 2,
            };
            Some(Spread {
                kind,
                fixes: n,
                median,
                min: ttffs[0],
                max: ttffs[n - 1],
            })
        })
        .collect()
}

fn kind_label(kind: Option<ResetKind>) -> &'static str {
    kind.map_or("Restart", ResetKind::label)
}

fn seconds(duration: Duration) -> String {
    format!("{:.1} s", duration.as_secs_f64())
}

/// UTC, such as "07:02:41", for a time from the computer clock, or the time
/// since the start of a file without a time index, such as "+2:41".
fn clock(time: StreamTime) -> String {
    let ms = time.millis();
    if ms >= UNIX_TIME_MIN_MS {
        let second_of_day = ms.div_euclid(1000).rem_euclid(86_400);
        let (h, m, s) = (
            second_of_day / 3600,
            second_of_day / 60 % 60,
            second_of_day % 60,
        );
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        let seconds = ms.max(0) / 1000;
        format!("+{}:{:02}", seconds / 60, seconds % 60)
    }
}

const TIME_WIDTH: Pixels = px(80.);
const KIND_WIDTH: Pixels = px(96.);
const VALUE_WIDTH: Pixels = px(72.);

fn summary_table(spreads: &[Spread], cx: &App) -> Div {
    let theme = cx.theme();
    let mono = crate::theme::data_font(cx);
    let cell = |width: Pixels, text: String| div().w(width).flex_shrink_0().child(text);
    let right = |text: String| {
        div()
            .w(VALUE_WIDTH)
            .flex_shrink_0()
            .flex()
            .justify_end()
            .child(text)
    };
    let header = h_flex()
        .gap_3()
        .py_1()
        .text_color(theme.muted_foreground)
        .child(cell(KIND_WIDTH, "Start".into()))
        .child(right("Fixes".into()))
        .child(right("Median".into()))
        .child(div().pl_3().child("Range"));
    v_flex()
        .text_sm()
        .child(header)
        .children(spreads.iter().map(|spread| {
            h_flex()
                .gap_3()
                .py_1()
                .border_t_1()
                .border_color(theme.table_row_border)
                .child(cell(KIND_WIDTH, kind_label(spread.kind).into()))
                .child(right(spread.fixes.to_string()).font(mono.clone()))
                .child(right(seconds(spread.median)).font(mono.clone()))
                .child(div().pl_3().font(mono.clone()).child(format!(
                    "{} to {}",
                    seconds(spread.min),
                    seconds(spread.max)
                )))
        }))
}

/// `live` shows whether each cold start was fresh. A replay has no proof
/// in its runs: the `start_check` lines of its timeline hold it.
fn run_rows(runs: &[Run], now: StreamTime, live: bool, cx: &App) -> Div {
    let theme = cx.theme();
    let mono = crate::theme::data_font(cx);
    let header = h_flex()
        .gap_3()
        .py_1()
        .text_color(theme.muted_foreground)
        .child(div().w(TIME_WIDTH).flex_shrink_0().child("Time (UTC)"))
        .child(div().w(KIND_WIDTH).flex_shrink_0().child("Start"))
        .child("Time to first fix");
    let rows = runs.iter().rev().map(|run| {
        let outcome = match &run.outcome {
            Outcome::FirstFix(ttff) => div().font(mono.clone()).child(seconds(*ttff)),
            Outcome::Acquiring => {
                let since = now.seconds_since(run.at).max(0.0);
                div().child(chip(format!("Acquiring, {since:.0} s"), theme.warning))
            }
            Outcome::NoFix => div().text_color(theme.muted_foreground).child("No fix"),
            Outcome::Failed(why) => div().child(chip(why.clone(), theme.danger)),
        };
        let mut row = h_flex()
            .gap_3()
            .py_1()
            .border_t_1()
            .border_color(theme.table_row_border)
            .child(
                div()
                    .w(TIME_WIDTH)
                    .flex_shrink_0()
                    .font(mono.clone())
                    .child(clock(run.at)),
            )
            .child(
                div()
                    .w(KIND_WIDTH)
                    .flex_shrink_0()
                    .child(kind_label(run.kind)),
            )
            .child(outcome);
        // Only a cold start must start without saved data.
        if live && run.kind == Some(ResetKind::Cold) {
            row = row.children(run.freshness().map(|freshness| match freshness {
                Freshness::Fresh => chip("Fresh start", theme.success),
                Freshness::NotFresh(why) => chip(format!("Not fresh: {why}"), theme.danger),
            }));
        }
        if !run.recorded {
            row = row.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("Not recorded"),
            );
        }
        row
    });
    v_flex().text_sm().child(header).children(rows)
}

impl Render for RunsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let receiver = self.receiver.read(cx);
        let live = receiver.source().is_live();
        let runs = if live {
            receiver.snapshot().link.runs.clone()
        } else {
            let group = sync::group(&self.receiver, cx);
            let own = group.lanes.iter().find(|lane| lane.own);
            Arc::new(own.map_or_else(Vec::new, |lane| runs_of_file(&lane.file.markers)))
        };
        if runs.is_empty() {
            return panel_body().child(placeholder(
                if live {
                    "No restarts yet. Send a cold, warm, or hot start from the menu of the \
                     receiver or from the toolbar. Each one adds a row with its time to first fix."
                } else {
                    "No restarts in this file."
                },
                cx,
            ));
        }
        let runs = &runs;
        let spreads = spreads(runs);
        let mut body = panel_body();
        if !spreads.is_empty() {
            body = body
                .child(heading("Time to first fix", cx))
                .child(summary_table(&spreads, cx));
        }
        body.child(heading("Restarts, newest first", cx))
            .child(run_rows(runs, gnss_link::source::now(), live, cx))
    }
}

#[cfg(test)]
mod tests {
    // Not `use super::*`: it brings in GPUI's `test` macro, which then
    // shadows `#[test]`.
    use super::{Spread, clock, runs_of_file, spreads};
    use gnss_core::state::events::{Event, EventKind, StartType};
    use gnss_core::time::StreamTime;
    use gnss_link::tasks::reset::ResetKind;
    use gnss_link::timeline::{Outcome, Run, StartCheck};
    use std::time::Duration;

    fn run(kind: Option<ResetKind>, outcome: Outcome) -> Run {
        Run {
            kind,
            at: StreamTime(0),
            outcome,
            recorded: true,
            check: StartCheck::default(),
        }
    }

    fn fix(kind: ResetKind, ms: u64) -> Run {
        run(Some(kind), Outcome::FirstFix(Duration::from_millis(ms)))
    }

    #[test]
    fn the_spread_of_each_start_type_counts_only_runs_with_a_fix() {
        let ms = Duration::from_millis;
        let runs = [
            fix(ResetKind::Hot, 22_500),
            fix(ResetKind::Cold, 31_200),
            fix(ResetKind::Cold, 17_300),
            run(Some(ResetKind::Cold), Outcome::NoFix),
            fix(ResetKind::Hot, 28_100),
            fix(ResetKind::Cold, 19_900),
            fix(ResetKind::Cold, 18_000),
            run(Some(ResetKind::Warm), Outcome::Failed("no restart".into())),
            run(Some(ResetKind::Warm), Outcome::Acquiring),
            run(None, Outcome::FirstFix(ms(25_000))),
        ];
        assert_eq!(
            spreads(&runs),
            [
                // An even count: the mean of 18.0 s and 19.9 s.
                Spread {
                    kind: Some(ResetKind::Cold),
                    fixes: 4,
                    median: ms(18_950),
                    min: ms(17_300),
                    max: ms(31_200),
                },
                Spread {
                    kind: Some(ResetKind::Hot),
                    fixes: 2,
                    median: ms(25_300),
                    min: ms(22_500),
                    max: ms(28_100),
                },
                Spread {
                    kind: None,
                    fixes: 1,
                    median: ms(25_000),
                    min: ms(25_000),
                    max: ms(25_000),
                },
            ]
        );
    }

    #[test]
    fn a_file_has_one_run_for_each_restart_and_runs_without_a_fix_say_so() {
        let event = |ms, kind| Event {
            time: StreamTime(ms),
            kind,
        };
        let markers = [
            event(1_000, EventKind::FixGained),
            event(5_000, EventKind::Restart(Some(StartType::Warm))),
            event(9_000, EventKind::Restart(Some(StartType::Cold))),
            event(27_000, EventKind::FirstFix(17_312)),
            event(40_000, EventKind::Restart(None)),
        ];
        let runs: Vec<_> = runs_of_file(&markers)
            .into_iter()
            .map(|run| (run.at.millis(), run.kind, run.outcome))
            .collect();
        assert_eq!(
            runs,
            [
                (5_000, Some(ResetKind::Warm), Outcome::NoFix),
                (
                    9_000,
                    Some(ResetKind::Cold),
                    Outcome::FirstFix(Duration::from_millis(17_312))
                ),
                (40_000, None, Outcome::NoFix),
            ]
        );
    }

    #[test]
    fn shows_utc_for_a_computer_time_and_the_time_since_the_start_otherwise() {
        // 2026-12-13T07:02:41.208Z
        assert_eq!(clock(StreamTime(1_797_145_361_208)), "07:02:41");
        assert_eq!(clock(StreamTime(161_900)), "+2:41");
    }
}
