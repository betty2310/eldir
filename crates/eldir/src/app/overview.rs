//! What the shell shows about each receiver next to its name, so that a
//! problem in a receiver that is not on screen stays visible.
//!
//! A jamming or spoofing mark shows only when a detector indicates an
//! attack, so the bar stays quiet in normal use.

use gnss_core::msg::{CarrierSolution, NavPvt};
use gnss_core::state::security::Level;
use gnss_link::{LinkState, Snapshot};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::*;

use super::reset::{self, Phase, ResetStatus};
use crate::theme::{self, icons};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary {
    /// Such as "3D", "RTK fixed", or "No fix". None before the first NAV-PVT.
    pub fix: Option<&'static str>,
    pub has_fix: bool,
    pub recording: bool,
    pub jamming: Level,
    pub spoofing: Level,
    /// Why the link does not deliver data, when it does not.
    pub problem: Option<String>,
    /// The newest cold, warm, or hot start, and how far it is.
    pub reset: Option<ResetStatus>,
}

impl Summary {
    /// True when jamming or spoofing is indicated. Cheap: the shell calls it
    /// for each receiver to decide whether to list it in the status bar.
    pub fn has_security_alert(&self) -> bool {
        self.jamming.is_alert() || self.spoofing.is_alert()
    }
}

pub fn summarize(snapshot: &Snapshot) -> Summary {
    let pvt = snapshot.state.pvt.pvt.as_ref();
    Summary {
        fix: pvt.map(fix_label),
        has_fix: pvt.is_some_and(|pvt| pvt.gnss_fix_ok),
        recording: snapshot.link.recording.is_some(),
        jamming: snapshot.state.security.jamming,
        spoofing: snapshot.state.security.spoofing,
        problem: match &snapshot.link.state {
            LinkState::Failed(why) => Some(why.clone()),
            LinkState::Reconnecting(why) => Some(format!("Reconnecting: {why}")),
            LinkState::Connecting | LinkState::Open | LinkState::Ended => {
                snapshot.link.recording_error.clone()
            }
        },
        reset: reset::status(snapshot),
    }
}

/// The RTK state when there is one, else the fix type. A fix that the
/// receiver does not trust (`gnssFixOK` is 0) counts as no fix.
fn fix_label(pvt: &NavPvt) -> &'static str {
    match (pvt.gnss_fix_ok, pvt.carrier) {
        (false, _) => "No fix",
        (true, CarrierSolution::None) => pvt.fix_type.label(),
        (true, carrier) => carrier.label(),
    }
}

/// The theme color of a security level. Panels use the same colors.
pub fn level_color(level: Level, cx: &App) -> Hsla {
    let theme = cx.theme();
    match level {
        Level::Critical => theme.danger,
        Level::Warning => theme.warning,
        Level::Clear => theme.success,
        Level::NoData | Level::Off | Level::Unknown => theme.muted_foreground,
    }
}

/// A small icon in a state color, with a tooltip that says it in words, as
/// THEME.md asks for a state color.
fn mark(id: &'static str, svg: &[u8], color: Hsla, tip: String) -> Stateful<Div> {
    div()
        .id(id)
        .flex_shrink_0()
        .child(theme::icon(svg).size(px(13.)).text_color(color))
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
}

/// The marks after the name of a receiver: the fix, jamming, spoofing, a
/// restart until the first fix after it, and a link problem, as icons. RTK adds the word "RTK" or "Float", which
/// matters most. `id` must be unique among the siblings of the marks.
pub fn badges(id: impl Into<ElementId>, summary: &Summary, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let fix = summary.fix.map(|fix| {
        let rtk = match fix {
            "RTK fixed" => Some("RTK"),
            "RTK float" => Some("Float"),
            _ => None,
        };
        let (svg, color, tip) = if summary.has_fix {
            (icons::FIX, theme.success, format!("Fix: {fix}"))
        } else {
            (icons::NO_FIX, theme.muted_foreground, fix.to_owned())
        };
        h_flex()
            .gap_1()
            .child(mark("fix", svg, color, tip))
            .children(rtk.map(|rtk| div().text_color(theme.success).child(rtk)))
    });
    let alert = |id, svg, name: &str, level: Level| {
        level.is_alert().then(|| {
            mark(
                id,
                svg,
                level_color(level, cx),
                format!("{name}: {}", level.label()),
            )
        })
    };
    let reset = summary.reset.as_ref().and_then(|reset| {
        let color = match reset.phase {
            Phase::Restarting | Phase::Acquiring(_) => theme.warning,
            Phase::Failed(_) => theme.danger,
            Phase::FirstFix(_) => return None,
        };
        Some(mark("reset", icons::RESET, color, reset.text()))
    });
    h_flex()
        .id(id)
        .flex_shrink_0()
        .gap_1p5()
        .pl_1()
        .text_xs()
        .children(fix)
        .children(alert("jamming", icons::JAMMING, "Jamming", summary.jamming))
        .children(alert(
            "spoofing",
            icons::SPOOFING,
            "Spoofing",
            summary.spoofing,
        ))
        .children(reset)
        .children(
            summary
                .problem
                .clone()
                .map(|problem| mark("problem", icons::PROBLEM, theme.warning, problem)),
        )
}

#[cfg(test)]
mod tests {
    // Not `use super::*`: it brings in GPUI's `test` macro, which then
    // shadows `#[test]`.
    use super::{fix_label, summarize};
    use gnss_core::msg::{CarrierSolution, FixType, NavPvt};
    use gnss_core::state::security::Level;
    use gnss_link::{LinkState, Snapshot};

    fn pvt(fix_type: FixType, gnss_fix_ok: bool, carrier: CarrierSolution) -> NavPvt {
        NavPvt {
            fix_type,
            gnss_fix_ok,
            carrier,
            ..NavPvt::default()
        }
    }

    #[test]
    fn shows_the_rtk_state_before_the_fix_type_and_no_fix_when_not_ok() {
        assert_eq!(
            fix_label(&pvt(FixType::Fix3D, true, CarrierSolution::None)),
            "3D"
        );
        assert_eq!(
            fix_label(&pvt(FixType::Fix3D, true, CarrierSolution::Float)),
            "RTK float"
        );
        assert_eq!(
            fix_label(&pvt(FixType::Fix3D, true, CarrierSolution::Fixed)),
            "RTK fixed"
        );
        assert_eq!(
            fix_label(&pvt(FixType::Fix3D, false, CarrierSolution::Fixed)),
            "No fix"
        );

        let mut snapshot = Snapshot::default();
        assert_eq!(summarize(&snapshot).fix, None);
        snapshot.link.state = LinkState::Failed("The port is busy.".into());
        assert_eq!(
            summarize(&snapshot).problem.as_deref(),
            Some("The port is busy.")
        );
    }

    #[test]
    fn only_an_indicated_threat_is_a_security_alert() {
        let mut snapshot = Snapshot::default();
        let summary = summarize(&snapshot);
        assert_eq!(
            (summary.jamming, summary.spoofing),
            (Level::NoData, Level::NoData)
        );
        assert!(!summary.has_security_alert());

        for (level, alert) in [
            (Level::Off, false),
            (Level::Unknown, false),
            (Level::Clear, false),
            (Level::Warning, true),
            (Level::Critical, true),
        ] {
            snapshot.state.security.spoofing = level;
            assert_eq!(
                summarize(&snapshot).has_security_alert(),
                alert,
                "{level:?}"
            );
        }
        snapshot.state.security.spoofing = Level::Clear;
        snapshot.state.security.jamming = Level::Warning;
        assert!(summarize(&snapshot).has_security_alert());
    }
}
