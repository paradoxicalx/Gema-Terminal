//! The setup program made by `packaging/windows`.
//!
//! It runs with the rights of the user, so unlike on Linux there is no
//! administrator who has to be protected from a swapped file. The file is still
//! held open from the check until it has started: nothing can change it then.

use std::fs::{File, OpenOptions};
use std::io::Read;
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

use sha2::{Digest, Sha256};

use crate::{storage, Installer, Release, UpdateError};

const FILE_SHARE_READ: u32 = 1;

/// Whether setup installed this copy: it leaves its uninstaller next to the app.
pub fn can_install() -> bool {
    std::env::current_exe().is_ok_and(|exe| is_installed(&exe))
}

fn is_installed(exe: &Path) -> bool {
    exe.file_name()
        .is_some_and(|name| name == "gema-terminal.exe")
        && exe.with_file_name("unins000.exe").is_file()
}

/// Starts a package returned by [`crate::Updater::download`]. After `Ok` the app
/// has to quit; setup waits for that and starts the new version.
pub async fn install(release: &Release, package: &Path) -> Result<(), UpdateError> {
    let installer = release
        .installer
        .as_ref()
        .ok_or_else(|| UpdateError::NoInstaller(release.version.clone()))?;
    let result = start(installer, package, &["/SILENT", "/UPDATE=1"]);
    if result.is_err() {
        let _ = std::fs::remove_file(package);
    }
    result
}

fn start(installer: &Installer, package: &Path, args: &[&str]) -> Result<(), UpdateError> {
    let _unchanged = open_verified(package, installer)?;
    let mut command = Command::new(package);
    if let Some(folder) = package.parent() {
        // Not the program folder, which setup has to replace.
        command.current_dir(folder);
    }
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
        .map_err(|err| UpdateError::Install(err.to_string()))
}

/// Checks size and hash. While the result lives, the file can be read and
/// started, but not written, renamed or deleted.
fn open_verified(path: &Path, installer: &Installer) -> Result<File, UpdateError> {
    let mut file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .map_err(storage)?;
    let mut hash = Sha256::new();
    let mut size = 0;
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let count = file.read(&mut buffer).map_err(storage)?;
        if count == 0 {
            break;
        }
        size += count as u64;
        hash.update(&buffer[..count]);
    }
    if size != installer.size || hex::encode(hash.finalize()) != installer.sha256 {
        return Err(UpdateError::BadFile);
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::Duration;

    fn describe(path: &Path) -> Installer {
        let content = std::fs::read(path).unwrap();
        Installer {
            name: "setup.exe".to_string(),
            size: content.len() as u64,
            sha256: hex::encode(Sha256::digest(&content)),
        }
    }

    /// `cmd.exe` stands in for setup, in a folder like that of many people.
    fn fake_setup(dir: &Path) -> PathBuf {
        let folder = dir.join("Gema t\u{e9}st");
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join("setup.exe");
        let cmd = std::env::var("ComSpec").unwrap();
        std::fs::write(&path, std::fs::read(cmd).unwrap()).unwrap();
        path
    }

    /// The command writes a file next to the program that ran it.
    const LEAVE_A_TRACE: &[&str] = &["/d", "/c", "echo started>trace"];

    fn left_a_trace(setup: &Path) -> bool {
        let trace = setup.with_file_name("trace");
        (0..50).any(|_| {
            std::thread::sleep(Duration::from_millis(100));
            trace.exists()
        })
    }

    #[test]
    fn a_verified_setup_is_started() {
        let dir = tempfile::tempdir().unwrap();
        let setup = fake_setup(dir.path());
        assert_eq!(start(&describe(&setup), &setup, LEAVE_A_TRACE), Ok(()));
        assert!(left_a_trace(&setup));
    }

    #[test]
    fn a_setup_changed_after_the_check_is_not_started() {
        let dir = tempfile::tempdir().unwrap();
        let setup = fake_setup(dir.path());
        let expected = describe(&setup);
        let mut content = std::fs::read(&setup).unwrap();
        // Outside the code, so the program would still run.
        *content.last_mut().unwrap() ^= 1;
        std::fs::write(&setup, &content).unwrap();
        let result = start(&expected, &setup, LEAVE_A_TRACE);
        assert_eq!(result, Err(UpdateError::BadFile));
        content.pop();
        std::fs::write(&setup, &content).unwrap();
        let result = start(&expected, &setup, LEAVE_A_TRACE);
        assert_eq!(result, Err(UpdateError::BadFile));
        assert!(!left_a_trace(&setup));
    }

    #[test]
    fn a_checked_setup_cannot_be_swapped() {
        let dir = tempfile::tempdir().unwrap();
        let setup = fake_setup(dir.path());
        let held = open_verified(&setup, &describe(&setup)).unwrap();
        assert!(OpenOptions::new().write(true).open(&setup).is_err());
        assert!(std::fs::rename(&setup, setup.with_extension("old")).is_err());
        assert!(std::fs::remove_file(&setup).is_err());
        drop(held);
        std::fs::remove_file(&setup).unwrap();
    }

    #[tokio::test]
    async fn a_setup_that_cannot_start_is_reported_and_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let setup = dir.path().join("setup.exe");
        std::fs::write(&setup, "not a program").unwrap();
        let release = Release {
            version: "9.0.0".to_string(),
            notes: String::new(),
            installer: Some(describe(&setup)),
        };
        let result = install(&release, &setup).await;
        assert!(matches!(result, Err(UpdateError::Install(_))));
        assert!(!setup.exists());
    }

    #[test]
    fn only_an_installed_copy_updates_itself() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("gema-terminal.exe");
        assert!(!is_installed(&exe));
        std::fs::write(dir.path().join("unins000.exe"), "").unwrap();
        assert!(is_installed(&exe));
        assert!(!is_installed(&dir.path().join("gema-app.exe")));
    }
}
