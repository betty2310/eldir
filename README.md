# Eldir

![Eldir: an oil-painted GNSS antenna on a sunlit meadow beneath orbiting satellites](docs/design/banner.png)

A GNSS viewer and UBX recorder for u-blox ZED-F9P and ZED-F9K receivers. It
shows live signal, PVT, and jamming and spoofing state, with one tab per
receiver. It is written in Rust with
[GPUI](https://github.com/zed-industries/gpui) and
[gpui-component](https://longbridge.github.io/gpui-component/), and runs on
macOS (Apple Silicon), Linux, and Windows.

## The name

Say it *EL-deer*, /ˈɛl.dir/:

- **EL** has the stress and a short *e*, as in *elf*.
- **dir** sounds as *deer*, not as *der*. In Elvish, *i* is always *ee*.
- **r** is lightly rolled or tapped, as in Tolkien's Elvish, or soft, as in
  everyday English.

The brand artwork lives in [`docs/design`](docs/design): an impasto oil-painted
GNSS field scene — a survey antenna dome on a tripod, a field receiver on a
sunlit meadow, and satellites arcing overhead — as the README banner
(`banner.png`) and the default 1024 px dark and light app icons (`app-icon.png`
and `app-icon-light.png`). The classic pixel-art icon set is kept in
[`docs/design/pixel`](docs/design/pixel) as an optional style.

## Why we build it

Our team researches how to protect GNSS signals and data. For F9 receivers,
the only u-blox tool is classic u-center. It runs only on Windows and needs one
window per receiver. u-center 2 does not support F9. Eldir records and
monitors 3 to 4 receivers in one window, on any desktop OS.

## Status

The architecture is in place, and each feature is a working stub. The app
opens one tab for each receiver, replays `.ubx` files, has sources for serial
ports and TCP sockets, and records raw bytes to disk before it parses them.
The serial source is not tested with a receiver yet. `docs/ARCHITECTURE.md` says how the parts fit. The MVP plan:

- **Record everything.** Connect over USB or UART, turn on all UBX and NMEA
  messages with one click, and write plain `.ubx` files that u-center and
  PyGPSClient can open. One Record button records all receivers.
- **Start fresh between runs.** A cold, warm, or hot start of one live
  receiver or of all of them. The app reconnects after the restart, and the
  Restarts and TTFF view lists the time to first fix of each restart, with
  the median and range for each start type. It also shows whether each cold
  start was fresh: no satellite with ephemeris or almanac in the first
  NAV-SAT, unknown leap seconds in the first RXM-RAWX, and a first fix
  after 10 s or more. Turn on "Cold start first" in the menu next to
  Record, and Record sends a cold start to each receiver once its file is
  open, so each file starts from a fresh receiver. You do not need to
  unplug the receivers between runs.
- **A timeline of each session.** Each recording folder holds
  `timeline.jsonl` next to the `.ubx` files: one line for each recording
  start and stop, restart, first fix, and start check, with the byte
  offset in each `.ubx` file, so scripts can cut a recording into runs. A
  replay marks each restart (C, W, H) and its time to first fix on the
  timeline. In an older recording without the file, it finds the restarts
  from NAV-STATUS and marks them R.
- **Live views that also play files.** Message monitor, PVT panel, motion,
  sky plot, C/N0 per signal, raw measurements (RXM-RAWX), signal security
  (SEC-SIG, SEC-SIGLOG, MON-RF), spectrum (MON-SPAN), time charts, and a
  replay timeline.
- **See if the position is static or moves, with no map.** The Motion view
  compares the position with the Doppler velocity. It says "Moving" when the
  velocity shows it, "Drifting" when the position moves but the velocity says
  still, and "Jumped" after a large step that the velocity does not explain.
  It also shows how far the position wanders from its mean or from a point
  that you set.
- **One tab per receiver,** with a bar that shows the fix, RTK, jamming,
  spoofing, and recording state of every receiver.
- **An agent can inspect and operate the receivers.** `eldir mcp` is an
  MCP server for agents such as Amp and Claude Code. See "Agents" below.

## Agents

An agent can read the receivers that are open in the app: live receivers
and replays. It reads what the views show. When you allow it, an agent can
also connect receivers, turn on their messages, record, and restart them.

1. Start Eldir.
2. Open Settings. The Agents section has one line for Amp and one for
   Claude Code. Copy the line of your agent and run it in a terminal one
   time. It looks like this, with the path of the app on your computer:

   ```sh
   amp mcp add eldir -- /path/to/eldir mcp
   ```

   For another agent, copy the JSON and put it in the MCP config of the
   agent.
3. Open your receivers, then ask the agent, for example "What is each
   receiver doing now?"

| Tool | What the agent gets |
|---|---|
| `list_receivers` | One line for each open receiver: link, fix, satellites, accuracy, jamming, spoofing, recording. |
| `receiver_status` | The full state of one receiver: fix, position, time, firmware, signal summary, security, recording, last restart, and link health. |
| `signals` | Each signal with its C/N0, its use in the solution, and the direction of its satellite. |
| `security_status` | Jamming and spoofing: SEC-SIG, SEC-SIGLOG, NAV-STATUS, MON-RF, and each change of level. |
| `messages` | The message types that arrive, with their rates. |
| `read_message` | The decoded fields of the newest frames of one message type. |
| `history` | A value over time, such as the horizontal accuracy, the C/N0, or the AGC. |
| `events` | The replay timeline: fix changes, jamming and spoofing changes, restarts, and first fixes. |
| `recordings` | The session folders on disk, and the timeline of one session. |
| `list_ports` | The serial ports of the computer, and which of them are u-blox USB ports. |

These tools only read. The tools below are actions. They are off until you
set Settings > Agents > Actions:

- **Off** (the default): each action call fails, and its result tells the
  agent how you turn the actions on.
- **Ask me:** the app asks you to allow each action, with what it changes.
  The call waits 60 seconds for your answer. No answer is a refusal.
- **Allow:** actions run with no question until the app closes. The next
  start of the app is "Ask me" again. Use it for a test series that runs
  alone, such as 20 cold starts to measure the time to first fix.

| Action | What it does in the app |
|---|---|
| `connect_receiver` | Opens each u-blox USB port (`all`), one serial port, or a TCP address, each in a new tab. It opens no file. |
| `set_messages` | Turns on all UBX and NMEA messages of one live receiver, or restores its earlier outputs. |
| `start_recording`, `stop_recording` | One recording session for all live receivers, as the Record button. |
| `restart_receiver` | A cold, warm, or hot start of one live receiver or of all of them. |

The window shows each action as if you did it: the new tab, the recording
strip, the restart in the status bar, and a toast "Agent action". So you
can ask an agent "open all receivers and tell me their state" and use the
window as before.

The window also shows which agents are connected. When an agent connects,
a toast "Agent connected" gives its name and what the Actions setting lets
it do. While an agent stays connected, the status bar shows its name, or
the number of agents with their names in the tooltip. The name is what the
agent says about itself. An agent that started before the app shows with
its next request.

The agent starts `eldir mcp`, which opens no window. This command talks
to the running app on `127.0.0.1` with a token that the app writes to
`agent.json` in its config folder, where only you can read it. No other
computer can connect, and a web page cannot call the link. The switch in
Settings > Agents closes the port. While no agent calls, the link uses no
CPU.

## Layout

| Path | What it holds |
|---|---|
| `crates/eldir` | The app. GPUI code lives only here: the window, one tab for each receiver, the panels, and the `--bench` mode. |
| `crates/gnss-core` | The framer (UBX, NMEA, RTCM), the message decoders, the stores of each feature, and the replay index. No IO and no UI code, so `cargo test` runs without a window. |
| `crates/gnss-link` | The sources (serial, TCP, file replay), the recorder, and the thread of each receiver. No UI code. |
| `crates/gnss-mcp` | The tools of an agent, the MCP server on stdin and stdout, and the local link that carries a tool call to the app. No UI code. |
| `xtask` | `cargo xtask proof` measures startup time, frame rate, memory, and idle CPU with 4 replayed receivers and captures each panel. |
| `docs/ARCHITECTURE.md` | How the parts fit, and which files each feature owns. |
| `testdata/run1` | Three 5-minute ZED-F9P recordings (1 Hz, GPS L1) from `betty2310/aoa-direction`, used by the tests and the proof. |

## GPUI version

`gpui-kit = "=0.13.0"` pins everything: GPUI (`gpui-pre 0.3.16`, a snapshot of
Zed commit `344bcda`) and the matching gpui-component. Code imports GPUI as
`gpui_kit::*` and components as `gpui_kit::component::*`. To upgrade, change
the one `gpui-kit` version and fix any API breaks. GPUI is pre-1.0.

## Build and run

`rust-toolchain.toml` pins the Rust version, and rustup installs it on the
first `cargo` command.

```sh
cargo run -p eldir
cargo run -p eldir -- testdata/run1/*.ubx --speed 10 --loop
cargo run -p eldir -- --help
cargo test --workspace
```

`cargo xtask proof` measures the release app with 4 replayed receivers and
writes `target/proof/<os>/report.md` with startup time, frame rate, memory,
idle CPU, and a screenshot of each panel. The targets are a start in less than
1 s, 60 frames per second (also with the sky plots of all 4 receivers side by
side), and at most 10% of one core when idle. Memory is
measured but has no target for now. Keep the app window in front during
the run: GPUI limits a window that is not active to 30 frames per second. On
Linux without a display, run it below `xvfb-run` with a window manager:

```sh
xvfb-run -a -s "-screen 0 1280x800x24" bash -c 'openbox & sleep 1; WAYLAND_DISPLAY= cargo xtask proof'
```

Platform needs:

- **macOS:** an Apple Silicon Mac and the Xcode command line tools. Shaders compile at startup, so the Metal toolchain is not needed.
- **Linux:** a Vulkan driver and these dev packages (Debian/Ubuntu names):
  `libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libx11-xcb-dev libxcb-xkb-dev libvulkan-dev libfontconfig-dev pkg-config clang`.
  Set `WAYLAND_DISPLAY=` to force X11.
- **Windows:** the MSVC Rust toolchain (`x86_64-pc-windows-msvc`) and Visual Studio Build Tools with the "Desktop development with C++" workload.

## Download and release

The [Releases](https://github.com/betty2310/eldir/releases) page has a
`.dmg` for macOS (Apple Silicon only), a `.zip` for Windows, and a
`.tar.gz` for Linux, with install steps. A version tag such as `v0.2.0`
builds and publishes them; `docs/RELEASE.md` says how.

## License

[Apache-2.0](LICENSE), the same license as GPUI and gpui-component.

u-blox, ZED-F9P, ZED-F9K, and u-center are trademarks of u-blox AG. This
project is not made or supported by u-blox.
