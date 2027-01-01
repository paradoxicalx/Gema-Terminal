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

/// Repeats a step while macOS says that it is busy, which passes in seconds.
/// Waits `pause` after the first attempt and longer after each further one.
/// Every other error is returned at once.
#[cfg(any(target_os = "macos", test))]
fn retry_while_busy<T>(
    pause: std::time::Duration,
    mut step: impl FnMut() -> Result<T, crate::UpdateError>,
) -> Result<T, crate::UpdateError> {
    const ATTEMPTS: u32 = 5;
    for attempt in 1..ATTEMPTS {
        match step() {
            Err(crate::UpdateError::Install(why))
                if why.contains("Resource temporarily unavailable")
                    || why.contains("Resource busy") =>
            {
                std::thread::sleep(pause * attempt);
            }
            result => return result,
        }
    }
    step()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::retry_while_busy;
    use crate::UpdateError;

    const BUSY: &str = "hdiutil: attach failed - Resource temporarily unavailable";

    /// The result and the number of attempts when the first `failures` fail.
    fn attempts(failures: u32, reason: &str) -> (Result<(), UpdateError>, u32) {
        let mut count = 0;
        let result = retry_while_busy(Duration::ZERO, || {
            count += 1;
            if count <= failures {
                return Err(UpdateError::Install(reason.to_string()));
            }
            Ok(())
        });
        (result, count)
    }

    #[test]
    fn a_busy_system_is_asked_again() {
        assert_eq!(attempts(0, BUSY), (Ok(()), 1));
        assert_eq!(attempts(2, BUSY), (Ok(()), 3));
        assert_eq!(attempts(1, "hdiutil: attach failed - Resource busy").1, 2);
    }

    #[test]
    fn a_system_that_stays_busy_is_reported() {
        let error = Err(UpdateError::Install(BUSY.to_string()));
        assert_eq!(attempts(u32::MAX, BUSY), (error, 5));
    }

    #[test]
    fn other_errors_are_not_repeated() {
        let (result, count) = attempts(1, "hdiutil: attach failed - image not recognized");
        assert!(result.is_err());
        assert_eq!(count, 1);
    }
}
