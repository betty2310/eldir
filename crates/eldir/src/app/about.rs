//! About Eldir: the mascot, the version, what the app does, and who
//! built it. macOS opens it from the app menu, Windows and Linux from the
//! Version menu.

use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogEntrance;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::*;

use crate::theme::{self, palette};

/// The mascot of `docs/design/mascot/cat-satellite.png`, 8 px for each
/// pixel of the art, shown at 4 px so it stays sharp at 1x and 2x.
const MASCOT: &[u8] = include_bytes!("../../assets/mascot.png");
const MASCOT_SIZE: (f32, f32) = (224., 148.);

const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

const ABOUT: &str = "A GNSS viewer and UBX recorder for u-blox ZED-F9P and \
    ZED-F9K receivers. It shows the position, satellites, signals, and \
    jamming and spoofing state of 3 to 4 receivers in one window, and \
    records each byte to a plain .ubx file.";

const WHY: &str = "Our team uses it to research how to protect GNSS signals and data.";

/// Stars around the mascot, as fractions of the width and the height.
const STARS: [(f32, f32); 9] = [
    (0.08, 0.18),
    (0.16, 0.72),
    (0.24, 0.30),
    (0.31, 0.88),
    (0.70, 0.10),
    (0.77, 0.82),
    (0.85, 0.34),
    (0.93, 0.64),
    (0.55, 0.06),
];

/// A pixel heart, in the style of the mascot.
const HEART: [&str; 6] = [
    ".##.##.", //
    "#######", //
    "#######", //
    ".#####.", //
    "..###..", //
    "...#...", //
];

pub fn open(window: &mut Window, cx: &mut App) {
    // Decoded only when the dialog opens, so startup does not pay for it.
    let mascot = Arc::new(Image::from_bytes(ImageFormat::Png, MASCOT.to_vec()));
    window.open_dialog(cx, move |dialog, _, cx| {
        dialog
            .title(div().font_family(theme::JETBRAINS_MONO).child("About"))
            .centered()
            .w(px(440.))
            .entrance(DialogEntrance::None)
            .child(content(mascot.clone(), cx))
            .footer(
                h_flex()
                    .font_family(theme::JETBRAINS_MONO)
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("Apache-2.0 license"),
                    )
                    .child(
                        Button::new("about-done")
                            .primary()
                            .small()
                            .w(px(80.))
                            .label("Done")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    });
}

fn content(mascot: Arc<Image>, cx: &App) -> Div {
    let theme = cx.theme();
    let brand = palette(cx).brand;
    let muted = theme.muted_foreground;
    let star = muted.opacity(0.45);
    let link = REPOSITORY.trim_start_matches("https://");
    v_flex()
        .font_family(theme::JETBRAINS_MONO)
        .text_sm()
        .items_center()
        .gap_3()
        .child(
            div()
                .relative()
                .w_full()
                .h(px(MASCOT_SIZE.1 + 40.))
                .rounded_lg()
                .bg(theme.muted)
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| paint_stars(bounds, star, window),
                    )
                    .absolute()
                    .size_full(),
                )
                .child(
                    h_flex()
                        .absolute()
                        .size_full()
                        .justify_center()
                        .child(img(mascot).w(px(MASCOT_SIZE.0)).h(px(MASCOT_SIZE.1))),
                ),
        )
        .child(
            v_flex()
                .items_center()
                .child(
                    h_flex()
                        .text_2xl()
                        .font_weight(FontWeight::BOLD)
                        // One color for each syllable: EL-deer.
                        .child(div().text_color(theme.foreground).child("El"))
                        .child(div().text_color(brand).child("dir")),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(format!("Version {}", env!("CARGO_PKG_VERSION"))),
                ),
        )
        .child(
            v_flex()
                .gap_2()
                .text_center()
                .child(ABOUT)
                .child(div().text_color(muted).child(WHY)),
        )
        .child(
            Button::new("about-repository")
                .outline()
                .small()
                .icon(IconName::Github)
                .label(link)
                .child(Icon::new(IconName::ExternalLink).size_3().text_color(muted))
                .on_click(|_, _, cx| cx.open_url(REPOSITORY)),
        )
        .child(
            h_flex()
                .gap_1p5()
                .text_xs()
                .text_color(muted)
                .child("Built by")
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.foreground)
                        .child("betty2310"),
                )
                .child("with")
                .child(heart(brand)),
        )
}

fn paint_stars(bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    const SIZE: f32 = 3.;
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    for (fx, fy) in STARS {
        let origin = bounds.origin + point(px(fx * width), px(fy * height));
        window.paint_quad(fill(Bounds::new(origin, size(px(SIZE), px(SIZE))), color));
    }
}

fn heart(color: Hsla) -> impl IntoElement {
    const CELL: f32 = 2.;
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            for (row, cells) in HEART.iter().enumerate() {
                for (column, cell) in cells.chars().enumerate() {
                    if cell == '#' {
                        let at = point(px(column as f32 * CELL), px(row as f32 * CELL));
                        let quad = Bounds::new(bounds.origin + at, size(px(CELL), px(CELL)));
                        window.paint_quad(fill(quad, color));
                    }
                }
            }
        },
    )
    .w(px(HEART[0].len() as f32 * CELL))
    .h(px(HEART.len() as f32 * CELL))
}
