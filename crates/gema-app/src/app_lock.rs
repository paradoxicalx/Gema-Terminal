//! Hides Gema behind a password when it was not used for a while.
//!
//! This keeps others away from an open Gema. It is no encryption: the secrets stay in
//! the keychain of the system, and sessions go on behind the lock.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use gema_core::{domain::Settings, GemaError};
use gema_storage::{vault::LockCheck, VaultStore};
use iced::widget::{operation, Id};
use iced::{event, Subscription, Task};
use zeroize::Zeroize;

use crate::state::{ActiveTab, GemaApp, Message, SettingsSection, ToastTone};

pub const INPUT: &str = "__gema_lock_password__";
pub const MINUTES: [u32; 6] = [1, 5, 15, 30, 60, 0];
const MIN_LENGTH: usize = 6;
/// After so many wrong passwords the next try has to wait.
const FREE_TRIES: u32 = 5;

#[derive(Debug, Clone)]
pub enum LockMessage {
    Now,
    Tick,
    Input(String),
    Submit,
    Checked(Result<LockCheck, String>),
    Password(String),
    Repeat(String),
    TurnOn,
    TurnedOn(Result<(), String>),
    TurnOff,
    TurnedOff(Result<LockCheck, String>),
    Minutes(u32),
}

#[derive(Default)]
pub struct AppLock {
    pub locked: bool,
    pub input: String,
    /// A password is being compared or stored, which takes a moment on purpose.
    pub busy: bool,
    pub error: Option<String>,
    failures: u32,
    try_after: Option<Instant>,
    /// The fields in Settings. To turn the lock off only the first one is used.
    pub password: String,
    pub repeat: String,
}

impl AppLock {
    pub fn at_start(is_on: bool) -> Self {
        Self {
            locked: is_on,
            ..Self::default()
        }
    }

    /// A locked editor window cannot ask what to do with its changes.
    pub fn tell_about_changes(&mut self) {
        if self.locked {
            self.error = Some("Unlock first. This file has unsaved changes".to_string());
        }
    }

    fn forget_input(&mut self) {
        self.input.zeroize();
        self.password.zeroize();
        self.repeat.zeroize();
    }

    /// Counts a wrong password and says how long the next try has to wait.
    fn count_failure(&mut self, now: Instant) {
        self.failures += 1;
        let wait = match self.failures.checked_sub(FREE_TRIES) {
            Some(more) => Duration::from_secs((5 << more.min(4)).min(60)),
            None => Duration::ZERO,
        };
        self.try_after = (!wait.is_zero()).then(|| now + wait);
        self.error = Some(if wait.is_zero() {
            "Wrong password".to_string()
        } else {
            format!("Wrong password. Wait {} seconds", wait.as_secs())
        });
    }

    fn has_to_wait(&mut self, now: Instant) -> bool {
        let left = self
            .try_after
            .map_or(Duration::ZERO, |end| end.saturating_duration_since(now));
        if !left.is_zero() {
            self.error = Some(format!("Wait {} seconds", left.as_secs() + 1));
        }
        !left.is_zero()
    }
}

/// When a key or the mouse was last used in any window. The clock of the wall is there
/// because the other one stands still while some computers sleep.
static LAST_INPUT: Mutex<Option<(Instant, SystemTime)>> = Mutex::new(None);

fn note_input() {
    if let Ok(mut last) = LAST_INPUT.lock() {
        *last = Some((Instant::now(), SystemTime::now()));
    }
}

fn time_without_input() -> Duration {
    let last = LAST_INPUT.lock().ok().and_then(|last| *last);
    last.map_or(Duration::ZERO, |(instant, wall)| {
        instant.elapsed().max(wall.elapsed().unwrap_or_default())
    })
}

pub fn subscription(app: &GemaApp) -> Subscription<Message> {
    if app.lock.locked || !app.settings.app_lock || app.settings.lock_after_minutes == 0 {
        return Subscription::none();
    }
    let input = event::listen_with(|event, _, _| {
        if matches!(
            event,
            iced::Event::Keyboard(_) | iced::Event::Mouse(_) | iced::Event::Touch(_)
        ) {
            note_input();
        }
        None
    });
    let tick = iced::time::every(Duration::from_secs(5)).map(|_| Message::Lock(LockMessage::Tick));
    Subscription::batch([input, tick])
}

/// Settings that cannot be read must not open the lock.
pub fn settings_at_start(read: Result<Settings, GemaError>, store: &VaultStore) -> Settings {
    read.unwrap_or_else(|err| {
        tracing::error!(error = %err, "failed to read the settings");
        Settings {
            app_lock: store.has_app_lock().unwrap_or(true),
            ..Settings::default()
        }
    })
}

pub fn focus_input() -> Task<Message> {
    operation::focus(Id::new(INPUT))
}

impl GemaApp {
    /// Input that must not reach what is behind the lock. Everything else comes from
    /// work that goes on, or from the lock itself.
    pub(crate) fn lock_refuses(&self, message: &Message) -> bool {
        self.lock.locked
            && matches!(
                message,
                Message::WindowKeyPressed(..)
                    | Message::WindowShortcut(..)
                    | Message::FileDropped(..)
            )
    }

    pub(crate) fn handle_lock(&mut self, message: LockMessage) -> Task<Message> {
        match message {
            LockMessage::Now => {
                if self.settings.app_lock {
                    return self.lock_now();
                }
                self.active_settings_section = SettingsSection::Keychain;
                self.set_toast(ToastTone::Info, "Choose a password for the lock first");
                return self.update(Message::ActivateTab(ActiveTab::Settings));
            }
            LockMessage::Tick => return self.lock_when_unused(time_without_input()),
            LockMessage::Input(input) => {
                self.lock.input = input;
                self.lock.error = None;
            }
            LockMessage::Submit => {
                let lock = &mut self.lock;
                if lock.busy || lock.input.is_empty() || lock.has_to_wait(Instant::now()) {
                    return Task::none();
                }
                lock.busy = true;
                let password = zeroize::Zeroizing::new(std::mem::take(&mut lock.input));
                let store = Arc::clone(&self.store);
                return in_background(
                    move || store.check_app_lock(&password),
                    LockMessage::Checked,
                );
            }
            LockMessage::Checked(result) => return self.on_lock_checked(result),
            LockMessage::Password(text) => {
                self.lock.password = text;
                self.lock.error = None;
            }
            LockMessage::Repeat(text) => {
                self.lock.repeat = text;
                self.lock.error = None;
            }
            LockMessage::TurnOn => {
                let lock = &mut self.lock;
                if lock.busy || self.settings.app_lock {
                    return Task::none();
                }
                if lock.password.chars().count() < MIN_LENGTH {
                    lock.error = Some(format!("Use at least {MIN_LENGTH} characters"));
                    return Task::none();
                }
                if lock.password != lock.repeat {
                    lock.error = Some("The two passwords are different".to_string());
                    return Task::none();
                }
                lock.busy = true;
                let password = zeroize::Zeroizing::new(lock.password.clone());
                let store = Arc::clone(&self.store);
                return in_background(move || store.set_app_lock(&password), LockMessage::TurnedOn);
            }
            LockMessage::TurnedOn(result) => {
                self.lock.busy = false;
                match result {
                    Ok(()) => {
                        self.lock.forget_input();
                        self.apply_settings_update(|s| s.app_lock = true);
                        note_input();
                        self.set_toast(ToastTone::Success, "The app lock is on");
                    }
                    Err(err) => self.lock.error = Some(err),
                }
            }
            LockMessage::TurnOff => {
                let lock = &mut self.lock;
                if lock.busy || lock.password.is_empty() || lock.has_to_wait(Instant::now()) {
                    return Task::none();
                }
                lock.busy = true;
                let password = zeroize::Zeroizing::new(std::mem::take(&mut lock.password));
                let store = Arc::clone(&self.store);
                return in_background(
                    move || store.remove_app_lock(&password),
                    LockMessage::TurnedOff,
                );
            }
            LockMessage::TurnedOff(result) => {
                self.lock.busy = false;
                match result {
                    Ok(LockCheck::Wrong) => self.lock.count_failure(Instant::now()),
                    Ok(LockCheck::Right | LockCheck::NoPassword) => {
                        self.turn_lock_off();
                        self.set_toast(ToastTone::Success, "The app lock is off");
                    }
                    Err(err) => self.lock.error = Some(err),
                }
            }
            LockMessage::Minutes(minutes) => {
                note_input();
                self.apply_settings_update(|s| s.lock_after_minutes = minutes);
            }
        }
        Task::none()
    }

    fn on_lock_checked(&mut self, result: Result<LockCheck, String>) -> Task<Message> {
        self.lock.busy = false;
        match result {
            Ok(LockCheck::Right) => {
                self.lock = AppLock::default();
                note_input();
                return Task::none();
            }
            // Whoever can remove the entry can read the other secrets there as well, so
            // staying locked would protect nothing. It is the way out when the password
            // was forgotten.
            Ok(LockCheck::NoPassword) => {
                self.turn_lock_off();
                self.set_toast(
                    ToastTone::Warning,
                    "The lock password is no longer in the keychain. The app lock is off",
                );
                return Task::none();
            }
            Ok(LockCheck::Wrong) => self.lock.count_failure(Instant::now()),
            Err(err) => self.lock.error = Some(err),
        }
        focus_input()
    }

    fn turn_lock_off(&mut self) {
        self.lock.forget_input();
        self.lock = AppLock::default();
        self.apply_settings_update(|s| s.app_lock = false);
    }

    fn lock_now(&mut self) -> Task<Message> {
        if !self.lock.locked {
            self.lock.forget_input();
            self.lock.error = None;
            self.lock.locked = true;
            // Nothing that the mouse holds may go on behind the lock.
            self.tab_drag = None;
            self.sftp.drag = None;
            self.ai_panel_resizing = false;
        }
        focus_input()
    }

    fn lock_when_unused(&mut self, unused: Duration) -> Task<Message> {
        let limit = Duration::from_secs(u64::from(self.settings.lock_after_minutes) * 60);
        let is_due = self.settings.app_lock && !limit.is_zero() && unused >= limit;
        if is_due && !self.lock.locked {
            return self.lock_now();
        }
        Task::none()
    }
}

/// Comparing a password is slow on purpose and would stop the window.
fn in_background<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, GemaError> + Send + 'static,
    done: impl Fn(Result<T, String>) -> LockMessage + Send + 'static,
) -> Task<Message> {
    Task::perform(tokio::task::spawn_blocking(work), move |result| {
        Message::Lock(done(match result {
            Ok(result) => result.map_err(|err| err.to_string()),
            Err(_) => Err("The password could not be checked".to_string()),
        }))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests::test_app;
    use iced::{keyboard, window};

    fn send(app: &mut GemaApp, message: LockMessage) {
        let _ = app.update(Message::Lock(message));
    }

    fn locked_app() -> GemaApp {
        let mut app = test_app();
        send(&mut app, LockMessage::TurnedOn(Ok(())));
        send(&mut app, LockMessage::Now);
        assert!(app.lock.locked);
        app
    }

    #[test]
    fn it_locks_after_the_chosen_time_only_when_it_is_on() {
        let mut app = test_app();
        let _ = app.lock_when_unused(Duration::from_secs(1_000_000));
        assert!(!app.lock.locked);

        send(&mut app, LockMessage::TurnedOn(Ok(())));
        send(&mut app, LockMessage::Minutes(5));
        let _ = app.lock_when_unused(Duration::from_secs(299));
        assert!(!app.lock.locked);
        send(&mut app, LockMessage::Minutes(0));
        let _ = app.lock_when_unused(Duration::from_secs(1_000_000));
        assert!(!app.lock.locked, "never");
        send(&mut app, LockMessage::Minutes(5));
        let _ = app.lock_when_unused(Duration::from_secs(300));
        assert!(app.lock.locked);
    }

    #[test]
    fn only_the_right_password_opens_it() {
        let mut app = locked_app();
        app.store.set_app_lock("correct horse").expect("set");
        let check = |app: &GemaApp, password| app.store.check_app_lock(password);
        let wrong = check(&app, "correct hors").expect("check");
        send(&mut app, LockMessage::Checked(Ok(wrong)));
        assert!(app.lock.locked && app.lock.error.is_some());
        send(&mut app, LockMessage::Checked(Err("no keychain".into())));
        assert!(app.lock.locked);
        let right = check(&app, "correct horse").expect("check");
        send(&mut app, LockMessage::Checked(Ok(right)));
        assert!(!app.lock.locked && app.settings.app_lock);
    }

    #[test]
    fn gema_starts_locked_and_opens_when_the_entry_is_gone() {
        let app = locked_app();
        let (mut app, _) = GemaApp::new_with_store(Arc::clone(&app.store));
        assert!(app.lock.locked);
        send(&mut app, LockMessage::Checked(Ok(LockCheck::NoPassword)));
        assert!(!app.lock.locked && !app.settings.app_lock);
    }

    #[test]
    fn settings_that_cannot_be_read_do_not_open_it() {
        let store = test_app().store;
        let broken = || Err(GemaError::Storage("damaged".into()));
        assert!(!settings_at_start(broken(), &store).app_lock, "never set");
        store.set_app_lock("correct horse").expect("set");
        assert!(settings_at_start(broken(), &store).app_lock);
        let secrets = Arc::new(gema_storage::UnavailableSecretStore);
        let store = VaultStore::open_in_memory(secrets).expect("store");
        assert!(settings_at_start(broken(), &store).app_lock);
    }

    #[test]
    fn a_locked_editor_does_not_drop_its_changes() {
        let mut app = locked_app();
        let window = window::Id::unique();
        let mut editor = crate::state::tests::editor_doc(window);
        editor.dirty = true;
        app.sftp_editors.push(editor);
        let _ = app.update(Message::CloseWindowFor(window));
        assert_eq!(app.sftp_editors.len(), 1);
        assert!(app.sftp_editors[0].confirms_close && app.lock.error.is_some());
    }

    #[test]
    fn keys_and_files_do_not_get_behind_the_lock() {
        let mut app = locked_app();
        let window = window::Id::unique();
        app.main_window_id = Some(window);
        let palette = keyboard::Key::Character("k".into());
        let keys = Message::WindowKeyPressed(window, palette, keyboard::Modifiers::COMMAND);
        let _ = app.update(keys.clone());
        assert!(!app.command_palette.open);
        let shortcut = crate::input::WindowShortcut::NewLocalTerminal;
        let _ = app.update(Message::WindowShortcut(window, shortcut));
        assert!(app.sessions.is_empty());
        assert_eq!(app.title_for_window(window), "Gema Terminal");

        send(&mut app, LockMessage::Checked(Ok(LockCheck::Right)));
        let _ = app.update(keys);
        assert!(app.command_palette.open);
    }

    #[test]
    fn many_wrong_passwords_have_to_wait() {
        let mut lock = AppLock::default();
        let now = Instant::now();
        for _ in 1..FREE_TRIES {
            lock.count_failure(now);
            assert!(!lock.has_to_wait(now));
        }
        lock.count_failure(now);
        assert!(lock.has_to_wait(now + Duration::from_secs(4)));
        assert!(!lock.has_to_wait(now + Duration::from_secs(5)));
        for _ in 0..40 {
            lock.count_failure(now);
        }
        assert!(!lock.has_to_wait(now + Duration::from_secs(60)));
    }

    #[test]
    fn a_new_password_has_to_be_long_enough_and_repeated() {
        let mut app = test_app();
        for (password, repeat) in [("short", "short"), ("long enough", "long enougj")] {
            send(&mut app, LockMessage::Password(password.into()));
            send(&mut app, LockMessage::Repeat(repeat.into()));
            send(&mut app, LockMessage::TurnOn);
            assert!(!app.lock.busy && app.lock.error.is_some(), "{password}");
        }
        // Without a password there is nothing to lock with.
        send(&mut app, LockMessage::Now);
        assert!(!app.lock.locked);
        assert_eq!(app.active_settings_section, SettingsSection::Keychain);
    }
}
