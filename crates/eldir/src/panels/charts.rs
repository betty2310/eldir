//! Values over time: hAcc, clock bias and drift, C/N0, AGC, and the CW
//! jamming indicator. Owner: the time charts slice.
//!
//! Each chart has its own row in the sidebar ([`ChartKind`]). "All charts"
//! shows them one below the other on the same time axis, so a change in one
//! lines up with the others. Every chart shades the times when the security
//! store reported jamming or spoofing: the warning color for "indicated" and
//! the danger color for "critical".

use gnss_core::msg::Gnss;
use gnss_core::state::security::{Level, SecurityStore};
use gnss_core::state::series::{Series, SeriesStore, first_at_or_after};
use gnss_core::time::StreamTime;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::redraw_on_snapshot;
use crate::app::receiver::Receiver;
use crate::theme::palette;
use crate::widgets::chart::{
    Band, ChartLine, Scale, TimeChart, linear_scale, time_chart, unit_label,
};
use crate::widgets::layout::{heading, panel_body, placeholder};
use crate::widgets::sky_plot::gnss_name;

/// The time spans the user can pick, in seconds.
const SPANS: [(f64, &str); 4] = [
    (60., "1 min"),
    (300., "5 min"),
    (900., "15 min"),
    (3600., "1 h"),
];
const DEFAULT_SPAN_S: f64 = 300.;
/// A chart fills the height of its panel; in "All charts" the charts share
/// it, so that all of them show at once. A chart alone thus fits a short
/// pane, such as one of four. Below this height for each chart, the panel
/// scrolls.
const MIN_HEIGHT: f32 = 80.;
/// A chart in "All charts" labels every second tick when it has more than
/// this many, so that the labels do not touch.
const ALL_MAX_TICKS: usize = 4;

const NS: [(f64, &str); 3] = [(1., "ns"), (1e3, "µs"), (1e6, "ms")];
const NS_PER_S: [(f64, &str); 3] = [(1., "ns/s"), (1e3, "µs/s"), (1e6, "ms/s")];

/// One row of the sidebar's Charts group.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChartKind {
    All,
    HAcc,
    ClockBias,
    ClockDrift,
    Cn0,
    Agc,
    Jamming,
}

impl ChartKind {
    /// In the order of the sidebar.
    pub const ALL: [Self; 7] = [
        Self::All,
        Self::HAcc,
        Self::ClockBias,
        Self::ClockDrift,
        Self::Cn0,
        Self::Agc,
        Self::Jamming,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::All => "All charts",
            Self::HAcc => "Horizontal accuracy",
            Self::ClockBias => "Clock bias",
            Self::ClockDrift => "Clock drift",
            Self::Cn0 => "C/N0",
            Self::Agc => "AGC",
            Self::Jamming => "Jamming",
        }
    }

    /// The whole `--panel` key, which is also the screenshot file name.
    pub fn key(self) -> &'static str {
        match self {
            Self::All => "charts",
            Self::HAcc => "chart-hacc",
            Self::ClockBias => "chart-clock-bias",
            Self::ClockDrift => "chart-clock-drift",
            Self::Cn0 => "chart-cn0",
            Self::Agc => "chart-agc",
            Self::Jamming => "chart-jamming",
        }
    }

    /// The message field the chart shows.
    fn source(self) -> &'static str {
        match self {
            Self::All => "",
            Self::HAcc => "NAV-PVT hAcc",
            Self::ClockBias => "NAV-CLOCK clkB",
            Self::ClockDrift => "NAV-CLOCK clkD",
            Self::Cn0 => "NAV-SIG cno",
            Self::Agc => "MON-RF agcCnt",
            Self::Jamming => "MON-RF jamInd, SEC-SIG",
        }
    }
}

pub struct ChartsPanel {
    receiver: Entity<Receiver>,
    kind: ChartKind,
    span_s: f64,
    _redraw: Subscription,
}

impl ChartsPanel {
    pub fn with_kind(receiver: Entity<Receiver>, kind: ChartKind, cx: &mut Context<Self>) -> Self {
        Self {
            _redraw: redraw_on_snapshot(&receiver, cx),
            receiver,
            kind,
            span_s: DEFAULT_SPAN_S,
        }
    }

    fn span_bar(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme();
        let (warning, danger) = (theme.warning, theme.danger);
        let spans = SPANS.into_iter().enumerate().map(|(ix, (span, label))| {
            let button = Button::new(("span", ix)).small().label(label);
            let button = if self.span_s == span {
                button.primary()
            } else {
                button.ghost()
            };
            button.on_click(cx.listener(move |this, _, _, cx| {
                this.span_s = span;
                cx.notify();
            }))
        });
        h_flex()
            .gap_1()
            .items_center()
            .children(spans)
            .child(div().flex_1())
            .child(swatch(warning, "Jamming or spoofing indicated", cx))
            .child(div().w_3())
            .child(swatch(danger, "Critical", cx))
    }
}

impl Render for ChartsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = self.receiver.read(cx).snapshot().clone();
        let state = &snapshot.state;
        let Some(now) = state.health.last_frame else {
            return panel_body()
                .child(placeholder("No message yet.", cx))
                .into_any_element();
        };
        let theme = cx.theme();
        let view = View {
            series: &state.series,
            security: &state.security,
            now,
            span_s: self.span_s,
            bands: alert_bands(&state.security, now, theme.warning, theme.danger),
            all: self.kind == ChartKind::All,
        };
        let kinds = match self.kind {
            ChartKind::All => &ChartKind::ALL[1..],
            ref one => std::slice::from_ref(one),
        };
        let sections: Vec<Div> = kinds.iter().map(|kind| section(*kind, &view, cx)).collect();
        panel_body()
            .id("charts")
            .overflow_y_scroll()
            .when(view.all, |body| body.gap_2())
            .child(self.span_bar(cx))
            .children(sections)
            .into_any_element()
    }
}

/// What all charts of one draw share.
struct View<'a> {
    series: &'a SeriesStore,
    security: &'a SecurityStore,
    now: StreamTime,
    span_s: f64,
    bands: Vec<Band>,
    /// Several charts share the panel.
    all: bool,
}

impl View<'_> {
    fn start(&self) -> StreamTime {
        StreamTime(self.now.millis() - (self.span_s * 1000.) as i64)
    }
}

/// One chart, ready to draw.
struct Plot {
    lines: Vec<ChartLine>,
    scale: Scale,
    ticks: Vec<(f32, SharedString)>,
    /// The newest value, as text.
    value: String,
    legend: Vec<(Hsla, SharedString)>,
}

fn section(kind: ChartKind, view: &View, cx: &App) -> Div {
    let title = format!("{} ({})", kind.title(), kind.source());
    match plot(kind, view, cx) {
        Ok(plot) => {
            let ticks = if view.all && plot.ticks.len() > ALL_MAX_TICKS {
                plot.ticks.into_iter().step_by(2).collect()
            } else {
                plot.ticks
            };
            let chart = TimeChart {
                lines: plot.lines,
                scale: plot.scale,
                ticks,
                bands: view.bands.clone(),
                now: view.now,
                span_s: view.span_s,
            };
            let chart = time_chart(chart, cx)
                .w_full()
                .flex_1()
                .min_h(px(MIN_HEIGHT));
            v_flex()
                .flex_1()
                .gap_1()
                .child(
                    h_flex()
                        .gap_3()
                        .flex_wrap()
                        .child(heading(format!("{title}: {}", plot.value), cx))
                        .children(
                            plot.legend
                                .into_iter()
                                .map(|(color, text)| swatch(color, text, cx)),
                        ),
                )
                .child(chart)
        }
        Err(note) => v_flex()
            .gap_1()
            .child(heading(title, cx))
            .child(placeholder(note, cx)),
    }
}

/// The top of the hAcc scale. A larger value is a gap in the chart.
const H_ACC_MAX_M: f32 = 10_000.;

fn plot(kind: ChartKind, view: &View, cx: &App) -> Result<Plot, &'static str> {
    let series = view.series;
    let colors = palette(cx).series;
    let line = |color: Hsla, samples: &Series| ChartLine {
        color,
        samples: samples.clone(),
        width: px(1.5),
        dot: true,
    };
    match kind {
        ChartKind::All => unreachable!("All shows the other kinds"),
        ChartKind::HAcc => {
            let newest = series.h_acc_m.last().ok_or("No NAV-PVT message yet.")?;
            Ok(Plot {
                lines: vec![line(colors[0], &series.h_acc_m)],
                // RTK gives centimeters, and a receiver with no fix reports
                // thousands of kilometers, which the chart leaves out as a gap.
                scale: Scale::Log10 {
                    min: 0.01,
                    max: H_ACC_MAX_M,
                },
                ticks: [
                    (0.01, "1 cm"),
                    (0.1, "10 cm"),
                    (1., "1 m"),
                    (10., "10 m"),
                    (100., "100 m"),
                    (1000., "1 km"),
                    (10_000., "10 km"),
                ]
                .map(|(value, label)| (value, label.into()))
                .to_vec(),
                // The no-fix value, 4294967.295 m, is noise in the title.
                value: if newest.value > H_ACC_MAX_M {
                    "more than 10 km".to_owned()
                } else {
                    format!("{:.3} m", newest.value)
                },
                legend: Vec::new(),
            })
        }
        ChartKind::ClockBias | ChartKind::ClockDrift => {
            let (samples, units, scale_of) = match kind {
                ChartKind::ClockBias => (&series.clock_bias_ns, &NS, 1e3),
                _ => (&series.clock_drift_ns_per_s, &NS_PER_S, 1.),
            };
            if samples.is_empty() {
                return Err("No NAV-CLOCK message yet.");
            }
            let (min, max) = visible_range([samples], view.start())
                .ok_or("NAV-CLOCK has no clock solution in this time span.")?;
            let (scale, ticks) =
                linear_scale(min, max, |value, step| unit_label(value, step, units))
                    .ok_or("NAV-CLOCK has no clock solution in this time span.")?;
            // Bias in µs with ns digits; drift in whole ns/s.
            let value = match samples.last().map(|s| f64::from(s.value)) {
                Some(v) if v.is_finite() && scale_of > 1. => format!("{:.3} µs", v / scale_of),
                Some(v) if v.is_finite() => format!("{v:.0} ns/s"),
                _ => "no clock solution".to_owned(),
            };
            Ok(Plot {
                lines: vec![line(colors[0], samples)],
                scale,
                ticks,
                value,
                legend: Vec::new(),
            })
        }
        ChartKind::Cn0 => {
            if series.cno_mean_used.is_empty() {
                return Err("No NAV-SIG message yet.");
            }
            let palette = palette(cx);
            let mean_color = cx.theme().foreground;
            // Each signal in the color of its constellation, thin, and the
            // mean of the used signals on top.
            let mut lines: Vec<ChartLine> = series
                .cno
                .iter()
                .map(|signal| ChartLine {
                    color: palette.gnss(signal.key.gnss).opacity(0.7),
                    samples: signal.cno_dbhz.clone(),
                    width: px(1.),
                    dot: false,
                })
                .collect();
            lines.push(ChartLine {
                width: px(2.),
                ..line(mean_color, &series.cno_mean_used)
            });
            // The signals are sorted by constellation first.
            let mut constellations: Vec<Gnss> = series.cno.iter().map(|s| s.key.gnss).collect();
            constellations.dedup();
            let mut legend: Vec<(Hsla, SharedString)> = constellations
                .into_iter()
                .map(|gnss| (palette.gnss(gnss), gnss_name(gnss).into()))
                .collect();
            legend.push((mean_color, "Mean of used signals".into()));
            let value = match series.cno_mean_used.last().map(|s| s.value) {
                Some(mean) if mean.is_finite() => format!("{mean:.1} dB-Hz mean of used"),
                _ => "no used signal".to_owned(),
            };
            // A spoofer can send more than 60 dB-Hz, so the scale goes on
            // to 70 and such a signal stays on the chart.
            Ok(Plot {
                lines,
                scale: Scale::Linear { min: 0., max: 70. },
                ticks: (0..=7)
                    .map(|n| (n as f32 * 10., format!("{} dB-Hz", n * 10).into()))
                    .collect(),
                value,
                legend,
            })
        }
        ChartKind::Agc | ChartKind::Jamming => {
            let jamming = kind == ChartKind::Jamming;
            if series.rf.is_empty() && !(jamming && view.security.jamming != Level::NoData) {
                return Err("No MON-RF message yet. Turn on MON-RF in message setup.");
            }
            let mut lines = Vec::new();
            let mut legend = Vec::new();
            let mut values = Vec::new();
            for (ix, band) in series.rf.iter().enumerate() {
                let color = colors[ix % colors.len()];
                let samples = if jamming {
                    &band.jam_ind
                } else {
                    &band.agc_percent
                };
                lines.push(line(color, samples));
                let name = band_name(band.block_id);
                legend.push((color, name.into()));
                if let Some(last) = samples.last() {
                    values.push(match jamming {
                        true => format!("{name} {:.0}", last.value),
                        false => format!("{name} {:.1} %", last.value),
                    });
                }
            }
            let mut value = values.join(", ");
            let (scale, ticks) = if jamming {
                // The level of the security store, which the bands show.
                let level = view.security.jamming.label();
                value = match value.is_empty() {
                    true => level.to_owned(),
                    false => format!("{level}, {value}"),
                };
                let ticks = (0..=5)
                    .map(|n| (n as f32 * 50., (n * 50).to_string().into()))
                    .collect();
                (Scale::Linear { min: 0., max: 255. }, ticks)
            } else {
                let ticks = (0..=5)
                    .map(|n| (n as f32 * 20., format!("{} %", n * 20).into()))
                    .collect();
                (Scale::Linear { min: 0., max: 100. }, ticks)
            };
            Ok(Plot {
                lines,
                scale,
                ticks,
                value,
                legend,
            })
        }
    }
}

/// The name of a MON-RF block, as `RfBlock::band` gives it.
fn band_name(block_id: u8) -> &'static str {
    match block_id {
        0 => "L1",
        1 => "L2/L5",
        _ => "Other",
    }
}

/// The lowest and highest finite value at or after `start`.
fn visible_range<'a>(
    lines: impl IntoIterator<Item = &'a Series>,
    start: StreamTime,
) -> Option<(f32, f32)> {
    let mut range: Option<(f32, f32)> = None;
    for series in lines {
        for ix in first_at_or_after(series, start)..series.len() {
            let Some(value) = series.get(ix).map(|s| s.value) else {
                break;
            };
            if value.is_finite() {
                range = Some(match range {
                    Some((low, high)) => (low.min(value), high.max(value)),
                    None => (value, value),
                });
            }
        }
    }
    range
}

/// A band for each time the jamming or the spoofing level was an alert. A
/// level holds from its change to the next change of the same threat, and
/// the newest level holds until `now`.
fn alert_bands(
    security: &SecurityStore,
    now: StreamTime,
    warning: Hsla,
    danger: Hsla,
) -> Vec<Band> {
    let mut bands = Vec::new();
    let mut push = |start: StreamTime, end: StreamTime, level: Level| {
        if level.is_alert() {
            let color = if level == Level::Critical {
                danger
            } else {
                warning
            };
            bands.push(Band { start, end, color });
        }
    };
    for threat in [
        gnss_core::state::security::Threat::Jamming,
        gnss_core::state::security::Threat::Spoofing,
    ] {
        let mut open: Option<(StreamTime, Level)> = None;
        for change in security.changes.iter().filter(|c| c.threat == threat) {
            if let Some((start, level)) = open.take() {
                push(start, change.time, level);
            }
            open = Some((change.time, change.level));
        }
        if let Some((start, level)) = open {
            push(start, now, level);
        }
    }
    bands
}

/// A small color square with its name.
fn swatch(color: Hsla, text: impl Into<SharedString>, cx: &App) -> Div {
    h_flex()
        .gap_1()
        .items_center()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(div().size(px(8.)).rounded_sm().bg(color))
        .child(text.into())
}

#[cfg(test)]
mod tests {
    use gnss_core::state::security::{Level, LevelChange, SecurityStore, Threat};
    use gnss_core::time::StreamTime;
    use gpui_kit::{Hsla, hsla};

    use super::alert_bands;

    #[test]
    fn a_band_lasts_from_an_alert_to_the_next_change_of_the_same_threat() {
        let mut store = SecurityStore::default();
        let mut change = |ms: i64, threat: Threat, level: Level| {
            store.changes.push(LevelChange {
                time: StreamTime(ms),
                threat,
                level,
            })
        };
        change(0, Threat::Jamming, Level::Clear);
        change(0, Threat::Spoofing, Level::Clear);
        change(10_000, Threat::Jamming, Level::Warning);
        // A spoofing change in between does not end the jamming band.
        change(15_000, Threat::Spoofing, Level::Critical);
        change(20_000, Threat::Jamming, Level::Critical);
        change(30_000, Threat::Jamming, Level::Clear);

        let (warning, danger) = (hsla(0.1, 1., 0.5, 1.), hsla(0., 1., 0.5, 1.));
        let bands: Vec<(i64, i64, Hsla)> = alert_bands(&store, StreamTime(40_000), warning, danger)
            .iter()
            .map(|band| (band.start.millis(), band.end.millis(), band.color))
            .collect();
        assert_eq!(
            bands,
            vec![
                (10_000, 20_000, warning),
                (20_000, 30_000, danger),
                // Still spoofed: the band goes on to now.
                (15_000, 40_000, danger),
            ]
        );
    }
}
