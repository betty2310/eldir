//! The mascot, our cat as a small GNSS satellite, as pixel art: the art of
//! `docs/design/app-icon-windows-small.png`, one letter for each pixel. The
//! start page flies it over its satellites, and the title bar shows it.
//! Quads draw it, so each pixel of the art covers whole pixels of the
//! screen at any scale, and startup decodes no image for it.

use gpui_kit::*;

pub const ROWS: [&str; 20] = [
    "............YO............",
    "............Gs............",
    "...........yOOo...........",
    "........NCCccccCN.........",
    "......NCCchhhhhhccN.......",
    ".....NcCChHHHHHHhhhN......",
    ".....CcChHHWWHHWWHHhN.....",
    "....NcChHHWwWWWwWHhhN.....",
    "....CcChHHWWWWWWWWHHN.....",
    "...yCChHHWWkWWWWkWHHOy....",
    "...OOhHHWWWWWWWWWWWHOO....",
    "...OOhHHWWWkWkkWkWWHOo....",
    "....oOhHHwWWkWWkWWwHro....",
    ".....oOhHwwWWWWWWwwro.....",
    "CccccNogwwwwwwwwwwgoNCcccc",
    "chnhNyOoOOYYYYYYOOoOychnhN",
    "cHnHNyOoOOOOOOOOOOoOycHnHN",
    "chnhN.roOOOOOOOOOOor.chnhN",
    "chnhN..roooOOOOooor..chnhN",
    "NNNNN...rrrrrrrrrr...NNNNN",
];

/// The pixels of the art in the title bar, in points. At 1.5 each pixel of
/// the art is 3 screen pixels on a 2x display, and the icon fills most of
/// the height of the title bar, so that the face reads.
const TITLE_BAR_PIXEL: f32 = 1.5;

/// The color of a letter of `ROWS`: `W` and `w` fur, `k` eyes and mouth,
/// `O`, `o`, `r`, `y`, and `Y` collar and body in the brand color, `H` and
/// `h` helmet, `c` and `C` glass and solar cells, `N` and `n` outline, `g`,
/// `G`, and `s` metal. `None` for no pixel.
pub fn color(cell: char) -> Option<Hsla> {
    let color = match cell {
        'W' => 0xeef2fa,
        'w' => 0xc2cce4,
        'k' => 0x181a30,
        'O' => 0xf74c00,
        'o' => 0xa82a10,
        'r' => 0x581818,
        'y' => 0xff882a,
        'Y' => 0xffd266,
        'H' => 0x215e8a,
        'h' => 0x3892c2,
        'c' => 0x7ad6f2,
        'C' => 0xd8f8ff,
        'N' => 0x1c284c,
        'n' => 0x153452,
        'g' => 0x8692ba,
        'G' => 0xa6b2cc,
        's' => 0x606c88,
        _ => return None,
    };
    Some(rgb(color).into())
}

/// The mascot for the title bar.
pub fn title_bar_icon() -> impl IntoElement {
    let (width, height) = (ROWS[0].len() as f32, ROWS.len() as f32);
    canvas(|_, _, _| {}, |bounds, _, window, _| paint(bounds, window))
        .flex_shrink_0()
        .w(px(width * TITLE_BAR_PIXEL))
        .h(px(height * TITLE_BAR_PIXEL))
}

/// Paints the art to fill `bounds`. Each edge between two pixels of the art
/// lands on an edge of a screen pixel, so no pixel is blurred. When the
/// scale does not divide evenly, some pixels of the art are one screen
/// pixel wider than others.
fn paint(bounds: Bounds<Pixels>, window: &mut Window) {
    let scale = window.scale_factor();
    let cell = f32::from(bounds.size.height) / ROWS.len() as f32;
    let (left, top) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
    let edge = |from: f32, index: usize| ((from + index as f32 * cell) * scale).round() / scale;
    for (row, cells) in ROWS.iter().enumerate() {
        let cells = cells.as_bytes();
        let (y, bottom) = (edge(top, row), edge(top, row + 1));
        let mut start = 0;
        while start < cells.len() {
            let mut end = start + 1;
            while end < cells.len() && cells[end] == cells[start] {
                end += 1;
            }
            if let Some(color) = color(cells[start] as char) {
                let (x, right) = (edge(left, start), edge(left, end));
                window.paint_quad(fill(
                    Bounds::from_corners(point(px(x), px(y)), point(px(right), px(bottom))),
                    color,
                ));
            }
            start = end;
        }
    }
}
