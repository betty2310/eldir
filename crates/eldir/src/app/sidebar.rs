//! The list at the left of the window: the open receivers, and below them
//! one list of everything the selected receiver can show. Each view has the
//! same place for all receivers, so the list does not grow with the number
//! of receivers. A click on a receiver selects it, and the selection follows
//! the focused pane. A click on a row previews the item in the focused pane.
//! A row can also be dragged into a pane, or onto a pane's edge to open it
//! in a new split, and its Compare button opens the view for all receivers.
//! The Messages group shows the pinned message types only, until it is
//! opened. The menu of a receiver has the actions of that receiver.

use gnss_core::state::ReceiverState;
use gnss_link::tasks::reset::ResetKind;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};

use super::connect;
use super::message_setup::ReceiverSetup;
use super::overview;
use super::receiver::Receiver;
use super::reset;
use super::tab::{Mode, OpenReceiver, OpenTab, TabPreview, receiver_orb_with_tip};
use super::workspace::{Workspace, device_text};
use crate::panels::{Group, PanelId};
use crate::settings;
use crate::theme::{self, icons};

pub const WIDTH: Pixels = px(232.);

/// The name of the hover group of a row. A row shows its buttons while the
/// pointer is over it.
const ROW: &str = "sidebar-row";

/// The groups in the order of the list. Messages are last: their number
/// changes, and the groups above then keep their places.
const GROUPS: [Group; 4] = [Group::Views, Group::Charts, Group::Tools, Group::Messages];

fn group_key(group: Group) -> &'static str {
    match group {
        Group::Views => "views",
        Group::Charts => "charts",
        Group::Tools => "tools",
        Group::Messages => "messages",
    }
}

fn group_title(group: Group) -> &'static str {
    match group {
        Group::Views => "Views",
        Group::Charts => "Charts",
        Group::Tools => "Tools",
        Group::Messages => "Messages",
    }
}

/// The icon of a group. Quick open marks each view with it.
pub fn group_icon(group: Group) -> IconName {
    match group {
        Group::Views => IconName::LayoutDashboard,
        Group::Charts => IconName::ChartPie,
        Group::Tools => IconName::SquareTerminal,
        Group::Messages => IconName::Inbox,
    }
}

/// What the user chose in the sidebar. It lasts from one run to the next.
#[derive(Clone, Debug, PartialEq)]
struct Choices {
    /// The groups that do not show their rows.
    closed: Vec<Group>,
    /// The message types that show also when the Messages group is closed,
    /// by name.
    pins: Vec<SharedString>,
}

impl Default for Choices {
    /// A receiver with all messages on has more than 50 message types, so
    /// the Messages group starts closed, with the three types that the
    /// position and the security views read.
    fn default() -> Self {
        Self {
            closed: vec![Group::Messages],
            pins: ["MON-RF", "NAV-PVT", "SEC-SIG"].map(Into::into).to_vec(),
        }
    }
}

impl Choices {
    /// Reads what it knows and keeps the default for a list that is missing
    /// or not valid.
    fn from_json(value: &Value) -> Self {
        let names = |key: &str| -> Option<Vec<&str>> {
            value
                .get(key)?
                .as_array()?
                .iter()
                .map(Value::as_str)
                .collect()
        };
        let default = Self::default();
        Self {
            closed: names("closed").map_or(default.closed, |keys| {
                let closed = |group: &Group| keys.contains(&group_key(*group));
                GROUPS.into_iter().filter(closed).collect()
            }),
            pins: names("pins").map_or(default.pins, |pins| {
                pins.into_iter().map(SharedString::new).collect()
            }),
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "closed": self.closed.iter().map(|group| group_key(*group)).collect::<Vec<_>>(),
            "pins": self.pins.iter().map(|pin| pin.as_ref()).collect::<Vec<_>>(),
        })
    }

    fn toggle_group(&mut self, group: Group) {
        match self.closed.iter().position(|closed| *closed == group) {
            Some(ix) => drop(self.closed.remove(ix)),
            None => self.closed.push(group),
        }
    }

    /// Pins stay in the order of their names, as the message list is.
    fn toggle_pin(&mut self, name: SharedString) {
        match self.pins.binary_search(&name) {
            Ok(ix) => drop(self.pins.remove(ix)),
            Err(ix) => self.pins.insert(ix, name),
        }
    }
}

/// The state of the sidebar: the choices of the user and the text of the
/// message filter.
pub struct SidebarState {
    choices: Choices,
    /// Saves the choices after a change. A measurement saves nothing.
    saves: bool,
    filter: Entity<InputState>,
    _filter_changed: Subscription,
}

impl SidebarState {
    pub fn new(saves: bool, window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let mut choices = saves
            .then(settings::load_sidebar)
            .flatten()
            .map_or_else(Choices::default, |value| Choices::from_json(&value));
        choices.pins.sort();
        choices.pins.dedup();
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter messages"));
        Self {
            choices,
            saves,
            _filter_changed: cx.subscribe(&filter, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            filter,
        }
    }

    /// Shows or hides the rows of a group.
    pub fn toggle_group(&mut self, group: Group) {
        self.choices.toggle_group(group);
        self.save();
    }

    /// Pins a message type, or takes its pin away.
    pub fn toggle_pin(&mut self, name: SharedString) {
        self.choices.toggle_pin(name);
        self.save();
    }

    fn save(&self) {
        if self.saves {
            // Without the file the choices hold until the app quits.
            let _ = settings::save_sidebar(self.choices.to_json());
        }
    }
}

pub fn render(
    state: &SidebarState,
    open: &[OpenReceiver],
    selected: usize,
    active_tab: Option<&OpenTab>,
    shown: &[OpenTab],
    cx: &mut Context<Workspace>,
) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let (bg, border) = (theme.sidebar, theme.sidebar_border);
    let receivers: Vec<AnyElement> = open
        .iter()
        .enumerate()
        .map(|(ix, open)| receiver_row(ix, open, ix == selected, cx))
        .collect();
    let views = open
        .get(selected)
        .map(|receiver| view_list(state, open, receiver, active_tab, shown, cx));
    v_flex()
        .w(WIDTH)
        .flex_shrink_0()
        .h_full()
        .bg(bg)
        .border_r_1()
        .border_color(border)
        .child(
            v_flex()
                .flex_shrink_0()
                .border_b_1()
                .border_color(border)
                .children(receivers),
        )
        .child(
            v_flex()
                .id("sidebar-items")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .pb_3()
                .children(views),
        )
}

/// One open receiver. The selected one has its views in the list below.
fn receiver_row(
    ix: usize,
    open: &OpenReceiver,
    selected: bool,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let (label, module, live, mode, summary) = {
        let receiver = open.receiver().read(cx);
        (
            receiver.label(),
            connect::module(receiver),
            receiver.source().is_live(),
            Mode::of(receiver),
            overview::summarize(receiver.snapshot()),
        )
    };
    let theme = cx.theme();
    let (fg, hover, accent, bar) = (
        theme.sidebar_foreground,
        theme.list_hover,
        theme.sidebar_accent,
        theme.primary,
    );
    let color = open.color(cx);
    h_flex()
        .relative()
        .h(px(30.))
        .pr_1()
        .gap_1()
        .when(selected, |row| row.bg(accent).child(selection_bar(bar)))
        .child(
            h_flex()
                .id(("sidebar-receiver", ix))
                .flex_1()
                .min_w_0()
                .h_full()
                .pl_2()
                .gap_1p5()
                .text_sm()
                .text_color(fg)
                .cursor_pointer()
                .when(!selected, |row| row.hover(move |style| style.bg(hover)))
                .child(receiver_orb_with_tip("orb", color, mode, cx))
                .child(div().min_w_0().truncate().child(label))
                .children(module.map(|module| device_text(module, cx).flex_shrink_0()))
                .child(overview::badges("marks", &summary, cx))
                .on_click(cx.listener(move |this, _, _, cx| this.show_receiver(ix, cx))),
        )
        .child(receiver_menu(ix, live, open.setup().clone(), cx))
        .into_any_element()
}

/// The line at the left of the selected receiver and of the selected row.
fn selection_bar(color: Hsla) -> Div {
    div()
        .absolute()
        .left_0()
        .top_1()
        .bottom_1()
        .w(px(2.))
        .rounded_sm()
        .bg(color)
}

/// The groups of the selected receiver with their rows.
fn view_list(
    state: &SidebarState,
    open: &[OpenReceiver],
    selected: &OpenReceiver,
    active_tab: Option<&OpenTab>,
    shown: &[OpenTab],
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let receiver = selected.receiver().clone();
    let color = selected.color(cx);
    let messages = message_rows(receiver.read(cx).state());
    let can_compare = open.len() > 1;
    let muted = cx.theme().muted_foreground;
    let new_row = |panel: PanelId, cx: &App| {
        let tab = OpenTab {
            receiver: receiver.clone(),
            panel,
        };
        let mark = if active_tab == Some(&tab) {
            Mark::Selected
        } else if shown.contains(&tab) {
            Mark::Shown
        } else {
            Mark::None
        };
        // The receivers that have this view on screen. The marks of the
        // row already say it when the selected receiver is the only one.
        let shows = |receiver: &Entity<Receiver>| {
            shown
                .iter()
                .any(|shown| shown.receiver == *receiver && shown.panel == tab.panel)
        };
        let others = open
            .iter()
            .any(|open| *open.receiver() != receiver && shows(open.receiver()));
        let on_screen: Vec<(Hsla, SharedString)> = open
            .iter()
            .filter(|open| others && shows(open.receiver()))
            .map(|open| (open.color(cx), open.receiver().read(cx).label()))
            .collect();
        Row {
            tab,
            color,
            rate: None,
            pinned: None,
            mark,
            on_screen,
            can_compare,
        }
    };

    let mut list = v_flex();
    for group in GROUPS {
        let is_open = !state.choices.closed.contains(&group);
        let count = (group == Group::Messages).then_some(messages.len());
        list = list.child(group_header(group, is_open, count, cx));
        if group != Group::Messages {
            if is_open {
                let rows = PanelId::ALL.into_iter().filter(|id| id.group() == group);
                for panel in rows {
                    let row = new_row(panel, cx);
                    list = list.child(view_row(row, cx));
                }
            }
            continue;
        }
        let message_row = |name: &SharedString, rate: Rate, pinned: bool, cx: &App| Row {
            rate: Some(rate),
            pinned: Some(pinned),
            ..new_row(PanelId::Message(name.clone()), cx)
        };
        let pins = &state.choices.pins;
        for name in pins {
            let rate = messages
                .iter()
                .find(|(arrived, _)| arrived == name)
                .map_or_else(|| ("no data".into(), false), |(_, rate)| rate.clone());
            let row = message_row(name, rate, true, cx);
            list = list.child(view_row(row, cx));
        }
        if !is_open {
            continue;
        }
        let query = state.filter.read(cx).value().trim().to_lowercase();
        let has_query =
            |name: &SharedString| query.is_empty() || name.to_lowercase().contains(&query);
        let rest: Vec<&(SharedString, Rate)> = messages
            .iter()
            .filter(|(name, _)| !pins.contains(name) && has_query(name))
            .collect();
        // The pinned rows above the filter always show, so a pinned type
        // that matches is a match too.
        let note = if messages.is_empty() {
            Some("None yet")
        } else if rest.is_empty() && !pins.iter().any(has_query) {
            Some("No message type matches")
        } else {
            None
        };
        list = list.child(
            div().pl_6().pr_2().py_0p5().child(
                Input::new(&state.filter)
                    .xsmall()
                    .cleanable(true)
                    .prefix(Icon::new(IconName::Search).size_3().text_color(muted)),
            ),
        );
        for (name, rate) in rest {
            let row = message_row(name, rate.clone(), false, cx);
            list = list.child(view_row(row, cx));
        }
        list = list.children(note.map(|note| {
            div()
                .pl_7()
                .pr_3()
                .py_1()
                .text_xs()
                .text_color(muted)
                .child(note)
        }));
    }
    list.into_any_element()
}

/// The heading of a group. A click shows or hides its rows.
fn group_header(
    group: Group,
    is_open: bool,
    count: Option<usize>,
    cx: &mut Context<Workspace>,
) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let (muted, hover) = (theme.muted_foreground, theme.list_hover);
    let (title, icon) = (group_title(group), group_icon(group));
    h_flex()
        .id((
            "sidebar-group",
            GROUPS.iter().position(|g| *g == group).unwrap_or(0),
        ))
        .gap_2()
        .px_3()
        .pt_2()
        .pb_1()
        .text_xs()
        .text_color(muted)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .child(Icon::new(icon).size_3p5())
        .child(title)
        .children(count.map(|count| count.to_string()))
        .child(div().flex_1())
        .child(
            Icon::new(if is_open {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            })
            .size_3(),
        )
        .on_click(cx.listener(move |this, _, _, cx| this.toggle_sidebar_group(group, cx)))
}

/// The actions of one receiver: identify it, turn all messages on or
/// restore them, and restart it for a live one, and close it.
fn receiver_menu(
    ix: usize,
    live: bool,
    setup: Entity<ReceiverSetup>,
    cx: &mut Context<Workspace>,
) -> impl IntoElement + use<> {
    let has_saved = setup.read(cx).has_saved();
    let workspace = cx.entity().downgrade();
    Button::new(("receiver-menu", ix))
        .ghost()
        .xsmall()
        .icon(IconName::Ellipsis)
        .tooltip("Receiver actions")
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu: PopupMenu, _, _| {
            let mut menu = menu.min_w(px(200.));
            if live {
                let run = |run: fn(&ReceiverSetup, &App)| {
                    let setup = setup.clone();
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| run(setup.read(cx), cx)
                };
                let messages = if has_saved {
                    PopupMenuItem::new("Restore messages").on_click(run(ReceiverSetup::restore))
                } else {
                    PopupMenuItem::new("Turn on all messages")
                        .on_click(run(ReceiverSetup::all_messages_on))
                };
                menu = menu
                    .item(PopupMenuItem::new("Identify").on_click(run(ReceiverSetup::identify)))
                    .item(messages)
                    .separator();
                for kind in ResetKind::ALL {
                    let workspace = workspace.clone();
                    menu = menu.item(reset::menu_item(kind, move |_, _, cx| {
                        let _ = workspace
                            .update(cx, |this, cx| this.reset_receivers(Some(ix), kind, cx));
                    }));
                }
                menu = menu.separator();
            }
            let workspace = workspace.clone();
            menu.item(
                PopupMenuItem::new("Close this receiver").on_click(move |_, _, cx| {
                    let _ = workspace.update(cx, |this, cx| this.close_receiver(ix, cx));
                }),
            )
        })
}

/// The rate of a message type as text, and whether the type still arrives.
type Rate = (SharedString, bool);

/// How a row shows that its panel is on screen.
#[derive(Clone, Copy, PartialEq)]
enum Mark {
    None,
    /// The selected tab of the focused pane.
    Selected,
    /// The selected tab of another pane.
    Shown,
}

/// One row of the list: a panel of the selected receiver.
struct Row {
    tab: OpenTab,
    /// The color of the receiver, for the row while it is dragged.
    color: Hsla,
    /// For a message type: its rate.
    rate: Option<Rate>,
    /// For a message type: whether it is pinned.
    pinned: Option<bool>,
    mark: Mark,
    /// The color and the name of each receiver that has this view on
    /// screen, when a receiver other than the selected one has it.
    on_screen: Vec<(Hsla, SharedString)>,
    /// More than one receiver is open, so the row has a Compare button.
    can_compare: bool,
}

fn view_row(row: Row, cx: &mut Context<Workspace>) -> AnyElement {
    let theme = cx.theme();
    let selected = row.mark == Mark::Selected;
    let stopped = row.rate.as_ref().is_some_and(|(_, live)| !live);
    let (muted, fg) = (theme.muted_foreground, theme.sidebar_foreground);
    let text = if stopped { muted } else { fg };
    let (hover, accent, bar) = (theme.list_hover, theme.sidebar_accent, theme.primary);
    let mono = theme::data_font(cx);
    let is_message = row.rate.is_some();
    let title = row.tab.panel.title();
    let (tab, color) = (row.tab, row.color);
    let id = SharedString::from(format!(
        "sidebar-{}-{}-{title}",
        tab.receiver.entity_id(),
        tab.panel.key()
    ));

    let pin = row.pinned.map(|pinned| {
        let name = title.clone();
        let button = Button::new("pin")
            .ghost()
            .xsmall()
            .icon(theme::icon(icons::PIN).text_color(if pinned { fg } else { muted }))
            .tooltip(if pinned {
                "Unpin"
            } else {
                "Pin: show it when Messages is closed"
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_sidebar_pin(name.clone(), cx);
            }));
        div()
            .flex_shrink_0()
            .when(!pinned, |pin| {
                pin.invisible().group_hover(ROW, |style| style.visible())
            })
            .child(button)
    });
    let dots = (!row.on_screen.is_empty()).then(|| {
        let names: Vec<&str> = row
            .on_screen
            .iter()
            .map(|(_, name)| name.as_ref())
            .collect();
        let tip = SharedString::from(format!("On screen for {}", names.join(", ")));
        h_flex()
            .id("on-screen")
            .gap(px(3.))
            .children(
                row.on_screen
                    .iter()
                    .map(|(color, _)| div().size(px(6.)).rounded_full().bg(*color)),
            )
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
    });
    // The Compare button takes the place of the dots while the pointer is
    // over the row. The selected row shows it when it has no dots.
    let stays = selected && dots.is_none();
    let compare = row.can_compare.then(|| {
        let panel = tab.panel.clone();
        let button = Button::new("compare")
            .ghost()
            .xsmall()
            .icon(IconName::LayoutDashboard)
            .tooltip(format!("Compare {title} in all receivers"))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.compare_panel(panel.clone(), cx);
            }));
        div()
            .absolute()
            .right_0()
            .when(!stays, |compare| {
                compare
                    .invisible()
                    .group_hover(ROW, |style| style.visible())
            })
            .child(button)
    });
    let slot = (dots.is_some() || compare.is_some()).then(|| {
        h_flex()
            .relative()
            .flex_shrink_0()
            .justify_end()
            .min_w(px(22.))
            .h_full()
            .children(dots.map(|dots| {
                div()
                    .when(compare.is_some(), |dots| {
                        dots.group_hover(ROW, |style| style.invisible())
                    })
                    .child(dots)
            }))
            .children(compare)
    });

    h_flex()
        .id(id)
        .group(ROW)
        .relative()
        .h(px(26.))
        .pl_7()
        .pr_1()
        .gap_1p5()
        .text_sm()
        .text_color(text)
        .cursor_pointer()
        .when(is_message, |row| row.font(mono).text_xs())
        .when(slot.is_none(), |row| row.pr_3())
        .when(selected, |row| row.bg(accent).child(selection_bar(bar)))
        .when(row.mark == Mark::Shown, |row| row.bg(hover.opacity(0.5)))
        .when(!selected, |row| row.hover(move |style| style.bg(hover)))
        .child(div().flex_1().min_w_0().truncate().child(title))
        .children(row.rate.map(|(rate, _)| {
            div()
                .flex_shrink_0()
                .text_xs()
                .text_color(muted)
                .child(rate)
        }))
        .children(pin)
        .children(slot)
        .on_drag(tab.clone(), move |tab, _, _, cx| {
            TabPreview::build(tab, color, cx)
        })
        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
            this.click_sidebar(tab.clone(), event.click_count() == 2, cx);
        }))
        .into_any_element()
}

/// Each message type that arrived, with its rate and whether it still
/// arrives. The rate is the message monitor's rate over the last seconds,
/// so a type that stops goes to 0 Hz.
fn message_rows(state: &ReceiverState) -> Vec<(SharedString, Rate)> {
    state
        .messages
        .rows()
        .into_iter()
        .map(|row| {
            let live = row.rate_hz > 0.;
            let rate = if live {
                format_rate(row.rate_hz)
            } else {
                "stopped".to_owned()
            };
            (SharedString::from(&row.name), (rate.into(), live))
        })
        .collect()
}

fn format_rate(hz: f64) -> String {
    if hz >= 9.95 {
        format!("{hz:.0} Hz")
    } else {
        format!("{hz:.1} Hz").replace(".0 Hz", " Hz")
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Choices, format_rate};
    use crate::panels::Group;

    #[test]
    fn choices_read_what_they_wrote_and_keep_defaults_for_bad_lists() {
        let mut choices = Choices::default();
        assert_eq!(choices.closed, [Group::Messages]);
        choices.toggle_group(Group::Messages);
        choices.toggle_group(Group::Charts);
        choices.toggle_pin("NAV-PVT".into());
        choices.toggle_pin("NAV-CLOCK".into());
        // Pins stay in the order of the message list.
        assert_eq!(choices.pins, ["MON-RF", "NAV-CLOCK", "SEC-SIG"]);
        assert_eq!(choices.closed, [Group::Charts]);
        assert_eq!(Choices::from_json(&choices.to_json()), choices);

        // No pins and no closed groups are choices too, not missing values.
        let none = Choices::from_json(&json!({ "closed": [], "pins": [] }));
        assert!(none.closed.is_empty() && none.pins.is_empty());
        let bad = Choices::from_json(&json!({ "closed": "all", "pins": [1, 2] }));
        assert_eq!(bad, Choices::default());
    }

    #[test]
    fn writes_whole_rates_without_a_decimal() {
        assert_eq!(format_rate(1.0), "1 Hz");
        assert_eq!(format_rate(0.83), "0.8 Hz");
        assert_eq!(format_rate(25.0), "25 Hz");
        assert_eq!(format_rate(9.99), "10 Hz");
    }
}
