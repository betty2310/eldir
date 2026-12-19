//! Viewer for u-blox ZED-F9P and ZED-F9K receivers.
//!
//! `docs/ARCHITECTURE.md` says how the parts fit and which file belongs to
//! which feature.

// A release build on Windows opens no console window next to the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agent;
mod app;
mod cli;
mod harness;
mod panels;
mod settings;
mod theme;
mod widgets;

use std::rc::Rc;
use std::time::Instant;

use app::{
    CheckForUpdates, ConnectReceiver, DisconnectAll, OpenAbout, OpenQuickOpen, OpenRecording,
    OpenSettings, ToggleRecording,
};
use gpui_kit::component::GlobalState;
use gpui_kit::component::TitleBar;
use gpui_kit::*;

actions!(eldir, [Quit]);

fn main() {
    // The first statement, so that the startup time includes all of the app.
    let process_start = Instant::now();
    // An agent starts `eldir mcp`. It opens no window.
    if std::env::args().nth(1).as_deref() == Some(agent::COMMAND) {
        if let Err(error) = agent::serve_stdio() {
            eprintln!("eldir mcp: {error}");
            std::process::exit(1);
        }
        return;
    }
    let options = match cli::parse(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}\n\n{}", cli::USAGE);
            std::process::exit(2);
        }
    };

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            theme::init(settings::Settings::load(), cx);
            app::bind_keys(cx);
            init_menus(cx);
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    // The app draws its own title bar, as Zed does.
                    titlebar: Some(TitlebarOptions {
                        title: Some("Eldir".into()),
                        ..TitleBar::title_bar_options()
                    }),
                    // Linux desktops match the window to eldir.desktop
                    // and its icon by this ID.
                    app_id: Some("eldir".into()),
                    ..TitleBar::window_options()
                },
                cx,
                move |window, cx| {
                    app::app_icon::show(window, cx);
                    cx.new(|cx| app::Workspace::new(options, process_start, window, cx))
                },
            )
            .detach_and_log_err(cx);
        });
}

/// The File, Settings, and Version menus. macOS shows them in its menu bar,
/// after the app menu with About and Quit. Windows and Linux have no menu
/// bar for the app, so the title bar draws them (`AppMenuBar`), with About
/// in the Version menu. Cmd-Q on macOS and Ctrl-Q on Linux quit the app;
/// Windows closes the window with Alt-F4, and closing the window quits the
/// app.
fn init_menus(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    // `secondary` is Cmd on macOS and Ctrl elsewhere. Only `load` reads it.
    // No system of the three takes these keys. On a Mac laptop, F2 needs
    // the fn key, unless the keyboard settings make F1, F2 standard keys.
    let mut keys: Vec<(&str, Box<dyn Action>)> = vec![
        ("f2", Box::new(ConnectReceiver)),
        ("secondary-o", Box::new(OpenRecording)),
        ("secondary-shift-r", Box::new(ToggleRecording)),
        ("secondary-shift-d", Box::new(DisconnectAll)),
        ("secondary-,", Box::new(OpenSettings)),
    ];
    if !cfg!(target_os = "windows") {
        keys.push(("secondary-q", Box::new(Quit)));
    }
    let context: Option<Rc<KeyBindingContextPredicate>> = None;
    let bindings: Vec<KeyBinding> = keys
        .into_iter()
        .map(|(keys, action)| {
            KeyBinding::load(keys, action, context.clone(), false, None, cx).expect("valid keys")
        })
        .collect();
    cx.bind_keys(bindings);

    let version = format!("Eldir {}", env!("CARGO_PKG_VERSION"));
    let mut version_items = vec![
        // A label: the action of a disabled item never runs.
        MenuItem::action(version, CheckForUpdates).disabled(true),
        MenuItem::separator(),
        MenuItem::action("Check for updates…", CheckForUpdates),
    ];
    // macOS has About in the app menu, as each Mac app does.
    if !cfg!(target_os = "macos") {
        version_items.extend([
            MenuItem::separator(),
            MenuItem::action("About Eldir", OpenAbout),
        ]);
    }
    let mut file = vec![
        MenuItem::action("Connect receiver…", ConnectReceiver),
        MenuItem::action("Open recording…", OpenRecording),
        MenuItem::action("Go to view…", OpenQuickOpen),
        MenuItem::separator(),
        MenuItem::action("Start or stop recording", ToggleRecording),
        MenuItem::action("Disconnect all live receivers", DisconnectAll),
    ];
    if !cfg!(target_os = "macos") {
        file.extend([MenuItem::separator(), MenuItem::action("Quit", Quit)]);
    }
    let menus = [
        Menu::new("File").items(file),
        Menu::new("Settings").items([MenuItem::action("Theme, font, and agents…", OpenSettings)]),
        Menu::new("Version").items(version_items),
    ];
    if cfg!(target_os = "macos") {
        let app_menu = Menu::new("Eldir").items([
            MenuItem::action("About Eldir", OpenAbout),
            MenuItem::separator(),
            MenuItem::action("Quit Eldir", Quit),
        ]);
        cx.set_menus([app_menu].into_iter().chain(menus));
    } else {
        let owned = menus.into_iter().map(Menu::owned).collect();
        GlobalState::global_mut(cx).set_app_menus(owned);
    }
}
