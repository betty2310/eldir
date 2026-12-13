//! The message monitor: every message type with its rate, count, age, and
//! length, sorted by a column, and the decoded fields of the selected type.
//! Owner: the message monitor slice.
//!
//! [`MessagesPanel::single`] shows one type only. The sidebar opens it for
//! a message type.

use std::borrow::Cow;
use std::cmp::Ordering;

use gnss_core::frame::{Frame, Protocol};
use gnss_core::state::messages::{Decoded, MessageRow, decoded_fields};
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::redraw_on_snapshot;
use crate::app::receiver::Receiver;
use crate::widgets::layout::{field_table, heading, mono, panel_body, placeholder};

/// Bytes on one line of a hex dump.
const HEX_DUMP_WIDTH: usize = 16;
/// The hex dump stops after this many bytes. NAV-SAT and RXM-RAWX with all
/// signals are a few kilobytes.
const HEX_DUMP_MAX: usize = 1024;
const LIST_WIDTH: Pixels = px(470.);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Column {
    Name,
    Rate,
    Count,
    Age,
    Len,
}

impl Column {
    const ALL: [Self; 5] = [Self::Name, Self::Rate, Self::Count, Self::Age, Self::Len];

    fn title(self) -> &'static str {
        match self {
            Self::Name => "Type",
            Self::Rate => "Rate",
            Self::Count => "Count",
            Self::Age => "Age",
            Self::Len => "Bytes",
        }
    }

    fn width(self) -> Pixels {
        match self {
            Self::Name => px(170.),
            Self::Rate => px(70.),
            Self::Count => px(70.),
            Self::Age => px(70.),
            Self::Len => px(60.),
        }
    }

    /// A new sort on this column starts high to low, except for the name.
    fn starts_descending(self) -> bool {
        self != Self::Name
    }

    fn compare(self, a: &MessageRow, b: &MessageRow) -> Ordering {
        match self {
            Self::Name => a.name.cmp(&b.name),
            Self::Rate => a.rate_hz.total_cmp(&b.rate_hz),
            Self::Count => a.count.cmp(&b.count),
            Self::Age => a.age_s.total_cmp(&b.age_s),
            Self::Len => a.len.cmp(&b.len),
        }
    }

    fn cell(self, row: &MessageRow) -> SharedString {
        match self {
            Self::Name => SharedString::from(&row.name),
            Self::Rate => format_rate(row.rate_hz).into(),
            Self::Count => row.count.to_string().into(),
            Self::Age => format!("{:.1} s", row.age_s).into(),
            Self::Len => row.len.to_string().into(),
        }
    }
}

pub struct MessagesPanel {
    receiver: Entity<Receiver>,
    /// The name of the selected message type.
    selected: Option<SharedString>,
    /// Show only the selected type, with no list.
    single: bool,
    sort: Column,
    descending: bool,
    /// The sorted rows of the newest snapshot, for the list to draw.
    rows: Vec<MessageRow>,
    list_scroll: UniformListScrollHandle,
    details_scroll: ScrollHandle,
    _redraw: Subscription,
}

impl MessagesPanel {
    pub fn new(receiver: Entity<Receiver>, cx: &mut Context<Self>) -> Self {
        Self {
            _redraw: redraw_on_snapshot(&receiver, cx),
            receiver,
            selected: None,
            single: false,
            sort: Column::Name,
            descending: false,
            rows: Vec::new(),
            list_scroll: UniformListScrollHandle::new(),
            details_scroll: ScrollHandle::new(),
        }
    }

    /// Shows one message type, by its name in the message store, such as
    /// "NAV-PVT" or "NMEA GNGGA".
    pub fn single(receiver: Entity<Receiver>, name: SharedString, cx: &mut Context<Self>) -> Self {
        Self {
            selected: Some(name),
            single: true,
            ..Self::new(receiver, cx)
        }
    }

    fn sort_by(&mut self, column: Column, cx: &mut Context<Self>) {
        if self.sort == column {
            self.descending = !self.descending;
        } else {
            self.sort = column;
            self.descending = column.starts_descending();
        }
        cx.notify();
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (head, head_text) = (theme.table_head, theme.table_head_foreground);
        h_flex()
            .px_2()
            .py_1()
            .text_sm()
            .font_weight(FontWeight::SEMIBOLD)
            .bg(head)
            .text_color(head_text)
            .children(Column::ALL.into_iter().map(|column| {
                let arrow = match (column == self.sort, self.descending) {
                    (false, _) => "",
                    (true, false) => " ▲",
                    (true, true) => " ▼",
                };
                div()
                    .id(column.title())
                    .w(column.width())
                    .flex_shrink_0()
                    .cursor_pointer()
                    .child(format!("{}{arrow}", column.title()))
                    .on_click(cx.listener(move |this, _, _, cx| this.sort_by(column, cx)))
            }))
    }

    fn render_rows(
        &self,
        range: std::ops::Range<usize>,
        cx: &mut Context<Self>,
    ) -> Vec<Stateful<Div>> {
        let theme = cx.theme();
        let (active, hover, muted) = (theme.list_active, theme.list_hover, theme.muted_foreground);
        self.rows[range.clone()]
            .iter()
            .zip(range)
            .map(|(row, ix)| {
                let name = SharedString::from(&row.name);
                let is_selected = self.selected.as_ref() == Some(&name);
                // A type that stopped keeps its row, grayed like in u-center.
                let stopped = row.rate_hz == 0.0;
                h_flex()
                    .id(("message", ix))
                    .px_2()
                    .text_sm()
                    .cursor_pointer()
                    .when(stopped, |row| row.text_color(muted))
                    .when(is_selected, |row| row.bg(active))
                    .when(!is_selected, |row| row.hover(|style| style.bg(hover)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = Some(name.clone());
                        cx.notify();
                    }))
                    .children(Column::ALL.into_iter().map(|column| {
                        div()
                            .w(column.width())
                            .flex_shrink_0()
                            .truncate()
                            .child(column.cell(row))
                    }))
            })
            .collect()
    }

    fn render_details(&self, cx: &mut Context<Self>) -> AnyElement {
        let snapshot = self.receiver.read(cx).snapshot().clone();
        let messages = &snapshot.state.messages;
        let Some(name) = &self.selected else {
            return placeholder("Select a message type to see its fields.", cx).into_any_element();
        };
        let (Some(stats), Some(row)) = (messages.get(name), messages.row(name)) else {
            return placeholder(format!("No {name} yet."), cx).into_any_element();
        };
        let summary = format!(
            "{}  ·  {}  ·  {} received  ·  {:.1} s ago  ·  {} bytes",
            row.name,
            format_rate(row.rate_hz),
            row.count,
            row.age_s,
            row.len
        );
        let fields: AnyElement = match decoded_fields(&stats.last) {
            Decoded::Fields(fields) => field_table(
                fields
                    .into_iter()
                    .map(|(name, value)| (field_name(name), value.into())),
                cx,
            )
            .into_any_element(),
            Decoded::NoDecoder => {
                placeholder("No decoder for this type yet. The raw bytes are below.", cx)
                    .into_any_element()
            }
            Decoded::Malformed => div()
                .text_sm()
                .text_color(cx.theme().warning)
                .child("The decoder rejected this payload. The raw bytes are below.")
                .into_any_element(),
        };
        v_flex()
            .id("message-details")
            .size_full()
            .gap_3()
            .overflow_y_scroll()
            .track_scroll(&self.details_scroll)
            .child(heading(summary, cx))
            .child(fields)
            .child(heading("Raw frame", cx))
            .child(raw_frame(&stats.last, cx))
            .into_any_element()
    }
}

impl Render for MessagesPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let details = self.render_details(cx);
        if self.single {
            return panel_body().child(details);
        }

        let snapshot = self.receiver.read(cx).snapshot().clone();
        let messages = &snapshot.state.messages;
        self.rows = messages.rows();
        if self.rows.is_empty() {
            return panel_body().child(placeholder("No message yet.", cx));
        }
        let (sort, descending) = (self.sort, self.descending);
        self.rows.sort_by(|a, b| {
            let order = sort.compare(a, b).then_with(|| a.name.cmp(&b.name));
            if descending { order.reverse() } else { order }
        });
        let total_rate: f64 = self.rows.iter().map(|row| row.rate_hz).sum();
        let summary = format!(
            "{} types  ·  {} messages  ·  {}",
            self.rows.len(),
            self.rows.iter().map(|row| row.count).sum::<u64>(),
            format_rate(total_rate)
        );

        let list = uniform_list(
            "message-list",
            self.rows.len(),
            cx.processor(|this, range, _, cx| this.render_rows(range, cx)),
        )
        .size_full()
        .track_scroll(&self.list_scroll);

        panel_body()
            .flex_row()
            .child(
                v_flex()
                    .w(LIST_WIDTH)
                    .flex_shrink_0()
                    .h_full()
                    .gap_1()
                    .child(heading(summary, cx))
                    .child(self.render_header(cx))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(list)
                            .child(Scrollbar::vertical(&self.list_scroll)),
                    ),
            )
            .child(div().flex_1().min_w_0().h_full().child(details))
    }
}

/// "5 Hz", "0.2 Hz", or "0 Hz".
pub fn format_rate(hz: f64) -> String {
    if hz == 0.0 {
        "0 Hz".to_owned()
    } else if hz >= 10.0 {
        format!("{hz:.0} Hz")
    } else if hz >= 0.95 {
        format!("{hz:.1} Hz")
    } else {
        format!("{hz:.2} Hz")
    }
}

fn field_name(name: Cow<'static, str>) -> SharedString {
    match name {
        Cow::Borrowed(name) => SharedString::new_static(name),
        Cow::Owned(name) => name.into(),
    }
}

/// An NMEA sentence as text, other frames as a hex dump.
pub fn raw_frame(frame: &Frame, cx: &App) -> Div {
    match frame.protocol {
        Protocol::Nmea => mono(
            String::from_utf8_lossy(&frame.bytes).trim_end().to_owned(),
            cx,
        ),
        Protocol::Ubx(_) | Protocol::Rtcm => v_flex().children(
            hex_dump(&frame.bytes, HEX_DUMP_MAX)
                .into_iter()
                .map(|line| mono(line, cx)),
        ),
    }
}

/// Lines of 16 bytes with their offset, such as "0010  B5 62 …". After `max`
/// bytes, one line says how many more there are.
pub fn hex_dump(bytes: &[u8], max: usize) -> Vec<String> {
    let shown = &bytes[..bytes.len().min(max)];
    let mut lines: Vec<String> = shown
        .chunks(HEX_DUMP_WIDTH)
        .enumerate()
        .map(|(ix, chunk)| {
            let hex: Vec<String> = chunk.iter().map(|byte| format!("{byte:02X}")).collect();
            format!("{:04X}  {}", ix * HEX_DUMP_WIDTH, hex.join(" "))
        })
        .collect();
    if bytes.len() > max {
        lines.push(format!("… +{} bytes", bytes.len() - max));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::{format_rate, hex_dump};

    #[test]
    fn formats_rates_and_hex_dumps() {
        assert_eq!(format_rate(0.0), "0 Hz");
        assert_eq!(format_rate(0.2), "0.20 Hz");
        assert_eq!(format_rate(0.96), "1.0 Hz");
        assert_eq!(format_rate(25.4), "25 Hz");

        let bytes: Vec<u8> = (0..20).collect();
        assert_eq!(
            hex_dump(&bytes, 18),
            [
                "0000  00 01 02 03 04 05 06 07 08 09 0A 0B 0C 0D 0E 0F",
                "0010  10 11",
                "… +2 bytes",
            ]
        );
    }
}
