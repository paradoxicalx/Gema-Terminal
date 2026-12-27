//! Installs a verified package in the way of this system.

#[cfg(not(any(windows, target_os = "macos")))]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(not(any(windows, target_os = "macos")))]
pub use linux::{can_install, install};
#[cfg(target_os = "macos")]
pub use macos::{can_install, install};
#[cfg(windows)]
pub use windows::{can_install, install};

/// Whether [`install`] only starts the setup program. It waits until the app has
/// quit, because Windows cannot replace a running program.
pub const QUITS_TO_INSTALL: bool = cfg!(windows);

/// Starts the installed version after a moment, so that this process, which has
/// to quit now, lets go of the vault first. On Windows setup does this.
#[cfg(not(windows))]
pub fn restart() -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    let (script, target) = {
        let app = macos::running_app().ok_or(std::io::ErrorKind::NotFound)?;
        ("sleep 1; exec /usr/bin/open -n \"$0\"", app)
    };
    #[cfg(not(target_os = "macos"))]
    let (script, target) = ("sleep 1; exec \"$0\"", linux::INSTALLED_BINARY);
    std::process::Command::new("/bin/sh")
        .args(["-c", script])
        .arg(target)
        .stdin(std::process::Stdio::null())
        .spawn()
        .map(drop)
}

/// Compares size and SHA-256 with the signed release.
#[cfg(any(windows, target_os = "macos"))]
fn check_file(
    file: &mut std::fs::File,
    installer: &crate::Installer,
) -> Result<(), crate::UpdateError> {
    use sha2::{Digest, Sha256};
    use std::io::Read;

    let mut hash = Sha256::new();
    let mut size = 0;
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let count = file.read(&mut buffer).map_err(crate::storage)?;
        if count == 0 {
            break;
        }
        size += count as u64;
        hash.update(&buffer[..count]);
    }
    if size != installer.size || hex::encode(hash.finalize()) != installer.sha256 {
        return Err(crate::UpdateError::BadFile);
    }
    Ok(())
}
