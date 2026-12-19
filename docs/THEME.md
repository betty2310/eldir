# How a panel uses the theme

Settings > Theme and font… (Cmd-,) opens Settings. Choose System, Light or
Dark for the mode, and the theme that each mode shows. The light themes are
Orchard Breeze, One Light, GitHub Light, Tokyo Night Day, Catppuccin Latte,
Gruvbox Light and Solarized Light. The dark themes are Misty Forest, One Dark,
GitHub Dark, Tokyo Night, Tokyo Night Storm, Catppuccin Mocha, Dracula, Nord,
Gruvbox Dark and Solarized Dark. Orchard Breeze and Misty Forest, from Rex's
botanical palettes, are the defaults. A saved theme name that the app does
not know also gives them. When you pick a theme of the mode that the window
does not show, the mode changes to it.

Each theme is one entry in `theme/themes.json`: gpui-component's colors under
`colors` and the app colors under `eldir`. The colors come from the
palette that each theme publishes. A test keeps each theme readable: text
needs a contrast of 4.5:1 on the panel background and 4:1 on the sidebar,
the title bar, and raised surfaces. The states, the constellations, the chart
lines, and the receiver orbs need 3:1. Where a published color is below that,
only its lightness changes until it passes. To add a theme, add an entry with
all the keys of One Dark and run `cargo test`.

Version > Check for updates… shows the version, checks for a newer one, and
turns automatic checks on or off.

Choose JetBrains Mono, the system font or an installed family. The preview
and the workspace change together. The default weight for JetBrains Mono is
Medium on Windows and Regular on macOS and Linux. Choose Light, Regular or
Medium to override the default. You can choose Normal or Italic separately.
The app saves these choices in `settings.json` in the system config folder.

GPUI uses the closest available weight and style. If the saved family is
missing, the app uses JetBrains Mono. For data, the app uses the selected
font only if its characters have the same width. Otherwise it uses JetBrains
Mono. The system font option pairs system text with a system monospace font.

A panel follows the theme when it takes every color, font, and size from the
theme. Then it looks right in light and dark mode and with any font, and it
changes at once when the user changes the theme.

## The window

The window is laid out as in Zed:

- **Menus** (`main.rs`): File (Connect receiver…, F2; Open recording…,
  Cmd-O; Go to view…; Start or stop recording; Disconnect all live
  receivers), Settings, and Version. macOS shows them in its menu bar. On Windows and Linux the title
  bar draws them at its left (gpui-component's `AppMenuBar`).
- **Title bar** (`app/workspace.rs`): one flat `theme.title_bar` color, as
  in Zed. At the left are the menus on Windows and Linux and the receiver
  picker.
  The receiver on screen is the one of the selected tab of the focused
  pane, or the one that was selected in the sidebar after that. The picker names it
  with its orb and `overview::badges`, lists the receivers the same way, and
  has the ways to add one. While a receiver records, a red strip in the
  middle of the title bar shows its file, the time, and the size. An update
  button appears on the right when an update is available.
- **Live toolbar** (`app/workspace.rs`): while a live receiver is open, a
  toolbar floats over the panes, as the debug bar of VS Code or Zed does. It
  is small so that it hides little: a restart button with a menu of Cold,
  Warm, and Hot start, Record or Stop, with a menu that has "Cold start
  first", and Disconnect, which closes all live receivers and keeps the
  replays. During a recording, Disconnect asks first, then stops the
  recording before it closes the receivers. Each start has its icon: a snowflake for cold, a sun for warm, and
  a flame for hot. While "Cold start first" is on, Record looks frozen: ice
  frost and rim, and a snowflake in place of the red dot. Small flakes fall
  in it all the time. While it is off, Record is in the sun: a warm tint, a
  sun that turns in place of the red dot, and a band of light that crosses
  the button every 6 seconds. Both move at 12 frames per second, and stand
  still with the reduced motion setting of the system. The "Animations"
  switch in Settings turns both off: then the sun look is the plain red dot,
  and the frozen look has no flakes. Each action goes to all live
  receivers. Drag it by its grip; it stays in the main area. A replay alone
  has no toolbar.
- **Sidebar** (`app/sidebar.rs`): the open receivers at the top, and below
  them one list of everything the selected receiver can show. Thus each view
  has the same place for all receivers, and the list does not grow with the
  number of receivers. A receiver row has the receiver's orb, its name,
  `overview::badges`, and a menu with Identify, Turn on all messages or
  Restore messages, and Close. Click a receiver to list its views; the
  selection also follows the focused pane. The groups are Views, Charts,
  Tools, and Messages, and a click on a heading closes or opens a group. The
  Messages group has one row for each message type that arrived, with its
  rate, and a filter. It starts closed, and then shows the pinned types only:
  MON-RF, NAV-PVT, and SEC-SIG at first. The pin button of a message row
  changes that. Click an item to reuse the preview tab in the focused pane.
  Its title appears in italics. If you use italics for the whole app, an eye
  icon also marks the preview. Double-click the item or the tab to keep it
  open. Drag a row to put it in any pane. If the view is already open for
  that receiver, a click selects the tab where it is. With more than one
  receiver, the Compare button of a row opens the view for all receivers.
  The sidebar highlights the focused tab and lightly shades the rows that
  other panes show. When another receiver has the view of a row on screen,
  the row has a dot in the color of each receiver that shows it. The app
  saves the closed groups and the pins in `settings.json`.
- **Quick open** (`app/quick_open.rs`): File > Go to view… (Cmd-P) lists
  each view of each receiver, with the receiver of the sidebar first. Each
  word must be in the title of the view or start a part of the receiver's
  name, so `rx2 sky` finds the sky plot of rx2. Enter opens the view in a
  tab that stays, and Cmd-Enter opens it in a new pane at the right. With a
  query, a group of rows opens a view for all receivers, as Compare does.
- **Panes and tabs** (`app/tab.rs`, `app/panes.rs`): the main area is a tree
  of panes, as in Zed. Each pane has its own tab bar, and each tab shows the
  receiver's orb, the panel title, and the receiver name. At the right of
  each tab bar are Compare, Split right, and the pane menu. A tab dragged onto
  a pane's edge splits the pane there; dropped in the middle or on a tab bar,
  it moves into that pane. Compare makes one pane for each receiver with the
  view of the focused tab: side by side, in rows for a chart or the spectrum,
  and in a 2×2 grid for four receivers. With more than one pane, the selected tab of the
  focused pane has a line in `theme.primary` on top. A view of one receiver
  shows in one pane at a time, so a panel never draws twice. For a replay, the
  replay bar of the focused pane's receiver is a card, like a debugger's
  toolbar, in one strip below all panes. The strip takes the card's height, so
  a panel needs no room for it.
- **Status bar** (`app/status_bar.rs`): the name, the link when it is not
  open, the fix, the satellites used, hAcc, and UTC of the receiver on screen,
  and the receivers off screen that have a problem.
- **Empty state** (`app/empty_state.rs`): when no receiver is open, the start
  page shows the daylight meadow in light mode and the moonlit meadow in
  dark mode. It has the help text on a strip of torn paper and, below it,
  split buttons with a note after a line. They are left-aligned and start
  right of the tripod in the paintings. Their paper and ink colors go with
  the paintings, not the theme. A pane without tabs has only a centered note
  on the theme background. When it is the only pane, it also has no tab bar.

Compare, Split, and drag and drop keep the views you place. The app saves
the panes and their kept tabs in `settings.json` (`app/layout.rs`). It skips
temporary previews. Each tab names its receiver by its source: the file
path, the serial port, or the TCP address. When a receiver with a saved
source opens again, the saved panes come back with its tabs; the tabs of
receivers that are not open are left out, and an empty pane closes. A run
with `--panel` or `--bench` starts without the saved panes.

The keys of the panes are Zed's. Cmd is Ctrl on Linux and Windows. The
menus and the tooltips show the keys of their actions. On a Mac laptop, F2
needs the fn key unless the keyboard settings make F1, F2 standard keys.

| Action | Keys |
|---|---|
| Connect receiver | F2 |
| Open recording | Cmd-O |
| Start or stop recording | Cmd-Shift-R |
| Disconnect all live receivers | Cmd-Shift-D |
| Settings | Cmd-, |
| Split right | Cmd-\\ |
| Split left, up, down, right | Cmd-K, then an arrow |
| Compare the view in all receivers | Cmd-K C |
| Go to a view of a receiver | Cmd-P |
| Join all panes | Cmd-K J |
| Close pane | Cmd-K W |
| Close tab | Cmd-W |
| Focus pane 1 to 9 | Cmd-1 to Cmd-9 |
| Focus the pane in a direction | Cmd-K, then Cmd and an arrow |
| Zoom the focused pane, and back | Shift-Esc |

Each receiver has a color, and the shell marks it with an orb
(`tab::receiver_orb`): a globe in that color. A dot on its corner says Live
(`theme.success`) or recording (`theme.danger`); a replay has no dot.
`overview::badges` shows the state of a receiver as icons with tooltips: a
crosshair for a fix, with "RTK" or "Float" after it, a crossed crosshair for
no fix, a bolt for jamming, a shield for spoofing, and a triangle for a link
problem. The icons that gpui-kit's default set does not have are in
`assets/icons`; draw them with `theme::icon(theme::icons::…)`.

A panel is one view in its own file in `panels/`. To put it in the sidebar,
add a `PanelId` and its `group()` in `panels/mod.rs`.

## Colors

Read the colors of gpui-component's theme with `cx.theme()`. Read the colors
that only Eldir needs with `theme::palette(cx)`.

| For | Use |
|---|---|
| Text | `theme.foreground` |
| Names, units, labels, notes | `theme.muted_foreground` |
| Lines between rows | `theme.table_row_border` |
| Other lines and outlines | `theme.border` |
| The panel background | nothing: the panel is on `theme.background` |
| A raised surface, such as a side list | `theme.muted` or `theme.sidebar` |
| The selection, a link, the main button | `theme.primary` |
| Good: a fix, a strong signal, Live | `theme.success` |
| Needs attention: a weak signal, Indicated | `theme.warning` |
| Bad: no data, a failure, Critical, REC | `theme.danger` |
| A GNSS constellation | `palette(cx).gnss(gnss)` |
| The lines of a chart, in order | `palette(cx).series` |
| The brand orange | `palette(cx).brand`, only for the name and the art |
| A cold start, such as the frozen Record button | `palette(cx).ice` |
| The sunny Record button, which starts the receivers as they are | `palette(cx).sun` |

Rules:

- Use a state color (`success`, `warning`, `danger`) only for a state, and
  always next to a word or a number. Color alone does not say enough.
- Do not write a color value such as `rgb(0x74ade8)` in a panel. Add a field
  to `Palette` in `theme/mod.rs` and a color for it to each theme in
  `theme/themes.json` when the theme has no color for it.
- Orange is the brand, not a warning. Warnings are `theme.warning`.
- Copy colors out of `cx.theme()` before you move them into a `canvas`
  closure, as `widgets/sky_plot.rs` does.

## Text

| For | Use |
|---|---|
| Body text | the default size, or `.text_sm()` |
| A heading over a group of values | `layout::heading` |
| Numbers that must line up, hex bytes, message names | `layout::mono`, or `.font(theme::data_font(cx))` |
| A small mark, such as "3D" | `layout::chip(text, color)` |
| One big number a panel is about | `layout::stat(name, value, unit)` |

Use `font_weight(FontWeight::SEMIBOLD)` only for headings. Write units after
the value with a space: `2.533 m`, `47 dB-Hz`, `1 Hz`.

## Layout

- Start the panel with `layout::panel_body()`. It gives the usual padding
  and gap.
- Show a name and its value with `layout::field_table`.
- Before the first message arrives, show `layout::placeholder("No NAV-SAT
  message yet.", cx)`.
- Leave space instead of boxes. Use a line (`border_b_1()` with
  `table_row_border`) between rows, and a box only for a thing that is one
  object.

## Shared widgets

| Widget | What it draws |
|---|---|
| `widgets::sky_plot::sky_plot(satellites, cx)` | The sky plot: rings at 0°, 30°, and 60°, N, E, S, and W, a dot for each satellite in the color of its constellation with its name, filled when used and a ring when only tracked. It fills its parent. Pass a `Vec<SkySat>`, without the satellites that have no elevation. |
| `widgets::sky_plot::sky_legend(&satellites, cx)` | The constellations on the plot, and what a filled and a ring dot mean. |
| `widgets::chart::time_chart(chart, cx)` | Lines over time that scroll, newest at `now` at the right, `span_s` seconds wide, with a grid at `ticks` and the time before now below. Each `ChartLine` reads its samples from a `Series` and can mark its newest value with a dot. A `Band` shades a time span, such as an alert. `Scale::Log10` is for values over many factors of ten, such as hAcc. `linear_scale` makes a linear scale with round ticks, and `unit_label` writes their labels. A value outside the scale is a gap. Give the chart a height. |
| `widgets::paint` | `Label`, `line`, and `circle`, for your own `canvas`. |

Before you draw a new kind of picture, look here. When a second panel needs
the same picture, move it into `widgets/` and add it to this table.
