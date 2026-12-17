//! Chunked SFTP transfer runner with throttled progress updates, cancellation,
//! and strict local path-policy enforcement.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use russh_sftp::client::SftpSession;
use tokio::fs::{self, File};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::policy::{assert_local_read_allowed, assert_local_write_allowed, PathPolicyContext};

const CHUNK_SIZE: usize = 64 * 1024;
const PROGRESS_EMIT_INTERVAL_MS: u128 = 100;

/// Direction of a queued or active SFTP file transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferDirection {
    Upload,
    Download,
}

/// Lifecycle state of an SFTP file transfer.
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
    pub error: Option<String>,
}

/// Runs a single SFTP upload or download with chunked streaming, cancellation,
/// safety-policy validation, and partial-download cleanup on error/cancel.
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

    let safe_local = match direction {
        TransferDirection::Upload => assert_local_read_allowed(&local_path, &policy_ctx),
        TransferDirection::Download => assert_local_write_allowed(&local_path, &policy_ctx),
    };

    let safe_local = match safe_local {
        Ok(p) => p,
        Err(err) => {
            let failed = TransferProgress {
                id: transfer_id,
                filename,
                direction,
                bytes_transferred: 0,
                total_bytes: 0,
                speed_bytes_per_sec: 0,
                state: TransferState::Failed,
                error: Some(err.to_string()),
            };
            on_progress(failed.clone());
            return failed;
        }
    };

    let total_bytes = match direction {
        TransferDirection::Upload => fs::metadata(&safe_local)
            .await
            .map(|m| m.len())
            .unwrap_or(0),
        TransferDirection::Download => sftp
            .metadata(remote_path.as_str())
            .await
            .ok()
            .and_then(|m| m.size)
            .unwrap_or(0),
    };

    let started = Instant::now();
    let mut last_emit = Instant::now();
    let mut progress = TransferProgress {
        id: transfer_id,
        filename,
        direction,
        bytes_transferred: 0,
        total_bytes,
        speed_bytes_per_sec: 0,
        state: TransferState::Transferring,
        error: None,
    };
    on_progress(progress.clone());

    let res = match direction {
        TransferDirection::Upload => {
            execute_upload(
                &sftp,
                &safe_local,
                &remote_path,
                &cancel,
                &mut progress,
                started,
                &mut last_emit,
                &on_progress,
            )
            .await
        }
        TransferDirection::Download => {
            execute_download(
                &sftp,
                &safe_local,
                &remote_path,
                &cancel,
                &mut progress,
                started,
                &mut last_emit,
                &on_progress,
            )
            .await
        }
    };

    match res {
        Ok(()) => {
            progress.state = TransferState::Completed;
            if progress.total_bytes == 0 {
                progress.total_bytes = progress.bytes_transferred;
            }
            progress.speed_bytes_per_sec = compute_speed(progress.bytes_transferred, started);
        }
        Err(TransferAbort::Cancelled) => {
            progress.state = TransferState::Cancelled;
            if direction == TransferDirection::Download {
                let _ = fs::remove_file(&safe_local).await;
            }
        }
        Err(TransferAbort::Error(msg)) => {
            progress.state = TransferState::Failed;
            progress.error = Some(msg);
            if direction == TransferDirection::Download {
                let _ = fs::remove_file(&safe_local).await;
            }
        }
    }

    on_progress(progress.clone());
    progress
}

enum TransferAbort {
    Cancelled,
    Error(String),
}

#[allow(clippy::too_many_arguments)]
async fn execute_upload(
    sftp: &SftpSession,
    local_path: &std::path::Path,
    remote_path: &str,
    cancel: &AtomicBool,
    progress: &mut TransferProgress,
    started: Instant,
    last_emit: &mut Instant,
    on_progress: &(impl Fn(TransferProgress) + Send + Sync),
) -> Result<(), TransferAbort> {
    let mut reader = File::open(local_path)
        .await
        .map_err(|e| TransferAbort::Error(format!("Failed to open local file: {e}")))?;
    let mut writer = sftp
        .create(remote_path)
        .await
        .map_err(|e| TransferAbort::Error(format!("Failed to open remote file: {e}")))?;

    let copy_res = stream_copy(
        &mut reader,
        &mut writer,
        cancel,
        progress,
        started,
        last_emit,
        on_progress,
    )
    .await;
    let _ = writer.close().await;
    copy_res
}

#[allow(clippy::too_many_arguments)]
async fn execute_download(
    sftp: &SftpSession,
    local_path: &std::path::Path,
    remote_path: &str,
    cancel: &AtomicBool,
    progress: &mut TransferProgress,
    started: Instant,
    last_emit: &mut Instant,
    on_progress: &(impl Fn(TransferProgress) + Send + Sync),
) -> Result<(), TransferAbort> {
    let mut reader = sftp
        .open(remote_path)
        .await
        .map_err(|e| TransferAbort::Error(format!("Failed to open remote file: {e}")))?;
    let mut writer = File::create(local_path)
        .await
        .map_err(|e| TransferAbort::Error(format!("Failed to create local file: {e}")))?;

    let copy_res = stream_copy(
        &mut reader,
        &mut writer,
        cancel,
        progress,
        started,
        last_emit,
        on_progress,
    )
    .await;
    let _ = writer.flush().await;
    let _ = reader.close().await;
    copy_res
}

#[allow(clippy::too_many_arguments)]
async fn stream_copy<R, W>(
    reader: &mut R,
    writer: &mut W,
    cancel: &AtomicBool,
    progress: &mut TransferProgress,
    started: Instant,
    last_emit: &mut Instant,
    on_progress: &(impl Fn(TransferProgress) + Send + Sync),
) -> Result<(), TransferAbort>
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
{
    let mut buf = vec![0u8; CHUNK_SIZE];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(TransferAbort::Cancelled);
        }
        let n = reader
            .read(&mut buf)
            .await
            .map_err(|e| TransferAbort::Error(format!("Read error: {e}")))?;
        if n == 0 {
            break;
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(TransferAbort::Cancelled);
        }
        writer
            .write_all(&buf[..n])
            .await
            .map_err(|e| TransferAbort::Error(format!("Write error: {e}")))?;

        progress.bytes_transferred += n as u64;
        if last_emit.elapsed().as_millis() >= PROGRESS_EMIT_INTERVAL_MS {
            *last_emit = Instant::now();
            progress.speed_bytes_per_sec = compute_speed(progress.bytes_transferred, started);
            on_progress(progress.clone());
        }
    }
    Ok(())
}

fn compute_speed(bytes: u64, started: Instant) -> u64 {
    let secs = started.elapsed().as_secs_f64().max(0.05);
    (bytes as f64 / secs).round() as u64
}
