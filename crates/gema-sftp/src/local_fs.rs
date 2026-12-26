//! Safe local filesystem listing and mutations guarded by [`crate::policy`].

use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

use gema_core::GemaError;

use crate::policy::{
    assert_local_read_allowed, assert_local_write_allowed, resolve_checked, PathPolicyContext,
};

/// Maximum file size opened by the in-app SFTP file editor (2 MiB).
pub const MAX_EDITOR_FILE_BYTES: usize = 2 * 1024 * 1024;

/// Entry kind shared across local and remote SFTP panes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Dir,
    File,
    Symlink,
    Other,
}

/// Unified directory entry model rendered in SFTP panes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub name: String,
    pub path: String,
    pub kind: EntryKind,
    pub size: u64,
    pub mode: Option<u32>,
    pub modified_epoch: Option<u64>,
}

/// Validates a single relative filename for mkdir/rename operations.
pub fn validate_single_name(name: &str) -> Result<&str, GemaError> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\\')
    {
        return Err(GemaError::Validation(
            "Entry name cannot be empty, '.', '..', or contain path separators".to_string(),
        ));
    }
    Ok(trimmed)
}

/// Sorts directories first, then case-insensitive alphabetical by name.
pub fn sort_entries(entries: &mut [FileEntry]) {
    entries.sort_by(|a, b| {
        let a_dir = a.kind == EntryKind::Dir;
        let b_dir = b.kind == EntryKind::Dir;
        b_dir.cmp(&a_dir).then_with(|| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
        })
    });
}

/// Lists a local directory after resolving it safely.
pub fn list_local_dir(path: &Path, home: &Path) -> Result<(String, Vec<FileEntry>), GemaError> {
    let target = resolve_checked(path, home)?.path;
    let mut out = Vec::new();
    let rd = fs::read_dir(&target)
        .map_err(|err| GemaError::Io(format!("Failed to list {}: {err}", target.display())))?;

    for item in rd {
        let Ok(entry) = item else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().to_string();
        if name == "." || name == ".." {
            continue;
        }
        let full_path = entry.path();
        let meta = entry
            .metadata()
            .or_else(|_| fs::symlink_metadata(&full_path));
        let (kind, size, mode, modified_epoch) = match meta {
            Ok(m) => {
                let ft = m.file_type();
                let kind = if ft.is_dir() {
                    EntryKind::Dir
                } else if ft.is_symlink() {
                    EntryKind::Symlink
                } else if ft.is_file() {
                    EntryKind::File
                } else {
                    EntryKind::Other
                };
                #[cfg(unix)]
                let mode = {
                    use std::os::unix::fs::PermissionsExt;
                    Some(m.permissions().mode() & 0o7777)
                };
                #[cfg(not(unix))]
                let mode = None;
                let modified_epoch = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs());
                (kind, m.len(), mode, modified_epoch)
            }
            Err(_) => (EntryKind::Other, 0, None, None),
        };
        out.push(FileEntry {
            name,
            path: full_path.to_string_lossy().to_string(),
            kind,
            size,
            mode,
            modified_epoch,
        });
    }

    sort_entries(&mut out);
    Ok((target.to_string_lossy().to_string(), out))
}

pub fn local_mkdir(parent: &Path, name: &str, ctx: &PathPolicyContext) -> Result<(), GemaError> {
    let clean = validate_single_name(name)?;
    let target = parent.join(clean);
    let safe = assert_local_write_allowed(&target, ctx)?;
    fs::create_dir(&safe).map_err(|err| GemaError::Io(format!("Failed to create folder: {err}")))
}

pub fn local_rename(
    old_path: &Path,
    new_name: &str,
    ctx: &PathPolicyContext,
) -> Result<(), GemaError> {
    let clean = validate_single_name(new_name)?;
    let parent = old_path
        .parent()
        .ok_or_else(|| GemaError::Validation("Cannot rename root directory".to_string()))?;
    let new_path = parent.join(clean);
    let safe_old = assert_local_write_allowed(old_path, ctx)?;
    let safe_new = assert_local_write_allowed(&new_path, ctx)?;
    fs::rename(&safe_old, &safe_new)
        .map_err(|err| GemaError::Io(format!("Failed to rename: {err}")))
}

pub fn local_delete(path: &Path, ctx: &PathPolicyContext) -> Result<(), GemaError> {
    let safe = assert_local_write_allowed(path, ctx)?;
    let meta = fs::symlink_metadata(&safe)
        .map_err(|err| GemaError::Io(format!("Failed to inspect {}: {err}", safe.display())))?;
    if meta.is_dir() {
        fs::remove_dir_all(&safe)
    } else {
        fs::remove_file(&safe)
    }
    .map_err(|err| GemaError::Io(format!("Failed to delete: {err}")))
}

pub fn local_chmod(path: &Path, mode: u32, ctx: &PathPolicyContext) -> Result<(), GemaError> {
    let safe = assert_local_write_allowed(path, ctx)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = fs::Permissions::from_mode(mode & 0o7777);
        fs::set_permissions(&safe, perms)
            .map_err(|err| GemaError::Io(format!("Failed to update permissions: {err}")))
    }
    #[cfg(not(unix))]
    {
        let _ = (safe, mode);
        Err(GemaError::Permission(
            "POSIX chmod is not supported on this platform".to_string(),
        ))
    }
}

pub fn local_read_text(path: &Path, ctx: &PathPolicyContext) -> Result<String, GemaError> {
    let safe = assert_local_read_allowed(path, ctx)?;
    let meta = fs::metadata(&safe)
        .map_err(|err| GemaError::Io(format!("Failed to stat {}: {err}", safe.display())))?;
    if meta.len() > MAX_EDITOR_FILE_BYTES as u64 {
        return Err(GemaError::Validation(format!(
            "File exceeds editor size limit ({MAX_EDITOR_FILE_BYTES} bytes)"
        )));
    }
    let bytes = fs::read(&safe)
        .map_err(|err| GemaError::Io(format!("Failed to read {}: {err}", safe.display())))?;
    String::from_utf8(bytes).map_err(|_| {
        GemaError::Validation("Binary files cannot be opened in the text editor".into())
    })
}

pub fn local_write_text(
    path: &Path,
    content: &str,
    ctx: &PathPolicyContext,
) -> Result<(), GemaError> {
    let safe = assert_local_write_allowed(path, ctx)?;
    fs::write(&safe, content.as_bytes())
        .map_err(|err| GemaError::Io(format!("Failed to save {}: {err}", safe.display())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listing_returns_paths_that_can_be_opened_again() {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir_all(temp.path().join("sub/deep")).unwrap();
        let home = temp.path();

        let (top, entries) = list_local_dir(temp.path(), home).unwrap();
        assert_eq!(entries.len(), 1);
        let (sub, entries) = list_local_dir(Path::new(&entries[0].path), home).unwrap();
        assert_eq!(entries[0].name, "deep");
        let parent = Path::new(&sub).parent().unwrap();
        assert_eq!(list_local_dir(parent, home).unwrap().0, top);
        for path in [&top, &sub, &entries[0].path] {
            assert!(!path.starts_with(r"\\?\"), "{path}");
        }

        #[cfg(windows)]
        assert_eq!(list_local_dir(Path::new(r"C:\"), home).unwrap().0, r"C:\");
    }

    #[test]
    fn listing_a_missing_folder_is_an_error() {
        let temp = tempfile::tempdir().unwrap();
        assert!(list_local_dir(&temp.path().join("none"), temp.path()).is_err());
    }
}
