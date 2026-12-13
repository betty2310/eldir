//! Quick open (Cmd-P): a search field over each view of each open receiver,
//! as the file finder of Zed. The receiver that the sidebar shows is first.
//! Each word of the query must be in the title of the view or start a part
//! of the name of the receiver, so "rx2 sky" finds the sky plot of rx2.
//! Enter opens the view in a tab that stays, and Cmd-Enter opens it in a new
//! pane at the right. With a query, the views that match also have a row
//! that opens them for all receivers.

use std::rc::Rc;

use gpui_kit::component::command::{Command, CommandGroup, CommandItem, CommandState};
use gpui_kit::component::dialog::DialogEntrance;
use gpui_kit::component::{ActiveTheme as _, IndexPath, WindowExt as _, h_flex};
use gpui_kit::*;

use super::receiver::Receiver;
use super::sidebar;
use super::tab::OpenTab;
use super::workspace::Workspace;
use crate::panels::PanelId;

actions!(quick_open, [OpenQuickOpen, OpenInSplit, CloseQuickOpen]);

const KEY_CONTEXT: &str = "QuickOpen";
const WIDTH: Pixels = px(520.);

/// Cmd-P opens the list from the window and closes it again. `secondary` is
/// Cmd on macOS and Ctrl elsewhere.
pub fn bind_keys(cx: &mut App) {
    let keys: [(&str, Box<dyn Action>, &str); 3] = [
        (
            "secondary-p",
            Box::new(OpenQuickOpen),
            super::tab::KEY_CONTEXT,
        ),
        ("secondary-p", Box::new(CloseQuickOpen), KEY_CONTEXT),
        ("secondary-enter", Box::new(OpenInSplit), KEY_CONTEXT),
    ];
    let bindings: Vec<KeyBinding> = keys
        .into_iter()
        .map(|(keys, action, context)| {
            let context = KeyBindingContextPredicate::parse(context).expect("a valid context");
            KeyBinding::load(keys, action, Some(Rc::new(context)), false, None, cx)
                .expect("valid keys")
        })
        .collect();
    cx.bind_keys(bindings);
}

/// One open receiver and what it can show.
pub struct Source {
    pub receiver: Entity<Receiver>,
    pub label: SharedString,
    /// The fixed panels, then each message type that arrived.
    pub panels: Vec<PanelId>,
}

/// What a row opens.
#[derive(Clone)]
enum Target {
    Tab(OpenTab),
    /// One pane for each receiver, with this view.
    Compare(PanelId),
}

pub struct QuickOpen {
    workspace: WeakEntity<Workspace>,
    state: Entity<CommandState>,
    /// The receiver that the sidebar shows is first.
    sources: Vec<Source>,
    /// The targets of the rows that are on screen, by group and row.
    targets: Vec<Vec<Target>>,
}

/// Opens the list in a dialog and puts the cursor in its search field.
pub fn open(
    workspace: WeakEntity<Workspace>,
    sources: Vec<Source>,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| QuickOpen {
        workspace,
        state: cx.new(|cx| CommandState::new(window, cx)),
        sources,
        targets: Vec::new(),
    });
    let state = view.read(cx).state.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .w(WIDTH)
            .entrance(DialogEntrance::None)
            .p_0()
            .close_button(false)
            .child(view.clone())
    });
    state.update(cx, |state, cx| state.focus(window, cx));
}

/// The words of a query, in lower case.
fn words(query: &str) -> Vec<String> {
    query.split_whitespace().map(str::to_lowercase).collect()
}

/// True when each word is in the title of the view, or starts a part of
/// the name of the receiver, such as "rx2" or "usb" for
/// "rx2_usbmodem21301.ubx". A word inside a part does not count: the "s" of
/// "usbmodem" would match each view of each receiver. The case does not
/// count.
fn matches(words: &[String], receiver: &str, title: &str) -> bool {
    let (receiver, title) = (receiver.to_lowercase(), title.to_lowercase());
    let starts_part = |word: &str| {
        let mut parts = receiver.split(|c: char| !c.is_alphanumeric());
        parts.any(|part| part.starts_with(word))
    };
    words
        .iter()
        .all(|word| title.contains(word.as_str()) || starts_part(word))
}

impl QuickOpen {
    /// Opens the target of a row and closes the list.
    fn run(&mut self, index: IndexPath, split: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self
            .targets
            .get(index.section)
            .and_then(|rows| rows.get(index.row))
            .cloned()
        else {
            return;
        };
        window.close_dialog(cx);
        let _ = self.workspace.update(cx, |workspace, cx| match target {
            Target::Tab(tab) if split => workspace.open_in_split(tab, cx),
            Target::Tab(tab) => workspace.open_tab(tab.receiver, tab.panel, cx),
            Target::Compare(panel) => workspace.compare_panel(panel, cx),
        });
    }

    /// The groups of rows for the query, each with the targets of its rows:
    /// one group for each receiver that has a match, and after the first
    /// one a group that opens a view for all receivers.
    fn groups(&self, query: &str) -> Vec<(CommandGroup, Vec<Target>)> {
        let words = words(query);
        let mut groups = Vec::new();
        for (ix, source) in self.sources.iter().enumerate() {
            let hits: Vec<&PanelId> = source
                .panels
                .iter()
                .filter(|panel| matches(&words, &source.label, &panel.title()))
                .collect();
            if !hits.is_empty() {
                let items = hits.iter().map(|panel| item(panel));
                let targets = hits.iter().map(|panel| {
                    Target::Tab(OpenTab {
                        receiver: source.receiver.clone(),
                        panel: (*panel).clone(),
                    })
                });
                groups.push((
                    CommandGroup::new().label(source.label.clone()).items(items),
                    targets.collect(),
                ));
            }
            if ix == 0 && !words.is_empty() && self.sources.len() > 1 {
                groups.extend(self.compare_group(&words));
            }
        }
        groups
    }

    /// The views with a title that has all words, to open for all receivers.
    fn compare_group(&self, words: &[String]) -> Option<(CommandGroup, Vec<Target>)> {
        let mut panels: Vec<&PanelId> = Vec::new();
        for panel in self.sources.iter().flat_map(|source| &source.panels) {
            if !panels.contains(&panel) && matches(words, "", &panel.title()) {
                panels.push(panel);
            }
        }
        if panels.is_empty() {
            return None;
        }
        let items = panels.iter().map(|panel| item(panel));
        let heading = format!("Compare in all {} receivers", self.sources.len());
        Some((
            CommandGroup::new().label(heading).items(items),
            panels
                .into_iter()
                .map(|panel| Target::Compare(panel.clone()))
                .collect(),
        ))
    }
}

/// The row of a view, with the icon of its group in the sidebar.
fn item(panel: &PanelId) -> CommandItem {
    CommandItem::new()
        .label(panel.title())
        .icon(sidebar::group_icon(panel.group()))
}

impl Render for QuickOpen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.state.read(cx).query(cx);
        let (groups, targets): (Vec<_>, Vec<_>) = self.groups(&query).into_iter().unzip();
        self.targets = targets;

        let muted = cx.theme().muted_foreground;
        let split_key = if cfg!(target_os = "macos") {
            "Cmd-Enter"
        } else {
            "Ctrl-Enter"
        };
        // The list keeps these closures after the dialog closes. A strong
        // handle would then keep this view, and with it each receiver, alive
        // after the receiver closes, and its thread would not stop.
        let (confirm, changed) = (cx.weak_entity(), cx.weak_entity());
        let mut command = Command::new(&self.state)
            // The rows already are the matches of the query.
            .filterable(false)
            .bordered(false)
            .placeholder("Go to a view: try rx2 sky, or mon-rf")
            .empty(move |_, _, _| {
                div()
                    .p_3()
                    .text_sm()
                    .text_color(muted)
                    .child("No view or message type matches.")
            })
            .footer(move |_, _, cx| {
                h_flex()
                    .gap_4()
                    .px_3()
                    .py_1p5()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .text_xs()
                    .text_color(muted)
                    .child("Enter: open")
                    .child(format!("{split_key}: open in a split"))
                    .child("Esc: close")
            })
            .on_query(move |_, _, cx| {
                let _ = changed.update(cx, |_, cx| cx.notify());
            })
            .on_confirm(move |index, window, cx| {
                let _ = confirm.update(cx, |this, cx| this.run(index, false, window, cx));
            });
        for group in groups {
            command = command.group(group);
        }
        div()
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(|this, _: &OpenInSplit, window, cx| {
                if let Some(index) = this.state.read(cx).selected_index() {
                    this.run(index, true, window, cx);
                }
            }))
            .on_action(|_: &CloseQuickOpen, window, cx| window.close_dialog(cx))
            .child(command)
    }
}

#[cfg(test)]
mod tests {
    use super::{matches, words};

    #[test]
    fn each_word_must_be_in_the_view_title_or_start_a_part_of_the_receiver_name() {
        let rx2 = "rx2_usbmodem21301.ubx";
        assert!(matches(&words("rx2 sky"), rx2, "Sky plot"));
        assert!(!matches(
            &words("rx2 sky"),
            "rx1_usbmodem11301.ubx",
            "Sky plot"
        ));
        assert!(!matches(&words("rx2 sky"), rx2, "Signals"));
        // The order of the words and their case do not count.
        assert!(matches(&words("  PVT  Rx2 "), rx2, "NAV-PVT"));
        assert!(matches(&words("usb pvt"), rx2, "NAV-PVT"));
        assert!(matches(&words(""), rx2, "Console"));
        // A word inside a part of the receiver name finds nothing.
        assert!(!matches(&words("s"), rx2, "Health"));
        assert!(!matches(&words("modem"), rx2, "Health"));
    }
}
