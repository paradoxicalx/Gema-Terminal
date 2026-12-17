//! Async SFTP client operations over direct or multi-hop `russh` connections.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use gema_core::GemaError;
use gema_ssh::{
    open_sftp_stream, SshHopConfig, SshInteractiveConfig, SshPrompter, SshTransportGuard,
};
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::{FileAttributes, FileType};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::local_fs::{sort_entries, EntryKind, FileEntry, MAX_EDITOR_FILE_BYTES};

/// Dedicated SFTP session wrapper managing directory listing, CRUD, permissions,
/// and underlying multi-hop SSH transport lifetime.
pub struct RemoteSftpClient {
    sftp: Arc<SftpSession>,
    guard: Option<SshTransportGuard>,
    home_dir: String,
}

impl RemoteSftpClient {
    /// Connects to `target` (optionally through `jumps`) and initializes SFTP.
    pub async fn connect_via_jumps(
        jumps: &[SshHopConfig],
        target: &SshInteractiveConfig,
        prompter: &Arc<dyn SshPrompter>,
    ) -> Result<Self, GemaError> {
        let (stream, guard) = open_sftp_stream(jumps, target, prompter).await?;
        match Self::from_stream_with_guard(stream, Some(guard)).await {
            Ok(client) => Ok(client),
            Err(err) => Err(err),
        }
    }

    /// Wraps an already-opened SFTP stream (useful in unit/stream tests).
    pub async fn from_stream<S>(stream: S) -> Result<Self, GemaError>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        Self::from_stream_with_guard(stream, None).await
    }

    async fn from_stream_with_guard<S>(
        stream: S,
        guard: Option<SshTransportGuard>,
    ) -> Result<Self, GemaError>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let sftp = match SftpSession::new(stream).await {
            Ok(sftp) => sftp,
            Err(err) => {
                if let Some(g) = guard {
                    let _ = g.close().await;
                }
                return Err(GemaError::Ssh(format!("SFTP handshake failed: {err}")));
            }
        };
        let home_dir = sftp
            .canonicalize(".")
            .await
            .map(|p| p.to_string())
            .unwrap_or_else(|_| "/".to_string());

        Ok(Self {
            sftp: Arc::new(sftp),
            guard,
            home_dir,
        })
    }

    pub fn home_dir(&self) -> &str {
        &self.home_dir
    }

    pub fn sftp_session(&self) -> Arc<SftpSession> {
        Arc::clone(&self.sftp)
    }

    pub fn resolve_remote_path(&self, raw: &str) -> String {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed == "~" {
            return self.home_dir.clone();
        }
        if let Some(rest) = trimmed.strip_prefix("~/") {
            let base = self.home_dir.trim_end_matches('/');
            return if base.is_empty() {
                format!("/{rest}")
            } else {
                format!("{base}/{rest}")
            };
        }
        trimmed.to_string()
    }

    /// Lists entries inside a remote POSIX directory, sorted folders-first.
    pub async fn list_dir(&self, raw_path: &str) -> Result<(String, Vec<FileEntry>), GemaError> {
        let candidate = self.resolve_remote_path(raw_path);
        let canonical = self
            .sftp
            .canonicalize(candidate.as_str())
            .await
            .map(|s| s.to_string())
            .unwrap_or(candidate);

        let rd = self
            .sftp
            .read_dir(canonical.as_str())
            .await
            .map_err(|err| GemaError::Ssh(format!("Failed to list {canonical}: {err}")))?;

        let mut entries = Vec::new();
        for item in rd {
            let name = item.file_name().to_string();
            let meta = item.metadata();
            let kind = match meta.file_type() {
                FileType::Dir => EntryKind::Dir,
                FileType::Symlink => EntryKind::Symlink,
                FileType::File => EntryKind::File,
                FileType::Other => EntryKind::Other,
            };
            entries.push(FileEntry {
                name,
                path: item.path().to_string(),
                kind,
                size: meta.size.unwrap_or(0),
                mode: meta.permissions.map(|p| p & 0o7777),
                modified_epoch: meta.mtime.map(u64::from),
            });
        }
        sort_entries(&mut entries);
        Ok((canonical, entries))
    }

    pub async fn mkdir(&self, path: &str) -> Result<(), GemaError> {
        self.sftp
            .create_dir(path)
            .await
            .map_err(|err| GemaError::Ssh(format!("Failed to create directory '{path}': {err}")))
    }

    pub async fn rename(&self, old_path: &str, new_path: &str) -> Result<(), GemaError> {
        self.sftp
            .rename(old_path, new_path)
            .await
            .map_err(|err| GemaError::Ssh(format!("Failed to rename '{old_path}': {err}")))
    }

    pub async fn remove(&self, path: &str, is_dir: bool) -> Result<(), GemaError> {
        if is_dir {
            remove_dir_recursive(&self.sftp, path.to_string()).await
        } else {
            self.sftp
                .remove_file(path)
                .await
                .map_err(|err| GemaError::Ssh(format!("Failed to remove file '{path}': {err}")))
        }
    }

    pub async fn chmod(&self, path: &str, mode: u32) -> Result<(), GemaError> {
        let mut attrs = FileAttributes::empty();
        attrs.permissions = Some(mode & 0o7777);
        self.sftp
            .set_metadata(path, attrs)
            .await
            .map_err(|err| GemaError::Ssh(format!("Failed to chmod '{path}': {err}")))
    }

    pub async fn read_text(&self, path: &str, max_bytes: usize) -> Result<String, GemaError> {
        let cap = max_bytes.min(MAX_EDITOR_FILE_BYTES);
        let meta = self
            .sftp
            .metadata(path)
            .await
            .map_err(|err| GemaError::Ssh(format!("Failed to stat '{path}': {err}")))?;
        if meta.size.unwrap_or(0) > cap as u64 {
            return Err(GemaError::Validation(format!(
                "Remote file exceeds editor size limit ({cap} bytes)"
            )));
        }

        let mut file = self
            .sftp
            .open(path)
            .await
            .map_err(|err| GemaError::Ssh(format!("Failed to open '{path}': {err}")))?;
        let mut buf = Vec::new();
        file.read_to_end(&mut buf)
            .await
            .map_err(|err| GemaError::Ssh(format!("Failed to read '{path}': {err}")))?;
        let _ = file.close().await;

        if buf.len() > cap {
            return Err(GemaError::Validation(format!(
                "Remote file exceeds editor size limit ({cap} bytes)"
            )));
        }
        String::from_utf8(buf)
            .map_err(|_| GemaError::Validation("Binary files cannot be edited as text".into()))
    }

    pub async fn write_text(&self, path: &str, content: &str) -> Result<(), GemaError> {
        let mut file =
            self.sftp.create(path).await.map_err(|err| {
                GemaError::Ssh(format!("Failed to open '{path}' for writing: {err}"))
            })?;
        file.write_all(content.as_bytes())
            .await
            .map_err(|err| GemaError::Ssh(format!("Failed to write '{path}': {err}")))?;
        file.close()
            .await
            .map_err(|err| GemaError::Ssh(format!("Failed to close '{path}': {err}")))
    }

    pub async fn close(mut self) -> Result<(), GemaError> {
        let _ = self.sftp.close().await;
        if let Some(guard) = self.guard.take() {
            guard.close().await?;
        }
        Ok(())
    }
}

fn remove_dir_recursive<'a>(
    sftp: &'a Arc<SftpSession>,
    path: String,
) -> Pin<Box<dyn Future<Output = Result<(), GemaError>> + Send + 'a>> {
    Box::pin(async move {
        let rd = sftp
            .read_dir(path.as_str())
            .await
            .map_err(|err| GemaError::Ssh(format!("Failed to list '{path}': {err}")))?;

        let children: Vec<(String, bool)> = rd
            .into_iter()
            .map(|entry| {
                let is_dir = entry.file_type() == FileType::Dir;
                (entry.path().to_string(), is_dir)
            })
            .collect();

        for (child_path, is_dir) in children {
            if is_dir {
                remove_dir_recursive(sftp, child_path).await?;
            } else {
                sftp.remove_file(child_path.as_str()).await.map_err(|err| {
                    GemaError::Ssh(format!("Failed to remove '{child_path}': {err}"))
                })?;
            }
        }

        sftp.remove_dir(path.as_str())
            .await
            .map_err(|err| GemaError::Ssh(format!("Failed to remove directory '{path}': {err}")))
    })
}
