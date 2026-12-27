//! Safe XDG / OS paths and private `0600` file persistence for Gema Terminal.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use gema_core::GemaError;
use gema_fs::{create_private_file, CreateMode};

/// Resolves the application data directory, honoring `GEMA_DATA_DIR` first.
pub fn resolve_data_dir() -> PathBuf {
    resolve_data_dir_from(
        std::env::var("GEMA_DATA_DIR").ok().as_deref(),
        std::env::var("XDG_DATA_HOME").ok().as_deref(),
        std::env::var("HOME").ok().as_deref(),
        std::env::var("LOCALAPPDATA").ok().as_deref(),
        std::env::var("USERPROFILE").ok().as_deref(),
    )
}

pub(crate) fn resolve_data_dir_from(
    gema_data_dir: Option<&str>,
    xdg_data_home: Option<&str>,
    home: Option<&str>,
    local_app_data: Option<&str>,
    user_profile: Option<&str>,
) -> PathBuf {
    if let Some(custom) = gema_data_dir.map(str::trim).filter(|s| !s.is_empty()) {
        return PathBuf::from(custom);
    }

    if cfg!(target_os = "macos") {
        let base = home
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        return base
            .join("Library")
            .join("Application Support")
            .join("gema-terminal");
    }

    if cfg!(target_os = "windows") {
        let base = local_app_data
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                user_profile
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|p| PathBuf::from(p).join("AppData").join("Local"))
            })
            .unwrap_or_else(|| PathBuf::from("."));
        return base.join("gema-terminal");
    }

    if let Some(xdg) = xdg_data_home.map(str::trim).filter(|s| !s.is_empty()) {
        return PathBuf::from(xdg).join("gema-terminal");
    }

    home.map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".local")
        .join("share")
        .join("gema-terminal")
}

/// Default SQLite Vault database path (`<dataDir>/vault.db`).
pub fn default_vault_db_path() -> PathBuf {
    resolve_data_dir().join("vault.db")
}

/// Default directory for recorded session logs (`<dataDir>/logs/sessions`).
pub fn default_session_logs_dir() -> PathBuf {
    resolve_data_dir().join("logs").join("sessions")
}

/// Default directory for security-sensitive AI agent audit logs (`<dataDir>/logs`).
pub fn default_ai_logs_dir() -> PathBuf {
    resolve_data_dir().join("logs")
}

/// Ensures `path` exists with strict owner-only directory permissions (`0700` on Unix).
pub fn ensure_private_dir(path: &Path) -> Result<(), GemaError> {
    if path.as_os_str().is_empty() {
        return Err(GemaError::Validation(
            "Directory path cannot be empty".to_string(),
        ));
    }

    gema_fs::ensure_private_dir(path).map_err(|err| {
        GemaError::Storage(format!(
            "failed to create private directory {}: {err}",
            path.display()
        ))
    })
}

/// Resolves the current user's home directory.
pub fn user_home_dir() -> PathBuf {
    home_dirs().0
}

/// `HOME` on Windows, when it is not the profile folder. Tools such as Git keep
/// their keys and settings there, so the path policy must protect both.
pub fn other_home_dir() -> Option<PathBuf> {
    home_dirs().1
}

fn home_dirs() -> (PathBuf, Option<PathBuf>) {
    let get = |name| std::env::var(name).ok();
    let (home, profile) = (get("HOME"), get("USERPROFILE"));
    home_dirs_from(cfg!(windows), home.as_deref(), profile.as_deref())
}

fn home_dirs_from(
    windows: bool,
    home: Option<&str>,
    profile: Option<&str>,
) -> (PathBuf, Option<PathBuf>) {
    let order = if windows {
        [profile, home]
    } else {
        [home, profile]
    };
    let mut dirs = order.into_iter().flatten().filter(|dir| !dir.is_empty());
    let main = dirs.next().unwrap_or(".");
    let other = dirs.next().filter(|dir| windows && *dir != main);
    (PathBuf::from(main), other.map(PathBuf::from))
}

/// Writes sensitive export data to `path` with strict owner-only (`0600`) file permissions.
pub fn write_private_file(path: &Path, content: &str) -> Result<(), GemaError> {
    if path.as_os_str().is_empty() {
        return Err(GemaError::Validation(
            "Destination file path cannot be empty".to_string(),
        ));
    }

    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|err| {
            GemaError::Storage(format!(
                "failed to create parent directory {}: {err}",
                parent.display()
            ))
        })?;
    }

    let mut file = create_private_file(path, CreateMode::Truncate)
        .map_err(|err| GemaError::Storage(format!("failed to open {}: {err}", path.display())))?;
    file.write_all(content.as_bytes())
        .map_err(|err| GemaError::Storage(format!("failed to write {}: {err}", path.display())))?;
    file.flush()
        .map_err(|err| GemaError::Storage(format!("failed to flush {}: {err}", path.display())))?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_gema_data_dir_override_and_xdg_fallback() {
        assert_eq!(
            resolve_data_dir_from(
                Some("/tmp/custom-gema"),
                Some("/xdg"),
                Some("/home/u"),
                None,
                None
            ),
            PathBuf::from("/tmp/custom-gema")
        );

        #[cfg(target_os = "linux")]
        {
            assert_eq!(
                resolve_data_dir_from(None, Some("/home/u/.xdg"), Some("/home/u"), None, None),
                PathBuf::from("/home/u/.xdg/gema-terminal")
            );
            assert_eq!(
                resolve_data_dir_from(None, None, Some("/home/u"), None, None),
                PathBuf::from("/home/u/.local/share/gema-terminal")
            );
        }
    }

    // Company networks copy the roaming folder to servers and other computers.
    #[cfg(windows)]
    #[test]
    fn data_does_not_roam_on_windows() {
        let path = |local, profile| resolve_data_dir_from(None, None, None, local, profile);
        assert_eq!(
            path(Some(r"D:\Local"), Some(r"C:\Users\u")),
            PathBuf::from(r"D:\Local\gema-terminal")
        );
        assert_eq!(
            path(None, Some(r"C:\Users\u")),
            PathBuf::from(r"C:\Users\u\AppData\Local\gema-terminal")
        );
    }

    #[test]
    fn home_is_the_profile_folder_on_windows() {
        let (home, profile) = (Some("H:/"), Some("C:/Users/u"));
        let path = PathBuf::from;
        // Windows tools use the profile, and tools such as Git may use HOME.
        assert_eq!(
            home_dirs_from(true, home, profile),
            (path("C:/Users/u"), Some(path("H:/")))
        );
        assert_eq!(home_dirs_from(true, home, None), (path("H:/"), None));
        assert_eq!(home_dirs_from(true, home, home), (path("H:/"), None));
        assert_eq!(home_dirs_from(false, home, profile), (path("H:/"), None));
        assert_eq!(home_dirs_from(false, Some(""), None), (path("."), None));
    }

    #[test]
    fn write_private_file_enforces_owner_only_permissions() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("nested").join("export.lintas.json");
        write_private_file(&file, "{\"format\":\"lintas\"}").expect("write private");

        gema_fs::assert_private(&file);
    }

    #[test]
    fn export_over_an_open_file_becomes_private() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("export.txt");
        fs::write(&file, "an older and longer export").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        }
        write_private_file(&file, "new").expect("write private");
        gema_fs::assert_private(&file);
        assert_eq!(fs::read_to_string(&file).unwrap(), "new");
    }
}
