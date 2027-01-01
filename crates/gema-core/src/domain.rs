//! Persisted Vault domain entities and settings schema matching `Lintas-Terminal`.

use std::fmt;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

pub type Id = String;

/// Supported SSH key algorithms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeyType {
    #[serde(rename = "ed25519")]
    Ed25519,
    #[serde(rename = "rsa")]
    Rsa,
    #[serde(rename = "ecdsa")]
    Ecdsa,
    #[serde(rename = "ed25519-sk")]
    Ed25519Sk,
    #[serde(rename = "ecdsa-sk")]
    EcdsaSk,
}

impl KeyType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ed25519 => "ed25519",
            Self::Rsa => "rsa",
            Self::Ecdsa => "ecdsa",
            Self::Ed25519Sk => "ed25519-sk",
            Self::EcdsaSk => "ecdsa-sk",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "ed25519" => Some(Self::Ed25519),
            "rsa" => Some(Self::Rsa),
            "ecdsa" => Some(Self::Ecdsa),
            "ed25519-sk" => Some(Self::Ed25519Sk),
            "ecdsa-sk" => Some(Self::EcdsaSk),
            _ => None,
        }
    }
}

/// Terminal backspace key behavior.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BackspaceMode {
    #[default]
    Default,
    Ascii127,
    CtrlH,
}

impl BackspaceMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Ascii127 => "ascii127",
            Self::CtrlH => "ctrlh",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw {
            "ascii127" => Self::Ascii127,
            "ctrlh" => Self::CtrlH,
            _ => Self::Default,
        }
    }
}

/// Outbound proxy protocol for SSH connections.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum ProxyType {
    Http,
    Socks5,
}

impl ProxyType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Http => "HTTP",
            Self::Socks5 => "SOCKS5",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "HTTP" => Some(Self::Http),
            "SOCKS5" => Some(Self::Socks5),
            _ => None,
        }
    }
}

/// Update semantics for optional secret fields (`undefined` = keep, `null` = clear, string = set).
#[derive(Clone, Default, PartialEq, Eq)]
pub enum SecretUpdate {
    #[default]
    Keep,
    Clear,
    Set(Zeroizing<String>),
}

impl fmt::Debug for SecretUpdate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Keep => f.write_str("Keep"),
            Self::Clear => f.write_str("Clear"),
            Self::Set(_) => f.write_str("Set(\"[REDACTED]\")"),
        }
    }
}

impl SecretUpdate {
    pub fn set(value: impl Into<String>) -> Self {
        Self::Set(Zeroizing::new(value.into()))
    }
}

/// Hierarchical host group with optional inherited connection defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    pub id: Id,
    pub name: String,
    pub parent_id: Option<Id>,
    pub default_username: Option<String>,
    pub default_port: Option<u16>,
    pub default_identity_id: Option<Id>,
    pub theme: Option<String>,
    pub vault_id: Option<Id>,
    pub created_at: String,
    pub updated_at: String,
}

/// Input payload for creating or updating a [`Group`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GroupInput {
    pub id: Option<Id>,
    pub name: String,
    pub parent_id: Option<Id>,
    pub default_username: Option<String>,
    pub default_port: Option<u16>,
    pub default_identity_id: Option<Id>,
    pub theme: Option<String>,
    pub vault_id: Option<Id>,
}

/// Persisted remote host entry (secrets are stored solely in the OS keychain).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Host {
    pub id: Id,
    pub label: String,
    pub address: String,
    pub port: Option<u16>,
    pub group_id: Option<Id>,
    pub tags: Vec<String>,
    pub os_hint: Option<String>,
    pub username: Option<String>,
    pub has_password: bool,
    pub identity_id: Option<Id>,
    pub key_id: Option<Id>,
    pub jump_host_id: Option<Id>,
    pub theme: Option<String>,
    pub agent_forwarding: bool,
    pub startup_snippet_id: Option<Id>,
    pub backspace: BackspaceMode,
    pub mosh_enabled: bool,
    pub telnet_enabled: bool,
    pub telnet_port: Option<u16>,
    pub telnet_username: Option<String>,
    pub has_telnet_password: bool,
    pub proxy_type: Option<ProxyType>,
    pub proxy_host: Option<String>,
    pub proxy_port: Option<u16>,
    pub proxy_username: Option<String>,
    pub has_proxy_password: bool,
    pub favorite: bool,
    pub vault_id: Option<Id>,
    pub created_at: String,
    pub updated_at: String,
}

/// Input payload for creating or updating a [`Host`].
#[derive(Debug, Clone, Default)]
pub struct HostInput {
    pub id: Option<Id>,
    pub label: String,
    pub address: String,
    pub port: Option<u16>,
    pub group_id: Option<Id>,
    pub tags: Vec<String>,
    pub os_hint: Option<String>,
    pub username: Option<String>,
    pub password: SecretUpdate,
    pub identity_id: Option<Id>,
    pub key_id: Option<Id>,
    pub jump_host_id: Option<Id>,
    pub theme: Option<String>,
    pub agent_forwarding: bool,
    pub startup_snippet_id: Option<Id>,
    pub backspace: BackspaceMode,
    pub mosh_enabled: bool,
    pub telnet_enabled: bool,
    pub telnet_port: Option<u16>,
    pub telnet_username: Option<String>,
    pub telnet_password: SecretUpdate,
    pub proxy_type: Option<ProxyType>,
    pub proxy_host: Option<String>,
    pub proxy_port: Option<u16>,
    pub proxy_username: Option<String>,
    pub proxy_password: SecretUpdate,
    pub favorite: bool,
    pub vault_id: Option<Id>,
}

/// Reusable authentication identity (username + optional password + optional SSH key).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Identity {
    pub id: Id,
    pub label: String,
    pub username: String,
    pub has_password: bool,
    pub key_id: Option<Id>,
    pub created_at: String,
    pub updated_at: String,
}

/// Input payload for creating or updating an [`Identity`].
#[derive(Debug, Clone, Default)]
pub struct IdentityInput {
    pub id: Option<Id>,
    pub label: String,
    pub username: String,
    pub password: SecretUpdate,
    pub key_id: Option<Id>,
}

/// Persisted SSH key metadata (private key PEM & passphrase live only in OS keychain).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshKey {
    pub id: Id,
    pub label: String,
    #[serde(rename = "type")]
    pub key_type: KeyType,
    pub public_key: String,
    /// Signed by an authority that the servers trust, in the format of `*-cert.pub`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub certificate: Option<String>,
    pub encrypted: bool,
    pub has_passphrase: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// Input payload for saving an imported or generated SSH key.
#[derive(Clone)]
pub struct SshKeyInput {
    pub id: Option<Id>,
    pub label: String,
    pub key_type: KeyType,
    pub public_key: String,
    pub private_key: Zeroizing<String>,
    pub encrypted: bool,
    pub passphrase: SecretUpdate,
}

impl fmt::Debug for SshKeyInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SshKeyInput")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("key_type", &self.key_type)
            .field("public_key", &self.public_key)
            .field("private_key", &"[REDACTED]")
            .field("encrypted", &self.encrypted)
            .field("passphrase", &self.passphrase)
            .finish()
    }
}

/// Trusted remote SSH host-key entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownHost {
    pub id: Id,
    pub host: String,
    pub port: u16,
    pub key_type: String,
    pub fingerprint: String,
    pub public_key: String,
    pub added_at: String,
}

/// Input payload for inserting or updating a [`KnownHost`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownHostEntry {
    pub host: String,
    pub port: u16,
    pub key_type: String,
    pub fingerprint: String,
    pub public_key: String,
}

/// Graphical remote-desktop protocol.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RemoteProtocol {
    #[default]
    Vnc,
    Rdp,
}

impl RemoteProtocol {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Vnc => "vnc",
            Self::Rdp => "rdp",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "vnc" => Some(Self::Vnc),
            "rdp" => Some(Self::Rdp),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Vnc => "VNC",
            Self::Rdp => "RDP",
        }
    }

    pub fn default_port(self) -> u16 {
        match self {
            Self::Vnc => 5900,
            Self::Rdp => 3389,
        }
    }

    /// Two-way clipboard sync is implemented for VNC only so far.
    pub fn supports_clipboard_sync(self) -> bool {
        matches!(self, Self::Vnc)
    }

    /// Asking the server to resize its desktop is implemented for VNC only so far.
    pub fn supports_fit_to_window(self) -> bool {
        matches!(self, Self::Vnc)
    }
}

/// A saved VNC or RDP connection. It stands on its own, separate from
/// [`Host`]; the only link is the optional SSH host it is tunnelled through.
/// The password lives in the OS keychain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDesktop {
    pub id: Id,
    pub label: String,
    pub protocol: RemoteProtocol,
    /// Where the desktop listens, as seen from the SSH host when tunnelled.
    pub address: String,
    /// `None` means the protocol's default port.
    pub port: Option<u16>,
    /// RDP only.
    pub username: Option<String>,
    /// RDP only.
    pub domain: Option<String>,
    /// RDP Network Level Authentication.
    pub nla: bool,
    /// SSH host to tunnel through. Deliberately kept even if that host is
    /// deleted, so the connection fails instead of silently going direct.
    pub via_host_id: Option<Id>,
    pub has_password: bool,
    pub created_at: String,
    pub updated_at: String,
}

impl RemoteDesktop {
    pub fn effective_port(&self) -> u16 {
        self.port.unwrap_or(self.protocol.default_port())
    }
}

/// Input payload for creating or updating a [`RemoteDesktop`].
#[derive(Debug, Clone)]
pub struct RemoteDesktopInput {
    pub id: Option<Id>,
    pub label: String,
    pub protocol: RemoteProtocol,
    pub address: String,
    pub port: Option<u16>,
    pub username: Option<String>,
    pub domain: Option<String>,
    pub nla: bool,
    pub via_host_id: Option<Id>,
    pub password: SecretUpdate,
}

impl RemoteDesktopInput {
    /// An update that rewrites `desktop` unchanged, keeping its password.
    pub fn keep_from(desktop: RemoteDesktop) -> Self {
        Self {
            id: Some(desktop.id),
            label: desktop.label,
            protocol: desktop.protocol,
            address: desktop.address,
            port: desktop.port,
            username: desktop.username,
            domain: desktop.domain,
            nla: desktop.nla,
            via_host_id: desktop.via_host_id,
            password: SecretUpdate::Keep,
        }
    }
}

/// Reusable command snippet with optional `{{VAR}}` template placeholders.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snippet {
    pub id: Id,
    pub label: String,
    pub text: String,
    pub tags: Vec<String>,
    pub vault_id: Option<Id>,
    pub created_at: String,
    pub updated_at: String,
}

/// Input payload for creating or updating a [`Snippet`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SnippetInput {
    pub id: Option<Id>,
    pub label: String,
    pub text: String,
    pub tags: Vec<String>,
    pub vault_id: Option<Id>,
}

/// Direction and mode of an SSH port-forwarding tunnel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PortForwardType {
    #[default]
    Local,
    Remote,
    Dynamic,
}

impl PortForwardType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Remote => "remote",
            Self::Dynamic => "dynamic",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "local" => Some(Self::Local),
            "remote" => Some(Self::Remote),
            "dynamic" => Some(Self::Dynamic),
            _ => None,
        }
    }
}

/// Persisted SSH port-forwarding rule (`-L`, `-R`, or `-D` SOCKS5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortForward {
    pub id: Id,
    pub label: String,
    #[serde(rename = "type")]
    pub forward_type: PortForwardType,
    pub host_id: Id,
    pub bind_address: String,
    pub bind_port: u16,
    pub target_host: Option<String>,
    pub target_port: Option<u16>,
    pub auto_start: bool,
    pub vault_id: Option<Id>,
    pub created_at: String,
    pub updated_at: String,
}

/// Input payload for creating or updating a [`PortForward`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortForwardInput {
    pub id: Option<Id>,
    pub label: String,
    pub forward_type: PortForwardType,
    pub host_id: Id,
    pub bind_address: Option<String>,
    pub bind_port: u16,
    pub target_host: Option<String>,
    pub target_port: Option<u16>,
    pub auto_start: bool,
    pub vault_id: Option<Id>,
}

impl Default for PortForwardInput {
    fn default() -> Self {
        Self {
            id: None,
            label: String::new(),
            forward_type: PortForwardType::Local,
            host_id: String::new(),
            bind_address: Some("127.0.0.1".to_string()),
            bind_port: 0,
            target_host: None,
            target_port: None,
            auto_start: false,
            vault_id: None,
        }
    }
}

/// Live runtime state of a [`PortForward`] rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortForwardStatus {
    pub rule_id: Id,
    pub active: bool,
    pub bound_port: Option<u16>,
    pub error: Option<String>,
}

/// Persisted Markdown note optionally linked to a host and/or tags.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    pub id: Id,
    pub title: String,
    pub content: String,
    pub tags: Vec<String>,
    pub vault_id: Option<Id>,
    pub host_id: Option<Id>,
    pub created_at: String,
    pub updated_at: String,
}

/// Input payload for creating or updating a [`Note`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NoteInput {
    pub id: Option<Id>,
    pub title: String,
    pub content: String,
    pub tags: Vec<String>,
    pub vault_id: Option<Id>,
    pub host_id: Option<Id>,
}

/// Terminal transport protocol recorded for a [`SessionLog`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionLogType {
    #[default]
    Ssh,
    Local,
    Telnet,
    Serial,
    Mosh,
}

impl SessionLogType {
    pub const ALL: [Self; 5] = [
        Self::Ssh,
        Self::Local,
        Self::Telnet,
        Self::Serial,
        Self::Mosh,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ssh => "ssh",
            Self::Local => "local",
            Self::Telnet => "telnet",
            Self::Serial => "serial",
            Self::Mosh => "mosh",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Ssh => "SSH",
            Self::Local => "Local",
            Self::Telnet => "Telnet",
            Self::Serial => "Serial",
            Self::Mosh => "Mosh",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ssh" => Some(Self::Ssh),
            "local" => Some(Self::Local),
            "telnet" => Some(Self::Telnet),
            "serial" => Some(Self::Serial),
            "mosh" => Some(Self::Mosh),
            _ => None,
        }
    }
}

/// Recorded terminal session transcript metadata stored in SQLite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionLog {
    pub id: Id,
    pub session_id: String,
    pub session_type: SessionLogType,
    pub host_id: Option<Id>,
    pub host_label: String,
    pub target_address: String,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub byte_count: u64,
    pub file_path: String,
    pub saved: bool,
    pub user_email: Option<String>,
}

/// Input payload for registering a new [`SessionLog`] row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionLogInput {
    pub id: Option<Id>,
    pub session_id: String,
    pub session_type: SessionLogType,
    pub host_id: Option<Id>,
    pub host_label: String,
    pub target_address: String,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
    pub byte_count: u64,
    pub file_path: String,
    pub saved: bool,
    pub user_email: Option<String>,
}

/// Summary returned after pruning or clearing unsaved [`SessionLog`] records.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SessionLogPruneResult {
    pub pruned_count: usize,
    pub freed_bytes: u64,
}

/// Persisted metadata for an active Zero-Knowledge Team Sync account (bearer token &
/// X25519 private key remain exclusively in OS Keychain).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamConfig {
    pub id: String,
    pub server_url: String,
    pub user_id: String,
    pub email: String,
    pub public_key: String,
    pub team_id: Option<String>,
    pub team_name: Option<String>,
    pub team_role: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Persisted host-like built-in Browser profile with isolated persistent Chromium data dir.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserProfile {
    pub id: Id,
    pub label: String,
    pub url: String,
    pub ignore_tls_errors: bool,
    pub tags: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Default)]
pub struct BrowserProfileInput {
    pub label: String,
    pub url: String,
    pub ignore_tls_errors: bool,
    pub tags: Vec<String>,
}

/// Persisted metadata for a shared encrypted Team Vault (`encrypted_key` holds the
/// X25519-wrapped vault symmetric key JSON).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamVault {
    pub id: String,
    pub team_id: String,
    pub name: String,
    pub encrypted_key: String,
    pub role: String,
    pub key_epoch: u32,
    pub rotation_required: bool,
    pub last_version: i64,
    pub last_sync_at: Option<String>,
}

/// Deletion tombstone for propagating deleted shared-vault entities on next sync.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncTombstone {
    pub vault_id: String,
    pub entity_type: String,
    pub entity_id: String,
    pub deleted_at: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemePreference {
    Auto,
    Light,
    #[default]
    Dark,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CursorStylePref {
    #[default]
    Block,
    Bar,
    Underline,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HostsViewPref {
    #[default]
    Grid,
    List,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HostsSortPref {
    #[default]
    Az,
    Recent,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AiProvider {
    #[default]
    Ollama,
    Openai,
    Anthropic,
    Gemini,
    Custom,
}

impl AiProvider {
    pub const ALL: [Self; 5] = [
        Self::Ollama,
        Self::Openai,
        Self::Anthropic,
        Self::Gemini,
        Self::Custom,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ollama => "ollama",
            Self::Openai => "openai",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
            Self::Custom => "custom",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Ollama => "Ollama (Local)",
            Self::Openai => "OpenAI",
            Self::Anthropic => "Anthropic",
            Self::Gemini => "Google Gemini",
            Self::Custom => "OpenAI-Compatible (Custom)",
        }
    }

    pub fn default_base_url(self) -> &'static str {
        match self {
            Self::Ollama => "http://127.0.0.1:11434/v1",
            Self::Openai => "https://api.openai.com/v1",
            Self::Anthropic => "https://api.anthropic.com/v1",
            Self::Gemini => "https://generativelanguage.googleapis.com/v1beta",
            Self::Custom => "http://127.0.0.1:8080/v1",
        }
    }

    pub fn default_model(self) -> &'static str {
        match self {
            Self::Ollama => "llama3.2",
            Self::Openai => "gpt-4o-mini",
            Self::Anthropic => "claude-3-5-sonnet-latest",
            Self::Gemini => "gemini-2.0-flash",
            Self::Custom => "default",
        }
    }

    pub fn requires_api_key(self) -> bool {
        matches!(self, Self::Openai | Self::Anthropic | Self::Gemini)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AiAgentMode {
    Off,
    #[default]
    Readonly,
    Assisted,
}

impl AiAgentMode {
    pub const ALL: [Self; 3] = [Self::Off, Self::Readonly, Self::Assisted];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Readonly => "readonly",
            Self::Assisted => "assisted",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off (Suggestions only)",
            Self::Readonly => "Read-only (Safe checks)",
            Self::Assisted => "Assisted (Confirm destructive)",
        }
    }
}

/// The font that ships with the app.
const DEFAULT_TERMINAL_FONT: &str = "Noto Sans Mono, monospace";
/// The default of Lintas and of Gema up to 1.2. It had no effect in Gema, but every vault
/// stores it, so it does not mean that the user chose these fonts.
const OLD_DEFAULT_TERMINAL_FONT: &str = "Menlo, Consolas, \"DejaVu Sans Mono\", monospace";

fn terminal_font_family<'de, D: serde::Deserializer<'de>>(value: D) -> Result<String, D::Error> {
    let family = String::deserialize(value)?;
    Ok(if family == OLD_DEFAULT_TERMINAL_FONT {
        DEFAULT_TERMINAL_FONT.to_string()
    } else {
        family
    })
}

/// The sizes that Settings offers.
const TERMINAL_FONT_SIZES: std::ops::RangeInclusive<u16> = 10..=26;

/// An imported file may hold any number, and a size of 0 would mean endless columns.
fn terminal_font_size<'de, D: serde::Deserializer<'de>>(value: D) -> Result<u16, D::Error> {
    let size = u16::deserialize(value)?;
    Ok(size.clamp(*TERMINAL_FONT_SIZES.start(), *TERMINAL_FONT_SIZES.end()))
}

/// Application preferences compatible with `Lintas-Terminal`'s `DEFAULT_SETTINGS`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub theme: ThemePreference,
    pub terminal_theme: String,
    #[serde(deserialize_with = "terminal_font_family")]
    pub terminal_font_family: String,
    #[serde(deserialize_with = "terminal_font_size")]
    pub terminal_font_size: u16,
    pub terminal_line_height: f32,
    pub cursor_style: CursorStylePref,
    pub cursor_blink: bool,
    pub scrollback: u32,
    pub copy_on_select: bool,
    pub bell: bool,
    pub keepalive_seconds: u32,
    pub connect_timeout_seconds: u32,
    pub key_import_dir: String,
    pub hosts_view: HostsViewPref,
    pub hosts_sort: HostsSortPref,
    pub log_sessions: bool,
    pub log_retention_days: u32,
    pub max_log_size_mb: u32,
    pub terminal_autocomplete: bool,
    pub save_command_history: bool,
    pub command_history: Vec<String>,
    pub ai_provider: AiProvider,
    pub ai_base_url: String,
    pub ai_model: String,
    pub ai_temperature: f32,
    pub ai_system_prompt: String,
    pub ai_agent_mode: AiAgentMode,
    /// Ask GitHub for a new version once a day. Off unless the user opts in.
    pub auto_check_updates: bool,
    /// Unix seconds of the last update check, `0` if never.
    pub last_update_check: i64,
    /// Try again when a connection is lost.
    pub auto_reconnect: bool,
    /// Open the tabs from last time when Gema starts.
    pub restore_tabs: bool,
    /// Tell when a long command ended in a terminal that is not in view.
    pub notify_commands: bool,
    /// Ask for a password when Gema starts or was not used for a while.
    pub app_lock: bool,
    /// `0` locks only at the start and by hand.
    pub lock_after_minutes: u32,
    /// Save the vault in a private folder once a day, without secrets.
    pub auto_backup: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemePreference::Dark,
            terminal_theme: "termius-dark".to_string(),
            terminal_font_family: DEFAULT_TERMINAL_FONT.to_string(),
            terminal_font_size: 14,
            terminal_line_height: 1.2,
            cursor_style: CursorStylePref::Block,
            cursor_blink: true,
            scrollback: 10_000,
            copy_on_select: false,
            bell: false,
            keepalive_seconds: 30,
            connect_timeout_seconds: 20,
            key_import_dir: "~/.ssh".to_string(),
            hosts_view: HostsViewPref::Grid,
            hosts_sort: HostsSortPref::Az,
            log_sessions: true,
            log_retention_days: 30,
            max_log_size_mb: 10,
            terminal_autocomplete: true,
            save_command_history: true,
            command_history: Vec::new(),
            ai_provider: AiProvider::Ollama,
            ai_base_url: AiProvider::Ollama.default_base_url().to_string(),
            ai_model: AiProvider::Ollama.default_model().to_string(),
            ai_temperature: 0.4,
            ai_system_prompt: String::new(),
            ai_agent_mode: AiAgentMode::Readonly,
            auto_check_updates: false,
            last_update_check: 0,
            auto_reconnect: true,
            restore_tabs: true,
            notify_commands: true,
            app_lock: false,
            lock_after_minutes: 15,
            auto_backup: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_update_debug_never_leaks_plaintext() {
        let update = SecretUpdate::set("top-secret-pw");
        let rendered = format!("{update:?}");
        assert!(!rendered.contains("top-secret-pw"));
        assert!(rendered.contains("REDACTED"));
    }

    #[test]
    fn ssh_key_input_debug_never_leaks_private_key() {
        let input = SshKeyInput {
            id: None,
            label: "work".to_string(),
            key_type: KeyType::Ed25519,
            public_key: "ssh-ed25519 AAAA".to_string(),
            private_key: Zeroizing::new("-----BEGIN OPENSSH PRIVATE KEY-----SECRET".to_string()),
            encrypted: true,
            passphrase: SecretUpdate::set("my-passphrase"),
        };
        let rendered = format!("{input:?}");
        assert!(!rendered.contains("BEGIN OPENSSH PRIVATE KEY"));
        assert!(!rendered.contains("my-passphrase"));
        assert!(rendered.contains("REDACTED"));
    }

    #[test]
    fn the_old_default_font_list_becomes_the_new_default() {
        let family = |json: &str| {
            serde_json::from_str::<Settings>(json)
                .unwrap()
                .terminal_font_family
        };
        let new_default = "Noto Sans Mono, monospace";
        assert_eq!(Settings::default().terminal_font_family, new_default);
        // Every vault stores it, also when the user never chose a font, and it had no effect.
        assert_eq!(
            family(r#"{"terminalFontFamily":"Menlo, Consolas, \"DejaVu Sans Mono\", monospace"}"#),
            new_default
        );
        assert_eq!(family("{}"), new_default);
        let chosen = "Fira Code, Menlo, Consolas, monospace";
        assert_eq!(
            family(&format!(r#"{{"terminalFontFamily":"{chosen}"}}"#)),
            chosen
        );
    }

    #[test]
    fn a_stored_or_imported_font_size_stays_in_range() {
        // A size of 0 would ask for a terminal with endless columns.
        for (stored, expected) in [(0, 10), (9, 10), (16, 16), (27, 26), (65_535, 26)] {
            let json = format!(r#"{{"terminalFontSize":{stored}}}"#);
            let settings: Settings = serde_json::from_str(&json).unwrap();
            assert_eq!(settings.terminal_font_size, expected, "{stored}");
        }
    }

    #[test]
    fn settings_defaults_match_lintas_defaults() {
        let s = Settings::default();
        assert_eq!(ThemePreference::default(), ThemePreference::Dark);
        assert_eq!(s.theme, ThemePreference::Dark);
        assert_eq!(s.terminal_theme, "termius-dark");
        assert_eq!(s.terminal_font_size, 14);
        assert_eq!(s.scrollback, 10_000);
        assert_eq!(s.keepalive_seconds, 30);
        assert_eq!(s.connect_timeout_seconds, 20);
        assert_eq!(s.hosts_view, HostsViewPref::Grid);
        assert_eq!(s.hosts_sort, HostsSortPref::Az);
        assert!(s.terminal_autocomplete);
        assert!(s.save_command_history);
        assert!(s.command_history.is_empty());
        assert_eq!(s.ai_provider, AiProvider::Ollama);
        assert_eq!(s.ai_base_url, "http://127.0.0.1:11434/v1");
        assert_eq!(s.ai_model, "llama3.2");
        assert_eq!(s.ai_agent_mode, AiAgentMode::Readonly);
    }
}
