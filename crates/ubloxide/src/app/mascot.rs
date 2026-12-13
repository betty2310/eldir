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

/// The pixels of the art in the title bar, in points: 42x28 pt for the
/// whole art, so that it fits the 34 pt title bar.
const TITLE_BAR_PIXEL: f32 = 0.75;

/// Below this many screen pixels for each pixel of the art, some pixels of
/// the art would get no screen pixel, and the eyes and the mouth would go.
/// The art is then averaged into the screen pixels, as a smooth resize of
/// an image does.
const SHARP_FROM: f32 = 1.5;

/// The color of a letter of `ROWS`: `W` and `w` fur, `k` eyes, mouth, and
/// dark outline, `O`, `o`, `r`, `y`, and `Y` body in the brand color and
/// its lights, `H`, `h`, `d`, `m`, and `b` helmet, `c` and `C` glass and
/// solar cells, `N` and `n` outline, `g`, `G`, and `s` metal, `S` the shine
/// of the eye. `None` for no pixel.
pub fn color(cell: char) -> Option<Hsla> {
    hex(cell).map(|color| rgb(color).into())
}

fn hex(cell: char) -> Option<u32> {
    Some(match cell {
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
    })
}

/// The mascot for the title bar.
pub fn title_bar_icon() -> impl IntoElement {
    let (width, height) = (ROWS[0].len() as f32, ROWS.len() as f32);
    canvas(|_, _, _| {}, |bounds, _, window, _| paint(bounds, window))
        .flex_shrink_0()
        .w(px(width * TITLE_BAR_PIXEL))
        .h(px(height * TITLE_BAR_PIXEL))
}

/// Paints the art to fill `bounds`, sharp when each pixel of the art has
/// `SHARP_FROM` screen pixels or more, and averaged when it has fewer.
fn paint(bounds: Bounds<Pixels>, window: &mut Window) {
    let scale = window.scale_factor();
    let cell = f32::from(bounds.size.height) / ROWS.len() as f32;
    let (left, top) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
    if cell * scale < SHARP_FROM {
        paint_averaged(left, top, cell * scale, scale, window);
        return;
    }
    // Each edge between two pixels of the art lands on an edge of a screen
    // pixel, so no pixel is blurred. When the scale does not divide evenly,
    // some pixels of the art are one screen pixel wider than others.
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

/// Paints the art with `per_pixel` screen pixels for each pixel of the art,
/// fewer than `SHARP_FROM`. Each screen pixel gets the colors of the pixels
/// of the art that it covers, weighed by how much of it each covers. Each
/// run of one color in a row of screen pixels is one quad.
fn paint_averaged(left: f32, top: f32, per_pixel: f32, scale: f32, window: &mut Window) {
    let (columns, rows) = (ROWS[0].len(), ROWS.len());
    let (origin_x, origin_y) = ((left * scale).round(), (top * scale).round());
    let width = (columns as f32 * per_pixel).ceil() as usize;
    let height = (rows as f32 * per_pixel).ceil() as usize;
    // The part of the screen pixel `index` that covers the pixel `art` of
    // the art, both along one axis.
    let overlap = |index: usize, art: usize| {
        let (from, to) = (index as f32 / per_pixel, (index + 1) as f32 / per_pixel);
        ((to.min(art as f32 + 1.) - from.max(art as f32)) * per_pixel).max(0.)
    };
    let covered = |index: usize, count: usize| {
        let from = (index as f32 / per_pixel) as usize;
        from..(((index + 1) as f32 / per_pixel).ceil() as usize).min(count)
    };
    for y in 0..height {
        let mut row: Vec<Option<Rgba>> = Vec::with_capacity(width);
        for x in 0..width {
            let mut sum = [0f32; 4];
            for art_y in covered(y, rows) {
                let cells = ROWS[art_y].as_bytes();
                for art_x in covered(x, columns) {
                    let Some(color) = hex(cells[art_x] as char) else {
                        continue;
                    };
                    let weight = overlap(x, art_x) * overlap(y, art_y);
                    let color = rgb(color);
                    sum[0] += color.r * weight;
                    sum[1] += color.g * weight;
                    sum[2] += color.b * weight;
                    sum[3] += weight;
                }
            }
            row.push((sum[3] > 0.).then(|| Rgba {
                r: sum[0] / sum[3],
                g: sum[1] / sum[3],
                b: sum[2] / sum[3],
                a: sum[3].min(1.),
            }));
        }
        let mut start = 0;
        while start < width {
            let mut end = start + 1;
            while end < width && row[end] == row[start] {
                end += 1;
            }
            if let Some(color) = row[start] {
                let corner = |x: usize, y: usize| {
                    point(
                        px((origin_x + x as f32) / scale),
                        px((origin_y + y as f32) / scale),
                    )
                };
                window.paint_quad(fill(
                    Bounds::from_corners(corner(start, y), corner(end, y + 1)),
                    color,
                ));
            }
            start = end;
        }
    }
}
