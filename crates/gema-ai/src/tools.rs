//! Typed tool calls, risk classification, unified diff preview, and provider schemas
//! for Gema Terminal's AI Agent v2.

use serde::{Deserialize, Serialize};

use crate::classifier::{
    classify_command_for, CommandClassification, CommandDialect, CommandTier, CriticalReason,
};
use crate::client::extract_tool_commands;

const SENSITIVE_PATH_FRAGMENTS: &[&str] = &[
    ".ssh/",
    "/.ssh",
    "id_rsa",
    "id_dsa",
    "id_ecdsa",
    "id_ed25519",
    "authorized_keys",
    "/etc/shadow",
    "/etc/gshadow",
    "/etc/sudoers",
    ".env",
    "secrets",
    "secret",
    "token",
    "credential",
    "password",
    "kubeconfig",
    ".kube/",
    ".aws/",
    ".gnupg/",
    "master.key",
    "private.key",
    ".pem",
    ".p12",
    ".pfx",
    "vault.db",
];

const CRITICAL_WRITE_PATH_PREFIXES: &[&str] = &[
    "/etc/passwd",
    "/etc/shadow",
    "/etc/gshadow",
    "/etc/sudoers",
    "/etc/ssh/",
    "/boot/",
    "/dev/",
    "/proc/",
    "/sys/",
    "/etc/fstab",
    "/etc/pam.d/",
];

/// Tool invocation requested by the AI model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "tool", rename_all = "snake_case")]
pub enum AgentToolCall {
    RunCommand {
        command: String,
        #[serde(default)]
        reason: String,
    },
    ReadFile {
        path: String,
        #[serde(default)]
        max_lines: Option<usize>,
        #[serde(default)]
        reason: String,
    },
    WriteFile {
        path: String,
        content: String,
        #[serde(default)]
        reason: String,
    },
    SearchWorkspace {
        query: String,
    },
    InspectScrollback {
        #[serde(default)]
        lines: Option<usize>,
        #[serde(default)]
        filter: Option<String>,
    },
    BrowserReadPage {
        #[serde(default)]
        reason: String,
    },
    BrowserNavigate {
        url: String,
        #[serde(default)]
        reason: String,
    },
    BrowserInteract {
        action: String,
        selector: String,
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        reason: String,
    },
}

impl AgentToolCall {
    pub fn tool_name(&self) -> &'static str {
        match self {
            Self::RunCommand { .. } => "run_command",
            Self::ReadFile { .. } => "read_file",
            Self::WriteFile { .. } => "write_file",
            Self::SearchWorkspace { .. } => "search_workspace",
            Self::InspectScrollback { .. } => "inspect_scrollback",
            Self::BrowserReadPage { .. } => "browser_read_page",
            Self::BrowserNavigate { .. } => "browser_navigate",
            Self::BrowserInteract { .. } => "browser_interact",
        }
    }

    pub fn summary(&self) -> String {
        match self {
            Self::RunCommand { command, .. } => command.clone(),
            Self::ReadFile { path, .. } | Self::WriteFile { path, .. } => path.clone(),
            Self::SearchWorkspace { query } => format!("search: {query}"),
            Self::InspectScrollback { lines, filter } => match filter {
                Some(f) if !f.trim().is_empty() => {
                    format!("last {} lines (filter: {})", lines.unwrap_or(120), f)
                }
                _ => format!("last {} lines", lines.unwrap_or(120)),
            },
            Self::BrowserReadPage { .. } => "capture active browser page DOM & errors".to_string(),
            Self::BrowserNavigate { url, .. } => url.clone(),
            Self::BrowserInteract {
                action,
                selector,
                text,
                ..
            } => match text.as_deref().filter(|s| !s.is_empty()) {
                Some(_) if action == "type" => format!("type into {selector}"),
                _ => format!("{action} {selector}"),
            },
        }
    }

    pub fn reason(&self) -> &str {
        match self {
            Self::RunCommand { reason, .. }
            | Self::ReadFile { reason, .. }
            | Self::WriteFile { reason, .. }
            | Self::BrowserReadPage { reason }
            | Self::BrowserNavigate { reason, .. }
            | Self::BrowserInteract { reason, .. } => reason.as_str(),
            Self::SearchWorkspace { .. } => "Search workspace notes and snippets",
            Self::InspectScrollback { .. } => "Inspect recent terminal scrollback",
        }
    }

    /// Returns the JSON parameter object (without the `"tool"` discriminator tag).
    pub fn arguments_json(&self) -> serde_json::Value {
        match self {
            Self::RunCommand { command, reason } => serde_json::json!({
                "command": command,
                "reason": reason,
            }),
            Self::ReadFile {
                path,
                max_lines,
                reason,
            } => {
                let mut obj = serde_json::json!({
                    "path": path,
                    "reason": reason,
                });
                if let Some(lines) = max_lines {
                    obj["max_lines"] = serde_json::json!(lines);
                }
                obj
            }
            Self::WriteFile {
                path,
                content,
                reason,
            } => serde_json::json!({
                "path": path,
                "content": content,
                "reason": reason,
            }),
            Self::SearchWorkspace { query } => serde_json::json!({
                "query": query,
            }),
            Self::InspectScrollback { lines, filter } => {
                let mut obj = serde_json::Map::new();
                if let Some(n) = lines {
                    obj.insert("lines".into(), serde_json::json!(n));
                }
                if let Some(f) = filter {
                    obj.insert("filter".into(), serde_json::json!(f));
                }
                serde_json::Value::Object(obj)
            }
            Self::BrowserReadPage { reason } => serde_json::json!({
                "reason": reason,
            }),
            Self::BrowserNavigate { url, reason } => serde_json::json!({
                "url": url,
                "reason": reason,
            }),
            Self::BrowserInteract {
                action,
                selector,
                text,
                reason,
            } => {
                let mut obj = serde_json::json!({
                    "action": action,
                    "selector": selector,
                    "reason": reason,
                });
                if let Some(val) = text {
                    obj["text"] = serde_json::json!(val);
                }
                obj
            }
        }
    }
}

/// Model-issued tool request paired with its provider call identifier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentToolRequest {
    pub id: String,
    pub call: AgentToolCall,
}

/// Result returned by executing one [`AgentToolRequest`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentToolOutput {
    pub tool_call_id: String,
    pub tool_name: String,
    pub output: String,
    pub exit_code: Option<i32>,
    pub failed: bool,
    pub diff_preview: Option<String>,
}

/// Metadata presented in the UI Approval Card when execution pauses for human confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingToolApproval {
    pub id: String,
    pub round: usize,
    pub tool_name: String,
    pub target: String,
    pub reason: String,
    pub tier: CommandTier,
    pub critical_reason: Option<CriticalReason>,
    pub diff_preview: Option<String>,
    pub editable_command: bool,
}

/// User decision resolving a [`PendingToolApproval`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovalDecision {
    Approve { edited_command: Option<String> },
    Reject { note: Option<String> },
}

/// Execution lifecycle state for one step shown in the AI chat timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentStepStatus {
    Running,
    WaitingApproval,
    Completed,
    Failed,
    Rejected,
    Stopped,
}

/// Step progress/history record surfaced to the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentStepRecord {
    pub id: String,
    pub round: usize,
    pub tool_name: String,
    pub target: String,
    pub reason: String,
    pub tier: CommandTier,
    pub status: AgentStepStatus,
    pub exit_code: Option<i32>,
    pub output_preview: String,
    pub diff_preview: Option<String>,
}

/// Compact browser state snapshot shared with the AI assistant when Page Ctx is enabled.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct BrowserContextSummary {
    pub url: String,
    pub title: String,
    pub engine: String,
    pub page_text: String,
    pub console_errors: Vec<String>,
    pub network_errors: Vec<String>,
}

/// Rich host & session context injected into the v2 system prompt.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct AgentEnvironmentContext {
    pub session_label: String,
    pub target_kind: String,
    pub os_hint: Option<String>,
    pub host_address: Option<String>,
    pub username: Option<String>,
    pub tags: Vec<String>,
    pub is_production: bool,
    pub open_tabs: Vec<String>,
    pub terminal_screen: Option<String>,
    pub cwd_hint: Option<String>,
    pub browser_context: Option<BrowserContextSummary>,
    pub dialect: CommandDialect,
    /// Name of the shell in a local session, when it is not a POSIX shell.
    pub shell_name: Option<String>,
}

impl AgentEnvironmentContext {
    /// Returns `true` when metadata or visible prompt indicates MikroTik RouterOS.
    pub fn is_router_os(&self) -> bool {
        let matches_kw = |s: &str| {
            let lower = s.to_ascii_lowercase();
            lower.contains("mikrotik") || lower.contains("routeros")
        };
        if self.os_hint.as_deref().is_some_and(matches_kw)
            || matches_kw(&self.session_label)
            || self.tags.iter().any(|t| matches_kw(t))
        {
            return true;
        }
        if let Some(screen) = &self.terminal_screen {
            let lower = screen.to_ascii_lowercase();
            if lower.contains("mikrotik")
                || lower.contains("routeros")
                || (screen.contains("[admin@") && screen.contains("] >"))
            {
                return true;
            }
        }
        false
    }
}

fn path_has_traversal_or_null(path: &str) -> bool {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return true;
    }
    trimmed.split(['/', '\\']).any(|segment| segment == "..")
}

fn is_sensitive_path(path: &str) -> bool {
    let lower = path.trim().to_ascii_lowercase().replace('\\', "/");
    SENSITIVE_PATH_FRAGMENTS
        .iter()
        .any(|frag| lower.contains(frag))
        || lower.ends_with("/.ssh")
}

fn is_critical_write_path(path: &str) -> bool {
    let lower = path.trim().to_ascii_lowercase().replace('\\', "/");
    CRITICAL_WRITE_PATH_PREFIXES
        .iter()
        .any(|prefix| lower == prefix.trim_end_matches('/') || lower.starts_with(prefix))
}

fn is_allowed_browser_url_policy(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower == "about:blank" {
        return true;
    }
    const BLOCKED: &[&str] = &[
        "file:",
        "javascript:",
        "data:",
        "chrome:",
        "chrome-extension:",
        "devtools:",
        "vbscript:",
        "view-source:",
    ];
    if BLOCKED.iter().any(|prefix| lower.starts_with(prefix)) {
        return false;
    }
    if let Some(idx) = lower.find("://") {
        let scheme = &lower[..idx];
        return matches!(scheme, "http" | "https");
    }
    // Reject opaque scheme:payload URIs while allowing host:port (e.g. localhost:3000/app).
    let head = lower.split(['/', '?', '#']).next().unwrap_or("");
    if let Some((_, after_colon)) = head.split_once(':') {
        let port_part = after_colon.trim_end_matches(']');
        if !head.starts_with('[') && !port_part.chars().all(|c| c.is_ascii_digit()) {
            return false;
        }
    }
    true
}

/// Fail-closed risk classification for typed [`AgentToolCall`] requests.
pub fn classify_tool_call(call: &AgentToolCall, dialect: CommandDialect) -> CommandClassification {
    match call {
        AgentToolCall::SearchWorkspace { .. }
        | AgentToolCall::InspectScrollback { .. }
        | AgentToolCall::BrowserReadPage { .. } => CommandClassification {
            tier: CommandTier::Read,
            reason: None,
        },
        AgentToolCall::BrowserNavigate { url, .. } => {
            if is_allowed_browser_url_policy(url) {
                CommandClassification {
                    tier: CommandTier::Change,
                    reason: None,
                }
            } else {
                CommandClassification {
                    tier: CommandTier::Critical,
                    reason: Some(CriticalReason::Dangerous),
                }
            }
        }
        AgentToolCall::BrowserInteract {
            action, selector, ..
        } => {
            let valid_action = matches!(action.trim(), "click" | "type");
            let sel = selector.trim();
            if !valid_action || sel.is_empty() || sel.chars().any(char::is_control) {
                CommandClassification {
                    tier: CommandTier::Critical,
                    reason: Some(CriticalReason::Dangerous),
                }
            } else {
                CommandClassification {
                    tier: CommandTier::Destructive,
                    reason: None,
                }
            }
        }
        AgentToolCall::RunCommand { command, .. } => classify_command_for(command, dialect),
        AgentToolCall::ReadFile { path, .. } => {
            if path_has_traversal_or_null(path) || is_sensitive_path(path) {
                CommandClassification {
                    tier: CommandTier::Critical,
                    reason: Some(CriticalReason::Dangerous),
                }
            } else {
                CommandClassification {
                    tier: CommandTier::Read,
                    reason: None,
                }
            }
        }
        AgentToolCall::WriteFile { path, .. } => {
            if path_has_traversal_or_null(path)
                || is_sensitive_path(path)
                || is_critical_write_path(path)
            {
                CommandClassification {
                    tier: CommandTier::Critical,
                    reason: Some(CriticalReason::Dangerous),
                }
            } else {
                // Non-critical file writes are classified as Destructive so Off, Readonly, and
                // Assisted all pause to show the colored unified diff preview for user confirmation.
                CommandClassification {
                    tier: CommandTier::Destructive,
                    reason: None,
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffOp<'a> {
    Context(&'a str),
    Remove(&'a str),
    Add(&'a str),
}

fn line_diff_ops<'a>(old_lines: &[&'a str], new_lines: &[&'a str]) -> Vec<DiffOp<'a>> {
    // Guard against quadratic DP explosion on large files while still producing clear diffs.
    if old_lines.len().saturating_mul(new_lines.len()) > 400_000 {
        let mut prefix = 0usize;
        while prefix < old_lines.len()
            && prefix < new_lines.len()
            && old_lines[prefix] == new_lines[prefix]
        {
            prefix += 1;
        }
        let mut suffix = 0usize;
        while suffix + prefix < old_lines.len()
            && suffix + prefix < new_lines.len()
            && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
        {
            suffix += 1;
        }
        let mut ops = Vec::with_capacity(old_lines.len() + new_lines.len());
        for &l in &old_lines[..prefix] {
            ops.push(DiffOp::Context(l));
        }
        for &l in &old_lines[prefix..old_lines.len() - suffix] {
            ops.push(DiffOp::Remove(l));
        }
        for &l in &new_lines[prefix..new_lines.len() - suffix] {
            ops.push(DiffOp::Add(l));
        }
        for &l in &old_lines[old_lines.len() - suffix..] {
            ops.push(DiffOp::Context(l));
        }
        return ops;
    }

    let n = old_lines.len();
    let m = new_lines.len();
    let cols = m + 1;
    let mut dp = vec![0u32; (n + 1) * cols];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i * cols + j] = if old_lines[i] == new_lines[j] {
                dp[(i + 1) * cols + (j + 1)] + 1
            } else {
                dp[(i + 1) * cols + j].max(dp[i * cols + (j + 1)])
            };
        }
    }

    let mut ops = Vec::with_capacity(n + m);
    let (mut i, mut j) = (0usize, 0usize);
    while i < n && j < m {
        if old_lines[i] == new_lines[j] {
            ops.push(DiffOp::Context(old_lines[i]));
            i += 1;
            j += 1;
        } else if dp[(i + 1) * cols + j] >= dp[i * cols + (j + 1)] {
            ops.push(DiffOp::Remove(old_lines[i]));
            i += 1;
        } else {
            ops.push(DiffOp::Add(new_lines[j]));
            j += 1;
        }
    }
    while i < n {
        ops.push(DiffOp::Remove(old_lines[i]));
        i += 1;
    }
    while j < m {
        ops.push(DiffOp::Add(new_lines[j]));
        j += 1;
    }
    ops
}

/// Computes a standard unified diff (`---`/`+++`/`@@`) with 3 lines of context.
pub fn compute_unified_diff(path: &str, old_text: &str, new_text: &str) -> String {
    if old_text == new_text {
        return "(no changes)".to_string();
    }
    let old_lines: Vec<&str> = old_text.lines().collect();
    let new_lines: Vec<&str> = new_text.lines().collect();
    let ops = line_diff_ops(&old_lines, &new_lines);

    // Track 1-based line positions before each op.
    let mut old_pos = Vec::with_capacity(ops.len());
    let mut new_pos = Vec::with_capacity(ops.len());
    let (mut o, mut n) = (1usize, 1usize);
    for op in &ops {
        old_pos.push(o);
        new_pos.push(n);
        match op {
            DiffOp::Context(_) => {
                o += 1;
                n += 1;
            }
            DiffOp::Remove(_) => o += 1,
            DiffOp::Add(_) => n += 1,
        }
    }

    let change_indices: Vec<usize> = ops
        .iter()
        .enumerate()
        .filter_map(|(idx, op)| (!matches!(op, DiffOp::Context(_))).then_some(idx))
        .collect();
    if change_indices.is_empty() {
        return "(no changes)".to_string();
    }

    const CONTEXT: usize = 3;
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for idx in change_indices {
        let start = idx.saturating_sub(CONTEXT);
        let end = (idx + CONTEXT + 1).min(ops.len());
        if let Some(last) = ranges.last_mut() {
            if start <= last.1 {
                last.1 = last.1.max(end);
                continue;
            }
        }
        ranges.push((start, end));
    }

    let mut out = format!("--- a/{path}\n+++ b/{path}\n");
    for (start, end) in ranges {
        let old_start = if old_lines.is_empty() {
            0
        } else {
            old_pos[start]
        };
        let new_start = if new_lines.is_empty() {
            0
        } else {
            new_pos[start]
        };
        let old_count = ops[start..end]
            .iter()
            .filter(|op| matches!(op, DiffOp::Context(_) | DiffOp::Remove(_)))
            .count();
        let new_count = ops[start..end]
            .iter()
            .filter(|op| matches!(op, DiffOp::Context(_) | DiffOp::Add(_)))
            .count();
        out.push_str(&format!(
            "@@ -{old_start},{old_count} +{new_start},{new_count} @@\n"
        ));
        for op in &ops[start..end] {
            match op {
                DiffOp::Context(l) => {
                    out.push(' ');
                    out.push_str(l);
                    out.push('\n');
                }
                DiffOp::Remove(l) => {
                    out.push('-');
                    out.push_str(l);
                    out.push('\n');
                }
                DiffOp::Add(l) => {
                    out.push('+');
                    out.push_str(l);
                    out.push('\n');
                }
            }
        }
    }
    out.trim_end_matches('\n').to_string()
}

fn tool_definitions_raw() -> serde_json::Value {
    serde_json::json!([
        {
            "name": "run_command",
            "description": "Execute a shell or RouterOS command on the active terminal session and capture stdout/stderr and exit code.",
            "parameters": {
                "type": "object",
                "properties": {
                    "command": {
                        "type": "string",
                        "description": "Exact single command line to execute."
                    },
                    "reason": {
                        "type": "string",
                        "description": "Concise explanation of why this command is needed."
                    }
                },
                "required": ["command"]
            }
        },
        {
            "name": "read_file",
            "description": "Quietly read a configuration or log file on the target host without printing it into the user's terminal.",
            "parameters": {
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Absolute or relative file path to read."
                    },
                    "max_lines": {
                        "type": "integer",
                        "description": "Optional maximum number of lines to read (defaults to 200)."
                    },
                    "reason": {
                        "type": "string",
                        "description": "Why inspecting this file helps."
                    }
                },
                "required": ["path"]
            }
        },
        {
            "name": "write_file",
            "description": "Safely write or update a configuration file on the target host (creates a .gema.bak backup if the file exists and shows a unified diff to the user).",
            "parameters": {
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Target file path to write."
                    },
                    "content": {
                        "type": "string",
                        "description": "Complete updated file contents."
                    },
                    "reason": {
                        "type": "string",
                        "description": "Why these changes are needed."
                    }
                },
                "required": ["path", "content", "reason"]
            }
        },
        {
            "name": "search_workspace",
            "description": "Search the user's saved Gema workspace Notes/Runbooks and Snippets for setup procedures, host notes, or reusable commands.",
            "parameters": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Keywords to search for across Notes and Snippets."
                    }
                },
                "required": ["query"]
            }
        },
        {
            "name": "inspect_scrollback",
            "description": "Inspect deeper terminal scrollback history (up to 300 lines) beyond the currently visible screen.",
            "parameters": {
                "type": "object",
                "properties": {
                    "lines": {
                        "type": "integer",
                        "description": "Number of trailing scrollback lines to retrieve (10..300, default 120)."
                    },
                    "filter": {
                        "type": "string",
                        "description": "Optional case-insensitive substring filter to match relevant lines with context."
                    }
                }
            }
        },
        {
            "name": "browser_read_page",
            "description": "Read the current built-in Gema Browser page URL, title, visible DOM/reader text, recent console errors, and HTTP/network failures.",
            "parameters": {
                "type": "object",
                "properties": {
                    "reason": {
                        "type": "string",
                        "description": "Why inspecting the current web page helps."
                    }
                }
            }
        },
        {
            "name": "browser_navigate",
            "description": "Navigate Gema's built-in browser to an http:// or https:// URL (such as a forwarded localhost port or service dashboard).",
            "parameters": {
                "type": "object",
                "properties": {
                    "url": {
                        "type": "string",
                        "description": "Target http:// or https:// URL to open in Gema Browser."
                    },
                    "reason": {
                        "type": "string",
                        "description": "Why opening this URL is needed."
                    }
                },
                "required": ["url", "reason"]
            }
        },
        {
            "name": "browser_interact",
            "description": "Click a DOM element or type text into an input inside Gema's built-in CDP browser (requires Chromium engine; pauses for approval outside Autopilot).",
            "parameters": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["click", "type"],
                        "description": "DOM action to perform: 'click' or 'type'."
                    },
                    "selector": {
                        "type": "string",
                        "description": "CSS selector matching the target element (e.g. 'button[type=submit]', '#username')."
                    },
                    "text": {
                        "type": "string",
                        "description": "Text to enter when action is 'type'."
                    },
                    "reason": {
                        "type": "string",
                        "description": "Why performing this browser interaction helps."
                    }
                },
                "required": ["action", "selector", "reason"]
            }
        }
    ])
}

/// Returns OpenAI Chat Completions `tools` JSON array.
pub fn openai_tools_schema() -> serde_json::Value {
    let defs = tool_definitions_raw();
    let arr = defs
        .as_array()
        .expect("tool defs array")
        .iter()
        .map(|d| {
            serde_json::json!({
                "type": "function",
                "function": {
                    "name": d["name"],
                    "description": d["description"],
                    "parameters": d["parameters"],
                }
            })
        })
        .collect::<Vec<_>>();
    serde_json::Value::Array(arr)
}

/// Returns Anthropic Messages `tools` JSON array.
pub fn anthropic_tools_schema() -> serde_json::Value {
    let defs = tool_definitions_raw();
    let arr = defs
        .as_array()
        .expect("tool defs array")
        .iter()
        .map(|d| {
            serde_json::json!({
                "name": d["name"],
                "description": d["description"],
                "input_schema": d["parameters"],
            })
        })
        .collect::<Vec<_>>();
    serde_json::Value::Array(arr)
}

/// Returns Gemini `functionDeclarations` JSON array.
pub fn gemini_tools_schema() -> serde_json::Value {
    tool_definitions_raw()
}

/// Parses a structured tool call name + JSON arguments into an [`AgentToolCall`].
pub fn parse_tool_call_from_json(name: &str, args: &serde_json::Value) -> Option<AgentToolCall> {
    let reason = args
        .get("reason")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .trim()
        .to_string();
    match name.trim() {
        "run_command" => {
            let command = args.get("command")?.as_str()?.trim().to_string();
            if command.is_empty() {
                return None;
            }
            Some(AgentToolCall::RunCommand { command, reason })
        }
        "read_file" => {
            let path = args.get("path")?.as_str()?.trim().to_string();
            if path.is_empty() {
                return None;
            }
            let max_lines = args
                .get("max_lines")
                .and_then(|v| v.as_u64())
                .and_then(|n| usize::try_from(n).ok());
            Some(AgentToolCall::ReadFile {
                path,
                max_lines,
                reason,
            })
        }
        "write_file" => {
            let path = args.get("path")?.as_str()?.trim().to_string();
            let content = args.get("content")?.as_str()?.to_string();
            if path.is_empty() {
                return None;
            }
            Some(AgentToolCall::WriteFile {
                path,
                content,
                reason,
            })
        }
        "search_workspace" => {
            let query = args.get("query")?.as_str()?.trim().to_string();
            if query.is_empty() {
                return None;
            }
            Some(AgentToolCall::SearchWorkspace { query })
        }
        "inspect_scrollback" => {
            let lines = args
                .get("lines")
                .and_then(|v| v.as_u64())
                .and_then(|n| usize::try_from(n).ok());
            let filter = args
                .get("filter")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            Some(AgentToolCall::InspectScrollback { lines, filter })
        }
        "browser_read_page" => Some(AgentToolCall::BrowserReadPage { reason }),
        "browser_navigate" => {
            let url = args.get("url")?.as_str()?.trim().to_string();
            if url.is_empty() {
                return None;
            }
            Some(AgentToolCall::BrowserNavigate { url, reason })
        }
        "browser_interact" => {
            let action = args.get("action")?.as_str()?.trim().to_ascii_lowercase();
            let selector = args.get("selector")?.as_str()?.trim().to_string();
            if action.is_empty() || selector.is_empty() {
                return None;
            }
            let text = args
                .get("text")
                .and_then(|v| v.as_str())
                .map(ToString::to_string);
            Some(AgentToolCall::BrowserInteract {
                action,
                selector,
                text,
                reason,
            })
        }
        _ => None,
    }
}

/// Extracts fallback tool calls from ```` ```tool:exec ```` or ```` ```tool:json ```` /
/// ```` ```json ```` fenced blocks containing `{"tool": "...", ...}` when a model lacks
/// native tool calling.
pub fn extract_fallback_tool_calls(markdown: &str) -> Vec<AgentToolRequest> {
    let mut requests = Vec::new();
    let mut seq = 1usize;

    for cmd in extract_tool_commands(markdown) {
        requests.push(AgentToolRequest {
            id: format!("fallback_exec_{seq}"),
            call: AgentToolCall::RunCommand {
                command: cmd,
                reason: "Fallback tool:exec block".to_string(),
            },
        });
        seq += 1;
    }

    let mut in_json_block = false;
    let mut json_buf = String::new();
    for line in markdown.lines() {
        let trimmed = line.trim();
        if !in_json_block {
            if let Some(lang) = trimmed.strip_prefix("```") {
                let lang_lower = lang.trim().to_ascii_lowercase();
                if lang_lower == "tool:json" || lang_lower == "json" {
                    in_json_block = true;
                    json_buf.clear();
                }
            }
        } else if trimmed.starts_with("```") {
            in_json_block = false;
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(json_buf.trim()) {
                if let Some(tool_name) = val.get("tool").and_then(|v| v.as_str()) {
                    let args = val.get("arguments").unwrap_or(&val);
                    if let Some(call) = parse_tool_call_from_json(tool_name, args) {
                        requests.push(AgentToolRequest {
                            id: format!("fallback_json_{seq}"),
                            call,
                        });
                        seq += 1;
                    }
                }
            }
            json_buf.clear();
        } else {
            json_buf.push_str(line);
            json_buf.push('\n');
        }
    }

    requests
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_sensitive_and_normal_file_tools_fail_closed() {
        let sens_reads = [
            ".env",
            "/app/.env.production",
            "/etc/shadow",
            "/home/user/.ssh/id_ed25519",
            "/etc/kubernetes/kubeconfig",
            "/var/lib/gema/vault.db",
        ];
        for path in sens_reads {
            let cls = classify_tool_call(
                &AgentToolCall::ReadFile {
                    path: path.into(),
                    max_lines: None,
                    reason: "inspect".into(),
                },
                CommandDialect::Posix,
            );
            assert_eq!(cls.tier, CommandTier::Critical, "path={path}");
            assert_eq!(cls.reason, Some(CriticalReason::Dangerous));
        }

        let safe_read = classify_tool_call(
            &AgentToolCall::ReadFile {
                path: "/etc/nginx/nginx.conf".into(),
                max_lines: Some(100),
                reason: "check vhost".into(),
            },
            CommandDialect::Posix,
        );
        assert_eq!(safe_read.tier, CommandTier::Read);

        let crit_writes = [
            "/etc/ssh/sshd_config",
            "/etc/sudoers",
            "/etc/shadow",
            "/etc/passwd",
            "/boot/grub/grub.cfg",
            "../../etc/passwd",
            "/app/.env",
        ];
        for path in crit_writes {
            let cls = classify_tool_call(
                &AgentToolCall::WriteFile {
                    path: path.into(),
                    content: "x".into(),
                    reason: "test".into(),
                },
                CommandDialect::Posix,
            );
            assert_eq!(cls.tier, CommandTier::Critical, "write path={path}");
            assert_eq!(cls.reason, Some(CriticalReason::Dangerous));
        }

        let normal_write = classify_tool_call(
            &AgentToolCall::WriteFile {
                path: "/etc/nginx/sites-available/app.conf".into(),
                content: "server {}\n".into(),
                reason: "update proxy_pass".into(),
            },
            CommandDialect::Posix,
        );
        assert_eq!(normal_write.tier, CommandTier::Destructive);

        assert_eq!(
            classify_tool_call(
                &AgentToolCall::SearchWorkspace {
                    query: "mikrotik".into()
                },
                CommandDialect::Posix
            )
            .tier,
            CommandTier::Read
        );
        assert_eq!(
            classify_tool_call(
                &AgentToolCall::InspectScrollback {
                    lines: Some(100),
                    filter: None
                },
                CommandDialect::Posix
            )
            .tier,
            CommandTier::Read
        );
    }

    #[test]
    fn computes_unified_diff_cleanly() {
        let old = "line1\nline2\nline3\n";
        let new = "line1\nline2_edited\nline3\nline4\n";
        let diff = compute_unified_diff("app.conf", old, new);
        assert!(diff.contains("--- a/app.conf"));
        assert!(diff.contains("+++ b/app.conf"));
        assert!(diff.contains("-line2"));
        assert!(diff.contains("+line2_edited"));
        assert!(diff.contains("+line4"));
        assert_eq!(
            compute_unified_diff("a", "same\n", "same\n"),
            "(no changes)"
        );
    }

    #[test]
    fn parses_json_and_fallback_tool_calls() {
        let write = parse_tool_call_from_json(
            "write_file",
            &serde_json::json!({
                "path": "/etc/caddy/Caddyfile",
                "content": ":80 {\n  respond \"ok\"\n}\n",
                "reason": "fix caddy config"
            }),
        )
        .expect("write_file");
        assert_eq!(write.tool_name(), "write_file");

        let md = "Let me check:\n```tool:exec\nsystemctl status nginx\n```\nAnd notes:\n```tool:json\n{\"tool\":\"search_workspace\",\"query\":\"nginx\"}\n```";
        let calls = extract_fallback_tool_calls(md);
        assert_eq!(calls.len(), 2);
        assert!(matches!(calls[0].call, AgentToolCall::RunCommand { .. }));
        assert!(matches!(
            calls[1].call,
            AgentToolCall::SearchWorkspace { .. }
        ));
    }

    #[test]
    fn detects_routeros_environment_context() {
        let mut ctx = AgentEnvironmentContext::default();
        assert!(!ctx.is_router_os());
        ctx.os_hint = Some("MikroTik".into());
        assert!(ctx.is_router_os());

        let screen_ctx = AgentEnvironmentContext {
            terminal_screen: Some("[admin@CORE-RTR] > /system resource print".into()),
            ..Default::default()
        };
        assert!(screen_ctx.is_router_os());
    }

    #[test]
    fn classifies_and_parses_browser_tools_fail_closed() {
        assert_eq!(
            classify_tool_call(
                &AgentToolCall::BrowserReadPage {
                    reason: "inspect page".into(),
                },
                CommandDialect::Posix
            )
            .tier,
            CommandTier::Read
        );
        assert_eq!(
            classify_tool_call(
                &AgentToolCall::BrowserNavigate {
                    url: "http://127.0.0.1:8080/health".into(),
                    reason: "check app".into(),
                },
                CommandDialect::Posix
            )
            .tier,
            CommandTier::Change
        );
        for blocked in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,hi",
            "chrome://settings",
        ] {
            let cls = classify_tool_call(
                &AgentToolCall::BrowserNavigate {
                    url: blocked.into(),
                    reason: "blocked".into(),
                },
                CommandDialect::Posix,
            );
            assert_eq!(cls.tier, CommandTier::Critical, "url={blocked}");
            assert_eq!(cls.reason, Some(CriticalReason::Dangerous));
        }

        assert_eq!(
            classify_tool_call(
                &AgentToolCall::BrowserInteract {
                    action: "click".into(),
                    selector: "button.save".into(),
                    text: None,
                    reason: "submit".into(),
                },
                CommandDialect::Posix
            )
            .tier,
            CommandTier::Destructive
        );
        assert_eq!(
            classify_tool_call(
                &AgentToolCall::BrowserInteract {
                    action: "eval".into(),
                    selector: "body".into(),
                    text: None,
                    reason: "unsupported".into(),
                },
                CommandDialect::Posix
            )
            .tier,
            CommandTier::Critical
        );

        let nav = parse_tool_call_from_json(
            "browser_navigate",
            &serde_json::json!({
                "url": "https://example.org",
                "reason": "verify vhost"
            }),
        )
        .expect("browser_navigate");
        assert_eq!(nav.tool_name(), "browser_navigate");

        let click = parse_tool_call_from_json(
            "browser_interact",
            &serde_json::json!({
                "action": "CLICK",
                "selector": "#submit",
                "reason": "submit form"
            }),
        )
        .expect("browser_interact");
        assert_eq!(click.summary(), "click #submit");
    }
}
