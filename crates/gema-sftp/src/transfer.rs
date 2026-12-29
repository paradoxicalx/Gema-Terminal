//! Chunked SFTP transfer runner with throttled progress updates, cancellation,
//! and strict local path-policy enforcement.

use std::fmt::Display;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use russh_sftp::client::SftpSession;
use russh_sftp::protocol::FileType;
use tokio::fs::{self, File};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::local_fs::{download_target, EntryKind};
use crate::policy::{assert_local_read_allowed, assert_local_write_allowed, PathPolicyContext};

const CHUNK_SIZE: usize = 64 * 1024;
const PROGRESS_EMIT_INTERVAL_MS: u128 = 100;
/// A server can invent as many folders as it likes, so stop somewhere.
const MAX_FOLDER_ENTRIES: usize = 200_000;

/// Direction of a queued or active SFTP file transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferDirection {
    Upload,
    Download,
}

/// Lifecycle state of an SFTP transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferState {
    Queued,
    Transferring,
    Completed,
    Failed,
    Cancelled,
}

/// Live progress snapshot emitted by [`run_transfer`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferProgress {
    pub id: String,
    pub filename: String,
    pub direction: TransferDirection,
    pub bytes_transferred: u64,
    pub total_bytes: u64,
    pub speed_bytes_per_sec: u64,
    pub state: TransferState,
    /// Links and special files in a folder that were not copied.
    pub skipped: usize,
    pub error: Option<String>,
}

/// Uploads or downloads a file, or a folder with everything in it, with chunked
/// streaming, cancellation, safety-policy validation, and removal of a file that
/// was only partly downloaded.
///
/// Links inside a folder are left out, because they can lead anywhere and even in
/// circles. A folder with an entry that the policy blocks is refused as a whole.
#[allow(clippy::too_many_arguments)]
pub async fn run_transfer(
    sftp: Arc<SftpSession>,
    transfer_id: String,
    direction: TransferDirection,
    local_path: PathBuf,
    remote_path: String,
    policy_ctx: PathPolicyContext,
    cancel: Arc<AtomicBool>,
    on_progress: impl Fn(TransferProgress) + Send + Sync,
) -> TransferProgress {
    let filename = match direction {
        TransferDirection::Upload => local_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "upload".to_string()),
        TransferDirection::Download => remote_path
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("download")
            .to_string(),
    };
    let mut run = Run {
        sftp: &sftp,
        policy: &policy_ctx,
        cancel: &cancel,
        started: Instant::now(),
        last_emit: Instant::now(),
        on_progress: &on_progress,
        progress: TransferProgress {
            id: transfer_id,
            filename,
            direction,
            bytes_transferred: 0,
            total_bytes: 0,
            speed_bytes_per_sec: 0,
            state: TransferState::Transferring,
            skipped: 0,
            error: None,
        },
    };

    let result = run.transfer(&local_path, &remote_path).await;
    let mut progress = run.progress;
    match result {
        Ok(()) => {
            progress.state = TransferState::Completed;
            if progress.total_bytes == 0 {
                progress.total_bytes = progress.bytes_transferred;
            }
            progress.speed_bytes_per_sec = compute_speed(progress.bytes_transferred, run.started);
        }
        Err(TransferAbort::Cancelled) => progress.state = TransferState::Cancelled,
        Err(TransferAbort::Error(msg)) => {
            progress.state = TransferState::Failed;
            progress.error = Some(msg);
        }
    }

    on_progress(progress.clone());
    progress
}

enum TransferAbort {
    Cancelled,
    Error(String),
}

fn failed(what: &str, name: impl Display, err: impl Display) -> TransferAbort {
    TransferAbort::Error(format!("{what} '{name}': {err}"))
}

/// The same file or folder on both computers.
struct Pair {
    local: PathBuf,
    remote: String,
}

/// What a transfer has to make and copy. Folders come before what is in them.
#[derive(Default)]
struct Plan {
    dirs: Vec<Pair>,
    files: Vec<Pair>,
}

struct Run<'a, F> {
    sftp: &'a SftpSession,
    policy: &'a PathPolicyContext,
    cancel: &'a AtomicBool,
    started: Instant,
    last_emit: Instant,
    on_progress: &'a F,
    progress: TransferProgress,
}

impl<F: Fn(TransferProgress) + Send + Sync> Run<'_, F> {
    async fn transfer(&mut self, local: &Path, remote: &str) -> Result<(), TransferAbort> {
        let upload = self.progress.direction == TransferDirection::Upload;
        let root = Pair {
            local: self.allowed(local)?,
            remote: remote.to_string(),
        };
        let folder = root.local.clone();
        // It may have waited for its turn, so do not touch the target any more.
        self.check_cancelled()?;

        let (is_dir, size) = if upload {
            let meta = fs::metadata(&root.local).await.ok();
            meta.map_or((false, 0), |m| (m.is_dir(), m.len()))
        } else {
            let meta = self.sftp.metadata(remote).await.ok();
            meta.map_or((false, 0), |m| (m.is_dir(), m.size.unwrap_or(0)))
        };
        if !is_dir {
            self.progress.total_bytes = size;
        }
        self.emit();

        let plan = if is_dir {
            self.scan(root).await?
        } else {
            Plan {
                files: vec![root],
                ..Plan::default()
            }
        };
        // Checked again, because the folders may have changed since the scan.
        for dir in &plan.dirs {
            self.check_cancelled()?;
            if upload {
                self.make_remote_dir(&dir.remote).await?;
            } else {
                let local = self.allowed_inside(&folder, &dir.local)?;
                fs::create_dir_all(&local)
                    .await
                    .map_err(|e| failed("Failed to create folder", local.display(), e))?;
            }
        }
        for file in &plan.files {
            self.check_cancelled()?;
            let local = self.allowed_inside(&folder, &file.local)?;
            if upload {
                self.upload(&local, &file.remote).await?;
            } else {
                self.download(&local, &file.remote).await?;
            }
        }
        Ok(())
    }

    fn allowed(&self, local: &Path) -> Result<PathBuf, TransferAbort> {
        match self.progress.direction {
            TransferDirection::Upload => assert_local_read_allowed(local, self.policy),
            TransferDirection::Download => assert_local_write_allowed(local, self.policy),
        }
        .map_err(|e| failed("Cannot transfer", local.display(), e))
    }

    /// Also refuses a local link that leads out of the transferred folder.
    fn allowed_inside(&self, folder: &Path, local: &Path) -> Result<PathBuf, TransferAbort> {
        let resolved = self.allowed(local)?;
        let dangling = resolved.is_symlink();
        if dangling || !resolved.starts_with(self.allowed(folder)?) {
            return Err(failed(
                "Cannot transfer",
                local.display(),
                "a link leads out of the folder",
            ));
        }
        Ok(resolved)
    }

    fn check_cancelled(&self) -> Result<(), TransferAbort> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(TransferAbort::Cancelled);
        }
        Ok(())
    }

    fn emit(&self) {
        (self.on_progress)(self.progress.clone());
    }

    /// Finds everything in a folder and checks all of it before anything is copied.
    async fn scan(&mut self, root: Pair) -> Result<Plan, TransferAbort> {
        let mut plan = Plan::default();
        let mut found = 0;
        let folder = root.local.clone();
        let mut pending = vec![root];
        while let Some(dir) = pending.pop() {
            self.check_cancelled()?;
            let entries = match self.progress.direction {
                TransferDirection::Upload => read_local_dir(&dir).await?,
                TransferDirection::Download => self.read_remote_dir(&dir).await?,
            };
            found += entries.len();
            if found > MAX_FOLDER_ENTRIES {
                return Err(TransferAbort::Error(format!(
                    "The folder has more than {MAX_FOLDER_ENTRIES} entries"
                )));
            }
            for (pair, kind, size) in entries {
                match kind {
                    EntryKind::Dir => {
                        self.allowed_inside(&folder, &pair.local)?;
                        pending.push(pair);
                    }
                    EntryKind::File => {
                        self.allowed_inside(&folder, &pair.local)?;
                        self.progress.total_bytes = self.progress.total_bytes.saturating_add(size);
                        plan.files.push(pair);
                    }
                    EntryKind::Symlink | EntryKind::Other => self.progress.skipped += 1,
                }
            }
            plan.dirs.push(dir);
        }
        Ok(plan)
    }

    async fn read_remote_dir(
        &self,
        dir: &Pair,
    ) -> Result<Vec<(Pair, EntryKind, u64)>, TransferAbort> {
        let entries = self
            .sftp
            .read_dir(dir.remote.as_str())
            .await
            .map_err(|e| failed("Failed to list", &dir.remote, e))?;
        let mut found = Vec::new();
        for entry in entries {
            let name = entry.file_name().to_string();
            let local = download_target(&dir.local, &name)
                .map_err(|e| failed("Cannot download", &name, e))?;
            let meta = entry.metadata();
            let kind = match meta.file_type() {
                FileType::Dir => EntryKind::Dir,
                FileType::File => EntryKind::File,
                FileType::Symlink => EntryKind::Symlink,
                FileType::Other => EntryKind::Other,
            };
            let remote = join_remote(&dir.remote, &name);
            found.push((Pair { local, remote }, kind, meta.size.unwrap_or(0)));
        }
        Ok(found)
    }

    async fn make_remote_dir(&self, path: &str) -> Result<(), TransferAbort> {
        let Err(err) = self.sftp.create_dir(path).await else {
            return Ok(());
        };
        // Servers do not say why they refused, and a folder that exists is fine.
        match self.sftp.metadata(path).await {
            Ok(meta) if meta.is_dir() => Ok(()),
            _ => Err(failed("Failed to create folder", path, err)),
        }
    }

    async fn upload(&mut self, local: &Path, remote: &str) -> Result<(), TransferAbort> {
        let mut reader = File::open(local)
            .await
            .map_err(|e| failed("Failed to open local file", local.display(), e))?;
        let mut writer = self
            .sftp
            .create(remote)
            .await
            .map_err(|e| failed("Failed to open remote file", remote, e))?;
        let result = self.copy(&mut reader, &mut writer).await;
        let _ = writer.close().await;
        result
    }

    async fn download(&mut self, local: &Path, remote: &str) -> Result<(), TransferAbort> {
        let mut reader = self
            .sftp
            .open(remote)
            .await
            .map_err(|e| failed("Failed to open remote file", remote, e))?;
        let mut writer = File::create(local)
            .await
            .map_err(|e| failed("Failed to create local file", local.display(), e))?;
        let mut result = self.copy(&mut reader, &mut writer).await;
        if result.is_ok() {
            result = writer
                .flush()
                .await
                .map_err(|e| failed("Failed to write", local.display(), e));
        }
        let _ = reader.close().await;
        if result.is_err() {
            drop(writer);
            let _ = fs::remove_file(local).await;
        }
        result
    }

    async fn copy<R, W>(&mut self, reader: &mut R, writer: &mut W) -> Result<(), TransferAbort>
    where
        R: tokio::io::AsyncRead + Unpin,
        W: tokio::io::AsyncWrite + Unpin,
    {
        let mut buf = vec![0u8; CHUNK_SIZE];
        loop {
            self.check_cancelled()?;
            let n = reader
                .read(&mut buf)
                .await
                .map_err(|e| TransferAbort::Error(format!("Read error: {e}")))?;
            if n == 0 {
                return Ok(());
            }
            self.check_cancelled()?;
            writer
                .write_all(&buf[..n])
                .await
                .map_err(|e| TransferAbort::Error(format!("Write error: {e}")))?;

            self.progress.bytes_transferred += n as u64;
            if self.last_emit.elapsed().as_millis() >= PROGRESS_EMIT_INTERVAL_MS {
                self.last_emit = Instant::now();
                self.progress.speed_bytes_per_sec =
                    compute_speed(self.progress.bytes_transferred, self.started);
                self.emit();
            }
        }
    }
}

async fn read_local_dir(dir: &Pair) -> Result<Vec<(Pair, EntryKind, u64)>, TransferAbort> {
    let cannot_list = |e| failed("Failed to list", dir.local.display(), e);
    let mut entries = fs::read_dir(&dir.local).await.map_err(cannot_list)?;
    let mut found = Vec::new();
    while let Some(entry) = entries.next_entry().await.map_err(cannot_list)? {
        // Does not follow links.
        let meta = entry.metadata().await.map_err(cannot_list)?;
        let kind = if meta.is_dir() {
            EntryKind::Dir
        } else if meta.is_file() {
            EntryKind::File
        } else if meta.is_symlink() {
            EntryKind::Symlink
        } else {
            EntryKind::Other
        };
        let pair = Pair {
            local: entry.path(),
            remote: join_remote(&dir.remote, &entry.file_name().to_string_lossy()),
        };
        found.push((pair, kind, meta.len()));
    }
    Ok(found)
}

fn join_remote(dir: &str, name: &str) -> String {
    format!("{}/{name}", dir.trim_end_matches('/'))
}

fn compute_speed(bytes: u64, started: Instant) -> u64 {
    let secs = started.elapsed().as_secs_f64().max(0.05);
    (bytes as f64 / secs).round() as u64
}
