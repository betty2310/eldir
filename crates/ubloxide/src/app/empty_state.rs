//! The start page and empty panes share the same meadow and centered note.

use std::sync::{Arc, LazyLock};

use gpui_kit::component::{ActiveTheme as _, v_flex};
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

pub fn render(
    title: impl Into<SharedString>,
    text: impl Into<SharedString>,
    actions: impl IntoElement,
    cx: &App,
) -> Div {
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
        .items_center()
        .justify_center()
        .child(
            img(Arc::clone(sky))
                .absolute()
                .inset_0()
                .size_full()
                .object_fit(ObjectFit::Cover),
        )
        .child(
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
