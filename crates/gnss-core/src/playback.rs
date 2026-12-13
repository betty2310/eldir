//! Where the epochs of a recorded `.ubx` file start, and the events in it,
//! for replay.

use std::ops::Range;

use crate::frame::{Frame, FrameReader, FramerStats};
use crate::msg;
use crate::state::events::{Event, EventDetector, EventKind};
use crate::state::{FrameCx, ReceiverState};
use crate::time::StreamTime;
use crate::time_index::TimeIndex;
use crate::ubx::MessageKey;

/// A longer step between two NAV-PVT is a jump of the receiver's time, not
/// the time between two epochs.
const MAX_EPOCH_STEP_MS: i64 = 10_000;
/// A file with no navigation message is split into blocks of at least this
/// many bytes, each starting at a frame.
const BLOCK_LEN: u64 = 1024;
/// The pace of such blocks when the file has no side file either: about
/// 20 KB/s, the output of a USB receiver with all messages on.
const BLOCK_STEP_MS: i64 = 50;

/// The NAV messages whose payload starts with `iTOW`. Others, such as
/// NAV-HPPOSLLH, NAV-ODO, and NAV-RELPOSNED, start with a version byte.
const ITOW_FIRST: [u8; 22] = [
    0x01, 0x02, 0x03, 0x04, 0x05, 0x07, 0x11, 0x12, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27,
    0x32, 0x34, 0x35, 0x36, 0x43, 0x61,
];

/// The start of one navigation epoch in a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Epoch {
    pub offset: u64,
    pub time: StreamTime,
}

/// The epochs of one recording.
///
/// An epoch starts at each NAV-PVT and holds the bytes after it until the
/// next NAV-PVT. Bytes before the first NAV-PVT, such as the configuration
/// dump at the start of a file, form their own first epoch.
///
/// A file with no NAV-PVT, such as one with only NAV-SAT on, gets an epoch
/// at each new `iTOW` of any NAV message. A file with no NAV message at all
/// gets blocks of about 1 KB. Either way it plays at its own pace, not all
/// at once.
///
/// The index holds 16 bytes for each epoch, not the frames, so a file of
/// many hours stays small in memory.
#[derive(Clone, Debug, Default)]
pub struct ReplayIndex {
    epochs: Vec<Epoch>,
    /// Fix changes and jamming and spoofing alerts of the whole file, at
    /// the times the replay gives their frames.
    markers: Vec<Event>,
    /// The file length in bytes.
    pub len: u64,
    pub ubx_frames: u64,
    pub stats: FramerStats,
}

impl ReplayIndex {
    /// Indexes a recording that is in memory. See [`IndexBuilder`] for a
    /// file that is read in chunks.
    pub fn scan(bytes: &[u8], times: Option<&TimeIndex>) -> Self {
        let mut builder = IndexBuilder::new(times.cloned());
        builder.push(bytes);
        builder.finish()
    }

    pub fn epochs(&self) -> &[Epoch] {
        &self.epochs
    }

    pub fn markers(&self) -> &[Event] {
        &self.markers
    }

    /// The bytes of epoch `ix` in the file.
    pub fn byte_range(&self, ix: usize) -> Range<u64> {
        let end = self.epochs.get(ix + 1).map_or(self.len, |next| next.offset);
        self.epochs[ix].offset..end
    }

    pub fn start(&self) -> StreamTime {
        self.epochs
            .first()
            .map_or(StreamTime::ZERO, |epoch| epoch.time)
    }

    pub fn end(&self) -> StreamTime {
        self.epochs
            .last()
            .map_or(StreamTime::ZERO, |epoch| epoch.time)
    }

    /// The first epoch at or after `time`; the epoch count when all epochs
    /// are before it.
    pub fn epoch_at(&self, time: StreamTime) -> usize {
        self.epochs.partition_point(|epoch| epoch.time < time)
    }
}

/// The state of a replay at the start of an epoch. A seek back continues
/// from the nearest checkpoint before its target instead of from the start
/// of the file.
#[derive(Clone, Debug)]
pub struct Checkpoint {
    /// The epoch to read next.
    pub epoch: usize,
    /// Where that epoch starts in the file. The framer starts there.
    pub offset: u64,
    /// The time of the last bytes before the checkpoint.
    pub time: StreamTime,
    pub state: ReceiverState,
    pub framer: FramerStats,
}

/// Epoch starts with a time from the receiver's `iTOW`, in milliseconds
/// since the first one.
#[derive(Debug, Default)]
struct Track {
    epochs: Vec<Epoch>,
    last_itow: Option<u32>,
    /// The newest step between two epochs that was not a time jump.
    usual_step_ms: i64,
    elapsed_ms: i64,
}

impl Track {
    fn note(&mut self, offset: u64, itow: u32) {
        if let Some(last) = self.last_itow {
            let step = i64::from(itow) - i64::from(last);
            // The receiver's time jumps when it first gets the time from
            // the satellites, at the end of a GPS week, and under a
            // spoofing attack. The stream clock must not jump with it, so
            // such an epoch counts as a usual one.
            if (0..=MAX_EPOCH_STEP_MS).contains(&step) {
                self.usual_step_ms = step;
            }
            self.elapsed_ms += self.usual_step_ms;
        }
        self.last_itow = Some(itow);
        self.epochs.push(Epoch {
            offset,
            time: StreamTime(self.elapsed_ms),
        });
    }
}

/// Builds a [`ReplayIndex`] from a file read in chunks.
#[derive(Debug, Default)]
pub struct IndexBuilder {
    reader: FrameReader,
    /// One epoch for each NAV-PVT.
    pvt: Track,
    /// One epoch for each new `iTOW` of any NAV message, for a file with
    /// no NAV-PVT.
    nav: Track,
    /// Frame starts at least [`BLOCK_LEN`] apart, for a file with no NAV
    /// message.
    blocks: Vec<u64>,
    detector: EventDetector,
    /// Events with the offset of their frame. Their time is known when the
    /// epochs are.
    events: Vec<(u64, EventKind)>,
    /// Restarts and first fixes from the session timeline, at their file
    /// offsets.
    logged: Vec<(u64, EventKind)>,
    /// The recording's side file, when it has one.
    times: Option<TimeIndex>,
    ubx_frames: u64,
    len: u64,
}

impl IndexBuilder {
    /// `times` is the recording's side file, when it has one. Without it,
    /// the epoch times start at 0 and follow the receiver's `iTOW`.
    pub fn new(times: Option<TimeIndex>) -> Self {
        Self {
            times,
            ..Self::default()
        }
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.len += bytes.len() as u64;
        let mut reader = std::mem::take(&mut self.reader);
        reader.push(bytes, |frame| self.on_frame(&frame));
        self.reader = reader;
    }

    fn on_frame(&mut self, frame: &Frame) {
        if self
            .blocks
            .last()
            .is_none_or(|&last| frame.offset >= last + BLOCK_LEN)
        {
            self.blocks.push(frame.offset);
        }
        let Some(key) = frame.ubx_key() else {
            return;
        };
        self.ubx_frames += 1;
        let itow = frame
            .payload()
            .first_chunk()
            .map(|bytes| u32::from_le_bytes(*bytes));
        if let (0x01, Some(itow)) = (key.class, itow) {
            if key == MessageKey::NAV_PVT {
                self.pvt.note(frame.offset, itow);
            }
            if ITOW_FIRST.contains(&key.id) && self.nav.last_itow != Some(itow) {
                self.nav.note(frame.offset, itow);
            }
        }
        // Decode only the few messages that make events, so the scan stays
        // as fast as the framer.
        if matches!(
            key,
            MessageKey::NAV_PVT
                | MessageKey::NAV_STATUS
                | MessageKey::SEC_SIG
                | MessageKey::SEC_SIGLOG
                | MessageKey::MON_RF
        ) {
            let msg = msg::decode(frame);
            // The time the frame arrived, so that the detector can tell a
            // restart from the time since the receiver started.
            let time = self.times.as_ref().and_then(|t| t.time_at(frame.offset));
            let cx = FrameCx {
                time: time.unwrap_or(StreamTime::ZERO),
                frame,
                msg: &msg,
            };
            let events = &mut self.events;
            self.detector
                .apply(&cx, |kind| events.push((frame.offset, kind)));
        }
    }

    /// Adds the restarts and first fixes that the session timeline of the
    /// recording names, as [`EventKind::Restart`] with its start type and
    /// [`EventKind::FirstFix`], each at its file offset. They replace the
    /// restarts that NAV-STATUS shows after them. A restart that no logged
    /// reset explains, such as after a power cut, stays.
    pub fn add_logged(&mut self, events: impl IntoIterator<Item = (u64, EventKind)>) {
        self.logged.extend(events);
    }

    fn merge_logged(&mut self) {
        if self.logged.is_empty() {
            return;
        }
        let resets: Vec<u64> = self
            .logged
            .iter()
            .filter(|(_, kind)| matches!(kind, EventKind::Restart(_)))
            .map(|&(offset, _)| offset)
            .collect();
        let mut previous: Option<u64> = None;
        let mut drop_fix = false;
        self.events.retain(|&(offset, kind)| match kind {
            EventKind::Restart(_) => {
                let explained = resets
                    .iter()
                    .any(|&reset| reset <= offset && previous.is_none_or(|p| reset > p));
                previous = Some(offset);
                drop_fix = explained;
                !explained
            }
            EventKind::FirstFix(_) => !std::mem::take(&mut drop_fix),
            _ => true,
        });
        self.events.append(&mut self.logged);
        self.events.sort_by_key(|&(offset, _)| offset);
    }

    pub fn finish(mut self) -> ReplayIndex {
        let mut reader = std::mem::take(&mut self.reader);
        reader.finish(|frame| self.on_frame(&frame));
        self.reader = reader;
        self.merge_logged();
        let mut epochs = if !self.pvt.epochs.is_empty() {
            self.pvt.epochs
        } else if !self.nav.epochs.is_empty() {
            self.nav.epochs
        } else {
            (0..)
                .zip(&self.blocks)
                .map(|(ix, &offset)| Epoch {
                    offset,
                    time: StreamTime(ix * BLOCK_STEP_MS),
                })
                .collect()
        };
        if self.len > 0 && epochs.first().is_none_or(|first| first.offset > 0) {
            let time = epochs.first().map_or(StreamTime::ZERO, |first| first.time);
            epochs.insert(0, Epoch { offset: 0, time });
        }
        if let Some(times) = &self.times {
            // The computer's clock can step back during a recording, such
            // as after a time sync. The replay and the charts need a clock
            // that never goes back, so such epochs keep the latest time.
            let mut latest = StreamTime(i64::MIN);
            for epoch in &mut epochs {
                latest = latest.max(times.time_at(epoch.offset).unwrap_or(epoch.time));
                epoch.time = latest;
            }
        }
        // The replay gives each frame the time of the epoch that holds it.
        let markers = self
            .events
            .iter()
            .map(|&(offset, kind)| {
                let after = epochs.partition_point(|epoch| epoch.offset <= offset);
                Event {
                    time: epochs[after.saturating_sub(1)].time,
                    kind,
                }
            })
            .collect();
        ReplayIndex {
            epochs,
            markers,
            len: self.len,
            ubx_frames: self.ubx_frames,
            stats: self.reader.stats,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::msg::{self, FixType, Gnss};
    use crate::state::events::StartType;
    use crate::state::{FrameCx, ReceiverState};
    use crate::time_index::{IndexEntry, MAGIC};

    // rx2 of run1 in betty2310/aoa-direction: 5 minutes of ZED-F9P output at
    // 1 Hz, GPS L1 from an SDR in a shielded box. Expected values come from a
    // separate Python decoder, not from this crate.
    const RX2: &[u8] = include_bytes!("../../../testdata/run1/rx2_usbmodem21301.ubx");

    fn state_after(index: &ReplayIndex, epochs: usize) -> ReceiverState {
        let mut state = ReceiverState::default();
        let mut reader = FrameReader::default();
        for (ix, epoch) in index.epochs().iter().enumerate().take(epochs) {
            let range = index.byte_range(ix);
            reader.push(&RX2[range.start as usize..range.end as usize], |frame| {
                let msg = msg::decode(&frame);
                state.apply(&FrameCx {
                    time: epoch.time,
                    frame: &frame,
                    msg: &msg,
                });
            });
        }
        state
    }

    #[test]
    fn splits_recording_into_one_epoch_per_nav_pvt() {
        let index = ReplayIndex::scan(RX2, None);
        assert_eq!(index.ubx_frames, 2438);
        // 346 NAV-PVT epochs plus the bytes before the first NAV-PVT.
        assert_eq!(index.epochs().len(), 347);
        assert_eq!(index.len, RX2.len() as u64);
        assert_eq!(index.byte_range(346).end, RX2.len() as u64);

        // 346 epochs at 1 Hz, so 345 s from the first to the last.
        assert_eq!(
            (index.start(), index.end()),
            (StreamTime(0), StreamTime(345_000))
        );
        assert_eq!(index.epoch_at(StreamTime(0)), 0);
        assert_eq!(index.epoch_at(StreamTime(1)), 2);
        assert_eq!(index.epoch_at(StreamTime(999_999)), 347);
    }

    /// The frames of rx2 that `keep` accepts, without the bytes between.
    fn frames_of_rx2(keep: impl Fn(&Frame) -> bool) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut reader = FrameReader::default();
        reader.push(RX2, |frame| {
            if keep(&frame) {
                bytes.extend_from_slice(&frame.bytes);
            }
        });
        bytes
    }

    #[test]
    fn a_file_with_no_nav_pvt_gets_an_epoch_for_each_itow_of_its_other_nav_messages() {
        // NAV-HPPOSLLH starts with a version byte, not iTOW. One after each
        // NAV-SAT must not make epochs of its own.
        let mut no_pvt = Vec::new();
        let mut reader = FrameReader::default();
        reader.push(RX2, |frame| {
            if frame.ubx_key() != Some(MessageKey::NAV_PVT) {
                no_pvt.extend_from_slice(&frame.bytes);
            }
            if frame.ubx_key() == Some(MessageKey::new(0x01, 0x35)) {
                let mut payload = vec![0u8; 36];
                payload[..4].copy_from_slice(&[0, 0, 0, 1]); // version, reserved
                payload[4..8].copy_from_slice(&frame.payload()[..4]); // iTOW
                no_pvt.extend(crate::ubx::encode(MessageKey::new(0x01, 0x14), &payload));
            }
        });
        let index = ReplayIndex::scan(&no_pvt, None);
        // The Python decoder finds 346 iTOW values in NAV-SAT, NAV-SIG,
        // NAV-CLOCK, and NAV-TIMEGPS, one each second, as in NAV-PVT. The
        // frames before the first of them are their own epoch, as before.
        assert_eq!(index.epochs().len(), 347);
        assert_eq!(index.epochs()[0].time, index.epochs()[1].time);
        assert_eq!(
            (index.start(), index.end()),
            (StreamTime(0), StreamTime(345_000))
        );
    }

    #[test]
    fn a_file_with_no_nav_message_plays_in_blocks_at_the_usb_rate_or_the_side_file_pace() {
        let no_nav = frames_of_rx2(|frame| frame.ubx_key().is_none_or(|key| key.class != 0x01));
        let index = ReplayIndex::scan(&no_nav, None);
        let epochs = index.epochs();
        assert!(epochs.len() > 50, "{} epochs", epochs.len());
        // Each block holds at least 1 KB and starts 50 ms after the one
        // before it.
        assert!(
            epochs
                .windows(2)
                .all(|pair| pair[1].offset - pair[0].offset >= 1024)
        );
        assert!(
            epochs
                .windows(2)
                .all(|pair| pair[1].time.millis() - pair[0].time.millis() == 50)
        );
        assert!(index.byte_range(0).end - index.byte_range(0).start < 1024 + 8 * 1024);

        // With a side file, the blocks take its times.
        let start = 1_796_000_000_000i64;
        let mut side = MAGIC.to_vec();
        for (offset, time) in [(0u64, start), (50_000, start + 30_000)] {
            side.extend_from_slice(
                &IndexEntry {
                    time: StreamTime(time),
                    offset,
                }
                .encode(),
            );
        }
        let times = TimeIndex::decode(&side).unwrap();
        let index = ReplayIndex::scan(&no_nav, Some(&times));
        assert_eq!(index.start(), StreamTime(start));
        assert_eq!(index.end(), StreamTime(start + 30_000));
    }

    #[test]
    fn marks_each_fix_change_of_the_whole_file_at_the_time_of_its_epoch() {
        let index = ReplayIndex::scan(RX2, None);
        // The fix changes the Python decoder finds in rx2, by NAV-PVT iTOW.
        // The receiver's time does not jump between them, so the stream
        // times step as the iTOW does.
        let changes: [(u32, bool); 18] = [
            (86442011, true),
            (86479000, false),
            (86483000, true),
            (86489000, false),
            (86501000, true),
            (86535000, false),
            (86537000, true),
            (86543000, false),
            (86544000, true),
            (86546000, false),
            (86547000, true),
            (86549000, false),
            (86550000, true),
            (86557000, false),
            (86558000, true),
            (86575000, false),
            (86576000, true),
            (86721000, false),
        ];
        let markers = index.markers();
        assert_eq!(markers.len(), changes.len());
        for (marker, (_, gained)) in markers.iter().zip(changes) {
            let kind = if gained {
                EventKind::FixGained
            } else {
                EventKind::FixLost
            };
            assert_eq!(marker.kind, kind);
        }
        let first = (markers[0].time.millis(), changes[0].0);
        for (marker, (itow, _)) in markers.iter().zip(changes) {
            assert_eq!(
                marker.time.millis() - first.0,
                i64::from(itow - first.1),
                "{marker:?}"
            );
        }
        // The last change is 3 epochs before the end of the file.
        assert_eq!(markers[17].time, StreamTime(342_000));
    }

    #[test]
    fn takes_epoch_times_from_the_side_file() {
        let chunk_times = [(0u64, 1_796_000_000_000i64), (100_000, 1_796_000_100_000)];
        let mut file = MAGIC.to_vec();
        for (offset, time) in chunk_times {
            file.extend_from_slice(
                &IndexEntry {
                    time: StreamTime(time),
                    offset,
                }
                .encode(),
            );
        }
        let times = TimeIndex::decode(&file).unwrap();

        let index = ReplayIndex::scan(RX2, Some(&times));
        assert_eq!(index.start(), StreamTime(1_796_000_000_000));
        assert_eq!(index.end(), StreamTime(1_796_000_100_000));
        let first_late = index
            .epochs()
            .iter()
            .find(|epoch| epoch.offset >= 100_000)
            .unwrap();
        assert_eq!(first_late.time, StreamTime(1_796_000_100_000));
    }

    /// NAV-STATUS with a time to first fix and the time since the start.
    fn nav_status(ttff_ms: u32, msss_ms: u32) -> Vec<u8> {
        let mut p = [0u8; 16];
        p[8..12].copy_from_slice(&ttff_ms.to_le_bytes());
        p[12..16].copy_from_slice(&msss_ms.to_le_bytes());
        crate::ubx::encode(MessageKey::NAV_STATUS, &p)
    }

    #[test]
    fn the_session_timeline_names_the_restarts_it_sent_and_others_stay_unnamed() {
        // A receiver that runs, gets a logged cold start, and later restarts
        // by itself, such as after a power cut.
        let frames = [
            nav_status(28_000, 3_600_000),
            nav_status(0, 4_000), // restart after the logged reset
            nav_status(17_312, 18_000),
            nav_status(17_312, 60_000),
            nav_status(0, 2_000), // restart with no logged reset
            nav_status(24_000, 25_000),
        ];
        let mut file = Vec::new();
        let mut starts = Vec::new();
        for frame in &frames {
            starts.push(file.len() as u64);
            file.extend_from_slice(frame);
        }
        let kinds = |index: &ReplayIndex| -> Vec<EventKind> {
            index.markers().iter().map(|marker| marker.kind).collect()
        };

        // An old recording: restarts from NAV-STATUS only.
        let old = ReplayIndex::scan(&file, None);
        assert_eq!(
            kinds(&old),
            [
                EventKind::Restart(None),
                EventKind::FirstFix(17_312),
                EventKind::Restart(None),
                EventKind::FirstFix(24_000),
            ]
        );

        // The log: the reset went out after the first frame, and its first
        // fix line is at the end of the third frame.
        let mut builder = IndexBuilder::new(None);
        builder.push(&file);
        builder.add_logged([
            (starts[1], EventKind::Restart(Some(StartType::Cold))),
            (starts[3], EventKind::FirstFix(17_312)),
        ]);
        let logged = builder.finish();
        assert_eq!(
            kinds(&logged),
            [
                EventKind::Restart(Some(StartType::Cold)),
                EventKind::FirstFix(17_312),
                EventKind::Restart(None),
                EventKind::FirstFix(24_000),
            ]
        );
    }

    #[test]
    fn epoch_times_never_go_back_when_the_recording_clock_did() {
        // The computer's clock stepped back 5 s after 100 000 bytes. It was
        // past the old time again after 200 000 bytes.
        let start = 1_796_000_000_000i64;
        let chunk_times = [
            (0u64, start),
            (50_000, start + 60_000),
            (100_000, start + 55_000),
            (200_000, start + 62_000),
        ];
        let mut file = MAGIC.to_vec();
        for (offset, time) in chunk_times {
            file.extend_from_slice(
                &IndexEntry {
                    time: StreamTime(time),
                    offset,
                }
                .encode(),
            );
        }
        let times = TimeIndex::decode(&file).unwrap();

        let index = ReplayIndex::scan(RX2, Some(&times));
        let time_at = |offset: u64| {
            let epoch = index.epochs().iter().find(|epoch| epoch.offset >= offset);
            epoch.unwrap().time.millis() - start
        };
        assert_eq!(time_at(50_000), 60_000);
        assert_eq!(time_at(100_000), 60_000, "the step back is held");
        assert_eq!(time_at(200_000), 62_000);
        assert_eq!(index.end(), StreamTime(start + 62_000));
    }

    #[test]
    fn playback_shows_the_fix_in_the_middle_and_the_lost_fix_at_the_end() {
        let index = ReplayIndex::scan(RX2, None);

        // The epoch of the 200th NAV-PVT.
        let pvt = state_after(&index, 201).pvt.pvt.unwrap();
        assert_eq!(pvt.fix_type, FixType::Fix3D);
        assert_eq!(pvt.num_sv, 5);
        assert!((pvt.lat_deg - 21.004_502_4).abs() < 1e-9);

        let state = state_after(&index, index.epochs().len());
        let pvt = state.pvt.pvt.as_ref().unwrap();
        assert_eq!(pvt.fix_type, FixType::NoFix);
        assert_eq!(pvt.utc, (2026, 12, 7, 0, 5, 6));
        assert!((pvt.lat_deg - 21.004_564_0).abs() < 1e-9);
        assert!((pvt.lon_deg - 105.846_457_5).abs() < 1e-9);

        let satellites = &state.sky.satellites;
        assert_eq!(satellites.len(), 13);
        let g2 = &satellites[0];
        assert_eq!((g2.gnss, g2.sv_id, g2.cno_dbhz), (Gnss::Gps, 2, 11));
        assert_eq!((g2.elevation_deg, g2.azimuth_deg), (Some(12), 298));
        // QZSS 1 reports elevation -91, which means unknown.
        assert_eq!(satellites[12].label(), "J1");
        assert_eq!(satellites[12].elevation_deg, None);

        assert_eq!(state.messages.get("NAV-PVT").unwrap().count, 346);
        assert_eq!(state.health.ubx_frames, 2438);
        assert_eq!(state.series.h_acc_m.len(), 346);
    }
}
