//! The look of the app: the color themes, the bundled JetBrains Mono font,
//! and the colors that only this app needs, such as one color for each GNSS
//! constellation.
//!
//! Each theme in `themes.json` has the colors of gpui-component's theme, so
//! buttons, tabs, menus, lists, and tables follow it by themselves, and the
//! app colors under `eldir`. Read the first with `cx.theme()` and the app
//! colors with [`palette`]. `docs/THEME.md` says which color to use for what.

use std::borrow::Cow;
use std::rc::Rc;

use gnss_core::msg::Gnss;
use gpui_kit::component::{ActiveTheme as _, Icon, Theme, ThemeConfig, ThemeMode};
use gpui_kit::*;
use serde_json::Value;

use crate::settings::{FontChoice, Settings, ThemeChoice};

/// The family name inside the bundled font files. The files have no
/// ligatures, so `->` and `!=` in data stay as typed.
pub const JETBRAINS_MONO: &str = "JetBrains Mono NL";

/// JetBrains Mono NL 2.304, including italic faces for the headings.
const FONTS: &[&[u8]] = &[
    include_bytes!("../../assets/fonts/JetBrainsMonoNL-Light.ttf"),
    include_bytes!("../../assets/fonts/JetBrainsMonoNL-LightItalic.ttf"),
    include_bytes!("../../assets/fonts/JetBrainsMonoNL-Regular.ttf"),
    include_bytes!("../../assets/fonts/JetBrainsMonoNL-Italic.ttf"),
    include_bytes!("../../assets/fonts/JetBrainsMonoNL-Medium.ttf"),
    include_bytes!("../../assets/fonts/JetBrainsMonoNL-MediumItalic.ttf"),
    include_bytes!("../../assets/fonts/JetBrainsMonoNL-SemiBold.ttf"),
    include_bytes!("../../assets/fonts/JetBrainsMonoNL-SemiBoldItalic.ttf"),
    include_bytes!("../../assets/fonts/JetBrainsMonoNL-Bold.ttf"),
    include_bytes!("../../assets/fonts/JetBrainsMonoNL-BoldItalic.ttf"),
];

/// Lucide icons that the default icon set of gpui-kit does not have. The
/// app draws them from these bytes, so it does not need the whole set of
/// 1,800 icons. Draw one with [`icon`]; it takes the color of the text.
pub mod icons {
    pub const GLOBE: &[u8] = include_bytes!("../../assets/icons/globe.svg");
    pub const FIX: &[u8] = include_bytes!("../../assets/icons/locate-fixed.svg");
    pub const NO_FIX: &[u8] = include_bytes!("../../assets/icons/locate-off.svg");
    pub const JAMMING: &[u8] = include_bytes!("../../assets/icons/zap.svg");
    pub const SPOOFING: &[u8] = include_bytes!("../../assets/icons/shield-alert.svg");
    pub const PROBLEM: &[u8] = include_bytes!("../../assets/icons/triangle-alert.svg");
    pub const RESET: &[u8] = include_bytes!("../../assets/icons/rotate-ccw.svg");
    pub const GRIP: &[u8] = include_bytes!("../../assets/icons/grip-vertical.svg");
    pub const PIN: &[u8] = include_bytes!("../../assets/icons/pin.svg");
    pub const COLD: &[u8] = include_bytes!("../../assets/icons/snowflake.svg");
    pub const WARM: &[u8] = include_bytes!("../../assets/icons/sun.svg");
    pub const HOT: &[u8] = include_bytes!("../../assets/icons/flame.svg");
    pub const UNPLUG: &[u8] = include_bytes!("../../assets/icons/unplug.svg");
}

pub fn icon(svg: &[u8]) -> Icon {
    Icon::default().data(svg)
}

/// The colors that gpui-component's theme has no place for.
// The panel slices read the constellation colors as they land.
#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct Palette {
    pub gps: Hsla,
    pub galileo: Hsla,
    pub glonass: Hsla,
    pub beidou: Hsla,
    pub qzss: Hsla,
    pub sbas: Hsla,
    pub navic: Hsla,
    /// A constellation that the app does not know.
    pub other_gnss: Hsla,
    /// The colors of the lines in a chart, in this order.
    pub series: [Hsla; 5],
    /// The Rust orange of the app icon. Only for small brand marks, never
    /// for state: orange is not a warning.
    pub brand: Hsla,
    /// The frosty blue of a cold start, such as the Record button that
    /// starts each receiver cold. Readable as text on each surface.
    pub ice: Hsla,
    /// The warm yellow of the sunny Record button, which starts the
    /// receivers as they are. Readable as text on each surface.
    pub sun: Hsla,
}

impl Global for Palette {}

#[allow(dead_code)]
impl Palette {
    pub fn gnss(&self, gnss: Gnss) -> Hsla {
        match gnss {
            Gnss::Gps => self.gps,
            Gnss::Galileo => self.galileo,
            Gnss::Glonass => self.glonass,
            Gnss::BeiDou => self.beidou,
            Gnss::Qzss => self.qzss,
            Gnss::Sbas => self.sbas,
            Gnss::NavIc => self.navic,
            Gnss::Other(_) => self.other_gnss,
        }
    }

    /// Reads the `eldir` colors of a theme in `themes.json`.
    fn from_json(colors: &Value) -> Result<Self, String> {
        let color = |value: &Value| -> Result<Hsla, String> {
            let text = value.as_str().ok_or("a color is not text")?;
            Rgba::try_from(text)
                .map(Hsla::from)
                .map_err(|_| format!("{text} is not a color"))
        };
        let named = |key: &str| color(&colors[key]).map_err(|error| format!("{key}: {error}"));
        let series = colors["series"].as_array().ok_or("series is not a list")?;
        let series: Vec<Hsla> = series.iter().map(color).collect::<Result<_, _>>()?;
        Ok(Self {
            gps: named("gps")?,
            galileo: named("galileo")?,
            glonass: named("glonass")?,
            beidou: named("beidou")?,
            qzss: named("qzss")?,
            sbas: named("sbas")?,
            navic: named("navic")?,
            other_gnss: named("other_gnss")?,
            series: series.try_into().map_err(|_| "series needs 5 colors")?,
            brand: named("brand")?,
            ice: named("ice")?,
            sun: named("sun")?,
        })
    }
}

/// The app colors of the theme on screen.
pub fn palette(cx: &App) -> &Palette {
    cx.global::<Palette>()
}

/// One theme of `themes.json`.
struct ThemeEntry {
    config: Rc<ThemeConfig>,
    palette: Palette,
}

/// All themes, in the order of `themes.json`. The first light and the first
/// dark theme are the defaults.
struct Themes(Vec<ThemeEntry>);

impl Global for Themes {}

impl Themes {
    fn load() -> Result<Self, String> {
        let file: Value =
            serde_json::from_str(include_str!("themes.json")).map_err(|error| error.to_string())?;
        let themes = file["themes"].as_array().ok_or("no themes")?;
        let entries = themes.iter().map(|theme| {
            let name = theme["name"].as_str().unwrap_or_default();
            let error = |error: String| format!("{name}: {error}");
            Ok(ThemeEntry {
                config: Rc::new(
                    serde_json::from_value(theme.clone()).map_err(|e| error(e.to_string()))?,
                ),
                palette: Palette::from_json(&theme["eldir"]).map_err(error)?,
            })
        });
        Ok(Self(entries.collect::<Result<_, String>>()?))
    }

    /// The theme with this name and mode. A name that no theme has, such as
    /// one from a hand-edited file, gives the default of the mode.
    fn find(&self, name: &str, mode: ThemeMode) -> &ThemeEntry {
        let of_mode = || self.0.iter().filter(|entry| entry.config.mode == mode);
        of_mode()
            .find(|entry| entry.config.name == name)
            .or_else(|| of_mode().next())
            .expect("themes.json has a light and a dark theme")
    }
}

/// The names of the themes of this mode, in the order of `themes.json`.
pub fn theme_names(mode: ThemeMode, cx: &App) -> Vec<SharedString> {
    let themes = &cx.global::<Themes>().0;
    let of_mode = themes.iter().filter(|entry| entry.config.mode == mode);
    of_mode.map(|entry| entry.config.name.clone()).collect()
}

/// Loads the fonts and the themes, and shows the theme of the settings.
/// Call it once, after `gpui_kit::init`.
pub fn init(settings: Settings, cx: &mut App) {
    let fonts = FONTS.iter().map(|bytes| Cow::Borrowed(*bytes)).collect();
    if let Err(error) = cx.text_system().add_fonts(fonts) {
        eprintln!("Cannot load the JetBrains Mono font: {error}");
    }
    let themes = Themes::load().expect("themes.json is valid");
    cx.set_global(themes);
    cx.set_global(settings);
    apply(None, cx);
}

/// Shows the theme and the font of the [`Settings`] global. Call it again
/// when the settings or the light or dark mode of the system change.
pub fn apply(window: Option<&mut Window>, cx: &mut App) {
    let settings = cx.global::<Settings>().clone();
    let mode = match settings.theme {
        ThemeChoice::Light => ThemeMode::Light,
        ThemeChoice::Dark => ThemeMode::Dark,
        ThemeChoice::System => match &window {
            Some(window) => window.appearance().into(),
            None => cx.window_appearance().into(),
        },
    };
    let themes = cx.global::<Themes>();
    let light = themes.find(&settings.light_theme, ThemeMode::Light);
    let dark = themes.find(&settings.dark_theme, ThemeMode::Dark);
    let (light_config, dark_config) = (light.config.clone(), dark.config.clone());
    let palette = if mode.is_dark() { dark } else { light }.palette.clone();
    // `Theme::change` loads the colors of the mode's config again, also when
    // the mode stays the same.
    Theme::update(cx, |theme| {
        theme.light_theme = light_config;
        theme.dark_theme = dark_config;
    });
    Theme::change(mode, window, cx);
    let (text, data): (SharedString, SharedString) = match settings.font {
        FontChoice::System => (".SystemUIFont".into(), system_mono_font().into()),
        FontChoice::Family(family) if installed_fonts(cx).contains(&family) => {
            (family.clone(), family)
        }
        // A saved family can disappear between runs. Keep the preference on disk.
        _ => (JETBRAINS_MONO.into(), JETBRAINS_MONO.into()),
    };
    let data = if data == JETBRAINS_MONO || is_fixed_width(&body_font(data.clone(), cx), cx) {
        data
    } else {
        JETBRAINS_MONO.into()
    };
    Theme::update(cx, |theme| {
        theme.font_family = text;
        theme.mono_font_family = data;
    });
    cx.set_global(palette);
}

/// The installed font families that Settings offers after JetBrains
/// Mono and the system font, by name. It leaves out the bundled font and the
/// hidden families: macOS names its own UI fonts with a dot, and Windows
/// names its vertical fonts with an at sign.
pub fn installed_fonts(cx: &App) -> Vec<SharedString> {
    cx.text_system()
        .all_font_names()
        .into_iter()
        .filter(|name| name != JETBRAINS_MONO && !name.starts_with(['.', '@']))
        .map(SharedString::from)
        .collect()
}

pub fn body_font(family: SharedString, cx: &App) -> Font {
    let settings = cx.global::<Settings>();
    Font {
        weight: body_weight(settings.font_weight, &family, cfg!(windows)),
        style: settings.font_style,
        ..font(family)
    }
}

// DirectWrite used to get Medium by omitting Regular from the bundle.
// Keep that default for JetBrains Mono only, including its use for data.
fn body_weight(choice: Option<FontWeight>, family: &str, windows: bool) -> FontWeight {
    choice.unwrap_or(if windows && family == JETBRAINS_MONO {
        FontWeight::MEDIUM
    } else {
        FontWeight::NORMAL
    })
}

pub fn data_font(cx: &App) -> Font {
    body_font(cx.theme().mono_font_family.clone(), cx)
}

fn is_fixed_width(face: &Font, cx: &App) -> bool {
    let text = cx.text_system();
    // GPUI selects the closest available face. Measure that face, not Regular.
    let id = text.resolve_font(face);
    let width = |ch| text.advance(id, px(16.), ch).ok().map(|size| size.width);
    let Some(cell) = width('0') else { return false };
    cell > px(0.) && "iW123456789".chars().all(|ch| width(ch) == Some(cell))
}

fn system_mono_font() -> &'static str {
    if cfg!(target_os = "macos") {
        "Menlo"
    } else if cfg!(target_os = "windows") {
        "Consolas"
    } else {
        "DejaVu Sans Mono"
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::ThemeMode;
    use gpui_kit::{FontWeight, Rgba};
    use serde_json::Value;

    use super::{JETBRAINS_MONO, Themes, body_weight};
    use crate::settings::{DEFAULT_DARK_THEME, DEFAULT_LIGHT_THEME};

    /// The WCAG contrast ratio of two opaque colors, from 1 to 21.
    fn contrast(a: &str, b: &str) -> f32 {
        let luminance = |hex: &str| {
            let c = Rgba::try_from(&hex[..7]).unwrap();
            let linear = |v: f32| {
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
        };
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn every_theme_loads_and_an_unknown_name_gives_the_default() {
        let themes = Themes::load().unwrap();
        let mut names: Vec<_> = themes.0.iter().map(|e| e.config.name.clone()).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), themes.0.len(), "two themes have one name");
        for (mode, default) in [
            (ThemeMode::Light, DEFAULT_LIGHT_THEME),
            (ThemeMode::Dark, DEFAULT_DARK_THEME),
        ] {
            assert_eq!(themes.find(default, mode).config.name, default);
            assert_eq!(themes.find("Sepia", mode).config.name, default);
            // A dark theme's name does not show it in light mode.
            let other = themes.0.iter().find(|e| e.config.mode != mode).unwrap();
            assert_eq!(themes.find(&other.config.name, mode).config.mode, mode);
        }
        assert!(themes.0.len() > 2);
    }

    /// Text needs 4.5:1 on the panel background and 4:1 on the other
    /// surfaces. A state, a constellation, a chart line, and a receiver orb
    /// need 3:1 on each surface, as a mark does in WCAG.
    #[test]
    fn every_theme_keeps_text_states_and_plot_colors_readable() {
        let file: Value = serde_json::from_str(include_str!("themes.json")).unwrap();
        for theme in file["themes"].as_array().unwrap() {
            let name = theme["name"].as_str().unwrap();
            let color = |key: &str| theme["colors"][key].as_str().unwrap().to_owned();
            let surfaces = [
                "background",
                "muted.background",
                "sidebar.background",
                "title_bar.background",
            ]
            .map(color);
            let check = |what: &str, value: &str, on: &[String], minimum: f32| {
                for surface in on {
                    let ratio = contrast(value, surface);
                    // The colors are rounded to bytes.
                    assert!(
                        ratio >= minimum - 0.01,
                        "{name}: {what} {value} on {surface} is {ratio:.2}:1, needs {minimum}:1"
                    );
                }
            };
            for text in ["foreground", "muted.foreground"] {
                check(text, &color(text), &surfaces[..1], 4.5);
                check(text, &color(text), &surfaces, 4.0);
            }
            let on_primary = color("primary.foreground");
            check("primary", &color("primary.background"), &[on_primary], 4.0);
            for state in ["success", "warning", "danger"] {
                check(
                    state,
                    &color(&format!("{state}.background")),
                    &surfaces,
                    3.0,
                );
            }
            assert_ne!(color("warning.background"), color("danger.background"));
            let app = &theme["eldir"];
            let marks = app
                .as_object()
                .unwrap()
                .iter()
                .filter(|(key, _)| *key != "brand");
            for (key, value) in marks {
                let values = value
                    .as_array()
                    .cloned()
                    .unwrap_or_else(|| vec![value.clone()]);
                for value in values {
                    check(key, value.as_str().unwrap(), &surfaces, 3.0);
                }
            }
        }
    }

    #[test]
    fn only_the_bundled_font_defaults_to_medium_on_windows() {
        assert_eq!(body_weight(None, JETBRAINS_MONO, true), FontWeight::MEDIUM);
        assert_eq!(body_weight(None, JETBRAINS_MONO, false), FontWeight::NORMAL);
        assert_eq!(body_weight(None, "Consolas", true), FontWeight::NORMAL);
        for weight in [FontWeight::LIGHT, FontWeight::NORMAL, FontWeight::MEDIUM] {
            assert_eq!(body_weight(Some(weight), JETBRAINS_MONO, true), weight);
        }
    }
}
