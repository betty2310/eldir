//! The root view, laid out as in Zed: the title bar with the receiver
//! picker, the sidebar with the receivers and the views of the selected
//! one, the panes of the main area with their tabs, and the status bar.
//! While a live receiver is open, a toolbar floats over the panes with the
//! actions for all live receivers, as the debug bar of VS Code does.
//! `main.rs` binds the keys of the actions below and puts them in the menus.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gnss_link::session::{self, Session};
use gnss_link::source;
use gnss_link::tasks::reset::ResetKind;
use gnss_link::{ReceiverConfig, RecordingStatus, Roster, RosterEntry, SourceSpec};
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::menu::{AppMenuBar, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _, TitleBar, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::agent_actions::AgentActions;
use super::connect;
use super::layout::{self, SavedLayout};
use super::message_setup::{AllMessagesOn, IdentifyReceiver, ReceiverSetup, RestoreMessages};
use super::overview::{self, Summary};
use super::panes::{PaneId, Panes, Place, Side};
use super::quick_open::{self, OpenQuickOpen, Source};
use super::receiver::Receiver;
use super::recording::{self, ToggleRecording};
use super::reset;
use super::sidebar::{self, SidebarState};
use super::tab::{self, DropHint, Mode, OpenReceiver, OpenTab};
use super::toasts::{self, Toasts};
use super::update::{self, CheckResult, Updater};
use super::{about, empty_state, settings_dialog, status_bar};
use crate::agent;
use crate::cli::Options;
use crate::harness::Bench;
use crate::panels::{Group, PanelId};
use crate::settings::{self, Settings};
use crate::theme::{self, icons};
use crate::widgets::format::byte_count;

// The items of the menus, and About in the app menu of macOS (`main.rs`).
actions!(
    eldir,
    [
        ConnectReceiver,
        OpenRecording,
        DisconnectAll,
        OpenSettings,
        CheckForUpdates,
        OpenAbout
    ]
);

/// Where the floating toolbar starts: centered, below the tab bars.
const TOOLBAR_TOP: Pixels = px(40.);

/// The drag of the floating toolbar by its grip.
struct ToolbarDrag;

pub struct Workspace {
    open: Vec<OpenReceiver>,
    /// The same receivers for a reader on another thread, such as the one
    /// that answers an agent. `sync_roster` keeps it the same as `open`.
    roster: Roster,
    /// The receiver on screen: the one of the selected tab of the focused
    /// pane, or the one that the user selected in the sidebar after that.
    /// The sidebar lists its views, and the title bar and the status bar
    /// show its state.
    active: usize,
    /// The panes of the main area and their tabs.
    panes: Panes<OpenTab>,
    /// Where a dragged tab lands if it is dropped now.
    drop_hint: DropHint,
    /// The scroll of the tab bar of each pane.
    tab_scroll: HashMap<PaneId, ScrollHandle>,
    /// Holds the key focus, so that the keys of the panes work.
    focus_handle: FocusHandle,
    /// The panes of the last run. Each receiver that opens with a saved
    /// source gets its saved tabs back.
    saved_layout: Option<SavedLayout>,
    /// Saves the panes after a change. A measurement saves nothing.
    saves_layout: bool,
    /// Saves the panes a moment after the newest change, so that a drag of
    /// a divider writes the file once.
    save_layout_soon: Option<Task<()>>,
    /// The color of the next receiver that opens.
    next_color: usize,
    first_panel: PanelId,
    record_root: PathBuf,
    /// Record sends a cold start to each receiver once its file is open.
    cold_start_on_record: bool,
    sidebar_open: bool,
    /// The closed groups, the pinned messages, and the message filter of
    /// the sidebar.
    sidebar: SidebarState,
    /// The results of actions, shown once each.
    toasts: Toasts,
    /// When the app first saw a receiver record, for the time in the
    /// recording strip of the title bar.
    recording_since: Option<Instant>,
    bench: Option<Bench>,
    /// Runs the actions of agents (`agent_actions.rs`). None only while
    /// the workspace starts.
    pub(super) agent_actions: Option<AgentActions>,
    /// Checks for a newer release and shows it in the title bar.
    updater: Entity<Updater>,
    /// The File, Settings, and Version menus in the title bar. None on
    /// macOS, where they are in the menu bar of the system.
    menu_bar: Option<Entity<AppMenuBar>>,
    /// Where the user put the floating toolbar, as a share of the free
    /// space on each axis, so that it stays in the main area when the
    /// window gets smaller. None until the first drag.
    toolbar_at: Option<Point<f32>>,
    /// The toolbar on screen in the last frame.
    toolbar_bounds: Rc<Cell<Bounds<Pixels>>>,
    /// Where the pointer took the toolbar, from its top left corner.
    toolbar_grab: Point<Pixels>,
    _appearance: Subscription,
    _updater: Subscription,
    _update_checks: Subscription,
}

impl Workspace {
    pub fn new(
        options: Options,
        process_start: Instant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // A measurement must not use the network.
        let updater = cx.new(|cx| Updater::new(options.bench.is_none(), cx));
        toasts::init(cx);
        let mut this = Self {
            open: Vec::new(),
            roster: Roster::default(),
            active: 0,
            panes: Panes::default(),
            drop_hint: None,
            tab_scroll: HashMap::new(),
            focus_handle: cx.focus_handle(),
            // A measurement and a run that names its first panel or asks for
            // Compare show what the command line asks for, not the last
            // layout.
            saved_layout: (options.bench.is_none() && options.panel.is_none() && !options.compare)
                .then(settings::load_layout)
                .flatten()
                .and_then(|value| SavedLayout::from_json(&value)),
            saves_layout: options.bench.is_none(),
            save_layout_soon: None,
            next_color: 0,
            first_panel: options.panel.clone().unwrap_or(PanelId::Pvt),
            record_root: options
                .record_dir
                .clone()
                .unwrap_or_else(session::default_root),
            // A measurement does not read the settings.
            cold_start_on_record: options.bench.is_none() && settings::load_cold_start_on_record(),
            sidebar_open: true,
            sidebar: SidebarState::new(options.bench.is_none(), window, cx),
            toasts: Toasts::default(),
            recording_since: None,
            bench: None,
            agent_actions: None,
            _updater: cx.observe(&updater, |_, _, cx| cx.notify()),
            _update_checks: cx.subscribe(&updater, |this, _, result: &CheckResult, cx| {
                this.toasts.push(result.toast());
                cx.notify();
            }),
            updater,
            menu_bar: (!cfg!(target_os = "macos")).then(|| AppMenuBar::new(cx)),
            toolbar_at: None,
            toolbar_bounds: Rc::default(),
            toolbar_grab: Point::default(),
            // Follow the light or dark mode of the system when the settings
            // say so.
            _appearance: cx
                .observe_window_appearance(window, |_, window, cx| theme::apply(Some(window), cx)),
        };
        let session = options.record_dir.is_some().then(|| this.new_session());
        for source in options.sources {
            let record_to = session
                .as_ref()
                .filter(|_| source.is_live())
                .map(|session| session.file_for(this.open.len() + 1, &source.label()));
            this.add(
                ReceiverConfig {
                    record_to,
                    ..ReceiverConfig::new(source)
                },
                cx,
            );
        }
        if options.compare {
            this.compare(cx);
        }
        // Cmd-Q quits with the window open, so a change of the last half
        // second is still waiting to be saved.
        cx.on_app_quit(|this: &mut Self, cx| {
            if this.save_layout_soon.take().is_some() {
                this.save_layout(cx);
            }
            async {}
        })
        .detach();
        window.focus(&this.focus_handle, cx);
        let measurement = options.bench.is_some();
        let agent_requests = agent::init(
            this.roster.clone(),
            this.record_root.clone(),
            measurement,
            cx,
        );
        this.agent_actions = Some(AgentActions::new(agent_requests, window, cx));
        this.bench = options
            .bench
            .map(|options| Bench::start(options, process_start, cx));
        this
    }

    /// A new session folder with its timeline. Without the timeline, the
    /// recording still runs.
    fn new_session(&mut self) -> Session {
        let start = source::now();
        let session = Session::new(&self.record_root, start);
        if let Err(error) = session.start_timeline(start) {
            self.toasts.push(toasts::warning(
                "No session timeline",
                format!("The recording runs without its timeline: {error}"),
            ));
        }
        session
    }

    /// Opens the receiver in a new sidebar row, with its first panel in a
    /// tab. The tab takes the focus, so the sidebar lists its views.
    pub(super) fn add(&mut self, config: ReceiverConfig, cx: &mut Context<Self>) {
        let receiver = cx.new(|cx| Receiver::new(config, cx));
        if receiver.read(cx).source().is_live() {
            connect::identify(receiver.read(cx));
        }
        self.open
            .push(OpenReceiver::new(receiver.clone(), self.next_color, cx));
        self.next_color += 1;
        self.sync_roster(cx);
        if !self.restore_layout(&receiver, cx) {
            self.open_tab(receiver, self.first_panel.clone(), cx);
        }
    }

    /// Puts the open receivers into the roster. Call it after each change
    /// of `open`.
    fn sync_roster(&self, cx: &App) {
        let entries = self.open.iter().map(|open| {
            let receiver = open.receiver().read(cx);
            RosterEntry {
                label: receiver.label().to_string(),
                source: receiver.source().clone(),
                reader: receiver.reader(),
            }
        });
        self.roster.set(entries.collect());
    }

    /// Each open receiver with the name of its source.
    fn source_keys(&self, cx: &App) -> Vec<(Entity<Receiver>, String)> {
        self.receivers()
            .into_iter()
            .map(|receiver| {
                let key = layout::source_key(receiver.read(cx).source());
                (receiver, key)
            })
            .collect()
    }

    /// Brings back the saved panes when they have tabs of `receiver`. The
    /// open tabs that the saved panes do not have go into the focused pane.
    /// Returns whether it did.
    fn restore_layout(&mut self, receiver: &Entity<Receiver>, cx: &mut Context<Self>) -> bool {
        let Some(saved) = &self.saved_layout else {
            return false;
        };
        let Some(mut panes) = saved.restore(&self.source_keys(cx)) else {
            return false;
        };
        let has_receiver = panes
            .panes()
            .iter()
            .any(|pane| pane.tabs.iter().any(|tab| tab.receiver == *receiver));
        if !has_receiver {
            return false;
        }
        let open: Vec<OpenTab> = self
            .panes
            .panes()
            .iter()
            .flat_map(|pane| pane.tabs.clone())
            .collect();
        for tab in open {
            if panes.find(&tab).is_none() {
                panes.open(tab);
            }
        }
        self.panes = panes;
        self.after_pane_change(cx);
        // A restore is not a change of the user: when only some of the
        // saved receivers open, the saved layout keeps the others.
        self.save_layout_soon = None;
        true
    }

    /// Saves the panes half a second after the newest change. Closing the
    /// window drops the workspace before the app quits, so it cannot save
    /// then.
    fn layout_changed(&mut self, cx: &mut Context<Self>) {
        if !self.saves_layout {
            return;
        }
        self.save_layout_soon = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            let _ = this.update(cx, |this, cx| this.save_layout(cx));
        }));
    }

    /// Saves the panes for the next run. With no receiver open, the saved
    /// layout stays as it is.
    fn save_layout(&self, cx: &App) {
        if self.open.is_empty() {
            return;
        }
        let layout = SavedLayout::capture(&self.panes, &self.source_keys(cx));
        // Without the file the layout holds until the app quits.
        let _ = settings::save_layout(layout.to_json());
    }

    /// The message setup of the receiver at `ix`.
    pub(super) fn setup(&self, ix: usize) -> Option<&Entity<ReceiverSetup>> {
        self.open.get(ix).map(OpenReceiver::setup)
    }

    /// Shows `note` in the next frame.
    pub(super) fn toast(&mut self, note: gpui_kit::component::notification::Notification) {
        self.toasts.push(note);
    }

    pub fn receivers(&self) -> Vec<Entity<Receiver>> {
        self.open
            .iter()
            .map(|open| open.receiver().clone())
            .collect()
    }

    fn position(&self, receiver: &Entity<Receiver>) -> Option<usize> {
        self.open
            .iter()
            .position(|open| open.receiver() == receiver)
    }

    /// The selected tab of the focused pane, if any.
    pub fn active_tab(&self) -> Option<&OpenTab> {
        self.panes.active_tab()
    }

    /// Makes the receiver of the focused tab the receiver on screen, and
    /// draws again.
    /// Scrolls the tab bar of the focused pane so that its selected tab
    /// shows, such as a tab that the sidebar opened at the end of the bar.
    fn after_pane_change(&mut self, cx: &mut Context<Self>) {
        let pane = self.panes.focused();
        let scroll = self.tab_scroll.entry(pane.id).or_default();
        scroll.scroll_to_item(pane.active);
        self.after_focus_change(cx);
    }

    /// As `after_pane_change`, but leaves the tab bars where they are. A
    /// press in a pane focuses it, and a tab that moved under the pointer
    /// would then take the click.
    fn after_focus_change(&mut self, cx: &mut Context<Self>) {
        self.show_focused_receiver(cx);
        self.layout_changed(cx);
    }

    /// Makes the receiver of the focused tab the receiver on screen, which
    /// is also the one that the sidebar lists.
    fn show_focused_receiver(&mut self, cx: &mut Context<Self>) {
        let receiver = self.active_tab().map(|tab| tab.receiver.clone());
        if let Some(ix) = receiver.and_then(|receiver| self.position(&receiver)) {
            self.active = ix;
        }
        self.active = self.active.min(self.open.len().saturating_sub(1));
        cx.notify();
    }

    /// Drops the panel of a closed tab, so a new tab starts fresh.
    fn forget(&mut self, tab: &OpenTab) {
        if let Some(receiver) = self.position(&tab.receiver) {
            self.open[receiver].forget(&tab.panel);
        }
    }

    /// Shows the panel of the receiver: where it already shows, or in a new
    /// tab of the focused pane.
    pub fn open_tab(&mut self, receiver: Entity<Receiver>, panel: PanelId, cx: &mut Context<Self>) {
        self.panes.open(OpenTab { receiver, panel });
        self.after_pane_change(cx);
    }

    /// Shows the tab where it already is, or in a new pane at the right of
    /// the focused one.
    pub fn open_in_split(&mut self, tab: OpenTab, cx: &mut Context<Self>) {
        if self.panes.find(&tab).is_some() {
            self.panes.open(tab);
        } else {
            self.panes.split(self.panes.focused().id, Side::Right, tab);
        }
        self.after_pane_change(cx);
    }

    /// Opens the list of all views of all receivers, with the receiver that
    /// the sidebar shows first.
    fn open_quick_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let source = |open: &OpenReceiver| {
            let receiver = open.receiver().read(cx);
            let messages = receiver.state().messages.rows();
            let messages = messages
                .iter()
                .map(|row| PanelId::Message(SharedString::from(&row.name)));
            Source {
                receiver: open.receiver().clone(),
                label: receiver.label(),
                panels: PanelId::ALL.into_iter().chain(messages).collect(),
            }
        };
        let (before, from) = self.open.split_at(self.active.min(self.open.len()));
        let sources: Vec<Source> = from.iter().chain(before).map(source).collect();
        if !sources.is_empty() {
            quick_open::open(cx.entity().downgrade(), sources, window, cx);
        }
    }

    pub fn click_sidebar(&mut self, tab: OpenTab, keep: bool, cx: &mut Context<Self>) {
        if keep {
            self.panes.open(tab);
        } else if let Some(replaced) = self.panes.preview(tab) {
            self.forget(&replaced);
        }
        self.after_pane_change(cx);
    }

    pub fn select_tab(&mut self, pane: PaneId, ix: usize, cx: &mut Context<Self>) {
        self.panes.select(pane, ix);
        self.after_pane_change(cx);
    }

    /// A click on a tab. The tab bar scrolls a clicked tab into view by
    /// itself.
    pub fn click_tab(&mut self, pane: PaneId, ix: usize, keep: bool, cx: &mut Context<Self>) {
        self.panes.select(pane, ix);
        if keep {
            self.panes.keep_active();
        }
        self.after_focus_change(cx);
    }

    pub fn close_tab(&mut self, pane: PaneId, ix: usize, cx: &mut Context<Self>) {
        if let Some(tab) = self.panes.close_tab(pane, ix) {
            self.forget(&tab);
        }
        self.after_pane_change(cx);
    }

    /// Closes the selected tab of the focused pane.
    pub fn close_active_tab(&mut self, cx: &mut Context<Self>) {
        let pane = self.panes.focused();
        let (id, ix) = (pane.id, pane.active);
        self.close_tab(id, ix, cx);
    }

    /// Closes the focused pane and its tabs, unless it is the last one.
    pub fn close_pane(&mut self, cx: &mut Context<Self>) {
        for tab in self.panes.close_pane(self.panes.focused().id) {
            self.forget(&tab);
        }
        self.after_pane_change(cx);
    }

    /// Focuses a pane. A press anywhere in a pane calls it. A press in the
    /// focused pane brings the sidebar back to its receiver.
    pub fn focus_pane(&mut self, pane: PaneId, cx: &mut Context<Self>) {
        if self.panes.focused().id != pane {
            self.panes.set_focus(pane);
            self.after_focus_change(cx);
        } else {
            self.show_focused_receiver(cx);
        }
    }

    /// Focuses the pane next to the focused one.
    pub fn focus_neighbor(&mut self, side: Side, cx: &mut Context<Self>) {
        if let Some(pane) = self.panes.neighbor(side) {
            self.focus_pane(pane, cx);
        }
    }

    /// Focuses the pane at this place, counted from the top left from 0.
    pub fn focus_nth(&mut self, ix: usize, cx: &mut Context<Self>) {
        let pane = self.panes.panes().get(ix).map(|pane| pane.id);
        if let Some(pane) = pane {
            self.focus_pane(pane, cx);
        }
    }

    /// Opens a new pane at `side` of the focused pane, with the same view of
    /// the next receiver that does not show it yet. When all receivers show
    /// it, the selected tab moves into the new pane.
    pub fn split(&mut self, side: Side, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab().cloned() else {
            return;
        };
        let focus = self.panes.focused().id;
        let start = self.position(&tab.receiver).unwrap_or(0);
        let count = self.open.len();
        let next = (1..count)
            .map(|step| OpenTab {
                receiver: self.open[(start + step) % count].receiver().clone(),
                panel: tab.panel.clone(),
            })
            .find(|next| self.panes.find(next).is_none());
        match next {
            Some(next) => {
                self.panes.keep_active();
                self.panes.split(focus, side, next);
            }
            None => {
                let ix = self.panes.focused().active;
                self.panes.move_tab((focus, ix), focus, Place::Split(side));
            }
        }
        self.after_pane_change(cx);
    }

    /// One pane for each receiver, with the view of the focused tab.
    pub fn compare(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.active_tab().cloned() {
            self.compare_panel(tab.panel, cx);
        }
    }

    /// One pane for each receiver, with this view.
    pub fn compare_panel(&mut self, panel: PanelId, cx: &mut Context<Self>) {
        if self.open.len() < 2 {
            return;
        }
        let wanted: Vec<OpenTab> = self
            .open
            .iter()
            .map(|open| OpenTab {
                receiver: open.receiver().clone(),
                panel: panel.clone(),
            })
            .collect();
        // Charts and the spectrum are wide, so their panes stack in rows.
        // Four rows leave a chart too little height on a laptop, so four
        // receivers make a 2×2 grid for every view.
        let wide = matches!(panel, PanelId::Chart(_) | PanelId::Spectrum) && self.open.len() < 4;
        self.panes
            .compare(&wanted, |tab, want| tab.receiver == want.receiver, wide);
        self.after_pane_change(cx);
    }

    /// Puts all tabs back into one pane.
    pub fn join_panes(&mut self, cx: &mut Context<Self>) {
        self.panes.join();
        self.after_pane_change(cx);
    }

    pub fn toggle_zoom(&mut self, cx: &mut Context<Self>) {
        self.panes.toggle_zoom();
        cx.notify();
    }

    pub fn resize_split(&mut self, split: usize, ix: usize, at: f32, cx: &mut Context<Self>) {
        self.panes.resize(split, ix, at);
        self.layout_changed(cx);
        cx.notify();
    }

    /// Where a dragged tab lands if it is dropped now.
    pub fn drop_hint(&self) -> DropHint {
        self.drop_hint
    }

    /// Each pane reports where a dragged tab would land in it, or None when
    /// the pointer is not over it.
    pub fn hover_drop(&mut self, pane: PaneId, hint: DropHint, cx: &mut Context<Self>) {
        let changed = match hint {
            Some(_) => self.drop_hint != hint,
            None => self.drop_hint.is_some_and(|(over, _)| over == pane),
        };
        if changed {
            self.drop_hint = hint;
            cx.notify();
        }
    }

    /// A tab or a sidebar row was dropped: move or open it there.
    pub fn drop_tab(&mut self, tab: OpenTab, pane: PaneId, place: Place, cx: &mut Context<Self>) {
        self.drop_hint = None;
        self.panes.place(tab, pane, place);
        self.after_pane_change(cx);
    }

    /// Runs a setup action for the receiver on screen.
    fn with_active_setup(&self, run: fn(&ReceiverSetup, &App), cx: &App) {
        if let Some(open) = self.open.get(self.active) {
            run(open.setup().read(cx), cx);
        }
    }

    /// Lists the views of this receiver in the sidebar. The tabs stay as
    /// they are; the next change of the focused tab selects its receiver
    /// again.
    pub fn show_receiver(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.open.len() {
            self.active = ix;
            cx.notify();
        }
    }

    /// Shows or hides the rows of a group of the sidebar.
    pub fn toggle_sidebar_group(&mut self, group: Group, cx: &mut Context<Self>) {
        self.sidebar.toggle_group(group);
        cx.notify();
    }

    /// Pins a message type in the sidebar, or takes its pin away.
    pub fn toggle_sidebar_pin(&mut self, name: SharedString, cx: &mut Context<Self>) {
        self.sidebar.toggle_pin(name);
        cx.notify();
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_open = !self.sidebar_open;
        cx.notify();
    }

    /// Shows the receiver: its newest tab, or its first panel in a new tab.
    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(open) = self.open.get(ix) else {
            return;
        };
        let receiver = open.receiver().clone();
        let newest = self.panes.panes().iter().find_map(|pane| {
            let ix = pane.tabs.iter().rposition(|tab| tab.receiver == receiver)?;
            Some((pane.id, ix))
        });
        match newest {
            Some((pane, ix)) => self.select_tab(pane, ix, cx),
            None => self.open_tab(receiver, self.first_panel.clone(), cx),
        }
    }

    fn open_files(&mut self, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Open".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                for path in paths {
                    let source = SourceSpec::File {
                        path,
                        speed: 1.0,
                        looping: false,
                    };
                    this.add(ReceiverConfig::new(source), cx);
                }
            });
        })
        .detach();
    }

    /// Opens the connect dialog. Each receiver it connects gets a sidebar
    /// row and a tab.
    fn open_connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = self
            .receivers()
            .iter()
            .map(|receiver| receiver.read(cx).source().clone())
            .collect();
        let workspace = cx.entity().downgrade();
        let on_connect = move |source, cx: &mut App| {
            let _ = workspace.update(cx, |this, cx| this.add(ReceiverConfig::new(source), cx));
        };
        connect::open(open, on_connect, window, cx);
    }

    /// Starts or stops the recording of all live receivers. One session
    /// folder gets one file for each receiver. Each receiver first turns on
    /// all messages and reads its configuration, so that the recorder can
    /// put the configuration at the start of the file.
    /// With `cold_start`, each receiver gets a cold start once its file is
    /// open, so that the file holds the restart from a fresh receiver.
    pub(super) fn toggle_recording(&mut self, cold_start: bool, cx: &mut Context<Self>) {
        let receivers = self.receivers();
        if recording::is_recording(&receivers, cx) {
            let files: Vec<PathBuf> = receivers
                .iter()
                .filter_map(|receiver| {
                    Some(receiver.read(cx).link().recording.as_ref()?.path.clone())
                })
                .collect();
            recording::stop(&receivers, cx);
            let count = match files.len() {
                1 => "1 file".to_owned(),
                count => format!("{count} files"),
            };
            let folder = files
                .first()
                .and_then(|file| file.parent())
                .map_or_else(String::new, |dir| format!(" in {}", dir.display()));
            self.toasts.push(toasts::success(
                "Recording stopped",
                format!("Saved {count}{folder}."),
            ));
            return cx.notify();
        }
        let live: Vec<(Entity<ReceiverSetup>, usize, SharedString)> = self
            .open
            .iter()
            .enumerate()
            .filter_map(|(ix, open)| {
                let receiver = open.receiver().read(cx);
                let live = receiver.source().is_live();
                live.then(|| (open.setup().clone(), ix + 1, receiver.label()))
            })
            .collect();
        if live.is_empty() {
            self.toasts
                .push(toasts::warning("Record", "No live receiver to record."));
            return cx.notify();
        }
        // The recording strip in the title bar shows the files once they
        // open.
        let first = if cold_start {
            "Each receiver turns on all messages first, then gets a cold start."
        } else {
            "Each receiver turns on all messages first."
        };
        self.toasts
            .push(toasts::info("Starting the recording…", first));
        let session = self.new_session();
        for (setup, number, label) in live {
            let path = session.file_for(number, &label);
            setup.update(cx, |setup, cx| {
                setup.all_messages_on_then_record(path, cold_start, cx)
            });
        }
        cx.notify();
    }

    /// Sends the cold start that the new recording of `setup`'s receiver
    /// asks for, once its file is open.
    pub(super) fn cold_start_after_record(
        &mut self,
        setup: &Entity<ReceiverSetup>,
        cx: &mut Context<Self>,
    ) {
        if let Some(ix) = self.open.iter().position(|open| open.setup() == setup) {
            self.reset_receivers(Some(ix), ResetKind::Cold, cx);
        }
    }

    /// Sends a cold, warm, or hot start to the receiver at `ix`, or to each
    /// live receiver when `ix` is None.
    pub fn reset_receivers(&mut self, ix: Option<usize>, kind: ResetKind, cx: &mut Context<Self>) {
        let mut sent = 0;
        for (at, open) in self.open.iter_mut().enumerate() {
            let live = open.receiver().read(cx).source().is_live();
            if live && ix.is_none_or(|ix| ix == at) {
                open.reset(kind, cx);
                sent += 1;
            }
        }
        // The status bar and the sidebar show the restart of each receiver,
        // and a toast its first fix.
        if ix.is_none() {
            let receivers = if sent == 1 { "receiver" } else { "receivers" };
            self.toasts.push(toasts::info(
                kind.label(),
                format!("Sent to {sent} live {receivers}."),
            ));
        }
        cx.notify();
    }

    /// The toolbar for all live receivers that floats over the panes: a cold,
    /// warm, or hot start, the recording, and disconnect. Its grip moves it.
    fn live_toolbar(&self, live: usize, recording: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (warning, danger, muted) = (theme.warning, theme.danger, theme.muted_foreground);
        let grip = div()
            .id("toolbar-grip")
            .flex()
            .items_center()
            .h(px(24.))
            .cursor_grab()
            .tooltip(|window, cx| Tooltip::new("Drag to move").build(window, cx))
            .child(theme::icon(icons::GRIP).size_4().text_color(muted))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, _| {
                    this.toolbar_grab = event.position - this.toolbar_bounds.get().origin;
                }),
            )
            .on_drag(ToolbarDrag, |_, _, _, cx| cx.new(|_| EmptyView));
        let receivers = if live == 1 { "receiver" } else { "receivers" };
        let scope: SharedString = format!("All {live} live {receivers}").into();
        let disconnect = Button::new("toolbar-disconnect")
            .ghost()
            .small()
            .compact()
            .tooltip_with_action(
                format!("Disconnect {}", scope.to_lowercase()),
                &DisconnectAll,
                None,
            )
            .child(theme::icon(icons::UNPLUG).size(px(14.)).text_color(danger))
            .on_click(cx.listener(|this, _, window, cx| this.disconnect_all(window, cx)));
        let workspace = cx.entity().downgrade();
        let chevron = || {
            gpui_kit::component::Icon::new(IconName::ChevronDown)
                .size_3()
                .text_color(muted)
        };
        let restart = Button::new("toolbar-restart")
            .ghost()
            .small()
            .compact()
            .tooltip(format!(
                "Cold, warm, or hot start: {}",
                scope.to_lowercase()
            ))
            .child(theme::icon(icons::RESET).size(px(14.)).text_color(warning))
            .child(chevron())
            .dropdown_menu({
                let workspace = workspace.clone();
                move |menu: PopupMenu, _, _| {
                    let mut menu = menu.min_w(px(220.)).label(scope.clone());
                    for kind in ResetKind::ALL {
                        let workspace = workspace.clone();
                        menu = menu.item(reset::menu_item(kind, move |_, _, cx| {
                            let _ = workspace
                                .update(cx, |this, cx| this.reset_receivers(None, kind, cx));
                        }));
                    }
                    menu
                }
            });
        let cold_start = self.cold_start_on_record;
        let animate = cx.global::<Settings>().button_animations;
        let on_record =
            cx.listener(|this, _, _, cx| this.toggle_recording(this.cold_start_on_record, cx));
        let record = Button::new("toolbar-record").small().compact();
        let record = if recording {
            record
                .on_click(on_record)
                .danger()
                .tooltip_with_action("Stop recording", &ToggleRecording, None)
                .child(div().size(px(8.)).rounded(px(1.5)).bg(danger))
                .child("Stop")
                .into_any_element()
        } else if cold_start {
            // The receivers restart cold when the recording starts, so the
            // button looks frozen: frost, an icy rim and glow, and a
            // snowflake in place of the red dot.
            let ice = theme::palette(cx).ice;
            tinted(ice)
                // Behind the button, so that the snow does not take its
                // clicks.
                .when(animate, |frozen| frozen.child(snowfall(ice)))
                .child(
                    record
                        .on_click(on_record)
                        .ghost()
                        .tooltip_with_action(
                            "Record all live receivers, each from a cold start",
                            &ToggleRecording,
                            None,
                        )
                        .child(reset::icon(ResetKind::Cold, cx).size(px(13.)))
                        .child(div().text_color(ice).child("Record")),
                )
                .into_any_element()
        } else if animate {
            // The light is the lighter of the sun and the background, so
            // that it shines in a light theme too, where the sun is dark.
            let sun = theme::palette(cx).sun;
            let light = if sun.l > theme.background.l {
                sun
            } else {
                theme.background
            };
            sunny_record(sun, light, on_record).into_any_element()
        } else {
            record
                .on_click(on_record)
                .ghost()
                .tooltip_with_action("Record all live receivers", &ToggleRecording, None)
                .child(dot(danger))
                .child("Record")
                .into_any_element()
        };
        // The options of the next recording. A running one has none.
        let record_options = (!recording).then(|| {
            Button::new("toolbar-record-options")
                .ghost()
                .small()
                .compact()
                .tooltip("Recording options")
                .child(chevron())
                .dropdown_menu(move |menu: PopupMenu, _, _| {
                    let workspace = workspace.clone();
                    let item = PopupMenuItem::element(|_, cx| {
                        h_flex()
                            .gap_2()
                            .items_start()
                            .child(
                                div()
                                    .pt_0p5()
                                    .child(reset::icon(ResetKind::Cold, cx).size_4()),
                            )
                            .child(
                                v_flex().py_0p5().child("Cold start first").child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child("Each receiver restarts once its file is open"),
                                ),
                            )
                    })
                    .checked(cold_start)
                    .on_click(move |_, _, cx| {
                        let _ = workspace.update(cx, |this, cx| {
                            this.cold_start_on_record = !cold_start;
                            let _ = settings::save_cold_start_on_record(!cold_start);
                            cx.notify();
                        });
                    });
                    menu.min_w(px(260.)).item(item)
                })
        });
        let bounds = self.toolbar_bounds.clone();
        let divider = || div().w(px(1.)).h(px(16.)).mx_0p5().bg(theme.border);
        let bar = h_flex()
            .id("live-toolbar")
            .relative()
            .occlude()
            .gap_0p5()
            .px_1()
            .py_0p5()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow_lg()
            .text_color(theme.popover_foreground)
            .child(grip)
            .child(restart)
            .child(divider())
            .child(record)
            .children(record_options)
            .child(divider())
            .child(disconnect)
            .child(
                canvas(move |at, _, _| bounds.set(at), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            );
        // Two spacers on each axis share the free space, as `toolbar_at`
        // says.
        let spacer = |share: f32| div().flex_basis(px(0.)).flex_grow(share);
        let placed = match self.toolbar_at {
            None => div()
                .absolute()
                .top(TOOLBAR_TOP)
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(bar),
            Some(at) => v_flex()
                .absolute()
                .inset_0()
                .child(spacer(at.y))
                .child(
                    h_flex()
                        .child(spacer(at.x))
                        .child(bar)
                        .child(spacer(1. - at.x)),
                )
                .child(spacer(1. - at.y)),
        };
        div()
            .id("live-toolbar-area")
            .absolute()
            .inset_0()
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<ToolbarDrag>, _, cx| {
                    this.move_toolbar(event.event.position, event.bounds, cx)
                }),
            )
            .child(placed)
            .into_any_element()
    }

    /// Moves the toolbar with the pointer, and keeps all of it in `area`.
    fn move_toolbar(
        &mut self,
        pointer: Point<Pixels>,
        area: Bounds<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let size = self.toolbar_bounds.get().size;
        let origin = pointer - self.toolbar_grab - area.origin;
        let share = |at: Pixels, free: Pixels| {
            if free > px(0.) {
                (at / free).clamp(0., 1.)
            } else {
                0.
            }
        };
        self.toolbar_at = Some(point(
            share(origin.x, area.size.width - size.width),
            share(origin.y, area.size.height - size.height),
        ));
        cx.notify();
    }

    /// Closes the receiver and its tabs. Dropping the last handle of the
    /// receiver stops its thread.
    pub fn close_receiver(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix >= self.open.len() {
            return;
        }
        let receiver = self.open.remove(ix).receiver().clone();
        self.sync_roster(cx);
        // Without a tab, nothing sets the receiver on screen again, so it
        // must stay the same receiver when one before it closes.
        if ix < self.active {
            self.active -= 1;
        }
        self.panes.retain(|tab| tab.receiver != receiver);
        self.after_pane_change(cx);
    }

    /// Closes each live receiver, and keeps the file replays. During a
    /// recording it asks first, because it ends the recording of all of
    /// them.
    fn disconnect_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !recording::is_recording(&self.receivers(), cx) {
            return self.close_live(cx);
        }
        let workspace = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let workspace = workspace.clone();
            alert
                .confirm()
                .title("Stop the recording and disconnect?")
                .description(
                    "Eldir stops the recording and saves its files, \
                     then closes all live receivers. File replays stay open.",
                )
                .ok_text("Stop and disconnect")
                .ok_variant(ButtonVariant::Danger)
                .cancel_text("Keep recording")
                .on_ok(move |_, _, cx| {
                    let _ = workspace.update(cx, |this, cx| {
                        // Stops it, as the Stop button does, so that each
                        // file and the session timeline end as usual.
                        if recording::is_recording(&this.receivers(), cx) {
                            this.toggle_recording(false, cx);
                        }
                        this.close_live(cx);
                    });
                    true
                })
        });
    }

    /// Closes each live receiver and its tabs.
    fn close_live(&mut self, cx: &mut Context<Self>) {
        let live: Vec<usize> = (0..self.open.len())
            .filter(|&ix| self.open[ix].receiver().read(cx).source().is_live())
            .collect();
        if live.is_empty() {
            self.toasts
                .push(toasts::info("Disconnect", "No live receiver is open."));
            return cx.notify();
        }
        // From the last, so that each index still names its receiver.
        for &ix in live.iter().rev() {
            self.close_receiver(ix, cx);
        }
        let receivers = match live.len() {
            1 => "1 live receiver".to_owned(),
            count => format!("{count} live receivers"),
        };
        self.toasts
            .push(toasts::info("Disconnected", format!("Closed {receivers}.")));
        cx.notify();
    }

    /// The button that names the receiver on screen and opens the list of
    /// receivers and the ways to add one.
    fn receiver_picker(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let receivers: Vec<(SharedString, Option<SharedString>, Summary, Hsla, Mode)> = self
            .open
            .iter()
            .map(|open| {
                let color = open.color(cx);
                let receiver = open.receiver().read(cx);
                let summary = overview::summarize(receiver.snapshot());
                let mode = Mode::of(receiver);
                (
                    receiver.label(),
                    connect::identity(receiver),
                    summary,
                    color,
                    mode,
                )
            })
            .collect();
        let active = self.active;
        let any_live = self
            .open
            .iter()
            .any(|open| open.receiver().read(cx).source().is_live());
        let focus = self.focus_handle.clone();
        let theme = cx.theme();
        let muted = theme.muted_foreground;

        let button = Button::new("receiver-picker").ghost().small();
        let button = match receivers.get(active) {
            Some((label, identity, summary, color, mode)) => button
                .child(tab::receiver_orb(*color, *mode, cx))
                .child(label.clone())
                .children(identity.clone().map(|identity| device_text(identity, cx)))
                .child(overview::badges("picker-marks", summary, cx)),
            None => button.child(div().text_color(muted).child("No receiver")),
        };
        let button = button.child(
            gpui_kit::component::Icon::new(IconName::ChevronDown)
                .size_3()
                .text_color(muted),
        );

        let workspace = cx.entity().downgrade();
        button.dropdown_menu(move |menu: PopupMenu, _, _| {
            // The items run the actions of the keys, so they show the keys.
            let mut menu = menu
                .min_w(px(300.))
                .action_context(focus.clone())
                .label("Receivers");
            for (ix, (label, identity, summary, color, mode)) in receivers.iter().enumerate() {
                let (label, identity) = (label.clone(), identity.clone());
                let (summary, color, mode) = (summary.clone(), *color, *mode);
                let workspace = workspace.clone();
                menu = menu.item(
                    PopupMenuItem::element(move |_, cx| {
                        h_flex()
                            .gap_2()
                            .child(tab::receiver_orb(color, mode, cx))
                            .child(label.clone())
                            .children(identity.clone().map(|identity| device_text(identity, cx)))
                            .child(overview::badges(("menu-marks", ix), &summary, cx))
                    })
                    .checked(ix == active)
                    .on_click(move |_, _, cx| {
                        let _ = workspace.update(cx, |this, cx| this.select(ix, cx));
                    }),
                );
            }
            if receivers.is_empty() {
                menu = menu.label("None open");
            }
            menu = menu
                .separator()
                .menu("Connect receiver…", Box::new(ConnectReceiver))
                .menu("Open recording…", Box::new(OpenRecording));
            if any_live {
                menu = menu.menu("Disconnect all live receivers", Box::new(DisconnectAll));
            }
            // The actions of one receiver are in the menu of its sidebar
            // row.
            menu
        })
    }
}

/// The module and firmware after the name of a receiver, such as "ZED-F9P
/// HPG 1.51". It gives way to the name when space is short.
pub fn device_text(identity: SharedString, cx: &App) -> Div {
    div()
        .min_w_0()
        .truncate()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(identity)
}

/// The file that the receiver on screen records to, or the first other
/// receiver that records, with the time since the recording started and the
/// size of the file. None when no receiver records.
fn recording_strip(
    receivers: &[Entity<Receiver>],
    active: usize,
    root: &Path,
    since: Instant,
    cx: &App,
) -> Option<impl IntoElement + use<>> {
    let files: Vec<(usize, RecordingStatus)> = receivers
        .iter()
        .enumerate()
        .filter_map(|(ix, receiver)| Some((ix, receiver.read(cx).link().recording.clone()?)))
        .collect();
    let (_, shown) = files
        .iter()
        .find(|(ix, _)| *ix == active)
        .or(files.first())?;
    let path = shown.path.strip_prefix(root).unwrap_or(&shown.path);
    let theme = cx.theme();
    let (red, fg) = (theme.danger, theme.foreground);
    Some(
        h_flex()
            .id("recording-strip")
            .min_w_0()
            .gap_2()
            .px_2()
            .py_0p5()
            .rounded_md()
            .bg(red.opacity(0.14))
            .text_xs()
            .text_color(red)
            .child(dot(red))
            .child(format!("REC {}", clock(since.elapsed().as_secs())))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(fg)
                    .child(path.display().to_string()),
            )
            .child(div().flex_shrink_0().child(byte_count(shown.bytes)))
            .when(files.len() > 1, |strip| {
                strip.child(
                    div()
                        .flex_shrink_0()
                        .child(format!("+{} more", files.len() - 1)),
                )
            })
            .tooltip({
                let full = shown.path.display().to_string();
                move |window, cx| Tooltip::new(full.clone()).build(window, cx)
            }),
    )
}

/// Minutes and seconds, with hours when there are any, such as "02:14" or
/// "1:02:14".
fn clock(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

/// The left padding of gpui-component's title bar, which keeps the window
/// buttons of macOS free. gpui-component does not export it.
const TITLE_BAR_LEFT_PADDING: Pixels = if cfg!(target_os = "macos") {
    px(80.)
} else {
    px(12.)
};

/// The look of a Record button that starts the receivers in a special
/// way: a tint of `color`, a rim, and a glow.
fn tinted(color: Hsla) -> Div {
    div()
        .relative()
        .overflow_hidden()
        .rounded_md()
        .border_1()
        .border_color(color.opacity(0.6))
        .bg(linear_gradient(
            180.,
            linear_color_stop(color.opacity(0.30), 0.),
            linear_color_stop(color.opacity(0.08), 1.),
        ))
        .shadow(vec![BoxShadow {
            color: color.opacity(0.35),
            offset: point(px(0.), px(0.)),
            blur_radius: px(6.),
            spread_radius: px(0.),
            inset: false,
        }])
}

/// One cycle of the sunny Record button. The sun turns a quarter turn in
/// it, so its rays come back to where they were, and a band of light
/// crosses the button once.
const SUN_CYCLE: Duration = Duration::from_secs(6);

/// The part of [`SUN_CYCLE`] in which the light crosses the button.
const SUN_SWEEP: f32 = 0.3;

/// The Record button in the sun, when the receivers start as they are: a
/// warm tint, a sun that turns in place of the red dot, and a band of light
/// that crosses the button. One animation moves both, so the window redraws
/// at [`SNOW_FPS`] and not twice as often. The animation makes the button
/// again each frame, so all of them share the click handler.
fn sunny_record(
    sun: Hsla,
    light: Hsla,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let on_click = Rc::new(on_click);
    tinted(sun).with_animation(
        "record-sun",
        Animation::new(SUN_CYCLE).repeat().with_max_fps(SNOW_FPS),
        move |frame, cycle| {
            let on_click = on_click.clone();
            let sweep = cycle / SUN_SWEEP;
            frame
                // At the start of the cycle the light waits, so that with
                // the reduced motion setting of the system it does not show.
                .when(sweep > 0. && sweep < 1., |frame| {
                    frame.child(light_band(sweep, light))
                })
                .child(
                    Button::new("toolbar-record")
                        .small()
                        .compact()
                        .ghost()
                        .tooltip_with_action("Record all live receivers", &ToggleRecording, None)
                        .on_click(move |event, window, cx| on_click(event, window, cx))
                        .child(
                            theme::icon(icons::WARM)
                                .size(px(13.))
                                .text_color(sun)
                                .rotate(radians(cycle * std::f32::consts::FRAC_PI_2)),
                        )
                        .child(div().text_color(sun).child("Record")),
                )
        },
    )
}

/// The band of light of [`sunny_record`] at `sweep`, from 0 when it comes
/// in at the left to 1 when it goes out at the right.
fn light_band(sweep: f32, light: Hsla) -> Div {
    const WIDTH: f32 = 24.;
    // Slow at the two sides and fast in the middle.
    let eased = sweep * sweep * (3. - 2. * sweep);
    let half = |from: f32, to: f32| {
        div().flex_1().h_full().bg(linear_gradient(
            90.,
            linear_color_stop(light.opacity(from), 0.),
            linear_color_stop(light.opacity(to), 1.),
        ))
    };
    h_flex()
        .absolute()
        .top_0()
        .bottom_0()
        .left(relative(eased))
        .ml(px(-WIDTH * (1. - eased)))
        .w(px(WIDTH))
        .child(half(0., 0.5))
        .child(half(0.5, 0.))
}

/// The flakes of [`snowfall`]: where each falls across the button, its
/// size, how many times it falls in one cycle, where in its fall it
/// starts, and its opacity.
const FLAKES: [(f32, f32, f32, f32, f32); 7] = [
    (0.08, 2., 2., 0.10, 0.8),
    (0.22, 3., 3., 0.55, 0.6),
    (0.38, 2., 2., 0.80, 0.7),
    (0.52, 2., 3., 0.25, 0.9),
    (0.66, 3., 2., 0.45, 0.6),
    (0.80, 2., 3., 0.70, 0.8),
    (0.93, 2., 2., 0.95, 0.7),
];

/// One cycle of [`snowfall`]: each flake falls a whole number of times in
/// it, so the cycle starts again with no jump.
const SNOW_CYCLE: Duration = Duration::from_secs(6);

/// How often the snow moves. Each frame redraws the window, so the snow
/// moves 12 times per second: smooth enough for flakes that fall about
/// 12 px per second, at about half the cost of 20.
const SNOW_FPS: f32 = 12.;

/// The snow in the frozen Record button. It falls as long as the button is
/// frozen, with one animation for all flakes. With the reduced motion
/// setting of the system, the flakes stand still.
fn snowfall(ice: Hsla) -> impl IntoElement {
    div().absolute().inset_0().with_animation(
        "record-snow",
        Animation::new(SNOW_CYCLE).repeat().with_max_fps(SNOW_FPS),
        move |layer, cycle| layer.children(flakes(cycle, ice)),
    )
}

/// The flakes at `cycle`, from 0 to 1.
fn flakes(cycle: f32, ice: Hsla) -> [Div; 7] {
    const HEIGHT: f32 = 26.;
    FLAKES.map(|(x, size, falls, start, opacity)| {
        let fall = (cycle * falls + start).fract();
        let sway = (fall * std::f32::consts::TAU).sin() * 1.5;
        div()
            .absolute()
            .left(relative(x))
            .ml(px(sway))
            .top(px(fall * (HEIGHT + size) - size))
            .size(px(size))
            .rounded_full()
            .bg(ice.opacity(opacity))
    })
}

fn dot(color: Hsla) -> Div {
    div().size(px(7.)).flex_shrink_0().rounded_full().bg(color)
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(bench) = &self.bench {
            bench.on_render(window, cx);
        }
        let receivers = self.receivers();
        let recording = recording::is_recording(&receivers, cx);
        match (recording, self.recording_since) {
            (true, None) => {
                self.recording_since = Some(Instant::now());
                let folder = receivers.iter().find_map(|receiver| {
                    let file = &receiver.read(cx).link().recording.as_ref()?.path;
                    Some(file.parent()?.display().to_string())
                });
                self.toasts.push(toasts::success(
                    "Recording started",
                    folder.unwrap_or_default(),
                ));
            }
            (false, Some(_)) => self.recording_since = None,
            _ => {}
        }
        let live = receivers
            .iter()
            .filter(|receiver| receiver.read(cx).source().is_live())
            .count();
        // A replay is not recorded or restarted, so it gets no toolbar.
        let toolbar = (live > 0).then(|| self.live_toolbar(live, recording, cx));
        let strip = self.recording_since.and_then(|since| {
            recording_strip(&receivers, self.active, &self.record_root, since, cx)
        });
        let picker = self.receiver_picker(cx);

        let theme = cx.theme();
        let (background, foreground) = (theme.background, theme.foreground);
        let font = theme::body_font(theme.font_family.clone(), cx);
        // gpui-component paints its title bar with a gradient. Zed paints
        // one flat `title_bar.background`, and so does this app.
        let title_bar = TitleBar::new().bg(theme.title_bar).child(
            h_flex()
                .w_full()
                // The same padding as the title bar has on the left, for
                // the window buttons of macOS, so that the middle of this
                // row is the middle of the window.
                .pr(TITLE_BAR_LEFT_PADDING)
                .gap_2()
                // Two sides that share the free space equally keep the
                // recording strip in the middle of the title bar.
                .child(
                    h_flex()
                        .flex_1()
                        .flex_basis(px(0.))
                        .min_w_0()
                        .gap_2()
                        .children(self.menu_bar.clone().map(|menu_bar| {
                            // The occluding group hides the drag area of the
                            // title bar, as below.
                            div().occlude().h_full().flex_shrink_0().child(menu_bar)
                        }))
                        .child(picker),
                )
                .children(strip.map(|strip| {
                    h_flex()
                        .flex_shrink(1.)
                        .min_w_0()
                        .max_w(relative(0.5))
                        .child(strip)
                }))
                // The title bar is a drag area. On Windows a press there
                // starts the system move loop, which swallows the release,
                // so a button would never get its click. The occluding group
                // hides the drag area under the buttons.
                .child(
                    h_flex()
                        .flex_1()
                        .flex_basis(px(0.))
                        .min_w_0()
                        .justify_end()
                        .children(
                            update::title_bar_item(&self.updater, recording, cx)
                                .map(|item| h_flex().occlude().child(item)),
                        ),
                ),
        );

        let body = if self.open.is_empty() {
            None
        } else {
            let shown: Vec<OpenTab> = self
                .panes
                .panes()
                .iter()
                .filter_map(|pane| pane.active_tab().cloned())
                .collect();
            let sidebar = self.sidebar_open.then(|| {
                let tab = self.active_tab();
                sidebar::render(&self.sidebar, &self.open, self.active, tab, &shown, cx)
            });
            let ids: Vec<PaneId> = self.panes.panes().iter().map(|pane| pane.id).collect();
            self.tab_scroll.retain(|id, _| ids.contains(id));
            for id in ids {
                self.tab_scroll.entry(id).or_default();
            }
            let main = tab::render(
                &mut self.open,
                &self.panes,
                &self.tab_scroll,
                self.drop_hint,
                self.focus_handle.clone(),
                toolbar,
                cx,
            );
            // The main area starts under the sidebar's edge, and the edge
            // is drawn over it. A selected first tab has a left border, and
            // beside the edge it showed as a line of 2 px.
            let edge = sidebar.is_some().then(|| {
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(sidebar::WIDTH - px(1.))
                    .w(px(1.))
                    .bg(cx.theme().sidebar_border)
            });
            Some(
                h_flex()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .children(sidebar)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .when(edge.is_some(), |main| main.ml(px(-1.)))
                            .child(main),
                    )
                    .children(edge),
            )
        };
        let body = match body {
            Some(body) => body,
            None => {
                let actions = h_flex()
                    .flex_wrap()
                    .gap_3()
                    .child(
                        empty_state::split_button(
                            "connect",
                            theme::icon(icons::FIX),
                            "Connect receiver",
                            "Serial · TCP",
                            true,
                        )
                        .tooltip(|window, cx| {
                            Tooltip::new("Connect receiver")
                                .action(&ConnectReceiver, None)
                                .build(window, cx)
                        })
                        .on_click(cx.listener(|this, _, window, cx| this.open_connect(window, cx))),
                    )
                    .child(
                        empty_state::split_button(
                            "open-empty",
                            gpui_kit::component::Icon::new(IconName::FolderOpen),
                            "Open recording",
                            ".ubx",
                            false,
                        )
                        .tooltip(|window, cx| {
                            Tooltip::new("Open recording")
                                .action(&OpenRecording, None)
                                .build(window, cx)
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.open_files(cx))),
                    );
                div().flex_1().min_h_0().child(empty_state::start_page(
                    "Use a live receiver or replay a .ubx file.",
                    actions,
                    window,
                    cx,
                ))
            }
        };
        let others: Vec<&OpenReceiver> = self
            .open
            .iter()
            .enumerate()
            .filter(|(ix, _)| *ix != self.active)
            .map(|(_, open)| open)
            .collect();
        let status = status_bar::render(self.open.get(self.active), &others, self.sidebar_open, cx);
        self.toasts.show(&self.open, window, cx);

        let root = v_flex()
            .size_full()
            .track_focus(&self.focus_handle)
            .key_context(tab::KEY_CONTEXT);
        tab::on_pane_actions(root, cx)
            .on_action(cx.listener(|this, _: &ToggleRecording, _, cx| {
                this.toggle_recording(this.cold_start_on_record, cx)
            }))
            .on_action(cx.listener(|this, _: &OpenRecording, _, cx| this.open_files(cx)))
            .on_action(
                cx.listener(|this, _: &ConnectReceiver, window, cx| this.open_connect(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &DisconnectAll, window, cx| this.disconnect_all(window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &OpenQuickOpen, window, cx| this.open_quick_open(window, cx)),
            )
            .on_action(
                cx.listener(|_, _: &OpenSettings, window, cx| settings_dialog::open(window, cx)),
            )
            .on_action(cx.listener(|_, _: &OpenAbout, window, cx| about::open(window, cx)))
            .on_action(cx.listener(|this, _: &CheckForUpdates, window, cx| {
                update::open(this.updater.clone(), window, cx)
            }))
            .on_action(cx.listener(|this, _: &IdentifyReceiver, _, cx| {
                this.with_active_setup(ReceiverSetup::identify, cx)
            }))
            .on_action(cx.listener(|this, _: &AllMessagesOn, _, cx| {
                this.with_active_setup(ReceiverSetup::all_messages_on, cx)
            }))
            .on_action(cx.listener(|this, _: &RestoreMessages, _, cx| {
                this.with_active_setup(ReceiverSetup::restore, cx)
            }))
            .bg(background)
            .text_color(foreground)
            .font(font)
            .child(title_bar)
            .child(body)
            .child(status)
    }
}
