//! Non-blocking session transcript logger enforcing `0700` dirs and `0600` files.

#[cfg(any(unix, test))]
use std::fs;
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};

use chrono::Utc;
use gema_core::domain::{SessionLog, SessionLogInput, SessionLogType};
use gema_core::GemaError;
use gema_storage::VaultStore;
use uuid::Uuid;

use crate::paths::ensure_private_dir;

#[derive(Debug)]
enum LogCommand {
    Chunk(Vec<u8>),
    Close,
}

/// Metadata required to begin recording a terminal session transcript.
#[derive(Debug, Clone)]
pub struct SessionLogStartMeta {
    pub session_id: String,
    pub host_id: Option<String>,
    pub host_label: String,
    pub session_type: SessionLogType,
    pub target: String,
    pub max_log_size_mb: u32,
}

/// Non-blocking handle for appending raw PTY/SSH output chunks into a `0600` transcript file.
#[derive(Debug)]
pub struct SessionLoggerHandle {
    log_id: String,
    file_path: PathBuf,
    bytes_written: Arc<AtomicU64>,
    tx: Option<mpsc::Sender<LogCommand>>,
    worker: Option<JoinHandle<()>>,
    finished: bool,
}

impl SessionLoggerHandle {
    /// Creates a `0600` log file inside `logs_dir` (`0700`), registers the row in SQLite, and
    /// spawns a background writer thread so terminal rendering never blocks on disk I/O.
    pub fn start(
        store: &VaultStore,
        logs_dir: &Path,
        meta: SessionLogStartMeta,
    ) -> Result<Self, GemaError> {
        ensure_private_dir(logs_dir)?;

        let file_name = build_log_file_name(&meta.session_id);
        let file_path = logs_dir.join(file_name);
        let file = create_private_log_file(&file_path)?;

        let log_id = Uuid::new_v4().to_string();
        let started_at = Utc::now().to_rfc3339();
        let created = store.create_session_log(SessionLogInput {
            id: Some(log_id.clone()),
            session_id: meta.session_id,
            session_type: meta.session_type,
            host_id: meta.host_id,
            host_label: meta.host_label,
            target_address: meta.target,
            started_at: Some(started_at),
            ended_at: None,
            byte_count: 0,
            file_path: file_path.to_string_lossy().to_string(),
            saved: false,
            user_email: None,
        })?;

        let max_bytes = u64::from(meta.max_log_size_mb.max(1)).saturating_mul(1024 * 1024);
        let bytes_written = Arc::new(AtomicU64::new(0));
        let bytes_counter = Arc::clone(&bytes_written);
        let (tx, rx) = mpsc::channel();

        let worker = thread::Builder::new()
            .name("gema-session-logger".to_string())
            .spawn(move || run_writer_loop(file, rx, max_bytes, bytes_counter))
            .map_err(|err| {
                GemaError::Storage(format!("failed to spawn session logger thread: {err}"))
            })?;

        Ok(Self {
            log_id: created.id,
            file_path,
            bytes_written,
            tx: Some(tx),
            worker: Some(worker),
            finished: false,
        })
    }

    #[cfg(test)]
    fn start_with_max_bytes_for_test(
        store: &VaultStore,
        logs_dir: &Path,
        meta: SessionLogStartMeta,
        max_bytes: u64,
    ) -> Result<Self, GemaError> {
        ensure_private_dir(logs_dir)?;
        let file_name = build_log_file_name(&meta.session_id);
        let file_path = logs_dir.join(file_name);
        let file = create_private_log_file(&file_path)?;
        let log_id = Uuid::new_v4().to_string();
        let created = store.create_session_log(SessionLogInput {
            id: Some(log_id),
            session_id: meta.session_id,
            session_type: meta.session_type,
            host_id: meta.host_id,
            host_label: meta.host_label,
            target_address: meta.target,
            started_at: Some(Utc::now().to_rfc3339()),
            ended_at: None,
            byte_count: 0,
            file_path: file_path.to_string_lossy().to_string(),
            saved: false,
            user_email: None,
        })?;
        let bytes_written = Arc::new(AtomicU64::new(0));
        let bytes_counter = Arc::clone(&bytes_written);
        let (tx, rx) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("gema-session-logger-test".to_string())
            .spawn(move || run_writer_loop(file, rx, max_bytes, bytes_counter))
            .map_err(|err| GemaError::Storage(format!("failed to spawn test logger: {err}")))?;

        Ok(Self {
            log_id: created.id,
            file_path,
            bytes_written,
            tx: Some(tx),
            worker: Some(worker),
            finished: false,
        })
    }

    pub fn log_id(&self) -> &str {
        &self.log_id
    }

    #[allow(dead_code)]
    pub fn file_path(&self) -> &Path {
        &self.file_path
    }

    pub fn bytes_written(&self) -> u64 {
        self.bytes_written.load(Ordering::Relaxed)
    }

    /// Enqueues `bytes` to be written asynchronously. Never blocks the UI/session loop.
    pub fn append(&self, bytes: &[u8]) {
        if bytes.is_empty() || self.finished {
            return;
        }
        if let Some(tx) = &self.tx {
            let _ = tx.send(LogCommand::Chunk(bytes.to_vec()));
        }
    }

    /// Flushes remaining chunks, joins the writer thread, and updates SQLite `ended_at` + `byte_count`.
    pub fn finish(&mut self, store: &VaultStore) -> Result<Option<SessionLog>, GemaError> {
        if !self.finished {
            self.shutdown_worker();
        }
        let total = self.bytes_written();
        let ended_at = Utc::now().to_rfc3339();
        store.update_session_log(&self.log_id, Some(ended_at), total)
    }

    fn shutdown_worker(&mut self) {
        self.finished = true;
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(LogCommand::Close);
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for SessionLoggerHandle {
    fn drop(&mut self) {
        self.shutdown_worker();
    }
}

fn build_log_file_name(session_id: &str) -> String {
    let sanitized: String = session_id
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let prefix = if sanitized.is_empty() {
        "session".to_string()
    } else {
        sanitized
    };
    let stamp = Utc::now().format("%Y%m%d-%H%M%S-%3f");
    format!("{prefix}-{stamp}.log")
}

fn create_private_log_file(path: &Path) -> Result<File, GemaError> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);

    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let file = options.open(path).map_err(|err| {
        GemaError::Storage(format!(
            "failed to create session log {}: {err}",
            path.display()
        ))
    })?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(|err| {
            GemaError::Storage(format!(
                "failed to restrict permissions on {}: {err}",
                path.display()
            ))
        })?;
    }

    Ok(file)
}

fn run_writer_loop(
    file: File,
    rx: mpsc::Receiver<LogCommand>,
    max_bytes: u64,
    bytes_counter: Arc<AtomicU64>,
) {
    let mut writer = BufWriter::new(file);
    let mut written: u64 = 0;

    while let Ok(cmd) = rx.recv() {
        match cmd {
            LogCommand::Chunk(chunk) => {
                if written >= max_bytes {
                    continue;
                }
                let remaining = usize::try_from(max_bytes - written).unwrap_or(usize::MAX);
                let slice = &chunk[..chunk.len().min(remaining)];
                if !slice.is_empty() && writer.write_all(slice).is_ok() {
                    written = written.saturating_add(slice.len() as u64);
                    bytes_counter.store(written, Ordering::Relaxed);
                }
            }
            LogCommand::Close => {
                let _ = writer.flush();
                break;
            }
        }
    }

    let _ = writer.flush();
}

#[cfg(test)]
mod tests {
    use super::*;
    use gema_storage::InMemorySecretStore;

    fn memory_store() -> VaultStore {
        VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("vault")
    }

    #[test]
    fn session_logger_creates_0700_dir_and_0600_log_file_and_records_bytes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let logs_dir = dir.path().join("logs").join("sessions");
        let store = memory_store();

        let mut logger = SessionLoggerHandle::start(
            &store,
            &logs_dir,
            SessionLogStartMeta {
                session_id: "sess/test:1".to_string(),
                host_id: None,
                host_label: "Local Shell".to_string(),
                session_type: SessionLogType::Local,
                target: "local:/bin/bash".to_string(),
                max_log_size_mb: 10,
            },
        )
        .expect("start logger");

        logger.append(b"\x1b[32mhello\x1b[0m ");
        logger.append(b"world\r\n");

        let finalized = logger
            .finish(&store)
            .expect("finish logger")
            .expect("log row present");

        assert!(finalized.ended_at.is_some());
        assert_eq!(finalized.byte_count, 22);
        assert_eq!(logger.bytes_written(), 22);
        assert_eq!(
            fs::read_to_string(logger.file_path()).expect("read log"),
            "\x1b[32mhello\x1b[0m world\r\n"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = fs::metadata(&logs_dir)
                .expect("dir meta")
                .permissions()
                .mode()
                & 0o777;
            let file_mode = fs::metadata(logger.file_path())
                .expect("file meta")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(dir_mode, 0o700);
            assert_eq!(file_mode, 0o600);
        }
    }

    #[test]
    fn session_logger_caps_file_at_max_log_size_mb() {
        let dir = tempfile::tempdir().expect("tempdir");
        let logs_dir = dir.path().join("logs");
        let store = memory_store();

        let mut logger = SessionLoggerHandle::start_with_max_bytes_for_test(
            &store,
            &logs_dir,
            SessionLogStartMeta {
                session_id: "sess-cap".to_string(),
                host_id: None,
                host_label: "Cap Test".to_string(),
                session_type: SessionLogType::Ssh,
                target: "root@cap.example".to_string(),
                max_log_size_mb: 1,
            },
            12,
        )
        .expect("start capped logger");

        logger.append(b"0123456789");
        logger.append(b"ABCDEF");
        logger.append(b"ZZZZZZ");

        let finalized = logger.finish(&store).expect("finish").expect("row");
        assert_eq!(finalized.byte_count, 12);
        assert_eq!(
            fs::read_to_string(logger.file_path()).expect("read capped"),
            "0123456789AB"
        );
    }
}
