//! The mascot, our cat as a small GNSS satellite, as pixel art: the art of
//! `docs/design/mascot/cat-satellite.png` and the About dialog, one letter
//! for each pixel. The start page flies it over its satellites, and the
//! title bar shows it. Quads draw it, so each pixel of the art covers whole
//! pixels of the screen, and startup decodes no image for it.

use gpui_kit::*;

pub const ROWS: [&str; 37] = [
    "...........................YO...........................",
    "...........................Oo...........................",
    "...........................Gs...........................",
    "...........................Gs...........................",
    "...........................Gs...........................",
    "..........................yOOo..........................",
    "......................NNCCccccccNN......................",
    ".....................CCCHHHHHHHdhhh.....................",
    "...................NCCHHHHHHHHHHddhhN...................",
    "..................NCHHHcccHHHHHHHHddhN..................",
    ".................CHHCCcHHHHHHHHHHHHddhh.................",
    "................NCHCCCHHHHHHHHHHHHHNddhN................",
    "...............NCHCCCCHHHHHHHHHHHHWWkddhN...............",
    "..............NCHHCCCWWHHHHHHHHHHWSwkHddhN..............",
    "..............CHHCCcwgWWHHWWWWHHWWgwwkdddh..............",
    ".............NcHHckSwwwWWWWWWWWWWwwwwkdddh..............",
    "..............cHcHkWwgWWWWWWWWWWWWgwwNdddh..............",
    "............NcHHcHNWwWWWWWWWWWWWWWWwwNddddhk............",
    "...........YYcHHHHNWWWWWWWWWWWWWWWWWWwddddhOO...........",
    "..........NYOhHHHHWWWWWWWWWWWWWWWWWWWWddddhOYk..........",
    "...........OOhdHHWWWWWkkWWWWWWWWkkWWWWwdmdhOOk..........",
    "...........OOhdHHWWWWWkkWWWWWWWWkkWWWWwdbdhOON..........",
    "..........NoohddkWWWWWWWWWWWWWWWWWWWWWwNgdhooN..........",
    "...........ooNddkWWWWWWWWkWkkWkWWWWWWWwkgdoooN..........",
    "...........koOkdkWWWWWWWWWkWWkWWWWWWWWwggNooN...........",
    ".............OkdNwWWWWWWWWWWWWWWWWWWWwwgdkoN............",
    "...............kdkwWWWWWWWWWWWWWWWWWwwwdk...............",
    "CcccccccccccN..YkdwwwWWWWWWWWWWWWWwwwWdkO..CcccccccccccN",
    "chhhnhhhnhhHN..OYdkgwwwwWWWWWWWWwwwwgkkOo..chhhnhhhnhhHN",
    "chhHnHhHnHHHNrrkOYksggwwwwwwwwwwwwgggkOo.rrchhHnHhHnHHHN",
    "cnnnnnnnnnnnNyyyoOYkkkgwwwwwwwwwwgNkkOokyyycnnnnnnnnnnnN",
    "chhHnHhHnHHHNOOOooOOOOYYYYYYYYYYYOOoooooOOOchhHnHhHnHHHN",
    "chhHnHHHnHHHNoooookkOOOOOOOOOOOOOOookkooooochhHnHHHnHHHN",
    "chhhnhhhnhhHNrr.koOOkkOOOOOOOOOOOokkoook.rrchhhnhhhnhhHN",
    "NNNNNNNNNNNNN....NOOOYYkkkkkkkkkkooooo.....NNNNNNNNNNNNN",
    "....................kkOOOOOOOOOOoook....................",
    "......................NNNNNNNNNNNN......................",
];

/// The pixels of the art in the title bar, in points. At 1 each pixel of
/// the art is whole screen pixels at 1x and 2x, and the face reads. The
/// title bar is tall enough for it (`workspace::TITLE_BAR_HEIGHT`).
const TITLE_BAR_PIXEL: f32 = 1.;

/// The color of a letter of `ROWS`: `W` and `w` fur, `k` eyes, mouth, and
/// dark outline, `O`, `o`, `r`, `y`, and `Y` body in the brand color and
/// its lights, `H`, `h`, `d`, `m`, and `b` helmet, `c` and `C` glass and
/// solar cells, `N` and `n` outline, `g`, `G`, and `s` metal, `S` the shine
/// of the eye. `None` for no pixel.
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
        'd' => 0x293e65,
        'm' => 0x444c72,
        'b' => 0x435e94,
        'c' => 0x7ad6f2,
        'C' => 0xd8f8ff,
        'N' => 0x1c284c,
        'n' => 0x153452,
        'g' => 0x8692ba,
        'G' => 0xa6b2cc,
        's' => 0x606c88,
        'S' => 0xfffdf0,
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
