//! Tells the user when a newer release is out and installs it. Once a day
//! the app reads the `latest.json` that the release job uploads with the
//! packages, and a button in the title bar names the new version. Install
//! update downloads the package of this system, checks its SHA-256, and puts
//! it in place of the running app (`install.rs`). The title bar then offers
//! Restart to update. Version > Check for updates… in the menu bar opens a
//! dialog with the version, a check by hand, and the automatic checks.

mod install;

use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogEntrance;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::progress::ProgressCircle;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::*;
use semver::Version;
use serde_json::{Value, json};

use self::install::{Installed, Step};
use super::toasts;
use crate::settings;
use crate::theme;

/// GitHub sends this link to the newest release that is not a pre-release.
/// It is not the GitHub API, so the API limit of 60 requests an hour for
/// each address does not apply.
const LATEST_URL: &str = "https://github.com/betty2310/eldir/releases/latest/download/latest.json";
/// Reads `latest.json` from another place, such as a test server. A test of
/// the install serves a newer package with it.
const LATEST_URL_VAR: &str = "ELDIR_UPDATE_URL";
/// The first check waits, so that it does not slow the start.
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(5);
const CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// How long the dialog shows the result of a check by hand.
const RESULT_TIME: Duration = Duration::from_secs(5);

/// The name of the package of this system in `latest.json`. Eldir 0.2.1 and
/// earlier read "macos-universal", which the release job keeps as a second
/// name of the Apple Silicon package.
const ASSET: &str = if cfg!(target_os = "macos") {
    "macos-aarch64"
} else if cfg!(target_os = "windows") {
    "windows-x86_64"
} else {
    "linux-x86_64"
};

#[derive(Clone, Debug, PartialEq)]
struct Release {
    version: Version,
    notes_url: SharedString,
    /// The package of this system. None when `latest.json` has no package
    /// with a checksum for it; the user then gets the release page.
    package: Option<Package>,
}

#[derive(Clone, Debug, PartialEq)]
struct Package {
    url: String,
    sha256: String,
}

impl Release {
    fn from_json(text: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(text).ok()?;
        let version = Version::parse(value.get("version")?.as_str()?).ok()?;
        let notes_url: SharedString = value.get("notes_url")?.as_str()?.to_owned().into();
        let package = value
            .pointer(&format!("/assets/{ASSET}"))
            .and_then(|asset| {
                Some(Package {
                    url: asset.get("url")?.as_str()?.to_owned(),
                    sha256: asset.get("sha256")?.as_str()?.to_owned(),
                })
            });
        Some(Self {
            version,
            notes_url,
            package,
        })
    }

    /// The package of this system in the browser, or the release page.
    fn download_url(&self) -> String {
        self.package
            .as_ref()
            .map_or_else(|| self.notes_url.to_string(), |package| package.url.clone())
    }
}

fn current_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo.toml has a semver version")
}

/// Whether the title bar offers `latest`. A check by hand also offers a
/// version that the user skipped.
fn offer(latest: &Version, current: &Version, skipped: Option<&Version>, manual: bool) -> bool {
    latest > current && (manual || skipped != Some(latest))
}

/// Blocks until GitHub answers or the timeout ends.
fn fetch_latest() -> Option<Release> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(REQUEST_TIMEOUT))
        .build()
        .into();
    let url = std::env::var(LATEST_URL_VAR).unwrap_or_else(|_| LATEST_URL.to_owned());
    let mut response = agent.get(&url).call().ok()?;
    let text = response.body_mut().read_to_string().ok()?;
    Release::from_json(&text)
}

enum Status {
    Idle,
    Checking,
    Available(Release),
    UpToDate,
    Failed,
    Installing(Release, Step),
    /// The new version is in place and runs after a restart.
    Installed(Release, Installed),
    InstallFailed(Release, SharedString),
}

impl Status {
    /// An install that runs or waits for the restart. A check must not
    /// replace it.
    fn installs(&self) -> bool {
        matches!(self, Self::Installing(..) | Self::Installed(..))
    }
}

/// The result of a check by hand. The workspace shows it in a toast.
pub enum CheckResult {
    UpToDate,
    Failed,
}

impl CheckResult {
    pub fn toast(&self) -> gpui_kit::component::notification::Notification {
        match self {
            Self::UpToDate => toasts::success(
                "Check for updates",
                format!("{} is the latest version.", current_version()),
            ),
            Self::Failed => toasts::error(
                "Check for updates",
                "Could not check for updates. Is the computer online?",
            ),
        }
    }
}

impl EventEmitter<CheckResult> for Updater {}

pub struct Updater {
    status: Status,
    check_automatically: bool,
    skipped: Option<Version>,
    /// False in a measurement, which must not use the network.
    may_poll: bool,
    /// The daily check, while automatic checks are on.
    poll: Option<Task<()>>,
    check: Option<Task<()>>,
    hide_result: Option<Task<()>>,
    install: Option<Task<()>>,
}

impl Updater {
    pub fn new(may_poll: bool, cx: &mut Context<Self>) -> Self {
        let saved = settings::load_updates().unwrap_or_default();
        let mut this = Self {
            status: Status::Idle,
            check_automatically: saved
                .get("check_automatically")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            skipped: saved
                .get("skipped_version")
                .and_then(Value::as_str)
                .and_then(|text| Version::parse(text).ok()),
            may_poll,
            poll: None,
            check: None,
            hide_result: None,
            install: None,
        };
        this.set_polling(cx);
        this
    }

    fn set_polling(&mut self, cx: &mut Context<Self>) {
        if !(self.may_poll && self.check_automatically) {
            self.poll = None;
            return;
        }
        self.poll = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FIRST_CHECK_DELAY).await;
            loop {
                if this
                    .update(cx, |this, cx| this.start_check(false, cx))
                    .is_err()
                {
                    return;
                }
                cx.background_executor().timer(CHECK_INTERVAL).await;
            }
        }));
    }

    fn start_check(&mut self, manual: bool, cx: &mut Context<Self>) {
        if self.status.installs() {
            return;
        }
        if manual {
            self.status = Status::Checking;
            self.hide_result = None;
            cx.notify();
        }
        let fetch = cx.background_spawn(async { fetch_latest() });
        self.check = Some(cx.spawn(async move |this, cx| {
            let latest = fetch.await;
            let _ = this.update(cx, |this, cx| this.finish_check(latest, manual, cx));
        }));
    }

    fn finish_check(&mut self, latest: Option<Release>, manual: bool, cx: &mut Context<Self>) {
        if self.status.installs() {
            return;
        }
        let current = current_version();
        self.status = match latest {
            Some(release) if offer(&release.version, &current, self.skipped.as_ref(), manual) => {
                Status::Available(release)
            }
            Some(_) if manual => Status::UpToDate,
            None if manual => Status::Failed,
            // An automatic check that fails, such as when the computer is
            // offline, says nothing and keeps what the title bar shows.
            None => return,
            Some(_) => Status::Idle,
        };
        match self.status {
            Status::UpToDate => cx.emit(CheckResult::UpToDate),
            Status::Failed => cx.emit(CheckResult::Failed),
            _ => {}
        }
        if matches!(self.status, Status::UpToDate | Status::Failed) {
            self.hide_result = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(RESULT_TIME).await;
                let _ = this.update(cx, |this, cx| {
                    this.status = Status::Idle;
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    /// Downloads and installs `release` on the background executor. The
    /// title bar shows each step.
    fn start_install(&mut self, release: Release, cx: &mut Context<Self>) {
        let Some(package) = release.package.clone() else {
            return;
        };
        let (progress, steps) = async_channel::bounded(1);
        let start = Step::Downloading {
            received: 0,
            total: None,
        };
        self.status = Status::Installing(release.clone(), start);
        // The result of an earlier check must not hide the install.
        self.hide_result = None;
        cx.notify();
        let job = cx.background_spawn(async move { install::install(&package, &progress) });
        self.install = Some(cx.spawn(async move |this, cx| {
            // The channel holds only the newest step, and it closes when the
            // job ends.
            while let Ok(step) = steps.recv().await {
                let shown = this.update(cx, |this, cx| {
                    if let Status::Installing(_, shown) = &mut this.status {
                        *shown = step;
                        cx.notify();
                    }
                });
                if shown.is_err() {
                    return;
                }
            }
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.status = match result {
                    Ok(installed) => Status::Installed(release, installed),
                    Err(error) => Status::InstallFailed(release, error.into()),
                };
                cx.notify();
            });
        }));
    }

    /// Starts the new version and quits this one.
    fn restart(&mut self, cx: &mut Context<Self>) {
        let Status::Installed(release, installed) = &self.status else {
            return;
        };
        match install::relaunch(installed) {
            Ok(()) => cx.quit(),
            Err(error) => {
                self.status = Status::InstallFailed(release.clone(), error.into());
                cx.notify();
            }
        }
    }

    fn skip(&mut self, version: Version, cx: &mut Context<Self>) {
        self.skipped = Some(version);
        self.status = Status::Idle;
        self.save();
        cx.notify();
    }

    fn toggle_automatic(&mut self, cx: &mut Context<Self>) {
        self.check_automatically = !self.check_automatically;
        self.save();
        self.set_polling(cx);
        cx.notify();
    }

    /// A failure only loses the choice for the next run.
    fn save(&self) {
        let _ = settings::save_updates(json!({
            "check_automatically": self.check_automatically,
            "skipped_version": self.skipped.as_ref().map(Version::to_string),
        }));
    }
}

/// The item of the title bar: the button of a new version, the progress of
/// an install, or the restart. Nothing when there is nothing to say. The
/// result of a check by hand is a toast. `recording` holds the restart back, because a
/// restart stops the recording.
pub fn title_bar_item(updater: &Entity<Updater>, recording: bool, cx: &App) -> Option<AnyElement> {
    let muted = cx.theme().muted_foreground;
    let text = |text: SharedString| {
        div()
            .text_xs()
            .text_color(muted)
            .child(text)
            .into_any_element()
    };
    match &updater.read(cx).status {
        Status::Idle | Status::UpToDate | Status::Failed => None,
        Status::Checking => Some(text("Checking for updates…".into())),
        Status::Available(release) => {
            Some(available_button(updater.clone(), release.clone()).into_any_element())
        }
        Status::Installing(release, step) => {
            let (label, percent) = progress_label(&release.version, *step);
            Some(
                h_flex()
                    .gap_1p5()
                    .child(
                        ProgressCircle::new("update-progress")
                            .xsmall()
                            .value(percent),
                    )
                    .child(text(label.into()))
                    .into_any_element(),
            )
        }
        Status::Installed(release, _) => {
            Some(restart_button(updater.clone(), &release.version, recording).into_any_element())
        }
        Status::InstallFailed(release, error) => {
            Some(failed_button(updater.clone(), release.clone(), error.clone()).into_any_element())
        }
    }
}

/// The text of an install step and its percent for the progress circle.
/// Without the size of the download, the circle stays empty and the text
/// counts the megabytes.
fn progress_label(version: &Version, step: Step) -> (String, f32) {
    match step {
        Step::Downloading {
            received,
            total: Some(total),
        } if total > 0 => {
            let percent = (received.min(total) * 100 / total) as f32;
            (format!("Downloading {version}… {percent:.0}%"), percent)
        }
        Step::Downloading { received, .. } => (
            format!(
                "Downloading {version}… {:.1} MB",
                received as f64 / 1_000_000.
            ),
            0.,
        ),
        Step::Installing => (format!("Installing {version}…"), 100.),
    }
}

fn available_button(updater: Entity<Updater>, release: Release) -> impl IntoElement {
    Button::new("update")
        .ghost()
        .small()
        .icon(IconName::ArrowUp)
        .label(format!("{} available", release.version))
        .tooltip("A new version of Eldir is out")
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu: PopupMenu, _, _| {
            let version = release.version.clone();
            let menu = menu.min_w(px(260.)).label(format!(
                "Eldir {version} is available. You have {}.",
                current_version()
            ));
            // Without a package and checksum for this system, the browser
            // opens the release page.
            let menu = if release.package.is_some() {
                let (updater, release) = (updater.clone(), release.clone());
                menu.item(
                    PopupMenuItem::new("Install update").on_click(move |_, _, cx| {
                        let release = release.clone();
                        updater.update(cx, |updater, cx| updater.start_install(release, cx));
                    }),
                )
            } else {
                let url = release.download_url();
                menu.item(
                    PopupMenuItem::new("Download").on_click(move |_, _, cx| cx.open_url(&url)),
                )
            };
            let (updater, notes_url) = (updater.clone(), release.notes_url.clone());
            menu.item(
                PopupMenuItem::new("Release notes")
                    .on_click(move |_, _, cx| cx.open_url(&notes_url)),
            )
            .separator()
            .item(
                PopupMenuItem::new("Skip this version").on_click(move |_, _, cx| {
                    let version = version.clone();
                    updater.update(cx, |updater, cx| updater.skip(version, cx));
                }),
            )
        })
}

fn restart_button(
    updater: Entity<Updater>,
    version: &Version,
    recording: bool,
) -> impl IntoElement {
    let button = Button::new("update-restart")
        .primary()
        .small()
        .icon(IconName::ArrowUp)
        .label("Restart to update");
    if recording {
        button
            .disabled(true)
            .tooltip(format!("Stop the recording, then restart to use {version}"))
    } else {
        button
            .tooltip(format!("Eldir {version} is installed. Restart to use it."))
            .on_click(move |_, _, cx| updater.update(cx, |updater, cx| updater.restart(cx)))
    }
}

fn failed_button(
    updater: Entity<Updater>,
    release: Release,
    error: SharedString,
) -> impl IntoElement {
    Button::new("update-failed")
        .ghost()
        .small()
        .icon(IconName::TriangleAlert)
        .label("Update failed")
        .tooltip("Eldir could not install the update")
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu: PopupMenu, _, _| {
            let (retry, release) = (updater.clone(), release.clone());
            let url = release.download_url();
            let notes_url = release.notes_url.clone();
            // A menu label does not wrap, and the reason can be long.
            let reason = error.clone();
            menu.min_w(px(260.))
                .item(
                    PopupMenuItem::element(move |_, _| {
                        div()
                            .w(px(340.))
                            .py_1()
                            .whitespace_normal()
                            .child(reason.clone())
                    })
                    .accessibility_label(error.clone())
                    .disabled(true),
                )
                .separator()
                .item(PopupMenuItem::new("Try again").on_click(move |_, _, cx| {
                    let release = release.clone();
                    retry.update(cx, |updater, cx| updater.start_install(release, cx));
                }))
                .item(
                    PopupMenuItem::new("Download in the browser")
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                )
                .item(
                    PopupMenuItem::new("Release notes")
                        .on_click(move |_, _, cx| cx.open_url(&notes_url)),
                )
        })
}

/// Opens the dialog of the version and the updates, and checks for a newer
/// version.
pub fn open(updater: Entity<Updater>, window: &mut Window, cx: &mut App) {
    updater.update(cx, |updater, cx| {
        if !matches!(updater.status, Status::Checking | Status::Available(_)) {
            updater.start_check(true, cx);
        }
    });
    let view = cx.new(|cx| VersionView {
        _updates: cx.observe(&updater, |_, _, cx| cx.notify()),
        updater,
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title(
                div()
                    .font_family(theme::JETBRAINS_MONO)
                    .child("Version and updates"),
            )
            .centered()
            .w(px(460.))
            .entrance(DialogEntrance::None)
            .child(view.clone())
            .footer(
                h_flex().justify_end().child(
                    Button::new("version-done")
                        .primary()
                        .small()
                        .w(px(80.))
                        .label("Done")
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
            )
    });
}

struct VersionView {
    updater: Entity<Updater>,
    _updates: Subscription,
}

impl Render for VersionView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .font_family(theme::JETBRAINS_MONO)
            .text_sm()
            .child(controls(&self.updater, cx))
    }
}

fn controls(updater: &Entity<Updater>, cx: &App) -> Div {
    let state = updater.read(cx);
    let (check, toggle) = (updater.clone(), updater.clone());
    let result = match &state.status {
        Status::Checking => Some("Checking…".to_string()),
        Status::UpToDate => Some("Up to date".to_string()),
        Status::Failed => Some("Could not check for updates".to_string()),
        Status::Available(release) => {
            Some(format!("{} available in the title bar", release.version))
        }
        _ => None,
    };
    v_flex()
        .gap_2()
        .child(
            h_flex()
                .justify_between()
                .child(format!("Eldir {}", current_version()))
                .child(
                    Button::new("check-updates")
                        .small()
                        .outline()
                        .label("Check for updates")
                        .disabled(
                            state.status.installs() || matches!(state.status, Status::Checking),
                        )
                        .on_click(move |_, _, cx| {
                            check.update(cx, |updater, cx| updater.start_check(true, cx));
                        }),
                ),
        )
        .child(
            h_flex()
                .justify_between()
                .flex_wrap()
                .child(
                    Switch::new("automatic-updates")
                        .small()
                        .label("Check automatically")
                        .checked(state.check_automatically)
                        .on_change(move |_, _, cx| {
                            toggle.update(cx, |updater, cx| updater.toggle_automatic(cx));
                        }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .children(result),
                ),
        )
}

#[cfg(test)]
mod tests {
    use semver::Version;

    use super::{ASSET, Package, Release, offer};

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    #[test]
    fn offers_only_a_newer_version_that_the_user_did_not_skip() {
        let current = version("0.1.9");
        // As text, "0.1.10" sorts before "0.1.9".
        assert!(offer(&version("0.1.10"), &current, None, false));
        assert!(!offer(&version("0.1.9"), &current, None, true));
        assert!(!offer(&version("0.1.8"), &current, None, true));

        let skipped = version("0.1.10");
        assert!(!offer(&skipped, &current, Some(&skipped), false));
        assert!(offer(&skipped, &current, Some(&skipped), true));
        assert!(offer(&version("0.1.11"), &current, Some(&skipped), false));

        // A pre-release is older than its release.
        assert!(offer(
            &version("0.2.0"),
            &version("0.2.0-rc.1"),
            None,
            false
        ));
    }

    #[test]
    fn reads_the_package_of_this_system_or_falls_back_to_the_release_page() {
        let notes = "https://github.com/betty2310/eldir/releases/tag/v0.1.5";
        let text = format!(
            r#"{{ "version": "0.1.5", "notes_url": "{notes}",
                 "assets": {{ "{ASSET}": {{ "url": "https://example.com/pkg", "sha256": "ab" }} }} }}"#
        );
        let release = Release::from_json(&text).unwrap();
        assert_eq!(release.version, version("0.1.5"));
        assert_eq!(
            release.package,
            Some(Package {
                url: "https://example.com/pkg".into(),
                sha256: "ab".into(),
            })
        );
        assert_eq!(release.download_url(), "https://example.com/pkg");

        let no_asset =
            format!(r#"{{ "version": "0.1.5", "notes_url": "{notes}", "assets": {{}} }}"#);
        let release = Release::from_json(&no_asset).unwrap();
        assert_eq!(release.package, None);
        assert_eq!(release.download_url(), notes);

        // A package without a checksum is not installed.
        let no_checksum = format!(
            r#"{{ "version": "0.1.5", "notes_url": "{notes}",
                 "assets": {{ "{ASSET}": {{ "url": "https://example.com/pkg" }} }} }}"#
        );
        assert_eq!(Release::from_json(&no_checksum).unwrap().package, None);

        assert_eq!(Release::from_json(r#"{ "version": "five" }"#), None);
    }
}
