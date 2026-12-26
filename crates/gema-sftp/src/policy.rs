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
    /// Another folder that some programs use as home, see [`Self::with_other_home`].
    other_home: Option<PathBuf>,
}

impl PathPolicyContext {
    pub fn new(home: impl Into<PathBuf>, user_data: impl Into<PathBuf>) -> Self {
        Self {
            home: home.into(),
            user_data: user_data.into(),
            other_home: None,
        }
    }

    /// Protects the keys and startup files in a second home folder as well.
    #[must_use]
    pub fn with_other_home(mut self, other_home: Option<PathBuf>) -> Self {
        self.other_home = other_home;
        self
    }
}

/// Expands `~` / `~/...` in typed text and resolves relative paths against `home`.
pub fn resolve_local_path(raw: &str, home: &Path) -> PathBuf {
    resolve_exact(raw.trim(), home)
}

/// Like [`resolve_local_path`], for a path that is not typed: spaces around it
/// are part of the name.
fn resolve_exact(raw: &str, home: &Path) -> PathBuf {
    if raw.is_empty() || raw == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        // `join` would drop `home` for a rest that starts at a root.
        return home.join(rest.trim_start_matches(['/', '\\']));
    }
    let path = PathBuf::from(raw);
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

/// Whether a link on the way to `path` cannot be followed.
fn has_broken_link(path: &Path) -> bool {
    normalize_lexically(path)
        .ancestors()
        .take_while(|p| fs::canonicalize(p).is_err())
        .any(|p| fs::symlink_metadata(p).is_ok_and(|meta| meta.is_symlink()))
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

/// The system whose rules apply. A parameter, so that the rules of every system
/// are tested on every system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Os {
    Linux,
    Mac,
    Windows,
}

impl Os {
    pub(crate) fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::Mac
        } else {
            Self::Linux
        }
    }
}

/// Removes the `\\?\` that Windows puts in front of resolved paths.
pub(crate) fn plain_windows_path(path: &str) -> String {
    if let Some(share) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{share}")
    } else {
        path.strip_prefix(r"\\?\").unwrap_or(path).to_string()
    }
}

/// The form of a path that the rules compare: `/` between names, and one case
/// where the system ignores it.
pub(crate) fn rule_form(path: &str, os: Os) -> String {
    match os {
        Os::Linux => path.to_string(),
        Os::Mac => {
            let path = fold_mac_case(path);
            // The same files have a second name on the data volume.
            let path = after_dir(&path, "/system/volumes/data").unwrap_or(&path);
            // `/etc` is a link to this directory.
            match after_dir(path, "/private/etc") {
                Some(rest) => format!("/etc{rest}"),
                None => path.to_string(),
            }
        }
        Os::Windows => plain_windows_path(path).replace('\\', "/").to_lowercase(),
    }
}

/// Lower case, plus the letters that the macOS disk treats as equal to ASCII ones.
fn fold_mac_case(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for c in path.chars().flat_map(char::to_lowercase) {
        match c {
            'ſ' => out.push('s'),
            'ß' => out.push_str("ss"),
            'ﬀ' => out.push_str("ff"),
            'ﬁ' => out.push_str("fi"),
            'ﬂ' => out.push_str("fl"),
            'ﬃ' => out.push_str("ffi"),
            'ﬄ' => out.push_str("ffl"),
            'ﬅ' | 'ﬆ' => out.push_str("st"),
            // Older disks ignore these invisible characters.
            '\u{200c}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{206a}'..='\u{206f}'
            | '\u{feff}' => {}
            _ => out.push(c),
        }
    }
    out
}

/// Whether `path` is `dir` or in it. Both are in [`rule_form`].
fn is_inside(dir: &str, path: &str) -> bool {
    after_dir(path, dir.trim_end_matches('/')).is_some()
}

/// What follows `dir` in `path`: nothing, or `/` and more.
fn after_dir<'a>(path: &'a str, dir: &str) -> Option<&'a str> {
    path.strip_prefix(dir)
        .filter(|rest| rest.is_empty() || rest.starts_with('/'))
}

const NETWORK_PATH: &str = "Network and device paths are blocked for safety";
const HIDDEN_TARGET: &str = "This path is not a plain file or folder name";

/// Why a path typed on Windows must not be used at all. Looks only at the text:
/// just opening a network path can send the user's login to that server.
pub(crate) fn windows_refusal(raw: &str, home: &str) -> Option<&'static str> {
    let path = raw.trim_start().replace('\\', "/");
    if path.starts_with("//") || path.starts_with("/??/") {
        let device = path.starts_with("//?/") || path.starts_with("//./");
        let in_home = is_inside(
            &rule_form(home, Os::Windows),
            &rule_form(&path, Os::Windows),
        );
        if device || !in_home || path.split('/').any(|name| name == "..") {
            return Some(NETWORK_PATH);
        }
    }
    let bytes = path.as_bytes();
    let names = if bytes.get(1) == Some(&b':') && bytes[0].is_ascii_alphabetic() {
        // `C:name` depends on the current folder of that drive.
        if bytes.get(2) != Some(&b'/') {
            return Some(HIDDEN_TARGET);
        }
        &path[3..]
    } else {
        &path
    };
    names
        .split('/')
        .any(|name| {
            // Windows drops dots and spaces at the end, and `:` names a hidden stream.
            !matches!(name, "." | "..")
                && (name.contains(':') || name.ends_with(['.', ' ']) || is_device_name(name))
        })
        .then_some(HIDDEN_TARGET)
}

/// Names such as `NUL` and `COM1.txt`, which open a device in every folder.
fn is_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default();
    let stem = stem.trim_end().to_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    let number = stem.strip_prefix("COM").or(stem.strip_prefix("LPT"));
    number.is_some_and(|n| {
        let mut chars = n.chars();
        chars
            .next()
            .is_some_and(|c| c.is_ascii_digit() || "¹²³".contains(c))
            && chars.next().is_none()
    })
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

/// Folders in `AppData` where Windows and command line tools keep secrets.
const APP_DATA_SECRETS: &[&str] = &[
    "microsoft/credentials",
    "microsoft/protect",
    "microsoft/crypto",
    "microsoft/vault",
    "gcloud",
    "github cli",
];

const WINDOWS_SYSTEM_DIRS: &[&str] = &[
    "windows",
    "program files",
    "program files (x86)",
    "programdata",
];

fn is_sensitive_system_read_path(path: &str, os: Os) -> bool {
    if os == Os::Windows {
        return without_drive(path).is_some_and(|p| is_inside("windows/system32/config", p))
            || path.split_once("/appdata/").is_some_and(|(_, rest)| {
                rest.split_once('/').is_some_and(|(kind, rest)| {
                    matches!(kind, "roaming" | "local" | "locallow")
                        && APP_DATA_SECRETS.iter().any(|dir| is_inside(dir, rest))
                })
            });
    }
    if let Some(rest) = path.strip_prefix("/etc/") {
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
    if let Some(rest) = path.strip_prefix("/proc/") {
        if let Some((_, tail)) = rest.split_once('/') {
            if matches!(tail, "environ" | "mem" | "maps") {
                return true;
            }
        }
    }
    false
}

/// What follows `c:/`, for any drive.
fn without_drive(path: &str) -> Option<&str> {
    let (drive, rest) = path.split_once(":/")?;
    (drive.len() == 1).then_some(rest)
}

fn is_protected_system_write_path(path: &str, os: Os) -> bool {
    if path
        .to_ascii_lowercase()
        .contains("/start menu/programs/startup/")
    {
        return true;
    }
    if os == Os::Windows {
        let in_system_dir = without_drive(path)
            .is_some_and(|p| WINDOWS_SYSTEM_DIRS.iter().any(|dir| is_inside(dir, p)));
        // Runs whenever PowerShell starts. Its folder can be redirected.
        let is_profile = path.ends_with("profile.ps1")
            && path
                .split('/')
                .any(|dir| matches!(dir, "powershell" | "windowspowershell"));
        return in_system_dir || is_profile;
    }
    let dirs: &[&str] = if os == Os::Mac {
        &["/library/launchagents", "/library/launchdaemons", "/system"]
    } else {
        &["/System"]
    };
    ["/etc", "/boot", "/bin", "/sbin", "/usr", "/lib", "/lib64"]
        .iter()
        .chain(dirs)
        .any(|dir| is_inside(dir, path))
}

/// The rules for one user, in the form of [`rule_form`].
struct Rules {
    homes: Vec<String>,
    user_data: String,
    os: Os,
}

impl Rules {
    fn new(homes: &[&str], user_data: &str, os: Os) -> Self {
        Self {
            homes: homes
                .iter()
                .map(|home| rule_form(home, os).trim_end_matches('/').to_string())
                .collect(),
            user_data: rule_form(user_data, os),
            os,
        }
    }

    fn in_home(&self, path: &str, names: &[&str]) -> bool {
        self.homes
            .iter()
            .filter_map(|home| after_dir(path, home)?.strip_prefix('/'))
            .any(|rest| {
                names
                    .iter()
                    .any(|name| is_inside(&rule_form(name, self.os), rest))
            })
    }

    fn blocks_read(&self, path: &str) -> bool {
        let path = &rule_form(path, self.os);
        let name = path.rsplit('/').next().unwrap_or_default();
        is_inside(&self.user_data, path)
            || is_private_key_name(name)
            || self.in_home(path, CREDENTIAL_DIRS)
            || self.in_home(path, CREDENTIAL_FILES)
            || (self.in_home(path, &[".ssh"]) && !is_ssh_public_file(name))
            || (self.os == Os::Mac && self.in_home(path, &["Library/Keychains"]))
            || is_sensitive_system_read_path(path, self.os)
    }

    fn blocks_write(&self, path: &str) -> bool {
        if self.blocks_read(path) {
            return true;
        }
        let path = &rule_form(path, self.os);
        self.in_home(path, &[".ssh"])
            || self.in_home(path, SHELL_STARTUP_FILES)
            || self.in_home(path, PERSISTENCE_DIRS)
            || path.to_ascii_lowercase().ends_with(".desktop")
            || is_protected_system_write_path(path, self.os)
    }
}

fn blocked_error() -> GemaError {
    GemaError::Permission("Access to this path is blocked for safety".to_string())
}

/// A path after links are followed.
pub(crate) struct Resolved {
    /// The path to use.
    pub path: PathBuf,
    /// Every name the file is known by. The rules must allow all of them.
    names: Vec<String>,
}

/// Resolves `path` against `home`. Refuses paths that must not be touched at all
/// before the file system sees them.
pub(crate) fn resolve_checked(path: &Path, home: &Path) -> Result<Resolved, GemaError> {
    let typed = absolute_checked(path, home)?;
    resolve_links(&typed)
}

/// The absolute form of `path`, if its text may be used at all.
fn absolute_checked(path: &Path, home: &Path) -> Result<PathBuf, GemaError> {
    let raw = path.to_string_lossy();
    let typed = resolve_exact(&raw, home);
    if Os::current() == Os::Windows {
        // Both, because joining with `home` can change what the text means.
        let home = home.to_string_lossy();
        let refusal = windows_refusal(&raw, &home)
            .or_else(|| windows_refusal(&typed.to_string_lossy(), &home));
        if let Some(reason) = refusal {
            return Err(GemaError::Permission(reason.to_string()));
        }
    }
    Ok(typed)
}

fn resolve_links(typed: &Path) -> Result<Resolved, GemaError> {
    // Nobody can check where such a link leads, but writing to it creates that file.
    if has_broken_link(typed) {
        return Err(GemaError::Permission(
            "This path contains a link to something that does not exist".to_string(),
        ));
    }
    let canon = canonicalize_with_ancestor(typed);
    if Os::current() != Os::Windows {
        let names = vec![canon.to_string_lossy().into_owned()];
        return Ok(Resolved { path: canon, names });
    }
    let plain = plain_windows_path(&canon.to_string_lossy());
    let typed = normalize_lexically(typed);
    // A drive letter for a network folder resolves to `\\server\share`, which
    // would be refused when it comes back from the interface.
    if plain.starts_with(r"\\") && !typed.to_string_lossy().starts_with(r"\\") {
        let names = vec![plain, typed.to_string_lossy().into_owned()];
        return Ok(Resolved { path: typed, names });
    }
    Ok(Resolved {
        path: PathBuf::from(&plain),
        names: vec![plain],
    })
}

fn rules(ctx: &PathPolicyContext) -> Rules {
    let mut homes = vec![canonicalize_with_ancestor(&ctx.home)];
    if let Some(other) = &ctx.other_home {
        // Resolving a network path would contact that server on every check.
        let network = Os::current() == Os::Windows
            && rule_form(&other.to_string_lossy(), Os::Windows).starts_with("//");
        homes.push(if network {
            other.clone()
        } else {
            canonicalize_with_ancestor(other)
        });
    }
    let homes: Vec<_> = homes.iter().map(|home| home.to_string_lossy()).collect();
    let homes: Vec<&str> = homes.iter().map(AsRef::as_ref).collect();
    Rules::new(
        &homes,
        &canonicalize_with_ancestor(&ctx.user_data).to_string_lossy(),
        Os::current(),
    )
}

/// Checks a path that is about to be deleted, renamed or replaced. Unlike the
/// other checks this does not follow a link at the end of the path, because
/// these actions change the link and not what it leads to.
pub(crate) fn assert_local_entry_allowed(
    path: &Path,
    ctx: &PathPolicyContext,
) -> Result<PathBuf, GemaError> {
    let entry = normalize_lexically(&absolute_checked(path, &ctx.home)?);
    let is_link = fs::symlink_metadata(&entry).is_ok_and(|meta| meta.is_symlink());
    let (true, Some(parent), Some(name)) = (is_link, entry.parent(), entry.file_name()) else {
        return assert_local_write_allowed(path, ctx);
    };
    let parent = resolve_links(parent)?;
    let rules = rules(ctx);
    let name_text = name.to_string_lossy();
    if parent
        .names
        .iter()
        .any(|dir| rules.blocks_write(&format!("{}/{name_text}", dir.trim_end_matches('/'))))
    {
        return Err(blocked_error());
    }
    Ok(parent.path.join(name))
}

/// Validates that `path` may be read/uploaded locally, returning its canonical path.
pub fn assert_local_read_allowed(
    path: &Path,
    ctx: &PathPolicyContext,
) -> Result<PathBuf, GemaError> {
    let resolved = resolve_checked(path, &ctx.home)?;
    let rules = rules(ctx);
    if resolved.names.iter().any(|name| rules.blocks_read(name)) {
        return Err(blocked_error());
    }
    Ok(resolved.path)
}

/// Validates that `path` may be written/downloaded/modified locally, returning its canonical path.
pub fn assert_local_write_allowed(
    path: &Path,
    ctx: &PathPolicyContext,
) -> Result<PathBuf, GemaError> {
    let resolved = resolve_checked(path, &ctx.home)?;
    let rules = rules(ctx);
    if resolved.names.iter().any(|name| rules.blocks_write(name)) {
        return Err(blocked_error());
    }
    Ok(resolved.path)
}

/// Validates that `path` may be opened/previewed safely, returning its canonical path.
pub fn assert_local_open_allowed(
    path: &Path,
    ctx: &PathPolicyContext,
) -> Result<PathBuf, GemaError> {
    let path = assert_local_read_allowed(path, ctx)?;
    if path
        .extension()
        .and_then(OsStr::to_str)
        .is_some_and(|ext| LAUNCHER_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
    {
        return Err(blocked_error());
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const MAC: Os = Os::Mac;
    const WIN: Os = Os::Windows;

    fn blocked(path: &str, os: Os) -> (bool, bool) {
        let (home, user_data) = match os {
            Os::Windows => (r"\\?\C:\Users\u", r"\\?\D:\gema-data"),
            Os::Mac => (
                "/Users/u",
                "/Users/u/Library/Application Support/gema-terminal",
            ),
            Os::Linux => ("/home/u", "/home/u/.local/share/gema-terminal"),
        };
        let rules = Rules::new(&[home], user_data, os);
        (rules.blocks_read(path), rules.blocks_write(path))
    }

    #[test]
    fn a_second_home_folder_is_protected_too() {
        let temp = tempfile::tempdir().unwrap();
        let [home, other] = ["home", "other"].map(|name| temp.path().join(name));
        for dir in [&home, &other] {
            fs::create_dir_all(dir.join(".ssh")).unwrap();
        }
        let ctx = PathPolicyContext::new(&home, temp.path().join("data"))
            .with_other_home(Some(other.clone()));
        for dir in [&home, &other] {
            assert!(assert_local_read_allowed(&dir.join(".ssh/key"), &ctx).is_err());
            assert!(assert_local_write_allowed(&dir.join(".bashrc"), &ctx).is_err());
            assert!(assert_local_write_allowed(&dir.join("notes"), &ctx).is_ok());
        }
    }

    #[test]
    fn system_and_credential_paths_are_protected_on_each_system() {
        let none = (true, true);
        let read_only = (false, true);
        let free = (false, false);
        for (os, path, expected) in [
            (Os::Linux, "/etc/shadow", none),
            (Os::Linux, "/etc/hosts", read_only),
            (Os::Linux, "/home/u/.BASHRC", free),
            (MAC, "/private/etc/sudoers", none),
            (MAC, "/private/etc/ssh/ssh_host_rsa_key", none),
            (MAC, "/private/etc/hosts", read_only),
            (MAC, "/Library/LaunchDaemons/x.plist", read_only),
            (MAC, "/Library/LaunchAgents/x.plist", read_only),
            (MAC, "/Users/u/.ZSHRC", read_only),
            // The disk treats these as `.zshenv` and `.config/fish/x`.
            (MAC, "/Users/u/.z\u{17f}henv", read_only),
            (MAC, "/Users/u/.con\u{fb01}g/fish/x", read_only),
            (MAC, "/Users/u/.\u{df}h/id_x", none),
            (MAC, "/Users/u/.\u{1e9e}h/config", read_only),
            // Older Mac disks ignore invisible characters.
            (MAC, "/Users/u/.s\u{200c}sh/id_x", none),
            (MAC, "/Users/u/Library/Keychains/login.keychain-db", none),
            (MAC, "/Users/u/Documents/notes.txt", free),
            (MAC, "/System/Volumes/Data/Users/u/.aws/credentials", none),
            (MAC, "/System/Volumes/Data/private/etc/sudoers", none),
            (
                MAC,
                "/System/Volumes/Data/Users/u/Library/Application Support/gema-terminal/vault.db",
                none,
            ),
            (MAC, "/System/Volumes/Data/Users/u/Documents/a.txt", free),
            (
                WIN,
                r"C:\Users\u\AppData\Roaming\Microsoft\Credentials\X",
                none,
            ),
            (
                WIN,
                r"\\?\C:\Users\u\AppData\Local\Microsoft\Credentials\X",
                none,
            ),
            (WIN, r"C:\Users\u\AppData\Roaming\Microsoft\Protect\X", none),
            (WIN, r"C:\Users\u\AppData\Roaming\Microsoft\Crypto\X", none),
            (WIN, r"C:\Users\u\AppData\Local\Microsoft\Vault\X", none),
            (WIN, r"C:\Users\u\AppData\Roaming\gcloud\x", none),
            (
                WIN,
                r"C:\Users\u\AppData\Roaming\GitHub CLI\hosts.yml",
                none,
            ),
            (WIN, r"C:\Windows\System32\config\SAM", none),
            (WIN, r"C:\Users\u\.SSH\id_ed25519", none),
            (WIN, r"D:\gema-data\vault.db", none),
            (WIN, r"C:\Windows\x.txt", read_only),
            (WIN, r"C:\Program Files\x", read_only),
            (WIN, r"C:\Program Files (x86)\x", read_only),
            (WIN, r"C:\ProgramData\x", read_only),
            (
                WIN,
                r"C:\Users\u\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup\x.txt",
                read_only,
            ),
            (
                WIN,
                r"C:\Users\u\Documents\PowerShell\Microsoft.PowerShell_profile.ps1",
                read_only,
            ),
            (
                WIN,
                r"C:\Users\u\OneDrive\Documents\WindowsPowerShell\profile.ps1",
                read_only,
            ),
            (WIN, r"C:\Users\u\Documents\notes.txt", free),
            (WIN, r"D:\work\a.txt", free),
            (WIN, r"D:\work\windows\a.txt", free),
        ] {
            assert_eq!(blocked(path, os), expected, "{path}");
        }
    }

    #[test]
    fn windows_paths_that_hide_their_target_are_refused() {
        for path in [
            r"\\server\share\x",
            "//server/share",
            r"\/server\share",
            r"\\?\C:\x",
            r"\\?\UNC\server\share",
            r"\\.\COM1",
            r"\??\C:\x",
            "C:file",
            r"C:\a\id_rsa::$DATA",
            r"C:\a\.bashrc.",
            r"C:\a \b",
            "C:/a/.zshrc ",
            r"C:\a\NUL",
            r"C:\a\com1.txt",
            r"notes\x:y",
            r"\\srv\home\user2\x",
            r"\\srv\home\u\..\user2\x",
        ] {
            assert!(windows_refusal(path, r"\\srv\home\u").is_some(), "{path}");
        }
        for path in [
            r"C:\a\b.txt",
            "C:/a/../b",
            r"C:\",
            r"Z:\x",
            r"~\x",
            "~",
            "",
            "notes/a.txt",
            r"..\x",
            r"C:\a\console.txt",
            r"\\srv\home\u\x",
            r"\\SRV\home\u",
        ] {
            assert_eq!(windows_refusal(path, r"\\srv\home\u"), None, "{path}");
        }
    }

    #[test]
    fn a_path_after_the_tilde_stays_in_home() {
        let home = Path::new(if cfg!(windows) {
            r"C:\Users\u"
        } else {
            "/home/u"
        });
        for path in ["~/x", "~//x", "~///x", r"~\x", r"~\\x", r"~\/\x"] {
            assert_eq!(resolve_local_path(path, home), home.join("x"), "{path}");
        }
        assert_eq!(resolve_local_path("~//", home), home);
    }

    /// Joining can replace the start of a path, so the result is checked too.
    #[cfg(windows)]
    #[test]
    fn network_paths_are_refused_after_joining() {
        let home = Path::new(r"C:\Users\u");
        for path in [r"\\server\share\x", r"\\.\COM1", "//server/share", r"C:x"] {
            assert!(resolve_checked(Path::new(path), home).is_err(), "{path}");
        }
        for path in [r"~\\\server\share", "~///server/share", r"~\\\.\x"] {
            if let Ok(resolved) = resolve_checked(Path::new(path), home) {
                assert!(resolved.path.starts_with(home), "{path}");
            }
        }
    }

    #[test]
    fn returned_paths_have_no_device_prefix() {
        assert_eq!(plain_windows_path(r"\\?\C:\a\b"), r"C:\a\b");
        assert_eq!(plain_windows_path(r"\\?\UNC\srv\s\x"), r"\\srv\s\x");
        assert_eq!(plain_windows_path(r"C:\a"), r"C:\a");
    }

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
