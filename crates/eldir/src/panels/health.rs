//! How well the stream arrives and how the recording does. Owner: the
//! recorder and recording health slice.
//!
//! Three groups: the stream (data rate and totals), the receiver's transmit
//! buffer from MON-TXBUF, and the recording (file, size, and header).
//! Styling comes from the shared layout parts; the theme owns the look.

use gnss_core::msg::mon_txbuf::PORT_NAMES;
use gnss_core::state::health::HealthStore;
use gnss_core::time::StreamTime;
use gnss_link::LinkStatus;
use gpui_kit::*;

use super::redraw_on_snapshot;
use crate::app::receiver::Receiver;
use crate::widgets::format::byte_count;
use crate::widgets::layout::{field_table, heading, panel_body, placeholder};

pub struct HealthPanel {
    receiver: Entity<Receiver>,
    _redraw: Subscription,
}

impl HealthPanel {
    pub fn new(receiver: Entity<Receiver>, cx: &mut Context<Self>) -> Self {
        Self {
            _redraw: redraw_on_snapshot(&receiver, cx),
            receiver,
        }
    }
}

type Rows = Vec<(SharedString, SharedString)>;

fn row(name: &str, value: impl Into<SharedString>) -> (SharedString, SharedString) {
    (SharedString::from(name.to_owned()), value.into())
}

fn stream_rows(health: &HealthStore, now: StreamTime) -> Rows {
    let rate = match health.rate_at(now) {
        Some(rate) => format!(
            "{}/s, {:.0} messages/s",
            byte_count(rate.bytes_per_second.round() as u64),
            rate.frames_per_second
        ),
        None => "Measuring".to_owned(),
    };
    vec![
        row("Data rate", rate),
        row("Received", byte_count(health.bytes)),
        row("UBX messages", health.ubx_frames.to_string()),
        row("NMEA sentences", health.nmea_frames.to_string()),
        row("RTCM messages", health.rtcm_frames.to_string()),
        row("Bad checksums", health.framer.bad_checksums.to_string()),
        row(
            "Bytes outside frames",
            health.framer.skipped_bytes.to_string(),
        ),
        row("Malformed messages", health.malformed.to_string()),
        row("Decoder panics", health.panics.to_string()),
    ]
}

/// None until the receiver sent MON-TXBUF.
fn tx_buffer_rows(health: &HealthStore, now: StreamTime) -> Option<Rows> {
    let buf = health.tx_buffer.as_ref()?;
    let mut rows = vec![row(
        "Buffer use",
        format!("{} % now, {} % peak", buf.total_usage, buf.total_peak_usage),
    )];
    // Only the ports that carry data, such as USB or UART1.
    rows.extend(
        PORT_NAMES
            .iter()
            .enumerate()
            .filter(|&(port, _)| buf.peak_usage[port] > 0 || buf.pending[port] > 0)
            .map(|(port, name)| {
                row(
                    name,
                    format!(
                        "{} % now, {} % peak, {} B pending",
                        buf.usage[port], buf.peak_usage[port], buf.pending[port]
                    ),
                )
            }),
    );
    let overflow = if !buf.overflow() {
        "None now".to_owned()
    } else {
        let mut why: Vec<String> = buf
            .ports_at_limit()
            .map(|port| format!("{port} at its limit"))
            .collect();
        if buf.buffer_full() {
            why.push("buffer full, output dropped".to_owned());
        }
        if buf.memory_error() {
            why.push("memory allocation error".to_owned());
        }
        why.join(", ")
    };
    rows.push(row("Overflow", overflow));
    let history = match health.last_tx_overflow {
        Some(at) => format!(
            "{} reports, the last {:.0} s ago",
            health.tx_overflows,
            now.seconds_since(at).max(0.0)
        ),
        None => "0 reports".to_owned(),
    };
    rows.push(row("Overflow history", history));
    Some(rows)
}

fn recording_rows(health: &HealthStore, link: &LinkStatus) -> Rows {
    let mut rows = match &link.recording {
        Some(recording) => vec![
            row("Recording", "On"),
            row("File size", byte_count(recording.bytes)),
            row("File", recording.path.display().to_string()),
        ],
        None => vec![row("Recording", "Off")],
    };
    if let Some(error) = &link.recording_error {
        rows.push(row("Problem", error.clone()));
    }
    // What the next file starts with. A running file has the header that
    // was known when it started.
    let header = &health.header;
    let version = if header.mon_ver.is_some() {
        "MON-VER"
    } else {
        "No MON-VER yet: identify the receiver before you record"
    };
    rows.push(row(
        "Header",
        format!(
            "{version}, {} configuration messages",
            header.config_frames()
        ),
    ));
    rows
}

impl Render for HealthPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let receiver = self.receiver.read(cx);
        let snapshot = receiver.snapshot().clone();
        let health = &snapshot.state.health;
        // A live rate falls to 0 when the data stops. A replay has no
        // wall clock, so its rate is the one at the newest frame.
        let now = if receiver.source().is_live() {
            gnss_link::source::now()
        } else {
            health.last_frame.unwrap_or_default()
        };

        let tx_buffer = match tx_buffer_rows(health, now) {
            Some(rows) => field_table(rows, cx),
            None => placeholder(
                "No MON-TXBUF message yet. Turn on its output to see the buffer use.",
                cx,
            ),
        };
        panel_body()
            .child(heading("Stream", cx))
            .child(field_table(stream_rows(health, now), cx))
            .child(heading("Receiver transmit buffer (MON-TXBUF)", cx))
            .child(tx_buffer)
            .child(heading("Recording", cx))
            .child(field_table(recording_rows(health, &snapshot.link), cx))
    }
}
