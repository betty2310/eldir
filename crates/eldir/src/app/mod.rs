//! The window: the title bar, the sidebar, the panes and their tabs, and
//! the status bar.

mod about;
mod agent_actions;
pub mod app_icon;
mod connect;
mod empty_state;
mod layout;
mod message_setup;
pub mod overview;
mod panes;
mod quick_open;
pub mod receiver;
pub mod recording;
mod reset;
mod settings_dialog;
mod sidebar;
mod status_bar;
pub mod sync;
mod tab;
mod toasts;
mod update;
mod workspace;

pub use quick_open::OpenQuickOpen;
pub use recording::ToggleRecording;
pub use workspace::{
    CheckForUpdates, ConnectReceiver, DisconnectAll, OpenAbout, OpenRecording, OpenSettings,
    Workspace,
};

/// The keys of the panes and of quick open.
pub fn bind_keys(cx: &mut gpui_kit::App) {
    tab::bind_keys(cx);
    quick_open::bind_keys(cx);
}
