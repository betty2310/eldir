//! Measures the running app: startup time, frame rate, memory, and CPU.
//!
//! `ubloxide --bench SECONDS` runs the normal app with the normal window,
//! measures it from the inside, writes a JSON report, and quits.
//! `cargo xtask proof` runs it with 4 receivers and checks the report
//! against the targets.
//!
//! While it measures, the window asks for a new frame at each display
//! refresh, and each frame draws the whole window again. This is the worst
//! case: the normal app draws only when a receiver has news. With
//! `--bench-idle` the window does not ask for frames, so the report shows
//! what the app does when it has nothing to draw.
//!
//! GPUI limits a window that is not the active window to 30 frames per
//! second, to save power. The measurement asks the system to put the window
//! in front, and the report counts the frames that were drawn while it was
//! not active. A frame rate with such frames is not valid.

mod stats;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::*;
use serde_json::{Value, json};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};

use crate::app::Workspace;

/// Frames in this time after the first frame are not in the frame
/// statistics. GPUI compiles shaders and fills the glyph atlas then.
const WARM_UP: Duration = Duration::from_secs(1);
const SAMPLE_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, PartialEq)]
pub struct BenchOptions {
    pub seconds: f64,
    pub out: Option<PathBuf>,
    pub idle: bool,
}

#[derive(Clone, Copy)]
struct Frame {
    /// When the frame was on its way to the screen.
    at: Instant,
    /// The window was the active window of the system.
    window_active: bool,
}

#[derive(Default)]
struct FrameLog {
    frames: Vec<Frame>,
    /// The display and the GPU, read at the first frame.
    display: Option<Value>,
}

pub struct Bench {
    idle: bool,
    asked_for_front: Cell<bool>,
    log: Rc<RefCell<FrameLog>>,
    _run: Task<()>,
}

impl Bench {
    pub fn start(
        options: BenchOptions,
        process_start: Instant,
        cx: &mut Context<Workspace>,
    ) -> Self {
        let log = Rc::new(RefCell::new(FrameLog::default()));
        let idle = options.idle;
        let run = cx.spawn({
            let log = log.clone();
            async move |workspace, cx| {
                let report = measure(&options, process_start, &log, &workspace, cx).await;
                let text = format!("{report:#}\n");
                match &options.out {
                    Some(path) => {
                        if let Err(error) = std::fs::write(path, &text) {
                            eprintln!("Cannot write {}: {error}", path.display());
                        }
                    }
                    None => print!("{text}"),
                }
                cx.update(|cx| cx.quit());
            }
        });
        Self {
            idle,
            asked_for_front: Cell::new(false),
            log,
            _run: run,
        }
    }

    /// Called from the render of the root view, so that each drawn frame is
    /// in the log.
    pub fn on_render(&self, window: &mut Window, cx: &App) {
        if !self.asked_for_front.replace(true) {
            cx.activate(true);
            window.activate_window();
        }
        let log = self.log.clone();
        window.on_next_frame(move |window, cx| {
            let mut log = log.borrow_mut();
            log.frames.push(Frame {
                at: Instant::now(),
                window_active: window.is_window_active(),
            });
            if log.display.is_none() {
                let gpu = window.gpu_specs();
                log.display = Some(json!({
                    "refresh_hz": window.refresh_interval(cx).map(|t| 1.0 / t.as_secs_f64()),
                    "scale_factor": window.scale_factor(),
                    "width_px": f32::from(window.viewport_size().width),
                    "height_px": f32::from(window.viewport_size().height),
                    // GPUI reports the GPU only on Linux.
                    "gpu": gpu.as_ref().map(|gpu| gpu.device_name.clone()),
                    "gpu_driver": gpu.as_ref().map(|gpu| gpu.driver_name.clone()),
                    "software_gpu": gpu.as_ref().map(|gpu| gpu.is_software_emulated),
                }));
            }
        });
        if !self.idle {
            window.request_animation_frame();
        }
    }
}

async fn measure(
    options: &BenchOptions,
    process_start: Instant,
    log: &Rc<RefCell<FrameLog>>,
    workspace: &WeakEntity<Workspace>,
    cx: &mut AsyncApp,
) -> Value {
    let pid = sysinfo::get_current_pid().ok();
    // The CPU use is the mean from here to the end of the measurement. It
    // has its own `System`, because each refresh of a process starts a new
    // CPU interval for that process. sysinfo computes the CPU use on Linux
    // only when it refreshes all processes. On macOS it needs one refresh
    // to find the process and one more to take its first CPU time.
    let mut cpu_system = System::new();
    let cpu_only = ProcessRefreshKind::new().with_cpu();
    cpu_system.refresh_processes_specifics(ProcessesToUpdate::All, cpu_only);
    cpu_system.refresh_processes_specifics(ProcessesToUpdate::All, cpu_only);
    let mut system = System::new();
    let mut memory_mb = Vec::new();
    let measure_start = Instant::now();
    let length = Duration::from_secs_f64(options.seconds);

    while measure_start.elapsed() < length {
        cx.background_executor().timer(SAMPLE_INTERVAL).await;
        let Some(pid) = pid else {
            continue;
        };
        let memory_only = ProcessRefreshKind::new().with_memory();
        system.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), memory_only);
        if let Some(process) = system.process(pid) {
            memory_mb.push(process.memory() as f64 / 1e6);
        }
    }
    cpu_system.refresh_processes_specifics(ProcessesToUpdate::All, cpu_only);
    let cpu_percent = pid
        .and_then(|pid| cpu_system.process(pid))
        .map(|process| f64::from(process.cpu_usage()));

    let log = log.borrow();
    let first_frame = log.frames.first().map(|frame| frame.at);
    let steady: Vec<Frame> = log
        .frames
        .iter()
        .copied()
        .filter(|frame| first_frame.is_some_and(|first| frame.at >= first + WARM_UP))
        .collect();
    let intervals_ms: Vec<f64> = steady
        .windows(2)
        .map(|pair| (pair[1].at - pair[0].at).as_secs_f64() * 1000.0)
        .collect();
    let steady_seconds = match (steady.first(), steady.last()) {
        (Some(first), Some(last)) => (last.at - first.at).as_secs_f64(),
        _ => 0.0,
    };

    let receivers = workspace
        .update(cx, |workspace, cx| {
            let receivers = workspace.receivers();
            receivers
                .iter()
                .map(|receiver| receiver_report(receiver.read(cx)))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let agent_link_start = cx.update(|cx| crate::agent::start_cost(cx));

    json!({
        "app_version": env!("CARGO_PKG_VERSION"),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "debug_build": cfg!(debug_assertions),
        "idle": options.idle,
        "seconds": options.seconds,
        "display": log.display,
        // From the first statement of `main` to the first frame.
        "startup_ms": first_frame.map(|at| (at - process_start).as_secs_f64() * 1000.0),
        // The part of the startup that started the agent link.
        "agent_link_start_ms": agent_link_start.map(|cost| cost.as_secs_f64() * 1000.0),
        "frames": {
            "total": log.frames.len(),
            "after_warm_up": steady.len(),
            // GPUI limits these frames to 30 per second.
            "while_window_not_active": steady.iter().filter(|frame| !frame.window_active).count(),
            "fps": if steady_seconds > 0.0 { intervals_ms.len() as f64 / steady_seconds } else { 0.0 },
            "interval_ms": {
                "p50": stats::percentile(&intervals_ms, 50.0),
                "p95": stats::percentile(&intervals_ms, 95.0),
                "p99": stats::percentile(&intervals_ms, 99.0),
                "max": stats::percentile(&intervals_ms, 100.0),
            },
            // A frame that came later than two refreshes of a 60 Hz display.
            "slower_than_33ms": intervals_ms.iter().filter(|ms| **ms > 33.4).count(),
        },
        "memory_mb": {
            "peak": stats::percentile(&memory_mb, 100.0),
            "end": memory_mb.last(),
        },
        // The mean of the measurement. 100 is one CPU core in full use.
        "cpu_percent": { "mean": cpu_percent },
        "receivers": receivers,
    })
}

fn receiver_report(receiver: &crate::app::receiver::Receiver) -> Value {
    let snapshot = receiver.snapshot();
    let health = &snapshot.state.health;
    json!({
        "label": receiver.label().to_string(),
        "link": format!("{:?}", snapshot.link.state),
        "bytes": health.bytes,
        "ubx_frames": health.ubx_frames,
        "bad_checksums": health.framer.bad_checksums,
        "message_types": snapshot.state.messages.iter().len(),
        "snapshots": snapshot.seq,
    })
}
