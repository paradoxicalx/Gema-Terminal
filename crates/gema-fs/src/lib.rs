//! Files and directories that only their owner can read.
//!
//! Unix uses the modes `0700` and `0600`. Windows uses an access list with full
//! control for the current user and SYSTEM, and ignores what the parent folder
//! allows. Nothing here falls back to weaker permissions: it returns an error.

use std::fs::{self, File};
use std::io;
use std::path::Path;

#[cfg(unix)]
#[path = "unix.rs"]
mod sys;
#[cfg(windows)]
#[path = "windows.rs"]
mod sys;

/// What to do with the content of a file that already exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreateMode {
    /// Remove it.
    Truncate,
    /// Write after it.
    Append,
    /// Leave it alone and fail with [`io::ErrorKind::AlreadyExists`].
    CreateNew,
}

/// Creates `path` and its parents if needed and makes `path` private. On Windows
/// this also covers everything created in it later.
pub fn ensure_private_dir(path: &Path) -> io::Result<()> {
    sys::check_support(path)?;
    fs::create_dir_all(path)?;
    sys::restrict_dir(path)
}

/// Opens `path` for writing. It is private before this returns, so also before
/// any content is written.
pub fn create_private_file(path: &Path, mode: CreateMode) -> io::Result<File> {
    sys::check_support(path)?;
    let (file, created) = sys::open(path, mode)?;
    let ready = sys::restrict_open_file(&file).and_then(|()| match mode {
        CreateMode::Truncate => file.set_len(0),
        CreateMode::Append | CreateMode::CreateNew => Ok(()),
    });
    if let Err(err) = ready {
        drop(file);
        if created {
            let _ = fs::remove_file(path);
        }
        return Err(err);
    }
    Ok(file)
}

/// Makes a file that something else created private.
pub fn restrict_file(path: &Path) -> io::Result<()> {
    sys::restrict_file(path)
}

/// Panics unless only the owner can use `path`.
#[cfg(any(test, feature = "test-utils"))]
#[track_caller]
pub fn assert_private(path: &Path) {
    if let Err(found) = sys::check_private(path) {
        panic!("{} is not private: {found}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{ErrorKind, Write};

    #[test]
    fn new_directory_and_its_children_are_private() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("a").join("b");
        ensure_private_dir(&dir).unwrap();
        ensure_private_dir(&dir).unwrap();
        assert_private(&dir);

        // Files made by others, such as SQLite, are covered by the directory.
        #[cfg(windows)]
        {
            let child = dir.join("child");
            fs::write(&child, "x").unwrap();
            assert_private(&child);
        }
    }

    #[test]
    fn directory_that_existed_becomes_private() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("open");
        fs::create_dir(&dir).unwrap();
        ensure_private_dir(&dir).unwrap();
        assert_private(&dir);
    }

    #[test]
    fn new_file_is_private() {
        let temp = tempfile::tempdir().unwrap();
        for (name, mode) in [
            ("truncate", CreateMode::Truncate),
            ("append", CreateMode::Append),
            ("new", CreateMode::CreateNew),
        ] {
            let path = temp.path().join(name);
            let mut file = create_private_file(&path, mode).unwrap();
            file.write_all(b"secret").unwrap();
            assert_private(&path);
            assert_eq!(fs::read(&path).unwrap(), b"secret");
        }
    }

    #[test]
    fn existing_open_file_is_private_before_it_is_written() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("file");
        fs::write(&path, "old content").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        }

        let _file = create_private_file(&path, CreateMode::Truncate).unwrap();
        assert_private(&path);
        assert_eq!(fs::metadata(&path).unwrap().len(), 0);
    }

    #[test]
    fn append_keeps_content() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("log");
        fs::write(&path, "one ").unwrap();
        let mut file = create_private_file(&path, CreateMode::Append).unwrap();
        file.write_all(b"two").unwrap();
        assert_private(&path);
        assert_eq!(fs::read(&path).unwrap(), b"one two");
    }

    #[test]
    fn create_new_refuses_an_existing_file() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("file");
        fs::write(&path, "mine").unwrap();
        let err = create_private_file(&path, CreateMode::CreateNew).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&path).unwrap(), b"mine");
    }

    #[test]
    fn restrict_file_covers_files_made_by_others() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("file");
        fs::write(&path, "x").unwrap();
        restrict_file(&path).unwrap();
        assert_private(&path);
    }

    #[test]
    fn restrict_file_reports_a_missing_file() {
        let temp = tempfile::tempdir().unwrap();
        let err = restrict_file(&temp.path().join("none")).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::NotFound);
    }
}
