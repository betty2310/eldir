//! The start page and empty panes show the same meadow. An empty pane has a
//! small centered note. The start page has a line of text on a torn paper
//! strip and split buttons.

use std::sync::{Arc, LazyLock};

use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::*;

static DAYLIGHT: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Jpeg,
        include_bytes!("../../assets/empty-state-light.jpg").to_vec(),
    ))
});
static MOONLIGHT: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Jpeg,
        include_bytes!("../../assets/empty-state-dark.jpg").to_vec(),
    ))
});

/// The paper and the ink of the start page. They go with the paintings and
/// not with the theme, because the painting behind them is the same for all
/// themes of a mode.
const PAPER: u32 = 0xf2ede3;
const INK: u32 = 0x1b1a17;

/// The left edge of the start page text, as a part of the window width. The
/// tripod of the paintings ends there, and the text must not cover it.
const TEXT_LEFT: f32 = 0.24;

pub fn render(
    title: impl Into<SharedString>,
    text: impl Into<SharedString>,
    actions: impl IntoElement,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    meadow(cx).items_center().justify_center().child(
        v_flex()
            .max_w(relative(0.95))
            .items_center()
            .text_center()
            .text_color(theme.foreground)
            .bg(theme.background.opacity(0.82))
            .rounded_xl()
            .px_4()
            .py_5()
            .gap_2()
            .child(
                div()
                    .text_2xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.into()),
            )
            .child(div().text_sm().child(text.into()))
            .child(div().pt_2().child(actions)),
    )
}

/// The page that shows when no receiver is open.
pub fn start_page(
    text: impl Into<SharedString>,
    actions: impl IntoElement,
    window: &Window,
    cx: &App,
) -> Div {
    let viewport = window.viewport_size();
    let (width, height) = (f32::from(viewport.width), f32::from(viewport.height));
    let (paper, ink) = (Hsla::from(rgb(PAPER)), Hsla::from(rgb(INK)));
    meadow(cx)
        .justify_center()
        .pl(px((width * TEXT_LEFT).max(24.)))
        .pr_6()
        .pb(px(height * 0.06))
        .child(
            v_flex()
                .items_start()
                .gap_6()
                .child(
                    div()
                        .relative()
                        // The text lines up with the buttons, and the paper
                        // sticks out at their left.
                        .ml(px(-16.))
                        .max_w(px(560.))
                        .pl(px(16.))
                        .pr(px(40.))
                        .py(px(16.))
                        .text_size(px(17.))
                        .line_height(relative(1.45))
                        .text_color(ink)
                        .child(
                            canvas(
                                |_, _, _| {},
                                move |bounds, _, window, _| paint_paper(bounds, paper, window),
                            )
                            .absolute()
                            .inset_0(),
                        )
                        .child(div().relative().child(text.into())),
                )
                .child(div().pt_1().child(actions)),
        )
}

/// A button with a bold label and a smaller note after a line, as
/// "Connect receiver | Serial · TCP". The primary one is ink on the
/// paintings, the other one is paper.
pub fn split_button(
    id: &'static str,
    icon: Icon,
    label: &'static str,
    note: &'static str,
    primary: bool,
) -> Stateful<Div> {
    let (paper, ink) = (Hsla::from(rgb(PAPER)), Hsla::from(rgb(INK)));
    let (face, text) = if primary { (ink, paper) } else { (paper, ink) };
    // Under the pointer, the ink gets lighter and the paper gets whiter.
    let hover = Hsla {
        l: face.l + if primary { 0.1 } else { 0.04 },
        ..face
    };
    h_flex()
        .id(id)
        .h(px(44.))
        .rounded_xl()
        .border_1()
        .border_color(text.opacity(0.18))
        .bg(face.opacity(0.9))
        .shadow_md()
        .text_color(text)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .active(move |style| style.bg(face))
        .child(
            h_flex()
                .h_full()
                .gap_2()
                .px_4()
                .child(icon.size_4())
                .child(div().font_weight(FontWeight::SEMIBOLD).child(label)),
        )
        .child(div().h_full().w(px(1.)).bg(text.opacity(0.18)))
        .child(
            div()
                .px_3()
                .text_sm()
                .text_color(text.opacity(0.7))
                .child(note),
        )
}

fn meadow(cx: &App) -> Div {
    let theme = cx.theme();
    let sky = if theme.mode.is_dark() {
        &MOONLIGHT
    } else {
        &DAYLIGHT
    };
    v_flex()
        .relative()
        .size_full()
        .overflow_hidden()
        .bg(theme.background)
        .child(
            img(Arc::clone(sky))
                .absolute()
                .inset_0()
                .size_full()
                .object_fit(ObjectFit::Cover),
        )
}

/// A strip of paper with torn top and bottom edges, and a thin shadow below.
fn paint_paper(bounds: Bounds<Pixels>, paper: Hsla, window: &mut Window) {
    let shadow = Bounds::new(bounds.origin + point(px(0.), px(2.)), bounds.size);
    for (bounds, color) in [(shadow, black().opacity(0.18)), (bounds, paper)] {
        if let Ok(path) = torn_strip(bounds).build() {
            window.paint_path(path, color);
        }
    }
}

fn torn_strip(bounds: Bounds<Pixels>) -> PathBuilder {
    const DEPTH: f32 = 4.;
    let (left, top) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    // The tears are at fixed places, so the paper does not change from one
    // frame to the next.
    let mut tears = Vec::new();
    let mut x = 0.;
    while x < width {
        let ix = tears.len() as u32;
        tears.push((x, tear(ix), tear(ix + 1000)));
        x += 4. + 6. * tear(ix + 2000);
    }
    tears.push((width, tear(1), tear(2)));

    let mut path = PathBuilder::fill();
    path.move_to(point(px(left), px(top + DEPTH)));
    for &(x, depth, _) in &tears {
        path.line_to(point(px(left + x), px(top + depth * DEPTH)));
    }
    for &(x, _, depth) in tears.iter().rev() {
        path.line_to(point(px(left + x), px(top + height - depth * DEPTH)));
    }
    path.close();
    path
}

/// A fixed depth from 0 to 1 for the tear at `index`.
fn tear(index: u32) -> f32 {
    (index.wrapping_mul(2_654_435_761) >> 24) as f32 / 255.
}
