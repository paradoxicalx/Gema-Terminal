//! Installs a verified package. Only Debian packages for now.

use std::path::Path;

use crate::{Release, UpdateError};

/// Where the package puts the app; also what is started after an update.
pub const INSTALLED_BINARY: &str = "/usr/bin/gema-terminal";

/// Runs as root. The file sits in the user's folder, where it could be swapped
/// between our check and the installation, so root takes its own copy and
/// checks the hash of that copy.
const INSTALL_SCRIPT: &str = r#"set -e
dir=$(mktemp -d)
trap 'rm -rf -- "$dir"' EXIT
cp -- "$1" "$dir/update.deb"
echo "$2  $dir/update.deb" | sha256sum -c --status || { echo "the package changed after it was verified" >&2; exit 1; }
chmod 755 "$dir"
chmod 644 "$dir/update.deb"
DEBIAN_FRONTEND=noninteractive apt-get install -y "$dir/update.deb"
"#;

/// Whether this copy of the app came from the package and can replace itself.
/// Ask at startup: after an update the running file no longer exists.
pub fn can_install() -> bool {
    cfg!(target_os = "linux")
        && std::env::current_exe().is_ok_and(|exe| exe == Path::new(INSTALLED_BINARY))
        && ["/usr/bin/pkexec", "/usr/bin/apt-get"]
            .iter()
            .all(|tool| Path::new(tool).exists())
}

/// Installs a package returned by [`crate::Updater::download`]. The system asks
/// for the administrator password; this app never sees it.
pub async fn install(release: &Release, package: &Path) -> Result<(), UpdateError> {
    let installer = release
        .installer
        .as_ref()
        .ok_or_else(|| UpdateError::NoInstaller(release.version.clone()))?;
    let result = run("/usr/bin/pkexec", &["/bin/sh"], package, &installer.sha256).await;
    let _ = tokio::fs::remove_file(package).await;
    result
}

async fn run(
    program: &str,
    args: &[&str],
    package: &Path,
    sha256: &str,
) -> Result<(), UpdateError> {
    let output = tokio::process::Command::new(program)
        .args(args)
        .args(["-c", INSTALL_SCRIPT, "gema-update"])
        .arg(package)
        .arg(sha256)
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .map_err(|e| UpdateError::Install(e.to_string()))?;
    match output.status.code() {
        Some(0) => Ok(()),
        // pkexec: 126 = dialog dismissed, 127 = not authorized.
        Some(126 | 127) => Err(UpdateError::Cancelled),
        _ => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let last = stderr.lines().rev().find(|l| !l.trim().is_empty());
            let reason: String = last.unwrap_or("unknown error").chars().take(300).collect();
            Err(UpdateError::Install(reason))
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::os::unix::fs::PermissionsExt;

    /// Runs the real script, with a stand-in for apt-get that keeps what it got.
    async fn try_install(
        content: &[u8],
        sha256: &str,
        apt: &str,
    ) -> (Result<(), UpdateError>, Option<Vec<u8>>) {
        let dir = tempfile::tempdir().unwrap();
        let tool = dir.path().join("apt-get");
        std::fs::write(
            &tool,
            format!(
                "#!/bin/sh\n{apt}\ncp \"$3\" \"{}/got\"\n",
                dir.path().display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        // A name that would break a carelessly quoted script.
        let package = dir.path().join("a b;$(x).deb");
        std::fs::write(&package, content).unwrap();
        let path = format!("PATH={}:/usr/bin:/bin", dir.path().display());
        let result = run("/usr/bin/env", &[&path, "/bin/sh"], &package, sha256).await;
        (result, std::fs::read(dir.path().join("got")).ok())
    }

    #[tokio::test]
    async fn the_verified_package_reaches_the_package_manager() {
        let sha = hex::encode(Sha256::digest(b"package"));
        let (result, got) =
            try_install(b"package", &sha, "[ \"$1 $2\" = 'install -y' ] || exit 9").await;
        assert_eq!(result, Ok(()));
        assert_eq!(got.as_deref(), Some(&b"package"[..]));
    }

    #[tokio::test]
    async fn a_package_swapped_after_the_check_is_not_installed() {
        let sha = hex::encode(Sha256::digest(b"package"));
        let (result, got) = try_install(b"evil", &sha, "").await;
        assert!(matches!(result, Err(UpdateError::Install(why)) if why.contains("changed")));
        assert_eq!(got, None);
    }

    #[tokio::test]
    async fn failures_and_a_dismissed_password_dialog_are_reported() {
        let sha = hex::encode(Sha256::digest(b"p"));
        let (result, _) = try_install(b"p", &sha, "echo 'E: broken' >&2; exit 100").await;
        assert_eq!(result, Err(UpdateError::Install("E: broken".to_string())));
        let (result, _) = try_install(b"p", &sha, "exit 126").await;
        assert_eq!(result, Err(UpdateError::Cancelled));
    }
}
