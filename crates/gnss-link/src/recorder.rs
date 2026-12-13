//! Writes the raw bytes of one receiver to a `.ubx` file.
//!
//! Owner: the recorder slice.
//!
//! The file starts with a header: the receiver's newest MON-VER and its
//! configuration, as the UBX frames the receiver sent (see
//! `gnss_core::state::health::RecordingHeader`). A replay and u-center read
//! them as normal messages, so the file stays plain UBX.
//!
//! The receiver thread gives each chunk to the recorder before the framer
//! sees it. The data file has no buffer in this process: after `write`
//! returns, the bytes are with the operating system, so they survive a crash
//! of the app. Each [`SYNC_INTERVAL`] and at the end, the recorder asks the
//! operating system to put them on the disk, so they also survive a power
//! cut, such as an empty laptop battery in the field.
//!
//! When the recording is part of a session with a timeline, the recorder
//! also writes the timeline lines of its receiver, with the length of the
//! `.ubx` file as their offset (see `crate::timeline`).

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gnss_core::time::StreamTime;
use gnss_core::time_index::{IndexEntry, MAGIC};

use crate::source::file::side_file;
use crate::timeline::{Note, TimelineWriter};

/// The least time between two entries of the time index. A replay gives
/// each epoch the time of the entry at or before its first byte, so two
/// epochs share a time when no entry falls between them. A step shorter
/// than the shortest epoch period prevents that: 20 ms covers receivers up
/// to 50 Hz, and the index stays below 800 bytes per second.
const INDEX_STEP_MS: i64 = 20;

/// How often the files go to the disk. A power cut loses at most this much.
pub const SYNC_INTERVAL: Duration = Duration::from_secs(1);

pub struct Recorder {
    path: PathBuf,
    data: File,
    /// None after a write to the time index failed. The data file goes on:
    /// a replay without the index keeps the order, but loses the times.
    index: Option<File>,
    /// None outside a session, or after a write to the timeline failed.
    timeline: Option<TimelineWriter>,
    /// Why the time index or the timeline stopped, until the receiver
    /// thread reads it.
    problem: Option<String>,
    written: u64,
    last_index_time: Option<StreamTime>,
    last_sync: Instant,
}

impl Recorder {
    /// Creates `path` and its time index `path` + `.idx`, and writes the
    /// `header` frames first. Fails when one of the files exists, so a
    /// recording is never overwritten. A failed create leaves no file.
    pub fn create<'a>(path: &Path, header: impl IntoIterator<Item = &'a [u8]>) -> io::Result<Self> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let create_new = |path: &Path| OpenOptions::new().write(true).create_new(true).open(path);
        let index_path = side_file(path);
        let data = create_new(path)?;
        let index = match create_new(&index_path) {
            Ok(index) => index,
            Err(error) => {
                let _ = fs::remove_file(path);
                return Err(error);
            }
        };
        let mut recorder = Self {
            path: path.to_owned(),
            data,
            index: Some(index),
            timeline: None,
            problem: None,
            written: 0,
            last_index_time: None,
            last_sync: Instant::now(),
        };
        let started = recorder.start(header);
        if let Err(error) = started {
            drop(recorder);
            let _ = fs::remove_file(path);
            let _ = fs::remove_file(&index_path);
            return Err(error);
        }
        recorder.timeline = TimelineWriter::open(path);
        Ok(recorder)
    }

    fn start<'a>(&mut self, header: impl IntoIterator<Item = &'a [u8]>) -> io::Result<()> {
        if let Some(index) = &mut self.index {
            index.write_all(&MAGIC)?;
        }
        for frame in header {
            self.data.write_all(frame)?;
            self.written += frame.len() as u64;
        }
        self.sync()
    }

    /// Writes one chunk that arrived at `time`. Fails only when the data
    /// file fails; a failed time index stops only the index.
    pub fn write(&mut self, bytes: &[u8], time: StreamTime) -> io::Result<()> {
        // The first index entry also covers the header, so every byte of
        // the file has a time.
        let offset = if self.last_index_time.is_none() {
            0
        } else {
            self.written
        };
        self.data.write_all(bytes)?;
        self.written += bytes.len() as u64;

        let due = self
            .last_index_time
            .is_none_or(|last| time.millis() - last.millis() >= INDEX_STEP_MS);
        if due && let Some(index) = &mut self.index {
            let entry = IndexEntry { time, offset }.encode();
            if let Err(error) = index.write_all(&entry) {
                self.stop_index(&error);
            }
            self.last_index_time = Some(time);
        }
        if self.last_sync.elapsed() >= SYNC_INTERVAL {
            self.sync()?;
        }
        Ok(())
    }

    /// Puts the bytes written so far on the disk.
    fn sync(&mut self) -> io::Result<()> {
        self.data.sync_data()?;
        if let Some(Err(error)) = self.index.as_ref().map(File::sync_data) {
            self.stop_index(&error);
        }
        if let Some(Err(error)) = self.timeline.as_ref().map(TimelineWriter::sync) {
            self.stop_timeline(&error);
        }
        self.last_sync = Instant::now();
        Ok(())
    }

    fn stop_index(&mut self, error: &io::Error) {
        self.index = None;
        self.problem = Some(format!(
            "The time index stopped, the data recording goes on: {error}"
        ));
    }

    fn stop_timeline(&mut self, error: &io::Error) {
        self.timeline = None;
        self.problem = Some(format!(
            "The session timeline stopped, the data recording goes on: {error}"
        ));
    }

    /// Writes a line of the session timeline, now, at the current length
    /// of the `.ubx` file. Does nothing outside a session.
    pub fn note(&mut self, note: &Note) {
        let Some(timeline) = &mut self.timeline else {
            return;
        };
        if let Err(error) = timeline.write(crate::source::now(), self.written, note) {
            self.stop_timeline(&error);
        }
    }

    /// Why the time index or the timeline stopped, once.
    pub fn take_problem(&mut self) -> Option<String> {
        self.problem.take()
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Bytes in the `.ubx` file, with the header.
    pub fn written(&self) -> u64 {
        self.written
    }
}

impl Drop for Recorder {
    /// A stop or a closed tab puts the last bytes on the disk.
    fn drop(&mut self) {
        self.note(&Note::RecordStop);
        let _ = self.sync();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gnss_core::time_index::TimeIndex;

    fn temp_dir(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ubloxide-{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn index_of(path: &Path) -> Vec<IndexEntry> {
        let index = TimeIndex::decode(&fs::read(side_file(path)).unwrap()).unwrap();
        index.entries().to_vec()
    }

    #[test]
    fn writes_the_header_then_the_bytes_and_an_index_entry_for_each_10_hz_epoch() {
        let dir = temp_dir("recorder");
        let path = dir.join("session").join("rx1.ubx");

        let header: [&[u8]; 2] = [b"VER", b"CFG"];
        let mut recorder = Recorder::create(&path, header).unwrap();
        recorder.write(b"abc", StreamTime(1000)).unwrap();
        recorder.write(b"de", StreamTime(1010)).unwrap(); // too soon for an index entry
        // Epochs of a 10 Hz receiver, one arriving 1 ms early: each needs
        // its own entry, or a replay plays two epochs at one time.
        recorder.write(b"fghi", StreamTime(1099)).unwrap();
        recorder.write(b"jk", StreamTime(1198)).unwrap();
        assert_eq!(recorder.written(), 17);
        drop(recorder);

        assert_eq!(fs::read(&path).unwrap(), b"VERCFGabcdefghijk");
        let entry = |time, offset| IndexEntry {
            time: StreamTime(time),
            offset,
        };
        assert_eq!(
            index_of(&path),
            [entry(1000, 0), entry(1099, 11), entry(1198, 15)]
        );

        let again = Recorder::create(&path, []).map(|_| ()).unwrap_err();
        assert_eq!(again.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&path).unwrap(), b"VERCFGabcdefghijk");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_left_index_file_stops_the_create_without_an_empty_recording() {
        let dir = temp_dir("recorder-left-index");
        let path = dir.join("rx1.ubx");
        fs::create_dir_all(&dir).unwrap();
        fs::write(side_file(&path), b"old").unwrap();

        let error = Recorder::create(&path, []).map(|_| ()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert!(!path.exists());
        assert_eq!(fs::read(side_file(&path)).unwrap(), b"old");
        fs::remove_dir_all(&dir).unwrap();
    }

    /// `/dev/full` fails each write, as a full disk does.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_failed_index_write_stops_only_the_index() {
        let dir = temp_dir("recorder-full-index");
        let path = dir.join("rx1.ubx");
        let mut recorder = Recorder::create(&path, [&b"VER"[..]]).unwrap();
        recorder.write(b"abc", StreamTime(1000)).unwrap();
        recorder.index = Some(OpenOptions::new().write(true).open("/dev/full").unwrap());

        recorder.write(b"de", StreamTime(2000)).unwrap();
        let problem = recorder.take_problem().unwrap();
        assert!(problem.contains("time index stopped"), "{problem}");
        recorder.write(b"fg", StreamTime(3000)).unwrap();
        assert_eq!(recorder.take_problem(), None);
        drop(recorder);

        assert_eq!(fs::read(&path).unwrap(), b"VERabcdefg");
        let entry = IndexEntry {
            time: StreamTime(1000),
            offset: 0,
        };
        assert_eq!(index_of(&path), [entry]);
        fs::remove_dir_all(&dir).unwrap();
    }
}
