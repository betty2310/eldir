//! How the position behaves over time, with no map: static, moving,
//! drifting, or jumped, how far it wanders from a reference, and how it
//! moves. Owner: the motion slice.
//!
//! `gnss_core::state::motion` decides the kind of motion at each epoch.
//! This panel shows the newest one in words, the positions of the time span
//! on a plot around the reference, and the offset and the speed on time
//! charts, which shade the times when the position did not hold still.
//!
//! The panel computes its numbers and lines once for each new position, not
//! for each frame.

use std::rc::Rc;

use gnss_core::ring::Ring;
use gnss_core::state::motion::{Enu, MotionKind, MotionStore, Origin, Place, TrackPoint, Wander};
use gnss_core::state::series::{SERIES_HISTORY, Sample, Series};
use gnss_core::time::StreamTime;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::*;

use super::charts::{DEFAULT_SPAN_S, SPANS};
use crate::app::receiver::Receiver;
use crate::theme::palette;
use crate::widgets::chart::{Band, ChartLine, TimeChart, linear_scale, time_chart, unit_label};
use crate::widgets::layout::{heading, panel_body, placeholder, swatch};
use crate::widgets::paint::{Anchor, Label, circle, line};

/// The most dots on the plot. A longer time gives one dot for each equal
/// step of time.
const MAX_DOTS: f64 = 300.;
/// A chart line keeps the lowest and the highest value of this many equal
/// steps of time, which is more than a chart has pixels.
const LINE_STEPS: f64 = 1500.;
/// How long the view stays when no new position arrives.
const KEEP_VIEW_S: f64 = 0.25;
/// With no NAV-PVT for this time, the state is old.
const STALE_S: f64 = 5.;

pub struct MotionPanel {
    receiver: Entity<Receiver>,
    span_s: f64,
    /// The reference that the user set. Without one, it is the mean
    /// position of the time span.
    pinned: Option<Place>,
    /// None when a position arrived, or the span or the reference changed.
    view: Option<Rc<View>>,
    _redraw: Subscription,
}

impl MotionPanel {
    pub fn new(receiver: Entity<Receiver>, cx: &mut Context<Self>) -> Self {
        Self {
            _redraw: cx.observe(&receiver, |this, _, cx| this.on_snapshot(cx)),
            receiver,
            span_s: DEFAULT_SPAN_S,
            pinned: None,
            view: None,
        }
    }

    /// Most snapshots bring no new position, and then the view stays for a
    /// moment. It still moves on when the positions stop.
    fn on_snapshot(&mut self, cx: &mut Context<Self>) {
        let state = self.receiver.read(cx).state();
        let is_new = |view: &Rc<View>| {
            let age = state
                .health
                .last_frame
                .map(|now| now.seconds_since(view.now));
            state.motion.track.last() != Some(&view.newest)
                || !age.is_some_and(|age| (0. ..KEEP_VIEW_S).contains(&age))
        };
        if self.view.as_ref().is_none_or(is_new) {
            self.refresh(cx);
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.view = None;
        cx.notify();
    }

    fn view(&mut self, cx: &App) -> Option<Rc<View>> {
        if self.view.is_none() {
            let state = self.receiver.read(cx).state();
            let now = state.health.last_frame?;
            self.view = View::new(&state.motion, now, self.span_s, self.pinned).map(Rc::new);
        }
        self.view.clone()
    }

    /// The time spans at the left, and the reference at the right.
    fn toolbar(&self, view: &View, cx: &mut Context<Self>) -> Div {
        let newest = view.newest.place;
        let choice = |button: Button, selected: bool| match selected {
            true => button.small().primary(),
            false => button.small().ghost(),
        };
        let spans = SPANS.into_iter().enumerate().map(|(ix, (span, label))| {
            choice(
                Button::new(("motion-span", ix)).label(label),
                self.span_s == span,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.span_s = span;
                this.refresh(cx);
            }))
        });
        let mean = choice(
            Button::new("motion-mean").label("Mean"),
            self.pinned.is_none(),
        )
        .tooltip("Measure from the mean position of the time span")
        .on_click(cx.listener(|this, _, _, cx| {
            this.pinned = None;
            this.refresh(cx);
        }));
        let pin = choice(
            Button::new("motion-pin").label("Set here"),
            self.pinned.is_some(),
        )
        .tooltip("Measure from the position of the receiver now")
        .on_click(cx.listener(move |this, _, _, cx| {
            this.pinned = newest.or(this.pinned);
            this.refresh(cx);
        }));
        h_flex()
            .flex_wrap()
            .justify_between()
            .gap_x_2()
            .child(h_flex().gap_1().children(spans))
            .child(
                h_flex()
                    .gap_1()
                    .child(heading("Reference", cx).pr_1())
                    .child(mean)
                    .child(pin),
            )
    }
}

impl Render for MotionPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(view) = self.view(cx) else {
            let note = match self.receiver.read(cx).state().pvt.pvt {
                Some(_) => "No fix yet. The view starts with the first position.",
                None => "No NAV-PVT message yet.",
            };
            return panel_body()
                .id("motion")
                .child(placeholder(note, cx))
                .into_any_element();
        };
        let body = panel_body()
            .id("motion")
            .gap_2()
            .overflow_y_scroll()
            .child(self.toolbar(&view, cx))
            .child(headline(&view, cx));
        let Some(wander) = &view.wander else {
            return body
                .child(placeholder("No position in this time span.", cx))
                .into_any_element();
        };
        body.child(numbers(&view, wander, cx))
            .child(
                // Side by side in a wide pane, and one below the other in a
                // narrow one.
                h_flex()
                    .flex_1()
                    .flex_wrap()
                    .items_stretch()
                    .gap_4()
                    .child(
                        plot(view.clone(), cx)
                            .flex_1()
                            .min_w(px(200.))
                            .min_h(px(170.)),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(230.))
                            .min_h(px(176.))
                            .gap_1()
                            .child(offset_chart(&view, cx))
                            .child(speed_chart(&view, cx)),
                    ),
            )
            .into_any_element()
    }
}

/// What the panel shows of one snapshot.
struct View {
    now: StreamTime,
    span_s: f64,
    newest: TrackPoint,
    /// When the newest kind of motion started.
    since: StreamTime,
    /// The largest step of the last seconds.
    jump: Enu,
    /// None when the time span has no position.
    wander: Option<Wander>,
    /// The positions to draw, seen from the reference, oldest first. None
    /// is a gap.
    trail: Vec<Option<(StreamTime, Enu, MotionKind)>>,
    /// Holds the whole trail and the reference.
    radius_m: f64,
    east: Line,
    north: Line,
    up: Line,
    offset_range: (f32, f32),
    speed: Line,
    position_speed: Line,
    top_speed: f32,
    /// The times that were not static.
    unrest: Vec<(StreamTime, StreamTime, MotionKind)>,
}

impl View {
    /// None before the first fix.
    fn new(
        store: &MotionStore,
        now: StreamTime,
        span_s: f64,
        pinned: Option<Place>,
    ) -> Option<Self> {
        let newest = *store.track.last()?;
        let span_ms = span_s * 1000.;
        let start = StreamTime(now.millis() - span_ms as i64);
        let reference = pinned.or_else(|| store.mean_place(start));
        let origin = reference.map(Origin::new);
        let mut view = Self {
            now,
            span_s,
            newest,
            since: store.since()?,
            jump: store.newest_jump().unwrap_or_default(),
            wander: reference.and_then(|reference| store.wander(start, reference)),
            trail: Vec::new(),
            radius_m: 0.,
            east: Line::new(),
            north: Line::new(),
            up: Line::new(),
            offset_range: (0., 0.),
            speed: Line::new(),
            position_speed: Line::new(),
            top_speed: 0.,
            unrest: Vec::new(),
        };
        // The steps start at a fixed time, so the dots stay in place while
        // the time span moves on.
        let step_ms = (span_ms / MAX_DOTS).max(1.) as i64;
        let line_step_ms = (span_ms / LINE_STEPS).max(1.) as i64;
        let mut last_step = None;
        let mut farthest: f64 = 0.;
        for ix in store.first_at_or_after(start)..store.track.len() {
            let Some(point) = store.track.get(ix) else {
                break;
            };
            let line_step = point.time.millis().div_euclid(line_step_ms);
            let offset = point.place.zip(origin).map(|(place, from)| from.to(place));
            let nan = f64::NAN;
            let shown = offset.unwrap_or(Enu {
                east: nan,
                north: nan,
                up: nan,
            });
            for (line, value) in [
                (&mut view.east, shown.east),
                (&mut view.north, shown.north),
                (&mut view.up, shown.up),
            ] {
                line.push(line_step, point.time, value as f32);
                // `min` and `max` skip a value that is not a number.
                let (low, high) = view.offset_range;
                view.offset_range = (low.min(value as f32), high.max(value as f32));
            }
            let settled = offset.is_some() && point.motion.kind != MotionKind::Settling;
            let rate = match settled {
                true => point.motion.position_rate.horizontal(),
                false => nan,
            };
            for (line, value) in [
                (&mut view.speed, point.speed_mps),
                (&mut view.position_speed, rate),
            ] {
                line.push(line_step, point.time, value as f32);
                view.top_speed = view.top_speed.max(value as f32);
            }

            let step = offset.map(|_| point.time.millis().div_euclid(step_ms));
            let dot = offset.map(|offset| (point.time, offset, point.motion.kind));
            farthest = farthest.max(offset.map_or(0., Enu::horizontal));
            match view.trail.last_mut() {
                // The newest position of each step.
                Some(last) if step == last_step => *last = dot,
                _ => view.trail.push(dot),
            }
            last_step = step;

            let kind = point.motion.kind;
            match view.unrest.last_mut() {
                Some((_, end, open)) if *end == point.time && *open == kind => {}
                _ if unrest_kind(kind) => view.unrest.push((point.time, now, kind)),
                _ => {}
            }
            // The kind holds until the next point, but not for long after
            // the newest one.
            let hold = StreamTime(point.time.millis() + (STALE_S * 1000.) as i64);
            let next = store
                .track
                .get(ix + 1)
                .map_or(now.min(hold), |next| next.time);
            if let Some((_, end, _)) = view.unrest.last_mut().filter(|_| unrest_kind(kind)) {
                *end = next;
            }
        }
        view.radius_m = plot_radius(farthest);
        for line in [
            &mut view.east,
            &mut view.north,
            &mut view.up,
            &mut view.speed,
            &mut view.position_speed,
        ] {
            line.finish();
        }
        Some(view)
    }
}

impl View {
    /// How long no position arrived, when that is too long for the newest
    /// state to be true. A lost fix is a state of its own.
    fn silent_s(&self) -> Option<f64> {
        let silent_s = self.now.seconds_since(self.newest.time);
        (self.newest.place.is_some() && silent_s > STALE_S).then_some(silent_s)
    }
}

/// A chart line that keeps each spike and each gap, but not each sample, so
/// that one hour at 10 Hz does not cost more in each frame than a minute.
struct Line {
    samples: Series,
    /// The step now open, with its lowest and highest sample.
    open: Option<(i64, Sample, Sample)>,
}

impl Line {
    fn new() -> Self {
        Self {
            samples: Ring::new(SERIES_HISTORY),
            open: None,
        }
    }

    /// `step` is the number of the step that holds `time`.
    fn push(&mut self, step: i64, time: StreamTime, value: f32) {
        let sample = Sample { time, value };
        if value.is_nan() {
            self.finish();
            self.samples.push(sample);
            return;
        }
        match &mut self.open {
            Some((open, low, high)) if *open == step => {
                if value < low.value {
                    *low = sample;
                } else if value > high.value {
                    *high = sample;
                }
            }
            _ => {
                self.finish();
                self.open = Some((step, sample, sample));
            }
        }
    }

    /// Writes the open step, in the order of time.
    fn finish(&mut self) {
        let Some((_, low, high)) = self.open.take() else {
            return;
        };
        let (first, second) = match low.time <= high.time {
            true => (low, high),
            false => (high, low),
        };
        self.samples.push(first);
        if second != first {
            self.samples.push(second);
        }
    }
}

fn unrest_kind(kind: MotionKind) -> bool {
    matches!(
        kind,
        MotionKind::Moving | MotionKind::Drifting | MotionKind::Jumped
    )
}

/// The smallest round radius of 1, 2, or 5 that holds `farthest`. A
/// position without RTK has steps of 1 cm, so 2 cm is the least.
fn plot_radius(farthest: f64) -> f64 {
    let wanted = (farthest * 1.02).max(0.02);
    let magnitude = 10f64.powf(wanted.log10().floor());
    [1., 2., 5., 10.]
        .into_iter()
        .map(|factor| factor * magnitude)
        .find(|radius| *radius >= wanted * (1. - 1e-9))
        .unwrap_or(10. * magnitude)
}

fn kind_color(kind: MotionKind, cx: &App) -> Hsla {
    let theme = cx.theme();
    match kind {
        MotionKind::Static => theme.success,
        // To move is not good or bad, so it has no state color.
        MotionKind::Moving => palette(cx).series[0],
        MotionKind::Drifting => theme.warning,
        MotionKind::Jumped | MotionKind::NoFix => theme.danger,
        MotionKind::Settling => theme.muted_foreground,
    }
}

/// The state in one word, how long it lasts, and what it means.
fn headline(view: &View, cx: &App) -> Div {
    let theme = cx.theme();
    let kind = view.newest.motion.kind;
    let (state, color, time_s, detail) = match view.silent_s() {
        // The last state says nothing about now.
        Some(silent_s) => (
            "No position",
            theme.warning,
            silent_s,
            format!("No NAV-PVT arrives. The last state was {}.", kind.label()),
        ),
        None => (
            kind.label(),
            kind_color(kind, cx),
            view.now.seconds_since(view.since),
            explain(view),
        ),
    };
    h_flex()
        .flex_wrap()
        .items_baseline()
        .gap_x_3()
        .child(
            div()
                .text_2xl()
                .font_weight(FontWeight::BOLD)
                .text_color(color)
                .child(state),
        )
        .child(
            div()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(format!("for {}", duration(time_s))),
        )
        .child(div().max_w_full().text_sm().child(detail))
}

fn explain(view: &View) -> String {
    let motion = &view.newest.motion;
    match motion.kind {
        MotionKind::NoFix => "The receiver has no position that it trusts.".to_owned(),
        MotionKind::Settling => "The fix is too new to tell.".to_owned(),
        MotionKind::Static => "The position and the velocity hold still.".to_owned(),
        MotionKind::Moving => {
            let (level, up) = (motion.speed_mps, motion.velocity.up);
            if up.abs() > 5. * level {
                return vertical(up);
            }
            let mut text = format!("{} ({:.1} km/h)", speed(level), level * 3.6);
            if motion.velocity.horizontal() > 0.5 * level {
                text.push_str(&format!(" toward {}", direction(motion.velocity)));
            } else {
                text.push_str(", with no steady direction");
            }
            if up.abs() > 0.1 && up.abs() > 0.1 * level {
                text.push_str(&format!(", {}", vertical(up)));
            }
            text
        }
        MotionKind::Drifting => {
            let rate = motion.position_rate;
            let way = if rate.up.abs() > rate.horizontal() {
                vertical(rate.up)
            } else {
                format!("{} toward {}", speed(rate.horizontal()), direction(rate))
            };
            format!("{way}, but the velocity says still.")
        }
        MotionKind::Jumped => {
            let way = if view.jump.up.abs() > view.jump.horizontal() {
                format!(
                    "{} {}",
                    meters(view.jump.up.abs()),
                    up_or_down(view.jump.up)
                )
            } else {
                format!(
                    "{} toward {}",
                    meters(view.jump.horizontal()),
                    direction(view.jump)
                )
            };
            format!("{way}, which the velocity does not explain.")
        }
    }
}

fn up_or_down(up: f64) -> &'static str {
    if up < 0. { "down" } else { "up" }
}

/// Such as "2.39 m/s up".
fn vertical(up: f64) -> String {
    format!("{} {}", speed(up.abs()), up_or_down(up))
}

fn numbers(view: &View, wander: &Wander, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    let mono = crate::theme::data_font(cx);
    let far = |way: Enu| match way.horizontal() {
        // The direction of a few millimeters is noise.
        m if m < 0.01 => meters(m),
        m => format!("{} {}", meters(m), compass(way.heading_deg())),
    };
    let sign = if wander.newest.up < 0. { "−" } else { "+" };
    let mut cells = vec![
        ("From reference", far(wander.newest)),
        (
            "Height",
            format!("{sign}{}", meters(wander.newest.up.abs())),
        ),
        (
            "50 / 95% within",
            format!(
                "{} / {}",
                meters(wander.within_50_m),
                meters(wander.within_95_m)
            ),
        ),
        ("Start to now", far(wander.net)),
    ];
    if let Some((time, step)) = wander.largest_step {
        let ago = view.now.seconds_since(time);
        let ago = match ago {
            ago if ago < 60. => duration(ago),
            ago => format!("{:.0} min", (ago / 60.).floor()),
        };
        cells.push(("Largest step", format!("{}, {ago} ago", far(step))));
    }
    h_flex()
        .flex_wrap()
        .gap_x_4()
        .gap_y_1()
        .children(cells.into_iter().map(|(name, value)| {
            v_flex()
                .child(div().text_xs().text_color(muted).child(name))
                .child(div().text_sm().font(mono.clone()).child(value))
        }))
}

fn offset_chart(view: &View, cx: &App) -> Div {
    let colors = palette(cx).series;
    let lines = [
        (colors[0], &view.east.samples, "East"),
        (colors[1], &view.north.samples, "North"),
        (colors[2], &view.up.samples, "Up"),
    ];
    chart(
        "From reference",
        &lines,
        view.offset_range,
        ["cm", "m"],
        view,
        cx,
    )
}

fn speed_chart(view: &View, cx: &App) -> Div {
    let colors = palette(cx).series;
    let lines = [
        (colors[0], &view.speed.samples, "Velocity"),
        (colors[1], &view.position_speed.samples, "Position"),
    ];
    chart(
        "Speed",
        &lines,
        (0., view.top_speed),
        ["cm/s", "m/s"],
        view,
        cx,
    )
}

fn chart(
    title: &'static str,
    lines: &[(Hsla, &Series, &'static str)],
    (min, max): (f32, f32),
    [hundredths, ones]: [&str; 2],
    view: &View,
    cx: &App,
) -> Div {
    let legend = lines
        .iter()
        .map(|(color, _, name)| swatch(*color, *name, cx));
    let head = h_flex()
        .flex_wrap()
        .gap_x_3()
        .child(heading(title, cx))
        .children(legend);
    let scale = linear_scale(min, max, |value, step| {
        // "1.5 m" reads better than "150 cm".
        let unit = if step < 0.1 {
            (0.01, hundredths)
        } else {
            (1., ones)
        };
        unit_label(value, step, &[unit])
    });
    let chart = scale.map(|(scale, ticks)| {
        // The panes are small: every second label when there are many.
        let every = if ticks.len() > 4 { 2 } else { 1 };
        let chart = TimeChart {
            lines: lines
                .iter()
                .map(|(color, samples, _)| ChartLine {
                    color: *color,
                    samples: (*samples).clone(),
                    width: px(1.5),
                    dot: true,
                })
                .collect(),
            scale,
            ticks: ticks.into_iter().step_by(every).collect(),
            bands: view
                .unrest
                .iter()
                .map(|&(start, end, kind)| Band {
                    start,
                    end,
                    color: kind_color(kind, cx),
                })
                .collect(),
            now: view.now,
            span_s: view.span_s,
        };
        time_chart(chart, cx).w_full().flex_1().min_h(px(70.))
    });
    v_flex().flex_1().child(head).children(chart)
}

#[derive(Clone)]
struct Style {
    disc: Hsla,
    ring: Hsla,
    spoke: Hsla,
    background: Hsla,
    label: Hsla,
    north: Hsla,
    trail: Hsla,
    state: Hsla,
    moving: Hsla,
    drifting: Hsla,
    jumped: Hsla,
    family: SharedString,
}

impl Style {
    /// The color of a position. One that holds still has no color, so the
    /// others stand out.
    fn dot(&self, kind: MotionKind) -> Hsla {
        match kind {
            MotionKind::Moving => self.moving,
            MotionKind::Drifting => self.drifting,
            MotionKind::Jumped => self.jumped,
            _ => self.trail,
        }
    }
}

/// The positions of the time span around the reference, north up, and the
/// names of the colors on the plot and behind the charts.
fn plot(view: Rc<View>, cx: &App) -> Div {
    let names = [MotionKind::Moving, MotionKind::Drifting, MotionKind::Jumped]
        .into_iter()
        .filter(|kind| view.unrest.iter().any(|(_, _, shown)| shown == kind))
        .map(|kind| swatch(kind_color(kind, cx), kind.label(), cx));
    let names = v_flex().absolute().top_0().left_0().children(names);
    let theme = cx.theme();
    let style = Style {
        disc: theme.muted.opacity(0.45),
        ring: theme.border,
        spoke: theme.border.opacity(0.5),
        background: theme.background,
        label: theme.muted_foreground,
        north: theme.primary,
        trail: theme.foreground,
        state: kind_color(view.newest.motion.kind, cx),
        moving: kind_color(MotionKind::Moving, cx),
        drifting: kind_color(MotionKind::Drifting, cx),
        jumped: kind_color(MotionKind::Jumped, cx),
        family: theme.font_family.clone(),
    };
    let picture = canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| paint_plot(bounds, &view, &style, window, cx),
    );
    div()
        .relative()
        .child(picture.absolute().size_full())
        .child(names)
}

fn paint_plot(
    bounds: Bounds<Pixels>,
    view: &View,
    style: &Style,
    window: &mut Window,
    cx: &mut App,
) {
    let center = bounds.center();
    let radius = f32::from(bounds.size.width.min(bounds.size.height)) / 2. - 20.;
    if radius <= 20. {
        return;
    }
    let scale = f64::from(radius) / view.radius_m;
    let at = |offset: Enu| {
        point(
            center.x + px((offset.east * scale) as f32),
            center.y - px((offset.north * scale) as f32),
        )
    };
    let label = |text: String, color: Hsla| Label {
        text: text.into(),
        size: px(11.),
        color,
        family: style.family.clone(),
        weight: FontWeight::NORMAL,
    };

    circle(center, px(radius), style.disc, style.ring, px(1.), window);
    circle(
        center,
        px(radius / 2.),
        transparent_black(),
        style.ring,
        px(1.),
        window,
    );
    for (text, x, y) in [("N", 0., -1.), ("E", 1., 0.), ("S", 0., 1.), ("W", -1., 0.)] {
        let to = |r: f32| point(center.x + px(r * x), center.y + px(r * y));
        line(center, to(radius), style.spoke, window);
        let color = if text == "N" {
            style.north
        } else {
            style.label
        };
        let letter = Label {
            weight: FontWeight::SEMIBOLD,
            ..label(text.to_owned(), color)
        };
        letter.paint(to(radius + 11.), Anchor::Center, window, cx);
    }

    paint_trail(view, style, at, window);

    // The distance of each ring, on top of the trail.
    for part in [1., 0.5] {
        let place = point(center.x + px(4.), center.y - px(radius * part as f32 - 8.));
        label(ring_label(view.radius_m * part), style.label).paint(place, Anchor::Left, window, cx);
    }

    let Some((_, newest, _)) = view.trail.iter().rev().find_map(|dot| *dot) else {
        return;
    };
    let dot = at(newest);
    let accuracy = (view.newest.h_acc_m * scale) as f32;
    let note = if accuracy <= radius {
        // It can go over the edge of the plot, but not over the charts.
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            let (inside, edge) = (style.state.opacity(0.1), style.state.opacity(0.6));
            circle(dot, px(accuracy), inside, edge, px(1.), window);
        });
        format!("Circle: hAcc {}", meters(view.newest.h_acc_m))
    } else if view.newest.h_acc_m.is_finite() {
        format!("hAcc {}, wider than the plot", meters(view.newest.h_acc_m))
    } else {
        String::new()
    };
    let corner = point(
        bounds.origin.x,
        bounds.origin.y + bounds.size.height - px(8.),
    );
    label(note, style.label).paint(corner, Anchor::Left, window, cx);

    let motion = &view.newest.motion;
    match motion.kind {
        MotionKind::Moving if motion.velocity.horizontal() > 0.5 * motion.speed_mps => {
            paint_arrow(dot, motion.velocity, style.state, window);
        }
        MotionKind::Drifting => paint_arrow(dot, motion.position_rate, style.state, window),
        _ => {}
    }
    circle(dot, px(6.), style.state, style.background, px(2.), window);
}

/// A dot for each position, fainter with age, and one thin line through
/// them, which ends at a loss of the fix.
fn paint_trail(view: &View, style: &Style, at: impl Fn(Enu) -> Point<Pixels>, window: &mut Window) {
    // One path for the whole line: a GPU draws each path in a pass over its
    // whole area.
    let mut path = PathBuilder::stroke(px(1.));
    let mut before: Option<Point<Pixels>> = None;
    let mut dots = Vec::with_capacity(view.trail.len());
    for dot in &view.trail {
        let Some((time, offset, kind)) = *dot else {
            before = None;
            continue;
        };
        let place = at(offset);
        // Many positions of a still receiver are on one pixel.
        let moved = before
            .is_none_or(|b| f32::from(b.x - place.x).abs() + f32::from(b.y - place.y).abs() >= 1.);
        if !moved {
            continue;
        }
        match before {
            Some(_) => path.line_to(place),
            None => path.move_to(place),
        }
        let age = (view.now.seconds_since(time) / view.span_s).clamp(0., 1.) as f32;
        let fresh = 1. - age;
        dots.push((place, style.dot(kind).opacity(0.2 + 0.7 * fresh * fresh)));
        before = Some(place);
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, style.trail.opacity(0.2));
    }
    for (place, color) in dots {
        circle(place, px(2.), color, transparent_black(), px(0.), window);
    }
}

fn paint_arrow(from: Point<Pixels>, way: Enu, color: Hsla, window: &mut Window) {
    let length = way.horizontal();
    if length <= 0. {
        return;
    }
    let (x, y) = ((way.east / length) as f32, (-way.north / length) as f32);
    // `along` the arrow and `side` of it, in pixels.
    let at = |along: f32, side: f32| {
        point(
            from.x + px(along * x - side * y),
            from.y + px(along * y + side * x),
        )
    };
    let mut path = PathBuilder::stroke(px(2.));
    path.move_to(from);
    path.line_to(at(28., 0.));
    path.move_to(at(21., -5.));
    path.line_to(at(28., 0.));
    path.line_to(at(21., 5.));
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// A distance with the digits that matter, such as "1.4 cm", "2.53 m",
/// "84.2 m", or "1.25 km".
fn meters(m: f64) -> String {
    match m {
        m if m < 0.1 => format!("{:.1} cm", m * 100.),
        m if m < 10. => format!("{m:.2} m"),
        m if m < 1000. => format!("{m:.1} m"),
        m => format!("{:.2} km", m / 1000.),
    }
}

/// A speed such as "0.7 cm/s" or "2.51 m/s".
fn speed(mps: f64) -> String {
    match mps {
        v if v < 0.1 => format!("{:.1} cm/s", v * 100.),
        v => format!("{v:.2} m/s"),
    }
}

/// The distance of a ring, which is a round number, such as "2.5 cm" or
/// "50 m".
fn ring_label(m: f64) -> String {
    let (value, unit) = match m {
        m if m < 1. => (m * 100., "cm"),
        m if m < 1000. => (m, "m"),
        m => (m / 1000., "km"),
    };
    format!("{} {unit}", (value * 10.).round() / 10.)
}

/// A time such as "42 s", "3 min 20 s", or "1 h 5 min".
fn duration(seconds: f64) -> String {
    let s = seconds.max(0.) as u64;
    match s {
        0..60 => format!("{s} s"),
        60..3600 => format!("{} min {} s", s / 60, s % 60),
        _ => format!("{} h {} min", s / 3600, s / 60 % 60),
    }
}

fn compass(heading_deg: f64) -> &'static str {
    const NAMES: [&str; 8] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
    NAMES[(heading_deg / 45.).round() as usize % NAMES.len()]
}

/// Such as "S (187°)".
fn direction(way: Enu) -> String {
    let heading = way.heading_deg();
    format!("{} ({:.0}°)", compass(heading), heading.round() % 360.)
}

#[cfg(test)]
mod tests {
    use gnss_core::frame::{Frame, Protocol};
    use gnss_core::msg::{FixType, Message, NavPvt};
    use gnss_core::state::FrameCx;
    use gnss_core::state::motion::{MotionKind, MotionStore};
    use gnss_core::time::StreamTime;

    use super::{Line, View, compass, duration, meters, plot_radius, ring_label};

    #[test]
    fn writes_distances_times_and_directions() {
        let texts = [0.014, 0.0999, 0.1, 9.99, 84.23, 1250.].map(meters);
        assert_eq!(
            texts,
            ["1.4 cm", "10.0 cm", "0.10 m", "9.99 m", "84.2 m", "1.25 km"]
        );
        let texts = [0.025, 0.5, 2.5, 50., 1000.].map(ring_label);
        assert_eq!(texts, ["2.5 cm", "50 cm", "2.5 m", "50 m", "1 km"]);
        let texts = [59.9, 60., 3599., 3900.].map(duration);
        assert_eq!(texts, ["59 s", "1 min 0 s", "59 min 59 s", "1 h 5 min"]);
        let names = [0., 22.4, 22.6, 187., 337.6, 359.9].map(compass);
        assert_eq!(names, ["N", "N", "NE", "S", "N", "N"]);
    }

    #[test]
    fn the_plot_holds_the_farthest_position_in_a_round_radius() {
        let radii = [0., 0.03, 0.9, 1., 4.9, 84., 623.].map(plot_radius);
        assert_eq!(
            radii.map(|r| (r * 100.).round()),
            [2., 5., 100., 200., 500., 10_000., 100_000.]
        );
    }

    /// 1 Hz for 200 s: still, then 5 s with no fix, then 1 m/s north.
    fn store() -> MotionStore {
        let mut store = MotionStore::default();
        let mut lat_deg = 21.;
        for second in 1..=200 {
            let moves = second > 105;
            lat_deg += if moves { 1. / 110_717. } else { 0. };
            let velocity = if moves { 1. } else { 0. };
            let msg = Message::NavPvt(NavPvt {
                itow_ms: second * 1000,
                gnss_fix_ok: !(101..=105).contains(&second),
                fix_type: FixType::Fix3D,
                lat_deg,
                lon_deg: 105.,
                h_acc_m: 2.5,
                v_acc_m: 3.5,
                vel_n_mps: velocity,
                ground_speed_mps: velocity,
                speed_acc_mps: 0.2,
                ..NavPvt::default()
            });
            let frame = Frame {
                protocol: Protocol::Nmea,
                offset: 0,
                bytes: Vec::new().into(),
            };
            store.apply(&FrameCx {
                time: StreamTime(i64::from(second) * 1000),
                frame: &frame,
                msg: &msg,
            });
        }
        store
    }

    #[test]
    fn a_view_holds_only_its_time_span_and_breaks_at_a_lost_fix() {
        let store = store();
        let view = |span_s| View::new(&store, StreamTime(200_000), span_s, None).unwrap();

        let all = view(300.);
        let gaps = all.trail.iter().filter(|dot| dot.is_none()).count();
        assert_eq!((all.trail.len(), gaps), (196, 1));
        assert_eq!(all.up.samples.len(), 196);
        // One band from the first moving epoch to now.
        let [(start, end, MotionKind::Moving)] = all.unrest[..] else {
            panic!("{:?}", all.unrest);
        };
        assert!((106_000..110_000).contains(&start.millis()));
        assert_eq!(end, StreamTime(200_000));

        // The last minute: 60 m to the north, 30 m on each side of the mean.
        let minute = view(60.);
        assert!(minute.trail.iter().all(Option::is_some));
        assert_eq!(minute.radius_m, 50.);
        let net = minute.wander.unwrap().net;
        assert!((net.north - 60.).abs() < 0.1, "{net:?}");

        // An hour has fewer dots than positions, and keeps the gap.
        let hour = view(3600.);
        assert!(hour.trail.len() < 30);
        assert_eq!(hour.trail.iter().filter(|dot| dot.is_none()).count(), 1);
    }

    #[test]
    fn a_long_line_keeps_each_spike_and_gap() {
        // 10 Hz in steps of 2 s: a spike up, a dip, and a gap.
        let mut line = Line::new();
        for n in 0..1000 {
            let value = match n {
                333 => 9.,
                337 => -9.,
                500 => f32::NAN,
                _ => 1.,
            };
            line.push(n / 20, StreamTime(n * 100), value);
        }
        line.finish();
        let samples: Vec<_> = line.samples.iter().map(|s| (s.time.0, s.value)).collect();
        assert!(samples.len() < 60);
        assert!(samples.contains(&(33_300, 9.)) && samples.contains(&(33_700, -9.)));
        assert_eq!(samples.iter().filter(|(_, v)| v.is_nan()).count(), 1);
        assert!(samples.is_sorted_by_key(|(time, _)| *time));
    }
}
