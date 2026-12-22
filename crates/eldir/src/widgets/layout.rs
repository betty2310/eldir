//! The layout parts the panels share, so that they look the same.
//! `docs/THEME.md` shows when to use which.

use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::*;

/// The body of a panel: a column with the usual padding.
pub fn panel_body() -> Div {
    v_flex().size_full().p_4().gap_4()
}

/// A small heading above a group of values.
pub fn heading(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// Rows of a name and its value, with a thin line between rows. Values are
/// in the fixed-width font, so that digits line up.
pub fn field_table(rows: impl IntoIterator<Item = (SharedString, SharedString)>, cx: &App) -> Div {
    let theme = cx.theme();
    let (muted, line, mono) = (
        theme.muted_foreground,
        theme.table_row_border,
        crate::theme::data_font(cx),
    );
    v_flex()
        .text_sm()
        .children(rows.into_iter().map(|(name, value)| {
            h_flex()
                .gap_3()
                .py_1()
                .border_b_1()
                .border_color(line)
                .child(
                    div()
                        .w(px(150.))
                        .flex_shrink_0()
                        .text_color(muted)
                        .child(name),
                )
                .child(div().font(mono.clone()).child(value))
        }))
}

/// A note in the place of data that did not arrive yet.
pub fn placeholder(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// Text in the fixed-width font, for hex bytes and aligned numbers.
pub fn mono(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .font(crate::theme::data_font(cx))
        .text_sm()
        .child(text.into())
}

/// One large value with its name above and its unit after it, for the few
/// numbers a panel is about, such as the position on the PVT panel.
#[allow(dead_code, reason = "the PVT slice uses it")]
pub fn stat(
    name: impl Into<SharedString>,
    value: impl Into<SharedString>,
    unit: impl Into<SharedString>,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    v_flex()
        .gap_0p5()
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(name.into()),
        )
        .child(
            h_flex()
                .items_baseline()
                .gap_1()
                .child(
                    div()
                        .text_xl()
                        .font(crate::theme::data_font(cx))
                        .child(value.into()),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(unit.into()),
                ),
        )
}

/// A short state in a tinted box, such as "3D" in green. Use a state color
/// of the theme (`success`, `warning`, `danger`) or `muted_foreground`.
pub fn chip(text: impl Into<SharedString>, color: Hsla) -> Div {
    div()
        .px_1p5()
        .rounded_sm()
        .text_xs()
        .bg(color.opacity(0.16))
        .text_color(color)
        .child(text.into())
}

/// A small color square with its name.
pub fn swatch(color: Hsla, text: impl Into<SharedString>, cx: &App) -> Div {
    h_flex()
        .gap_1()
        .items_center()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(div().size(px(8.)).rounded_sm().bg(color))
        .child(text.into())
}
