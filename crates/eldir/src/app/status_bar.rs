//! The bar at the bottom of the window: the state of the receiver on screen
//! at the left, and the receivers off screen that need attention at the
//! right. The result of an action shows once in a toast (`toasts.rs`).

use gnss_link::LinkState;
use gnss_link::task::TaskState;
use gnss_link::tasks::reset::ResetKind;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, h_flex};
use gpui_kit::*;

use super::overview::{self, Summary};
use super::reset::Phase;
use super::tab::{Mode, OpenReceiver, receiver_orb, receiver_orb_with_tip};
use super::workspace::Workspace;

/// A receiver off screen shows in the status bar when its link has a
/// problem or it sees jamming or spoofing.
fn needs_attention(summary: &Summary) -> bool {
    summary.problem.is_some() || summary.has_security_alert()
}

/// The height of the bar. The toasts sit above it.
pub const HEIGHT: Pixels = px(28.);

pub fn render(
    active: Option<&OpenReceiver>,
    others: &[&OpenReceiver],
    sidebar_open: bool,
    cx: &mut Context<Workspace>,
) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let (bg, border, muted, fg) = (
        theme.status_bar,
        theme.status_bar_border,
        theme.muted_foreground,
        theme.foreground,
    );
    let mono = crate::theme::data_font(cx);
    let toggle = Button::new("toggle-sidebar")
        .ghost()
        .xsmall()
        .icon(if sidebar_open {
            IconName::PanelLeftClose
        } else {
            IconName::PanelLeftOpen
        })
        .tooltip("Show or hide the sidebar")
        .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx)));

    let left = match active {
        None => vec![div().child("No receiver").into_any_element()],
        Some(open) => receiver_state(open, cx),
    };
    let alerts: Vec<AnyElement> = others
        .iter()
        .enumerate()
        .filter_map(|(ix, open)| {
            let color = open.color(cx);
            let receiver = open.receiver().read(cx);
            let summary = overview::summarize(receiver.snapshot());
            needs_attention(&summary).then(|| {
                h_flex()
                    .flex_shrink_0()
                    .gap_1p5()
                    .child(receiver_orb(color, Mode::of(receiver), cx))
                    .child(receiver.label())
                    .child(overview::badges(("status-alert", ix), &summary, cx))
                    .into_any_element()
            })
        })
        .collect();

    h_flex()
        .h(HEIGHT)
        .flex_shrink_0()
        .px_1()
        .gap_3()
        .bg(bg)
        .border_t_1()
        .border_color(border)
        .text_xs()
        .text_color(muted)
        .child(toggle)
        // The state of the receiver takes the space that is left, so the
        // alerts and the clock at the right stay in the window.
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .gap_3()
                .children(left),
        )
        .children(alerts)
        .children(super::agent_actions::status_mark(cx))
        .children(active.and_then(|tab| {
            let pvt = tab.receiver().read(cx).state().pvt.pvt.as_ref()?;
            let (_, _, _, hour, minute, second) = pvt.utc;
            Some(
                div()
                    .flex_shrink_0()
                    .pr_2()
                    .font(mono)
                    .text_color(fg)
                    .child(format!("UTC {hour:02}:{minute:02}:{second:02}")),
            )
        }))
}

/// The name, the link, the fix, the satellites used, the accuracy, and the
/// tasks in work of one receiver.
fn receiver_state(tab: &OpenReceiver, cx: &App) -> Vec<AnyElement> {
    let theme = cx.theme();
    let receiver = tab.receiver().read(cx);
    let link = receiver.link();
    let summary = overview::summarize(receiver.snapshot());
    // With several receivers open, this names the one that the bar is
    // about.
    let mut parts = vec![
        h_flex()
            .flex_shrink_0()
            .gap_1p5()
            .child(receiver_orb_with_tip(
                "status-orb",
                tab.color(cx),
                Mode::of(receiver),
                cx,
            ))
            .child(receiver.label())
            .into_any_element(),
    ];

    // The title bar shows Live or Replay, so an open link needs no words
    // here.
    let link_state = match &link.state {
        LinkState::Connecting => Some((theme.warning, "Connecting".to_owned())),
        LinkState::Open => None,
        LinkState::Reconnecting(why) => Some((theme.warning, format!("Reconnecting: {why}"))),
        LinkState::Ended => Some((theme.muted_foreground, "End of file".to_owned())),
        LinkState::Failed(why) => Some((theme.danger, format!("Failed: {why}"))),
    };
    if let Some((dot, text)) = link_state {
        parts.push(
            h_flex()
                .flex_shrink_0()
                .gap_1p5()
                .child(div().size(px(7.)).rounded_full().bg(dot))
                .child(text)
                .into_any_element(),
        );
    }
    if let Some(module) = receiver.state().device.module() {
        parts.push(
            div()
                .flex_shrink_0()
                .child(module.to_owned())
                .into_any_element(),
        );
    }
    // The fix as an icon, and the link problem, which the parts above
    // already say in words, left out.
    let marks = Summary {
        problem: None,
        ..summary.clone()
    };
    parts.push(overview::badges("status-marks", &marks, cx).into_any_element());
    if let Some(pvt) = &receiver.state().pvt.pvt {
        parts.push(
            div()
                .flex_shrink_0()
                .child(format!("{} SV used", pvt.num_sv))
                .into_any_element(),
        );
        if summary.has_fix {
            parts.push(
                h_flex()
                    .flex_shrink_0()
                    .gap_1()
                    .child("hAcc")
                    .child(
                        div()
                            .font(crate::theme::data_font(cx))
                            .text_color(theme.foreground)
                            .child(format!("{:.3} m", pvt.h_acc_m)),
                    )
                    .into_any_element(),
            );
        }
    }
    // A task that runs, and a restart until its first fix. The toasts
    // show how each one ended.
    for task in &link.tasks {
        if task.state == TaskState::Running && ResetKind::of_task(task.name).is_none() {
            parts.push(short_text(format!("{}…", task.name)));
        }
    }
    if let Some(reset) = &summary.reset
        && matches!(reset.phase, Phase::Restarting | Phase::Acquiring(_))
    {
        parts.push(
            div()
                .flex_shrink_0()
                .text_color(theme.warning)
                .child(reset.text())
                .into_any_element(),
        );
    }
    parts
}

fn short_text(text: String) -> AnyElement {
    div().flex_shrink_0().child(text).into_any_element()
}
