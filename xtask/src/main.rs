//! `cargo xtask proof`: proves on this computer that the app is fast and
//! shows what each panel looks like.
//!
//! It builds the release app, replays the run1 recordings as 4 receivers,
//! and writes `target/proof/<os>/`:
//!
//! - `report.md` and `report.json`: startup time, frame rate, and idle CPU,
//!   each with its target and PASS or FAIL, and the memory use.
//! - `panel-<name>.png`: a screenshot of each panel with 4 receivers.
//! - `bench-*.json`: the raw report of each run of the app.
//!
//! It also starts the release app as `ubloxide mcp`, the command of an
//! agent, and fails when the command does not answer on its pipes.
//!
//! The command fails when a target is not met. `.github/workflows/proof.yml`
//! runs it on Linux, macOS, and Windows.

mod screenshot;

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};

/// The package and binary name of the app.
const APP: &str = "ubloxide";

/// The 4 receivers of the proof. run1 has 3 recordings, so the first one
/// plays twice.
const RECORDINGS: [&str; 4] = [
    "testdata/run1/rx1_usbmodem11301.ubx",
    "testdata/run1/rx2_usbmodem21301.ubx",
    "testdata/run1/rx3_usbmodem21401.ubx",
    "testdata/run1/rx1_usbmodem11301.ubx",
];

/// The panels to capture, by their `--panel` name.
const PANELS: [&str; 10] = [
    "pvt", "sky", "signals", "raw", "security", "spectrum", "charts", "messages", "console",
    "health",
];

/// Compare of the sky plot: one pane for each receiver, in a 2×2 grid.
const COMPARE_ARGS: [&str; 3] = ["--panel", "sky", "--compare"];

/// The replay speed for the screenshots. The run1 receivers have no fix in
/// their first 80 s. At this speed the capture is about 150 s into the
/// recordings, where each receiver has a fix.
const SCREENSHOT_SPEED: &str = "40";

// The targets of the MVP.
const MAX_STARTUP_MS: f64 = 1000.0;
/// 60 fps, less 2% for the jitter of the measurement.
const MIN_FPS: f64 = 58.8;
// Memory has no target for now. The report shows it, so that a later
// optimization has a value to start from.
/// Percent of one core. The limit is wide on purpose: startup time and frame
/// rate are the targets that count for now. GPUI on Windows wakes one thread
/// at each display refresh also when the app draws nothing, which costs 3 to
/// 6% at 120 Hz.
const MAX_IDLE_CPU_PERCENT: f64 = 10.0;

const USAGE: &str = "\
Usage: cargo xtask proof [options]

  --seconds N     Length of the frame rate run (default 30)
  --speed N       Replay speed. The recordings are 1 Hz, so 10 gives 4
                  receivers at 10 Hz (default 10)
  --starts N      How many starts to time (default 5)
  --no-build      Use the release app that is already built
  --no-screenshots
  --report-only   Do not fail when a target is not met";

struct Args {
    seconds: f64,
    speed: f64,
    starts: usize,
    build: bool,
    screenshots: bool,
    report_only: bool,
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() != Some("proof") {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }
    let args = match parse(args) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match proof(&args) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) if args.report_only => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

fn parse(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut parsed = Args {
        seconds: 30.0,
        speed: 10.0,
        starts: 5,
        build: true,
        screenshots: true,
        report_only: false,
    };
    while let Some(arg) = args.next() {
        let mut number = || -> Result<f64, String> {
            let value = args.next().ok_or_else(|| format!("{arg} needs a value."))?;
            value
                .parse()
                .map_err(|_| format!("{arg} needs a number, not {value}."))
        };
        match arg.as_str() {
            "--seconds" => parsed.seconds = number()?,
            "--speed" => parsed.speed = number()?,
            "--starts" => parsed.starts = number()? as usize,
            "--no-build" => parsed.build = false,
            "--no-screenshots" => parsed.screenshots = false,
            "--report-only" => parsed.report_only = true,
            other => return Err(format!("{other} is not an option.")),
        }
    }
    Ok(parsed)
}

/// Returns true when all targets are met.
fn proof(args: &Args) -> Result<bool, String> {
    let root = workspace_root();
    let target_dir = target_dir(&root);
    let out = target_dir.join("proof").join(std::env::consts::OS);
    std::fs::create_dir_all(&out).map_err(|e| format!("Cannot create {}: {e}", out.display()))?;

    if args.build {
        step("Build the release app");
        run(Command::new(cargo())
            .args(["build", "--release", "-p", APP])
            .current_dir(&root))?;
    }
    let app = target_dir
        .join("release")
        .join(format!("{APP}{}", std::env::consts::EXE_SUFFIX));
    if !app.exists() {
        return Err(format!(
            "{} does not exist. Run without --no-build.",
            app.display()
        ));
    }
    // The release app on Windows has no console. An agent must still be
    // able to talk to it on pipes.
    step("Ask the agent command for its tools");
    let agent_tools = agent_tools(&app)?;
    println!("  `{APP} mcp` lists {agent_tools} tools");

    let recordings: Vec<PathBuf> = RECORDINGS.iter().map(|file| root.join(file)).collect();
    let speed = args.speed.to_string();
    let replay = |command: &mut Command| {
        command
            .args(&recordings)
            .args(["--loop", "--speed", &speed]);
    };

    step(&format!("Time {} starts with 4 receivers", args.starts));
    let mut startups = Vec::new();
    for n in 1..=args.starts {
        let report = bench(
            &app,
            &out.join(format!("bench-start-{n}.json")),
            2.0,
            |command| {
                replay(command);
            },
        )?;
        let startup = number(&report, &["startup_ms"])?;
        let link = number(&report, &["agent_link_start_ms"])?;
        println!("  start {n}: {startup:.0} ms, of which the agent link {link:.1} ms");
        startups.push((startup, link));
    }
    startups.sort_by(|a, b| a.0.total_cmp(&b.0));
    // The start of the agent link in each start, in the order of `startups`.
    let (startups, link_starts): (Vec<f64>, Vec<f64>) = startups.into_iter().unzip();

    step(&format!(
        "Measure frames for {} s with 4 receivers at speed {}",
        args.seconds, speed
    ));
    let load = bench(
        &app,
        &out.join("bench-load.json"),
        args.seconds,
        |command| {
            replay(command);
        },
    )?;

    // The worst common case of the split panes: the sky plots of all 4
    // receivers on screen at once, so 4 panels draw in each frame.
    step(&format!(
        "Measure frames for {} s with the sky plots of 4 receivers side by side",
        args.seconds
    ));
    let compare = bench(
        &app,
        &out.join("bench-compare.json"),
        args.seconds,
        |command| {
            replay(command);
            command.args(COMPARE_ARGS);
        },
    )?;

    step("Measure the idle app for 10 s");
    let idle = bench(&app, &out.join("bench-idle.json"), 10.0, |command| {
        command.arg("--bench-idle");
    })?;

    let mut screenshots = Vec::new();
    if args.screenshots {
        step("Capture each panel");
        for panel in PANELS {
            let file = out.join(format!("panel-{panel}.png"));
            let mut command = Command::new(&app);
            command
                .args(&recordings)
                .args(["--speed", SCREENSHOT_SPEED, "--panel", panel]);
            match screenshot::of_app(command, &file, Duration::from_secs(4)) {
                Ok(()) => {
                    println!("  {}", file.display());
                    screenshots.push(file);
                }
                Err(message) => println!("  {panel}: no screenshot: {message}"),
            }
        }
        let file = out.join("panel-compare-sky.png");
        let mut command = Command::new(&app);
        command
            .args(&recordings)
            .args(["--speed", SCREENSHOT_SPEED])
            .args(COMPARE_ARGS);
        match screenshot::of_app(command, &file, Duration::from_secs(4)) {
            Ok(()) => {
                println!("  {}", file.display());
                screenshots.push(file);
            }
            Err(message) => println!("  compare: no screenshot: {message}"),
        }
    }

    let checks = [
        check(
            "Startup, slowest of the starts",
            startups.last().copied().unwrap_or(f64::NAN),
            "ms",
            Limit::AtMost(MAX_STARTUP_MS),
        ),
        check(
            "Frame rate with 4 receivers",
            number(&load, &["frames", "fps"])?,
            "fps",
            Limit::AtLeast(MIN_FPS),
        ),
        check(
            "Frame rate with 4 sky plots side by side",
            number(&compare, &["frames", "fps"])?,
            "fps",
            Limit::AtLeast(MIN_FPS),
        ),
        check(
            "CPU when idle, mean",
            number(&idle, &["cpu_percent", "mean"])?,
            "% of one core",
            Limit::AtMost(MAX_IDLE_CPU_PERCENT),
        ),
    ];
    let all_pass = checks.iter().all(|check| check.pass);

    let report = json!({
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "display": load["display"],
        "all_pass": all_pass,
        "checks": checks.iter().map(Check::json).collect::<Vec<_>>(),
        "startup_ms": startups,
        "agent_link_start_ms": link_starts,
        "agent_tools": agent_tools,
        "load": load,
        "compare": compare,
        "idle": idle,
        "screenshots": screenshots.iter().map(|f| f.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>(),
    });
    write(&out.join("report.json"), &format!("{report:#}\n"))?;
    let mut markdown = markdown(
        &checks,
        &startups,
        &load,
        &compare,
        &idle,
        &screenshots,
        args,
    );
    let link_starts: Vec<String> = link_starts.iter().map(|ms| format!("{ms:.1}")).collect();
    markdown.push_str(&format!(
        "\nAgent link: its start took {} ms of these starts, in the same order. It is in the \
         startup time, and its thread is in the idle CPU.\n\nAgent command: `{APP} mcp` answered \
         on its pipes with {agent_tools} tools and ended when its input closed.\n",
        link_starts.join(", ")
    ));
    write(&out.join("report.md"), &markdown)?;
    println!("\n{markdown}\nReport: {}", out.join("report.md").display());
    Ok(all_pass)
}

/// Runs the app with `--bench` and returns its report.
fn bench(
    app: &Path,
    out: &Path,
    seconds: f64,
    configure: impl FnOnce(&mut Command),
) -> Result<Value, String> {
    let _ = std::fs::remove_file(out);
    let mut command = Command::new(app);
    configure(&mut command);
    command
        .args(["--bench", &seconds.to_string(), "--bench-out"])
        .arg(out);
    run(&mut command)?;
    let text = std::fs::read_to_string(out)
        .map_err(|e| format!("The app wrote no report to {}: {e}", out.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{} is not JSON: {e}", out.display()))
}

/// Starts the app as `ubloxide mcp`, as an agent does, and returns how many
/// tools it lists. The command must open no window and must end when its
/// input closes.
fn agent_tools(app: &Path) -> Result<usize, String> {
    let failed = |why: String| format!("`{APP} mcp` {why}");
    let mut child = Command::new(app)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| failed(format!("did not start: {e}")))?;
    let requests = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "xtask", "version": "1"},
        }}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    ];
    let mut stdin = child.stdin.take().expect("piped");
    for request in requests {
        writeln!(stdin, "{request}").map_err(|e| failed(format!("did not read: {e}")))?;
    }
    drop(stdin);

    let mut stdout = child.stdout.take().expect("piped");
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stdout.read_to_string(&mut text);
        let _ = sender.send(text);
    });
    let Ok(text) = receiver.recv_timeout(Duration::from_secs(30)) else {
        let _ = child.kill();
        return Err(failed("did not end after its input closed.".to_owned()));
    };
    let status = child.wait().map_err(|e| failed(format!("failed: {e}")))?;
    if !status.success() {
        return Err(failed(format!("ended with {status}.")));
    }
    let answers: Vec<Value> = text
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()
        .map_err(|e| failed(format!("wrote a line that is not JSON ({e}): {text}")))?;
    answers
        .iter()
        .find(|answer| answer["id"] == 2)
        .and_then(|answer| answer["result"]["tools"].as_array())
        .map(Vec::len)
        .filter(|count| *count > 0)
        .ok_or_else(|| failed(format!("listed no tools: {text}")))
}

enum Limit {
    AtMost(f64),
    AtLeast(f64),
}

struct Check {
    name: &'static str,
    value: f64,
    unit: &'static str,
    limit: Limit,
    pass: bool,
}

fn check(name: &'static str, value: f64, unit: &'static str, limit: Limit) -> Check {
    // A value that is not a number fails both comparisons.
    let pass = match limit {
        Limit::AtMost(most) => value <= most,
        Limit::AtLeast(least) => value >= least,
    };
    Check {
        name,
        value,
        unit,
        limit,
        pass,
    }
}

impl Check {
    fn target(&self) -> String {
        match self.limit {
            Limit::AtMost(most) => format!("at most {most}"),
            Limit::AtLeast(least) => format!("at least {least}"),
        }
    }

    fn json(&self) -> Value {
        json!({ "name": self.name, "value": self.value, "unit": self.unit,
                "target": self.target(), "pass": self.pass })
    }
}

fn markdown(
    checks: &[Check],
    startups: &[f64],
    load: &Value,
    compare: &Value,
    idle: &Value,
    screenshots: &[PathBuf],
    args: &Args,
) -> String {
    let mut text = format!(
        "# ubloxide proof on {} ({})\n\n",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    let display = &load["display"];
    text.push_str(&format!(
        "Display: {} x {} px, scale {}, refresh {} Hz. GPU: {} (software: {}).\n\n",
        display["width_px"],
        display["height_px"],
        display["scale_factor"],
        display["refresh_hz"],
        display["gpu"],
        display["software_gpu"],
    ));
    text.push_str("| Check | Measured | Target | Result |\n|---|---|---|---|\n");
    for check in checks {
        text.push_str(&format!(
            "| {} | {:.1} {} | {} | {} |\n",
            check.name,
            check.value,
            check.unit,
            check.target(),
            if check.pass { "PASS" } else { "FAIL" }
        ));
    }
    let starts: Vec<String> = startups.iter().map(|ms| format!("{ms:.0}")).collect();
    text.push_str(&format!(
        "\nStarts, in ms, fastest first: {}.\n",
        starts.join(", ")
    ));

    let frames = &load["frames"];
    let not_active = [load, compare]
        .iter()
        .map(|run| {
            run["frames"]["while_window_not_active"]
                .as_u64()
                .unwrap_or(0)
        })
        .sum::<u64>();
    if not_active > 0 {
        text.push_str(&format!(
            "\n**The frame rate is not valid.** The window was not the active window for \
             {not_active} frames, and GPUI limits such a window to 30 frames per second. Keep the \
             window in front during the run. On Linux with Xvfb, run a window manager, such as \
             openbox.\n"
        ));
    }
    text.push_str(&format!(
        "\nFrame rate run: {} s, 4 receivers at replay speed {}. Each frame draws the whole \
         window again.\n\n- Frames after warm-up: {}\n- Time between frames, ms: p50 {:.1}, \
         p95 {:.1}, p99 {:.1}, max {:.1}\n- Frames later than 33 ms: {}\n- CPU: {:.0}% of one \
         core (mean)\n- Memory: peak {:.0} MB, {:.0} MB at the end (no target)\n",
        args.seconds,
        args.speed,
        frames["after_warm_up"],
        frames["interval_ms"]["p50"].as_f64().unwrap_or(f64::NAN),
        frames["interval_ms"]["p95"].as_f64().unwrap_or(f64::NAN),
        frames["interval_ms"]["p99"].as_f64().unwrap_or(f64::NAN),
        frames["interval_ms"]["max"].as_f64().unwrap_or(f64::NAN),
        frames["slower_than_33ms"],
        load["cpu_percent"]["mean"].as_f64().unwrap_or(f64::NAN),
        load["memory_mb"]["peak"].as_f64().unwrap_or(f64::NAN),
        load["memory_mb"]["end"].as_f64().unwrap_or(f64::NAN),
    ));
    let compare_frames = &compare["frames"];
    text.push_str(&format!(
        "\nCompare run: the same, with the sky plots of the 4 receivers in a 2×2 grid, so 4 \
         panels draw in each frame.\n\n- Frames after warm-up: {}\n- Time between frames, ms: \
         p50 {:.1}, p95 {:.1}, p99 {:.1}, max {:.1}\n- Frames later than 33 ms: {}\n- CPU: \
         {:.0}% of one core (mean)\n",
        compare_frames["after_warm_up"],
        compare_frames["interval_ms"]["p50"]
            .as_f64()
            .unwrap_or(f64::NAN),
        compare_frames["interval_ms"]["p95"]
            .as_f64()
            .unwrap_or(f64::NAN),
        compare_frames["interval_ms"]["p99"]
            .as_f64()
            .unwrap_or(f64::NAN),
        compare_frames["interval_ms"]["max"]
            .as_f64()
            .unwrap_or(f64::NAN),
        compare_frames["slower_than_33ms"],
        compare["cpu_percent"]["mean"].as_f64().unwrap_or(f64::NAN),
    ));
    text.push_str("\n| Receiver | Link | Bytes | UBX messages | Bad checksums | Snapshots |\n|---|---|---|---|---|---|\n");
    for receiver in load["receivers"].as_array().into_iter().flatten() {
        text.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} |\n",
            receiver["label"].as_str().unwrap_or("?"),
            receiver["link"].as_str().unwrap_or("?"),
            receiver["bytes"],
            receiver["ubx_frames"],
            receiver["bad_checksums"],
            receiver["snapshots"],
        ));
    }
    text.push_str(&format!(
        "\nIdle run: 10 s with no receiver. Frames drawn: {}. Memory: {:.0} MB.\n",
        idle["frames"]["total"],
        idle["memory_mb"]["end"].as_f64().unwrap_or(f64::NAN),
    ));
    if !screenshots.is_empty() {
        text.push_str("\n## Panels\n\n");
        for file in screenshots {
            let name = file.file_name().unwrap().to_string_lossy();
            text.push_str(&format!("![{name}]({name})\n\n"));
        }
    }
    text
}

fn number(report: &Value, path: &[&str]) -> Result<f64, String> {
    let value = path.iter().fold(report, |value, key| &value[*key]);
    value
        .as_f64()
        .ok_or_else(|| format!("The report has no number at {}.", path.join(".")))
}

fn step(name: &str) {
    println!("\n== {name}");
}

fn run(command: &mut Command) -> Result<(), String> {
    let status = command
        .stdin(Stdio::null())
        .status()
        .map_err(|e| format!("Cannot start {:?}: {e}", command.get_program()))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{:?} ended with {status}.", command.get_program()))
    }
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    std::fs::write(path, text).map_err(|e| format!("Cannot write {}: {e}", path.display()))
}

fn cargo() -> String {
    std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned())
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask is in the workspace")
        .to_owned()
}

fn target_dir(root: &Path) -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), PathBuf::from)
}
