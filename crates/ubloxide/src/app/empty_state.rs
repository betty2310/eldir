//! The view when there is nothing to show. A pixel scene of satellites on
//! their orbits above a receiver on Earth fills the background, in the
//! colors of the theme, so it fits light and dark. The mascot, our cat as
//! a small GNSS satellite, can fly over the satellites in its own colors. A
//! short note and its actions sit on top.

use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::*;

use super::mascot;
use crate::theme::palette;

/// The size of one pixel of the stars, orbits, and Earth.
const PIXEL: f32 = 4.;
/// The size of one pixel of the satellites and the receiver.
const SPRITE_PIXEL: f32 = 5.;
/// The size of one pixel of the mascot. Its art has more pixels than the
/// satellites, so they are smaller, and the mascot is near their size.
const MASCOT_PIXEL: f32 = 1.;
/// The time of one step of the mascot. Each step moves it by one pixel of
/// the scene, so each draw of the scene shows a change. A draw costs some
/// CPU, so the steps are slow.
pub const MASCOT_STEP: std::time::Duration = std::time::Duration::from_millis(250);
/// How high the mascot is above its lowest place, in pixels of the scene,
/// each second.
const BOB: [f32; 2] = [0., 1.];

/// `P` and `p` solar panel cells, `B` body, `b` body shade, `-` strut,
/// `A` antenna.
const SATELLITE: [&str; 7] = [
    "........BBB........",
    "PpPpPp..BBB..PpPpPp",
    "pPpPpP--BbB--pPpPpP",
    "PpPpPp..BbB..PpPpPp",
    "pPpPpP..BBB..pPpPpP",
    "........bbb........",
    ".........A.........",
];

/// `W` antenna puck, `w` its edge, `S` stem, `G` board, `g` chip, `L`
/// status light.
const RECEIVER: [&str; 8] = [
    "....WWWWWWW....",
    "..WWWWWWWWWWW..",
    "..wwwwwwwwwww..",
    ".......S.......",
    ".......S.......",
    ".GGGGGGGGGGGGG.",
    ".GGgggGGGGGLGG.",
    ".GGGGGGGGGGGGG.",
];

/// The part behind the note, as fractions of the width and the height,
/// where the scene draws no stars, orbits, or signals.
const CLEAR: (f32, f32, f32, f32) = (0.22, 0.30, 0.78, 0.66);

/// Where the satellites are, as fractions of the width and the height,
/// and which one has the brand color.
const SATELLITES: [(f32, f32, bool); 3] =
    [(0.17, 0.36, false), (0.62, 0.13, true), (0.85, 0.40, false)];

/// The top of the Earth, as a fraction of the height.
const HORIZON: f32 = 0.86;

#[derive(Clone, Copy)]
struct Scene {
    star: Hsla,
    orbit: Hsla,
    signal: Hsla,
    panel: Hsla,
    panel_shade: Hsla,
    body: Hsla,
    body_shade: Hsla,
    brand: Hsla,
    puck: Hsla,
    puck_edge: Hsla,
    board: Hsla,
    chip: Hsla,
    earth: Hsla,
    rim: Hsla,
    /// The steps that the mascot has flown, or `None` for no mascot.
    mascot: Option<u64>,
}

/// The scene with a title, a line of text, and the actions below them.
/// `mascot` is the number of `MASCOT_STEP`s that the mascot has flown, or
/// `None` to show no mascot.
pub fn render(
    title: impl Into<SharedString>,
    text: impl Into<SharedString>,
    actions: impl IntoElement,
    mascot: Option<u64>,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let colors = palette(cx);
    let scene = Scene {
        star: theme.muted_foreground.opacity(0.45),
        orbit: theme.muted_foreground.opacity(0.28),
        signal: colors.gps.opacity(0.35),
        panel: colors.gps.opacity(0.8),
        panel_shade: colors.gps.opacity(0.5),
        body: theme.muted_foreground,
        body_shade: theme.muted_foreground.opacity(0.6),
        brand: colors.brand,
        puck: theme.foreground.opacity(0.85),
        puck_edge: theme.foreground.opacity(0.5),
        board: theme.success.opacity(0.55),
        chip: theme.foreground.opacity(0.6),
        earth: colors.gps.opacity(0.12),
        rim: colors.gps.opacity(0.5),
        mascot,
    };
    div()
        .relative()
        .size_full()
        .overflow_hidden()
        .bg(theme.background)
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| scene.paint(bounds, window),
            )
            .absolute()
            .size_full(),
        )
        .child(
            v_flex()
                .absolute()
                .size_full()
                .items_center()
                .justify_center()
                .pb(relative(0.12))
                .gap_2()
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.foreground)
                        .child(title.into()),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(text.into()),
                )
                .child(div().pt_2().child(actions)),
        )
}

impl Scene {
    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window) {
        let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        if width < 200. || height < 200. {
            return;
        }
        let (left, top) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
        let at = |x: f32, y: f32| (left + x * width, top + y * height);
        let horizon = top + HORIZON * height;
        let clear = |x: f32, y: f32| {
            let (fx, fy) = ((x - left) / width, (y - top) / height);
            (CLEAR.0..CLEAR.2).contains(&fx) && (CLEAR.1..CLEAR.3).contains(&fy)
        };
        let dot = |x: f32, y: f32, color: Hsla, window: &mut Window| {
            if !clear(x, y) {
                pixel(x, y, color, window);
            }
        };

        // Stars from a fixed seed, so that they stay in place.
        let mut seed: u32 = 0x9e37_79b9;
        let mut next = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1u32 << 24) as f32
        };
        for star in 0..90 {
            let (x, y) = at(next(), next() * HORIZON * 0.95);
            dot(x, y, self.star, window);
            if star % 9 == 0 {
                // A brighter star as a small cross.
                for (dx, dy) in [(-1., 0.), (1., 0.), (0., -1.), (0., 1.)] {
                    dot(x + dx * PIXEL, y + dy * PIXEL, self.star, window);
                }
            }
        }

        // Two orbits as dotted ellipses around the receiver, above the
        // horizon only.
        let (center_x, center_y) = at(0.5, HORIZON);
        for (rx, ry) in [(0.47, 0.62), (0.33, 0.42)] {
            let (rx, ry) = (rx * width, ry * height);
            let dots = (rx / 9.) as usize;
            for step in 0..=dots {
                let angle = std::f32::consts::PI * step as f32 / dots as f32;
                let (x, y) = (center_x - rx * angle.cos(), center_y - ry * angle.sin());
                dot(x, y, self.orbit, window);
            }
        }

        // The receiver on the top of the Earth, and a signal from each
        // satellite to it.
        let receiver_top = horizon - SPRITE_PIXEL * RECEIVER.len() as f32;
        for (fx, fy, _) in SATELLITES {
            let (x, y) = at(fx, fy);
            let (to_x, to_y) = (center_x, receiver_top - PIXEL * 2.);
            let from_y = y + SPRITE_PIXEL * 5.;
            let steps = ((to_x - x).hypot(to_y - from_y) / 14.) as usize;
            for step in 2..steps.saturating_sub(1) {
                let t = step as f32 / steps as f32;
                dot(
                    x + (to_x - x) * t,
                    from_y + (to_y - from_y) * t,
                    self.signal,
                    window,
                );
            }
        }
        for (fx, fy, brand) in SATELLITES {
            let (x, y) = at(fx, fy);
            let (panel, shade) = if brand {
                (self.brand, self.brand.opacity(0.65))
            } else {
                (self.panel, self.panel_shade)
            };
            sprite(&SATELLITE, x, y, SPRITE_PIXEL, window, |cell| match cell {
                'P' => Some(panel),
                'p' => Some(shade),
                'B' | 'A' => Some(self.body),
                'b' => Some(self.body_shade),
                '-' => Some(self.orbit),
                _ => None,
            });
        }
        sprite(
            &RECEIVER,
            center_x,
            receiver_top + SPRITE_PIXEL * RECEIVER.len() as f32 / 2.,
            SPRITE_PIXEL,
            window,
            |cell| match cell {
                'W' => Some(self.puck),
                'w' => Some(self.puck_edge),
                'S' => Some(self.body),
                'G' => Some(self.board),
                'g' => Some(self.chip),
                'L' => Some(self.brand),
                _ => None,
            },
        );

        // The mascot flies from side to side just above the note, below
        // the satellite in the brand color, one pixel each step. In a low or
        // narrow view there is no room for it, so it stays away.
        if let Some(steps) = self.mascot {
            let half_width = MASCOT_PIXEL * mascot::ROWS[0].len() as f32 / 2.;
            let half_height = MASCOT_PIXEL * mascot::ROWS.len() as f32 / 2.;
            let (highest, lowest) = (
                top + half_height + PIXEL,
                top + CLEAR.1 * height - half_height - PIXEL,
            );
            let span = ((width - 2. * (half_width + PIXEL)) / PIXEL) as u64;
            if highest <= lowest && span > 0 {
                // Start in the middle, then go right, back left, and so on.
                let step = (steps + span / 2) % (2 * span);
                let across = if step < span { step } else { 2 * span - step };
                let bob = BOB[(steps / 4 % BOB.len() as u64) as usize];
                sprite(
                    &mascot::ROWS,
                    left + half_width + PIXEL + across as f32 * PIXEL,
                    (lowest - bob * PIXEL).max(highest),
                    MASCOT_PIXEL,
                    window,
                    mascot::color,
                );
            }
        }

        // The Earth: a large circle whose top is the horizon, drawn one row
        // of pixels at a time, with a bright rim.
        let radius = width.max(height) * 1.4;
        let bottom = top + height;
        let mut y = snap(horizon);
        let mut last_from = snap(center_x);
        while y < bottom {
            let dy = radius - (y + PIXEL - horizon);
            let half = (radius * radius - dy * dy).max(0.).sqrt();
            let (from, to) = (snap(center_x - half), snap(center_x + half));
            rect(from, y, to - from, PIXEL, self.earth, window);
            // The rim covers the step from the row above to this one, so
            // that it is one unbroken line.
            let step = (last_from - from).max(PIXEL);
            rect(from, y, step, PIXEL, self.rim, window);
            rect(to - step, y, step, PIXEL, self.rim, window);
            last_from = from;
            y += PIXEL;
        }
    }
}

fn snap(value: f32) -> f32 {
    (value / PIXEL).floor() * PIXEL
}

fn rect(x: f32, y: f32, width: f32, height: f32, color: Hsla, window: &mut Window) {
    window.paint_quad(fill(
        Bounds::new(point(px(x), px(y)), size(px(width), px(height))),
        color,
    ));
}

fn pixel(x: f32, y: f32, color: Hsla, window: &mut Window) {
    rect(snap(x), snap(y), PIXEL, PIXEL, color, window);
}

/// Draws a sprite with its center at (x, y), `cell` wide for each letter.
/// Each run of cells of one color in a row is one quad.
fn sprite(
    rows: &[&str],
    x: f32,
    y: f32,
    cell: f32,
    window: &mut Window,
    color_of: impl Fn(char) -> Option<Hsla>,
) {
    let width = rows[0].len() as f32 * cell;
    let height = rows.len() as f32 * cell;
    let (left, top) = (snap(x - width / 2.), snap(y - height / 2.));
    for (row, cells) in rows.iter().enumerate() {
        let cells: Vec<char> = cells.chars().collect();
        let mut start = 0;
        while start < cells.len() {
            let mut end = start + 1;
            while end < cells.len() && cells[end] == cells[start] {
                end += 1;
            }
            if let Some(color) = color_of(cells[start]) {
                rect(
                    left + start as f32 * cell,
                    top + row as f32 * cell,
                    (end - start) as f32 * cell,
                    cell,
                    color,
                    window,
                );
            }
            start = end;
        }
    }
}
