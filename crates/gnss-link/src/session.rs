//! One recording session: a folder with one `.ubx` file for each receiver.
//!
//! Owner: the recorder slice.

use std::path::{Path, PathBuf};

use gnss_core::time::StreamTime;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub dir: PathBuf,
}

impl Session {
    /// A session that starts at `start`, in a new folder below `root`, such
    /// as `root/20261207-000506`. When that folder exists, as after a stop
    /// and a new start in the same second, it is `20261207-000506-2`.
    pub fn new(root: &Path, start: StreamTime) -> Self {
        let stamp = utc_stamp(start);
        let dir = (1..)
            .map(|n| match n {
                1 => root.join(&stamp),
                n => root.join(format!("{stamp}-{n}")),
            })
            .find(|dir| !dir.exists())
            .expect("a free folder name");
        Self { dir }
    }

    /// Creates the session folder and its timeline (see
    /// [`crate::timeline`]), so that each receiver can add its lines.
    pub fn start_timeline(&self, start: StreamTime) -> std::io::Result<PathBuf> {
        crate::timeline::create(&self.dir, start)
    }

    /// The file of receiver number `number` (from 1), such as
    /// `rx1_usbmodem11301.ubx`.
    pub fn file_for(&self, number: usize, label: &str) -> PathBuf {
        let safe: String = label
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        self.dir.join(format!("rx{number}_{safe}.ubx"))
    }
}

/// Where sessions go when the user did not choose a folder:
/// `ubloxide-recordings` in the home folder.
pub fn default_root() -> PathBuf {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    PathBuf::from(home.unwrap_or_else(|| ".".into())).join("ubloxide-recordings")
}

/// The receiver number in the name of a session file: 2 for
/// `rx2_usbmodem11401.ubx`.
pub fn receiver_number(file: &Path) -> Option<usize> {
    let name = file.file_name()?.to_str()?;
    let (number, _) = name.strip_prefix("rx")?.split_once('_')?;
    number.parse().ok()
}

/// UTC as `20261207-000506`. It sorts by time and is a legal file name on
/// all platforms.
pub fn utc_stamp(time: StreamTime) -> String {
    let (year, month, day, hour, minute, second, _) = utc_parts(time);
    format!("{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}")
}

/// UTC in ISO 8601 with milliseconds, such as `2026-12-07T00:05:06.123Z`.
pub fn utc_iso(time: StreamTime) -> String {
    let (year, month, day, hour, minute, second, millis) = utc_parts(time);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

fn utc_parts(time: StreamTime) -> (i64, i64, i64, i64, i64, i64, i64) {
    let seconds = time.millis().div_euclid(1000);
    let (days, second_of_day) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    let (year, month, day) = civil_from_days(days);
    (
        year,
        month,
        day,
        second_of_day / 3600,
        second_of_day / 60 % 60,
        second_of_day % 60,
        time.millis().rem_euclid(1000),
    )
}

/// The date of a day count since 1970-01-01, by Howard Hinnant's algorithm.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let (era, day_of_era) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_session_folder_and_the_receiver_files() {
        // Expected dates come from Python's datetime, not from this code.
        // They cover a leap day and the last second before one.
        assert_eq!(utc_stamp(StreamTime(1_796_000_000_123)), "20261130-005320");
        assert_eq!(utc_stamp(StreamTime(951_782_400_000)), "20000229-000000");
        assert_eq!(utc_stamp(StreamTime(1_582_934_399_999)), "20200228-235959");
        assert_eq!(
            utc_iso(StreamTime(1_582_934_399_999)),
            "2020-02-28T23:59:59.999Z"
        );

        let session = Session::new(Path::new("recordings"), StreamTime(1_796_000_000_123));
        assert_eq!(session.dir, Path::new("recordings/20261130-005320"));
        assert_eq!(
            session.file_for(1, "usbmodem11301"),
            Path::new("recordings/20261130-005320/rx1_usbmodem11301.ubx")
        );
        assert_eq!(
            session.file_for(2, "192.168.1.20:2101"),
            Path::new("recordings/20261130-005320/rx2_192_168_1_20_2101.ubx")
        );
        assert_eq!(receiver_number(&session.file_for(12, "COM3")), Some(12));
        assert_eq!(receiver_number(Path::new("run1.ubx")), None);
    }

    #[test]
    fn a_second_session_in_the_same_second_gets_its_own_folder() {
        let root = std::env::temp_dir().join(format!("ubloxide-session-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let start = StreamTime(1_796_000_000_123);
        let first = Session::new(&root, start);
        std::fs::create_dir_all(&first.dir).unwrap();
        let second = Session::new(&root, start);
        assert_eq!(first.dir, root.join("20261130-005320"));
        assert_eq!(second.dir, root.join("20261130-005320-2"));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
