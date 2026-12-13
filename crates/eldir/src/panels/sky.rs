//! The sky plot and the satellite list, from the newest NAV-SAT. Owner: the
//! sky and signals slice.
//!
//! The shared `widgets::sky_plot` draws the plot and its legend.

use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::redraw_on_snapshot;
use crate::app::receiver::Receiver;
use crate::widgets::layout::{heading, panel_body, placeholder};
use crate::widgets::sky_plot::{SkySat, sky_legend, sky_plot};

pub struct SkyPanel {
    receiver: Entity<Receiver>,
    _redraw: Subscription,
}

impl SkyPanel {
    pub fn new(receiver: Entity<Receiver>, cx: &mut Context<Self>) -> Self {
        Self {
            _redraw: redraw_on_snapshot(&receiver, cx),
            receiver,
        }
    }
}

impl Render for SkyPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = self.receiver.read(cx).snapshot().clone();
        let satellites = snapshot.state.sky.satellites.clone();
        if !snapshot.state.sky.received {
            return panel_body().child(placeholder("No NAV-SAT message yet.", cx));
        }
        if satellites.is_empty() {
            return panel_body().child(placeholder(
                "The receiver reports no satellites: the newest NAV-SAT has 0 entries.",
                cx,
            ));
        }
        let muted = cx.theme().muted_foreground;
        // A satellite with no elevation yet has no place on the plot.
        let on_plot: Vec<SkySat> = satellites
            .iter()
            .filter_map(|sat| {
                Some(SkySat {
                    label: sat.label().into(),
                    gnss: sat.gnss,
                    azimuth_deg: sat.azimuth_deg.into(),
                    elevation_deg: sat.elevation_deg?.into(),
                    used: sat.used,
                })
            })
            .collect();
        let placed = on_plot.len();
        let legend = sky_legend(&on_plot, cx);
        let used = satellites.iter().filter(|sat| sat.used).count();
        let rows: Vec<_> = satellites
            .iter()
            .map(|sat| {
                let elevation = sat
                    .elevation_deg
                    .map_or("?".to_owned(), |el| format!("{el}°"));
                h_flex()
                    .gap_3()
                    .text_sm()
                    .when(!sat.used, |row| row.text_color(muted))
                    .child(div().w(px(48.)).child(sat.label()))
                    .child(div().w(px(64.)).child(format!("{} dB-Hz", sat.cno_dbhz)))
                    .child(div().w(px(48.)).child(elevation))
                    .child(div().w(px(48.)).child(format!("{}°", sat.azimuth_deg)))
                    .child(if sat.used { "used" } else { "" })
            })
            .collect();

        panel_body()
            .flex_row()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(sky_plot(on_plot, cx)),
            )
            .child(
                // In a narrow pane, such as one of four, the plot keeps most
                // of the width and the list gives way.
                v_flex()
                    .id("satellite-list")
                    .w(relative(0.4))
                    .max_w(px(380.))
                    .flex_shrink_0()
                    .overflow_x_hidden()
                    .h_full()
                    .overflow_y_scroll()
                    .gap_1()
                    .child(heading(
                        format!(
                            "{} satellites, {used} used, {placed} on the plot (NAV-SAT)",
                            rows.len()
                        ),
                        cx,
                    ))
                    .child(div().pb_2().child(legend))
                    .child(heading("ID, C/N0, elevation, azimuth", cx))
                    .children(rows),
            )
    }
}
