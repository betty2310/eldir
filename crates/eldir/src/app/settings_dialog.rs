//! Settings take effect as soon as the user picks them. Closing the dialog
//! just returns focus to the workspace.

use std::sync::Arc;

use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::dialog::DialogEntrance;
use gpui_kit::component::select::{SearchableVec, Select, SelectEvent, SelectItem, SelectState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, IndexPath, Selectable as _, Sizable as _, ThemeMode, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::app_icon;
use crate::agent;
use crate::settings::{AppIcon, FontChoice, Settings, ThemeChoice};
use crate::theme;
use crate::widgets::layout::heading;

impl SelectItem for FontChoice {
    type Value = Self;

    fn title(&self) -> SharedString {
        SharedString::new(self.label())
    }

    fn value(&self) -> &Self {
        self
    }
}

type Families = SearchableVec<FontChoice>;
type ThemeNames = SearchableVec<SharedString>;

struct SettingsView {
    light: Entity<SelectState<ThemeNames>>,
    dark: Entity<SelectState<ThemeNames>>,
    family: Entity<SelectState<Families>>,
    /// The tile of each icon of `AppIcon::ALL`.
    icons: [Arc<Image>; 2],
    /// The name of each agent and the text that adds the app to it.
    agent_setups: Vec<(&'static str, String)>,
    _selections: [Subscription; 3],
}

/// The select of the light or the dark themes. Picking one shows it: when the
/// window shows the other mode, the mode changes to this one.
fn theme_select(
    mode: ThemeMode,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) -> (Entity<SelectState<ThemeNames>>, Subscription) {
    let names = theme::theme_names(mode, cx);
    let settings = cx.global::<Settings>();
    let current = if mode.is_dark() {
        &settings.dark_theme
    } else {
        &settings.light_theme
    };
    // A saved name that no theme has shows the default, the first one.
    let selected = names.iter().position(|name| name == current).unwrap_or(0);
    let state = cx.new(|cx| {
        let selected = Some(IndexPath::default().row(selected));
        SelectState::new(ThemeNames::new(names), selected, window, cx)
    });
    let subscription = cx.subscribe_in(
        &state,
        window,
        move |_, _, event: &SelectEvent<ThemeNames>, window, cx| {
            let SelectEvent::Confirm(Some(name)) = event else {
                return;
            };
            let showing_other = cx.theme().mode.is_dark() != mode.is_dark();
            change(
                |settings| {
                    if mode.is_dark() {
                        settings.dark_theme = name.clone();
                    } else {
                        settings.light_theme = name.clone();
                    }
                    if showing_other {
                        settings.theme = if mode.is_dark() {
                            ThemeChoice::Dark
                        } else {
                            ThemeChoice::Light
                        };
                    }
                },
                window,
                cx,
            );
        },
    );
    (state, subscription)
}

pub fn open(window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| {
        let (light, light_selection) = theme_select(ThemeMode::Light, window, cx);
        let (dark, dark_selection) = theme_select(ThemeMode::Dark, window, cx);
        let mut fonts = FontChoice::NAMED.to_vec();
        fonts.extend(
            theme::installed_fonts(cx)
                .into_iter()
                .map(FontChoice::Family),
        );
        let selected = fonts
            .iter()
            .position(|font| *font == cx.global::<Settings>().font)
            .map(|ix| IndexPath::default().row(ix));
        let family = cx.new(|cx| {
            SelectState::new(Families::new(fonts), selected, window, cx).searchable(true)
        });
        let selection = cx.subscribe_in(
            &family,
            window,
            |_, _, event: &SelectEvent<Families>, window, cx| {
                if let SelectEvent::Confirm(Some(font)) = event {
                    change(|settings| settings.font = font.clone(), window, cx);
                }
            },
        );
        SettingsView {
            light,
            dark,
            family,
            icons: AppIcon::ALL.map(|icon| {
                Arc::new(Image::from_bytes(
                    ImageFormat::Png,
                    app_icon::tile(icon).to_vec(),
                ))
            }),
            agent_setups: agent::setups(),
            _selections: [light_selection, dark_selection, selection],
        }
    });
    window.open_dialog(cx, move |dialog, _, cx| {
        dialog
            .title(div().font_family(theme::JETBRAINS_MONO).child("Settings"))
            .centered()
            .w(px(500.))
            .entrance(DialogEntrance::None)
            .on_ok(|_, _, _| false)
            .child(view.clone())
            .footer(
                h_flex()
                    .font_family(theme::JETBRAINS_MONO)
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("Changes apply immediately."),
                    )
                    .child(
                        Button::new("settings-done")
                            .primary()
                            .small()
                            .w(px(80.))
                            .label("Done")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    });
}

fn change(edit: impl FnOnce(&mut Settings), window: &mut Window, cx: &mut App) {
    let mut settings = cx.global::<Settings>().clone();
    edit(&mut settings);
    let _ = settings.save();
    let new_icon = settings.app_icon != cx.global::<Settings>().app_icon;
    cx.set_global(settings);
    theme::apply(Some(window), cx);
    if new_icon {
        app_icon::show(window, cx);
    }
}

/// What the system does with the icon, which differs on each one.
const ICON_NOTE: &str = if cfg!(target_os = "macos") {
    "The Dock shows it while the app runs."
} else if cfg!(windows) {
    "The taskbar shows it while the app runs, unless the app is pinned."
} else {
    "Window lists show it on X11. Docks that use the desktop file do not."
};

fn icon_choices(icons: &[Arc<Image>; 2], current: AppIcon, cx: &App) -> Div {
    let buttons = AppIcon::ALL.into_iter().zip(icons).map(|(icon, tile)| {
        let chosen = icon == current;
        Button::new(("app-icon", icon as usize))
            .flex_1()
            .h(px(44.))
            .selected(chosen)
            .when(chosen, |button| button.primary())
            .accessibility_label(format!("{} app icon", icon.label()))
            .child(
                h_flex()
                    .gap_2()
                    .child(img(tile.clone()).size(px(32.)))
                    .child(icon.label()),
            )
            .on_click(move |_, window, cx| change(|s| s.app_icon = icon, window, cx))
    });
    v_flex()
        .gap_1()
        .child(row("Icon", h_flex().gap_2().children(buttons)))
        .child(
            div()
                .pl(px(92.))
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(ICON_NOTE),
        )
}

/// The switch of the agent link, and what the user gives to an agent so
/// that it starts `eldir mcp`.
fn agents(status: &agent::Status, setups: &[(&'static str, String)], cx: &App) -> Div {
    let theme = cx.theme();
    let problem = match status {
        agent::Status::Failed(why) => Some(format!("The agent link did not start: {why}")),
        _ => None,
    };
    let lines = setups.iter().enumerate().map(|(ix, (name, text))| {
        // The box shows the start of a long text. The button copies all of
        // it, with the line breaks of the JSON.
        let shown = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let text_box = div()
            .flex_1()
            .min_w_0()
            .truncate()
            .rounded_md()
            .bg(theme.muted)
            .px_2()
            .py_1()
            .text_xs()
            .font(theme::data_font(cx))
            .child(shown);
        let copy = Clipboard::new(("agent-setup", ix))
            .value(text.clone())
            .accessibility_label(format!("Copy the text for {name}"));
        row(name, h_flex().gap_1().child(text_box).child(copy))
    });
    v_flex()
        .gap_2()
        .child(
            Switch::new("agent-link")
                .small()
                .label("Let agents inspect the open receivers")
                .checked(*status != agent::Status::Off)
                .on_change(|on, window, cx| {
                    agent::set_on(*on, cx);
                    window.refresh();
                }),
        )
        .children(problem.map(|problem| div().text_xs().text_color(theme.danger).child(problem)))
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child("Only agents on this computer can connect. To add Eldir to an agent, run the line of the agent in a terminal. For another agent, put the JSON in its MCP config."),
        )
        .children(lines)
        .child(agent_actions(agent::action_mode(cx), cx))
}

/// Whether an agent can change something, and what the choice means.
fn agent_actions(current: agent::ActionMode, cx: &App) -> Div {
    let theme = cx.theme();
    let buttons = agent::ActionMode::ALL.into_iter().map(|mode| {
        Button::new(("agent-actions", mode as usize))
            .flex_1()
            .label(mode.label())
            .selected(mode == current)
            .when(mode == current, |button| button.primary())
            .on_click(move |_, window, cx| {
                agent::set_action_mode(mode, cx);
                window.refresh();
            })
    });
    let (note, color) = match current {
        agent::ActionMode::Off => (
            "Agents can only read. They cannot connect, record, set messages, or restart a receiver.",
            theme.muted_foreground,
        ),
        agent::ActionMode::Ask => (
            "The app asks you before an agent connects, records, sets messages, or restarts a receiver.",
            theme.muted_foreground,
        ),
        agent::ActionMode::Allow => (
            "Agents connect, record, set messages, and restart receivers with no question, until the app closes.",
            theme.warning,
        ),
    };
    v_flex()
        .gap_1()
        .child(row(
            "Actions",
            ButtonGroup::new("agent-actions")
                .small()
                .w_full()
                .children(buttons),
        ))
        .child(div().pl(px(92.)).text_xs().text_color(color).child(note))
}

fn row(label: &'static str, control: impl IntoElement) -> Div {
    h_flex()
        .gap_3()
        .child(div().w(px(80.)).flex_shrink_0().child(label))
        .child(div().flex_1().min_w_0().child(control))
}

fn choices<T: Copy + PartialEq + 'static>(
    label: &'static str,
    items: impl IntoIterator<Item = (&'static str, T)>,
    current: T,
    set: fn(&mut Settings, T),
) -> Div {
    let buttons = items.into_iter().enumerate().map(|(ix, (name, value))| {
        Button::new((label, ix))
            .flex_1()
            .label(name)
            .selected(value == current)
            .when(value == current, |button| button.primary())
            .on_click(move |_, window, cx| change(|s| set(s, value), window, cx))
    });
    row(
        label,
        ButtonGroup::new(label).small().w_full().children(buttons),
    )
}

fn preview(cx: &App) -> Div {
    let theme = cx.theme();
    let note = match &cx.global::<Settings>().font {
        FontChoice::Family(_) if theme.font_family == theme::JETBRAINS_MONO => {
            Some("Using JetBrains Mono")
        }
        FontChoice::Family(_) => Some("Closest available weight and style"),
        _ => None,
    };
    let sample = |name: &'static str, value: &'static str| {
        h_flex()
            .justify_between()
            .child(name)
            .child(div().font(theme::data_font(cx)).child(value))
    };
    v_flex()
        .rounded_md()
        .bg(theme.muted)
        .px_3()
        .py_2()
        .gap_1()
        .child(
            h_flex()
                .justify_between()
                .child(heading("Preview", cx))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .children(note),
                ),
        )
        .child(
            v_flex()
                .font(theme::body_font(theme.font_family.clone(), cx))
                .text_base()
                .child(sample("Latitude", "21.028511° N"))
                .child(sample("Longitude", "105.804817° E")),
        )
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let current = cx.global::<Settings>();
        let placeholder = if self.family.read(cx).selected_value().is_none() {
            format!("{} unavailable", current.font.label())
        } else {
            "Choose a font".to_string()
        };
        let themes = ThemeChoice::ALL.map(|choice| (choice.label(), choice));
        let styles = [("Normal", FontStyle::Normal), ("Italic", FontStyle::Italic)];
        let section = |name| {
            v_flex()
                .gap_2()
                .pt_3()
                .border_t_1()
                .border_color(cx.theme().border)
                .child(heading(name, cx))
        };
        v_flex()
            // Keep the controls readable even when previewing a symbol font.
            .font_family(theme::JETBRAINS_MONO)
            .text_sm()
            .gap_3()
            .child(choices("Theme", themes, current.theme, |s, v| s.theme = v))
            .child(row(
                "Light",
                Select::new(&self.light)
                    .small()
                    .w_full()
                    .accessibility_label("Light theme"),
            ))
            .child(row(
                "Dark",
                Select::new(&self.dark)
                    .small()
                    .w_full()
                    .accessibility_label("Dark theme"),
            ))
            .child(
                section("Font")
                    .child(row(
                        "Family",
                        Select::new(&self.family)
                            .small()
                            .w_full()
                            .accessibility_label("Font family")
                            .search_placeholder("Search fonts")
                            .empty(|_, cx| {
                                div()
                                    .p_3()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("No matching fonts")
                            })
                            .placeholder(placeholder),
                    ))
                    .child(choices(
                        "Weight",
                        Settings::WEIGHTS,
                        current.font_weight,
                        |s, v| s.font_weight = v,
                    ))
                    .child(choices("Style", styles, current.font_style, |s, v| {
                        s.font_style = v
                    }))
                    .child(preview(cx)),
            )
            .child(section("App icon").child(icon_choices(&self.icons, current.app_icon, cx)))
            .child(
                section("Animations").child(
                    Switch::new("button-animations")
                        .small()
                        .label("Sun and snow in the Record button")
                        .checked(current.button_animations)
                        .on_change(|on, window, cx| {
                            change(|s| s.button_animations = *on, window, cx)
                        }),
                ),
            )
            .children(
                agent::status(cx)
                    .map(|status| section("Agents").child(agents(&status, &self.agent_setups, cx))),
            )
    }
}
