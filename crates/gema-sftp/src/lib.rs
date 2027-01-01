//! Async SFTP client, safe local filesystem operations, path-policy guardrails,
//! and chunked file transfer runner with progress and cancellation.

pub mod client;
pub mod local_fs;
pub mod policy;
pub mod transfer;

pub use client::RemoteSftpClient;
pub use local_fs::{
    download_target, list_local_dir, local_chmod, local_delete, local_mkdir, local_read_text,
    local_rename, local_write_text, validate_single_name, EntryKind, FileEntry,
    MAX_EDITOR_FILE_BYTES,
};
pub use policy::{
    assert_local_open_allowed, assert_local_read_allowed, assert_local_write_allowed,
    canonicalize_with_ancestor, resolve_local_path, PathPolicyContext,
};
pub use russh_sftp::client::SftpSession;
pub use transfer::{
    run_transfer, OnExisting, TransferDirection, TransferJob, TransferProgress, TransferSide,
    TransferState,
};
