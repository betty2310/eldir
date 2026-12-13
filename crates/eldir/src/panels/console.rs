//! The packet console: every frame in arrival order, in a virtual list that
//! scrolls through the whole history. Owner: the message monitor slice.
//!
//! The list draws only the rows on screen, so its cost does not grow with
//! the message rate or the history. It follows the newest frame while it is
//! at the bottom. Scroll up to stop it; the rows then stay in place while
//! old frames fall out of the history. Click a row to see its fields.

use std::sync::Arc;

use gnss_core::frame::Protocol;
use gnss_core::state::messages::{Decoded, decoded_fields, type_name};
use gnss_link::Snapshot;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::messages::{format_rate, raw_frame};
use super::redraw_on_snapshot;
use crate::app::receiver::Receiver;
use crate::widgets::format::hex;
use crate::widgets::layout::{field_table, heading, panel_body, placeholder};

const ROW_HEIGHT: Pixels = px(20.);
const DETAILS_HEIGHT: Pixels = px(240.);
/// Hex bytes on one row. The detail pane shows the whole frame.
const BYTES_SHOWN: usize = 32;
/// Stream times above this are Unix milliseconds (after 2001) from a live
/// receiver, and show as a UTC clock time.
const UNIX_MS_FROM: i64 = 1_000_000_000_000;

pub struct ConsolePanel {
    receiver: Entity<Receiver>,
    /// The snapshot that the list draws from.
    snapshot: Arc<Snapshot>,
    /// The number of the clicked packet; see `PacketStore::by_number`.
    selected: Option<u64>,
    /// The number of the oldest packet at the last draw.
    first_number: u64,
    scroll: UniformListScrollHandle,
    details_scroll: ScrollHandle,
    _redraw: Subscription,
}

impl ConsolePanel {
    pub fn new(receiver: Entity<Receiver>, cx: &mut Context<Self>) -> Self {
        let snapshot = receiver.read(cx).snapshot().clone();
        Self {
            _redraw: redraw_on_snapshot(&receiver, cx),
            receiver,
            snapshot,
            selected: None,
            first_number: 0,
            scroll: UniformListScrollHandle::new(),
            details_scroll: ScrollHandle::new(),
        }
    }

    /// Follows the newest packet when the list was at its end at the last
    /// draw. Otherwise keeps the same packets on screen when old ones fell
    /// out of the history.
    fn place_scroll(&mut self) -> bool {
        let packets = &self.snapshot.state.packets;
        let first_number = packets.first_number();
        let dropped = first_number.saturating_sub(self.first_number);
        self.first_number = first_number;

        let following = self.scroll.is_scrolled_to_end().unwrap_or(true);
        if following {
            self.scroll.scroll_to_bottom();
        } else if dropped > 0 {
            let base = self.scroll.0.borrow().base_handle.clone();
            let offset = base.offset();
            let y = (offset.y + ROW_HEIGHT * dropped as f32).min(px(0.));
            base.set_offset(point(offset.x, y));
        }
        following
    }

    fn render_rows(
        &self,
        range: std::ops::Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let theme = cx.theme();
        let (active, hover, muted) = (theme.list_active, theme.list_hover, theme.muted_foreground);
        let font = crate::theme::data_font(cx);
        let packets = &self.snapshot.state.packets;
        let first_number = packets.first_number();
        range
            .filter_map(|ix| Some((ix, packets.recent.get(ix)?)))
            .map(|(ix, packet)| {
                let number = first_number + ix as u64;
                let frame = &packet.frame;
                let bytes = match frame.protocol {
                    Protocol::Nmea => String::from_utf8_lossy(&frame.bytes).trim_end().to_owned(),
                    Protocol::Ubx(_) | Protocol::Rtcm => hex(&frame.bytes, BYTES_SHOWN),
                };
                let is_selected = self.selected == Some(number);
                h_flex()
                    .id(("packet", ix))
                    .h(ROW_HEIGHT)
                    .px_2()
                    .gap_3()
                    .font(font.clone())
                    .text_xs()
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .when(is_selected, |row| row.bg(active))
                    .when(!is_selected, |row| row.hover(|style| style.bg(hover)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = Some(number);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .w(px(64.))
                            .flex_shrink_0()
                            .text_color(muted)
                            .child(number.to_string()),
                    )
                    .child(
                        div()
                            .w(px(96.))
                            .flex_shrink_0()
                            .child(format_time(packet.time.millis())),
                    )
                    .child(
                        div()
                            .w(px(130.))
                            .flex_shrink_0()
                            .truncate()
                            .child(type_name(frame)),
                    )
                    .child(
                        div()
                            .w(px(44.))
                            .flex_shrink_0()
                            .text_color(muted)
                            .child(frame.bytes.len().to_string()),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(bytes))
            })
            .collect()
    }

    fn render_details(&self, cx: &mut Context<Self>) -> AnyElement {
        let packets = &self.snapshot.state.packets;
        let Some(number) = self.selected else {
            return placeholder("Click a packet to see its fields.", cx).into_any_element();
        };
        let Some(packet) = packets.by_number(number) else {
            return placeholder(format!("Packet {number} is no longer in the history."), cx)
                .into_any_element();
        };
        let frame = &packet.frame;
        let summary = format!(
            "Packet {number}  ·  {}  ·  {}  ·  {} bytes at offset {}",
            type_name(frame),
            format_time(packet.time.millis()),
            frame.bytes.len(),
            frame.offset
        );
        let fields = match decoded_fields(frame) {
            Decoded::Fields(fields) => field_table(
                fields
                    .into_iter()
                    .map(|(name, value)| (name.into_owned().into(), value.into())),
                cx,
            )
            .into_any_element(),
            Decoded::NoDecoder => {
                placeholder("No decoder for this type yet.", cx).into_any_element()
            }
            Decoded::Malformed => div()
                .text_sm()
                .text_color(cx.theme().warning)
                .child("The decoder rejected this payload.")
                .into_any_element(),
        };
        v_flex()
            .id("packet-details")
            .size_full()
            .gap_2()
            .overflow_y_scroll()
            .track_scroll(&self.details_scroll)
            .child(heading(summary, cx))
            .child(fields)
            .child(raw_frame(frame, cx))
            .into_any_element()
    }
}

impl Render for ConsolePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.snapshot = self.receiver.read(cx).snapshot().clone();
        let snapshot = self.snapshot.clone();
        let state = &snapshot.state;
        let count = state.packets.recent.len();
        if count == 0 {
            return panel_body().child(placeholder("No message yet.", cx));
        }
        let following = self.place_scroll();
        let total_rate: f64 = state.messages.rows().iter().map(|row| row.rate_hz).sum();
        let summary = format!(
            "{} packets, the newest {} kept  ·  {}",
            state.packets.total,
            count,
            format_rate(total_rate)
        );
        let border = cx.theme().border;

        let list = uniform_list(
            "packet-list",
            count,
            cx.processor(|this, range, _, cx| this.render_rows(range, cx)),
        )
        .size_full()
        .track_scroll(&self.scroll);

        panel_body()
            .gap_2()
            .child(
                h_flex()
                    .gap_3()
                    .child(heading(summary, cx))
                    .when(!following, |bar| {
                        bar.child(
                            Button::new("console-follow")
                                .label("Follow newest")
                                .small()
                                .ghost()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.scroll.scroll_to_bottom();
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(heading("#, time, type, bytes, frame", cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(list)
                    .child(Scrollbar::vertical(&self.scroll)),
            )
            .child(
                div()
                    .h(DETAILS_HEIGHT)
                    .flex_shrink_0()
                    .pt_2()
                    .border_t_1()
                    .border_color(border)
                    .child(self.render_details(cx)),
            )
    }
}

/// "08:13:50.250" in UTC for a live receiver, "153.000 s" for a replay
/// whose clock starts at 0.
fn format_time(ms: i64) -> String {
    if ms < UNIX_MS_FROM {
        return format!("{:.3} s", ms as f64 / 1000.0);
    }
    let in_day = ms.rem_euclid(86_400_000);
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        in_day / 3_600_000,
        in_day / 60_000 % 60,
        in_day / 1000 % 60,
        in_day % 1000
    )
}

#[cfg(test)]
mod tests {
    use super::format_time;

    #[test]
    fn formats_live_and_replay_times() {
        assert_eq!(format_time(153_250), "153.250 s");
        // 2026-12-09 08:13:50.250 UTC
        assert_eq!(format_time(1_796_804_030_250), "08:13:50.250");
    }
}
