//! C/N0 bars for each signal, from the newest NAV-SIG. Owner: the sky and
//! signals slice.

use gnss_core::msg::nav_sig::{SigInfo, SignalQuality};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::redraw_on_snapshot;
use crate::app::receiver::Receiver;
use crate::widgets::layout::{heading, panel_body, placeholder};

/// Bar length for each dB-Hz. 55 dB-Hz is a very strong signal.
const PX_PER_DBHZ: f32 = 6.0;
/// The end of the bar scale. A stronger signal, as a spoofer can send,
/// fills the bar and does not draw over the text beside it.
const MAX_DBHZ: u8 = 60;

pub struct SignalsPanel {
    receiver: Entity<Receiver>,
    _redraw: Subscription,
}

impl SignalsPanel {
    pub fn new(receiver: Entity<Receiver>, cx: &mut Context<Self>) -> Self {
        Self {
            _redraw: redraw_on_snapshot(&receiver, cx),
            receiver,
        }
    }
}

impl Render for SignalsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = self.receiver.read(cx).snapshot().clone();
        let signals = &snapshot.state.signals.signals;
        if !snapshot.state.signals.received {
            return panel_body().child(placeholder("No NAV-SIG message yet.", cx));
        }
        if signals.is_empty() {
            return panel_body().child(placeholder(
                "The receiver reports no signals: the newest NAV-SIG has 0 entries.",
                cx,
            ));
        }
        let theme = cx.theme();
        let (used, tracked, muted) = (theme.success, theme.info, theme.muted_foreground);
        let bar_color = |sig: &SigInfo| {
            if sig.used {
                used
            } else if matches!(
                sig.quality,
                SignalQuality::CodeLocked | SignalQuality::CarrierLocked
            ) {
                tracked
            } else {
                muted
            }
        };
        let in_use = signals.iter().filter(|sig| sig.used).count();
        let rows = signals.iter().enumerate().map(|(ix, sig)| {
            // Write the satellite only on its first signal, so that the
            // signals of one satellite read as a group.
            let first =
                ix == 0 || (signals[ix - 1].gnss, signals[ix - 1].sv_id) != (sig.gnss, sig.sv_id);
            h_flex()
                .gap_2()
                .text_sm()
                .child(div().w(px(48.)).when(first, |cell| cell.child(sig.label())))
                .child(div().w(px(64.)).text_color(muted).child(sig.signal_name()))
                .child(
                    div().w(px(f32::from(MAX_DBHZ) * PX_PER_DBHZ)).child(
                        div()
                            .h(px(10.))
                            .w(px(f32::from(sig.cno_dbhz.min(MAX_DBHZ)) * PX_PER_DBHZ))
                            .bg(bar_color(sig)),
                    ),
                )
                .child(div().w(px(64.)).child(format!("{} dB-Hz", sig.cno_dbhz)))
                .child(div().text_color(muted).child(status(sig)))
        });
        panel_body().child(
            v_flex()
                .id("signal-list")
                .size_full()
                .overflow_y_scroll()
                .gap_1()
                .child(heading(
                    format!(
                        "C/N0 of {} signals, {in_use} used (NAV-SIG). Green: used. Blue: code or carrier lock.",
                        signals.len()
                    ),
                    cx,
                ))
                .children(rows),
        )
    }
}

/// The quality, the used flag, and the pseudorange residual of a locked
/// signal. A large residual shows a signal that the receiver rejects.
fn status(sig: &SigInfo) -> String {
    let mut text = sig.quality.text().to_owned();
    if sig.used {
        text.push_str(", used");
    }
    if matches!(
        sig.quality,
        SignalQuality::CodeLocked | SignalQuality::CarrierLocked
    ) {
        text.push_str(&format!(", residual {:.1} m", sig.pr_residual_m));
    }
    text
}
