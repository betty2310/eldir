//! Replays a recorded `.ubx` file at the pace of the recording.
//!
//! Owner: the replay slice.
//!
//! The source gives the receiver thread the raw bytes of one epoch when that
//! epoch is due. The thread then parses them as it parses live bytes. The
//! source keeps only the epoch index and some state checkpoints in memory,
//! not the file.
//!
//! A stream clock decides which epochs are due. While the replay plays, the
//! clock runs at `speed` times the wall clock; a pause stops it and a seek
//! sets it. An epoch is due when the clock reaches its time, so after a seek
//! to 100.5 s the epoch of 101 s comes half a second later. Files that get
//! the same commands thus stay in step, which the multi-file sync needs.
//!
//! While it plays, the source keeps a copy of the receiver state each
//! [`CHECKPOINT_STEP_MS`] and [`CHECKPOINT_STEP_BYTES`] of the file. A seek back restarts the stream from
//! the newest checkpoint before the target and reads without a pause from
//! there, so the state is the same as after a normal play to that time.

use std::fs::File;
use std::io::{self, Read as _, Seek as _, SeekFrom};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use gnss_core::frame::FramerStats;
use gnss_core::playback::{Checkpoint, IndexBuilder, ReplayIndex};
use gnss_core::state::ReceiverState;
use gnss_core::time::StreamTime;
use gnss_core::time_index::TimeIndex;

use super::{ByteSource, Chunk, READ_WAIT, Replay, ReplayCommand, ReplayStatus};

const MIN_SPEED: f64 = 0.01;
/// The least stream time between two checkpoints.
pub const CHECKPOINT_STEP_MS: i64 = 30_000;
/// The least file bytes between two checkpoints. A checkpoint shares its
/// histories with the state, but keeps the parts that changed since, about
/// 70 KB for run1 and up to its packet history. A checkpoint each 30 s of a
/// 1 KB/s file grows memory as fast as the file, so this step also holds:
/// a seek then reads at most 4 MB without a pause, about 15 ms in a
/// release build.
pub const CHECKPOINT_STEP_BYTES: u64 = 4 << 20;

/// The wall clock of a replay. Tests pass one that moves only when the
/// source sleeps, so they can check the pace without waiting.
pub trait Clock: Send {
    fn now(&self) -> Instant;
    fn sleep(&self, duration: Duration);
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&self, duration: Duration) {
        thread::sleep(duration);
    }
}

pub struct FileSource {
    file: File,
    index: ReplayIndex,
    wall: Box<dyn Clock>,
    /// The epoch to read next, and how many of its bytes are read.
    next_epoch: usize,
    read_in_epoch: u64,
    /// Added to the epoch times. It grows by one file length for each loop.
    lap_offset_ms: i64,
    looping: bool,
    playing: bool,
    speed: f64,
    /// The stream clock: its value at `anchor`, the wall time it was set.
    /// While paused it stands at `clock`.
    clock: StreamTime,
    anchor: Instant,
    /// Checkpoints by rising epoch. They cover the epochs that played, in
    /// the first loop only, because a seek always goes to the first loop.
    checkpoints: Vec<Checkpoint>,
    checkpoint_step_bytes: u64,
    /// The epoch whose last byte the newest chunk held.
    finished_epoch: Option<usize>,
    /// The checkpoint the stream restarts from after a seek.
    resume: Option<Checkpoint>,
    restart_pending: bool,
    end_reported: bool,
    position: StreamTime,
}

/// The path of a recording's time index: `rx1.ubx` has `rx1.ubx.idx`.
pub fn side_file(recording: &Path) -> std::path::PathBuf {
    let mut name = recording.as_os_str().to_owned();
    name.push(".idx");
    name.into()
}

/// Reads a recording, its side file, and the timeline of its session, and
/// finds its epochs and events.
pub fn index(path: &Path) -> io::Result<ReplayIndex> {
    index_file(&mut File::open(path)?, path)
}

fn index_file(file: &mut File, path: &Path) -> io::Result<ReplayIndex> {
    let times = std::fs::read(side_file(path))
        .ok()
        .and_then(|bytes| TimeIndex::decode(&bytes));
    let mut builder = IndexBuilder::new(times);
    builder.add_logged(crate::timeline::read_runs(path));
    let mut buf = vec![0; 64 * 1024];
    loop {
        let len = file.read(&mut buf)?;
        if len == 0 {
            break;
        }
        builder.push(&buf[..len]);
    }
    Ok(builder.finish())
}

impl FileSource {
    pub fn open(path: &Path, speed: f64, looping: bool) -> io::Result<Self> {
        Self::with_clock(path, speed, looping, Box::new(SystemClock))
    }

    pub fn with_clock(
        path: &Path,
        speed: f64,
        looping: bool,
        wall: Box<dyn Clock>,
    ) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let index = index_file(&mut file, path)?;
        Ok(Self {
            position: index.start(),
            clock: index.start(),
            anchor: wall.now(),
            wall,
            file,
            index,
            next_epoch: 0,
            read_in_epoch: 0,
            lap_offset_ms: 0,
            looping,
            playing: true,
            speed: speed.max(MIN_SPEED),
            checkpoints: Vec::new(),
            checkpoint_step_bytes: CHECKPOINT_STEP_BYTES,
            finished_epoch: None,
            resume: None,
            restart_pending: false,
            end_reported: false,
        })
    }

    /// The stream time up to which epochs are due now.
    fn clock_now(&self) -> StreamTime {
        if !self.playing {
            return self.clock;
        }
        let elapsed = self.wall.now().saturating_duration_since(self.anchor);
        StreamTime(self.clock.millis() + (elapsed.as_secs_f64() * 1000.0 * self.speed) as i64)
    }

    /// Sets the stream clock to `time`, from now.
    fn set_clock(&mut self, time: StreamTime) {
        self.clock = time;
        self.anchor = self.wall.now();
    }

    /// The stream time from the first epoch of one loop to the first epoch
    /// of the next loop: the length of the file plus one usual epoch.
    fn lap_length_ms(&self) -> i64 {
        let epochs = self.index.epochs();
        // The bytes before the first NAV-PVT are an epoch with no time of
        // their own, so count the steps where the time rises.
        let steps = epochs
            .windows(2)
            .filter(|pair| pair[0].time < pair[1].time)
            .count();
        let span = self.index.end().millis() - self.index.start().millis();
        span + (span / steps.max(1) as i64).max(1)
    }

    /// How many epochs went at least in part to the receiver thread.
    fn epochs_started(&self) -> usize {
        self.next_epoch + usize::from(self.read_in_epoch > 0)
    }

    fn seek(&mut self, target: StreamTime) {
        // The clock stops just after the last epoch. Without a limit, a
        // target after it would never be reached in a looping replay. A target
        // before the first epoch is kept, so a file that starts later than
        // the others in a sync waits for its start.
        // One past the last epoch, so a paused replay shows it.
        let target = target.min(StreamTime(self.index.end().millis() + 1));
        let epochs = self.index.epochs();
        // A checkpoint fits when all epochs before it are before the
        // target: a play to the target reads them too.
        let fits = |checkpoint: &Checkpoint| {
            checkpoint.epoch == 0 || epochs[checkpoint.epoch - 1].time < target
        };
        let best = self.checkpoints.partition_point(fits).checked_sub(1);
        let started = self.epochs_started();
        let went_past = self.lap_offset_ms != 0
            || started
                .checked_sub(1)
                .is_some_and(|ix| epochs[ix].time >= target);
        let jump = best
            .map(|ix| &self.checkpoints[ix])
            .filter(|checkpoint| went_past || checkpoint.epoch > started);
        if went_past || jump.is_some() {
            self.resume = jump.cloned();
            self.next_epoch = self.resume.as_ref().map_or(0, |cp| cp.epoch);
            self.read_in_epoch = 0;
            self.lap_offset_ms = 0;
            self.restart_pending = true;
        }
        self.set_clock(target);
        self.position = target.max(self.index.start());
        self.end_reported = false;
    }
}

impl ByteSource for FileSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<Chunk> {
        self.finished_epoch = None;
        if std::mem::take(&mut self.restart_pending) {
            if let Some(checkpoint) = &self.resume {
                self.position = checkpoint.time;
            }
            return Ok(Chunk::Restart);
        }
        if self.next_epoch >= self.index.epochs().len() {
            // A file whose epochs all have one time has no length to pace a
            // loop with. It plays one time.
            if self.looping && self.index.start() < self.index.end() {
                self.lap_offset_ms += self.lap_length_ms();
                self.next_epoch = 0;
            } else {
                self.wall.sleep(READ_WAIT);
                let first_time = !std::mem::replace(&mut self.end_reported, true);
                return Ok(if first_time { Chunk::End } else { Chunk::Idle });
            }
        }

        let epoch = self.index.epochs()[self.next_epoch];
        let time = StreamTime(epoch.time.millis() + self.lap_offset_ms);
        let clock = self.clock_now();
        // A paused replay still reads the epochs before the clock, which a
        // seek moved. The epoch at the clock waits for play.
        let due = if self.playing {
            time <= clock
        } else {
            time < clock
        };
        if !due {
            let wait = if self.playing {
                Duration::from_secs_f64(time.seconds_since(clock) / self.speed)
            } else {
                Duration::MAX
            };
            self.wall.sleep(wait.min(READ_WAIT));
            if wait > READ_WAIT {
                return Ok(Chunk::Idle);
            }
        }

        let range = self.index.byte_range(self.next_epoch);
        let from = range.start + self.read_in_epoch;
        let len = (range.end - from).min(buf.len() as u64) as usize;
        self.file.seek(SeekFrom::Start(from))?;
        self.file.read_exact(&mut buf[..len])?;
        self.read_in_epoch += len as u64;
        if from + len as u64 == range.end {
            self.finished_epoch = Some(self.next_epoch);
            self.next_epoch += 1;
            self.read_in_epoch = 0;
        }
        self.position = time;
        Ok(if len == 0 {
            Chunk::Idle
        } else {
            Chunk::Data { len, time }
        })
    }

    fn replay(&mut self) -> Option<&mut dyn Replay> {
        Some(self)
    }
}

impl Replay for FileSource {
    fn control(&mut self, command: ReplayCommand) {
        match command {
            ReplayCommand::Play if !self.playing => {
                self.set_clock(self.clock);
                self.playing = true;
            }
            ReplayCommand::Play => {}
            ReplayCommand::Pause => {
                self.clock = self.clock_now();
                self.playing = false;
            }
            ReplayCommand::Speed(speed) => {
                let now = self.clock_now();
                self.set_clock(now);
                self.speed = speed.max(MIN_SPEED);
            }
            ReplayCommand::Seek(target) => self.seek(target),
        }
    }

    fn status(&self) -> ReplayStatus {
        ReplayStatus {
            start: self.index.start(),
            end: self.index.end(),
            position: self.position,
            playing: self.playing,
            speed: self.speed,
        }
    }

    fn offer_state(&mut self, state: &ReceiverState, framer: FramerStats) {
        let Some(done) = self.finished_epoch.take() else {
            return;
        };
        let next = done + 1;
        let epochs = self.index.epochs();
        if self.lap_offset_ms != 0 || next >= epochs.len() {
            return;
        }
        // The start of the file needs no checkpoint: the stream starts
        // there from an empty state.
        let (after_epoch, after_time, after_offset) = self
            .checkpoints
            .last()
            .map_or((0, epochs[0].time, 0), |last| {
                (last.epoch, last.time, last.offset)
            });
        let due = next > after_epoch
            && epochs[done].time.millis() >= after_time.millis() + CHECKPOINT_STEP_MS
            && epochs[next].offset >= after_offset + self.checkpoint_step_bytes;
        if due {
            self.checkpoints.push(Checkpoint {
                epoch: next,
                offset: epochs[next].offset,
                time: epochs[done].time,
                state: state.clone(),
                framer,
            });
        }
    }

    fn take_checkpoint(&mut self) -> Option<Checkpoint> {
        self.resume.take()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use gnss_core::frame::FrameReader;
    use gnss_core::msg;
    use gnss_core::state::FrameCx;
    use gnss_core::ubx::MessageKey;

    use super::*;

    // rx2 of run1: 346 NAV-PVT, one each second, from 0 to 345 s on the
    // stream clock. The counts come from a separate Python decoder.
    const RX2: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../testdata/run1/rx2_usbmodem21301.ubx"
    );

    /// A wall clock that moves only when the source sleeps.
    #[derive(Clone)]
    struct FakeClock(Arc<Mutex<Instant>>);

    impl Clock for FakeClock {
        fn now(&self) -> Instant {
            *self.0.lock().unwrap()
        }

        fn sleep(&self, duration: Duration) {
            *self.0.lock().unwrap() += duration;
        }
    }

    /// The source with the steps of the receiver thread that the replay
    /// needs: frames go into a state, and a restart takes a checkpoint.
    struct Replayer {
        source: FileSource,
        wall: FakeClock,
        opened: Instant,
        state: ReceiverState,
        reader: FrameReader,
        /// Bytes read from the file since the last seek.
        bytes: u64,
        /// The epoch each restart continued from.
        restarts: Vec<usize>,
    }

    impl Replayer {
        fn open(path: &Path, speed: f64) -> Self {
            let wall = FakeClock(Arc::new(Mutex::new(Instant::now())));
            let opened = wall.now();
            Self {
                source: FileSource::with_clock(path, speed, false, Box::new(wall.clone())).unwrap(),
                wall,
                opened,
                state: ReceiverState::default(),
                reader: FrameReader::default(),
                bytes: 0,
                restarts: Vec::new(),
            }
        }

        fn wall_ms(&self) -> f64 {
            (self.wall.now() - self.opened).as_secs_f64() * 1000.0
        }

        fn step(&mut self) -> Chunk {
            let mut buf = vec![0; 16 * 1024];
            let chunk = self.source.read(&mut buf).unwrap();
            match chunk {
                Chunk::Data { len, time } => {
                    let state = &mut self.state;
                    self.reader.push(&buf[..len], |frame| {
                        let msg = msg::decode(&frame);
                        state.apply(&FrameCx {
                            time,
                            frame: &frame,
                            msg: &msg,
                        });
                    });
                    self.state.health.note_chunk(len, self.reader.stats);
                    if self.reader.pending_len() == 0 {
                        self.source.offer_state(&self.state, self.reader.stats);
                    }
                    self.bytes += len as u64;
                }
                Chunk::Restart => match self.source.take_checkpoint() {
                    Some(checkpoint) => {
                        self.restarts.push(checkpoint.epoch);
                        self.state = checkpoint.state;
                        self.reader = FrameReader::at_offset(checkpoint.offset);
                        self.reader.stats = checkpoint.framer;
                    }
                    None => {
                        self.restarts.push(0);
                        self.state = ReceiverState::default();
                        self.reader = FrameReader::default();
                    }
                },
                Chunk::Idle | Chunk::End => {}
            }
            chunk
        }

        /// Reads until the file ends, and returns the wall time of each new
        /// stream time that came.
        fn play_to_end(&mut self) -> Vec<(f64, i64)> {
            let mut seen = Vec::new();
            loop {
                match self.step() {
                    Chunk::Data { time, .. } => {
                        if seen.last().is_none_or(|&(_, last)| last != time.millis()) {
                            seen.push((self.wall_ms(), time.millis()));
                        }
                    }
                    Chunk::End => return seen,
                    _ => {}
                }
            }
        }

        /// Seeks while paused and reads until the source has nothing due.
        fn seek(&mut self, target: i64) {
            self.source.control(ReplayCommand::Pause);
            self.source.control(ReplayCommand::Seek(StreamTime(target)));
            self.bytes = 0;
            let wall = self.wall_ms();
            while !matches!(self.step(), Chunk::Idle) {}
            assert_eq!(self.wall_ms() - wall, 20.0, "a seek reads without a pause");
        }

        fn nav_pvt(&self) -> u64 {
            self.state.messages.get("NAV-PVT").map_or(0, |m| m.count)
        }
    }

    #[test]
    fn plays_each_epoch_when_its_time_comes_at_any_speed() {
        for speed in [1.0, 10.0] {
            let mut replay = Replayer::open(Path::new(RX2), speed);
            let seen = replay.play_to_end();
            assert_eq!(seen.len(), 346, "one stream time for each NAV-PVT");
            for &(wall_ms, time) in &seen {
                let due = time as f64 / speed;
                assert!((wall_ms - due).abs() < 1.0, "{time} came at {wall_ms} ms");
            }
            assert_eq!(seen.last().unwrap().1, 345_000);
        }
    }

    #[test]
    fn a_pause_stops_the_clock_and_a_new_speed_starts_from_the_epoch_at_hand() {
        let mut replay = Replayer::open(Path::new(RX2), 1.0);
        while replay.source.position < StreamTime(10_000) {
            replay.step();
        }
        replay.source.control(ReplayCommand::Pause);
        let paused_at = replay.wall_ms();
        for _ in 0..100 {
            assert_eq!(replay.step(), Chunk::Idle, "a paused replay must not move");
        }
        assert_eq!(replay.wall_ms() - paused_at, 2_000.0);

        replay.source.control(ReplayCommand::Play);
        let played_at = replay.wall_ms();
        while !matches!(replay.step(), Chunk::Data { .. }) {}
        // The clock stood at 10 s, so 11 s comes 1 s after play.
        assert_eq!(replay.source.position, StreamTime(11_000));
        assert!((replay.wall_ms() - played_at - 1_000.0).abs() < 1.0);

        replay.source.control(ReplayCommand::Speed(10.0));
        let fast_at = replay.wall_ms();
        while replay.source.position < StreamTime(21_000) {
            replay.step();
        }
        assert!((replay.wall_ms() - fast_at - 1_000.0).abs() < 1.0);
    }

    #[test]
    fn a_seek_continues_from_the_newest_checkpoint_with_the_state_of_a_full_play() {
        let mut replay = Replayer::open(Path::new(RX2), 1000.0);
        // rx2 is 330 KB, so the usual step of 4 MB would keep no checkpoint.
        replay.source.checkpoint_step_bytes = 0;
        replay.play_to_end();
        let checkpoints: Vec<i64> = replay
            .source
            .checkpoints
            .iter()
            .map(|cp| cp.time.millis())
            .collect();
        assert_eq!(
            checkpoints,
            (1..=11).map(|n| n * 30_000).collect::<Vec<_>>()
        );

        // Back to 100 s: from the checkpoint after 90 s, not from the start.
        replay.seek(100_000);
        let epoch_after_90_s = replay.source.index.epoch_at(StreamTime(90_001));
        assert_eq!(replay.restarts, vec![epoch_after_90_s]);
        let index = replay.source.index.clone();
        let offset = |time| index.epochs()[index.epoch_at(StreamTime(time))].offset;
        assert_eq!(replay.bytes, offset(100_000) - offset(90_001));

        // The same state as a replay that read the file from the start.
        let mut full = Replayer::open(Path::new(RX2), 1.0);
        full.seek(100_000);
        assert_eq!(full.restarts, Vec::<usize>::new());
        assert_eq!(full.bytes, offset(100_000));
        for state in [&replay.state, &full.state] {
            assert_eq!(state.messages.get("NAV-PVT").unwrap().count, 100);
        }
        let (a, b) = (&replay.state, &full.state);
        assert_eq!(a.health.bytes, b.health.bytes);
        assert_eq!(a.health.ubx_frames, b.health.ubx_frames);
        assert_eq!(a.health.framer, b.health.framer);
        assert_eq!(a.health.last_frame, b.health.last_frame);
        assert_eq!(a.pvt.pvt, b.pvt.pvt);
        assert_eq!(a.sky.satellites, b.sky.satellites);
        assert_eq!(a.series.h_acc_m.len(), b.series.h_acc_m.len());
        assert_eq!(a.packets.recent.len(), b.packets.recent.len());
        let events = |s: &ReceiverState| s.events.events.iter().copied().collect::<Vec<_>>();
        assert_eq!(events(a), events(b));
        let packet_offsets = |s: &ReceiverState| {
            s.packets
                .recent
                .iter()
                .map(|p| p.frame.offset)
                .collect::<Vec<_>>()
        };
        assert_eq!(packet_offsets(a), packet_offsets(b));

        // Forward into the part that played: a jump to the checkpoint after
        // 300 s, not a read of 200 s.
        replay.seek(305_000);
        assert_eq!(
            replay.restarts.last(),
            Some(&replay.source.index.epoch_at(StreamTime(300_001)))
        );
        assert_eq!(replay.nav_pvt(), 305);

        // Forward a little: no restart.
        replay.seek(307_000);
        assert_eq!(replay.restarts.len(), 2);
        assert_eq!(replay.nav_pvt(), 307);
    }

    #[test]
    fn a_seek_through_a_corrupt_epoch_end_gives_the_state_of_a_full_play() {
        // Before 6 of each 7 NAV-PVT of rx2, a cut UBX header claims 512
        // payload bytes. The framer holds it past the epoch end, finds the
        // bad checksum in the next epoch, and then reads the frames behind
        // it. A checkpoint there would lose those frames.
        let dir = std::env::temp_dir().join(format!("ubloxide-cut-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cut.ubx");
        let mut bytes = Vec::new();
        let mut pvt = 0;
        FrameReader::default().push(&std::fs::read(RX2).unwrap(), |frame| {
            if frame.ubx_key() == Some(MessageKey::NAV_PVT) {
                if pvt % 7 != 0 {
                    bytes.extend_from_slice(&[0xB5, 0x62, 0x01, 0x35, 0x00, 0x02]);
                }
                pvt += 1;
            }
            bytes.extend_from_slice(&frame.bytes);
        });
        std::fs::write(&path, bytes).unwrap();

        let mut replay = Replayer::open(&path, 1000.0);
        replay.source.checkpoint_step_bytes = 0;
        replay.play_to_end();
        assert!(!replay.source.checkpoints.is_empty());
        replay.seek(300_000);
        assert_ne!(replay.restarts, vec![0], "the seek used a checkpoint");
        let mut full = Replayer::open(&path, 1.0);
        full.seek(300_000);

        let (a, b) = (&replay.state.health, &full.state.health);
        assert!(b.framer.bad_checksums > 30, "{:?}", b.framer);
        assert_eq!(a.ubx_frames, b.ubx_frames);
        assert_eq!(a.framer, b.framer);
        assert_eq!(
            replay.state.messages.get("NAV-CLOCK").unwrap().count,
            full.state.messages.get("NAV-CLOCK").unwrap().count
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn checkpoints_keep_the_byte_step_too() {
        let mut replay = Replayer::open(Path::new(RX2), 1000.0);
        replay.source.checkpoint_step_bytes = 100_000;
        replay.play_to_end();
        let offsets: Vec<u64> = replay
            .source
            .checkpoints
            .iter()
            .map(|cp| cp.offset)
            .collect();
        // rx2 is 328 525 bytes: a checkpoint after each 100 000.
        assert_eq!(offsets.len(), 3, "{offsets:?}");
        assert!(offsets[0] >= 100_000);
        assert!(offsets.windows(2).all(|pair| pair[1] - pair[0] >= 100_000));
    }

    #[test]
    fn a_seek_before_the_start_waits_for_the_first_epoch() {
        let mut replay = Replayer::open(Path::new(RX2), 1.0);
        replay
            .source
            .control(ReplayCommand::Seek(StreamTime(-2_000)));
        let seek_at = replay.wall_ms();
        while !matches!(replay.step(), Chunk::Data { .. }) {}
        assert!((replay.wall_ms() - seek_at - 2_000.0).abs() < 1.0);
    }

    #[test]
    fn a_file_with_no_nav_pvt_plays_at_the_pace_of_its_other_messages() {
        let dir = std::env::temp_dir().join(format!("ubloxide-no-pvt-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("no-pvt.ubx");
        let mut bytes = Vec::new();
        FrameReader::default().push(&std::fs::read(RX2).unwrap(), |frame| {
            if frame.ubx_key() != Some(MessageKey::NAV_PVT) {
                bytes.extend_from_slice(&frame.bytes);
            }
        });
        std::fs::write(&path, bytes).unwrap();

        let mut replay = Replayer::open(&path, 1.0);
        let seen = replay.play_to_end();
        // Before, all of it played at once.
        assert_eq!(seen.len(), 346);
        assert!((seen.last().unwrap().0 - 345_000.0).abs() < 1.0);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
