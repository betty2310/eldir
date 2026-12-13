//! `signals`: each satellite and signal of the newest NAV-SIG and NAV-SAT.

use gnss_core::msg::{Gnss, SatInfo};
use serde_json::{Value, json};

use crate::Context;
use crate::context::{bool_arg, int_arg, round, target, text_arg};

const COLUMNS: [&str; 8] = [
    "sv",
    "signal",
    "cno_dbhz",
    "quality",
    "used",
    "elev_deg",
    "azim_deg",
    "residual_m",
];

/// The constellations by the names of the `gnss` argument.
const GNSS: [(&str, Gnss); 7] = [
    ("GPS", Gnss::Gps),
    ("SBAS", Gnss::Sbas),
    ("Galileo", Gnss::Galileo),
    ("BeiDou", Gnss::BeiDou),
    ("QZSS", Gnss::Qzss),
    ("GLONASS", Gnss::Glonass),
    ("NavIC", Gnss::NavIc),
];

pub(crate) fn signals(cx: &Context, args: &Value) -> Result<Value, String> {
    let target = target(cx, args)?;
    let used_only = bool_arg(args, "used_only")?;
    let min_cno = int_arg(args, "min_cno_dbhz", 0, (0, 99))?;
    let gnss = gnss_arg(args)?;
    let state = &target.snapshot.state;
    let satellites = &state.sky.satellites;
    let sky = |gnss: Gnss, sv_id: u8| -> Option<&SatInfo> {
        satellites
            .iter()
            .find(|sat| sat.gnss == gnss && sat.sv_id == sv_id)
    };
    let direction = |sat: Option<&SatInfo>| {
        (
            json!(sat.and_then(|sat| sat.elevation_deg)),
            // The azimuth has no meaning while the elevation is not known.
            json!(sat.and_then(|sat| sat.elevation_deg.map(|_| sat.azimuth_deg))),
        )
    };

    // (constellation, C/N0, used, row)
    let mut all: Vec<(Gnss, u8, bool, Value)> = Vec::new();
    let mut out = target.head();
    if state.signals.received {
        for sig in state.signals.signals.iter() {
            let (elevation, azimuth) = direction(sky(sig.gnss, sig.sv_id));
            let row = json!([
                sig.label(),
                sig.signal_name(),
                sig.cno_dbhz,
                sig.quality.text(),
                sig.used,
                elevation,
                azimuth,
                round(f64::from(sig.pr_residual_m), 1),
            ]);
            all.push((sig.gnss, sig.cno_dbhz, sig.used, row));
        }
    } else if state.sky.received {
        out["note"] = "The receiver sent NAV-SAT but no NAV-SIG, so each row is one satellite, and its signal, quality, and residual are null.".into();
        for sat in satellites.iter() {
            let (elevation, azimuth) = direction(Some(sat));
            let row = json!([
                sat.label(),
                null,
                sat.cno_dbhz,
                null,
                sat.used,
                elevation,
                azimuth,
                null
            ]);
            all.push((sat.gnss, sat.cno_dbhz, sat.used, row));
        }
    } else {
        out["note"] = "The receiver sent no NAV-SIG and no NAV-SAT. These messages are off in the receiver, or it did not start yet. Call `messages` to see what it sends.".into();
    }

    let total = all.len();
    let rows: Vec<Value> = all
        .into_iter()
        .filter(|(sig_gnss, cno, used, _)| {
            (!used_only || *used)
                && u64::from(*cno) >= min_cno
                && gnss.is_none_or(|gnss| gnss == *sig_gnss)
        })
        .map(|(.., row)| row)
        .collect();
    out["columns"] = COLUMNS.as_slice().into();
    out["filtered_out"] = (total - rows.len()).into();
    out["rows"] = rows.into();
    Ok(out)
}

fn gnss_arg(args: &Value) -> Result<Option<Gnss>, String> {
    let Some(text) = text_arg(args, "gnss")? else {
        return Ok(None);
    };
    GNSS.iter()
        .find(|(name, gnss)| {
            name.eq_ignore_ascii_case(text)
                || text.len() == 1 && text.eq_ignore_ascii_case(&gnss.prefix().to_string())
        })
        .map(|(_, gnss)| Some(*gnss))
        .ok_or_else(|| {
            let names: Vec<&str> = GNSS.iter().map(|(name, _)| *name).collect();
            format!(
                "`gnss` must be one of {}. \"{text}\" is not one of them.",
                names.join(", ")
            )
        })
}
