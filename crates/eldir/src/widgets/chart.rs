//! A chart of values over time that scrolls: the newest time is at the right
//! edge, and older values move to the left as new ones arrive. It draws in
//! the colors of the theme, with a grid at the ticks of the value axis, the
//! time before now below, and shaded bands for times of an alert.
//!
//! The chart reads each line from its [`Series`] when it paints. It finds
//! the first visible sample with a binary search and keeps at most the
//! lowest and the highest value of each pixel column, so one hour at 10 Hz
//! costs about as much to draw as five minutes at 1 Hz.

use gnss_core::state::series::{Series, first_at_or_after};
use gnss_core::time::StreamTime;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use super::paint::{Anchor, Label, circle, line};

/// Room for the value labels at the left and the time labels below.
const LEFT: f32 = 66.;
const BOTTOM: f32 = 22.;
const TOP: f32 = 8.;
const RIGHT: f32 = 14.;
/// Room for one time label, such as "−15 min", and a space.
const TIME_LABEL_WIDTH: f64 = 56.;
/// Time steps that read well, in seconds.
const TIME_STEPS: [f64; 12] = [
    1., 2., 5., 10., 15., 30., 60., 120., 300., 600., 1800., 3600.,
];

/// How values map to the height of the chart.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scale {
    Linear {
        min: f32,
        max: f32,
    },
    /// For values over many factors of ten, such as an accuracy that goes
    /// from centimeters with RTK to kilometers with no fix. `min` > 0.
    Log10 {
        min: f32,
        max: f32,
    },
}

impl Scale {
    /// Where a value is: 0 at the bottom, 1 at the top. None for a value
    /// outside the scale or not a number, which the chart draws as a gap.
    pub fn fraction(self, value: f32) -> Option<f32> {
        let fraction = match self {
            Self::Linear { min, max } => (value - min) / (max - min),
            Self::Log10 { min, max } => (value.log10() - min.log10()) / (max.log10() - min.log10()),
        };
        (0. ..=1.).contains(&fraction).then_some(fraction)
    }
}

/// One line.
#[derive(Clone, Debug)]
pub struct ChartLine {
    pub color: Hsla,
    pub samples: Series,
    pub width: Pixels,
    /// Mark the newest value with a dot.
    pub dot: bool,
}

/// A time span to shade behind the lines, such as an alert.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    pub start: StreamTime,
    pub end: StreamTime,
    pub color: Hsla,
}

#[derive(Clone, Debug)]
pub struct TimeChart {
    pub lines: Vec<ChartLine>,
    pub scale: Scale,
    /// The values that get a grid line, with their labels, such as
    /// `(1.0, "1 m")`.
    pub ticks: Vec<(f32, SharedString)>,
    pub bands: Vec<Band>,
    /// The time at the right edge.
    pub now: StreamTime,
    /// How many seconds the chart shows.
    pub span_s: f64,
}

#[derive(Clone)]
struct Style {
    grid: Hsla,
    axis: Hsla,
    label: Hsla,
    background: Hsla,
    family: SharedString,
}

/// The chart. Give it a height, or put it in a parent with a size.
pub fn time_chart(chart: TimeChart, cx: &App) -> Canvas<()> {
    let theme = cx.theme();
    let style = Style {
        grid: theme.chart_grid,
        axis: theme.border,
        label: theme.muted_foreground,
        background: theme.background,
        family: theme.mono_font_family.clone(),
    };
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| paint(bounds, &chart, &style, window, cx),
    )
}

/// A linear scale with round ticks that holds `min` to `max`, with labels
/// from `label(value, step)`. None when there is no finite value.
pub fn linear_scale(
    min: f32,
    max: f32,
    label: impl Fn(f64, f64) -> String,
) -> Option<(Scale, Vec<(f32, SharedString)>)> {
    if !min.is_finite() || !max.is_finite() || min > max {
        return None;
    }
    let (mut min, mut max) = (f64::from(min), f64::from(max));
    if max - min < 1e-9 {
        // A flat line, such as a steady drift: put it in the middle.
        let pad = (max.abs() * 1e-3).max(1.);
        (min, max) = (min - pad, max + pad);
    }
    let raw = (max - min) / 4.;
    let magnitude = 10f64.powf(raw.log10().floor());
    let step = [1., 2., 5., 10.]
        .into_iter()
        .map(|factor| factor * magnitude)
        .find(|step| *step >= raw)
        .unwrap_or(10. * magnitude);
    let (low, high) = ((min / step).floor(), (max / step).ceil());
    let ticks = (0..=(high - low) as i64)
        .map(|n| {
            let value = (low + n as f64) * step;
            (value as f32, label(value, step).into())
        })
        .collect();
    let scale = Scale::Linear {
        min: (low * step) as f32,
        max: (high * step) as f32,
    };
    Some((scale, ticks))
}

/// A value in the unit of `units` that fits `step`, with the decimals that
/// the step needs. `units` is (factor, name), smallest first, such as
/// `[(1., "ns"), (1e3, "µs"), (1e6, "ms")]`.
pub fn unit_label(value: f64, step: f64, units: &[(f64, &str)]) -> String {
    let (factor, name) = units
        .iter()
        .rev()
        .find(|(factor, _)| step >= *factor)
        .unwrap_or(&units[0]);
    let step = step / factor;
    let decimals = (-step.log10().floor()).max(0.) as usize;
    // No "-0" for a tick at zero.
    let value = if value.abs() < step / 2. * factor {
        0.
    } else {
        value / factor
    };
    format!("{value:.decimals$} {name}")
}

fn paint(
    bounds: Bounds<Pixels>,
    chart: &TimeChart,
    style: &Style,
    window: &mut Window,
    cx: &mut App,
) {
    let left = bounds.origin.x + px(LEFT);
    let right = bounds.origin.x + bounds.size.width - px(RIGHT);
    let top = bounds.origin.y + px(TOP);
    let bottom = bounds.origin.y + bounds.size.height - px(BOTTOM);
    if right - left < px(40.) || bottom - top < px(30.) {
        return;
    }
    let span = chart.span_s.max(1.);
    let start = StreamTime(chart.now.millis() - (span * 1000.) as i64);
    let x_of = |time: StreamTime| {
        let ago = chart.now.seconds_since(time);
        right - (right - left) * (ago / span) as f32
    };
    let y_of = |fraction: f32| bottom - (bottom - top) * fraction;
    let label = |text: String| Label {
        text: text.into(),
        size: px(11.),
        color: style.label,
        family: style.family.clone(),
        weight: FontWeight::NORMAL,
    };

    for band in &chart.bands {
        if band.end < start || band.start > chart.now {
            continue;
        }
        let x0 = x_of(band.start.max(start));
        // A band that starts at the newest time gets one pixel, so a new
        // alert shows at once.
        let x1 = x_of(band.end.min(chart.now)).max(x0 + px(1.));
        let rect = Bounds::from_corners(point(x0, top), point(x1, bottom));
        window.paint_quad(fill(rect, band.color.opacity(0.14)));
    }

    for (value, text) in &chart.ticks {
        let Some(fraction) = chart.scale.fraction(*value) else {
            continue;
        };
        let y = y_of(fraction);
        line(point(left, y), point(right, y), style.grid, window);
        label(text.to_string()).paint(point(left - px(8.), y), Anchor::Right, window, cx);
    }
    line(
        point(left, bottom),
        point(right, bottom),
        style.axis,
        window,
    );

    // A narrow chart, such as one in a small pane, has room for fewer.
    let labels = (f64::from(right - left) / TIME_LABEL_WIDTH).clamp(1., 6.);
    let step = time_step(span, labels);
    let mut ago = 0.;
    while ago <= span {
        let x = right - (right - left) * (ago / span) as f32;
        label(time_label(ago)).paint(point(x, bottom + px(12.)), Anchor::Center, window, cx);
        ago += step;
    }

    let columns = f32::from(right - left).max(1.);
    for chart_line in &chart.lines {
        let samples = &chart_line.samples;
        let first = first_at_or_after(samples, start);
        let points = column_extremes(samples, first, start, span, columns, chart.scale);
        let mut path: Option<PathBuilder> = None;
        let mut last = None;
        for place in points {
            let place = place.map(|(time, fraction)| point(x_of(time), y_of(fraction)));
            match (place, path.as_mut()) {
                (Some(at), Some(path)) => path.line_to(at),
                (Some(at), None) => {
                    let mut builder = PathBuilder::stroke(chart_line.width);
                    builder.move_to(at);
                    path = Some(builder);
                }
                // A gap ends the line. A new one starts after it.
                (None, _) => paint_path(path.take(), chart_line.color, window),
            }
            last = place;
        }
        paint_path(path, chart_line.color, window);
        if let Some(at) = last.filter(|_| chart_line.dot) {
            circle(
                at,
                px(3.5),
                chart_line.color,
                style.background,
                px(1.5),
                window,
            );
        }
    }
}

/// The places to draw from sample `first` on, as (time, fraction of the
/// height), with None for a gap. A pixel column with many samples gives
/// its lowest and highest value in the order they came, so a spike stays
/// visible at any zoom.
fn column_extremes(
    samples: &Series,
    first: usize,
    start: StreamTime,
    span_s: f64,
    columns: f32,
    scale: Scale,
) -> Vec<Option<(StreamTime, f32)>> {
    type Place = (StreamTime, f32);
    let mut out = Vec::new();
    // The column now open, with its lowest and highest place.
    let mut open: Option<(i64, Place, Place)> = None;
    let flush = |open: &mut Option<(i64, Place, Place)>, out: &mut Vec<Option<Place>>| {
        if let Some((_, low, high)) = open.take() {
            let (a, b) = if low.0 <= high.0 {
                (low, high)
            } else {
                (high, low)
            };
            out.push(Some(a));
            if b != a {
                out.push(Some(b));
            }
        }
    };
    for ix in first..samples.len() {
        let Some(sample) = samples.get(ix) else { break };
        let Some(fraction) = scale.fraction(sample.value) else {
            flush(&mut open, &mut out);
            if out.last().is_some_and(Option::is_some) {
                out.push(None);
            }
            continue;
        };
        let place = (sample.time, fraction);
        let column = (sample.time.seconds_since(start) / span_s * f64::from(columns)) as i64;
        match &mut open {
            Some((open_column, low, high)) if *open_column == column => {
                if fraction < low.1 {
                    *low = place;
                }
                if fraction > high.1 {
                    *high = place;
                }
            }
            _ => {
                flush(&mut open, &mut out);
                open = Some((column, place, place));
            }
        }
    }
    flush(&mut open, &mut out);
    out
}

fn paint_path(path: Option<PathBuilder>, color: Hsla, window: &mut Window) {
    if let Some(Ok(path)) = path.map(PathBuilder::build) {
        window.paint_path(path, color);
    }
}

/// The smallest step that divides the axis in at most `parts`, with a time
/// label at each.
fn time_step(span_s: f64, parts: f64) -> f64 {
    TIME_STEPS
        .into_iter()
        .find(|step| span_s / step <= parts)
        .unwrap_or(3600.)
}

fn time_label(ago_s: f64) -> String {
    match ago_s {
        0. => "now".to_owned(),
        ago if ago < 60. => format!("−{ago:.0} s"),
        ago => format!("−{:.0} min", ago / 60.),
    }
}

#[cfg(test)]
mod tests {
    use gnss_core::ring::Ring;
    use gnss_core::state::series::Sample;
    use gnss_core::time::StreamTime;

    use super::{Scale, column_extremes, linear_scale, time_step, unit_label};

    #[test]
    fn puts_each_factor_of_ten_at_the_same_height_on_a_log_scale() {
        let near = |actual: Option<f32>, expected: f32| (actual.unwrap() - expected).abs() < 1e-5;
        let log = Scale::Log10 {
            min: 0.01,
            max: 10_000.,
        };
        assert!(near(log.fraction(0.01), 0.));
        assert!(near(log.fraction(1.), 1. / 3.));
        assert!(near(log.fraction(100.), 2. / 3.));
        assert!(near(log.fraction(10_000.), 1.));
        // Out of the scale, and the 0 of a message with no value, are gaps.
        assert_eq!(log.fraction(4_294_967.), None);
        assert_eq!(log.fraction(0.), None);
        assert_eq!(log.fraction(f32::NAN), None);

        let linear = Scale::Linear {
            min: -10.,
            max: 30.,
        };
        assert!(near(linear.fraction(0.), 0.25));
        assert_eq!(linear.fraction(31.), None);
    }

    #[test]
    fn picks_a_round_time_step_for_at_most_six_labels() {
        assert_eq!(time_step(10., 6.), 2.);
        assert_eq!(time_step(300., 6.), 60.);
        assert_eq!(time_step(600., 6.), 120.);
        assert_eq!(time_step(300., 3.4), 120.);
    }

    const NS: [(f64, &str); 3] = [(1., "ns"), (1e3, "µs"), (1e6, "ms")];

    #[test]
    fn rounds_a_linear_scale_out_to_ticks_in_a_unit_that_fits() {
        // The clock bias of run1 rx1 in its last 5 minutes: the 11 ms step
        // of the first fix, then -0.42 ms to -0.10 ms.
        let (scale, ticks) =
            linear_scale(-11_421_749., -99_431., |v, step| unit_label(v, step, &NS)).unwrap();
        assert_eq!(
            scale,
            Scale::Linear {
                min: -15e6,
                max: 0.
            }
        );
        let labels: Vec<_> = ticks.iter().map(|(_, label)| label.to_string()).collect();
        assert_eq!(labels, ["-15 ms", "-10 ms", "-5 ms", "0 ms"]);

        // Without the step: µs.
        let (_, ticks) =
            linear_scale(-420_604., -99_431., |v, step| unit_label(v, step, &NS)).unwrap();
        let labels: Vec<_> = ticks.iter().map(|(_, label)| label.to_string()).collect();
        assert_eq!(
            labels,
            [
                "-500 µs", "-400 µs", "-300 µs", "-200 µs", "-100 µs", "0 µs"
            ]
        );
        // The step picks the unit, so the labels of one axis share it, and
        // a step below 1 gets the decimals it needs.
        assert_eq!(unit_label(1_250., 250., &NS), "1250 ns");
        assert_eq!(unit_label(1_500_000., 500_000., &NS), "1500 µs");
        assert_eq!(unit_label(1.5, 0.5, &NS), "1.5 ns");

        // A flat drift of 1139 ns/s sits between ticks, not on the edge.
        let (scale, _) = linear_scale(1139., 1139., |v, _| v.to_string()).unwrap();
        assert!(scale.fraction(1139.).is_some_and(|f| f > 0.2 && f < 0.8));

        assert!(linear_scale(f32::NAN, 1., |v, _| v.to_string()).is_none());
    }

    #[test]
    fn keeps_the_spikes_of_a_dense_series_and_breaks_at_gaps() {
        let mut series = Ring::new(10_000);
        let mut push = |ms: i64, value: f32| {
            series.push(Sample {
                time: StreamTime(ms),
                value,
            })
        };
        // 1000 samples in 10 columns of 1 s, each 50, with one spike of 90
        // in column 2 and one dip of 10 in column 7, and a gap in column 5.
        for n in 0..1000 {
            let value = match n {
                250 => 90.,
                750 => 10.,
                500..=509 => f32::NAN,
                _ => 50.,
            };
            push(n * 10, value);
        }
        let scale = Scale::Linear { min: 0., max: 100. };
        let places = column_extremes(&series, 0, StreamTime(0), 10., 10., scale);
        let fractions: Vec<_> = places
            .iter()
            .map(|place| place.map(|(_, f)| (f * 100.).round()))
            .collect();
        // One place for a flat column, two for a column with a spike.
        assert_eq!(
            fractions,
            [
                Some(50.),
                Some(50.),
                // Column 2: its first sample, then the spike.
                Some(50.),
                Some(90.),
                Some(50.),
                Some(50.),
                // The gap at the start of column 5 ends the line once.
                None,
                Some(50.),
                Some(50.),
                // Column 7: its first sample, then the dip.
                Some(50.),
                Some(10.),
                Some(50.),
                Some(50.),
            ]
        );
    }
}
