//! The app from the disk image made by `packaging/macos`.
//!
//! macOS lets a folder be replaced while the program inside it runs, so open
//! sessions continue until the user restarts Gema.

use std::ffi::OsStr;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use rustix::fs::{access, renameat_with, Access, RenameFlags, CWD};

use super::{check_file, retry_while_busy};
use crate::{storage, Release, UpdateError};

/// Name of the app in the disk image. The user may have renamed the installed one.
const APP: &str = "Gema Terminal.app";
const PROGRAM: &str = "Contents/MacOS/gema-terminal";
const IDENTIFIER: &str = "io.github.paradoxicalx.gema-terminal";
/// First pause when the system is busy; all pauses together take ten seconds.
const BUSY_PAUSE: Duration = Duration::from_secs(1);

/// Whether this copy is an app that the user may replace. That is not so for a
/// build from source, inside the disk image, or in the read-only place where
/// macOS runs apps that were downloaded but never moved.
pub fn can_install() -> bool {
    running_app().is_some_and(|app| is_replaceable(&app))
}

/// The folder of the running app; stays the same after an update.
pub(super) fn running_app() -> Option<PathBuf> {
    app_of(&std::env::current_exe().ok()?.canonicalize().ok()?)
}

fn app_of(exe: &Path) -> Option<PathBuf> {
    let app = exe.ancestors().nth(3)?;
    let is_app = app.extension() == Some(OsStr::new("app")) && exe == app.join(PROGRAM);
    is_app.then(|| app.to_path_buf())
}

fn is_replaceable(app: &Path) -> bool {
    app.parent().is_some_and(|folder| {
        [app, folder]
            .iter()
            .all(|p| access(*p, Access::WRITE_OK).is_ok())
    })
}

/// Replaces this app with the one in a disk image returned by
/// [`crate::Updater::download`]. Until the last step the old app is untouched.
pub async fn install(release: &Release, package: &Path) -> Result<(), UpdateError> {
    let app = running_app().ok_or_else(|| failed("this copy is not an installed app"))?;
    let (release, package) = (release.clone(), package.to_path_buf());
    tokio::task::spawn_blocking(move || {
        let result = replace(&app, &release, &package);
        let _ = std::fs::remove_file(&package);
        result
    })
    .await
    .map_err(failed)?
}

fn replace(app: &Path, release: &Release, package: &Path) -> Result<(), UpdateError> {
    let installer = release
        .installer
        .as_ref()
        .ok_or_else(|| UpdateError::NoInstaller(release.version.clone()))?;
    let folder = app.parent().ok_or_else(|| failed("no folder"))?;
    let work = WorkFolder::new(folder)?;
    let new = work.0.join(APP);
    {
        // The file could change during a pause, so each attempt checks it again.
        let image = retry_while_busy(BUSY_PAUSE, || {
            check_file(&mut File::open(package).map_err(storage)?, installer)?;
            Image::open(package, work.0.join("image"))
        })?;
        run("/usr/bin/ditto", [image.0.join(APP).as_path(), &new])?;
    }
    run(
        "/usr/bin/codesign",
        ["--verify", "--deep", "--strict"]
            .map(Path::new)
            .into_iter()
            .chain([new.as_path()]),
    )?;
    for (key, expected) in [
        ("CFBundleIdentifier", IDENTIFIER),
        ("CFBundleShortVersionString", &release.version),
    ] {
        if info(&new, key)? != expected {
            return Err(failed("the disk image contains another app"));
        }
    }
    if !new.join(PROGRAM).is_file() {
        return Err(failed("the disk image contains no program"));
    }
    // One step: there is never a moment without an app.
    renameat_with(CWD, app, CWD, &new, RenameFlags::EXCHANGE)
        .map_err(|err| failed(format!("macOS did not allow Gema to be replaced ({err})")))
}

fn info(app: &Path, key: &str) -> Result<String, UpdateError> {
    let print = format!("Print :{key}");
    run(
        "/usr/libexec/PlistBuddy",
        [
            Path::new("-c"),
            Path::new(&print),
            &app.join("Contents/Info.plist"),
        ],
    )
}

fn run(
    program: &str,
    args: impl IntoIterator<Item = impl AsRef<OsStr>>,
) -> Result<String, UpdateError> {
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(failed)?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).trim().to_string());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let reason = stderr.lines().rev().find(|line| !line.trim().is_empty());
    Err(failed(
        reason
            .unwrap_or("unknown error")
            .chars()
            .take(300)
            .collect::<String>(),
    ))
}

fn failed(reason: impl ToString) -> UpdateError {
    UpdateError::Install(reason.to_string())
}

/// Private folder next to the app, because only a folder on the same disk can be
/// swapped in one step. After the swap it holds the old app.
struct WorkFolder(PathBuf);

impl WorkFolder {
    fn new(parent: &Path) -> Result<Self, UpdateError> {
        let path = parent.join(format!(".gema-terminal-update-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        gema_fs::ensure_private_dir(&path).map_err(storage)?;
        Ok(Self(path))
    }
}

impl Drop for WorkFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// An opened disk image, which Finder does not show.
struct Image(PathBuf);

impl Image {
    fn open(file: &Path, at: PathBuf) -> Result<Self, UpdateError> {
        std::fs::create_dir_all(&at).map_err(storage)?;
        let options = [
            "attach",
            "-readonly",
            "-nobrowse",
            "-noautoopen",
            "-mountpoint",
        ];
        run(
            "/usr/bin/hdiutil",
            options
                .map(Path::new)
                .into_iter()
                .chain([at.as_path(), file]),
        )?;
        Ok(Self(at))
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        let _ = run(
            "/usr/bin/hdiutil",
            [Path::new("detach"), Path::new("-force"), &self.0],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Installer;
    use sha2::{Digest, Sha256};

    /// A signed app whose program is this test.
    fn make_app(folder: &Path, identifier: &str, version: &str) -> PathBuf {
        let app = folder.join(APP);
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::copy(std::env::current_exe().unwrap(), app.join(PROGRAM)).unwrap();
        let info = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>gema-terminal</string>
<key>CFBundleIdentifier</key><string>{identifier}</string>
<key>CFBundleShortVersionString</key><string>{version}</string>
</dict></plist>"#
        );
        std::fs::write(app.join("Contents/Info.plist"), info).unwrap();
        let sign = ["--force", "--sign", "-"].map(Path::new);
        run("/usr/bin/codesign", sign.into_iter().chain([app.as_path()])).unwrap();
        app
    }

    fn make_release(dir: &Path, version: &str, change: fn(&Path)) -> (Release, PathBuf) {
        make_release_of(dir, IDENTIFIER, version, change)
    }

    fn make_release_of(
        dir: &Path,
        identifier: &str,
        version: &str,
        change: fn(&Path),
    ) -> (Release, PathBuf) {
        let content = dir.join("content");
        change(&make_app(&content, identifier, version));
        let package = dir.join("a b;$(x).dmg");
        let create = ["create", "-quiet", "-format", "UDZO", "-srcfolder"].map(Path::new);
        retry_while_busy(BUSY_PAUSE, || {
            let all = create.into_iter().chain([content.as_path(), &package]);
            run("/usr/bin/hdiutil", all)
        })
        .unwrap();
        let bytes = std::fs::read(&package).unwrap();
        let release = Release {
            version: "9.0.0".to_string(),
            notes: String::new(),
            installer: Some(Installer {
                name: "gema.dmg".to_string(),
                size: bytes.len() as u64,
                sha256: hex::encode(Sha256::digest(&bytes)),
            }),
        };
        (release, package)
    }

    /// A folder with an installed app, and nothing else.
    fn installed(dir: &Path) -> PathBuf {
        make_app(&dir.join("Gema t\u{e9}st"), IDENTIFIER, "1.0.0")
    }

    fn assert_untouched(app: &Path) {
        assert_eq!(info(app, "CFBundleShortVersionString").unwrap(), "1.0.0");
        assert_nothing_left(app);
    }

    fn assert_nothing_left(app: &Path) {
        assert_eq!(std::fs::read_dir(app.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn a_verified_app_replaces_the_old_one() {
        let dir = tempfile::tempdir().unwrap();
        let app = installed(dir.path());
        let (release, package) = make_release(dir.path(), "9.0.0", |_| ());
        assert_eq!(replace(&app, &release, &package), Ok(()));
        assert_eq!(info(&app, "CFBundleShortVersionString").unwrap(), "9.0.0");
        assert_nothing_left(&app);
    }

    #[test]
    fn an_image_changed_after_the_check_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let app = installed(dir.path());
        let (release, package) = make_release(dir.path(), "9.0.0", |_| ());
        let mut bytes = std::fs::read(&package).unwrap();
        bytes[100] ^= 1;
        std::fs::write(&package, bytes).unwrap();
        assert_eq!(replace(&app, &release, &package), Err(UpdateError::BadFile));
        assert_untouched(&app);
    }

    #[test]
    fn another_app_or_version_is_refused() {
        for (identifier, version) in [("org.example.other", "9.0.0"), (IDENTIFIER, "8.0.0")] {
            let dir = tempfile::tempdir().unwrap();
            let app = installed(dir.path());
            let (release, package) = make_release_of(dir.path(), identifier, version, |_| ());
            let result = replace(&app, &release, &package);
            assert!(matches!(result, Err(UpdateError::Install(why)) if why.contains("another")));
            assert_untouched(&app);
        }
    }

    #[test]
    fn an_app_with_a_broken_signature_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let app = installed(dir.path());
        let (release, package) = make_release(dir.path(), "9.0.0", |app| {
            std::fs::write(app.join("Contents/extra"), "x").unwrap();
        });
        let result = replace(&app, &release, &package);
        assert!(matches!(result, Err(UpdateError::Install(_))));
        assert_untouched(&app);
    }

    #[test]
    fn only_an_app_that_the_user_may_replace_updates_itself() {
        use std::os::unix::fs::PermissionsExt;
        let app = Path::new("/Applications/Gema Terminal.app");
        assert_eq!(app_of(&app.join(PROGRAM)).as_deref(), Some(app));
        assert_eq!(app_of(Path::new("/src/target/release/gema-app")), None);
        assert_eq!(app_of(Path::new("/x/Contents/MacOS/gema-terminal")), None);

        let dir = tempfile::tempdir().unwrap();
        let app = installed(dir.path());
        assert!(is_replaceable(&app));
        let folder = app.parent().unwrap();
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o555)).unwrap();
        assert!(!is_replaceable(&app));
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Run by `packaging/macos/test-dmg.sh` with a real image and a running app.
    #[test]
    #[ignore = "replaces the app in GEMA_TEST_APP"]
    fn replaces_a_real_app() {
        let get = |name: &str| std::env::var(name).unwrap();
        let package = PathBuf::from(get("GEMA_TEST_DMG"));
        let bytes = std::fs::read(&package).unwrap();
        let release = Release {
            version: get("GEMA_TEST_VERSION"),
            notes: String::new(),
            installer: Some(Installer {
                name: "gema.dmg".to_string(),
                size: bytes.len() as u64,
                sha256: hex::encode(Sha256::digest(&bytes)),
            }),
        };
        let app = PathBuf::from(get("GEMA_TEST_APP"));
        assert!(is_replaceable(&app));
        assert_eq!(replace(&app, &release, &package), Ok(()));
    }
}
