//! Small drawing helpers for the parts that draw on a `canvas`, such as the
//! sky plot and the charts.

use gpui_kit::*;

/// Where a label is, as seen from the point it is drawn at.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Anchor {
    /// The point is at the middle of the left edge of the text.
    Left,
    /// The point is at the middle of the text.
    Center,
    /// The point is at the middle of the right edge of the text.
    Right,
}

/// A line of text for a canvas.
pub struct Label {
    pub text: SharedString,
    pub size: Pixels,
    pub color: Hsla,
    pub family: SharedString,
    pub weight: FontWeight,
}

impl Label {
    pub fn paint(&self, at: Point<Pixels>, anchor: Anchor, window: &mut Window, cx: &mut App) {
        let mut font = crate::theme::body_font(self.family.clone(), cx);
        if self.weight != FontWeight::NORMAL {
            font.weight = self.weight;
        }
        let run = TextRun {
            len: self.text.len(),
            font,
            color: self.color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = window
            .text_system()
            .shape_line(self.text.clone(), self.size, &[run], None);
        let line_height = self.size * 1.3;
        let x = match anchor {
            Anchor::Left => at.x,
            Anchor::Center => at.x - line.width() / 2.,
            Anchor::Right => at.x - line.width(),
        };
        let origin = point(x, at.y - line_height / 2.);
        // Painting only fails when the glyph atlas is full. A missing label
        // is better than a crash.
        let _ = line.paint(origin, line_height, TextAlign::Left, None, window, cx);
    }
}

/// A straight line of 1 pixel.
pub fn line(from: Point<Pixels>, to: Point<Pixels>, color: Hsla, window: &mut Window) {
    let mut path = PathBuilder::stroke(px(1.));
    path.move_to(from);
    path.line_to(to);
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// A circle, filled and with a border.
pub fn circle(
    center: Point<Pixels>,
    radius: Pixels,
    fill: Hsla,
    border: Hsla,
    border_width: Pixels,
    window: &mut Window,
) {
    window.paint_quad(quad(
        Bounds::centered_at(center, size(radius * 2., radius * 2.)),
        Corners::all(radius),
        fill,
        Edges::all(border_width),
        border,
        BorderStyle::default(),
    ));
}
