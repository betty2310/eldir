//! The raw measurements of the newest RXM-RAWX: one row for each signal,
//! with its pseudorange, carrier phase, Doppler, and tracking state.
//!
//! The table is a virtual list, so it draws only the rows on screen. It is
//! wider than a pane in a 2×2 Compare, so it scrolls sideways too.

use std::sync::Arc;

use gnss_core::msg::RxmRawx;
use gnss_core::msg::rxm_rawx::RawMeas;
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::redraw_on_snapshot;
use crate::app::receiver::Receiver;
use crate::widgets::layout::{chip, heading, panel_body, placeholder};

const ROW_HEIGHT: Pixels = px(22.);
const COLUMN_GAP: Pixels = px(8.);
/// A lock time below this marks a new carrier lock or a cycle slip.
const SHORT_LOCK_MS: u16 = 1000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Column {
    Sat,
    Signal,
    Slot,
    Cn0,
    Pseudorange,
    PrStd,
    CarrierPhase,
    CpStd,
    Doppler,
    DoStd,
    Lock,
    Track,
}

impl Column {
    const ALL: [Self; 12] = [
        Self::Sat,
        Self::Signal,
        Self::Slot,
        Self::Cn0,
        Self::Pseudorange,
        Self::PrStd,
        Self::CarrierPhase,
        Self::CpStd,
        Self::Doppler,
        Self::DoStd,
        Self::Lock,
        Self::Track,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::Sat => "Sat",
            Self::Signal => "Signal",
            Self::Slot => "k",
            Self::Cn0 => "C/N0 dB-Hz",
            Self::Pseudorange => "Pseudorange m",
            Self::PrStd => "± m",
            Self::CarrierPhase => "Carrier phase cyc",
            Self::CpStd => "± cyc",
            Self::Doppler => "Doppler Hz",
            Self::DoStd => "± Hz",
            Self::Lock => "Lock ms",
            Self::Track => "Track",
        }
    }

    fn width(self) -> Pixels {
        match self {
            Self::Sat => px(44.),
            Self::Signal => px(60.),
            Self::Slot => px(28.),
            Self::Cn0 => px(80.),
            Self::Pseudorange => px(124.),
            Self::PrStd => px(64.),
            Self::CarrierPhase => px(140.),
            Self::CpStd => px(52.),
            Self::Doppler => px(96.),
            Self::DoStd => px(60.),
            Self::Lock => px(60.),
            Self::Track => px(84.),
        }
    }

    fn right_aligned(self) -> bool {
        !matches!(self, Self::Sat | Self::Signal | Self::Track)
    }

    /// The text of the cell, and whether the receiver marks it not valid.
    fn cell(self, m: &RawMeas) -> (SharedString, bool) {
        let text = match self {
            Self::Sat => m.label(),
            Self::Signal => m.signal_name(),
            Self::Slot => m
                .freq_slot()
                .map(|slot| format!("{slot:+}"))
                .unwrap_or_default(),
            Self::Cn0 => m.cno_dbhz.to_string(),
            Self::Pseudorange => format!("{:.3}", m.pr_m),
            Self::PrStd => format!("{:.2}", m.pr_stdev_m()),
            Self::CarrierPhase => format!("{:.3}", m.cp_cycles),
            Self::CpStd => m
                .cp_stdev_cycles()
                .map(|std| format!("{std:.3}"))
                .unwrap_or_else(|| "?".to_owned()),
            Self::Doppler => format!("{:.3}", m.doppler_hz),
            Self::DoStd => format!("{:.3}", m.doppler_stdev_hz()),
            Self::Lock => m.locktime_ms.to_string(),
            Self::Track => m.track.text(),
        };
        let not_valid = match self {
            Self::Pseudorange | Self::PrStd => !m.track.pr_valid,
            Self::CarrierPhase | Self::CpStd => !m.track.cp_valid,
            _ => false,
        };
        (text.into(), not_valid)
    }
}

/// The columns, the gaps between them, and the padding of a row.
fn table_width() -> Pixels {
    Column::ALL
        .into_iter()
        .map(Column::width)
        .fold(px(0.), |sum, w| sum + w)
        + COLUMN_GAP * (Column::ALL.len() - 1) as f32
        + px(16.)
}

pub struct RawPanel {
    receiver: Entity<Receiver>,
    /// The epoch that the list draws from.
    epoch: Option<Arc<RxmRawx>>,
    list_scroll: UniformListScrollHandle,
    x_scroll: ScrollHandle,
    _redraw: Subscription,
}

impl RawPanel {
    pub fn new(receiver: Entity<Receiver>, cx: &mut Context<Self>) -> Self {
        Self {
            _redraw: redraw_on_snapshot(&receiver, cx),
            receiver,
            epoch: None,
            list_scroll: UniformListScrollHandle::new(),
            x_scroll: ScrollHandle::new(),
        }
    }

    fn render_rows(
        &self,
        range: std::ops::Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let Some(epoch) = &self.epoch else {
            return Vec::new();
        };
        let theme = cx.theme();
        let (muted, line, warning) = (
            theme.muted_foreground,
            theme.table_row_border,
            theme.warning,
        );
        let meas = &epoch.measurements;
        range
            .filter_map(|ix| Some((ix, meas.get(ix)?)))
            .map(|(ix, m)| {
                // Write the satellite only on its first signal, so that the
                // signals of one satellite read as a group.
                let first = ix == 0 || (meas[ix - 1].gnss, meas[ix - 1].sv_id) != (m.gnss, m.sv_id);
                h_flex()
                    .id(("raw", ix))
                    .h(ROW_HEIGHT)
                    .px_2()
                    .gap(COLUMN_GAP)
                    .border_b_1()
                    .border_color(line)
                    .children(Column::ALL.into_iter().map(|column| {
                        let (text, not_valid) = column.cell(m);
                        let text = match column {
                            Column::Sat if !first => SharedString::default(),
                            _ => text,
                        };
                        let short_lock = column == Column::Lock
                            && m.track.cp_valid
                            && m.locktime_ms < SHORT_LOCK_MS;
                        div()
                            .w(column.width())
                            .flex_shrink_0()
                            .truncate()
                            .when(column.right_aligned(), |cell| cell.text_right())
                            .when(
                                not_valid || matches!(column, Column::Signal | Column::Track),
                                |cell| cell.text_color(muted),
                            )
                            .when(short_lock, |cell| cell.text_color(warning))
                            .child(text)
                    }))
            })
            .collect()
    }

    fn render_header(&self, cx: &App) -> Div {
        let theme = cx.theme();
        h_flex()
            .w(table_width())
            .px_2()
            .py_1()
            .gap(COLUMN_GAP)
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .bg(theme.table_head)
            .text_color(theme.table_head_foreground)
            .children(Column::ALL.into_iter().map(|column| {
                div()
                    .w(column.width())
                    .flex_shrink_0()
                    .truncate()
                    .when(column.right_aligned(), |cell| cell.text_right())
                    .child(column.title())
            }))
    }
}

impl Render for RawPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.epoch = self.receiver.read(cx).state().raw.epoch.clone();
        let Some(epoch) = self.epoch.clone() else {
            return panel_body().child(placeholder("No RXM-RAWX message yet.", cx));
        };
        let count = epoch.measurements.len();
        let pr_valid = epoch
            .measurements
            .iter()
            .filter(|m| m.track.pr_valid)
            .count();
        let cp_valid = epoch
            .measurements
            .iter()
            .filter(|m| m.track.cp_valid)
            .count();
        let summary = format!(
            "Week {}  ·  TOW {:.3} s  ·  leap {} s  ·  {count} signals, {pr_valid} pseudorange valid, {cp_valid} carrier phase valid",
            epoch.week, epoch.rcv_tow_s, epoch.leap_s,
        );
        let theme = cx.theme();
        let (warning, muted, font) = (
            theme.warning,
            theme.muted_foreground,
            crate::theme::data_font(cx),
        );
        let top = h_flex()
            .gap_2()
            .flex_wrap()
            // min_w_0 lets the summary wrap in a narrow pane.
            .child(heading(summary, cx).min_w_0())
            .when(epoch.clk_reset, |bar| {
                bar.child(chip("clock reset", warning))
            })
            .when(!epoch.leap_sec_known, |bar| {
                bar.child(chip("leap seconds not determined", muted))
            });
        if count == 0 {
            return panel_body()
                .child(top)
                .child(placeholder("The newest RXM-RAWX has 0 measurements.", cx));
        }

        let list = uniform_list(
            "raw-list",
            count,
            cx.processor(|this, range, _, cx| this.render_rows(range, cx)),
        )
        .flex_1()
        .min_h_0()
        .track_scroll(&self.list_scroll);

        panel_body()
            .gap_2()
            .child(top)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("raw-table")
                            .size_full()
                            .overflow_x_scroll()
                            .track_scroll(&self.x_scroll)
                            .child(
                                v_flex()
                                    .w(table_width())
                                    .h_full()
                                    .font(font)
                                    .text_xs()
                                    .child(self.render_header(cx))
                                    .child(list),
                            ),
                    )
                    .child(Scrollbar::vertical(&self.list_scroll))
                    .child(Scrollbar::horizontal(&self.x_scroll)),
            )
            .child(heading(
                "Gray: not valid. Yellow lock time: under 1 s, a new lock or a cycle slip.",
                cx,
            ))
    }
}
