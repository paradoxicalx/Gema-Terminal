//! Strict local filesystem safety policy preventing credential exfiltration,
//! shell/SSH tampering, and executable launches across SFTP actions.

use std::ffi::OsStr;
use std::fs;
use std::path::{Component, Path, PathBuf};

use gema_core::GemaError;

/// Host environment directories used to evaluate local file safety policies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathPolicyContext {
    pub home: PathBuf,
    pub user_data: PathBuf,
}

impl PathPolicyContext {
    pub fn new(home: impl Into<PathBuf>, user_data: impl Into<PathBuf>) -> Self {
        Self {
            home: home.into(),
            user_data: user_data.into(),
        }
    }
}

/// Expands `~` / `~/...` and resolves relative paths against `home`.
pub fn resolve_local_path(raw: &str, home: &Path) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
    {
        return home.join(rest);
    }
    let path = PathBuf::from(trimmed);
    if path.is_absolute() {
        path
    } else {
        home.join(path)
    }
}

/// Resolves symlinks on the nearest existing ancestor so links or uncreated
/// targets cannot evade path checks.
pub fn canonicalize_with_ancestor(path: &Path) -> PathBuf {
    let abs = normalize_lexically(path);
    let mut existing = abs.as_path();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();

    loop {
        if let Ok(real) = fs::canonicalize(existing) {
            let mut out = real;
            for part in tail.into_iter().rev() {
                out.push(part);
            }
            return out;
        }
        let Some(name) = existing.file_name() else {
            return abs;
        };
        let Some(parent) = existing.parent() else {
            return abs;
        };
        tail.push(name.to_os_string());
        existing = parent;
    }
}

fn normalize_lexically(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !matches!(
                    out.components().next_back(),
                    Some(Component::RootDir | Component::Prefix(_)) | None
                ) {
                    out.pop();
                }
            }
            Component::Normal(s) => out.push(s),
        }
    }
    out
}

fn case_fold(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    if cfg!(any(target_os = "windows", target_os = "macos")) {
        raw.to_ascii_lowercase()
    } else {
        raw
    }
}

fn is_inside(dir: &Path, candidate: &Path) -> bool {
    let d = case_fold(dir);
    let c = case_fold(candidate);
    if c == d {
        return true;
    }
    let prefix = if d.ends_with('/') { d } else { format!("{d}/") };
    c.starts_with(&prefix)
}

const CREDENTIAL_DIRS: &[&str] = &[
    ".gnupg",
    ".aws",
    ".kube",
    ".azure",
    ".docker",
    ".password-store",
    ".config/gcloud",
];

const CREDENTIAL_FILES: &[&str] = &[
    ".netrc",
    ".git-credentials",
    ".npmrc",
    ".pypirc",
    ".bash_history",
    ".zsh_history",
    ".python_history",
];

const SHELL_STARTUP_FILES: &[&str] = &[
    ".bashrc",
    ".bash_profile",
    ".bash_login",
    ".bash_logout",
    ".profile",
    ".zshrc",
    ".zprofile",
    ".zshenv",
    ".zlogin",
    ".zlogout",
    ".cshrc",
    ".tcshrc",
    ".kshrc",
    ".xinitrc",
    ".xprofile",
    ".xsession",
    ".pam_environment",
];

const PERSISTENCE_DIRS: &[&str] = &[
    ".config/autostart",
    ".config/systemd/user",
    ".config/fish",
    "Library/LaunchAgents",
    ".local/share/applications",
];

const LAUNCHER_EXTENSIONS: &[&str] = &[
    "desktop", "sh", "bash", "zsh", "command", "bat", "cmd", "com", "exe", "msi", "scr", "ps1",
    "vbs", "vbe", "js", "jse", "wsf", "hta", "jar", "app", "appimage", "run", "bin", "pkg", "dmg",
    "lnk", "url", "reg", "py", "pl", "rb",
];

fn is_private_key_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let stem = lower.strip_suffix("_sk").unwrap_or(&lower);
    matches!(stem, "id_rsa" | "id_dsa" | "id_ecdsa" | "id_ed25519")
}

fn is_ssh_public_file(name: &str) -> bool {
    name.ends_with(".pub") || name.starts_with("known_hosts") || name == "config"
}

fn is_sensitive_system_read_path(folded_path: &str) -> bool {
    if let Some(rest) = folded_path.strip_prefix("/etc/") {
        if rest == "shadow"
            || rest.starts_with("shadow-")
            || rest == "gshadow"
            || rest.starts_with("gshadow-")
            || rest == "sudoers"
            || rest.starts_with("sudoers.d/")
            || rest.starts_with("sudoers-")
        {
            return true;
        }
        if let Some(ssh_file) = rest.strip_prefix("ssh/ssh_host_") {
            if ssh_file.ends_with("_key") && !ssh_file.contains('/') {
                return true;
            }
        }
    }
    if let Some(rest) = folded_path.strip_prefix("/proc/") {
        if let Some((_, tail)) = rest.split_once('/') {
            if matches!(tail, "environ" | "mem" | "maps") {
                return true;
            }
        }
    }
    false
}

fn is_protected_system_write_dir(folded_path: &str) -> bool {
    const ROOTS: &[&str] = &[
        "/etc", "/boot", "/bin", "/sbin", "/usr", "/lib", "/lib64", "/System",
    ];
    for root in ROOTS {
        let folded_root = if cfg!(any(target_os = "windows", target_os = "macos")) {
            root.to_ascii_lowercase()
        } else {
            (*root).to_string()
        };
        if folded_path == folded_root || folded_path.starts_with(&format!("{folded_root}/")) {
            return true;
        }
    }
    folded_path
        .to_ascii_lowercase()
        .contains("/start menu/programs/startup/")
}

fn blocked_error() -> GemaError {
    GemaError::Permission("Access to this path is blocked for safety".to_string())
}

fn canonical_home(ctx: &PathPolicyContext) -> PathBuf {
    canonicalize_with_ancestor(&ctx.home)
}

fn canonical_user_data(ctx: &PathPolicyContext) -> PathBuf {
    canonicalize_with_ancestor(&ctx.user_data)
}

fn is_blocked_for_read(canon: &Path, ctx: &PathPolicyContext) -> bool {
    let home = canonical_home(ctx);
    let user_data = canonical_user_data(ctx);
    let name = canon
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or_default();

    if is_inside(&user_data, canon) {
        return true;
    }
    if is_private_key_name(name) {
        return true;
    }
    if CREDENTIAL_DIRS
        .iter()
        .any(|rel| is_inside(&home.join(rel), canon))
    {
        return true;
    }
    if CREDENTIAL_FILES
        .iter()
        .any(|f| case_fold(canon) == case_fold(&home.join(f)))
    {
        return true;
    }
    if is_inside(&home.join(".ssh"), canon) && !is_ssh_public_file(name) {
        return true;
    }
    if is_sensitive_system_read_path(&case_fold(canon)) {
        return true;
    }
    false
}

fn is_blocked_for_write(canon: &Path, ctx: &PathPolicyContext) -> bool {
    if is_blocked_for_read(canon, ctx) {
        return true;
    }
    let home = canonical_home(ctx);
    let name = canon
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or_default();

    if is_inside(&home.join(".ssh"), canon) {
        return true;
    }
    if canon
        .parent()
        .is_some_and(|p| case_fold(p) == case_fold(&home))
        && SHELL_STARTUP_FILES.contains(&name)
    {
        return true;
    }
    if PERSISTENCE_DIRS
        .iter()
        .any(|rel| is_inside(&home.join(rel), canon))
    {
        return true;
    }
    if canon
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|ext| ext.eq_ignore_ascii_case("desktop"))
    {
        return true;
    }
    if is_protected_system_write_dir(&case_fold(canon)) {
        return true;
    }
    false
}

/// Validates that `path` may be read/uploaded locally, returning its canonical path.
pub fn assert_local_read_allowed(
    path: &Path,
    ctx: &PathPolicyContext,
) -> Result<PathBuf, GemaError> {
    let resolved = resolve_local_path(&path.to_string_lossy(), &ctx.home);
    let canon = canonicalize_with_ancestor(&resolved);
    if is_blocked_for_read(&canon, ctx) {
        return Err(blocked_error());
    }
    Ok(canon)
}

/// Validates that `path` may be written/downloaded/modified locally, returning its canonical path.
pub fn assert_local_write_allowed(
    path: &Path,
    ctx: &PathPolicyContext,
) -> Result<PathBuf, GemaError> {
    let resolved = resolve_local_path(&path.to_string_lossy(), &ctx.home);
    let canon = canonicalize_with_ancestor(&resolved);
    if is_blocked_for_write(&canon, ctx) {
        return Err(blocked_error());
    }
    Ok(canon)
}

/// Validates that `path` may be opened/previewed safely, returning its canonical path.
pub fn assert_local_open_allowed(
    path: &Path,
    ctx: &PathPolicyContext,
) -> Result<PathBuf, GemaError> {
    let resolved = resolve_local_path(&path.to_string_lossy(), &ctx.home);
    let canon = canonicalize_with_ancestor(&resolved);
    let user_data = canonical_user_data(ctx);
    if is_inside(&user_data, &canon) {
        return Err(blocked_error());
    }
    if canon
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|ext| LAUNCHER_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
    {
        return Err(blocked_error());
    }
    if is_blocked_for_read(&canon, ctx) {
        return Err(blocked_error());
    }
    Ok(canon)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn enforces_read_write_open_policy_and_symlink_escape_prevention() {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = dir.path().join("home");
        let user_data = dir.path().join("userdata");
        let ssh_dir = home.join(".ssh");
        let docs = home.join("docs");
        fs::create_dir_all(&ssh_dir).unwrap();
        fs::create_dir_all(&docs).unwrap();
        fs::create_dir_all(&user_data).unwrap();

        fs::write(ssh_dir.join("id_ed25519"), "SECRET").unwrap();
        fs::write(ssh_dir.join("id_ed25519.pub"), "ssh-ed25519 AAAA").unwrap();
        fs::write(home.join(".bashrc"), "export PATH=$PATH").unwrap();
        fs::write(user_data.join("vault.db"), "sqlite").unwrap();
        fs::write(docs.join("notes.txt"), "hello").unwrap();
        fs::write(docs.join("deploy.sh"), "#!/bin/sh").unwrap();

        let ctx = PathPolicyContext::new(&home, &user_data);

        // Private keys, vault DB, and credential dirs blocked on read/write.
        assert!(assert_local_read_allowed(&ssh_dir.join("id_ed25519"), &ctx).is_err());
        assert!(assert_local_read_allowed(&user_data.join("vault.db"), &ctx).is_err());
        assert!(assert_local_read_allowed(&home.join(".aws/credentials"), &ctx).is_err());

        // Public key is readable, never writable.
        assert!(assert_local_read_allowed(&ssh_dir.join("id_ed25519.pub"), &ctx).is_ok());
        assert!(assert_local_write_allowed(&ssh_dir.join("id_ed25519.pub"), &ctx).is_err());

        // Shell startup files blocked on write even if non-existent yet.
        assert!(assert_local_write_allowed(&home.join(".bashrc"), &ctx).is_err());
        assert!(assert_local_write_allowed(&home.join(".zshrc"), &ctx).is_err());
        assert!(assert_local_write_allowed(&docs.join("evil.desktop"), &ctx).is_err());

        // Launcher extensions blocked on open, normal text allowed.
        assert!(assert_local_open_allowed(&docs.join("deploy.sh"), &ctx).is_err());
        assert!(assert_local_open_allowed(&docs.join("notes.txt"), &ctx).is_ok());
        assert!(assert_local_write_allowed(&docs.join("new_file.txt"), &ctx).is_ok());

        // Symlink inside docs pointing to private key must fail closed.
        #[cfg(unix)]
        {
            let link = docs.join("innocent_alias.txt");
            std::os::unix::fs::symlink(ssh_dir.join("id_ed25519"), &link).unwrap();
            assert!(assert_local_read_allowed(&link, &ctx).is_err());
        }
    }
}
