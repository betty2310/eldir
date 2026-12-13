//! The replay timeline of a file tab. Owner: the replay slice. The shell
//! owns its look: a card in a strip below the panel.
//!
//! The bar has play, pause, speed, the previous and next event, and one lane
//! for each file of the group. A lane is green where the receiver had a fix
//! and marks each jamming (J) and spoofing (S) alert, each restart (C, W,
//! or H for a cold, warm, or hot start from the session timeline, R for a
//! restart of no known type), and the time to first fix after it. A press or a drag on
//! the lanes seeks there. While the files are linked, every command goes to
//! all of them (see `app/sync.rs`).
//!
//! The logic is in plain functions at the top: what each lane shows, where a
//! pointer seeks to, and which event comes next. The view below them only
//! draws, so it can move to another place in the window.

use std::cell::Cell;
use std::rc::Rc;

use gnss_core::state::events::{Event, EventKind, StartType};
use gnss_core::state::security::Level;
use gnss_core::time::StreamTime;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, h_flex, v_flex,
};
use gpui_kit::*;

use super::redraw_on_snapshot;
use crate::app::receiver::Receiver;
use crate::app::sync::{self, FileSummary, Group, GroupCommand, ReplaySync};
use crate::widgets::layout::chip;
use crate::widgets::paint::{Anchor, Label};

const SPEEDS: [f64; 3] = [1.0, 10.0, 100.0];
const LANE_HEIGHT: f32 = 14.;
/// See [`event_reference`].
const JUMP_NEAR_MS: i64 = 2_000;

/// The part of the bar to fill, from 0 to 1. Both arguments are seconds
/// since the start of the group.
fn progress(position: f64, length: f64) -> f32 {
    if length <= 0.0 {
        return 0.0;
    }
    let laps = position / length;
    // A looping replay goes past the end of the file and starts the bar
    // again. The end itself is a full bar, not the start of a loop.
    if laps > 1.0 {
        laps.fract() as f32
    } else {
        laps.max(0.0) as f32
    }
}

/// A mark on a lane, with a short text after it.
#[derive(Clone, Debug, PartialEq)]
struct Mark {
    at: f32,
    text: SharedString,
    tone: Tone,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tone {
    /// A jamming or spoofing alert at this level.
    Alert(Level),
    /// A restart or the first fix after it.
    Restart,
}

/// What one lane shows, as fractions of the group's time span.
#[derive(Clone, Debug, PartialEq)]
struct LaneMarks {
    /// The part of the span that the file covers.
    file: (f32, f32),
    /// The parts where the receiver had a fix.
    fix: Vec<(f32, f32)>,
    marks: Vec<Mark>,
}

/// `shift_ms` moves the file's times to group times, as in [`Lane`].
fn lane_marks(file: &FileSummary, shift_ms: i64, start: StreamTime, end: StreamTime) -> LaneMarks {
    let span = (end.millis() - start.millis()).max(1) as f64;
    let at = |time: StreamTime| {
        ((time.millis() - shift_ms - start.millis()) as f64 / span).clamp(0.0, 1.0) as f32
    };
    let range = (at(file.start), at(file.end));
    let mut fix = Vec::new();
    let mut since = None;
    let mut marks = Vec::new();
    for event in &file.markers {
        let at = at(event.time);
        let (text, tone): (SharedString, Tone) = match event.kind {
            EventKind::FixGained => {
                since = Some(at);
                continue;
            }
            EventKind::FixLost => {
                fix.extend(since.take().map(|from| (from, at)));
                continue;
            }
            EventKind::Jamming(level) => ("J".into(), Tone::Alert(level)),
            EventKind::Spoofing(level) => ("S".into(), Tone::Alert(level)),
            EventKind::Restart(start) => {
                let letter = match start {
                    Some(StartType::Cold) => "C",
                    Some(StartType::Warm) => "W",
                    Some(StartType::Hot) => "H",
                    None => "R",
                };
                (letter.into(), Tone::Restart)
            }
            EventKind::FirstFix(ttff_ms) => (
                format!("{:.1} s", f64::from(ttff_ms) / 1000.0).into(),
                Tone::Restart,
            ),
        };
        marks.push(Mark { at, text, tone });
    }
    fix.extend(since.map(|from| (from, range.1)));
    LaneMarks {
        file: range,
        fix,
        marks,
    }
}

/// The group time at `fraction` of the span.
fn time_at(fraction: f32, start: StreamTime, end: StreamTime) -> StreamTime {
    let span = (end.millis() - start.millis()) as f64;
    StreamTime(start.millis() + (f64::from(fraction.clamp(0.0, 1.0)) * span).round() as i64)
}

/// A seek target that shows the event: a paused replay reads the epochs
/// before the target, and the event's epoch starts at its time.
fn showing(event: StreamTime) -> StreamTime {
    StreamTime(event.millis() + 1)
}

/// Where the previous and next event count from. After a jump to an event
/// of another file, this file stands at its own epoch before the event,
/// which can be up to one epoch earlier. The jump target counts while the
/// replay is near it, so "next" does not stop at the same event again.
fn event_reference(position: StreamTime, last_jump: Option<StreamTime>) -> StreamTime {
    last_jump
        .filter(|jump| (jump.millis() - position.millis()).abs() <= JUMP_NEAR_MS)
        .unwrap_or(position)
}

/// The first event after `position`.
fn next_event<T: Clone>(
    markers: &[(StreamTime, T)],
    position: StreamTime,
) -> Option<(StreamTime, T)> {
    markers.iter().find(|(time, _)| *time > position).cloned()
}

/// The last event before `position`.
fn previous_event<T: Clone>(
    markers: &[(StreamTime, T)],
    position: StreamTime,
) -> Option<(StreamTime, T)> {
    markers
        .iter()
        .rev()
        .find(|(time, _)| *time < position)
        .cloned()
}

/// "2:05", or "1:02:05" for an hour or more.
fn clock(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    let (h, m, s) = (total / 3600, total / 60 % 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

pub struct Timeline {
    receiver: Entity<Receiver>,
    /// Where the lanes were drawn, for the pointer.
    track: Rc<Cell<Option<Bounds<Pixels>>>>,
    dragging: bool,
    /// The event the previous or next button went to.
    last_jump: Option<StreamTime>,
    _redraw: [Subscription; 2],
}

impl Timeline {
    pub fn new(receiver: Entity<Receiver>, cx: &mut Context<Self>) -> Self {
        sync::join(&receiver, cx);
        Self {
            _redraw: [
                redraw_on_snapshot(&receiver, cx),
                cx.observe_global::<ReplaySync>(|_, cx| cx.notify()),
            ],
            receiver,
            track: Rc::default(),
            dragging: false,
            last_jump: None,
        }
    }

    fn send(&self, command: GroupCommand, cx: &App) {
        sync::send(&self.receiver, command, cx);
    }

    fn seek_at(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let Some(bounds) = self.track.get() else {
            return;
        };
        let fraction = (x - bounds.origin.x) / bounds.size.width.max(px(1.));
        let group = sync::group(&self.receiver, cx);
        let target = time_at(fraction, group.start(), group.end());
        self.last_jump = None;
        self.send(GroupCommand::Seek(target), cx);
    }

    /// The events of the group with a label, in group time.
    fn events(group: &Group) -> Vec<(StreamTime, (Event, SharedString))> {
        group
            .markers()
            .into_iter()
            .map(|(time, event, lane)| (time, (event, lane.label.clone())))
            .collect()
    }
}

impl Render for Timeline {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(replay) = self.receiver.read(cx).link().replay else {
            return div();
        };
        let group = sync::group(&self.receiver, cx);
        let (start, end) = (group.start(), group.end());
        let position = sync::group_position(&self.receiver, &group, cx).unwrap_or(start);
        let length = end.seconds_since(start);
        let fraction = progress(position.seconds_since(start), length);
        // The position inside the file, also in a looping replay.
        let in_lap = time_at(fraction, start, end);
        let events = Self::events(&group);
        let theme = cx.theme();
        let muted = theme.muted_foreground;

        let icon_button = |id: &'static str, icon: Icon, tip: &'static str| {
            Button::new(id).ghost().small().icon(icon).tooltip(tip)
        };
        let play_pause = if replay.playing {
            icon_button("pause", IconName::Pause.into(), "Pause")
                .on_click(cx.listener(|this, _, _, cx| this.send(GroupCommand::Pause, cx)))
        } else {
            Button::new("play")
                .small()
                .primary()
                .icon(IconName::Play)
                .tooltip("Play")
                .on_click(cx.listener(|this, _, _, cx| this.send(GroupCommand::Play, cx)))
        };
        let to_start = icon_button("to-start", IconName::Undo2.into(), "To start").on_click(
            cx.listener(move |this, _, _, cx| {
                this.last_jump = None;
                this.send(GroupCommand::Seek(start), cx)
            }),
        );
        let jump = |id: &'static str,
                    icon: IconName,
                    which: &'static str,
                    to: Option<(StreamTime, (Event, SharedString))>| {
            let button = Button::new(id).ghost().small().icon(icon);
            match to {
                Some((time, (event, file))) => button
                    .tooltip(format!(
                        "{which} event: {} at {} in {file}",
                        event.kind.label(),
                        clock(time.seconds_since(start))
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.last_jump = Some(time);
                        this.send(GroupCommand::Seek(showing(time)), cx)
                    })),
                None => button
                    .tooltip(format!("No {} event", which.to_lowercase()))
                    .disabled(true),
            }
        };
        let reference = event_reference(in_lap, self.last_jump);
        let previous = jump(
            "previous-event",
            IconName::ChevronLeft,
            "Previous",
            previous_event(&events, reference),
        );
        let next = jump(
            "next-event",
            IconName::ChevronRight,
            "Next",
            next_event(&events, reference),
        );
        let speeds = SPEEDS.into_iter().enumerate().map(|(ix, speed)| {
            let button = Button::new(("speed", ix))
                .xsmall()
                .label(format!("{speed}×"));
            let button = if replay.speed == speed {
                button.primary()
            } else {
                button.ghost()
            };
            button.on_click(
                cx.listener(move |this, _, _, cx| this.send(GroupCommand::Speed(speed), cx)),
            )
        });
        let link = group.can_link.then(|| {
            let linked = group.linked;
            let button = Button::new("link-files").small();
            let button = if linked {
                button
                    .primary()
                    .label("Linked")
                    .tooltip("Play each file on its own")
            } else {
                button
                    .ghost()
                    .label("Link files")
                    .tooltip("Play all open files in step")
            };
            button.on_click(
                cx.listener(move |this, _, _, cx| sync::set_linked(&this.receiver, !linked, cx)),
            )
        });

        let border = theme.border;
        let separator = || div().w(px(1.)).h(px(16.)).mx_1().bg(border);
        let controls = h_flex()
            .gap_0p5()
            .child(to_start)
            .child(play_pause)
            .child(previous)
            .child(next)
            .child(separator())
            .children(speeds)
            .child(separator())
            .child(
                div()
                    .px_1()
                    .text_xs()
                    .text_color(theme.foreground)
                    .font(crate::theme::data_font(cx))
                    .child(format!(
                        "{} / {}",
                        clock(in_lap.seconds_since(start)),
                        clock(length)
                    )),
            )
            .child(div().flex_1())
            .child(chip("Fix", theme.success))
            .child(
                div()
                    .px_1()
                    .text_xs()
                    .text_color(muted)
                    .child("J jamming · S spoofing · C W H restart"),
            )
            .children(link);

        // A card like a debugger's toolbar, in a strip below the panel. The
        // strip takes the card's height, which grows with the lanes, so the
        // card never hides the last rows of a panel. The card is as wide as
        // the panel, so the lanes get all the width for a seek by pointer.
        let (popover, shadow) = (theme.popover, theme.border);
        div().flex_shrink_0().px_4().pt_1().pb_3().child(
            v_flex()
                .id("replay-bar")
                .w_full()
                .gap_1()
                .px_2()
                .pt_1()
                .pb_2()
                .rounded_lg()
                .border_1()
                .border_color(shadow)
                .bg(popover)
                .shadow_lg()
                .text_sm()
                .child(controls)
                .children(lanes_view(self, &group, fraction, cx).map(|lanes| lanes.px_1())),
        )
    }
}

/// The colors a lane needs, copied out of the theme for the canvas.
#[derive(Clone, Copy)]
struct LaneStyle {
    track: Hsla,
    fix: Hsla,
    warning: Hsla,
    critical: Hsla,
    restart: Hsla,
    ended: Hsla,
    playhead: Hsla,
}

/// The file names at the left and one lane for each file. None when the
/// group has no file yet.
fn lanes_view(
    timeline: &Timeline,
    group: &Group,
    fraction: f32,
    cx: &mut Context<Timeline>,
) -> Option<Div> {
    if group.lanes.is_empty() {
        return None;
    }
    let theme = cx.theme();
    let style = LaneStyle {
        // The bar is on a popover, where `muted` is too faint.
        track: theme.border,
        fix: theme.success.opacity(0.55),
        warning: theme.warning,
        critical: theme.danger,
        // Not the blue of the playhead, so a restart does not look like it.
        restart: theme.foreground,
        ended: theme.muted_foreground,
        playhead: theme.primary,
    };
    let (fg, muted, family) = (
        theme.foreground,
        theme.muted_foreground,
        theme.mono_font_family.clone(),
    );
    let (start, end) = (group.start(), group.end());
    let show_names = group.lanes.len() > 1;
    let names =
        v_flex()
            .gap_0p5()
            .flex_shrink_0()
            .children(group.lanes.iter().filter(|_| show_names).map(|lane| {
                div()
                    .h(px(LANE_HEIGHT))
                    .w(px(170.))
                    .overflow_hidden()
                    .text_xs()
                    .line_height(px(LANE_HEIGHT))
                    .text_color(if lane.own { fg } else { muted })
                    .child(lane.label.clone())
            }));
    let lanes = group.lanes.iter().enumerate().map(|(ix, lane)| {
        let marks = lane_marks(&lane.file, lane.shift_ms, start, end);
        let track = (ix == 0).then(|| timeline.track.clone());
        let family = family.clone();
        canvas(
            move |bounds, _, _| {
                if let Some(track) = track {
                    track.set(Some(bounds));
                }
            },
            move |bounds, _, window, cx| {
                paint_lane(bounds, &marks, fraction, style, family, window, cx)
            },
        )
        .h(px(LANE_HEIGHT))
        .w_full()
    });
    let track = v_flex()
        .id("replay-lanes")
        .flex_1()
        .gap_0p5()
        .cursor_pointer()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, event: &MouseDownEvent, _, cx| {
                this.dragging = true;
                this.seek_at(event.position.x, cx);
            }),
        )
        .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
            if this.dragging && event.pressed_button == Some(MouseButton::Left) {
                this.seek_at(event.position.x, cx);
            } else {
                this.dragging = false;
            }
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, _: &MouseUpEvent, _, _| this.dragging = false),
        )
        .children(lanes);
    Some(h_flex().gap_2().items_start().child(names).child(track))
}

fn paint_lane(
    bounds: Bounds<Pixels>,
    marks: &LaneMarks,
    playhead: f32,
    style: LaneStyle,
    family: SharedString,
    window: &mut Window,
    cx: &mut App,
) {
    let x = |fraction: f32| bounds.origin.x + bounds.size.width * fraction;
    let span = |(from, to): (f32, f32), color: Hsla, window: &mut Window| {
        let width = (x(to) - x(from)).max(px(1.));
        window.paint_quad(fill(
            Bounds::new(
                point(x(from), bounds.origin.y),
                size(width, bounds.size.height),
            ),
            color,
        ));
    };
    span(marks.file, style.track, window);
    // A file with many changes, such as one under attack, has more marks
    // than pixels. Fix parts closer than one pixel merge, and a mark or a
    // letter that would cover the one before it is left out, so the cost
    // of a frame depends on the width, not on the file.
    let pixel = 1.0 / f32::from(bounds.size.width).max(1.0);
    let mut fix = marks.fix.iter().copied().peekable();
    while let Some((from, mut to)) = fix.next() {
        while let Some(&(next_from, next_to)) = fix.peek() {
            if next_from > to + pixel {
                break;
            }
            to = to.max(next_to);
            fix.next();
        }
        span((from, to), style.fix, window);
    }
    // The end of the newest text, so the next text does not cover it.
    let (mut last_tick, mut text_end) = (f32::MIN, f32::MIN);
    for mark in &marks.marks {
        if mark.at < last_tick + 2.0 * pixel {
            continue;
        }
        last_tick = mark.at;
        let color = match mark.tone {
            Tone::Restart => style.restart,
            Tone::Alert(Level::Critical) => style.critical,
            Tone::Alert(level) if level.is_alert() => style.warning,
            Tone::Alert(_) => style.ended,
        };
        window.paint_quad(fill(
            Bounds::new(
                point(x(mark.at), bounds.origin.y),
                size(px(2.), bounds.size.height),
            ),
            color,
        ));
        if mark.at < text_end {
            continue;
        }
        // About 6 px for each character of the 10 px mono font, and a gap.
        text_end = mark.at + (mark.text.len() as f32 * 6.0 + 7.0) * pixel;
        Label {
            text: mark.text.clone(),
            size: px(10.),
            color,
            family: family.clone(),
            weight: FontWeight::BOLD,
        }
        .paint(
            point(
                x(mark.at) + px(3.),
                bounds.origin.y + bounds.size.height / 2.,
            ),
            Anchor::Left,
            window,
            cx,
        );
    }
    window.paint_quad(fill(
        Bounds::new(
            point(x(playhead) - px(1.), bounds.origin.y),
            size(px(2.), bounds.size.height),
        ),
        style.playhead,
    ));
}

#[cfg(test)]
mod tests {
    use gnss_core::time::StreamTime;

    use gnss_core::state::events::{Event, EventKind, StartType};
    use gnss_core::state::security::Level;

    use super::{
        Mark, Tone, clock, event_reference, lane_marks, next_event, previous_event, progress,
        time_at,
    };
    use crate::app::sync::FileSummary;

    #[test]
    fn a_lane_is_green_from_each_fix_to_its_loss_and_marks_each_alert() {
        let event = |ms, kind| Event {
            time: StreamTime(ms),
            kind,
        };
        // A file of 10 s that starts 2 s into a group of 20 s.
        let file = FileSummary {
            start: StreamTime(1_000),
            end: StreamTime(11_000),
            markers: vec![
                event(2_000, EventKind::FixGained),
                event(4_000, EventKind::FixLost),
                event(5_000, EventKind::Jamming(Level::Critical)),
                event(6_000, EventKind::FixGained),
                event(7_000, EventKind::Restart(Some(StartType::Cold))),
                event(9_000, EventKind::FirstFix(17_312)),
                event(10_000, EventKind::Restart(None)),
            ],
        };
        let marks = lane_marks(&file, -1_000, StreamTime(0), StreamTime(20_000));
        assert_eq!(marks.file, (0.1, 0.6));
        // The fix that is not lost lasts to the end of the file.
        assert_eq!(marks.fix, vec![(0.15, 0.25), (0.35, 0.6)]);
        let mark = |at, text: &str, tone| Mark {
            at,
            text: text.to_owned().into(),
            tone,
        };
        assert_eq!(
            marks.marks,
            vec![
                mark(0.3, "J", Tone::Alert(Level::Critical)),
                mark(0.4, "C", Tone::Restart),
                mark(0.5, "17.3 s", Tone::Restart),
                mark(0.55, "R", Tone::Restart),
            ]
        );
    }

    #[test]
    fn the_bar_is_full_at_the_end_of_the_file_and_starts_again_in_a_loop() {
        assert_eq!(progress(0.0, 345.0), 0.0);
        assert_eq!(progress(86.25, 345.0), 0.25);
        assert_eq!(progress(345.0, 345.0), 1.0);
        assert_eq!(progress(431.25, 345.0), 0.25);
        assert_eq!(progress(0.0, 0.0), 0.0);
        // A file that waits for its start in a sync is before the bar.
        assert_eq!(progress(-2.0, 345.0), 0.0);
    }

    #[test]
    fn a_pointer_seeks_to_its_place_on_the_span_and_events_step_from_the_position() {
        let (start, end) = (StreamTime(1_000), StreamTime(5_000));
        assert_eq!(time_at(0.0, start, end), start);
        assert_eq!(time_at(0.25, start, end), StreamTime(2_000));
        assert_eq!(
            time_at(1.5, start, end),
            end,
            "a drag past the end stops at it"
        );

        let events = [(StreamTime(2_000), 'a'), (StreamTime(3_000), 'b')];
        // After a jump to an event, the replay stands at the event's epoch:
        // next goes on and previous goes back.
        assert_eq!(next_event(&events, StreamTime(2_000)), Some(events[1]));
        assert_eq!(previous_event(&events, StreamTime(3_000)), Some(events[0]));
        assert_eq!(next_event(&events, StreamTime(3_000)), None);
        assert_eq!(previous_event(&events, StreamTime(2_000)), None);

        // A jump to an event of another file at 2.0 s leaves this file at
        // its epoch of 1.2 s. Next goes on from the event, not to it again.
        let at = event_reference(StreamTime(1_200), Some(StreamTime(2_000)));
        assert_eq!(next_event(&events, at), Some(events[1]));
        // Once the replay plays on, the jump no longer counts.
        let later = event_reference(StreamTime(4_500), Some(StreamTime(2_000)));
        assert_eq!(previous_event(&events, later), Some(events[1]));
    }

    #[test]
    fn the_clock_shows_minutes_and_hours() {
        assert_eq!(clock(5.0), "0:05");
        assert_eq!(clock(345.9), "5:45");
        assert_eq!(clock(3_725.0), "1:02:05");
    }
}
