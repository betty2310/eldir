//! The thread of one receiver, and the handle the UI keeps for it.
//!
//! The thread owns the source, the recorder, the framer, and the state. The
//! UI never waits for it and it never waits for the UI:
//!
//! - The thread puts a copy of the state, a [`Snapshot`], into one slot at
//!   most 20 times per second. A new snapshot replaces the old one, so a
//!   slow UI skips snapshots and no queue can grow.
//! - After each snapshot the thread calls `on_snapshot`. The UI uses it to
//!   wake up and read the slot.
//! - The UI sends [`Command`]s through a channel. The thread reads them
//!   between two reads of the source, which is at most 20 ms later.
//! - When the link of a live source drops, such as when the receiver
//!   restarts and its USB port enumerates again, the thread opens the
//!   source again once it is back and settled. The recording continues in
//!   the same file.

use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use gnss_core::frame::{Frame, FrameReader};
use gnss_core::msg;
use gnss_core::state::{FrameCx, ReceiverState};
use gnss_core::time::StreamTime;

use crate::recorder::Recorder;
use crate::source::{self, ByteSource, Chunk, ReplayCommand, ReplayStatus, SourceSpec};
use crate::task::{LinkIo, LinkTask, TaskReport, TaskRunner};
use crate::timeline::{Note, Run, RunTracker};

/// The least time between two snapshots: 20 per second. The views cannot
/// show more, and each snapshot copies the state.
pub const SNAPSHOT_INTERVAL: Duration = Duration::from_millis(50);

/// A USB receiver with all messages on sends about 20 KB/s, so one read
/// almost never fills this.
const READ_BUFFER_LEN: usize = 16 * 1024;

/// How often to try to open a live source again after its link dropped.
const REOPEN_INTERVAL: Duration = Duration::from_millis(500);

/// How long a port must be present without a gap before the thread opens
/// it again. A ZED-F9P on USB can be opened 2 s after a hardware reset, but
/// an open before about 3.5 s stops all its output until the next reset.
const SETTLE: Duration = Duration::from_secs(4);

#[derive(Clone, Debug, PartialEq)]
pub struct ReceiverConfig {
    pub source: SourceSpec,
    /// Record from the first byte into this file.
    pub record_to: Option<PathBuf>,
    pub snapshot_interval: Duration,
}

impl ReceiverConfig {
    pub fn new(source: SourceSpec) -> Self {
        Self {
            source,
            record_to: None,
            snapshot_interval: SNAPSHOT_INTERVAL,
        }
    }
}

/// What the UI asks the receiver thread to do.
pub enum Command {
    /// Record into this file. Ignored while a recording runs.
    StartRecording(PathBuf),
    StopRecording,
    /// Send these bytes to the receiver, such as one UBX frame.
    Send(Vec<u8>),
    /// Run a dialogue with the receiver. Tasks run one after the other.
    Run(Box<dyn LinkTask>),
    /// Control a file replay. Ignored for a live source.
    Replay(ReplayCommand),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LinkState {
    #[default]
    Connecting,
    Open,
    /// The link of a live source dropped, for this reason. The thread
    /// opens the source again until it opens.
    Reconnecting(String),
    /// A file replay reached the end of the file.
    Ended,
    /// The source did not open, or a read failed. The thread has stopped.
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordingStatus {
    pub path: PathBuf,
    /// Bytes in the `.ubx` file.
    pub bytes: u64,
}

/// The state of the connection, as opposed to the state of the receiver.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LinkStatus {
    pub state: LinkState,
    pub recording: Option<RecordingStatus>,
    /// Why the recording did not start or why it stopped.
    pub recording_error: Option<String>,
    /// Set for a file replay.
    pub replay: Option<ReplayStatus>,
    /// The newest task and how far it is.
    pub task: Option<TaskReport>,
    /// The newest report of each task, oldest first, so that a task that
    /// starts does not hide how the one before it ended.
    pub tasks: Vec<TaskReport>,
    /// Why the newest [`Command::Send`] failed.
    pub send_error: Option<String>,
    /// Each cold, warm, or hot start that the app sent, oldest first, and
    /// its time to first fix.
    pub runs: Arc<Vec<Run>>,
}

/// A copy of everything the UI shows for one receiver.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// Counts the snapshots of this receiver, from 1.
    pub seq: u64,
    pub state: ReceiverState,
    pub link: LinkStatus,
}

type Slot = Arc<Mutex<Arc<Snapshot>>>;

/// Reads the newest snapshot of one receiver from any thread, such as the
/// thread that answers an agent. It does not keep the receiver thread
/// alive: after the receiver closed, it gives the last snapshot.
#[derive(Clone, Debug)]
pub struct SnapshotReader(Slot);

impl SnapshotReader {
    /// The newest snapshot. This only copies a pointer.
    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// The UI's side of one receiver thread. Drop it to stop the thread.
pub struct ReceiverHandle {
    source: SourceSpec,
    latest: Slot,
    commands: Sender<Command>,
    thread: JoinHandle<()>,
}

impl ReceiverHandle {
    /// Starts the thread. It calls `on_snapshot` after each new snapshot,
    /// from the receiver thread, so the callback must return at once.
    pub fn spawn(config: ReceiverConfig, on_snapshot: impl Fn() + Send + 'static) -> Self {
        let source = config.source.clone();
        let latest = Slot::default();
        let (commands, command_queue) = mpsc::channel();
        let worker = Worker {
            config,
            commands: command_queue,
            latest: latest.clone(),
            on_snapshot: Box::new(on_snapshot),
            state: ReceiverState::default(),
            reader: FrameReader::default(),
            recorder: None,
            tasks: TaskRunner::default(),
            runs: RunTracker::default(),
            link: LinkStatus::default(),
            seq: 0,
        };
        let thread = thread::Builder::new()
            .name(format!("receiver {}", source.label()))
            .spawn(move || {
                let mut worker = worker;
                // The guards around the decoders, the stores, and the tasks
                // keep the thread alive. This one is for a panic in other
                // code, such as a source: the UI must see that the thread
                // stopped. The recorder has no buffer, so the file is whole.
                if panic::catch_unwind(AssertUnwindSafe(|| worker.run())).is_err() {
                    let stopped = "The receiver thread stopped on an internal error.";
                    worker.link.state = LinkState::Failed(stopped.to_owned());
                    worker.publish(None);
                }
            })
            .expect("the system can start a thread");
        Self {
            source,
            latest,
            commands,
            thread,
        }
    }

    pub fn source(&self) -> &SourceSpec {
        &self.source
    }

    /// The newest snapshot. This only copies a pointer.
    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.reader().snapshot()
    }

    /// A reader of the newest snapshot for another thread.
    pub fn reader(&self) -> SnapshotReader {
        SnapshotReader(self.latest.clone())
    }

    pub fn send(&self, command: Command) {
        // The thread is gone after a failure. The snapshot says why.
        let _ = self.commands.send(command);
    }

    /// Stops the thread and waits until it closed the source and the
    /// recording. Dropping the handle also stops it, but does not wait.
    pub fn close(self) {
        drop(self.commands);
        let _ = self.thread.join();
    }
}

struct Worker {
    config: ReceiverConfig,
    commands: Receiver<Command>,
    latest: Slot,
    on_snapshot: Box<dyn Fn() + Send>,
    state: ReceiverState,
    reader: FrameReader,
    recorder: Option<Recorder>,
    tasks: TaskRunner,
    runs: RunTracker,
    link: LinkStatus,
    seq: u64,
}

struct SourceIo<'a>(&'a mut dyn ByteSource);

impl LinkIo for SourceIo<'_> {
    fn send(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.0.write(bytes)
    }
}

impl Worker {
    fn run(&mut self) {
        self.publish(None);
        let mut source = match source::open(&self.config.source) {
            Ok(source) => source,
            Err(error) => {
                self.link.state = LinkState::Failed(error.to_string());
                self.publish(None);
                return;
            }
        };
        self.link.state = LinkState::Open;
        if let Some(path) = self.config.record_to.take() {
            self.start_recording(&path);
        }

        let mut buf = vec![0; READ_BUFFER_LEN];
        let mut last_time = StreamTime::ZERO;
        let mut last_publish: Option<Instant> = None;
        let mut dirty = true;
        loop {
            loop {
                match self.commands.try_recv() {
                    Ok(command) => {
                        self.handle(command, source.as_mut());
                        dirty = true;
                    }
                    Err(TryRecvError::Empty) => break,
                    // The handle is gone.
                    Err(TryRecvError::Disconnected) => return,
                }
            }

            match source.read(&mut buf) {
                Ok(Chunk::Data { len, time }) => {
                    // A live source reads the computer's clock, which can
                    // step back. The stream clock must not: the time index
                    // of the recording and the charts need rising times.
                    let time = time.max(last_time);
                    let bytes = &buf[..len];
                    // The recorder gets the bytes first. Nothing below can
                    // lose them.
                    self.record(bytes, time);
                    let mut io = SourceIo(source.as_mut());
                    self.reader.push(bytes, |frame| {
                        let recorder = self.recorder.as_mut();
                        let (state, tasks, runs) =
                            (&mut self.state, &mut self.tasks, &mut self.runs);
                        apply_frame(state, tasks, runs, recorder, &mut io, time, &frame);
                    });
                    self.runs
                        .on_tasks(&self.tasks.reports, self.recorder.as_mut());
                    self.state.health.note_chunk(len, self.reader.stats);
                    // A checkpoint restarts the framer empty, so it must
                    // not be taken while the framer holds bytes, such as
                    // a cut frame in a corrupt file.
                    if let Some(replay) = source.replay()
                        && self.reader.pending_len() == 0
                    {
                        replay.offer_state(&self.state, self.reader.stats);
                    }
                    last_time = time;
                    dirty = true;
                }
                Ok(Chunk::Idle) => {}
                Ok(Chunk::Restart) => {
                    match source.replay().and_then(|replay| replay.take_checkpoint()) {
                        Some(checkpoint) => {
                            self.state = checkpoint.state;
                            self.reader = FrameReader::at_offset(checkpoint.offset);
                            self.reader.stats = checkpoint.framer;
                            last_time = checkpoint.time;
                        }
                        None => {
                            self.state = ReceiverState::default();
                            self.reader = FrameReader::default();
                            last_time = StreamTime::ZERO;
                        }
                    }
                    self.link.state = LinkState::Open;
                    dirty = true;
                }
                Ok(Chunk::End) => {
                    let mut io = SourceIo(source.as_mut());
                    self.reader.finish(|frame| {
                        let recorder = self.recorder.as_mut();
                        let (state, tasks, runs) =
                            (&mut self.state, &mut self.tasks, &mut self.runs);
                        apply_frame(state, tasks, runs, recorder, &mut io, last_time, &frame);
                    });
                    self.state.health.note_chunk(0, self.reader.stats);
                    self.link.state = LinkState::Ended;
                    last_publish = None;
                    dirty = true;
                }
                Err(error) if self.config.source.is_live() => {
                    self.link.state = LinkState::Reconnecting(error.to_string());
                    self.runs
                        .on_link_lost(&error.to_string(), self.recorder.as_mut());
                    self.publish(None);
                    let Some((reopened, waiting)) = self.reopen(source) else {
                        return;
                    };
                    source = reopened;
                    self.link.state = LinkState::Open;
                    self.runs.on_link_back(self.recorder.as_mut());
                    for command in waiting {
                        self.handle(command, source.as_mut());
                    }
                    dirty = true;
                }
                Err(error) => {
                    self.link.state = LinkState::Failed(error.to_string());
                    self.publish(source.replay().map(|replay| replay.status()));
                    return;
                }
            }

            if self.tasks.on_tick(&mut SourceIo(source.as_mut())) {
                self.runs
                    .on_tasks(&self.tasks.reports, self.recorder.as_mut());
                dirty = true;
            }
            let interval = self.config.snapshot_interval;
            if dirty && last_publish.is_none_or(|at| at.elapsed() >= interval) {
                self.publish(source.replay().map(|replay| replay.status()));
                last_publish = Some(Instant::now());
                dirty = false;
            }
        }
    }

    fn handle(&mut self, command: Command, source: &mut dyn ByteSource) {
        match command {
            Command::StartRecording(path) => self.start_recording(&path),
            Command::StopRecording => self.recorder = None,
            Command::Send(bytes) => {
                self.link.send_error = source.write(&bytes).err().map(|error| error.to_string());
            }
            Command::Run(task) => {
                self.tasks.push(task, &mut SourceIo(source));
                self.runs
                    .on_tasks(&self.tasks.reports, self.recorder.as_mut());
            }
            Command::Replay(command) => {
                if let Some(replay) = source.replay() {
                    replay.control(command);
                }
            }
        }
    }

    /// Closes the dropped source and opens it again. The recording commands
    /// act at once; the others wait for the link and are returned with the
    /// new source. None when the handle is gone.
    fn reopen(
        &mut self,
        dropped: Box<dyn ByteSource>,
    ) -> Option<(Box<dyn ByteSource>, Vec<Command>)> {
        // A serial port opens only once at a time on Windows.
        drop(dropped);
        let mut waiting = Vec::new();
        let mut present_since = Instant::now();
        loop {
            match self.commands.recv_timeout(REOPEN_INTERVAL) {
                Ok(Command::StartRecording(path)) => self.start_recording(&path),
                Ok(Command::StopRecording) => self.recorder = None,
                Ok(command) => waiting.push(command),
                Err(RecvTimeoutError::Disconnected) => return None,
                Err(RecvTimeoutError::Timeout) => {
                    let present = match &self.config.source {
                        SourceSpec::Serial { port, .. } => source::serial::is_present(port),
                        _ => true,
                    };
                    if !present {
                        present_since = Instant::now();
                    } else if present_since.elapsed() >= SETTLE
                        && let Ok(source) = source::open(&self.config.source)
                    {
                        return Some((source, waiting));
                    }
                }
            }
            self.publish(None);
        }
    }

    fn start_recording(&mut self, path: &Path) {
        if self.recorder.is_some() {
            return;
        }
        match Recorder::create(path, self.state.health.header.frames()) {
            Ok(mut recorder) => {
                let model = self.state.device.module().map(str::to_owned);
                recorder.note(&Note::RecordStart { model });
                self.recorder = Some(recorder);
                self.link.recording_error = None;
            }
            Err(error) => {
                self.link.recording_error =
                    Some(format!("Cannot record to {}: {error}", path.display()));
            }
        }
    }

    fn record(&mut self, bytes: &[u8], time: StreamTime) {
        let Some(recorder) = &mut self.recorder else {
            return;
        };
        match recorder.write(bytes, time) {
            Ok(()) => {
                if let Some(problem) = recorder.take_problem() {
                    self.link.recording_error = Some(problem);
                }
            }
            Err(error) => {
                self.link.recording_error = Some(format!("The recording stopped: {error}"));
                self.recorder = None;
            }
        }
    }

    fn publish(&mut self, replay: Option<ReplayStatus>) {
        self.seq += 1;
        self.link.replay = replay;
        self.link.task = self.tasks.reports.last().cloned();
        self.link.tasks = self.tasks.reports.clone();
        self.link.runs = self.runs.runs.clone();
        self.link.recording = self.recorder.as_ref().map(|recorder| RecordingStatus {
            path: recorder.path().to_owned(),
            bytes: recorder.written(),
        });
        let snapshot = Snapshot {
            seq: self.seq,
            state: self.state.clone(),
            link: self.link.clone(),
        };
        *self.latest.lock().unwrap_or_else(PoisonError::into_inner) = Arc::new(snapshot);
        (self.on_snapshot)();
    }
}

fn apply_frame(
    state: &mut ReceiverState,
    tasks: &mut TaskRunner,
    runs: &mut RunTracker,
    recorder: Option<&mut Recorder>,
    io: &mut dyn LinkIo,
    time: StreamTime,
    frame: &Frame,
) {
    // The decoders and the stores are the code of the feature slices. A
    // panic in one of them must not stop this thread, because this thread
    // also writes the recording. The frame is then lost for the views only.
    let decoded = panic::catch_unwind(AssertUnwindSafe(|| {
        let msg = msg::decode(frame);
        state.apply(&FrameCx {
            time,
            frame,
            msg: &msg,
        });
        msg
    }));
    let Ok(msg) = decoded else {
        state.health.panics += 1;
        return;
    };
    let cx = FrameCx {
        time,
        frame,
        msg: &msg,
    };
    tasks.on_frame(&cx, io);
    runs.on_frame(&cx, recorder);
}
