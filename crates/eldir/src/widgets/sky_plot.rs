//! The sky plot and its legend, in the colors of the theme.
//!
//! The plot fills its parent and stays round. North is up and east is
//! right. Rings mark 0°, 30°, and 60° of elevation. Each satellite is a dot
//! in the color of its constellation with its name beside it: filled when
//! the receiver uses it, a ring when it only tracks it.

use gnss_core::msg::Gnss;
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::*;

use super::paint::{Anchor, Label, circle, line};
use super::polar::sky_position;
use crate::theme::palette;

const DOT_RADIUS: f32 = 5.;
/// Room outside the horizon ring for the N, E, S, and W letters.
const MARGIN: f32 = 20.;

/// One satellite on the plot. Leave out satellites with no elevation.
#[derive(Clone, Debug, PartialEq)]
pub struct SkySat {
    /// Such as "G12".
    pub label: SharedString,
    pub gnss: Gnss,
    pub azimuth_deg: f32,
    pub elevation_deg: f32,
    pub used: bool,
}

/// The name of a constellation for legends.
pub fn gnss_name(gnss: Gnss) -> &'static str {
    match gnss {
        Gnss::Gps => "GPS",
        Gnss::Sbas => "SBAS",
        Gnss::Galileo => "Galileo",
        Gnss::BeiDou => "BeiDou",
        Gnss::Qzss => "QZSS",
        Gnss::Glonass => "GLONASS",
        Gnss::NavIc => "NavIC",
        Gnss::Other(_) => "Other",
    }
}

#[derive(Clone)]
struct Style {
    disc: Hsla,
    ring: Hsla,
    spoke: Hsla,
    background: Hsla,
    label: Hsla,
    north: Hsla,
    text: Hsla,
    family: SharedString,
    mono: SharedString,
}

/// The plot. Give its parent a size: the plot takes all of it.
pub fn sky_plot(satellites: Vec<SkySat>, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let style = Style {
        disc: theme.muted.opacity(0.45),
        ring: theme.border,
        spoke: theme.border.opacity(0.5),
        background: theme.background,
        label: theme.muted_foreground,
        north: theme.primary,
        text: theme.foreground,
        family: theme.font_family.clone(),
        mono: theme.mono_font_family.clone(),
    };
    let colors: Vec<Hsla> = satellites
        .iter()
        .map(|sat| palette(cx).gnss(sat.gnss))
        .collect();
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| paint(bounds, &satellites, &colors, &style, window, cx),
    )
    .size_full()
}

fn paint(
    bounds: Bounds<Pixels>,
    satellites: &[SkySat],
    colors: &[Hsla],
    style: &Style,
    window: &mut Window,
    cx: &mut App,
) {
    let center = bounds.center();
    let radius = bounds.size.width.min(bounds.size.height) / 2. - px(MARGIN);
    if radius <= px(20.) {
        return;
    }
    let at = |x: f32, y: f32| point(center.x + radius * x, center.y + radius * y);

    circle(center, radius, style.disc, style.ring, px(1.), window);
    for fraction in [2. / 3., 1. / 3.] {
        circle(
            center,
            radius * fraction,
            transparent_black(),
            style.ring,
            px(1.),
            window,
        );
    }
    // A spoke every 30°. The four main ones cross the center; the others
    // start at the 60° ring, so that the center stays clear.
    for step in 0..12 {
        let (x, y) = sky_position(step as f32 * 30., 0.);
        let inner = if step % 3 == 0 { 0. } else { 1. / 3. };
        line(at(x * inner, y * inner), at(x, y), style.spoke, window);
    }

    let small = |text: &str, color: Hsla, weight: FontWeight| Label {
        text: text.to_owned().into(),
        size: px(11.),
        color,
        family: style.family.clone(),
        weight,
    };
    let edge = 1. + 11. / f32::from(radius);
    for (text, azimuth) in [("N", 0.), ("E", 90.), ("S", 180.), ("W", 270.)] {
        let (x, y) = sky_position(azimuth, 0.);
        let color = if text == "N" {
            style.north
        } else {
            style.label
        };
        small(text, color, FontWeight::SEMIBOLD).paint(
            at(x * edge, y * edge),
            Anchor::Center,
            window,
            cx,
        );
    }
    for elevation in [0., 30., 60.] {
        let (_, y) = sky_position(0., elevation);
        let text = format!("{elevation}°");
        small(&text, style.label, FontWeight::NORMAL).paint(
            point(center.x + px(4.), center.y + radius * y + px(8.)),
            Anchor::Left,
            window,
            cx,
        );
    }

    let dots: Vec<Point<Pixels>> = satellites
        .iter()
        .map(|sat| {
            let (x, y) = sky_position(sat.azimuth_deg, sat.elevation_deg);
            at(x, y)
        })
        .collect();
    // All dots first, so that no dot covers a label.
    for ((sat, color), &dot) in satellites.iter().zip(colors).zip(&dots) {
        if sat.used {
            circle(
                dot,
                px(DOT_RADIUS + 1.),
                *color,
                style.background,
                px(2.),
                window,
            );
        } else {
            circle(
                dot,
                px(DOT_RADIUS),
                style.background,
                *color,
                px(2.),
                window,
            );
        }
    }
    let centers: Vec<(f32, f32)> = dots
        .iter()
        .map(|p| (f32::from(p.x), f32::from(p.y)))
        .collect();
    let widths: Vec<f32> = satellites
        .iter()
        .map(|sat| sat.label.chars().count() as f32 * LABEL_CHAR_WIDTH)
        .collect();
    for (sat, (x, y)) in satellites.iter().zip(place_labels(&centers, &widths)) {
        Label {
            text: sat.label.clone(),
            size: px(LABEL_SIZE),
            color: style.text,
            family: style.mono.clone(),
            weight: FontWeight::MEDIUM,
        }
        .paint(point(px(x), px(y)), Anchor::Left, window, cx);
    }
}

const LABEL_SIZE: f32 = 11.;
/// The labels use the fixed-width font, where a character is about 0.6 of
/// the font size wide.
const LABEL_CHAR_WIDTH: f32 = LABEL_SIZE * 0.62;
const LABEL_HEIGHT: f32 = 14.;
/// The space between a dot and the label at its side.
const LABEL_GAP: f32 = 3.;
/// The least space around a label, so that two labels do not touch.
const LABEL_SPACE: f32 = 2.;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

impl Rect {
    fn overlap(&self, other: &Rect) -> f32 {
        let width = self.right.min(other.right) - self.left.max(other.left);
        let height = self.bottom.min(other.bottom) - self.top.max(other.top);
        width.max(0.) * height.max(0.)
    }
}

/// Where to draw the label of each dot, as the middle of its left edge.
/// Satellites close together in the sky have dots close together, so a
/// label goes to the first place around its dot that keeps 2 px away from
/// every dot and every earlier label: right, left, above, below, then the
/// four corners. When no place is free, it goes where it covers the least.
fn place_labels(dots: &[(f32, f32)], widths: &[f32]) -> Vec<(f32, f32)> {
    // A used dot has a radius of DOT_RADIUS + 1.
    let reach = DOT_RADIUS + 1.;
    let half = LABEL_HEIGHT / 2.;
    let mut taken: Vec<Rect> = dots
        .iter()
        .map(|&(x, y)| Rect {
            left: x - reach,
            top: y - reach,
            right: x + reach,
            bottom: y + reach,
        })
        .collect();
    let mut places = Vec::with_capacity(dots.len());
    for (&(x, y), &width) in dots.iter().zip(widths) {
        let (side, up, corner) = (
            reach + LABEL_GAP,
            reach + half + LABEL_SPACE,
            reach + LABEL_SPACE,
        );
        let candidates = [
            (x + side, y),
            (x - side - width, y),
            (x - width / 2., y - up),
            (x - width / 2., y + up),
            (x + corner, y - up),
            (x - corner - width, y - up),
            (x + corner, y + up),
            (x - corner - width, y + up),
        ];
        let rect = |(left, middle): (f32, f32)| Rect {
            left,
            top: middle - half,
            right: left + width,
            bottom: middle + half,
        };
        let cost = |place: (f32, f32)| -> f32 {
            let rect = rect(place);
            let rect = Rect {
                left: rect.left - LABEL_SPACE,
                top: rect.top - LABEL_SPACE,
                right: rect.right + LABEL_SPACE,
                bottom: rect.bottom + LABEL_SPACE,
            };
            taken.iter().map(|other| rect.overlap(other)).sum()
        };
        let best = candidates
            .into_iter()
            .find(|&place| cost(place) == 0.)
            .unwrap_or_else(|| {
                candidates
                    .into_iter()
                    .min_by(|&a, &b| cost(a).total_cmp(&cost(b)))
                    .expect("there are candidates")
            });
        taken.push(rect(best));
        places.push(best);
    }
    places
}

/// The constellations on the plot and what filled and hollow dots mean.
pub fn sky_legend(satellites: &[SkySat], cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let mut systems: Vec<Gnss> = satellites.iter().map(|sat| sat.gnss).collect();
    systems.sort();
    systems.dedup();
    let dot = |fill: Hsla, border: Hsla| {
        div()
            .size(px(9.))
            .rounded_full()
            .bg(fill)
            .border_2()
            .border_color(border)
    };
    let item = |mark: Div, text: &'static str, color: Hsla| {
        h_flex().gap_1p5().text_color(color).child(mark).child(text)
    };
    h_flex()
        .flex_wrap()
        .gap_x_3()
        .gap_y_1()
        .text_xs()
        .children(systems.into_iter().map(|gnss| {
            let color = palette(cx).gnss(gnss);
            item(dot(color, color), gnss_name(gnss), theme.foreground)
        }))
        .child(item(dot(muted, muted), "used", muted))
        .child(item(dot(transparent_black(), muted), "tracked", muted))
}

#[cfg(test)]
mod tests {
    use super::place_labels;

    /// The box of a label drawn at `(left, middle)`, 14 px high, with the
    /// 2 px of space that it keeps around it.
    fn label_box((left, middle): (f32, f32), width: f32) -> [f32; 4] {
        [left - 2., middle - 9., left + width + 2., middle + 9.]
    }

    fn overlaps(a: [f32; 4], b: [f32; 4]) -> bool {
        a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
    }

    #[test]
    fn a_label_with_space_stays_at_the_right_of_its_dot() {
        // 6 px of dot radius and 3 px of gap.
        assert_eq!(place_labels(&[(100., 100.)], &[20.]), [(109., 100.)]);
    }

    #[test]
    fn labels_of_satellites_close_together_keep_away_from_each_other_and_the_dots() {
        // G10 and G16 of the ZED-F9P run, 1 px apart, and a third dot
        // just below them.
        let dots = [(300., 200.), (301., 201.), (300., 210.)];
        let widths = [20., 20., 20.];
        let boxes: Vec<[f32; 4]> = place_labels(&dots, &widths)
            .into_iter()
            .zip(widths)
            .map(|(place, width)| label_box(place, width))
            .collect();
        for (ix, a) in boxes.iter().enumerate() {
            for b in &boxes[ix + 1..] {
                assert!(!overlaps(*a, *b), "{a:?} and {b:?}");
            }
            for &(x, y) in &dots {
                let dot = [x - 6., y - 6., x + 6., y + 6.];
                assert!(!overlaps(*a, dot), "{a:?} covers the dot at {x}, {y}");
            }
        }
    }
}
