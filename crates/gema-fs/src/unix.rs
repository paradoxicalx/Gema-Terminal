use std::fs::{self, File, OpenOptions, Permissions};
use std::io;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

use crate::CreateMode;

const DIR: u32 = 0o700;
const FILE: u32 = 0o600;

/// Setting the mode reports drives that cannot store it.
pub fn check_support(_path: &Path) -> io::Result<()> {
    Ok(())
}

pub fn restrict_dir(path: &Path) -> io::Result<()> {
    fs::set_permissions(path, Permissions::from_mode(DIR))
}

pub fn restrict_file(path: &Path) -> io::Result<()> {
    fs::set_permissions(path, Permissions::from_mode(FILE))
}

pub fn restrict_open_file(file: &File) -> io::Result<()> {
    file.set_permissions(Permissions::from_mode(FILE))
}

/// Opens `path` and says whether this call created it.
pub fn open(path: &Path, mode: CreateMode) -> io::Result<(File, bool)> {
    let mut options = OpenOptions::new();
    options.write(true).append(mode == CreateMode::Append);
    options.mode(FILE);
    match options.clone().create_new(true).open(path) {
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists && mode != CreateMode::CreateNew => {
            // `create` covers a file removed in between, and links without a target.
            Ok((options.create(true).truncate(false).open(path)?, false))
        }
        result => Ok((result?, true)),
    }
}

#[cfg(any(test, feature = "test-utils"))]
pub fn check_private(path: &Path) -> Result<(), String> {
    let meta = fs::metadata(path).map_err(|err| err.to_string())?;
    let expected = if meta.is_dir() { DIR } else { FILE };
    let mode = meta.permissions().mode() & 0o777;
    if mode == expected {
        Ok(())
    } else {
        Err(format!("mode {mode:o}, expected {expected:o}"))
    }
}
