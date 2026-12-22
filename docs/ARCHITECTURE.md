# Architecture

Each receiver has one thread that runs the same pipeline for live data and
for files. The UI reads a copy of the receiver's state at most 20 times per
second. Each feature owns a small set of files, so features can be built at
the same time.

## Crates

| Crate | What it holds | Depends on |
|---|---|---|
| `crates/gnss-core` | Framer, message decoders, the stores of each feature, replay index. No IO, no UI. | nothing |
| `crates/gnss-link` | Sources (serial, TCP, file replay), recorder, the receiver thread, dialogues with a receiver. No UI. | `gnss-core`, `serialport` |
| `crates/gnss-mcp` | The tools an agent calls to inspect the open receivers, MCP on stdin and stdout, and the local link that carries a call to the app. No UI. | `gnss-core`, `gnss-link`, `serde_json`, `getrandom` |
| `crates/eldir` | The app. All GPUI code: window, sidebar, panes and tabs, panels, theme, and the `--bench` mode. Also the command `eldir mcp`, which opens no window. | the three above, `gpui-kit` |
| `xtask` | `cargo xtask proof`: measures the app and captures each panel. | `serde_json` |

## The pipeline of one receiver

```text
source            serial port, TCP socket, or file replay    gnss-link/src/source/
  -> recorder     raw bytes go to disk first                 gnss-link/src/recorder.rs
  -> framer       UBX, NMEA, RTCM frames with checksums      gnss-core/src/frame.rs
  -> decoder      one typed Message for each frame           gnss-core/src/msg/
  -> stores       what each feature shows                    gnss-core/src/state/
  -> snapshot     a copy of all stores, 20 per second        gnss-link/src/receiver.rs
  -> Receiver     GPUI entity, one cx.notify() per snapshot  eldir/src/app/receiver.rs
  -> panels       read the snapshot when they draw           eldir/src/panels/
```

- **The recorder is first.** The thread writes each chunk to the `.ubx` file
  before the framer sees it. The file has no buffer in the app. A side file
  `<name>.ubx.idx` holds the computer time of each chunk, so replay can seek
  and keep the recorded pace. The `.ubx` file stays plain.
- **A session has a timeline.** The session folder holds `timeline.jsonl`:
  one JSON line for each recording start and stop, each cold, warm, or hot
  start the app sent, the first fix after it, the start check that says
  whether the receiver kept navigation data, and each link drop that a
  reset did not cause. Each line has the length of its receiver's `.ubx`
  file at that moment, so scripts can cut the file into runs
  (`gnss-link/src/timeline.rs`). The replay scan takes the restarts and
  first fixes of a file from there, and finds other restarts from
  NAV-STATUS (`gnss-core/src/state/events.rs`).
- **Live and file are the same.** A file source gives the thread the raw
  bytes of one epoch when that epoch is due. All steps after the source do
  not know which source it is.
- **One clock.** `StreamTime` is the computer time of arrival (live) or the
  time from the side file or the epoch count (file). It is not the
  receiver's time, which jumps under an attack. run1 has such a jump of one
  day.
- **A live link opens again.** When a serial or TCP link drops, such as
  when the receiver restarts and its USB port enumerates again, the thread
  opens the source again once a serial port was present for 4 s without a
  gap: a ZED-F9P that is opened too soon after a restart stops its output.
  The recording goes on in the same file, and commands wait for the new
  link.
- **Dialogues run on the receiver thread.** A `LinkTask` sees each frame and
  can send bytes, such as "poll MON-VER and wait for the answer". The UI
  starts one with `Command::Run` and reads the result from the snapshot.

## How the UI gets data at a high message rate

The UI never gets one event for each message.

1. The receiver thread applies all frames to its own state. No lock, no
   channel for each frame.
2. At most each 50 ms it copies the state into one slot (`Arc<Snapshot>`).
   A new snapshot replaces the old one. A slow UI skips snapshots; no queue
   can grow. Histories are `Ring`s of shared chunks, so a copy is cheap.
3. It sends a wake signal on a channel that holds one item. Many snapshots
   between two frames are one wake.
4. The `Receiver` entity takes the newest snapshot and calls `cx.notify()`
   once. GPUI draws the views that observe it in the next frame. Only the
   panel on screen draws.

The cost for the UI is fixed: at most 20 updates per second for each
receiver, at any message rate.

## How an agent reads and operates a receiver

An agent reads the state that the UI reads, and nobody works for it.

```text
agent  <- MCP on stdio ->  `eldir mcp`  <- one JSON line ->  the app
                           (no window)    on 127.0.0.1      link thread -> tool -> Roster
```

1. The workspace keeps a `Roster`: the open receivers, each with a reader
   of its newest snapshot (`gnss-link/src/roster.rs`).
2. A tool takes the newest snapshot of a receiver, which copies one
   pointer, and makes its JSON result on the thread of the call
   (`gnss-mcp/src/tools/`). It sends nothing to a receiver. The receiver
   threads and the UI thread do no work for it.
3. The link listens on `127.0.0.1` only, on a port that the system chooses
   (`gnss-mcp/src/link.rs`). A call is one line of JSON and its answer is
   one line. A connection must send the token of the app first; for any
   other first line the link closes it and sends nothing. The link is not
   HTTP, so a web page cannot call it. Its threads sleep in the system
   until a connection comes, so it costs no CPU while no agent calls.
4. The app starts the link after its window opens and writes the port and
   a new token to `agent.json` in its config folder, which only the user
   can read (`eldir/src/agent.rs`, `gnss-mcp/src/agent_file.rs`). It
   removes the file when it quits or when the user turns the link off in
   Settings. A measurement run (`--bench`) starts the link too, so that the
   proof measures its cost, with its file in the temp folder.
5. An agent starts the app as `eldir mcp`. `main.rs` sees the argument
   before it starts GPUI, so the command opens no window. It speaks MCP on
   stdin and stdout (`gnss-mcp/src/stdio.rs`), and for each tool call it
   reads `agent.json` and sends the call through the link. It thus finds an
   app that started after it. When no app answers, the tool result tells
   the agent what the user must do.

An action of an agent (connect, set messages, record, restart) needs one
more step, because the app must run it on the UI thread.

1. The tool checks its arguments on the link thread and makes one `Action`
   (`gnss-mcp/src/tools/actions.rs`, `gnss-mcp/src/actions.rs`). A call that
   cannot work, such as a restart of a file replay, fails there.
2. The link thread sends the action to the workspace on a channel and
   waits for the answer (`eldir/src/agent.rs`). The task that takes it
   sleeps until an action comes, as the snapshot wake of a receiver does.
3. The workspace runs the function that the button of the user calls
   (`eldir/src/app/agent_actions.rs`), so the window shows the result
   with no extra code. With Agent actions set to "Ask me" it first shows a
   dialog with Allow and Deny; no answer in 60 seconds is a refusal. With
   "Off", the default, the call fails before it reaches the workspace.

The window shows which agents are connected, with no timer.

1. `eldir mcp` gets the name of the agent from MCP: `clientInfo` of the
   handshake, or of each request in the revision with no handshake
   (`gnss-mcp/src/stdio.rs`). The agent gives this text itself, so the app
   cleans it and only shows it (`gnss-mcp/src/presence.rs`).
2. The command sends the name to the app in one line after the token and
   holds that connection open (`Client` in `gnss-mcp/src/agent_file.rs`,
   `Session` in `gnss-mcp/src/link.rs`). Each start of the link has a new
   token, so the command sends the name again when the agent file changed.
3. The link reports the agent as connected until that connection closes:
   the command ended, or the link closed. The thread of the connection
   sleeps in the system until then.
4. The report goes to the workspace on the channel of the actions. The
   workspace shows a toast "Agent connected" and a mark in the status bar
   while an agent is connected (`eldir/src/app/agent_actions.rs`).

A tool result is compact JSON. A name ends with its unit, `age_s` is the
time since the newest data, and a long list is `columns` and `rows` with a
count of what it left out. The text of each tool in `tools/mod.rs` is what
the agent reads to choose a tool, so change it with the same care as code.

## How to add to a feature

| To do this | Change this |
|---|---|
| Decode more fields of a message | The file of the message in `gnss-core/src/msg/`. Return the fields from `Describe::fields` so the message monitor shows them. |
| Keep a value or a history for a view | The store of the feature in `gnss-core/src/state/`. A store must be cheap to copy: use `Ring` for a history and `Arc` for a large value. |
| Show it | The panel in `eldir/src/panels/`. Read `receiver.read(cx).snapshot()` in `render`. Take colors, fonts, and widgets from the theme as `docs/THEME.md` says. |
| Talk to the receiver | A `LinkTask` in `gnss-link/src/tasks/`. |
| Add a source | A file in `gnss-link/src/source/` that implements `ByteSource`. |
| Let an agent read it | The tool for it in `gnss-mcp/src/tools/`, or a new tool: its definition and its line in `call` in `tools/mod.rs`, and a test in `gnss-mcp/tests/tools.rs` with values from a separate decoder. |
| Let an agent do it | A variant of `Action` in `gnss-mcp/src/actions.rs`, its tool in `gnss-mcp/src/tools/actions.rs` (add its name to `ACTIONS`), and its run and its question text in `eldir/src/app/agent_actions.rs`. Call the function that the UI already calls. |

Each MVP message already has a decoder file, a `Message` variant, and a
store. The shared files below then need no change.

Shared files. Change them only in a small pull request of their own:
`gnss-core/src/{lib,frame,ubx,ring,time}.rs`, `msg/mod.rs`, `msg/bytes.rs`,
`state/mod.rs`, `gnss-link/src/{lib,receiver,task}.rs`, `source/mod.rs`,
`source/tcp.rs`, `tasks/mod.rs`, `eldir/src/{main,cli}.rs`,
`app/{mod,receiver,workspace,tab,panes,layout,sidebar,quick_open}.rs`,
`app/{status_bar,empty_state}.rs`, `panels/mod.rs`, `theme/`, `settings.rs`,
`widgets/{mod,layout,format,paint,chart,sky_plot}.rs`, `harness/`, and
`xtask/`.

## Feature slices

Paths are below `crates/`. `core` is `gnss-core/src`, `link` is
`gnss-link/src`, and `app` is `eldir/src`.

| Slice | Owns | Needs first |
|---|---|---|
| 1. Connect | `link/source/serial.rs`, `link/tasks/identify.rs`, `core/msg/mon_ver.rs`, `core/state/device.rs`, new `app/app/connect.rs` | nothing |
| 2. Message setup | `link/tasks/msgout.rs`, `core/msg/cfg_val.rs`, `core/msg/ack.rs`, new `core/cfg_keys.rs`, `app/app/tab.rs` | nothing |
| 3. Recorder and health | `link/recorder.rs`, `link/session.rs`, `link/timeline.rs`, `core/state/health.rs`, `core/msg/mon_txbuf.rs`, `app/panels/health.rs` | nothing. The file header uses slice 1 and 2 when they are in. |
| 4. Message monitor and console | `core/state/messages.rs`, `core/state/packets.rs`, `app/panels/messages.rs`, `app/panels/console.rs` | nothing |
| 5. PVT | `core/msg/nav_pvt.rs`, `core/msg/nav_hpposllh.rs`, `core/state/pvt.rs`, `app/panels/pvt.rs` | nothing |
| 6. Sky and signals | `core/msg/nav_sat.rs`, `core/msg/nav_sig.rs`, `core/msg/gnss.rs`, `core/state/sky.rs`, `core/state/signals.rs`, `app/panels/sky.rs`, `app/panels/signals.rs`, `app/widgets/polar.rs` | nothing |
| 7. Security | `core/msg/sec_sig.rs`, `core/msg/sec_siglog.rs`, `core/msg/nav_status.rs`, `core/msg/mon_rf.rs`, `core/state/security.rs`, `app/panels/security.rs`, `app/app/overview.rs` | nothing |
| 8. Spectrum | `core/msg/mon_span.rs`, `core/state/spectrum.rs`, `app/panels/spectrum.rs` | nothing |
| 9. Time charts | `core/msg/nav_clock.rs`, `core/state/series.rs`, `app/panels/charts.rs` | hAcc and clock: nothing. C/N0 lines: slice 6. AGC and jamming lines: slice 7. |
| 10. Replay timeline | `link/source/file.rs`, `core/playback.rs`, `core/time_index.rs`, `core/state/events.rs`, `app/panels/timeline.rs`, new `app/app/sync.rs` | Fix markers: nothing. Jamming and spoofing markers: slice 7. |
| 11. Final proof | `xtask/`, `app/harness/`, `.github/workflows/proof.yml` | all slices, and a recording with all messages on |
| 12. Raw measurements | `core/msg/rxm_rawx.rs`, `core/state/raw.rs`, `app/panels/raw.rs` | nothing |
| 13. Update | `app/app/update.rs`, `app/app/update/`, the "Write latest.json" step of `.github/workflows/release.yml` | nothing |
| 14. Reset | `link/tasks/reset.rs`, `app/app/reset.rs`, `app/panels/runs.rs` | slice 2, to turn the messages on again after a restart |
| 15. Agent | `link/roster.rs`, all of `gnss-mcp/`, `app/agent.rs`, `app/app/agent_actions.rs`, `eldir/tests/mcp.rs`, the Agents section of `app/app/settings_dialog.rs` | nothing. Each tool reads the stores of the other slices, and each action calls a function of slice 1, 2, 3, or 14. |
| 16. Motion | `core/state/motion.rs`, `app/panels/motion.rs` | slice 5 for the decoders, slice 9 for the time spans |

## Proof

`cargo xtask proof` builds the release app, replays run1 as 4 receivers, and
writes `target/proof/<os>/report.md` with startup time, frame rate, memory,
idle CPU, and a screenshot of each panel. It fails when a target is not met:
startup in less than 1 s, 60 frames per second with 4 receivers, also with
the sky plots of all 4 side by side in Compare, and at most
10% of one core when idle. Startup time and frame rate are the targets that
count for now. The idle limit is wide because GPUI on Windows wakes one thread
at each display refresh. Memory has no target; the report shows it.
The app measures itself in its normal window (`eldir --bench`). While it
measures, each frame draws the whole window again, which is the worst case.
The window must be the active window: GPUI limits other windows to 30 frames
per second, and the report says when that occurred.

`.github/workflows/proof.yml` runs it on Linux, macOS, and Windows and keeps
the reports. CI computers have no real GPU on Linux and Windows, so the frame
rate there is a lower limit. Run the command on a field laptop for the real
value.
