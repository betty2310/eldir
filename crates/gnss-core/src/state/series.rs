//! Values over time, for the time charts. Owner: the time charts slice.
//!
//! Each chart line is a [`Series`] of samples on the stream clock. A NaN
//! value is a gap, which the chart does not join across: the receiver had
//! no value then, such as a lost signal or a clock with no solution yet.
//!
//! The series read the messages that the other stores read, with their
//! decoded types. The jamming and spoofing levels are not here: the
//! security store keeps each change of level with its time.

use super::FrameCx;
use crate::msg::{Gnss, Message, MonRf, NavClock, NavSig};
use crate::ring::Ring;
use crate::time::StreamTime;

/// One hour at 10 Hz. A series of this length is 576 KB.
pub const SERIES_HISTORY: usize = 36_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub time: StreamTime,
    /// NaN for a gap.
    pub value: f32,
}

pub type Series = Ring<Sample>;

/// The index of the first sample at or after `time`, or the length when
/// all samples are before it. The stream clock does not go back, so the
/// samples are in time order and a chart finds its window without a scan.
pub fn first_at_or_after(series: &Series, time: StreamTime) -> usize {
    series.partition_point(|sample| sample.time < time)
}

/// One signal of NAV-SIG.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SignalKey {
    pub gnss: Gnss,
    pub sv_id: u8,
    pub sig_id: u8,
}

#[derive(Clone, Debug)]
pub struct SignalSeries {
    pub key: SignalKey,
    /// C/N0 in dB-Hz. A gap when the signal is not in the newest NAV-SIG
    /// or has a C/N0 of 0.
    pub cno_dbhz: Series,
}

/// One RF band of MON-RF.
#[derive(Clone, Debug)]
pub struct RfSeries {
    /// 0 is L1. 1 is L2 or L5.
    pub block_id: u8,
    /// AGC as a percentage of the maximum gain.
    pub agc_percent: Series,
    /// The CW jamming indicator `jamInd`: 0 is none, 255 is strong.
    pub jam_ind: Series,
}

#[derive(Clone, Debug)]
pub struct SeriesStore {
    /// Horizontal accuracy from NAV-PVT, in meters.
    pub h_acc_m: Series,
    /// NAV-CLOCK clock bias in nanoseconds.
    pub clock_bias_ns: Series,
    /// NAV-CLOCK clock drift in nanoseconds per second.
    pub clock_drift_ns_per_s: Series,
    /// One series for each signal that NAV-SIG reported, sorted by key.
    pub cno: Vec<SignalSeries>,
    /// The mean C/N0 of the signals used in the solution. Jamming pulls it
    /// down, and a spoofer often pushes it up and makes it flat.
    pub cno_mean_used: Series,
    /// One series for each RF band, sorted by block ID.
    pub rf: Vec<RfSeries>,
}

impl Default for SeriesStore {
    fn default() -> Self {
        Self {
            h_acc_m: Ring::new(SERIES_HISTORY),
            clock_bias_ns: Ring::new(SERIES_HISTORY),
            clock_drift_ns_per_s: Ring::new(SERIES_HISTORY),
            cno: Vec::new(),
            cno_mean_used: Ring::new(SERIES_HISTORY),
            rf: Vec::new(),
        }
    }
}

impl SeriesStore {
    pub fn apply(&mut self, cx: &FrameCx) {
        let time = cx.time;
        match cx.msg {
            Message::NavPvt(pvt) => push(&mut self.h_acc_m, time, pvt.h_acc_m as f32),
            Message::NavClock(clock) => self.apply_clock(time, clock),
            Message::NavSig(sig) => self.apply_signals(time, sig),
            Message::MonRf(rf) => self.apply_rf(time, rf),
            _ => {}
        }
    }

    fn apply_clock(&mut self, time: StreamTime, clock: &NavClock) {
        let (bias, drift) = if clock.is_valid() {
            (clock.bias_ns as f32, clock.drift_ns_per_s as f32)
        } else {
            (f32::NAN, f32::NAN)
        };
        push(&mut self.clock_bias_ns, time, bias);
        push(&mut self.clock_drift_ns_per_s, time, drift);
    }

    fn apply_signals(&mut self, time: StreamTime, sig: &NavSig) {
        let (mut used_sum, mut used_count) = (0.0, 0u32);
        for info in &sig.signals {
            let key = SignalKey {
                gnss: info.gnss,
                sv_id: info.sv_id,
                sig_id: info.sig_id,
            };
            let ix = match self.cno.binary_search_by_key(&key, |s| s.key) {
                Ok(ix) => ix,
                Err(ix) => {
                    let series = SignalSeries {
                        key,
                        cno_dbhz: Ring::new(SERIES_HISTORY),
                    };
                    self.cno.insert(ix, series);
                    ix
                }
            };
            let cno = match info.cno_dbhz {
                0 => f32::NAN,
                cno => f32::from(cno),
            };
            push(&mut self.cno[ix].cno_dbhz, time, cno);
            if info.used && info.cno_dbhz > 0 {
                used_sum += f32::from(info.cno_dbhz);
                used_count += 1;
            }
        }
        // A signal that left ends its line here, once.
        for series in &mut self.cno {
            let last = series.cno_dbhz.last().copied();
            if last.is_some_and(|s| s.time != time && !s.value.is_nan()) {
                push(&mut series.cno_dbhz, time, f32::NAN);
            }
        }
        let mean = match used_count {
            0 => f32::NAN,
            n => used_sum / n as f32,
        };
        push(&mut self.cno_mean_used, time, mean);
    }

    fn apply_rf(&mut self, time: StreamTime, rf: &MonRf) {
        for block in &rf.blocks {
            let ix = match self
                .rf
                .binary_search_by_key(&block.block_id, |s| s.block_id)
            {
                Ok(ix) => ix,
                Err(ix) => {
                    let series = RfSeries {
                        block_id: block.block_id,
                        agc_percent: Ring::new(SERIES_HISTORY),
                        jam_ind: Ring::new(SERIES_HISTORY),
                    };
                    self.rf.insert(ix, series);
                    ix
                }
            };
            let series = &mut self.rf[ix];
            push(&mut series.agc_percent, time, block.agc_percent());
            push(&mut series.jam_ind, time, f32::from(block.cw_suppression));
        }
    }
}

fn push(series: &mut Series, time: StreamTime, value: f32) {
    series.push(Sample { time, value });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{Frame, FrameReader, Protocol};
    use crate::msg;
    use crate::state::ReceiverState;

    fn apply(store: &mut SeriesStore, ms: i64, msg: Message) {
        let frame = Frame {
            protocol: Protocol::Nmea,
            offset: 0,
            bytes: Vec::new().into(),
        };
        store.apply(&FrameCx {
            time: StreamTime(ms),
            frame: &frame,
            msg: &msg,
        });
    }

    /// A NAV-SIG with (gnssId, svId, sigId, C/N0, used) for each signal.
    fn nav_sig(signals: &[(u8, u8, u8, u8, bool)]) -> Message {
        let mut p = vec![0, 0, 0, 0, 0, signals.len() as u8, 0, 0];
        for &(gnss, sv, sig, cno, used) in signals {
            let flags: u16 = if used { 1 << 3 } else { 0 };
            p.extend([gnss, sv, sig, 0, 0, 0, cno, 7, 0, 0]);
            p.extend(flags.to_le_bytes());
            p.extend([0; 4]);
        }
        Message::NavSig(NavSig::decode(&p).unwrap())
    }

    fn values(series: &Series) -> Vec<(i64, Option<f32>)> {
        series
            .iter()
            .map(|s| (s.time.millis(), (!s.value.is_nan()).then_some(s.value)))
            .collect()
    }

    #[test]
    fn a_lost_signal_ends_its_line_once_and_starts_a_new_one_when_back() {
        let mut store = SeriesStore::default();
        // Galileo E5 before GPS G2 in the message: the store sorts by key.
        apply(
            &mut store,
            0,
            nav_sig(&[(2, 5, 0, 30, false), (0, 2, 0, 40, true)]),
        );
        apply(&mut store, 1_000, nav_sig(&[(0, 2, 0, 44, true)]));
        apply(&mut store, 2_000, nav_sig(&[(0, 2, 0, 0, false)]));
        apply(&mut store, 3_000, nav_sig(&[]));
        apply(
            &mut store,
            4_000,
            nav_sig(&[(2, 5, 0, 31, true), (0, 2, 0, 42, true)]),
        );

        let keys: Vec<_> = store
            .cno
            .iter()
            .map(|s| (s.key.gnss, s.key.sv_id))
            .collect();
        assert_eq!(keys, vec![(Gnss::Gps, 2), (Gnss::Galileo, 5)]);
        assert_eq!(
            values(&store.cno[0].cno_dbhz),
            vec![
                (0, Some(40.)),
                (1_000, Some(44.)),
                // C/N0 0 is a gap, and the empty epoch adds no second gap.
                (2_000, None),
                (4_000, Some(42.)),
            ]
        );
        assert_eq!(
            values(&store.cno[1].cno_dbhz),
            vec![(0, Some(30.)), (1_000, None), (4_000, Some(31.))]
        );
        // Only used signals count, and no used signal is a gap.
        assert_eq!(
            values(&store.cno_mean_used),
            vec![
                (0, Some(40.)),
                (1_000, Some(44.)),
                (2_000, None),
                (3_000, None),
                (4_000, Some(36.5)),
            ]
        );
    }

    #[test]
    fn finds_the_first_sample_at_or_after_a_time() {
        let mut series = Ring::new(1_000);
        // 600 samples, so the search crosses chunks: times 0, 10, ... 5990.
        (0..600).for_each(|n| push(&mut series, StreamTime(n * 10), 0.));
        assert_eq!(first_at_or_after(&series, StreamTime(-5)), 0);
        assert_eq!(first_at_or_after(&series, StreamTime(0)), 0);
        assert_eq!(first_at_or_after(&series, StreamTime(1)), 1);
        assert_eq!(first_at_or_after(&series, StreamTime(2_560)), 256);
        assert_eq!(first_at_or_after(&series, StreamTime(5_990)), 599);
        assert_eq!(first_at_or_after(&series, StreamTime(5_991)), 600);
        assert_eq!(first_at_or_after(&Ring::new(10), StreamTime(0)), 0);
    }

    // The three receivers of run1. Expected values come from a separate
    // Python decoder of the same files.
    const RUN1: [&[u8]; 3] = [
        include_bytes!("../../../../testdata/run1/rx1_usbmodem11301.ubx"),
        include_bytes!("../../../../testdata/run1/rx2_usbmodem21301.ubx"),
        include_bytes!("../../../../testdata/run1/rx3_usbmodem21401.ubx"),
    ];

    fn replay(bytes: &[u8]) -> ReceiverState {
        let mut state = ReceiverState::default();
        let mut reader = FrameReader::default();
        let mut epoch = 0;
        reader.push(bytes, |frame| {
            let msg = msg::decode(&frame);
            if matches!(msg, Message::NavPvt(_)) {
                epoch += 1;
            }
            state.apply(&FrameCx {
                time: StreamTime(epoch * 1_000),
                frame: &frame,
                msg: &msg,
            });
        });
        state
    }

    #[test]
    fn reads_the_clock_and_rf_of_run1() {
        let rx1 = replay(RUN1[0]);
        let series = &rx1.series;
        assert_eq!(series.clock_bias_ns.len(), 346);
        // The first 63 NAV-CLOCK have no clock solution: tAcc 0xFFFFFFFF,
        // then 20 ms with a bias and drift of 0. The 64th has the 11 ms
        // clock step of the first fix.
        let bias = |ix| series.clock_bias_ns.get(ix).unwrap().value;
        assert!((0..63).all(|ix| bias(ix).is_nan()));
        assert_eq!(bias(63), -11_421_749.);
        assert_eq!(bias(64), -420_604.);
        assert_eq!(series.clock_bias_ns.last().unwrap().value, -99_431.);
        assert_eq!(series.clock_drift_ns_per_s.last().unwrap().value, 1_139.);

        // rx1 has one MON-RF: L1 AGC 702 of 8191 and jamInd 9, L2 AGC 1053
        // and jamInd 5.
        let rf: Vec<_> = series
            .rf
            .iter()
            .map(|band| {
                let agc = band.agc_percent.last().unwrap().value;
                let jam = band.jam_ind.last().unwrap().value;
                (band.block_id, (agc * 100.).round() / 100., jam)
            })
            .collect();
        assert_eq!(rf, vec![(0, 8.57, 9.), (1, 12.86, 5.)]);

        // rx2 and rx3 send no MON-RF.
        let rx3 = replay(RUN1[2]);
        assert!(rx3.series.rf.is_empty());
        assert_eq!(rx3.series.clock_bias_ns.last().unwrap().value, -574_078.);
    }

    #[test]
    fn keeps_a_c_n0_line_for_each_signal_of_the_newest_nav_sig() {
        for bytes in RUN1 {
            let state = replay(bytes);
            let series = &state.series;
            // Each signal of the last NAV-SIG ends its line at its C/N0.
            for info in state.signals.signals.iter() {
                let key = SignalKey {
                    gnss: info.gnss,
                    sv_id: info.sv_id,
                    sig_id: info.sig_id,
                };
                let line = series.cno.iter().find(|s| s.key == key).unwrap();
                let last = line.cno_dbhz.last().unwrap().value;
                match info.cno_dbhz {
                    0 => assert!(last.is_nan()),
                    cno => assert_eq!(last, f32::from(cno)),
                }
            }
            assert!(series.cno.windows(2).all(|pair| pair[0].key < pair[1].key));
            assert_eq!(
                series.cno_mean_used.len(),
                state.messages.get("NAV-SIG").unwrap().count as usize
            );
        }
    }
}
