//! Keeps the last states of the vault in a private folder.
//!
//! A backup is a normal export without passwords and keys, which stay in the keychain,
//! and without settings, because these contain the command history.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Local, NaiveDateTime, Utc};
use gema_core::GemaError;
use gema_storage::{export_lintas_json, import_lintas_json, VaultStore};
use iced::{Subscription, Task};
use serde_json::Value;

use crate::paths::{ensure_private_dir, resolve_data_dir, write_private_file};
use crate::state::{describe_report, GemaApp, Message, ToastTone};

pub const KEEP: usize = 10;
const PREFIX: &str = "gema-";
const SUFFIX: &str = ".gema.json";
const STAMP: &str = "%Y%m%d-%H%M%S%3f";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupFile {
    pub path: PathBuf,
    pub made_at: DateTime<Utc>,
    pub bytes: u64,
}

impl BackupFile {
    pub fn label(&self) -> String {
        let here = self.made_at.with_timezone(&Local);
        here.format("%Y-%m-%d %H:%M").to_string()
    }
}

#[derive(Debug, Clone)]
pub enum BackupMessage {
    /// Makes a backup if the last one is old.
    Check,
    Now,
    Done {
        result: Result<bool, String>,
        files: Vec<BackupFile>,
        asked: bool,
    },
    Enabled(bool),
    AskRestore(Option<PathBuf>),
    Restore(PathBuf),
    Restored {
        result: Result<String, String>,
        files: Vec<BackupFile>,
    },
}

pub struct VaultBackups {
    pub dir: PathBuf,
    pub files: Vec<BackupFile>,
    pub busy: bool,
    /// The backup whose "Restore" was pressed once.
    pub asks_restore: Option<PathBuf>,
}

impl Default for VaultBackups {
    fn default() -> Self {
        Self {
            dir: resolve_data_dir().join("backups"),
            files: Vec::new(),
            busy: false,
            asks_restore: None,
        }
    }
}

/// The backups in `dir`, newest first. Other files are left out, so they are never
/// removed either.
fn list(dir: &Path) -> Vec<BackupFile> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<BackupFile> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let stamp = name.to_str()?.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
            let made_at = NaiveDateTime::parse_from_str(stamp, STAMP).ok()?.and_utc();
            let meta = entry.metadata().ok().filter(fs::Metadata::is_file)?;
            Some(BackupFile {
                path: entry.path(),
                made_at,
                bytes: meta.len(),
            })
        })
        .collect();
    files.sort_by_key(|file| std::cmp::Reverse(file.made_at));
    files
}

fn is_due(files: &[BackupFile], now: DateTime<Utc>) -> bool {
    files.first().is_none_or(|newest| {
        let age = now - newest.made_at;
        // A time in the future comes from a clock that was wrong.
        age < chrono::Duration::zero() || age >= chrono::Duration::days(1)
    })
}

/// Saves the vault unless it is empty or the same as in the newest backup. Otherwise
/// backups without a difference would push out the older ones.
fn make(store: &VaultStore, dir: &Path, now: DateTime<Utc>) -> Result<bool, GemaError> {
    let broken = |err: serde_json::Error| GemaError::Storage(format!("backup failed: {err}"));
    let mut doc: Value = serde_json::from_str(&export_lintas_json(store, None)?).map_err(broken)?;
    let data = doc["data"]
        .as_object_mut()
        .ok_or_else(|| GemaError::Storage("backup failed: no data".to_string()))?;
    data.remove("settings");
    let is_empty = |list: &Value| list.as_array().is_some_and(Vec::is_empty);
    if data.values().all(is_empty) {
        return Ok(false);
    }
    let files = list(dir);
    let newest = files
        .first()
        .and_then(|file| fs::read_to_string(&file.path).ok())
        .and_then(|text| serde_json::from_str::<Value>(&text).ok());
    if newest.is_some_and(|newest| newest["data"] == doc["data"]) {
        return Ok(false);
    }

    ensure_private_dir(dir)?;
    let path = dir.join(format!("{PREFIX}{}{SUFFIX}", now.format(STAMP)));
    // Under another name first, so that a half written file never counts as a backup.
    let unfinished = dir.join("unfinished.tmp");
    let text = serde_json::to_string_pretty(&doc).map_err(broken)?;
    write_private_file(&unfinished, &text)?;
    fs::rename(&unfinished, &path)
        .map_err(|err| GemaError::Storage(format!("failed to save {}: {err}", path.display())))?;
    // The new one stays even if a wrong clock dated the others in the future.
    let others = list(dir).into_iter().filter(|file| file.path != path);
    for old in others.skip(KEEP - 1) {
        let _ = fs::remove_file(old.path);
    }
    Ok(true)
}

/// Puts the content of a backup back. What the vault holds now is saved before, so
/// this can be undone.
fn restore(store: &VaultStore, dir: &Path, file: &Path) -> Result<String, GemaError> {
    // Read first: saving may remove the oldest backup, which can be this one.
    let text = fs::read_to_string(file)
        .map_err(|err| GemaError::Storage(format!("failed to read {}: {err}", file.display())))?;
    make(store, dir, Utc::now())?;
    import_lintas_json(store, &text, None).map(|report| describe_report(&report))
}

pub fn subscription(app: &GemaApp) -> Subscription<Message> {
    if !app.settings.auto_backup {
        return Subscription::none();
    }
    iced::time::every(Duration::from_secs(60 * 60)).map(|_| Message::Backup(BackupMessage::Check))
}

impl GemaApp {
    pub(crate) fn handle_backup(&mut self, message: BackupMessage) -> Task<Message> {
        match message {
            BackupMessage::Check => return self.start_backup(false),
            BackupMessage::Now => return self.start_backup(true),
            BackupMessage::Done {
                result,
                files,
                asked,
            } => {
                self.backups.busy = false;
                self.backups.files = files;
                match result {
                    Ok(true) if asked => self.set_toast(ToastTone::Success, "Backup saved"),
                    Ok(false) if asked => {
                        self.set_toast(ToastTone::Info, "Nothing changed since the last backup");
                    }
                    Ok(_) => {}
                    Err(err) => self.set_toast(ToastTone::Danger, err),
                }
            }
            BackupMessage::Enabled(enabled) => {
                self.apply_settings_update(|s| s.auto_backup = enabled);
                return self.start_backup(false);
            }
            BackupMessage::AskRestore(file) => self.backups.asks_restore = file,
            BackupMessage::Restore(file) => {
                // Only a listed file, and only after the question.
                if self.backups.busy || self.backups.asks_restore.as_ref() != Some(&file) {
                    return Task::none();
                }
                self.backups.asks_restore = None;
                self.backups.busy = true;
                let (store, dir) = (Arc::clone(&self.store), self.backups.dir.clone());
                let work = move || {
                    let result = restore(&store, &dir, &file).map_err(|err| err.to_string());
                    (result, list(&dir))
                };
                return Task::perform(tokio::task::spawn_blocking(work), |done| {
                    let (result, files) =
                        done.unwrap_or_else(|err| (Err(err.to_string()), Vec::new()));
                    Message::Backup(BackupMessage::Restored { result, files })
                });
            }
            BackupMessage::Restored { result, files } => {
                self.backups.busy = false;
                self.backups.files = files;
                self.refresh_vault();
                match result {
                    Ok(report) => {
                        self.set_toast(ToastTone::Success, format!("Restored: {report}"));
                    }
                    Err(err) => self.set_toast(ToastTone::Danger, err),
                }
            }
        }
        Task::none()
    }

    fn start_backup(&mut self, asked: bool) -> Task<Message> {
        if self.backups.busy {
            return Task::none();
        }
        self.backups.busy = true;
        let (store, dir) = (Arc::clone(&self.store), self.backups.dir.clone());
        let automatic = self.settings.auto_backup;
        let work = move || {
            let now = Utc::now();
            let result = if asked || (automatic && is_due(&list(&dir), now)) {
                make(&store, &dir, now).map_err(|err| err.to_string())
            } else {
                Ok(false)
            };
            (result, list(&dir))
        };
        Task::perform(tokio::task::spawn_blocking(work), move |done| {
            let (result, files) = done.unwrap_or_else(|err| (Err(err.to_string()), Vec::new()));
            Message::Backup(BackupMessage::Done {
                result,
                files,
                asked,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests::test_app;
    use gema_core::domain::{HostInput, SecretUpdate};

    fn add_host(app: &GemaApp, label: &str) -> String {
        let host = app.store.save_host(HostInput {
            label: label.into(),
            address: format!("{label}.example.test"),
            password: SecretUpdate::Set("hunter2-secret".to_string().into()),
            ..HostInput::default()
        });
        host.expect("host").id
    }

    fn at(hour: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_700_000_000, 0).unwrap() + chrono::Duration::hours(hour)
    }

    #[test]
    fn a_backup_is_private_and_holds_no_secrets_or_history() {
        let app = test_app();
        add_host(&app, "web");
        let mut settings = app.store.get_settings().unwrap();
        settings.command_history = vec!["mysql -psecret".into()];
        app.store.save_settings(&settings).unwrap();
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("backups");

        assert!(make(&app.store, &dir, at(0)).unwrap());
        let files = list(&dir);
        assert_eq!((files.len(), files[0].made_at), (1, at(0)));
        gema_fs::assert_private(&dir);
        gema_fs::assert_private(&files[0].path);
        let text = fs::read_to_string(&files[0].path).unwrap();
        assert!(text.contains("web.example.test"));
        assert!(!text.contains("secret"), "{text}");
    }

    #[test]
    fn only_changes_make_a_new_backup_and_the_oldest_go() {
        let app = test_app();
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        assert!(!make(&app.store, dir, at(0)).unwrap(), "empty vault");
        fs::write(dir.join("gema-notes.gema.json"), "mine").unwrap();
        for day in 0..12 {
            add_host(&app, &format!("h{day}"));
            assert!(make(&app.store, dir, at(day * 24)).unwrap());
            assert!(!make(&app.store, dir, at(day * 24 + 1)).unwrap());
        }
        let files = list(dir);
        assert_eq!(files.len(), KEEP);
        assert_eq!(files[0].made_at, at(11 * 24));
        assert_eq!(files[KEEP - 1].made_at, at(2 * 24));
        assert!(dir.join("gema-notes.gema.json").exists());

        assert!(is_due(&[], at(0)));
        assert!(!is_due(&files, at(11 * 24 + 23)));
        assert!(is_due(&files, at(12 * 24)));
        assert!(is_due(&files, at(0)), "the clock was wrong");
        add_host(&app, "late");
        make(&app.store, dir, at(0)).unwrap();
        assert!(list(dir).iter().any(|file| file.made_at == at(0)));
    }

    #[test]
    fn a_restore_brings_hosts_back_and_keeps_passwords_and_settings() {
        let mut app = test_app();
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let (kept, lost) = (add_host(&app, "kept"), add_host(&app, "lost"));
        make(&app.store, dir, at(0)).unwrap();
        let first = list(dir).remove(0).path;
        for hour in 1..KEEP as i64 {
            add_host(&app, &format!("h{hour}"));
            make(&app.store, dir, at(hour)).unwrap();
        }
        app.store.delete_host(&lost).unwrap();
        app.apply_settings_update(|s| s.scrollback = 777);

        restore(&app.store, dir, &first).unwrap();
        assert!(app.store.get_host(&lost).unwrap().is_some());
        let password = app.store.get_host_secrets(&kept).unwrap().password;
        assert_eq!(password.unwrap().as_str(), "hunter2-secret");
        assert_eq!(app.store.get_settings().unwrap().scrollback, 777);
        // The state from before is the newest backup now.
        let before = fs::read_to_string(&list(dir)[0].path).unwrap();
        assert!(before.contains("h9.example") && !before.contains("lost.example"));
    }

    #[test]
    fn a_restore_needs_the_question_first() {
        let mut app = test_app();
        let file = PathBuf::from("some.gema.json");
        let _ = app.update(Message::Backup(BackupMessage::Restore(file.clone())));
        assert!(!app.backups.busy);
        let _ = app.update(Message::Backup(BackupMessage::AskRestore(Some(
            file.clone(),
        ))));
        let other = BackupMessage::Restore("other.gema.json".into());
        let _ = app.update(Message::Backup(other));
        assert!(!app.backups.busy);
    }
}
