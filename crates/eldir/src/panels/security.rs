//! Jamming and spoofing state. Owner: the security slice.
//!
//! The top shows the combined jamming and spoofing levels of the store and
//! how long each has held. Below are the messages they come from: SEC-SIG,
//! the SEC-SIGLOG event log, NAV-STATUS, and each RF band of MON-RF. For a
//! SEC-SIG or SEC-SIGLOG version with no decoder, the panel shows the raw
//! bytes and a warning, never a guessed value.

use gnss_core::msg::sec_sig::SigSecurity;
use gnss_core::msg::{MonRf, NavStatus, SecSig, SecSigLog};
use gnss_core::state::security::{Level, SecurityStore, Threat};
use gnss_core::time::StreamTime;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::*;

use super::redraw_on_snapshot;
use crate::app::overview::level_color;
use crate::app::receiver::Receiver;
use crate::widgets::format::hex;
use crate::widgets::layout::{field_table, heading, mono, panel_body, placeholder};

const RAW_BYTES_SHOWN: usize = 48;
const CHANGES_SHOWN: usize = 10;

pub struct SecurityPanel {
    receiver: Entity<Receiver>,
    _redraw: Subscription,
}

impl SecurityPanel {
    pub fn new(receiver: Entity<Receiver>, cx: &mut Context<Self>) -> Self {
        Self {
            _redraw: redraw_on_snapshot(&receiver, cx),
            receiver,
        }
    }
}

impl Render for SecurityPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = self.receiver.read(cx).snapshot().clone();
        let security = &snapshot.state.security;
        let now = snapshot.state.health.last_frame.unwrap_or_default();

        panel_body()
            .id("security")
            .overflow_y_scroll()
            .child(heading("Jamming and spoofing", cx))
            .child(levels(security, now, cx))
            .child(heading("Signal security (SEC-SIG)", cx))
            .child(sec_sig(security.sec_sig.as_ref(), cx))
            .child(heading("Security event log (SEC-SIGLOG)", cx))
            .child(sec_siglog(security.sec_siglog.as_ref(), cx))
            .child(heading("Spoofing flag (NAV-STATUS)", cx))
            .child(match &security.nav_status {
                Some(status) => nav_status(status, security.nav_status_time, now, cx),
                None => placeholder("No NAV-STATUS message yet.", cx),
            })
            .child(heading("RF bands (MON-RF)", cx))
            .child(match &security.mon_rf {
                Some(rf) => rf_bands(rf, cx),
                None => placeholder("No MON-RF message yet.", cx),
            })
            .child(heading("Level changes", cx))
            .child(changes(security, now, cx))
    }
}

/// NAV-STATUS comes once per epoch while its output is on. An older value
/// is a poll answer or an output that stopped, such as the one NAV-STATUS
/// at the start of run1.
const NAV_STATUS_STALE_S: f64 = 5.0;

/// The spoofing state and the fix of NAV-STATUS. An old value says how old
/// it is, and its fix reads as not current, because PVT has the fix now.
fn nav_status(status: &NavStatus, time: Option<StreamTime>, now: StreamTime, cx: &App) -> Div {
    let age_s = time.map_or(0.0, |time| now.seconds_since(time));
    let stale = age_s > NAV_STATUS_STALE_S;
    let fix = if stale {
        "Not current".to_owned()
    } else {
        fix_text(status.gps_fix.label(), status.gps_fix_ok)
    };
    let mut rows = vec![
        ("spoofDetState".into(), status.spoof_det.label().into()),
        ("Fix".into(), fix.into()),
    ];
    if stale {
        rows.push((
            "Received".into(),
            format!(
                "{} ago. Turn on NAV-STATUS for the current state.",
                duration(age_s)
            )
            .into(),
        ));
    }
    field_table(rows, cx)
}

/// One row for each threat: the level in its color, and for how long.
fn levels(security: &SecurityStore, now: StreamTime, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    let row = |name: &'static str, threat: Threat, level: Level| {
        let since = security
            .since(threat)
            .filter(|_| level != Level::NoData)
            .map(|time| format!("for {}", duration(now.seconds_since(time))));
        h_flex()
            .gap_3()
            .child(
                div()
                    .w(px(150.))
                    .flex_shrink_0()
                    .text_color(muted)
                    .child(name),
            )
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(level_color(level, cx))
                    .child(level.label()),
            )
            .children(since.map(|since| div().text_color(muted).child(since)))
    };
    v_flex()
        .gap_1()
        .text_sm()
        .child(row("Jamming", Threat::Jamming, security.jamming))
        .child(row("Spoofing", Threat::Spoofing, security.spoofing))
}

fn sec_sig(message: Option<&SecSig>, cx: &App) -> Div {
    match message {
        Some(SecSig::Decoded { version, security }) => sig_fields(*version, security, cx),
        Some(SecSig::Unsupported { version, raw }) => unsupported("SEC-SIG", *version, raw, cx),
        None => placeholder("No SEC-SIG message yet.", cx),
    }
}

fn sig_fields(version: u8, security: &SigSecurity, cx: &App) -> Div {
    let detector = |enabled: bool, label: &str| {
        if enabled {
            label.to_owned()
        } else {
            format!("Detector off ({label})")
        }
    };
    let mut rows: Vec<(SharedString, SharedString)> = vec![
        ("Version".into(), version.to_string().into()),
        (
            "Jamming state".into(),
            detector(security.jam_detection, security.jam_state.label()).into(),
        ),
        (
            "Spoofing state".into(),
            detector(security.spoof_detection, security.spoof_state.label()).into(),
        ),
    ];
    if version == 2 && security.center_freqs.is_empty() {
        rows.push(("Center frequencies".into(), "None reported yet".into()));
    }
    rows.extend(security.center_freqs.iter().map(|freq| {
        let state = if freq.jammed { "Jammed" } else { "Not jammed" };
        (
            format!("{:.3} MHz", f64::from(freq.khz) / 1000.0).into(),
            state.into(),
        )
    }));
    field_table(rows, cx)
}

fn sec_siglog(message: Option<&SecSigLog>, cx: &App) -> Div {
    match message {
        Some(SecSigLog::Decoded { version, events }) if events.is_empty() => placeholder(
            format!("Version {version}. No events since the receiver started."),
            cx,
        ),
        Some(SecSigLog::Decoded { version, events }) => {
            // The receiver sends the log oldest first; show the newest first.
            let rows = events.iter().rev().map(|event| {
                let ago = match event.seconds_ago {
                    Some(seconds) => format!("{} ago", duration(f64::from(seconds))),
                    None => "More than 45 days ago".to_owned(),
                };
                let what = format!(
                    "{} {} (type {})",
                    event.detection.label(),
                    event.kind.label(),
                    event.detection_code
                );
                (ago.into(), what.into())
            });
            v_flex()
                .gap_1()
                .child(placeholder(
                    format!("Version {version}, {} events, newest first.", events.len()),
                    cx,
                ))
                .child(field_table(rows, cx))
        }
        Some(SecSigLog::Unsupported { version, raw }) => {
            unsupported("SEC-SIGLOG", *version, raw, cx)
        }
        None => placeholder("No SEC-SIGLOG message yet.", cx),
    }
}

fn rf_bands(rf: &MonRf, cx: &App) -> Div {
    if rf.blocks.is_empty() {
        return placeholder("MON-RF lists no RF band.", cx);
    }
    let muted = cx.theme().muted_foreground;
    let cell = |width: f32, text: SharedString| div().w(px(width)).flex_shrink_0().child(text);
    let header = h_flex()
        .text_color(muted)
        .child(cell(70., "Band".into()))
        .child(cell(80., "AGC".into()))
        .child(cell(70., "Noise".into()))
        .child(cell(60., "CW".into()))
        .child(cell(150., "Jamming flag".into()))
        .child(cell(110., "Antenna".into()))
        .child(cell(90., "Power".into()));
    let rows = rf.blocks.iter().map(|block| {
        h_flex()
            .child(cell(70., block.band().into()))
            .child(cell(80., format!("{:.1} %", block.agc_percent()).into()))
            .child(cell(70., block.noise_per_ms.to_string().into()))
            .child(cell(60., block.cw_suppression.to_string().into()))
            .child(cell(150., block.jam_state.label().into()))
            .child(cell(110., block.ant_status.label().into()))
            .child(cell(90., block.ant_power.label().into()))
    });
    v_flex().gap_1().text_sm().child(header).children(rows)
}

/// The newest level changes, newest first, with how long ago each was.
fn changes(security: &SecurityStore, now: StreamTime, cx: &App) -> Div {
    if security.changes.is_empty() {
        return placeholder("No change yet.", cx);
    }
    let rows = security
        .changes
        .iter()
        .rev()
        .take(CHANGES_SHOWN)
        .map(|change| {
            let threat = match change.threat {
                Threat::Jamming => "Jamming",
                Threat::Spoofing => "Spoofing",
            };
            (
                format!("{} ago", duration(now.seconds_since(change.time))).into(),
                format!("{threat}: {}", change.level.label()).into(),
            )
        });
    field_table(rows, cx)
}

fn unsupported(name: &str, version: u8, raw: &[u8], cx: &App) -> Div {
    v_flex()
        .gap_1()
        .child(
            div()
                .text_sm()
                .text_color(cx.theme().warning)
                .child(format!(
                    "{name} version {version} has no decoder. The raw payload is shown."
                )),
        )
        .child(mono(hex(raw, RAW_BYTES_SHOWN), cx))
}

fn fix_text(fix: &str, ok: bool) -> String {
    if ok {
        fix.to_owned()
    } else {
        format!("{fix} (not OK)")
    }
}

/// Such as "42 s", "3 min 5 s", or "2 h 10 min".
fn duration(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    match total {
        0..60 => format!("{total} s"),
        60..3600 => format!("{} min {} s", total / 60, total % 60),
        _ => format!("{} h {} min", total / 3600, total % 3600 / 60),
    }
}

#[cfg(test)]
mod tests {
    use super::duration;

    #[test]
    fn formats_durations() {
        assert_eq!(duration(-1.0), "0 s");
        assert_eq!(duration(59.9), "59 s");
        assert_eq!(duration(185.0), "3 min 5 s");
        assert_eq!(duration(7_800.0), "2 h 10 min");
    }
}
