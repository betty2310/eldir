//! The spectrum of each RF band from MON-SPAN: the live trace, max-hold,
//! the average of the newest minute, and a waterfall. Owner: the spectrum
//! slice.
//!
//! The waterfall of a band is one image with a pixel for each bin and a row
//! for each spectrum, newest on top. The panel builds it again only when a
//! new spectrum arrives, about once per second, so a frame draws one image
//! and at most three lines for each band.

use std::sync::Arc;

use gnss_core::msg::mon_span::{BINS, SpanBlock, level_db};
use gnss_core::state::spectrum::{BandSpectrum, WATERFALL_ROWS};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::redraw_on_snapshot;
use crate::app::receiver::Receiver;
use crate::theme::palette;
use crate::widgets::layout::{heading, panel_body, placeholder};
use crate::widgets::paint::{Anchor, Label, line};

/// Room for the dB labels left of a plot.
const AXIS_WIDTH: f32 = 52.;
/// Room for the MHz labels below the chart.
const AXIS_HEIGHT: f32 = 18.;
/// The label size of the shared time chart.
const LABEL_SIZE: f32 = 11.;

/// The center frequencies of the signals that an F9 receiver tracks. The
/// chart marks the ones in its span, so a jammer can be read against them.
const SIGNALS: [(f64, &str); 8] = [
    (1_602.0e6, "G1"),
    (1_575.42e6, "L1 E1"),
    (1_561.098e6, "B1I"),
    (1_278.75e6, "E6"),
    (1_246.0e6, "G2"),
    (1_227.6e6, "L2"),
    (1_207.14e6, "E5b B2I"),
    (1_176.45e6, "L5 E5a"),
];

/// The waterfall colors from the weakest to the strongest level, as RGB.
type Heat = [[u8; 3]; 5];

/// The waterfall colors of the theme on screen: the panel background for
/// the noise floor, then blue, cyan, yellow, and red of the chart series.
fn heat_colors(cx: &App) -> Heat {
    let series = palette(cx).series;
    [
        cx.theme().background,
        series[0],
        series[3],
        series[1],
        series[4],
    ]
    .map(|color| {
        let rgba = Rgba::from(color);
        [rgba.r, rgba.g, rgba.b].map(|c| (c * 255.).round() as u8)
    })
}

pub struct SpectrumPanel {
    receiver: Entity<Receiver>,
    show_max: bool,
    show_average: bool,
    /// One for each band of the store, in its order.
    views: Vec<BandView>,
    _redraw: Subscription,
}

#[derive(Default)]
struct BandView {
    waterfall: Option<Waterfall>,
    /// The max-hold since the user reset it. None shows the max-hold of
    /// the store, which starts with the band.
    held: Option<HeldMax>,
}

struct Waterfall {
    /// The newest spectrum in the image.
    newest: Arc<SpanBlock>,
    /// The colors of the image. The image is built again when the user
    /// changes the theme.
    heat: Heat,
    image: Arc<RenderImage>,
}

struct HeldMax {
    /// The newest spectrum in `max`.
    upto: Arc<SpanBlock>,
    max: [u8; BINS],
}

impl HeldMax {
    fn new(band: &BandSpectrum) -> Self {
        let latest = &band.latest().block;
        Self {
            upto: latest.clone(),
            max: latest.spectrum,
        }
    }

    /// Adds the spectra that arrived after `upto`. False when the band no
    /// longer has `upto`: the band started again, the replay jumped, or the
    /// panel was hidden for longer than the waterfall holds.
    fn catch_up(&mut self, band: &BandSpectrum) -> bool {
        let latest = &band.latest().block;
        if Arc::ptr_eq(&self.upto, latest) {
            return true;
        }
        let Some(newer) = band
            .rows
            .iter()
            .rev()
            .position(|row| Arc::ptr_eq(&row.block, &self.upto))
        else {
            return false;
        };
        for row in band.rows.iter().rev().take(newer) {
            for (held, &level) in self.max.iter_mut().zip(&row.block.spectrum) {
                *held = (*held).max(level);
            }
        }
        self.upto = latest.clone();
        true
    }
}

impl BandView {
    fn update(&mut self, band: &BandSpectrum, heat: Heat, window: &mut Window, cx: &mut App) {
        let newest = &band.latest().block;
        let fresh = self.waterfall.as_ref().is_some_and(|waterfall| {
            Arc::ptr_eq(&waterfall.newest, newest) && waterfall.heat == heat
        });
        if !fresh {
            let rows: Vec<&[u8; BINS]> =
                band.rows.iter().rev().map(|r| &r.block.spectrum).collect();
            let (lo, hi) = color_range(band);
            let bmp = waterfall_bmp(&rows, lo, hi, &heat);
            // Decoding a BMP that this file wrote does not fail. If it did,
            // the old image stays.
            if let Ok(image) =
                Image::from_bytes(ImageFormat::Bmp, bmp).to_image_data(cx.svg_renderer())
            {
                let old = self.waterfall.replace(Waterfall {
                    newest: newest.clone(),
                    heat,
                    image,
                });
                if let Some(old) = old {
                    cx.drop_image(old.image, Some(window));
                }
            }
        }
        if self.held.as_mut().is_some_and(|held| !held.catch_up(band)) {
            self.held = None;
        }
    }

    fn release(self, window: &mut Window, cx: &mut App) {
        if let Some(waterfall) = self.waterfall {
            cx.drop_image(waterfall.image, Some(window));
        }
    }
}

impl SpectrumPanel {
    pub fn new(receiver: Entity<Receiver>, cx: &mut Context<Self>) -> Self {
        Self {
            _redraw: redraw_on_snapshot(&receiver, cx),
            receiver,
            show_max: true,
            show_average: true,
            views: Vec::new(),
        }
    }

    fn reset_max_hold(&mut self, cx: &mut Context<Self>) {
        let snapshot = self.receiver.read(cx).snapshot().clone();
        for (view, band) in self.views.iter_mut().zip(&snapshot.state.spectrum.bands) {
            view.held = Some(HeldMax::new(band));
        }
        cx.notify();
    }
}

#[derive(Clone)]
struct ChartColors {
    grid: Hsla,
    axis: Hsla,
    text: Hsla,
    family: SharedString,
    marker: Hsla,
    live: Hsla,
    max: Hsla,
    average: Hsla,
}

/// What the chart of one band draws, in dB.
struct Chart {
    block: Arc<SpanBlock>,
    live: [f32; BINS],
    max: Option<[f32; BINS]>,
    average: Option<[f32; BINS]>,
    range_db: (f32, f32),
}

impl Render for SpectrumPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = self.receiver.read(cx).snapshot().clone();
        let spectrum = &snapshot.state.spectrum;
        let bands = &spectrum.bands;
        for view in self.views.drain(bands.len().min(self.views.len())..) {
            view.release(window, cx);
        }
        self.views.resize_with(bands.len(), BandView::default);
        let heat = heat_colors(cx);
        for (view, band) in self.views.iter_mut().zip(bands) {
            view.update(band, heat, window, cx);
        }

        if spectrum.updates == 0 {
            return panel_body().child(placeholder(
                "No MON-SPAN message yet. The ZED-F9P sends it from HPG 1.13 and the \
                 ZED-F9K from LAP 1.30, when CFG-MSGOUT-UBX_MON_SPAN is on.",
                cx,
            ));
        }
        if bands.is_empty() {
            return panel_body().child(placeholder("The newest MON-SPAN has 0 RF blocks.", cx));
        }

        let theme = cx.theme();
        let series = palette(cx).series;
        let colors = ChartColors {
            grid: theme.chart_grid,
            axis: theme.border,
            text: theme.muted_foreground,
            family: theme.mono_font_family.clone(),
            marker: theme.muted_foreground.opacity(0.6),
            live: theme.foreground,
            max: series[4],
            average: series[0],
        };
        let muted = theme.muted_foreground;
        let warning = theme.warning;
        let any_reset = self.views.iter().any(|view| view.held.is_some());

        let mut title = format!(
            "Spectrum of {} RF block{} (MON-SPAN), {} messages",
            bands.len(),
            if bands.len() == 1 { "" } else { "s" },
            spectrum.updates
        );
        if let Some(version) = spectrum.version.filter(|&v| v != 0) {
            title.push_str(&format!(
                ". Version {version} is not known: the values can be wrong."
            ));
        }
        let swatch = |color: Hsla, text: &'static str| {
            h_flex()
                .gap_1()
                .items_center()
                .child(div().w(px(12.)).h(px(2.)).bg(color))
                .child(text)
        };
        let toggle = |id: &'static str, label: &'static str, on: bool| {
            let button = Button::new(id).small().label(label);
            if on { button.primary() } else { button }
        };
        let toolbar = h_flex()
            .gap_3()
            .items_center()
            .text_sm()
            .text_color(muted)
            .child(heading(title, cx))
            .child(div().flex_1())
            .child(swatch(colors.live, "Live"))
            .when(self.show_max, |bar| {
                bar.child(swatch(
                    colors.max,
                    if any_reset {
                        "Max-hold since reset"
                    } else {
                        "Max-hold"
                    },
                ))
            })
            .when(self.show_average, |bar| {
                bar.child(swatch(colors.average, "Average of 1 min"))
            })
            .child(
                toggle("max-hold", "Max-hold", self.show_max).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.show_max = !this.show_max;
                        cx.notify();
                    },
                )),
            )
            .child(
                toggle("average", "Average", self.show_average).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.show_average = !this.show_average;
                        cx.notify();
                    },
                )),
            )
            .child(
                Button::new("reset-max-hold")
                    .small()
                    .label("Reset max-hold")
                    .on_click(cx.listener(|this, _, _, cx| this.reset_max_hold(cx))),
            );

        let sections = bands.iter().zip(&self.views).map(|(band, view)| {
            let latest = band.latest().block.clone();
            let max_raw = view.held.as_ref().map_or(&*band.max_hold, |held| &held.max);
            let chart = Chart {
                live: std::array::from_fn(|bin| latest.level_db(bin)),
                max: self
                    .show_max
                    .then(|| std::array::from_fn(|bin| level_db(max_raw[bin]))),
                average: self
                    .show_average
                    .then(|| std::array::from_fn(|bin| band.average_db(bin))),
                range_db: chart_range(band),
                block: latest.clone(),
            };
            let image = view.waterfall.as_ref().map(|w| w.image.clone());
            let (chart_colors, fall_colors) = (colors.clone(), colors.clone());
            let rows = band.rows.len();
            let age_s = band
                .latest()
                .time
                .seconds_since(band.rows.get(0).map_or(band.latest().time, |r| r.time));
            v_flex()
                .flex_1()
                .min_h(px(0.))
                .gap_1()
                .child(
                    div()
                        .text_sm()
                        .when(band.latest().block.pga_db < band.pga_range_db.1, |line| {
                            line.text_color(warning)
                        })
                        .child(band_line(band)),
                )
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, cx| {
                            paint_chart(bounds, &chart, &chart_colors, window, cx)
                        },
                    )
                    .flex_1()
                    .w_full(),
                )
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, cx| {
                            paint_waterfall(
                                bounds,
                                image.clone(),
                                rows,
                                age_s,
                                &fall_colors,
                                window,
                                cx,
                            )
                        },
                    )
                    .h(relative(0.35))
                    .w_full(),
                )
        });

        panel_body().child(toolbar).children(sections)
    }
}

/// One line on a band: where it is, its PGA gain, and its peak. The panel
/// shows it in the warning color while the PGA gain is below the highest
/// gain of the band, because strong RF, such as a jammer, lowers it.
fn band_line(band: &BandSpectrum) -> String {
    let block = &band.latest().block;
    let peak = block.peak_bin();
    let (pga_min, pga_max) = band.pga_range_db;
    format!(
        "{}: center {:.3} MHz, span {:.0} MHz, {:.0} kHz bins. PGA {} dB, {pga_min} to \
         {pga_max} dB seen. Peak {:.1} dB at {:.3} MHz.",
        block.band(),
        f64::from(block.center_hz) / 1e6,
        f64::from(block.span_hz) / 1e6,
        f64::from(block.res_hz) / 1e3,
        block.pga_db,
        block.level_db(peak),
        block.bin_hz(peak) / 1e6,
    )
}

/// The dB range of the chart: from the floor of the average to the top of
/// the max-hold of the store, in steps of 5 dB. Both move slowly, so the
/// axis does not jump with the noise of each spectrum.
fn chart_range(band: &BandSpectrum) -> (f32, f32) {
    let floor = (0..BINS)
        .map(|bin| band.average_db(bin).min(band.latest().block.level_db(bin)))
        .fold(f32::MAX, f32::min);
    let top = (0..BINS)
        .map(|bin| band.max_hold_db(bin))
        .fold(f32::MIN, f32::max);
    let lo = (floor / 5.).floor() * 5.;
    let hi = ((top / 5.).ceil() * 5.).max(lo + 10.);
    (lo, hi)
}

/// The raw levels that the coldest and the hottest waterfall color show:
/// the floor of the average and the top of the max-hold, at least 10 dB
/// apart.
fn color_range(band: &BandSpectrum) -> (u8, u8) {
    let lo = (0..BINS)
        .map(|bin| band.average_db(bin))
        .fold(f32::MAX, f32::min);
    let lo = (lo * 4.) as u8;
    let hi = band.max_hold.iter().copied().max().unwrap_or(0);
    (lo, hi.max(lo.saturating_add(40)))
}

/// The waterfall color of a raw level as RGB.
fn heat(level: u8, lo: u8, hi: u8, colors: &Heat) -> [u8; 3] {
    let t = f32::from(level.clamp(lo, hi) - lo) / f32::from((hi - lo).max(1));
    let at = t * (colors.len() - 1) as f32;
    let ix = (at as usize).min(colors.len() - 2);
    let frac = at - ix as f32;
    let (from, to) = (colors[ix], colors[ix + 1]);
    std::array::from_fn(|c| {
        (f32::from(from[c]) + (f32::from(to[c]) - f32::from(from[c])) * frac).round() as u8
    })
}

/// A 24-bit BMP with one row for each spectrum, `rows[0]` on top.
fn waterfall_bmp(rows: &[&[u8; BINS]], lo: u8, hi: u8, colors: &Heat) -> Vec<u8> {
    const HEADERS: usize = 14 + 40;
    // 256 pixels of 3 bytes is a multiple of 4, so the rows need no padding.
    let image_len = rows.len() * BINS * 3;
    let mut bmp = Vec::with_capacity(HEADERS + image_len);
    bmp.extend(b"BM");
    bmp.extend(((HEADERS + image_len) as u32).to_le_bytes());
    bmp.extend(0u32.to_le_bytes());
    bmp.extend((HEADERS as u32).to_le_bytes());
    bmp.extend(40u32.to_le_bytes());
    bmp.extend((BINS as i32).to_le_bytes());
    // A negative height puts the first row on top.
    bmp.extend((-(rows.len() as i32)).to_le_bytes());
    bmp.extend(1u16.to_le_bytes());
    bmp.extend(24u16.to_le_bytes());
    bmp.extend(0u32.to_le_bytes());
    bmp.extend((image_len as u32).to_le_bytes());
    bmp.extend([0u8; 16]);
    for row in rows {
        for &level in row.iter() {
            let [r, g, b] = heat(level, lo, hi, colors);
            bmp.extend([b, g, r]);
        }
    }
    bmp
}

/// Places bins and levels in a plot.
struct Plot {
    bounds: Bounds<Pixels>,
}

impl Plot {
    fn new(bounds: Bounds<Pixels>, bottom: f32) -> Option<Self> {
        let bounds = Bounds::from_corners(
            point(bounds.left() + px(AXIS_WIDTH), bounds.top() + px(2.)),
            point(bounds.right() - px(4.), bounds.bottom() - px(bottom)),
        );
        (bounds.size.width > px(8.) && bounds.size.height > px(8.)).then_some(Self { bounds })
    }

    /// The x of the middle of bin `bin`. A fraction is between bins.
    fn x(&self, bin: f64) -> Pixels {
        self.bounds.left() + self.bounds.size.width * ((bin + 0.5) / BINS as f64) as f32
    }
}

/// The bin of a frequency, as a fraction.
fn bin_of_hz(block: &SpanBlock, hz: f64) -> f64 {
    (hz - f64::from(block.center_hz)) / (f64::from(block.span_hz) / BINS as f64) + 127.
}

fn paint_chart(
    bounds: Bounds<Pixels>,
    chart: &Chart,
    colors: &ChartColors,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(plot) = Plot::new(bounds, AXIS_HEIGHT) else {
        return;
    };
    let area = plot.bounds;
    let (lo, hi) = chart.range_db;
    let y = |db: f32| area.bottom() - area.size.height * ((db - lo) / (hi - lo)).clamp(0., 1.);

    let step = if hi - lo > 30. { 10. } else { 5. };
    let mut db = (lo / step).ceil() * step;
    while db <= hi {
        let at = y(db);
        line(
            point(area.left(), at),
            point(area.right(), at),
            colors.grid,
            window,
        );
        colors.label(format!("{db:.0} dB")).paint(
            point(area.left() - px(6.), at),
            Anchor::Right,
            window,
            cx,
        );
        db += step;
    }

    let block = &chart.block;
    if block.span_hz > 0 {
        let span_mhz = f64::from(block.span_hz) / 1e6;
        let step_hz = if span_mhz > 60. {
            10e6
        } else if span_mhz > 20. {
            5e6
        } else {
            1e6
        };
        let (first, last) = (block.bin_hz(0), block.bin_hz(BINS - 1));
        let mut hz = (first / step_hz).ceil() * step_hz;
        let label_y = area.bottom() + px(AXIS_HEIGHT / 2. + 1.);
        while hz <= last {
            let x = plot.x(bin_of_hz(block, hz));
            line(
                point(x, area.top()),
                point(x, area.bottom()),
                colors.grid,
                window,
            );
            colors.label(format!("{:.0}", hz / 1e6)).paint(
                point(x, label_y),
                Anchor::Center,
                window,
                cx,
            );
            hz += step_hz;
        }
        for (hz, name) in SIGNALS {
            if !(first..=last).contains(&hz) {
                continue;
            }
            let x = plot.x(bin_of_hz(block, hz));
            let mut marker = PathBuilder::stroke(px(1.)).dash_array(&[px(3.), px(3.)]);
            marker.move_to(point(x, area.top()));
            marker.line_to(point(x, area.bottom()));
            if let Ok(path) = marker.build() {
                window.paint_path(path, colors.marker);
            }
            colors.label(name).paint(
                point(x + px(3.), area.top() + px(LABEL_SIZE * 0.7)),
                Anchor::Left,
                window,
                cx,
            );
        }
    }

    let mut trace = |levels: &[f32; BINS], color: Hsla| {
        let mut path = PathBuilder::stroke(px(1.));
        for (bin, &db) in levels.iter().enumerate() {
            let at = point(plot.x(bin as f64), y(db));
            if bin == 0 {
                path.move_to(at);
            } else {
                path.line_to(at);
            }
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    };
    if let Some(average) = &chart.average {
        trace(average, colors.average);
    }
    if let Some(max) = &chart.max {
        trace(max, colors.max);
    }
    trace(&chart.live, colors.live);
    window.paint_quad(outline(area, colors.axis, BorderStyle::default()));
}

/// The waterfall image fills the plot from the top, one row for each
/// spectrum, so the plot holds `WATERFALL_ROWS` spectra when it is full.
fn paint_waterfall(
    bounds: Bounds<Pixels>,
    image: Option<Arc<RenderImage>>,
    rows: usize,
    age_s: f64,
    colors: &ChartColors,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(plot) = Plot::new(bounds, 2.) else {
        return;
    };
    let area = plot.bounds;
    let filled = area.size.height * (rows.min(WATERFALL_ROWS) as f32 / WATERFALL_ROWS as f32);
    if let Some(image) = image {
        let rect = Bounds::new(area.origin, size(area.size.width, filled));
        window
            .paint_image(rect, rect, Corners::default(), image, 0, false)
            .ok();
    }
    let x = area.left() - px(6.);
    let half_line = px(LABEL_SIZE * 0.65);
    colors
        .label("now")
        .paint(point(x, area.top() + half_line), Anchor::Right, window, cx);
    // One spectrum has no age: its row is "now".
    if age_s >= 0.5 {
        let oldest_y = (area.top() + filled - half_line).max(area.top() + half_line * 3.);
        colors
            .label(format!("-{age_s:.0} s"))
            .paint(point(x, oldest_y), Anchor::Right, window, cx);
    }
    window.paint_quad(outline(area, colors.axis, BorderStyle::default()));
}

impl ChartColors {
    /// An axis label in the fixed-width font, as the shared time chart has.
    fn label(&self, text: impl Into<SharedString>) -> Label {
        Label {
            text: text.into(),
            size: px(LABEL_SIZE),
            color: self.text,
            family: self.family.clone(),
            weight: FontWeight::NORMAL,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gnss_core::msg::mon_span::BINS;
    use gpui_kit::{Image, ImageFormat, SvgRenderer};

    use gnss_core::frame::{Frame, Protocol};
    use gnss_core::msg::mon_span::SpanBlock;
    use gnss_core::msg::{Message, MonSpan};
    use gnss_core::state::FrameCx;
    use gnss_core::state::spectrum::SpectrumStore;
    use gnss_core::time::StreamTime;

    use super::{Heat, HeldMax, heat, waterfall_bmp};

    const HEAT: Heat = [
        [0, 4, 40],
        [31, 58, 147],
        [23, 190, 207],
        [255, 210, 63],
        [255, 59, 48],
    ];

    fn apply(store: &mut SpectrumStore, center_hz: u32, level: u8) {
        let block = SpanBlock {
            spectrum: [level; BINS],
            span_hz: 128_000_000,
            res_hz: 500_000,
            center_hz,
            pga_db: 50,
        };
        let msg = Message::MonSpan(MonSpan {
            version: 0,
            blocks: vec![block],
        });
        let frame = Frame {
            protocol: Protocol::Nmea,
            offset: 0,
            bytes: Vec::new().into(),
        };
        store.apply(&FrameCx {
            time: StreamTime::ZERO,
            frame: &frame,
            msg: &msg,
        });
    }

    #[test]
    fn a_reset_max_hold_holds_only_the_later_spectra() {
        let mut store = SpectrumStore::default();
        apply(&mut store, 1_583_250_000, 200);
        apply(&mut store, 1_583_250_000, 90);
        let mut held = HeldMax::new(&store.bands[0]);
        assert_eq!(held.max[0], 90);

        // Two spectra arrive between two draws; the first is the higher.
        apply(&mut store, 1_583_250_000, 120);
        apply(&mut store, 1_583_250_000, 100);
        assert!(held.catch_up(&store.bands[0]));
        assert_eq!(held.max[0], 120);
        assert_eq!(store.bands[0].max_hold[0], 200);
        assert!(held.catch_up(&store.bands[0]));

        // The band moves, so the held spectra are other frequencies.
        apply(&mut store, 1_235_500_000, 60);
        assert!(!held.catch_up(&store.bands[0]));
    }

    #[test]
    fn the_waterfall_has_the_newest_row_on_top_in_gpui_colors() {
        let (newest, oldest) = ([200u8; BINS], [80u8; BINS]);
        let mut middle = [140u8; BINS];
        middle[255] = 255;
        let bmp = waterfall_bmp(&[&newest, &middle, &oldest], 80, 200, &HEAT);
        let image = Image::from_bytes(ImageFormat::Bmp, bmp)
            .to_image_data(SvgRenderer::new(Arc::new(())))
            .unwrap();
        let size = image.size(0);
        assert_eq!((size.width.0, size.height.0), (256, 3));

        // GPUI keeps an image as BGRA.
        let pixels = image.as_bytes(0).unwrap();
        let pixel = |x: usize, y: usize| &pixels[(y * BINS + x) * 4..][..4];
        assert_eq!(pixel(0, 0), [48, 59, 255, 255], "the hottest color is red");
        assert_eq!(pixel(0, 2), [40, 4, 0, 255], "the coldest color is navy");
        // 140 is the middle of 80 to 200: cyan. 255 is above the range.
        assert_eq!(pixel(0, 1), [207, 190, 23, 255]);
        assert_eq!(pixel(255, 1), [48, 59, 255, 255]);
        // Halfway between navy and blue.
        assert_eq!(heat(95, 80, 200, &HEAT), [16, 31, 94]);
    }
}
