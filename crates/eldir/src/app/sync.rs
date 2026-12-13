//! Plays several files in step. Owner: the replay slice.
//!
//! Each file tab joins the group when its timeline is built. While the
//! group is linked, the timeline of any file sends play, pause, speed, and
//! seek to all of them. Each file paces itself on its own stream clock, and
//! the same command keeps those clocks in step.
//!
//! A seek is in group time. Files recorded with a side file have Unix times,
//! so the files of one session line up by the computer clock. Files without
//! one count from their first epoch, so they line up at their starts. When a
//! group mixes both, each file is shifted to start at 0.
//!
//! The group also holds a scan of each whole file, made off the UI thread,
//! so the timeline can mark the events that did not play yet.

use std::sync::Arc;

use gnss_core::state::events::Event;
use gnss_core::time::StreamTime;
use gnss_link::source::file;
use gnss_link::{Command, ReplayCommand, SourceSpec};
use gpui_kit::*;

use super::receiver::Receiver;

/// Stream times from this on are Unix milliseconds (2001 and later) from a
/// side file. Smaller times count from the first epoch of a file.
const UNIX_TIME_MIN_MS: i64 = 1_000_000_000_000;

/// What the timeline marks for one file.
#[derive(Debug, PartialEq)]
pub struct FileSummary {
    pub start: StreamTime,
    pub end: StreamTime,
    /// Fix changes and jamming and spoofing alerts of the whole file.
    pub markers: Vec<Event>,
}

struct Member {
    receiver: WeakEntity<Receiver>,
    /// None while the scan runs.
    file: Option<Arc<FileSummary>>,
}

pub struct ReplaySync {
    linked: bool,
    members: Vec<Member>,
}

impl Default for ReplaySync {
    fn default() -> Self {
        // The team records 3 or 4 receivers at once and reviews them
        // together, so files play in step until the user unlinks them.
        Self {
            linked: true,
            members: Vec::new(),
        }
    }
}

impl Global for ReplaySync {}

/// One file of a group, as a timeline draws it.
pub struct Lane {
    pub receiver: Entity<Receiver>,
    pub label: SharedString,
    pub file: Arc<FileSummary>,
    /// Group time = stream time of this file - shift.
    pub shift_ms: i64,
    /// The file of the timeline that asked.
    pub own: bool,
}

/// The files one timeline shows and controls.
pub struct Group {
    pub lanes: Vec<Lane>,
    pub linked: bool,
    /// More than one file is open, so the user can link them.
    pub can_link: bool,
}

impl Group {
    pub fn start(&self) -> StreamTime {
        let starts = self
            .lanes
            .iter()
            .map(|l| l.file.start.millis() - l.shift_ms);
        StreamTime(starts.min().unwrap_or(0))
    }

    pub fn end(&self) -> StreamTime {
        let ends = self.lanes.iter().map(|l| l.file.end.millis() - l.shift_ms);
        StreamTime(ends.max().unwrap_or(0))
    }

    /// The shift of this receiver's file; 0 for a file not scanned yet.
    pub fn shift_of(&self, receiver: &Entity<Receiver>) -> i64 {
        self.lanes
            .iter()
            .find(|lane| &lane.receiver == receiver)
            .map_or(0, |lane| lane.shift_ms)
    }

    /// The events of all lanes in group time, oldest first.
    pub fn markers(&self) -> Vec<(StreamTime, Event, &Lane)> {
        let mut markers: Vec<_> = self
            .lanes
            .iter()
            .flat_map(|lane| {
                let shift = lane.shift_ms;
                lane.file
                    .markers
                    .iter()
                    .map(move |event| (StreamTime(event.time.millis() - shift), *event, lane))
            })
            .collect();
        markers.sort_by_key(|(time, ..)| *time);
        markers
    }
}

/// How far each file is shifted so that the group shares one time axis.
fn shifts(starts: &[StreamTime]) -> Vec<i64> {
    let is_unix = |start: &&StreamTime| start.millis() >= UNIX_TIME_MIN_MS;
    let mixed = starts.iter().any(|s| is_unix(&s)) && !starts.iter().all(|s| is_unix(&s));
    // The Unix files keep their offsets to each other and start at 0 with
    // the files that count from their first epoch.
    let first_unix = starts
        .iter()
        .filter(is_unix)
        .min()
        .map_or(0, |s| s.millis());
    starts
        .iter()
        .map(|start| {
            if mixed && is_unix(&start) {
                first_unix
            } else {
                0
            }
        })
        .collect()
}

/// Adds a file receiver to the group and scans its file for markers. A
/// timeline calls it when it is built; the shell can call it earlier, so a
/// file plays in step before its tab is first shown. A second call does
/// nothing.
pub fn join(receiver: &Entity<Receiver>, cx: &mut App) {
    let SourceSpec::File { path, .. } = receiver.read(cx).source().clone() else {
        return;
    };
    let weak = receiver.downgrade();
    let sync = cx.default_global::<ReplaySync>();
    // Drop the files whose receivers closed.
    sync.members.retain(|m| m.receiver.upgrade().is_some());
    if sync.members.iter().any(|m| m.receiver == weak) {
        return;
    }
    cx.update_global::<ReplaySync, _>(|sync, _| {
        sync.members.push(Member {
            receiver: weak.clone(),
            file: None,
        });
    });
    let scan = cx
        .background_executor()
        .spawn(async move { file::index(&path) });
    cx.spawn(async move |cx| {
        // A file that does not open stays without markers; its tab says why.
        let Ok(index) = scan.await else {
            return;
        };
        let summary = Arc::new(FileSummary {
            start: index.start(),
            end: index.end(),
            markers: index.markers().to_vec(),
        });
        cx.update(|cx| {
            cx.update_global::<ReplaySync, _>(|sync, _| {
                if let Some(member) = sync.members.iter_mut().find(|m| m.receiver == weak) {
                    member.file = Some(summary);
                }
            });
            if let Some(receiver) = weak.upgrade() {
                bring_in_step(&receiver, cx);
            }
        });
    })
    .detach();
}

/// The group of `own`: all files while linked, else `own` alone.
pub fn group(own: &Entity<Receiver>, cx: &App) -> Group {
    let Some(sync) = cx.try_global::<ReplaySync>() else {
        return Group {
            lanes: Vec::new(),
            linked: false,
            can_link: false,
        };
    };
    let live: Vec<(Entity<Receiver>, Option<Arc<FileSummary>>)> = sync
        .members
        .iter()
        .filter_map(|m| Some((m.receiver.upgrade()?, m.file.clone())))
        .collect();
    let mut lanes: Vec<Lane> = live
        .iter()
        .filter(|(receiver, _)| sync.linked || receiver == own)
        .filter_map(|(receiver, file)| {
            let file = file.clone().or_else(|| {
                // Until its scan is done, a file shows its range without
                // markers.
                let replay = receiver.read(cx).link().replay?;
                Some(Arc::new(FileSummary {
                    start: replay.start,
                    end: replay.end,
                    markers: Vec::new(),
                }))
            })?;
            Some(Lane {
                label: receiver.read(cx).label(),
                own: receiver == own,
                receiver: receiver.clone(),
                file,
                shift_ms: 0,
            })
        })
        .collect();
    let starts: Vec<StreamTime> = lanes.iter().map(|lane| lane.file.start).collect();
    for (lane, shift) in lanes.iter_mut().zip(shifts(&starts)) {
        lane.shift_ms = shift;
    }
    Group {
        lanes,
        linked: sync.linked,
        can_link: live.len() > 1,
    }
}

/// What a timeline asks of its group.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GroupCommand {
    Play,
    Pause,
    Speed(f64),
    /// Go to this group time.
    Seek(StreamTime),
}

/// Sends a command to `own`, or to every file while linked.
pub fn send(own: &Entity<Receiver>, command: GroupCommand, cx: &App) {
    let group = group(own, cx);
    let targets: Vec<Entity<Receiver>> = if group.linked {
        cx.global::<ReplaySync>()
            .members
            .iter()
            .filter_map(|m| m.receiver.upgrade())
            .collect()
    } else {
        vec![own.clone()]
    };
    for receiver in targets {
        let command = match command {
            GroupCommand::Play => ReplayCommand::Play,
            GroupCommand::Pause => ReplayCommand::Pause,
            GroupCommand::Speed(speed) => ReplayCommand::Speed(speed),
            GroupCommand::Seek(time) => {
                ReplayCommand::Seek(StreamTime(time.millis() + group.shift_of(&receiver)))
            }
        };
        receiver.read(cx).send(Command::Replay(command));
    }
}

/// Links or unlinks the files. On link, all files go to the time, speed,
/// and play state of `own`.
pub fn set_linked(own: &Entity<Receiver>, linked: bool, cx: &mut App) {
    cx.update_global::<ReplaySync, _>(|sync, _| sync.linked = linked);
    if linked {
        step_all_with(own, cx);
    }
}

/// Moves a linked group to one time after a file joined it: the time of
/// another file that plays, or the start of the group at first.
fn bring_in_step(joined: &Entity<Receiver>, cx: &mut App) {
    let group = group(joined, cx);
    if !group.linked || group.lanes.len() < 2 {
        return;
    }
    let leader = group
        .lanes
        .iter()
        .find(|lane| !lane.own && lane.receiver.read(cx).link().replay.is_some());
    match leader {
        Some(leader) => step_all_with(&leader.receiver.clone(), cx),
        None => send(joined, GroupCommand::Seek(group.start()), cx),
    }
}

/// Sends every file of the group the time, speed, and play state of
/// `leader`. The leader gets the seek too: its own position is the newest
/// epoch it read, which can be behind its clock, so only a seek of all
/// files puts them on one clock.
fn step_all_with(leader: &Entity<Receiver>, cx: &App) {
    let group = group(leader, cx);
    let Some(replay) = leader.read(cx).link().replay else {
        return;
    };
    let Some(position) = group_position(leader, &group, cx) else {
        return;
    };
    send(leader, GroupCommand::Speed(replay.speed), cx);
    send(leader, GroupCommand::Seek(position), cx);
    send(
        leader,
        if replay.playing {
            GroupCommand::Play
        } else {
            GroupCommand::Pause
        },
        cx,
    );
}

/// Where this receiver's replay is, in group time.
pub fn group_position(receiver: &Entity<Receiver>, group: &Group, cx: &App) -> Option<StreamTime> {
    let replay = receiver.read(cx).link().replay?;
    Some(StreamTime(
        replay.position.millis() - group.shift_of(receiver),
    ))
}

#[cfg(test)]
mod tests {
    use gnss_core::time::StreamTime;

    use super::shifts;

    #[test]
    fn files_of_one_clock_keep_their_times_and_mixed_files_line_up_at_their_starts() {
        // Three recordings of one session with side files: the second
        // started 5 s later, and stays 5 s later on the group axis.
        let session = [1_796_000_000_000, 1_796_000_005_000, 1_796_000_000_200].map(StreamTime);
        assert_eq!(shifts(&session), vec![0, 0, 0]);
        // Files without side files count from their first epoch.
        assert_eq!(shifts(&[StreamTime(0), StreamTime(0)]), vec![0, 0]);
        // Two of one session and one without a side file: the session keeps
        // its 5 s offset and starts at 0 with the other file.
        let mixed = [
            StreamTime(1_796_000_005_000),
            StreamTime(1_796_000_000_000),
            StreamTime(0),
        ];
        assert_eq!(
            shifts(&mixed),
            vec![1_796_000_000_000, 1_796_000_000_000, 0]
        );
    }
}
