//! The receivers open in the window, and the panes of the main area. The
//! main area is a tree of panes, as in Zed (see `panes.rs`). Each pane has
//! its own tab bar, and each tab shows one panel of one receiver and names
//! both. A tab or a sidebar row can be dragged into another pane, or onto a
//! pane's edge to split the pane there. One replay bar below all panes is
//! the one of the receiver of the focused pane.

use std::collections::HashMap;
use std::rc::Rc;

use gnss_link::tasks::reset::ResetKind;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::empty_state;
use super::message_setup::{ColdStartDue, ReceiverSetup};
use super::panes::{self, Axis, Node, Pane, PaneId, Panes, Place, Side};
use super::receiver::Receiver;
use super::reset;
use super::workspace::Workspace;
use crate::panels::PanelId;
use crate::panels::timeline::Timeline;
use crate::theme::{self, palette};

actions!(
    pane,
    [
        SplitRight, SplitLeft, SplitUp, SplitDown, Compare, JoinPanes, ClosePane, CloseTab,
        ToggleZoom, FocusLeft, FocusRight, FocusUp, FocusDown, FocusPane1, FocusPane2, FocusPane3,
        FocusPane4, FocusPane5, FocusPane6, FocusPane7, FocusPane8, FocusPane9,
    ]
);

/// The key context of the window, for the bindings of the panes.
pub const KEY_CONTEXT: &str = "Workspace";

/// Zed's keys for panes. `secondary` is Cmd on macOS and Ctrl elsewhere.
pub fn bind_keys(cx: &mut App) {
    let context = Some(Rc::new(
        KeyBindingContextPredicate::parse(KEY_CONTEXT).expect("a valid context"),
    ));
    let keys: [(&str, Box<dyn Action>); 23] = [
        ("secondary-\\", Box::new(SplitRight)),
        ("secondary-k right", Box::new(SplitRight)),
        ("secondary-k left", Box::new(SplitLeft)),
        ("secondary-k up", Box::new(SplitUp)),
        ("secondary-k down", Box::new(SplitDown)),
        ("secondary-k c", Box::new(Compare)),
        ("secondary-k j", Box::new(JoinPanes)),
        ("secondary-k w", Box::new(ClosePane)),
        ("secondary-w", Box::new(CloseTab)),
        ("shift-escape", Box::new(ToggleZoom)),
        ("secondary-k secondary-left", Box::new(FocusLeft)),
        ("secondary-k secondary-right", Box::new(FocusRight)),
        ("secondary-k secondary-up", Box::new(FocusUp)),
        ("secondary-k secondary-down", Box::new(FocusDown)),
        ("secondary-1", Box::new(FocusPane1)),
        ("secondary-2", Box::new(FocusPane2)),
        ("secondary-3", Box::new(FocusPane3)),
        ("secondary-4", Box::new(FocusPane4)),
        ("secondary-5", Box::new(FocusPane5)),
        ("secondary-6", Box::new(FocusPane6)),
        ("secondary-7", Box::new(FocusPane7)),
        ("secondary-8", Box::new(FocusPane8)),
        ("secondary-9", Box::new(FocusPane9)),
    ];
    let bindings: Vec<KeyBinding> = keys
        .into_iter()
        .map(|(keys, action)| {
            KeyBinding::load(keys, action, context.clone(), false, None, cx).expect("valid keys")
        })
        .collect();
    cx.bind_keys(bindings);
}

/// One receiver open in the window, with its row in the sidebar.
pub struct OpenReceiver {
    receiver: Entity<Receiver>,
    /// Lives as long as the receiver is open: it holds the saved output
    /// rates and restores them when a recording stops.
    setup: Entity<ReceiverSetup>,
    timeline: Entity<Timeline>,
    /// A panel is built when it is first shown, and kept while its tab is
    /// open, so that it keeps its own state, such as a selected row.
    panels: HashMap<PanelId, AnyView>,
    /// Picks the color of the receiver in the sidebar and in its tabs. It
    /// does not change when another receiver closes.
    color_ix: usize,
    /// Polls the receiver after a reset until it has a fix again.
    reset_poll: Option<Task<()>>,
    /// Redraws the window when the receiver has news.
    _redraw: Subscription,
    /// Sends the cold start that a new recording asks for.
    _cold_start: Subscription,
}

impl OpenReceiver {
    pub fn new(receiver: Entity<Receiver>, color_ix: usize, cx: &mut Context<Workspace>) -> Self {
        let setup = cx.new(|cx| ReceiverSetup::new(receiver.clone(), cx));
        Self {
            _redraw: cx.observe(&receiver, |_, _, cx| cx.notify()),
            _cold_start: cx.subscribe(&setup, |workspace, setup, _: &ColdStartDue, cx| {
                workspace.cold_start_after_record(&setup, cx);
            }),
            timeline: cx.new(|cx| Timeline::new(receiver.clone(), cx)),
            setup,
            receiver,
            panels: HashMap::new(),
            color_ix,
            reset_poll: None,
        }
    }

    pub fn receiver(&self) -> &Entity<Receiver> {
        &self.receiver
    }

    pub fn setup(&self) -> &Entity<ReceiverSetup> {
        &self.setup
    }

    /// Sends a cold, warm, or hot start to the receiver.
    pub fn reset(&mut self, kind: ResetKind, cx: &mut App) {
        self.reset_poll = Some(reset::start(&self.receiver, kind, cx));
        // The receiver loads its configuration from flash at the restart, so
        // the outputs that the message setup turned on in RAM are off again.
        // Turn them on again after the restart, so that a recording keeps all
        // messages. The setup keeps the values it saved first.
        let setup = self.setup.read(cx);
        if setup.has_saved() {
            setup.all_messages_on(cx);
        }
    }

    pub fn color(&self, cx: &App) -> Hsla {
        let series = palette(cx).series;
        series[self.color_ix % series.len()]
    }

    /// The panel, built the first time it is asked for.
    fn panel(&mut self, panel: &PanelId, cx: &mut App) -> AnyView {
        let receiver = self.receiver.clone();
        self.panels
            .entry(panel.clone())
            .or_insert_with(|| panel.build(receiver, cx))
            .clone()
    }

    pub fn forget(&mut self, panel: &PanelId) {
        self.panels.remove(panel);
    }
}

/// Sends the actions of the panes to the workspace.
pub fn on_pane_actions(root: Div, cx: &mut Context<Workspace>) -> Div {
    let split =
        |side| move |this: &mut Workspace, cx: &mut Context<Workspace>| this.split(side, cx);
    let focus = |side| {
        move |this: &mut Workspace, cx: &mut Context<Workspace>| this.focus_neighbor(side, cx)
    };
    let nth = |ix| move |this: &mut Workspace, cx: &mut Context<Workspace>| this.focus_nth(ix, cx);
    root.on_action(cx.listener(move |this, _: &SplitRight, _, cx| split(Side::Right)(this, cx)))
        .on_action(cx.listener(move |this, _: &SplitLeft, _, cx| split(Side::Left)(this, cx)))
        .on_action(cx.listener(move |this, _: &SplitUp, _, cx| split(Side::Up)(this, cx)))
        .on_action(cx.listener(move |this, _: &SplitDown, _, cx| split(Side::Down)(this, cx)))
        .on_action(cx.listener(|this, _: &Compare, _, cx| this.compare(cx)))
        .on_action(cx.listener(|this, _: &JoinPanes, _, cx| this.join_panes(cx)))
        .on_action(cx.listener(|this, _: &ClosePane, _, cx| this.close_pane(cx)))
        .on_action(cx.listener(|this, _: &CloseTab, _, cx| this.close_active_tab(cx)))
        .on_action(cx.listener(|this, _: &ToggleZoom, _, cx| this.toggle_zoom(cx)))
        .on_action(cx.listener(move |this, _: &FocusLeft, _, cx| focus(Side::Left)(this, cx)))
        .on_action(cx.listener(move |this, _: &FocusRight, _, cx| focus(Side::Right)(this, cx)))
        .on_action(cx.listener(move |this, _: &FocusUp, _, cx| focus(Side::Up)(this, cx)))
        .on_action(cx.listener(move |this, _: &FocusDown, _, cx| focus(Side::Down)(this, cx)))
        .on_action(cx.listener(move |this, _: &FocusPane1, _, cx| nth(0)(this, cx)))
        .on_action(cx.listener(move |this, _: &FocusPane2, _, cx| nth(1)(this, cx)))
        .on_action(cx.listener(move |this, _: &FocusPane3, _, cx| nth(2)(this, cx)))
        .on_action(cx.listener(move |this, _: &FocusPane4, _, cx| nth(3)(this, cx)))
        .on_action(cx.listener(move |this, _: &FocusPane5, _, cx| nth(4)(this, cx)))
        .on_action(cx.listener(move |this, _: &FocusPane6, _, cx| nth(5)(this, cx)))
        .on_action(cx.listener(move |this, _: &FocusPane7, _, cx| nth(6)(this, cx)))
        .on_action(cx.listener(move |this, _: &FocusPane8, _, cx| nth(7)(this, cx)))
        .on_action(cx.listener(move |this, _: &FocusPane9, _, cx| nth(8)(this, cx)))
}

/// One tab: a panel of one receiver. While a tab or a sidebar row is
/// dragged, the drag carries its tab.
#[derive(Clone, PartialEq)]
pub struct OpenTab {
    pub receiver: Entity<Receiver>,
    pub panel: PanelId,
}

/// How a receiver gets its data. The orb of a receiver shows it with a dot.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Replay,
    Live,
    Recording,
}

impl Mode {
    pub fn of(receiver: &Receiver) -> Self {
        if receiver.link().recording.is_some() {
            Self::Recording
        } else if receiver.source().is_live() {
            Self::Live
        } else {
            Self::Replay
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Replay => "Replay",
            Self::Live => "Live",
            Self::Recording => "Live, recording",
        }
    }
}

/// The mark of a receiver: a globe in its color. A dot on its corner says
/// Live (green) or Recording (red). A replay has no dot.
pub fn receiver_orb(color: Hsla, mode: Mode, cx: &App) -> Div {
    let theme = cx.theme();
    let dot = match mode {
        Mode::Replay => None,
        Mode::Live => Some(theme.success),
        Mode::Recording => Some(theme.danger),
    };
    div()
        .relative()
        .flex_shrink_0()
        .size(px(14.))
        .child(
            theme::icon(theme::icons::GLOBE)
                .size(px(14.))
                .text_color(color),
        )
        .children(dot.map(|dot| {
            div()
                .absolute()
                .right(px(-2.))
                .bottom(px(-2.))
                .size(px(6.))
                .rounded_full()
                .bg(dot)
        }))
}

/// The orb with a tooltip that says the mode in words. `id` must be unique
/// among its siblings.
pub fn receiver_orb_with_tip(
    id: impl Into<ElementId>,
    color: Hsla,
    mode: Mode,
    cx: &App,
) -> Stateful<Div> {
    receiver_orb(color, mode, cx)
        .id(id)
        .tooltip(move |window, cx| Tooltip::new(mode.label()).build(window, cx))
}

/// What follows the pointer while a tab is dragged: its color, its panel,
/// and its receiver.
pub struct TabPreview {
    title: SharedString,
    label: SharedString,
    color: Hsla,
    mode: Mode,
}

impl TabPreview {
    pub fn build(tab: &OpenTab, color: Hsla, cx: &mut App) -> Entity<Self> {
        let preview = Self {
            title: tab.panel.title(),
            label: tab.receiver.read(cx).label(),
            color,
            mode: Mode::of(tab.receiver.read(cx)),
        };
        cx.new(|_| preview)
    }
}

impl Render for TabPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        h_flex()
            .gap_1p5()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(theme.primary)
            .bg(theme.popover)
            .text_sm()
            .text_color(theme.foreground)
            .font(crate::theme::body_font(theme.font_family.clone(), cx))
            .child(receiver_orb(self.color, self.mode, cx))
            .child(self.title.clone())
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(self.label.clone()),
            )
    }
}

/// A divider between two children of a split, while it is dragged.
#[derive(Clone, Copy)]
struct DraggedDivider {
    split: usize,
    /// The divider is before this child.
    ix: usize,
}

/// Where a dragged tab lands if it is dropped now: in this pane, or in a
/// new pane at this side of it.
pub type DropHint = Option<(PaneId, Option<Side>)>;

/// What every pane needs to know to draw itself.
struct Frame {
    focus: PaneId,
    /// More than one pane is on screen, so the focus needs a mark.
    many: bool,
    /// The tree has more than one pane.
    split: bool,
    zoomed: bool,
    can_compare: bool,
    hint: DropHint,
    dragging: bool,
    action_context: FocusHandle,
    tab_scroll: HashMap<PaneId, ScrollHandle>,
}

/// The panes and the replay bar of the receiver of the focused pane.
/// `overlay` lies over the panes, but not over the replay bar.
pub fn render(
    open: &mut [OpenReceiver],
    panes: &Panes<OpenTab>,
    tab_scroll: &HashMap<PaneId, ScrollHandle>,
    hint: DropHint,
    action_context: FocusHandle,
    overlay: Option<AnyElement>,
    cx: &mut Context<Workspace>,
) -> impl IntoElement + use<> {
    let frame = Frame {
        focus: panes.focused().id,
        many: panes.panes().len() > 1 && panes.zoomed().is_none(),
        split: panes.panes().len() > 1,
        zoomed: panes.zoomed().is_some(),
        can_compare: open.len() > 1 && panes.active_tab().is_some(),
        hint,
        dragging: cx.has_active_drag(),
        action_context,
        tab_scroll: tab_scroll.clone(),
    };
    let tree = match panes.zoomed() {
        Some(pane) => render_pane(open, pane, &frame, cx),
        None => render_node(open, panes.root(), &frame, cx),
    };
    let timeline = panes
        .active_tab()
        .and_then(|tab| open.iter().find(|o| o.receiver() == &tab.receiver))
        .map(|owner| owner.timeline.clone());
    v_flex()
        .size_full()
        .child(
            div()
                .relative()
                .flex()
                .flex_1()
                .min_h_0()
                .child(tree)
                .children(overlay),
        )
        .children(timeline)
}

/// A pane, or a split with its children side by side or one above the
/// other. Each node grows to fill its parent.
fn render_node(
    open: &mut [OpenReceiver],
    node: &Node<OpenTab>,
    frame: &Frame,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let split = match node {
        Node::Pane(pane) => return render_pane(open, pane, frame, cx),
        Node::Split(split) => split,
    };
    let (id, axis, row) = (split.id, split.axis, split.axis == Axis::Row);
    let children: Vec<AnyElement> = split
        .children
        .iter()
        .zip(&split.sizes)
        .map(|(child, size)| {
            div()
                .flex()
                .flex_basis(px(0.))
                .flex_grow(*size)
                .min_w_0()
                .min_h_0()
                .child(render_node(open, child, frame, cx))
                .into_any_element()
        })
        .collect();
    // The dividers lie over the edges of the children, so the children keep
    // their exact shares and a divider is easy to grab.
    let line = cx.theme().border;
    let mut start = 0.0;
    let dividers: Vec<AnyElement> = split.sizes[..split.sizes.len() - 1]
        .iter()
        .enumerate()
        .map(|(ix, size)| {
            start += size;
            divider(id, ix + 1, row, start, line)
        })
        .collect();
    div()
        .id(SharedString::from(format!("split-{id}")))
        .relative()
        .flex()
        .when(!row, |split| split.flex_col())
        .flex_1()
        .min_w_0()
        .min_h_0()
        .on_drag_move(
            cx.listener(move |this, event: &DragMoveEvent<DraggedDivider>, _, cx| {
                let dragged = *event.drag(cx);
                if dragged.split != id {
                    return;
                }
                let (pointer, bounds) = (event.event.position, event.bounds);
                let at = match axis {
                    Axis::Row => (pointer.x - bounds.origin.x) / bounds.size.width,
                    Axis::Column => (pointer.y - bounds.origin.y) / bounds.size.height,
                };
                this.resize_split(id, dragged.ix, at, cx);
            }),
        )
        .children(children)
        .children(dividers)
        .into_any_element()
}

/// A line between two children that can be dragged. `at` is where it is,
/// as a fraction of the split.
fn divider(split: usize, ix: usize, row: bool, at: f32, color: Hsla) -> AnyElement {
    const GRIP: f32 = 7.;
    let handle = div()
        .id(SharedString::from(format!("divider-{split}-{ix}")))
        .absolute()
        .flex()
        .justify_center()
        .items_center()
        .on_drag(DraggedDivider { split, ix }, |_, _, _, cx| {
            cx.new(|_| EmptyView)
        });
    // The line covers the first pixel of the next pane, where the left
    // border of its selected first tab is, so the two show as one line.
    let line = div().bg(color);
    if row {
        handle
            .top_0()
            .bottom_0()
            .left(relative(at))
            .ml(px(-GRIP / 2.))
            .w(px(GRIP))
            .pl(px(GRIP / 2.))
            .justify_start()
            .cursor_col_resize()
            .child(line.w(px(1.)).h_full())
            .into_any_element()
    } else {
        handle
            .left_0()
            .right_0()
            .top(relative(at))
            .mt(px(-GRIP / 2.))
            .h(px(GRIP))
            .pt(px(GRIP / 2.))
            .items_start()
            .cursor_row_resize()
            .child(line.h(px(1.)).w_full())
            .into_any_element()
    }
}

/// One pane: its tab bar with the pane buttons, and the panel of its
/// selected tab.
fn render_pane(
    open: &mut [OpenReceiver],
    pane: &Pane<OpenTab>,
    frame: &Frame,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let id = pane.id;
    let theme = cx.theme();
    let (muted, primary, drop_bg) = (theme.muted_foreground, theme.primary, theme.drop_target);
    let mono = crate::theme::data_font(cx);
    let italic_theme = mono.style == FontStyle::Italic;
    let focused = frame.many && id == frame.focus;
    let find = |receiver: &Entity<Receiver>, open: &[OpenReceiver]| {
        open.iter().position(|o| o.receiver() == receiver)
    };

    let mut tab_items: Vec<Tab> = Vec::new();
    for (ix, tab) in pane.tabs.iter().enumerate() {
        let Some(owner) = find(&tab.receiver, open).map(|ix| &open[ix]) else {
            continue;
        };
        let color = owner.color(cx);
        let close = Button::new(SharedString::from(format!("close-tab-{id}-{ix}")))
            .ghost()
            .xsmall()
            .icon(IconName::Close)
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.close_tab(id, ix, cx);
            }));
        let preview = pane.preview == Some(ix);
        let suffix = h_flex()
            .gap_1()
            .when(!italic_theme, |suffix| suffix.not_italic())
            .when(preview && italic_theme, |suffix| {
                suffix.child(Icon::new(IconName::Eye).size_3().text_color(muted))
            })
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(owner.receiver.read(cx).label()),
            )
            .child(close);
        let mode = Mode::of(owner.receiver.read(cx));
        let item = Tab::new()
            // The tab puts no space before its prefix, and pads its label
            // by 12 px after a gap of 4 px. The orb gets 10 px on each side.
            .prefix(
                div()
                    .pl_2p5()
                    .mr(px(-6.))
                    .child(receiver_orb(color, mode, cx)),
            )
            .label(tab.panel.title())
            .suffix(suffix)
            .when(matches!(tab.panel, PanelId::Message(_)), |item| {
                item.font(mono.clone())
            })
            .when(preview, |item| {
                item.italic().tooltip(|window, cx| {
                    Tooltip::new("Double-click to keep this tab").build(window, cx)
                })
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                this.click_tab(id, ix, event.click_count() == 2, cx)
            }))
            .on_drag(tab.clone(), move |tab, _, _, cx| {
                TabPreview::build(tab, color, cx)
            })
            .drag_over::<OpenTab>(move |style, _, _, _| style.bg(drop_bg))
            .on_drop(cx.listener(move |this, dragged: &OpenTab, _, cx| {
                this.drop_tab(dragged.clone(), id, Place::Before(ix), cx)
            }))
            // The selected tab of the focused pane has a line on top. An
            // inset shadow draws it over the whole tab, which a child
            // cannot: a child lies in the box of the label.
            .when(focused && ix == pane.active, |item| {
                item.shadow(vec![BoxShadow {
                    color: primary,
                    offset: point(px(0.), px(2.)),
                    blur_radius: px(0.),
                    spread_radius: px(0.),
                    inset: true,
                }])
            });
        tab_items.push(item);
    }

    let selected = pane.active_tab().map(|tab| tab.panel.title());
    let tab_bar = TabBar::new(SharedString::from(format!("panels-{id}")))
        .selected_index(if pane.tabs.is_empty() {
            usize::MAX
        } else {
            pane.active
        })
        .children(tab_items)
        // The space after the last tab takes a tab at the end of the pane.
        .last_empty_space(
            div()
                .id(SharedString::from(format!("tab-end-{id}")))
                .flex_1()
                .h_full()
                .drag_over::<OpenTab>(move |style, _, _, _| style.bg(drop_bg))
                .on_drop(cx.listener(move |this, dragged: &OpenTab, _, cx| {
                    this.drop_tab(dragged.clone(), id, Place::End, cx)
                })),
        )
        .suffix(pane_buttons(id, selected, frame, cx));
    let tab_bar = match frame.tab_scroll.get(&id) {
        Some(scroll) => tab_bar.track_scroll(scroll),
        None => tab_bar,
    };

    let content = match pane.active_tab() {
        Some(tab) => match find(&tab.receiver, open) {
            Some(owner) => {
                let view = open[owner].panel(&tab.panel, cx);
                div().size_full().child(view).into_any_element()
            }
            None => div().into_any_element(),
        },
        None => empty_state::render(
            "Nothing open",
            "Pick a view, a chart, or a message type of a receiver in the sidebar.",
            cx,
        )
        .into_any_element(),
    };
    let overlay = frame
        .hint
        .filter(|(pane, _)| frame.dragging && *pane == id)
        .map(|(_, side)| drop_overlay(side, drop_bg, primary));
    let body = div()
        .id(SharedString::from(format!("pane-body-{id}")))
        .relative()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .on_drag_move(
            cx.listener(move |this, event: &DragMoveEvent<OpenTab>, _, cx| {
                let (pointer, bounds) = (event.event.position, event.bounds);
                let hint = bounds.contains(&pointer).then(|| {
                    let x = (pointer.x - bounds.origin.x) / bounds.size.width;
                    let y = (pointer.y - bounds.origin.y) / bounds.size.height;
                    (id, panes::drop_zone(x, y))
                });
                this.hover_drop(id, hint, cx);
            }),
        )
        .on_drop(cx.listener(move |this, dragged: &OpenTab, _, cx| {
            let place = match this.drop_hint() {
                Some((pane, Some(side))) if pane == id => Place::Split(side),
                _ => Place::End,
            };
            this.drop_tab(dragged.clone(), id, place, cx)
        }))
        .child(content)
        .children(overlay);

    v_flex()
        .id(SharedString::from(format!("pane-{id}")))
        .flex_1()
        .min_w_0()
        .min_h_0()
        // A press anywhere in a pane focuses it, before a button or a tab
        // gets the click.
        .capture_any_mouse_down(cx.listener(move |this, _, _, cx| this.focus_pane(id, cx)))
        // A lone pane without tabs has nothing in its tab bar: its buttons
        // are off, and the body takes a dropped tab. In a split, the bar
        // stays for Close pane.
        .when(frame.split || !pane.tabs.is_empty(), |column| {
            column.child(tab_bar)
        })
        .child(body)
        .into_any_element()
}

/// The part of a pane where a dragged tab lands: a half at the side it
/// splits, or all of it.
fn drop_overlay(side: Option<Side>, fill: Hsla, outline: Hsla) -> Div {
    let overlay = div()
        .absolute()
        .bg(fill)
        .border_1()
        .border_color(outline)
        .rounded_sm();
    match side {
        None => overlay.top_0().bottom_0().left_0().right_0(),
        Some(Side::Left) => overlay.top_0().bottom_0().left_0().w(relative(0.5)),
        Some(Side::Right) => overlay.top_0().bottom_0().right_0().w(relative(0.5)),
        Some(Side::Up) => overlay.left_0().right_0().top_0().h(relative(0.5)),
        Some(Side::Down) => overlay.left_0().right_0().bottom_0().h(relative(0.5)),
    }
}

/// Compare, Split right, and the menu of the pane. A press in the pane
/// focuses it first, so they act on this pane.
fn pane_buttons(
    id: PaneId,
    selected: Option<SharedString>,
    frame: &Frame,
    cx: &mut Context<Workspace>,
) -> impl IntoElement + use<> {
    let context = frame.action_context.clone();
    let can_compare = frame.can_compare;
    let compare_label: SharedString = match &selected {
        Some(title) => format!("Compare {title} in all receivers").into(),
        None => "Compare in all receivers".into(),
    };
    let (split, zoomed) = (frame.split, frame.zoomed);
    let zoom_label = if zoomed { "Zoom out" } else { "Zoom this pane" };
    h_flex()
        .h_full()
        .px_1()
        .gap_0p5()
        .child(
            Button::new(SharedString::from(format!("compare-{id}")))
                .ghost()
                .xsmall()
                .icon(IconName::LayoutDashboard)
                .tooltip_with_action(compare_label.clone(), &Compare, Some(KEY_CONTEXT))
                .disabled(!can_compare)
                .on_click(cx.listener(|this, _, _, cx| this.compare(cx))),
        )
        .child(
            Button::new(SharedString::from(format!("split-right-{id}")))
                .ghost()
                .xsmall()
                .icon(IconName::PanelRight)
                .tooltip_with_action("Split right", &SplitRight, Some(KEY_CONTEXT))
                .disabled(selected.is_none())
                .on_click(cx.listener(|this, _, _, cx| this.split(Side::Right, cx))),
        )
        .child(
            Button::new(SharedString::from(format!("pane-menu-{id}")))
                .ghost()
                .xsmall()
                .icon(IconName::Ellipsis)
                .tooltip("Pane actions")
                .dropdown_menu_with_anchor(Anchor::TopRight, move |menu: PopupMenu, _, _| {
                    let none = selected.is_none();
                    menu.min_w(px(260.))
                        .action_context(context.clone())
                        .menu_with_disabled("Split right", Box::new(SplitRight), none)
                        .menu_with_disabled("Split left", Box::new(SplitLeft), none)
                        .menu_with_disabled("Split up", Box::new(SplitUp), none)
                        .menu_with_disabled("Split down", Box::new(SplitDown), none)
                        .separator()
                        .menu_with_disabled(compare_label.clone(), Box::new(Compare), !can_compare)
                        .menu_with_disabled(zoom_label, Box::new(ToggleZoom), !split)
                        .separator()
                        .menu_with_disabled("Join all panes", Box::new(JoinPanes), !split)
                        .menu_with_disabled("Close pane", Box::new(ClosePane), !split)
                }),
        )
}
