//! In-app updates: state, messages, and the card in Settings → About.
//!
//! `gema-update` finds, verifies and installs releases; this module only drives
//! it. Nothing is contacted unless the user presses the button or switched on
//! the daily check, and nothing is downloaded or installed without a click.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use gema_core::domain::Settings;
use gema_update::{Release, UpdateError, Updater};
use iced::widget::{column, progress_bar, row, text, Column};
use iced::{clipboard, Alignment, Border, Color, Element, Length, Subscription, Task};

use crate::icons;
use crate::paths::{ensure_private_dir, resolve_data_dir};
use crate::state::{GemaApp, Message, ToastTone};
use crate::theme::Palette;
use crate::views::settings::{card_heading, section_card};
use crate::views::{ghost_btn, h_divider, pill_btn, toggle_row, FONT_MEDIUM};

const CURRENT: &str = env!("CARGO_PKG_VERSION");
const DAY: i64 = 24 * 60 * 60;
const MAX_NOTES: usize = 2000;

#[derive(Debug, Clone, Default)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    Downloading(Release, Arc<AtomicU64>),
    /// Downloaded and checked. Installing quits the app, so it waits for a click.
    Ready(Release, PathBuf),
    Installing(Release),
    /// The new version is on disk; this process still runs the old one.
    Installed(String),
    /// The release is kept so the user can try again without a new check.
    Failed(UpdateError, Option<Release>),
}

impl UpdateStatus {
    /// A new check must not throw away a release that is being worked on.
    fn can_check(&self) -> bool {
        matches!(
            self,
            Self::Idle | Self::UpToDate | Self::Available(_) | Self::Failed(..)
        )
    }
}

#[derive(Debug, Default)]
pub struct UpdateState {
    pub status: UpdateStatus,
    /// Decided at startup: the running file is gone after an update.
    can_install: bool,
    quits_to_install: bool,
}

impl UpdateState {
    pub fn new() -> Self {
        Self {
            status: UpdateStatus::Idle,
            can_install: gema_update::can_install(),
            quits_to_install: gema_update::QUITS_TO_INSTALL,
        }
    }
}

#[derive(Debug, Clone)]
pub enum UpdateMsg {
    Check,
    /// Startup or hourly tick: checks only if a daily check is due.
    AutoCheck,
    Checked {
        automatic: bool,
        result: Result<Option<Release>, UpdateError>,
    },
    SetAuto(bool),
    Install,
    Downloaded(Result<PathBuf, UpdateError>),
    InstallReady,
    Installed(Result<(), UpdateError>),
    /// Redraws the progress bar.
    Progress,
    CopyLink,
    Restart,
}

/// Whether the daily check should run. A last check in the future means the
/// clock was changed, so it does not count.
fn is_due(settings: &Settings, now: i64) -> bool {
    let since = now - settings.last_update_check;
    settings.auto_check_updates && !(0..DAY).contains(&since)
}

fn download_page(version: &str) -> String {
    format!("{}/tag/v{version}", gema_update::RELEASES_URL)
}

pub fn subscription(app: &GemaApp) -> Subscription<Message> {
    let mut subs = Vec::new();
    if app.settings.auto_check_updates {
        subs.push(
            iced::time::every(Duration::from_secs(60 * 60))
                .map(|_| Message::Update(UpdateMsg::AutoCheck)),
        );
    }
    if matches!(app.updates.status, UpdateStatus::Downloading(..)) {
        subs.push(
            iced::time::every(Duration::from_millis(200))
                .map(|_| Message::Update(UpdateMsg::Progress)),
        );
    }
    Subscription::batch(subs)
}

pub fn handle(app: &mut GemaApp, message: UpdateMsg) -> Task<Message> {
    match message {
        UpdateMsg::Check => check(app, false),
        UpdateMsg::AutoCheck => {
            if is_due(&app.settings, chrono::Utc::now().timestamp()) {
                return check(app, true);
            }
            Task::none()
        }
        UpdateMsg::Checked { automatic, result } => {
            // Late answers must not replace a download that started meanwhile.
            if !matches!(app.updates.status, UpdateStatus::Checking) {
                return Task::none();
            }
            app.updates.status = match result {
                Ok(Some(release)) => {
                    if automatic {
                        app.set_toast(
                            ToastTone::Info,
                            format!(
                                "Gema {} is available. See Settings → About.",
                                release.version
                            ),
                        );
                    }
                    UpdateStatus::Available(release)
                }
                Ok(None) => UpdateStatus::UpToDate,
                // Being offline is no reason to bother anyone.
                Err(UpdateError::Network(_) | UpdateError::NotPublished) if automatic => {
                    UpdateStatus::Idle
                }
                Err(err) => UpdateStatus::Failed(err, None),
            };
            Task::none()
        }
        UpdateMsg::SetAuto(on) => {
            app.apply_settings_update(|s| s.auto_check_updates = on);
            handle(app, UpdateMsg::AutoCheck)
        }
        UpdateMsg::Install => {
            let release = match &app.updates.status {
                UpdateStatus::Available(release) | UpdateStatus::Failed(_, Some(release)) => {
                    release.clone()
                }
                _ => return Task::none(),
            };
            if !app.updates.can_install {
                return Task::none();
            }
            let progress = Arc::new(AtomicU64::new(0));
            app.updates.status = UpdateStatus::Downloading(release.clone(), progress.clone());
            Task::perform(
                async move {
                    let dir = resolve_data_dir().join("updates");
                    ensure_private_dir(&dir)
                        .map_err(|err| UpdateError::Storage(err.to_string()))?;
                    let name = release.installer.as_ref().map(|i| i.name.as_str());
                    remove_old_downloads(&dir, name.unwrap_or_default());
                    Updater::official()?
                        .download(&release, &dir, &progress)
                        .await
                },
                |result| Message::Update(UpdateMsg::Downloaded(result)),
            )
        }
        UpdateMsg::Downloaded(result) => {
            let UpdateStatus::Downloading(release, _) = &app.updates.status else {
                return Task::none();
            };
            let release = release.clone();
            match result {
                Ok(package) if app.updates.quits_to_install => {
                    app.updates.status = UpdateStatus::Ready(release, package);
                    Task::none()
                }
                Ok(package) => start_installing(app, release, package),
                Err(err) => {
                    app.updates.status = UpdateStatus::Failed(err, Some(release));
                    Task::none()
                }
            }
        }
        UpdateMsg::InstallReady => {
            let UpdateStatus::Ready(release, package) = &app.updates.status else {
                return Task::none();
            };
            let (release, package) = (release.clone(), package.clone());
            start_installing(app, release, package)
        }
        UpdateMsg::Installed(result) => {
            let UpdateStatus::Installing(release) = &app.updates.status else {
                return Task::none();
            };
            if result.is_ok() && app.updates.quits_to_install {
                // Setup is waiting for this and then starts the new version.
                return app.quit();
            }
            let release = release.clone();
            app.updates.status = match result {
                Ok(()) => {
                    app.set_toast(
                        ToastTone::Success,
                        format!("Gema {} is installed. Restart to use it.", release.version),
                    );
                    UpdateStatus::Installed(release.version)
                }
                Err(UpdateError::Cancelled) => UpdateStatus::Available(release),
                Err(err) => {
                    // macOS may refuse it every time. Offer the download instead.
                    if cfg!(target_os = "macos") && matches!(err, UpdateError::Install(_)) {
                        app.updates.can_install = false;
                    }
                    UpdateStatus::Failed(err, Some(release))
                }
            };
            Task::none()
        }
        UpdateMsg::Progress => Task::none(),
        UpdateMsg::CopyLink => {
            let version = match &app.updates.status {
                UpdateStatus::Available(r) | UpdateStatus::Failed(_, Some(r)) => &r.version,
                _ => return Task::none(),
            };
            let link = download_page(version);
            app.set_toast(ToastTone::Success, format!("Copied link: {link}"));
            clipboard::write(link)
        }
        UpdateMsg::Restart => {
            if !matches!(app.updates.status, UpdateStatus::Installed(_)) {
                return Task::none();
            }
            // On Windows the app has quit before it could get here.
            #[cfg(windows)]
            {
                Task::none()
            }
            #[cfg(not(windows))]
            if app.has_unsaved_editors() {
                app.set_toast(
                    ToastTone::Warning,
                    "Save or close the edited files first, then restart Gema.",
                );
                return Task::none();
            }
            #[cfg(not(windows))]
            match gema_update::restart() {
                Ok(()) => app.quit(),
                Err(err) => {
                    app.set_toast(ToastTone::Danger, format!("Could not restart: {err}"));
                    Task::none()
                }
            }
        }
    }
}

/// Setup cannot delete itself on Windows, so earlier versions are still here.
/// The same version stays: another Gema window may be about to install it.
fn remove_old_downloads(dir: &Path, current: &str) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_name() != current {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn start_installing(app: &mut GemaApp, release: Release, package: PathBuf) -> Task<Message> {
    app.updates.status = UpdateStatus::Installing(release.clone());
    Task::perform(
        async move { gema_update::install(&release, &package).await },
        |result| Message::Update(UpdateMsg::Installed(result)),
    )
}

fn check(app: &mut GemaApp, automatic: bool) -> Task<Message> {
    if !app.updates.status.can_check() {
        return Task::none();
    }
    let now = chrono::Utc::now().timestamp();
    app.apply_settings_update(|s| s.last_update_check = now);
    app.updates.status = UpdateStatus::Checking;
    Task::perform(
        async { Updater::official()?.check(CURRENT).await },
        move |result| Message::Update(UpdateMsg::Checked { automatic, result }),
    )
}

/// Release notes as plain text, limited so they cannot flood the page.
fn short_notes(notes: &str) -> String {
    let clean: String = notes
        .trim()
        .chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .take(MAX_NOTES)
        .collect();
    clean
}

fn megabytes(bytes: u64) -> f64 {
    bytes as f64 / 1_000_000.0
}

pub fn view_card(app: &GemaApp, palette: Palette) -> Element<'_, Message> {
    let status = &app.updates.status;
    let (headline, detail) = match status {
        UpdateStatus::Idle => (
            format!("You are using version {CURRENT}"),
            "Updates are downloaded from GitHub and only installed if their signature is valid."
                .to_string(),
        ),
        UpdateStatus::Checking => ("Checking for updates…".to_string(), String::new()),
        UpdateStatus::UpToDate => (
            "Gema is up to date".to_string(),
            format!("Version {CURRENT} is the newest version."),
        ),
        UpdateStatus::Available(release) => (
            format!("Version {} is available", release.version),
            if release.installer.is_none() {
                "There is no installer for this system yet.".to_string()
            } else if app.updates.can_install && app.updates.quits_to_install {
                "Nothing is installed until you confirm after the download.".to_string()
            } else if app.updates.can_install && cfg!(target_os = "macos") {
                "Open sessions stay connected until you restart.".to_string()
            } else if app.updates.can_install {
                "Your system asks for your administrator password before installing. Open sessions stay connected until you restart.".to_string()
            } else if cfg!(target_os = "macos") {
                "Gema cannot replace itself here. Move it to the Applications folder, or download the new version from the release page.".to_string()
            } else {
                "This copy was not installed from the package, so it cannot update itself. Download the new version from the release page.".to_string()
            },
        ),
        UpdateStatus::Downloading(release, progress) => {
            let size = release.installer.as_ref().map_or(0, |i| i.size);
            (
                format!("Downloading version {}…", release.version),
                format!(
                    "{:.1} of {:.1} MB",
                    megabytes(progress.load(Ordering::Relaxed)),
                    megabytes(size)
                ),
            )
        }
        UpdateStatus::Ready(release, _) => (
            format!("Version {} is ready to install", release.version),
            "Gema closes to install the update and starts again. All open sessions end. Close other Gema windows too."
                .to_string(),
        ),
        UpdateStatus::Installing(release) => (
            format!("Installing version {}…", release.version),
            if app.updates.quits_to_install {
                "Gema closes in a moment.".to_string()
            } else if cfg!(target_os = "macos") {
                "This takes a moment.".to_string()
            } else {
                "Confirm with your administrator password in the system dialog.".to_string()
            },
        ),
        UpdateStatus::Installed(version) => (
            format!("Version {version} is installed"),
            "Restart Gema to use it. Restarting closes all open sessions.".to_string(),
        ),
        UpdateStatus::Failed(err, _) => (
            "The update did not work".to_string(),
            format!("{}. Version {CURRENT} is still installed.", capitalize(err)),
        ),
    };

    let failed = matches!(status, UpdateStatus::Failed(..));
    let mut info = Column::new().spacing(2).width(Length::Fill).push(
        text(headline)
            .size(13.5)
            .font(FONT_MEDIUM)
            .color(palette.fg),
    );
    if !detail.is_empty() {
        info = info.push(text(detail).size(12.0).color(if failed {
            palette.danger
        } else {
            palette.fg_muted
        }));
    }

    let primary = |label, message| {
        pill_btn(
            None,
            label,
            palette.primary_blue,
            palette.primary_btn_hover,
            Color::WHITE,
            Color::TRANSPARENT,
            Message::Update(message),
        )
    };
    let recheck = || {
        ghost_btn(
            Some(icons::REFRESH),
            "Check for updates",
            palette,
            Message::Update(UpdateMsg::Check),
        )
    };
    let action: Option<Element<'_, Message>> = match status {
        UpdateStatus::Idle | UpdateStatus::UpToDate | UpdateStatus::Failed(_, None) => {
            Some(recheck())
        }
        UpdateStatus::Available(release) | UpdateStatus::Failed(_, Some(release)) => {
            Some(if release.installer.is_some() && app.updates.can_install {
                let label = if failed {
                    "Try again"
                } else {
                    "Download and install"
                };
                primary(label, UpdateMsg::Install)
            } else {
                ghost_btn(
                    Some(icons::COPY),
                    "Copy download link",
                    palette,
                    Message::Update(UpdateMsg::CopyLink),
                )
            })
        }
        UpdateStatus::Ready(..) => Some(primary("Install and restart", UpdateMsg::InstallReady)),
        UpdateStatus::Installed(_) => Some(primary("Restart now", UpdateMsg::Restart)),
        UpdateStatus::Checking | UpdateStatus::Downloading(..) | UpdateStatus::Installing(_) => {
            None
        }
    };

    let mut content = column![
        card_heading("Updates", palette),
        row![info]
            .push(action)
            .spacing(14)
            .align_y(Alignment::Center),
    ]
    .spacing(12);
    if let UpdateStatus::Downloading(release, progress) = status {
        let size = release.installer.as_ref().map_or(1, |i| i.size);
        let done = progress.load(Ordering::Relaxed) as f32 / size as f32;
        content = content.push(progress_bar(0.0..=1.0, done).girth(6.0).style(move |_| {
            progress_bar::Style {
                background: palette.border.into(),
                bar: palette.primary_blue.into(),
                border: Border {
                    radius: 3.0.into(),
                    ..Border::default()
                },
            }
        }));
    }
    if let UpdateStatus::Available(release) = status {
        let notes = short_notes(&release.notes);
        if !notes.is_empty() {
            content = content.push(text(notes).size(12.5).color(palette.fg));
        }
    }
    content = content.push(h_divider(palette.border)).push(toggle_row(
        palette,
        "Check automatically once a day",
        Some("Asks GitHub for the newest version. Nothing is downloaded without your click."),
        app.settings.auto_check_updates,
        |on| Message::Update(UpdateMsg::SetAuto(on)),
    ));
    section_card(palette, content)
}

fn capitalize(err: &UpdateError) -> String {
    let message = err.to_string();
    let mut chars = message.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gema_storage::{InMemorySecretStore, VaultStore};
    use gema_update::Installer;

    fn app() -> GemaApp {
        let secrets = Arc::new(InMemorySecretStore::new());
        let store = Arc::new(VaultStore::open_in_memory(secrets).unwrap());
        let mut app = GemaApp::new_with_store(store).0;
        app.updates.can_install = true;
        app.updates.quits_to_install = false;
        app
    }

    fn release() -> Release {
        Release {
            version: "9.0.0".to_string(),
            notes: String::new(),
            installer: Some(Installer {
                name: "gema.deb".to_string(),
                size: 10,
                sha256: "0".repeat(64),
            }),
        }
    }

    fn send(app: &mut GemaApp, message: UpdateMsg) {
        let _ = app.update(Message::Update(message));
    }

    fn checked(app: &mut GemaApp, automatic: bool, result: Result<Option<Release>, UpdateError>) {
        app.updates.status = UpdateStatus::Checking;
        send(app, UpdateMsg::Checked { automatic, result });
    }

    #[test]
    fn automatic_checks_are_off_until_switched_on_and_run_once_a_day() {
        let mut app = app();
        assert!(!app.settings.auto_check_updates);
        send(&mut app, UpdateMsg::AutoCheck);
        assert!(matches!(app.updates.status, UpdateStatus::Idle));

        send(&mut app, UpdateMsg::SetAuto(true));
        assert!(matches!(app.updates.status, UpdateStatus::Checking));
        let saved = app.store.get_settings().unwrap();
        assert!(saved.auto_check_updates && saved.last_update_check > 0);

        let last = saved.last_update_check;
        assert!(!is_due(&saved, last + DAY - 1));
        assert!(is_due(&saved, last + DAY));
        assert!(is_due(&saved, last - 60), "a clock set back must not block");
    }

    #[test]
    fn an_update_goes_from_found_to_installed_only_by_clicks() {
        let mut app = app();
        checked(&mut app, true, Ok(Some(release())));
        assert!(matches!(app.updates.status, UpdateStatus::Available(_)));
        assert!(app.toasts.iter().any(|t| t.text.contains("9.0.0")));

        send(&mut app, UpdateMsg::Install);
        assert!(matches!(app.updates.status, UpdateStatus::Downloading(..)));
        // Neither a new check nor a late answer disturbs the download.
        send(&mut app, UpdateMsg::Check);
        let late = UpdateMsg::Checked {
            automatic: false,
            result: Ok(None),
        };
        send(&mut app, late);
        assert!(matches!(app.updates.status, UpdateStatus::Downloading(..)));

        send(&mut app, UpdateMsg::Downloaded(Ok(PathBuf::from("x"))));
        assert!(matches!(app.updates.status, UpdateStatus::Installing(_)));
        send(&mut app, UpdateMsg::Installed(Ok(())));
        assert!(matches!(&app.updates.status, UpdateStatus::Installed(v) if v == "9.0.0"));
    }

    #[test]
    fn on_windows_installing_is_a_second_click_and_failing_keeps_the_app_open() {
        let mut app = app();
        app.updates.quits_to_install = true;
        checked(&mut app, false, Ok(Some(release())));
        // Nothing to install before the download is complete.
        send(&mut app, UpdateMsg::InstallReady);
        assert!(matches!(app.updates.status, UpdateStatus::Available(_)));
        send(&mut app, UpdateMsg::Install);
        send(&mut app, UpdateMsg::InstallReady);
        assert!(matches!(app.updates.status, UpdateStatus::Downloading(..)));

        send(&mut app, UpdateMsg::Downloaded(Ok(PathBuf::from("x"))));
        assert!(matches!(app.updates.status, UpdateStatus::Ready(..)));
        assert!(!app.updates.status.can_check());

        send(&mut app, UpdateMsg::InstallReady);
        assert!(matches!(app.updates.status, UpdateStatus::Installing(_)));
        let blocked = UpdateError::Install("blocked".to_string());
        send(&mut app, UpdateMsg::Installed(Err(blocked)));
        assert!(matches!(
            app.updates.status,
            UpdateStatus::Failed(UpdateError::Install(_), Some(_))
        ));
    }

    #[test]
    fn failures_can_be_retried_and_a_dismissed_dialog_is_no_failure() {
        let mut app = app();
        checked(&mut app, false, Ok(Some(release())));
        send(&mut app, UpdateMsg::Install);
        send(&mut app, UpdateMsg::Downloaded(Err(UpdateError::BadFile)));
        assert!(matches!(
            app.updates.status,
            UpdateStatus::Failed(UpdateError::BadFile, Some(_))
        ));
        send(&mut app, UpdateMsg::Install);
        send(&mut app, UpdateMsg::Downloaded(Ok(PathBuf::from("x"))));
        send(&mut app, UpdateMsg::Installed(Err(UpdateError::Cancelled)));
        assert!(matches!(app.updates.status, UpdateStatus::Available(_)));
    }

    #[test]
    fn being_offline_is_silent_for_automatic_checks_but_a_bad_signature_is_not() {
        let mut app = app();
        let offline = || Err(UpdateError::Network("offline".to_string()));
        checked(&mut app, true, offline());
        assert!(matches!(app.updates.status, UpdateStatus::Idle));
        checked(&mut app, false, offline());
        assert!(matches!(app.updates.status, UpdateStatus::Failed(..)));
        checked(&mut app, true, Err(UpdateError::BadSignature));
        assert!(matches!(app.updates.status, UpdateStatus::Failed(..)));
    }

    #[test]
    fn a_copy_that_was_not_installed_from_the_package_never_downloads() {
        let mut app = app();
        app.updates.can_install = false;
        checked(&mut app, false, Ok(Some(release())));
        send(&mut app, UpdateMsg::Install);
        assert!(matches!(app.updates.status, UpdateStatus::Available(_)));
        send(&mut app, UpdateMsg::Restart);
        assert!(download_page("9.0.0").ends_with("/releases/tag/v9.0.0"));
    }

    #[test]
    fn a_download_that_another_window_may_install_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let [old, current] = ["gema-1.exe", "gema-2.exe"].map(|name| dir.path().join(name));
        std::fs::write(&old, "").unwrap();
        std::fs::write(&current, "").unwrap();
        remove_old_downloads(dir.path(), "gema-2.exe");
        assert!(!old.exists() && current.exists());
    }

    #[test]
    fn release_notes_are_plain_and_short() {
        assert_eq!(short_notes(" a\u{1b}[31m\nb\r\n"), "a[31m\nb");
        assert_eq!(short_notes(&"x".repeat(9000)).len(), MAX_NOTES);
    }
}
