//! Position, velocity, and time. Owner: the PVT slice.
//!
//! Reads NAV-PVT for the fix, velocity, and time, and NAV-HPPOSLLH for the
//! position when it is from the same epoch. The panel draws only text, so
//! one draw costs a few dozen short strings.

use gnss_core::msg::{CarrierSolution, FixType, NavPvt};
use gnss_core::state::pvt::Position;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::*;

use super::redraw_on_snapshot;
use crate::app::receiver::Receiver;
use crate::widgets::layout::{heading, panel_body, placeholder};

pub struct PvtPanel {
    receiver: Entity<Receiver>,
    _redraw: Subscription,
}

impl PvtPanel {
    pub fn new(receiver: Entity<Receiver>, cx: &mut Context<Self>) -> Self {
        Self {
            _redraw: redraw_on_snapshot(&receiver, cx),
            receiver,
        }
    }
}

impl Render for PvtPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshot = self.receiver.read(cx).snapshot().clone();
        let store = &snapshot.state.pvt;
        let (Some(pvt), Some(position)) = (&store.pvt, store.position()) else {
            return panel_body()
                .id("pvt")
                .child(placeholder("No NAV-PVT message yet.", cx));
        };
        panel_body()
            .id("pvt")
            .overflow_y_scroll()
            .child(status(pvt, cx))
            .child(
                h_flex()
                    .flex_wrap()
                    .items_start()
                    .gap_x_8()
                    .gap_y_4()
                    .child(position_section(pvt, &position, cx))
                    .child(accuracy_section(pvt, &position, cx))
                    .child(velocity_section(pvt, cx))
                    .child(time_section(pvt, cx)),
            )
    }
}

/// How much to trust a state, which picks its color from the theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Level {
    Good,
    Degraded,
    Bad,
    Neutral,
}

impl Level {
    fn color(self, cx: &App) -> Hsla {
        let theme = cx.theme();
        match self {
            Self::Good => theme.success,
            Self::Degraded => theme.warning,
            Self::Bad => theme.danger,
            Self::Neutral => theme.muted_foreground,
        }
    }
}

/// The fix in one word, and how good it is. A fix that the receiver does
/// not trust (`gnssFixOK` is 0) is no fix, as in the bar above the tabs.
fn fix_state(pvt: &NavPvt) -> (&'static str, Level) {
    if !pvt.gnss_fix_ok {
        return ("No fix", Level::Bad);
    }
    match pvt.fix_type {
        FixType::NoFix => ("No fix", Level::Bad),
        FixType::Fix3D | FixType::GnssDeadReckoning => (pvt.fix_type.label(), Level::Good),
        FixType::Fix2D | FixType::DeadReckoning | FixType::TimeOnly => {
            (pvt.fix_type.label(), Level::Degraded)
        }
    }
}

fn rtk_level(carrier: CarrierSolution) -> Level {
    match carrier {
        CarrierSolution::Fixed => Level::Good,
        CarrierSolution::Float => Level::Degraded,
        CarrierSolution::None => Level::Neutral,
    }
}

/// The line at the top: fix, RTK state, satellites, and corrections.
fn status(pvt: &NavPvt, cx: &App) -> Div {
    let (fix, fix_level) = fix_state(pvt);
    let muted = cx.theme().muted_foreground;
    let mut details = format!("{} SV   pDOP {:.2}", pvt.num_sv, pvt.pdop);
    if pvt.diff_soln {
        details.push_str("   differential");
    }
    if let Some(age) = pvt.correction_age.label() {
        details.push_str("   correction age ");
        details.push_str(age);
    }
    h_flex()
        .items_baseline()
        .gap_4()
        .child(
            div()
                .text_2xl()
                .font_weight(FontWeight::BOLD)
                .text_color(fix_level.color(cx))
                .child(fix),
        )
        .child(
            div()
                .text_lg()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rtk_level(pvt.carrier).color(cx))
                .child(pvt.carrier.label()),
        )
        .child(div().text_sm().text_color(muted).child(details))
}

/// A group of rows below a heading. The fixed width lines the groups up in
/// columns when the panel is wide and stacks them when it is narrow.
fn section(title: &'static str, rows: Vec<Div>, cx: &App) -> Div {
    v_flex()
        .w(px(330.))
        .gap_1()
        .child(heading(title, cx))
        .children(rows)
}

/// A name and a value. Values use the fixed-width font, so the digits do
/// not move when they change 20 times per second.
fn row(name: &'static str, value: impl Into<SharedString>, cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .text_sm()
        .child(
            div()
                .w(px(120.))
                .flex_shrink_0()
                .text_color(theme.muted_foreground)
                .child(name),
        )
        .child(div().font(crate::theme::data_font(cx)).child(value.into()))
}

fn note(text: &'static str, level: Level, cx: &App) -> Div {
    div().text_xs().text_color(level.color(cx)).child(text)
}

fn position_section(pvt: &NavPvt, position: &Position, cx: &App) -> Div {
    // 1e-9 deg is about 0.1 mm, the resolution of NAV-HPPOSLLH.
    let (title, decimals) = if position.high_precision {
        ("Position (NAV-HPPOSLLH)", 9)
    } else {
        ("Position (NAV-PVT)", 7)
    };
    let height_decimals = decimals - 5;
    let mut rows = vec![
        row(
            "Latitude",
            format!("{:>14.decimals$}°", position.lat_deg),
            cx,
        ),
        row("", dms(position.lat_deg, 'N', 'S'), cx),
        row(
            "Longitude",
            format!("{:>14.decimals$}°", position.lon_deg),
            cx,
        ),
        row("", dms(position.lon_deg, 'E', 'W'), cx),
        row(
            "Height (ellipsoid)",
            format!("{:>11.height_decimals$} m", position.height_m),
            cx,
        ),
        row(
            "Height (MSL)",
            format!("{:>11.height_decimals$} m", position.height_msl_m),
            cx,
        ),
    ];
    if position.invalid || !pvt.gnss_fix_ok {
        rows.push(note(
            "The receiver marks this position as not valid.",
            Level::Bad,
            cx,
        ));
    }
    if !position.high_precision {
        rows.push(note(
            "Turn on NAV-HPPOSLLH for 0.1 mm resolution.",
            Level::Neutral,
            cx,
        ));
    }
    section(title, rows, cx)
}

fn accuracy_section(pvt: &NavPvt, position: &Position, cx: &App) -> Div {
    let digits = if position.high_precision { 4 } else { 3 };
    section(
        "Accuracy",
        vec![
            row(
                "Horizontal",
                format!("{:>10.digits$} m", position.h_acc_m),
                cx,
            ),
            row(
                "Vertical",
                format!("{:>10.digits$} m", position.v_acc_m),
                cx,
            ),
            row("Speed", format!("{:>10.3} m/s", pvt.speed_acc_mps), cx),
            row("Heading", format!("{:>10.2}°", pvt.heading_acc_deg), cx),
            row("Time", format!("{:>10} ns", pvt.t_acc_ns), cx),
            row("pDOP", format!("{:>10.2}", pvt.pdop), cx),
        ],
        cx,
    )
}

fn velocity_section(pvt: &NavPvt, cx: &App) -> Div {
    let mut rows = vec![
        row("North", format!("{:>9.3} m/s", pvt.vel_n_mps), cx),
        row("East", format!("{:>9.3} m/s", pvt.vel_e_mps), cx),
        row("Down", format!("{:>9.3} m/s", pvt.vel_d_mps), cx),
        row(
            "Ground speed",
            format!(
                "{:>9.3} m/s  {:.1} km/h",
                pvt.ground_speed_mps,
                pvt.ground_speed_mps * 3.6
            ),
            cx,
        ),
        row(
            "Motion heading",
            format!("{:>9.2}°", pvt.head_motion_deg),
            cx,
        ),
    ];
    if pvt.head_vehicle_valid {
        rows.push(row(
            "Vehicle heading",
            format!("{:>9.2}°", pvt.head_vehicle_deg),
            cx,
        ));
    }
    section("Velocity", rows, cx)
}

fn time_section(pvt: &NavPvt, cx: &App) -> Div {
    let flag = |value: bool| if value { "yes" } else { "no" };
    let confirmed = if pvt.confirmed_available {
        format!(
            "date {}, time {}",
            flag(pvt.confirmed_date),
            flag(pvt.confirmed_time)
        )
    } else {
        "not available".to_owned()
    };
    let mut rows = vec![
        row("UTC", pvt.utc_text(), cx),
        row(
            "Valid",
            format!(
                "date {}, time {}",
                flag(pvt.valid_date),
                flag(pvt.valid_time)
            ),
            cx,
        ),
        row("Fully resolved", flag(pvt.fully_resolved), cx),
        row("Confirmed", confirmed, cx),
        row(
            "iTOW",
            format!("{:.3} s", f64::from(pvt.itow_ms) / 1000.0),
            cx,
        ),
    ];
    if !(pvt.valid_date && pvt.valid_time) {
        rows.push(note(
            "The receiver does not know the UTC date and time yet.",
            Level::Degraded,
            cx,
        ));
    }
    section("Time (receiver)", rows, cx)
}

/// Degrees as degrees, minutes, and seconds, such as `21° 00' 16.20887" N`.
/// The seconds have 5 decimals, about 0.3 mm.
fn dms(deg: f64, positive: char, negative: char) -> String {
    const UNITS_PER_SECOND: u64 = 100_000;
    let hemisphere = if deg < 0.0 { negative } else { positive };
    // Round once in whole units, so 59.999999" shows as the next minute.
    let units = (deg.abs() * 3600.0 * UNITS_PER_SECOND as f64).round() as u64;
    let seconds = units % (60 * UNITS_PER_SECOND);
    let minutes = units / (60 * UNITS_PER_SECOND) % 60;
    let degrees = units / (3600 * UNITS_PER_SECOND);
    format!(
        "{degrees:>3}° {minutes:02}' {:02}.{:05}\" {hemisphere}",
        seconds / UNITS_PER_SECOND,
        seconds % UNITS_PER_SECOND
    )
}

#[cfg(test)]
mod tests {
    // Not `use super::*`: it brings in GPUI's `test` macro, which then
    // shadows `#[test]`.
    use super::{Level, dms, fix_state};
    use gnss_core::msg::{FixType, NavPvt};

    #[test]
    fn formats_degrees_minutes_and_seconds() {
        assert_eq!(dms(21.004_502_407, 'N', 'S'), " 21° 00' 16.20867\" N");
        assert_eq!(dms(-105.846_466_863, 'E', 'W'), "105° 50' 47.28071\" W");
        // 0.9999999999 deg rounds up to the next degree, not to 60".
        assert_eq!(dms(0.999_999_999_9, 'N', 'S'), "  1° 00' 00.00000\" N");
    }

    #[test]
    fn a_fix_the_receiver_does_not_trust_is_no_fix() {
        let pvt = |fix_type, gnss_fix_ok| NavPvt {
            fix_type,
            gnss_fix_ok,
            ..NavPvt::default()
        };
        assert_eq!(fix_state(&pvt(FixType::Fix3D, true)), ("3D", Level::Good));
        assert_eq!(
            fix_state(&pvt(FixType::Fix3D, false)),
            ("No fix", Level::Bad)
        );
        assert_eq!(
            fix_state(&pvt(FixType::Fix2D, true)),
            ("2D", Level::Degraded)
        );
    }
}
