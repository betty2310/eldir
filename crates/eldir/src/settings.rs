//! The choices of the user that last from one run to the next: the theme,
//! the font, the app icon, the button animations, the layout of the panes,
//! the sidebar choices, the update choices, and the agent choices. They are
//! in `settings.json` in the config folder of the system, such as
//! `~/Library/Application Support/eldir` on macOS.

use std::path::PathBuf;

use gpui_kit::{FontStyle, FontWeight, Global, SharedString};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeChoice {
    /// Light or dark as the system is.
    #[default]
    System,
    Light,
    Dark,
}

/// The icon in the Dock or the taskbar. `app/app_icon.rs` shows it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AppIcon {
    /// The icon of the app package: the mascot in deep space.
    #[default]
    Dark,
    /// The mascot on a light sky.
    Light,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum FontChoice {
    /// JetBrains Mono for all text. It comes with the app.
    #[default]
    JetBrainsMono,
    /// The font of the system for text, and its fixed-width font for data.
    System,
    /// An installed font family for text. Data uses it too when it is
    /// fixed-width, and JetBrains Mono when it is not.
    Family(SharedString),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub theme: ThemeChoice,
    /// The names in `theme/themes.json` of the themes that the light and the
    /// dark mode show.
    pub light_theme: SharedString,
    pub dark_theme: SharedString,
    pub font: FontChoice,
    /// None keeps the platform default, which can differ for text and data.
    pub font_weight: Option<FontWeight>,
    pub font_style: FontStyle,
    pub app_icon: AppIcon,
    /// Whether the Record button moves: the sun turns, or the snow falls.
    /// Off, it is still.
    pub button_animations: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::default(),
            light_theme: SharedString::new_static(DEFAULT_LIGHT_THEME),
            dark_theme: SharedString::new_static(DEFAULT_DARK_THEME),
            font: FontChoice::default(),
            font_weight: None,
            font_style: FontStyle::default(),
            app_icon: AppIcon::default(),
            button_animations: true,
        }
    }
}

pub const DEFAULT_LIGHT_THEME: &str = "Orchard Breeze";
pub const DEFAULT_DARK_THEME: &str = "Misty Forest";

impl Global for Settings {}

impl ThemeChoice {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

impl AppIcon {
    pub const ALL: [Self; 2] = [Self::Dark, Self::Light];

    pub fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }
}

impl FontChoice {
    pub const NAMED: [Self; 2] = [Self::JetBrainsMono, Self::System];

    pub fn label(&self) -> &str {
        match self {
            Self::JetBrainsMono => "JetBrains Mono",
            Self::System => "System font",
            Self::Family(family) => family,
        }
    }

    /// The text in the file. A family is saved by its name.
    fn key(&self) -> &str {
        match self {
            Self::JetBrainsMono => "jetbrains-mono",
            Self::System => "system",
            Self::Family(family) => family,
        }
    }

    fn from_key(key: &str) -> Self {
        Self::NAMED
            .into_iter()
            .find(|choice| choice.key() == key)
            .unwrap_or_else(|| match key {
                "" => Self::default(),
                family => Self::Family(SharedString::new(family)),
            })
    }
}

impl Settings {
    pub const WEIGHTS: [(&str, Option<FontWeight>); 4] = [
        ("Default", None),
        ("Light", Some(FontWeight::LIGHT)),
        ("Regular", Some(FontWeight::NORMAL)),
        ("Medium", Some(FontWeight::MEDIUM)),
    ];

    /// The saved settings, or the defaults when there is no file or it is
    /// not valid.
    pub fn load() -> Self {
        path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map(|text| Self::from_json(&text))
            .unwrap_or_default()
    }

    /// Writes the settings. A failure only loses the choice for the next
    /// run, so the caller can ignore it.
    pub fn save(&self) -> std::io::Result<()> {
        write(self.to_value())
    }

    /// Reads what it knows and keeps the default for each value that is
    /// missing or unknown, so that an old or a hand-edited file still works.
    fn from_json(text: &str) -> Self {
        let value: Value = serde_json::from_str(text).unwrap_or_default();
        let text_of = |key: &str| value.get(key).and_then(Value::as_str).unwrap_or_default();
        // The app checks the name when it shows the theme, so a theme that a
        // later version removes stays chosen in the file.
        let theme_name = |key: &str, default: &'static str| match text_of(key) {
            "" => SharedString::new_static(default),
            name => SharedString::new(name),
        };
        Self {
            theme: ThemeChoice::ALL
                .into_iter()
                .find(|choice| choice.key() == text_of("theme"))
                .unwrap_or_default(),
            light_theme: theme_name("light_theme", DEFAULT_LIGHT_THEME),
            dark_theme: theme_name("dark_theme", DEFAULT_DARK_THEME),
            font: FontChoice::from_key(text_of("font")),
            font_weight: Self::WEIGHTS.into_iter().find_map(|(_, weight)| {
                weight.filter(|w| Some(w.0 as u64) == value["font_weight"].as_u64())
            }),
            font_style: match text_of("font_style") {
                "italic" => FontStyle::Italic,
                _ => FontStyle::Normal,
            },
            app_icon: AppIcon::ALL
                .into_iter()
                .find(|icon| icon.key() == text_of("app_icon"))
                .unwrap_or_default(),
            button_animations: value["button_animations"].as_bool().unwrap_or(true),
        }
    }

    fn to_value(&self) -> Value {
        json!({
            "theme": self.theme.key(),
            "light_theme": self.light_theme.as_ref(),
            "dark_theme": self.dark_theme.as_ref(),
            "font": self.font.key(),
            "font_weight": self.font_weight.map(|w| w.0 as u64),
            "font_style": if self.font_style == FontStyle::Italic { "italic" } else { "normal" },
            "app_icon": self.app_icon.key(),
            "button_animations": self.button_animations,
        })
    }
}

/// The saved layout of the panes, as `app/layout.rs` wrote it.
pub fn load_layout() -> Option<Value> {
    read().get("layout").cloned()
}

/// Saves the layout of the panes. A failure only loses the layout for the
/// next run, so the caller can ignore it.
pub fn save_layout(layout: Value) -> std::io::Result<()> {
    write(json!({ "layout": layout }))
}

/// The update choices, as `app/update.rs` wrote them.
pub fn load_updates() -> Option<Value> {
    read().get("updates").cloned()
}

/// Saves the update choices. A failure only loses them for the next run, so
/// the caller can ignore it.
pub fn save_updates(updates: Value) -> std::io::Result<()> {
    write(json!({ "updates": updates }))
}

/// The closed groups and the pinned message types of the sidebar, as
/// `app/sidebar.rs` wrote them.
pub fn load_sidebar() -> Option<Value> {
    read().get("sidebar").cloned()
}

/// Saves the choices of the sidebar. A failure only loses them for the next
/// run, so the caller can ignore it.
pub fn save_sidebar(sidebar: Value) -> std::io::Result<()> {
    write(json!({ "sidebar": sidebar }))
}

/// The agent choices, as `agent.rs` wrote them.
pub fn load_agents() -> Option<Value> {
    read().get("agents").cloned()
}

/// Saves the agent choices. A failure only loses them for the next run, so
/// the caller can ignore it.
pub fn save_agents(agents: Value) -> std::io::Result<()> {
    write(json!({ "agents": agents }))
}

/// Whether Record sends a cold start to each receiver once its file is
/// open, so that each recording starts from a fresh receiver.
pub fn load_cold_start_on_record() -> bool {
    read()["cold_start_on_record"].as_bool().unwrap_or(false)
}

pub fn save_cold_start_on_record(on: bool) -> std::io::Result<()> {
    write(json!({ "cold_start_on_record": on }))
}

/// The file as an object; an empty one when there is no file or it is not
/// valid.
fn read() -> Value {
    path()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

/// Writes the keys of `values` and keeps the other keys of the file, so the
/// theme and the layout do not overwrite each other.
fn write(values: Value) -> std::io::Result<()> {
    let path = path().ok_or(std::io::ErrorKind::NotFound)?;
    let mut file = read();
    if let (Some(file), Value::Object(values)) = (file.as_object_mut(), values) {
        file.extend(values);
    }
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(path, format!("{file:#}\n"))
}

fn path() -> Option<PathBuf> {
    Some(folder()?.join("settings.json"))
}

/// The config folder of the app. `settings.json` is in it, and the file
/// that tells `eldir mcp` where the running app listens.
pub fn folder() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let folder = if cfg!(target_os = "macos") {
        var("HOME")?.join("Library/Application Support")
    } else if cfg!(target_os = "windows") {
        var("APPDATA")?
    } else {
        var("XDG_CONFIG_HOME").or_else(|| Some(var("HOME")?.join(".config")))?
    };
    Some(folder.join("eldir"))
}

#[cfg(test)]
mod tests {
    use gpui_kit::{FontStyle, FontWeight};

    use super::{AppIcon, FontChoice, Settings, ThemeChoice};

    #[test]
    fn reads_what_it_wrote_and_keeps_defaults_for_unknown_values() {
        let chosen = Settings {
            theme: ThemeChoice::Light,
            font: FontChoice::System,
            ..Settings::default()
        };
        assert_eq!(Settings::from_json(&chosen.to_value().to_string()), chosen);

        let family = Settings {
            theme: ThemeChoice::Dark,
            light_theme: "GitHub Light".into(),
            dark_theme: "Tokyo Night".into(),
            font: FontChoice::Family("Comic Sans MS".into()),
            font_weight: Some(FontWeight::LIGHT),
            font_style: FontStyle::Italic,
            app_icon: AppIcon::Light,
            button_animations: false,
        };
        assert_eq!(Settings::from_json(&family.to_value().to_string()), family);

        let partly = Settings::from_json(
            r#"{ "theme": "sepia", "font": 12, "dark_theme": 3, "app_icon": "blue", "button_animations": "no" }"#,
        );
        assert_eq!(partly.theme, ThemeChoice::System);
        assert_eq!(partly.app_icon, AppIcon::Dark);
        assert_eq!(partly.dark_theme, Settings::default().dark_theme);
        assert_eq!(partly.font, FontChoice::JetBrainsMono);
        assert!(partly.button_animations);
        assert_eq!(Settings::from_json("not json"), Settings::default());
    }

    #[test]
    fn old_settings_keep_platform_defaults_and_explicit_regular_is_distinct() {
        let old = Settings::from_json(r#"{"font":"Menlo","theme":"dark"}"#);
        assert_eq!(old.font, FontChoice::Family("Menlo".into()));
        assert_eq!(old.font_weight, None);
        assert_eq!(old.font_style, FontStyle::Normal);
        let invalid = Settings::from_json(r#"{"font_weight":900,"font_style":"unknown"}"#);
        assert_eq!(invalid, Settings::default());
        for weight in [FontWeight::NORMAL, FontWeight::MEDIUM] {
            let choice = Settings {
                font_weight: Some(weight),
                ..old.clone()
            };
            assert_eq!(Settings::from_json(&choice.to_value().to_string()), choice);
        }
    }
}
