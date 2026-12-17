//! Safe XDG / OS paths and private `0600` file persistence for Gema Terminal.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use gema_core::GemaError;

/// Resolves the application data directory, honoring `GEMA_DATA_DIR` first.
pub fn resolve_data_dir() -> PathBuf {
    resolve_data_dir_from(
        std::env::var("GEMA_DATA_DIR").ok().as_deref(),
        std::env::var("XDG_DATA_HOME").ok().as_deref(),
        std::env::var("HOME").ok().as_deref(),
        std::env::var("APPDATA").ok().as_deref(),
        std::env::var("USERPROFILE").ok().as_deref(),
    )
}

pub(crate) fn resolve_data_dir_from(
    gema_data_dir: Option<&str>,
    xdg_data_home: Option<&str>,
    home: Option<&str>,
    app_data: Option<&str>,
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
        let base = app_data
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                user_profile
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|p| PathBuf::from(p).join("AppData").join("Roaming"))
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

/// Ensures `path` exists with strict owner-only (`0700`) directory permissions on Unix.
pub fn ensure_private_dir(path: &Path) -> Result<(), GemaError> {
    if path.as_os_str().is_empty() {
        return Err(GemaError::Validation(
            "Directory path cannot be empty".to_string(),
        ));
    }

    fs::create_dir_all(path).map_err(|err| {
        GemaError::Storage(format!(
            "failed to create directory {}: {err}",
            path.display()
        ))
    })?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(|err| {
            GemaError::Storage(format!(
                "failed to restrict permissions on {}: {err}",
                path.display()
            ))
        })?;
    }

    Ok(())
}

/// Resolves the current user's home directory.
pub fn user_home_dir() -> PathBuf {
    std::env::var("HOME")
        .ok()
        .or_else(|| std::env::var("USERPROFILE").ok())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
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

    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);

    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let mut file = options
        .open(path)
        .map_err(|err| GemaError::Storage(format!("failed to open {}: {err}", path.display())))?;
    file.write_all(content.as_bytes())
        .map_err(|err| GemaError::Storage(format!("failed to write {}: {err}", path.display())))?;
    file.flush()
        .map_err(|err| GemaError::Storage(format!("failed to flush {}: {err}", path.display())))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(|err| {
            GemaError::Storage(format!(
                "failed to restrict permissions on {}: {err}",
                path.display()
            ))
        })?;
    }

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

    #[cfg(unix)]
    #[test]
    fn write_private_file_enforces_owner_only_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("nested").join("export.lintas.json");
        write_private_file(&file, "{\"format\":\"lintas\"}").expect("write private");

        let mode = fs::metadata(&file).expect("metadata").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}
