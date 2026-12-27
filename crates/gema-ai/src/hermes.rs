//! Local Hermes Agent discovery, read-only SQLite session inspection, and CLI launcher mapping.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use gema_core::GemaError;
use regex::Regex;
use rusqlite::{Connection, OpenFlags};

/// How to install Hermes Agent, as its own documentation describes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HermesInstall {
    pub hint: &'static str,
    pub command: &'static str,
}

pub fn hermes_install(is_windows: bool) -> HermesInstall {
    if is_windows {
        HermesInstall {
            hint: "Run this command in PowerShell. It does not work in Command Prompt.",
            command: "iex (irm https://hermesagent.com/install.ps1)",
        }
    } else {
        HermesInstall {
            hint: "Run this command in a terminal.",
            command: "curl -fsSL https://hermesagent.com/install.sh | bash",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HermesStatus {
    pub installed: bool,
    pub binary_path: Option<PathBuf>,
    pub home_dir: Option<PathBuf>,
    pub version: Option<String>,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub gateway_running: bool,
    pub gateway_pid: Option<u32>,
    pub active_sessions_count: usize,
    pub skills_count: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HermesSession {
    pub id: String,
    pub title: String,
    pub model: Option<String>,
    pub started_at: f64,
    pub ended_at: Option<f64>,
    pub message_count: usize,
    pub tool_call_count: usize,
    pub cwd: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HermesLaunchMode {
    Tui,
    Cli,
    Continue,
    Resume,
    Chat,
    Console,
    Doctor,
    Setup,
}

impl HermesLaunchMode {
    pub fn cli_args(self, session_id: Option<&str>) -> Vec<String> {
        match self {
            Self::Tui => vec!["--tui".to_string()],
            Self::Cli => vec!["--cli".to_string()],
            Self::Continue => vec!["-c".to_string()],
            Self::Resume => {
                vec!["--resume".to_string(), session_id.unwrap_or("").to_string()]
            }
            Self::Chat => vec!["chat".to_string()],
            Self::Console => vec!["console".to_string()],
            Self::Doctor => vec!["doctor".to_string()],
            Self::Setup => vec!["setup".to_string()],
        }
    }

    pub fn tab_title(self, session_title: Option<&str>, session_id: Option<&str>) -> String {
        match self {
            Self::Tui => "Hermes TUI".to_string(),
            Self::Cli => "Hermes CLI".to_string(),
            Self::Continue => "Hermes (Recent)".to_string(),
            Self::Resume => match session_title.filter(|t| !t.trim().is_empty()) {
                Some(t) => format!("Hermes: {t}"),
                None => format!("Hermes ({})", session_id.unwrap_or("session")),
            },
            Self::Chat => "Hermes Chat".to_string(),
            Self::Console => "Hermes Console".to_string(),
            Self::Doctor => "Hermes Doctor".to_string(),
            Self::Setup => "Hermes Setup".to_string(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct HermesService {
    pub binary_path_override: Option<PathBuf>,
    pub home_dir_override: Option<PathBuf>,
}

impl HermesService {
    pub fn with_overrides(binary: Option<PathBuf>, home_dir: Option<PathBuf>) -> Self {
        Self {
            binary_path_override: binary,
            home_dir_override: home_dir,
        }
    }

    pub fn find_binary(&self) -> Option<PathBuf> {
        if let Some(ref custom) = self.binary_path_override {
            return custom.is_file().then(|| custom.clone());
        }

        let lookup = if cfg!(windows) { "where" } else { "which" };
        if let Ok(out) = background_command(lookup).arg("hermes").output() {
            if out.status.success() {
                if let Some(first) = String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .map(str::trim)
                    .find(|l| !l.is_empty())
                {
                    let path = PathBuf::from(first);
                    if path.is_file() {
                        return Some(path);
                    }
                }
            }
        }

        let mut candidates = Vec::new();
        if cfg!(windows) {
            candidates.extend(
                windows_data_dir()
                    .iter()
                    .flat_map(windows_binary_candidates),
            );
        }
        if let Some(home) = default_user_home() {
            candidates.push(home.join(".local/bin/hermes"));
            candidates.push(home.join("bin/hermes"));
        }
        candidates.push(PathBuf::from("/usr/local/bin/hermes"));
        candidates.push(PathBuf::from("/usr/bin/hermes"));
        candidates.push(PathBuf::from("/snap/bin/hermes"));

        candidates.into_iter().find(|p| p.is_file())
    }

    pub fn get_home_dir(&self) -> Option<PathBuf> {
        if let Some(ref custom) = self.home_dir_override {
            return custom.is_dir().then(|| custom.clone());
        }
        let native = windows_data_dir().filter(|_| cfg!(windows));
        let shared = default_user_home().map(|home| home.join(".hermes"));
        native.into_iter().chain(shared).find(|dir| dir.is_dir())
    }

    pub fn get_status(&self) -> HermesStatus {
        let binary_path = self.find_binary();
        let home_dir = self.get_home_dir();
        if binary_path.is_none() && home_dir.is_none() {
            return HermesStatus::default();
        }

        let version = binary_path.as_deref().and_then(query_binary_version);
        let (model, provider) = home_dir
            .as_deref()
            .map(parse_config_yaml)
            .unwrap_or((None, None));
        let (gateway_running, gateway_pid) = home_dir
            .as_deref()
            .map(check_gateway_pid)
            .unwrap_or((false, None));
        let active_sessions_count = home_dir.as_deref().map(count_active_sessions).unwrap_or(0);
        let skills_count = self.list_skills().len();

        HermesStatus {
            installed: true,
            binary_path,
            home_dir,
            version,
            model,
            provider,
            gateway_running,
            gateway_pid,
            active_sessions_count,
            skills_count,
        }
    }

    pub fn list_sessions(&self, limit: usize) -> Vec<HermesSession> {
        let Some(home_dir) = self.get_home_dir() else {
            return Vec::new();
        };
        let db_path = home_dir.join("state.db");
        if db_path.is_file() {
            if let Ok(conn) = Connection::open_with_flags(
                &db_path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            ) {
                if let Ok(mut stmt) = conn.prepare(
                    "SELECT id, title, model, started_at, ended_at, message_count, tool_call_count, cwd \
                     FROM sessions WHERE archived = 0 ORDER BY started_at DESC LIMIT ?1",
                ) {
                    if let Ok(rows) = stmt.query_map([limit as i64], |r| {
                        let id: String = r.get(0)?;
                        let title: Option<String> = r.get(1)?;
                        let model: Option<String> = r.get(2)?;
                        let started_at: f64 = r.get(3).unwrap_or(0.0);
                        let ended_at: Option<f64> = r.get(4).ok().flatten();
                        let message_count: i64 = r.get(5).unwrap_or(0);
                        let tool_call_count: i64 = r.get(6).unwrap_or(0);
                        let cwd: Option<String> = r.get(7)?;
                        Ok(HermesSession {
                            title: title
                                .filter(|t| !t.trim().is_empty())
                                .unwrap_or_else(|| id.clone()),
                            id,
                            model: model.filter(|m| !m.trim().is_empty()),
                            started_at,
                            ended_at,
                            message_count: usize::try_from(message_count).unwrap_or(0),
                            tool_call_count: usize::try_from(tool_call_count).unwrap_or(0),
                            cwd: cwd.filter(|c| !c.trim().is_empty()),
                        })
                    }) {
                        return rows.flatten().collect();
                    }
                }
            }
        }
        Vec::new()
    }

    pub fn list_skills(&self) -> Vec<String> {
        let Some(home_dir) = self.get_home_dir() else {
            return Vec::new();
        };
        let skills_dir = home_dir.join("skills");
        let Ok(entries) = fs::read_dir(skills_dir) else {
            return Vec::new();
        };
        let mut out: Vec<String> = entries
            .flatten()
            .filter_map(|e| {
                let is_dir = e.file_type().ok().is_some_and(|ft| ft.is_dir());
                if !is_dir {
                    return None;
                }
                let name = e.file_name().to_string_lossy().to_string();
                (!name.starts_with('.')).then_some(name)
            })
            .collect();
        out.sort();
        out
    }

    pub fn delete_session(&self, session_id: &str) -> Result<(), GemaError> {
        let trimmed = session_id.trim();
        if trimmed.is_empty()
            || trimmed.starts_with('-')
            || !trimmed
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        {
            return Err(GemaError::Validation(
                "Invalid Hermes session identifier".to_string(),
            ));
        }

        let bin = self.find_binary().ok_or_else(|| {
            GemaError::NotFound("Hermes binary not found on this machine".to_string())
        })?;
        let out = background_command(bin)
            .args(["sessions", "delete", "--yes", trimmed])
            .output()
            .map_err(|err| GemaError::Io(format!("failed to execute hermes delete: {err}")))?;
        if !out.status.success() {
            let err_msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(GemaError::Io(if err_msg.is_empty() {
                format!("hermes delete exited with {}", out.status)
            } else {
                err_msg
            }));
        }
        Ok(())
    }
}

/// A command that opens no console window of its own on Windows, where Gema has
/// none that it could share.
fn background_command(program: impl AsRef<OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// Where the Windows installer puts both the program and its data.
fn windows_data_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("hermes"))
}

/// The launcher is a `.exe`, or a `.cmd` when the installer could not build one.
fn windows_binary_candidates(data_dir: impl AsRef<Path>) -> impl Iterator<Item = PathBuf> {
    let bin = data_dir.as_ref().join("bin");
    ["hermes.exe", "hermes.cmd"]
        .map(|name| bin.join(name))
        .into_iter()
}

fn default_user_home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

fn query_binary_version(bin: &Path) -> Option<String> {
    let out = background_command(bin).arg("--version").output().ok()?;
    let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if raw.is_empty() {
        return None;
    }
    let ver_re = Regex::new(r"v?\d+\.\d+(?:\.\d+)?").ok()?;
    if let Some(m) = ver_re.find(&raw) {
        Some(m.as_str().to_string())
    } else {
        raw.lines().next().map(|l| l.trim().to_string())
    }
}

fn parse_config_yaml(home_dir: &Path) -> (Option<String>, Option<String>) {
    let cfg_path = home_dir.join("config.yaml");
    let Ok(content) = fs::read_to_string(cfg_path) else {
        return (None, None);
    };
    let model_re =
        Regex::new(r"(?m)model:\s*\r?\n(?:\s+.*\r?\n)*?\s+(?:default|name):\s*([^\s#]+)").ok();
    let provider_re = Regex::new(r"(?m)^\s*provider:\s*([^\s#]+)").ok();
    let model = model_re
        .and_then(|re| re.captures(&content))
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().trim().to_string());
    let provider = provider_re
        .and_then(|re| re.captures(&content))
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().trim().to_string());
    (model, provider)
}

fn check_gateway_pid(home_dir: &Path) -> (bool, Option<u32>) {
    let pid_path = home_dir.join("gateway.pid");
    let Ok(raw) = fs::read_to_string(pid_path) else {
        return (false, None);
    };
    let Ok(pid) = raw.trim().parse::<u32>() else {
        return (false, None);
    };
    if pid == 0 {
        return (false, None);
    }
    let alive = if cfg!(target_os = "linux") {
        PathBuf::from(format!("/proc/{pid}")).exists()
    } else if cfg!(unix) {
        background_command("kill")
            .args(["-0", &pid.to_string()])
            .status()
            .is_ok_and(|s| s.success())
    } else {
        false
    };
    if alive {
        (true, Some(pid))
    } else {
        (false, None)
    }
}

fn count_active_sessions(home_dir: &Path) -> usize {
    let db_path = home_dir.join("state.db");
    let Ok(conn) = Connection::open_with_flags(
        &db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) else {
        return 0;
    };
    let count: i64 = conn
        .query_row(
            "SELECT count(*) FROM sessions WHERE archived = 0 AND ended_at IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    usize::try_from(count).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uninstalled_hermes_reports_clean_default_status() {
        let tmp = tempfile::tempdir().unwrap();
        let svc = HermesService::with_overrides(
            Some(tmp.path().join("missing-hermes")),
            Some(tmp.path().join("missing-home")),
        );
        let status = svc.get_status();
        assert!(!status.installed);
        assert!(svc.list_sessions(20).is_empty());
        assert!(svc.list_skills().is_empty());
    }

    #[test]
    fn reads_config_skills_and_readonly_sqlite_sessions() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join(".hermes");
        fs::create_dir_all(home.join("skills/k8s-debug")).unwrap();
        fs::create_dir_all(home.join("skills/nginx-ops")).unwrap();
        fs::create_dir_all(home.join("skills/.hidden")).unwrap();

        fs::write(
            home.join("config.yaml"),
            "provider: openrouter\nmodel:\n  default: anthropic/claude-sonnet-4\n",
        )
        .unwrap();

        let db_path = home.join("state.db");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE sessions (
                id TEXT PRIMARY KEY,
                title TEXT,
                model TEXT,
                started_at REAL,
                ended_at REAL,
                message_count INTEGER,
                tool_call_count INTEGER,
                cwd TEXT,
                archived INTEGER DEFAULT 0
            );
            INSERT INTO sessions VALUES ('s1', 'Debug Nginx', 'claude-sonnet', 200.0, NULL, 4, 2, '/etc/nginx', 0);
            INSERT INTO sessions VALUES ('s2', 'Finished', 'gpt-4o', 100.0, 120.0, 2, 0, '/tmp', 0);
            INSERT INTO sessions VALUES ('s3', 'Archived', 'gpt-4o', 300.0, 310.0, 1, 0, '/', 1);",
        )
        .unwrap();
        drop(conn);

        let (name, script) = if cfg!(windows) {
            ("hermes.cmd", "@echo Hermes Agent v0.9.4\r\n")
        } else {
            ("hermes", "#!/bin/sh\necho 'Hermes Agent v0.9.4'\n")
        };
        let fake_bin = tmp.path().join(name);
        fs::write(&fake_bin, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&fake_bin, fs::Permissions::from_mode(0o755)).unwrap();
        }

        let svc = HermesService::with_overrides(Some(fake_bin), Some(home));
        let status = svc.get_status();
        assert!(status.installed);
        assert_eq!(status.version.as_deref(), Some("v0.9.4"));
        assert_eq!(status.provider.as_deref(), Some("openrouter"));
        assert_eq!(status.model.as_deref(), Some("anthropic/claude-sonnet-4"));
        assert_eq!(status.active_sessions_count, 1);
        assert_eq!(status.skills_count, 2);

        let sessions = svc.list_sessions(50);
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[0].id, "s1");
        assert_eq!(sessions[1].id, "s2");
        assert_eq!(svc.list_skills(), vec!["k8s-debug", "nginx-ops"]);

        // Safe validation on delete_session rejects path/flag injection
        assert!(svc.delete_session("--help").is_err());
        assert!(svc.delete_session("../bad").is_err());
    }

    #[test]
    fn install_command_fits_the_shell_of_the_system() {
        let windows = hermes_install(true);
        assert_eq!(
            windows.command,
            "iex (irm https://hermesagent.com/install.ps1)"
        );
        assert!(windows.hint.contains("PowerShell"));

        let others = hermes_install(false);
        assert_eq!(
            others.command,
            "curl -fsSL https://hermesagent.com/install.sh | bash"
        );
        assert!(!others.hint.contains("PowerShell"));
    }

    #[test]
    fn finds_an_installation_in_the_windows_data_folder() {
        // The installer extends PATH only for programs that start later, so a
        // running Gema has to look into the folder itself.
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("hermes");
        assert_eq!(windows_binary_candidates(&home).find(|p| p.is_file()), None);
        for name in ["hermes.cmd", "hermes.exe"] {
            let launcher = home.join("bin").join(name);
            fs::create_dir_all(launcher.parent().unwrap()).unwrap();
            fs::write(&launcher, "").unwrap();
            assert_eq!(
                windows_binary_candidates(&home).find(|p| p.is_file()),
                Some(launcher)
            );
        }
    }

    #[test]
    fn launch_mode_maps_args_and_titles_1_to_1() {
        assert_eq!(HermesLaunchMode::Tui.cli_args(None), vec!["--tui"]);
        assert_eq!(
            HermesLaunchMode::Resume.cli_args(Some("abc-123")),
            vec!["--resume", "abc-123"]
        );
        assert_eq!(
            HermesLaunchMode::Resume.tab_title(Some("Nginx Audit"), Some("abc")),
            "Hermes: Nginx Audit"
        );
        assert_eq!(
            HermesLaunchMode::Doctor.tab_title(None, None),
            "Hermes Doctor"
        );
    }
}
