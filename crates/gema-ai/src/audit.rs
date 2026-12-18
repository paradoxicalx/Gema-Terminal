//! Append-only `0600` audit trail for AI-proposed and AI-executed commands (`ai-agent.log`).
//! Never records remote terminal output or API secrets.

use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::Utc;
use gema_core::GemaError;

use crate::classifier::{CommandTier, EffectiveAgentMode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiAuditAction {
    Suggested,
    Approved,
    Rejected,
    Ran,
    Held,
    Stopped,
}

impl AiAuditAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Suggested => "suggested",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
            Self::Ran => "ran",
            Self::Held => "held",
            Self::Stopped => "stopped",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiAuditResult {
    Ok,
    Error,
    Timeout,
}

impl AiAuditResult {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Error => "error",
            Self::Timeout => "timeout",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiAuditEntry {
    pub session: String,
    pub host: Option<String>,
    pub mode: EffectiveAgentMode,
    pub tier: CommandTier,
    pub action: AiAuditAction,
    pub result: Option<AiAuditResult>,
    pub command: String,
}

/// Escapes backslashes, quotes, newlines, and control/C1 characters so log entries cannot forge
/// lines or inject ANSI terminal sequences when viewed later.
pub fn escape_audit_field(raw: &str) -> String {
    let mut body = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => body.push_str("\\\\"),
            '"' => body.push_str("\\\""),
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    let _ = chars.next();
                }
                body.push_str("\\n");
            }
            '\n' => body.push_str("\\n"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                let _ = write!(body, "\\x{:02x}", c as u32);
            }
            c if (0x80..=0x9f).contains(&(c as u32)) || c == '\u{2028}' || c == '\u{2029}' => {
                let _ = write!(body, "\\u{:04x}", c as u32);
            }
            c => body.push(c),
        }
    }
    format!("\"{body}\"")
}

/// Appends an [`AiAuditEntry`] into `<logs_dir>/ai-agent.log` with `0700` dir and `0600` file mode.
pub fn append_audit_entry(logs_dir: &Path, entry: &AiAuditEntry) -> Result<PathBuf, GemaError> {
    fs::create_dir_all(logs_dir).map_err(|err| {
        GemaError::Storage(format!(
            "failed to create AI audit directory {}: {err}",
            logs_dir.display()
        ))
    })?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(logs_dir, fs::Permissions::from_mode(0o700)).map_err(|err| {
            GemaError::Storage(format!(
                "failed to restrict permissions on {}: {err}",
                logs_dir.display()
            ))
        })?;
    }

    let file_path = logs_dir.join("ai-agent.log");
    let mut options = OpenOptions::new();
    options.create(true).append(true);

    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let mut file = options.open(&file_path).map_err(|err| {
        GemaError::Storage(format!(
            "failed to open AI audit log {}: {err}",
            file_path.display()
        ))
    })?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&file_path, fs::Permissions::from_mode(0o600)).map_err(|err| {
            GemaError::Storage(format!(
                "failed to restrict permissions on {}: {err}",
                file_path.display()
            ))
        })?;
    }

    let host_part = match &entry.host {
        Some(h) => escape_audit_field(h),
        None => "-".to_string(),
    };
    let mut parts = vec![
        Utc::now().to_rfc3339(),
        format!("mode={}", entry.mode.as_str()),
        format!("tier={}", entry.tier.as_str()),
        format!("action={}", entry.action.as_str()),
    ];
    if let Some(res) = entry.result {
        parts.push(format!("result={}", res.as_str()));
    }
    parts.push(format!("session={}", escape_audit_field(&entry.session)));
    parts.push(format!("host={host_part}"));
    parts.push(format!("cmd={}", escape_audit_field(&entry.command)));

    let line = format!("{}\n", parts.join(" "));
    file.write_all(line.as_bytes()).map_err(|err| {
        GemaError::Storage(format!(
            "failed to write AI audit log {}: {err}",
            file_path.display()
        ))
    })?;
    file.flush().map_err(|err| {
        GemaError::Io(format!(
            "failed to flush AI audit log {}: {err}",
            file_path.display()
        ))
    })?;

    Ok(file_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_escapes_control_sequences_and_newlines() {
        let escaped = escape_audit_field("echo \"hi\"\r\n\x1b[31mpwn\x1b[0m\\end");
        assert!(!escaped.contains('\n'));
        assert!(!escaped.contains('\r'));
        assert!(!escaped.contains('\x1b'));
        assert!(escaped.contains("\\n"));
        assert!(escaped.contains("\\x1b"));
        assert!(escaped.contains("\\\"hi\\\""));
        assert!(escaped.contains("\\\\end"));
    }

    #[test]
    fn audit_writes_0700_dir_and_0600_log_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let audit_dir = dir.path().join("logs");

        let path = append_audit_entry(
            &audit_dir,
            &AiAuditEntry {
                session: "prod-web".to_string(),
                host: Some("prod-web-01".to_string()),
                mode: EffectiveAgentMode::Readonly,
                tier: CommandTier::Read,
                action: AiAuditAction::Ran,
                result: Some(AiAuditResult::Ok),
                command: "uname -a".to_string(),
            },
        )
        .expect("append");

        let content = fs::read_to_string(&path).expect("read audit");
        assert!(content.contains("mode=readonly tier=read action=ran result=ok"));
        assert!(content.contains("cmd=\"uname -a\""));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = fs::metadata(&audit_dir).unwrap().permissions().mode() & 0o777;
            let file_mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
            assert_eq!(file_mode, 0o600);
        }
    }
}
