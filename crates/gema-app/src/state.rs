//! Application state, message routing, Vault CRUD, import/export, and terminal lifecycle.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use gema_ai::agent::{
    run_interactive_agent_turn, AgentProgressEvent, AgentProgressState, AutopilotManager,
    InteractiveAgentOutcome,
};
use gema_ai::audit::{append_audit_entry, AiAuditAction, AiAuditEntry, AiAuditResult};
use gema_ai::classifier::{
    classify_command_for, is_production_host, CommandClassification, CommandDialect, CommandTier,
    EffectiveAgentMode,
};
use gema_ai::client::{
    build_agent_system_prompt, extract_shell_commands, test_connection, AiConversationMessage,
    AiRequestConfig, AiRole,
};
use gema_ai::hermes::{
    hermes_install, HermesLaunchMode, HermesService, HermesSession, HermesStatus,
};
use gema_ai::tools::{
    compute_unified_diff, AgentEnvironmentContext, AgentStepRecord, AgentToolCall, AgentToolOutput,
    AgentToolRequest, ApprovalDecision, BrowserContextSummary,
};
use gema_browser::{
    fetch_fallback_page, find_chromium_binary, normalize_browser_url, BrowserCommand,
    BrowserConsoleEntry, BrowserContextHit, BrowserCursor, BrowserEvent, BrowserMouseButton,
    BrowserNetworkError, FallbackPage,
};
use gema_core::ansi::strip_ansi_sequences;
use gema_core::autocomplete::{
    compute_suggestions, fuzzy_score, record_command_history, AutocompleteSuggestion,
};
use gema_core::credentials::{ResolvedConnection, ResolvedSecrets};
use gema_core::domain::{
    AiAgentMode, AiProvider, BackspaceMode, BrowserProfile, BrowserProfileInput, CursorStylePref,
    Group, GroupInput, Host, HostInput, HostsSortPref, HostsViewPref, Identity, IdentityInput,
    KeyType, KnownHost, Note, NoteInput, PortForward, PortForwardInput, PortForwardStatus,
    PortForwardType, ProxyType, RemoteDesktop, RemoteDesktopInput, RemoteProtocol, SecretUpdate,
    SessionLog, SessionLogType, Settings, Snippet, SnippetInput, SshKey, SshKeyInput, TeamConfig,
    TeamVault, ThemePreference,
};
use gema_core::metrics::ServerMetrics;
use gema_core::quick_connect::{parse_quick_connect, QuickConnectProtocol};
use gema_core::snippets::{parse_snippet_variables, replace_snippet_variables};
use gema_core::{GemaError, HostKeyDecision, TermSize};
use gema_crypto::sync_crypto::public_key_fingerprint;
use gema_crypto::{generate_ssh_key, inspect_private_key, InspectOutcome};
use gema_protocols::{
    default_shell_program, list_serial_ports, SerialConfig, SerialDataBits, SerialFlowControl,
    SerialParity, SerialPortInfo, SerialStopBits, TelnetConfig,
};
use gema_remote::{RemoteEvent, RemoteInput, VncConfig};
use gema_sftp::{
    assert_local_read_allowed, assert_local_write_allowed, download_target, list_local_dir,
    local_chmod, local_delete, local_mkdir, local_read_text, local_rename, local_write_text,
    resolve_local_path, validate_single_name, EntryKind, FileEntry, PathPolicyContext,
    TransferDirection, TransferProgress, TransferState,
};
use gema_ssh::{
    AgentKeyEntry, ConnectionProgress, ConnectionStep, GemaSshAgent, ProxyConfig,
    SecretPromptAnswer, SshInteractiveConfig,
};
use gema_storage::import_export::{
    export_lintas_json, import_known_hosts_text, import_lintas_json, import_ssh_config_text,
    parse_ssh_config, ImportReport,
};
use gema_storage::{
    default_tabby_config_path, detect_local_apps, import_cloud_candidates, import_cloud_file,
    import_external_selection, parse_ansible_inventory, parse_aws_ec2_json,
    parse_digitalocean_json, parse_gcp_compute_json, parse_tabby_config, parse_termius_export,
    read_local_tabby, read_local_termius, CloudHostCandidate, CloudImportReport, CloudProvider,
    DetectedLocalApps, ExternalImportPreview, ExternalPreviewHost, ExternalPreviewKey,
    InMemorySecretStore, OsKeyringStore, VaultStore,
};
use gema_sync::client::{normalize_server_url, ApiTeamMember};
use gema_sync::engine::{
    create_shared_vault, fetch_team_members, generate_team_invite, join_team_with_invite,
    login_account, refresh_account, register_account, share_vault_with_member, sync_vault_now,
    SyncSummary,
};
use gema_sync::share::{
    create_terminal_share, stop_terminal_share, update_terminal_share_mode, CreateShareRequest,
    CreatedShare, ShareAccessMode, ShareHostOutbound,
};
use gema_term::{CellColor, SearchMatch, SearchOptions, TerminalEngine, TerminalSnapshot};
use iced::keyboard;
use iced::widget::canvas::Cache;
use iced::widget::markdown;
use iced::widget::operation;
use iced::widget::pane_grid::{self, Axis};
use iced::widget::text_editor;
use iced::widget::Id as WidgetId;
use iced::{clipboard, event, mouse, window, Point, Size, Subscription, Task, Theme};
use tokio::sync::mpsc;
use zeroize::Zeroizing;

use crate::ai_files::{describe_error, read_local, write_local};
use crate::code_editor::EditorContent;
use crate::icons;
use crate::input::{
    is_app_shortcut, is_broadcast_shortcut, is_command_palette_shortcut, is_settings_shortcut,
    match_terminal_shortcut, shortcut_hint, EditorCommand, ShortcutHint, TerminalShortcut,
    WindowShortcut,
};
use crate::paths::{
    default_ai_logs_dir, default_session_logs_dir, default_vault_db_path, other_home_dir,
    resolve_data_dir, user_home_dir, write_private_file,
};
use crate::session_bridge::{
    BridgeEvent, ExecShellKind, HopLaunchSpec, PendingAiApproval, PendingPrompt, PromptKind,
    PromptReply, RdpLaunch, SessionBridge, SessionCommand, SftpCommand, SftpPaneSide,
    VncTunnelPlan,
};
use crate::session_logger::{SessionLogStartMeta, SessionLoggerHandle};
use crate::sftp_editor::{SftpEditorDoc, EDITOR_WINDOW_SIZE};
use crate::terminal_font::TerminalFont;
use crate::terminal_view::TerminalMessage;
use crate::theme::{resolve_terminal_theme, TerminalThemeDef, ThemeMode, TERMINAL_THEMES};
use crate::views;

const DEFAULT_SCROLLBACK_LIMIT: usize = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultSection {
    Hosts,
    RemoteDesktop,
    Keychain,
    PortForwarding,
    Snippets,
    Notes,
    KnownHosts,
    Logs,
    Browser,
    Hermes,
}

impl VaultSection {
    pub const ALL: [Self; 10] = [
        Self::Hosts,
        Self::RemoteDesktop,
        Self::Keychain,
        Self::PortForwarding,
        Self::Snippets,
        Self::Notes,
        Self::KnownHosts,
        Self::Logs,
        Self::Browser,
        Self::Hermes,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Hosts => "Hosts",
            Self::RemoteDesktop => "Remote Desktop",
            Self::Keychain => "Keychain",
            Self::PortForwarding => "Port Forwarding",
            Self::Snippets => "Snippets",
            Self::Notes => "Notes",
            Self::KnownHosts => "Known Hosts",
            Self::Logs => "Logs",
            Self::Browser => "Browser",
            Self::Hermes => "Hermes Agent",
        }
    }

    pub fn icon_bytes(self) -> &'static [u8] {
        match self {
            Self::Hosts => icons::SERVER,
            Self::RemoteDesktop => icons::MONITOR,
            Self::Keychain => icons::KEY,
            Self::PortForwarding => icons::ARROWS_LR,
            Self::Snippets => icons::BRACES,
            Self::Notes => icons::NOTEBOOK,
            Self::KnownHosts => icons::FINGERPRINT,
            Self::Logs => icons::HISTORY,
            Self::Browser => icons::GLOBE,
            Self::Hermes => icons::BOT,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveTab {
    Vaults,
    Sftp,
    Settings,
    Session(u64),
    Browser(u64),
    Log(u64),
    Remote(u64),
}

#[derive(Debug, Clone)]
pub enum RemoteStatus {
    Connecting,
    Connected,
    Failed(String),
    Disconnected,
}

impl RemoteStatus {
    /// A session that ended (error or clean close) can be started again.
    pub fn can_reconnect(&self) -> bool {
        matches!(self, Self::Failed(_) | Self::Disconnected)
    }
}

/// One open remote-desktop (VNC) tab: the CPU framebuffer plus the GPU image handle.
/// How long the window must keep one size before the remote desktop is asked
/// to follow it, so dragging a window edge does not flood the server.
pub const FIT_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(300);

/// Minimum time between image uploads for a desktop of this many pixels. The
/// changed tiles are copied and re-uploaded to the GPU, so in the worst case (all
/// of them) big desktops cost more and are refreshed less often.
pub fn upload_interval(pixels: usize) -> std::time::Duration {
    let ms = match pixels {
        0..=1_500_000 => 33,
        1_500_001..=2_500_000 => 50,
        2_500_001..=4_500_000 => 80,
        4_500_001..=9_000_000 => 120,
        _ => 250,
    };
    std::time::Duration::from_millis(ms)
}

pub struct RemoteTab {
    pub id: u64,
    pub protocol: RemoteProtocol,
    /// Saved connection this tab was opened from.
    pub remote_id: String,
    pub title: String,
    pub status: RemoteStatus,
    pub framebuffer: gema_remote::Framebuffer,
    pub image: crate::remote::TiledImage,
    pub dirty: bool,
    pub input_tx: tokio::sync::mpsc::UnboundedSender<RemoteInput>,
    /// Two-way clipboard sync. Off by default and never persisted: it is a
    /// per-session choice, because remote clipboard text is untrusted.
    pub clipboard_sync: bool,
    /// Last text moved in either direction, to stop copies bouncing back.
    pub last_clipboard: Option<String>,
    /// Input held back while the local clipboard is being read, so a fast
    /// paste cannot overtake the text it is meant to paste. Released by the
    /// clipboard answer, or by the tick after [`CLIPBOARD_HOLD`].
    pub held_input: Option<(Instant, Vec<RemoteInput>)>,
    /// Ask the server to resize its desktop to the window. Off by default
    /// because it changes the remote machine's resolution.
    pub fit_to_window: bool,
    /// Size of the canvas area in pixels, as last reported by the view.
    pub viewport: (u16, u16),
    /// The size we last asked the server for (a denied request is not retried).
    pub last_fit_request: Option<(u16, u16)>,
    /// A window size waiting to prove steady, with when it was first seen.
    pub pending_fit: Option<((u16, u16), Instant)>,
    /// Remote pointer shape drawn locally, so it never lags. `None` while the
    /// server paints the pointer itself or hides it.
    pub pointer: Option<crate::remote::PointerImage>,
    /// When the image was last rebuilt, for upload throttling.
    pub last_upload: Option<Instant>,
}

/// Longest a slow clipboard may delay remote input.
const CLIPBOARD_HOLD: std::time::Duration = std::time::Duration::from_millis(250);

impl RemoteTab {
    /// Sends any input held back for the clipboard, in its original order.
    fn release_held_input(&mut self) {
        for input in self.held_input.take().into_iter().flat_map(|(_, v)| v) {
            let _ = self.input_tx.send(input);
        }
    }

    /// Whether the window differs from the desktop and the server was not asked
    /// about this size yet.
    fn wants_fit(&self) -> bool {
        self.fit_to_window
            && matches!(self.status, RemoteStatus::Connected)
            && self.viewport != (0, 0)
            && self.viewport != (self.framebuffer.width(), self.framebuffer.height())
            && self.last_fit_request != Some(self.viewport)
    }

    /// Whether [`Message::RemoteTick`] has work to do. Every message redraws the
    /// window, so an idle desktop must not tick.
    pub fn needs_tick(&self) -> bool {
        self.dirty || self.held_input.is_some() || self.wants_fit()
    }

    /// Decides whether to ask the server to resize now. Returns the size once
    /// the window has kept it for [`FIT_DEBOUNCE`], and only once per size.
    pub fn fit_request(&mut self, now: Instant) -> Option<(u16, u16)> {
        let target = self.viewport;
        if !self.wants_fit() {
            self.pending_fit = None;
            return None;
        }
        match self.pending_fit {
            Some((size, since)) if size == target => {
                if now.saturating_duration_since(since) >= FIT_DEBOUNCE {
                    self.pending_fit = None;
                    self.last_fit_request = Some(target);
                    Some(target)
                } else {
                    None
                }
            }
            _ => {
                self.pending_fit = Some((target, now));
                None
            }
        }
    }

    /// Clipboard text received from the remote machine. Returns the cleaned
    /// text to put on the local clipboard, or `None` when sync is off, nothing
    /// usable is left, or it is the text we just exchanged.
    pub fn accept_remote_clipboard(&mut self, text: &str) -> Option<String> {
        if !self.clipboard_sync {
            return None;
        }
        let clean = crate::remote::sanitize_remote_clipboard(text)?;
        if self.last_clipboard.as_deref() == Some(clean.as_str()) {
            return None;
        }
        self.last_clipboard = Some(clean.clone());
        Some(clean)
    }

    /// Local clipboard text that should now be offered to the remote machine.
    /// `Ok(None)` means there is nothing new to send.
    pub fn prepare_local_clipboard(
        &mut self,
        text: &str,
    ) -> Result<Option<String>, crate::remote::ClipboardSkip> {
        if !self.clipboard_sync || self.last_clipboard.as_deref() == Some(text) {
            return Ok(None);
        }
        let ready = crate::remote::clipboard_for_remote(text)?;
        self.last_clipboard = Some(ready.clone());
        Ok(Some(ready))
    }

    /// Applies a remote event; returns true when the status or pixels changed.
    pub fn apply_event(&mut self, event: RemoteEvent) {
        match event {
            RemoteEvent::Resize { .. } => {
                if let Some(changed) = self.framebuffer.apply(&event) {
                    self.status = RemoteStatus::Connected;
                    self.mark_changed(changed);
                }
            }
            RemoteEvent::Frame { .. } | RemoteEvent::Copy { .. } => {
                if let Some(changed) = self.framebuffer.apply(&event) {
                    self.mark_changed(changed);
                }
            }
            RemoteEvent::Disconnected(reason) => {
                self.status = match reason {
                    Some(err) => RemoteStatus::Failed(err),
                    None => RemoteStatus::Disconnected,
                };
            }
            RemoteEvent::Cursor(shape) => {
                self.pointer = shape.as_ref().map(crate::remote::PointerImage::new);
            }
            // Clipboard text is routed by the app (it needs the local clipboard).
            RemoteEvent::Clipboard(_) | RemoteEvent::Bell => {}
        }
    }

    /// Rebuilds the GPU image from the framebuffer if pixels changed and the
    /// previous upload is old enough for this desktop size. Returns whether an
    /// upload happened; a skipped one stays pending (`dirty`).
    pub fn refresh_image_at(&mut self, now: Instant) -> bool {
        if !self.dirty {
            return false;
        }
        let pixels = usize::from(self.framebuffer.width()) * usize::from(self.framebuffer.height());
        if let Some(last) = self.last_upload {
            if now.saturating_duration_since(last) < upload_interval(pixels) {
                return false;
            }
        }
        self.last_upload = Some(now);
        self.refresh_image();
        true
    }

    /// Rebuilds the changed parts of the GPU image from the framebuffer.
    pub fn refresh_image(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        self.image.refresh(&self.framebuffer);
    }

    fn mark_changed(&mut self, changed: gema_remote::Rect) {
        let size = (self.framebuffer.width(), self.framebuffer.height());
        self.image.mark(size, changed);
        self.dirty = true;
    }
}

#[derive(Debug, Clone)]
pub struct OpenLogTab {
    pub id: u64,
    pub log_id: String,
    pub title: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsSection {
    Terminal,
    Ai,
    Connection,
    Keychain,
    Shortcuts,
    Logs,
    Theme,
    Data,
    Sync,
    About,
}

impl SettingsSection {
    pub const ALL: [Self; 10] = [
        Self::Terminal,
        Self::Ai,
        Self::Connection,
        Self::Keychain,
        Self::Shortcuts,
        Self::Logs,
        Self::Theme,
        Self::Data,
        Self::Sync,
        Self::About,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Terminal => "Terminal",
            Self::Ai => "AI Assistant",
            Self::Connection => "Connection",
            Self::Keychain => "Keychain",
            Self::Shortcuts => "Shortcuts",
            Self::Logs => "Logs",
            Self::Theme => "Theme",
            Self::Data => "Data",
            Self::Sync => "Team & Sync",
            Self::About => "About",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::Terminal => "Fonts, cursor styles, terminal themes and buffer behavior",
            Self::Ai => {
                "Configure LLM provider, endpoint URL, API key, and terminal agent behavior"
            }
            Self::Connection => "SSH timeouts, keepalive packets and network handling",
            Self::Keychain => "OS hardware keychain encryption and private key import",
            Self::Shortcuts => "Global keyboard shortcuts and terminal navigation keys",
            Self::Logs => "Session recording, log retention policy, and storage cleanup",
            Self::Theme => "Application appearance (System / Light / Dark) and color palette",
            Self::Data => "Export and import hosts, identities, keys, and settings",
            Self::Sync => "Self-hosted Team Server connection, E2EE sync, and team members",
            Self::About => "Application version, runtime environment, and diagnostics",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TerminalDrawerTab {
    #[default]
    Actions,
    Snippets,
    History,
    Metrics,
    Themes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PfSortPref {
    #[default]
    Az,
    Za,
    Newest,
    Oldest,
}

impl PfSortPref {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Az => "A-Z",
            Self::Za => "Z-A",
            Self::Newest => "Newest",
            Self::Oldest => "Oldest",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Az => Self::Za,
            Self::Za => Self::Newest,
            Self::Newest => Self::Oldest,
            Self::Oldest => Self::Az,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastTone {
    Success,
    Info,
    Warning,
    Danger,
}

impl ToastTone {
    pub fn default_duration(self) -> Duration {
        match self {
            Self::Success | Self::Info => Duration::from_millis(3000),
            Self::Warning => Duration::from_millis(4000),
            Self::Danger => Duration::from_millis(5000),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub id: u64,
    pub tone: ToastTone,
    pub text: String,
    pub created_at: Instant,
    pub duration: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VaultSwitcherAnchor {
    #[default]
    HostsToolbar,
    DrawerHeader,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NewTeamVaultModal {
    pub name: String,
    pub busy: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ContextMenuItem {
    pub label: String,
    pub icon: Option<&'static [u8]>,
    pub danger: bool,
    pub divider_before: bool,
    pub action: Box<Message>,
}

#[derive(Debug, Clone)]
pub struct ContextMenuState {
    pub window_id: Option<window::Id>,
    pub position: Point,
    pub items: Vec<ContextMenuItem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitDropZone {
    Left,
    Right,
    Top,
    Bottom,
}

impl SplitDropZone {
    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "Split Left",
            Self::Right => "Split Right",
            Self::Top => "Split Top",
            Self::Bottom => "Split Bottom",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabDropKind {
    MergeSplit,
    ReorderBefore,
    ReorderAfter,
}

#[derive(Debug, Clone)]
pub struct TabDragState {
    pub source_tab_id: u64,
    pub source_window: Option<window::Id>,
    pub press_pos: Point,
    pub current_pos: Point,
    pub current_window: Option<window::Id>,
    pub active: bool,
    pub hovered_tab: Option<(u64, TabDropKind)>,
    pub hover_started_at: Option<(u64, Instant)>,
    pub hovered_pane: Option<(u64, pane_grid::Pane, SplitDropZone)>,
    pub cursor_outside_window: bool,
}

#[derive(Debug, Clone)]
pub struct DetachedTerminalWindow {
    pub window_id: window::Id,
    pub active_session_id: u64,
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoveConfirmModal {
    RemoteDesktop(String),
    Host(String),
    Group(String),
    Key(String),
    Identity(String),
    Snippet(String),
    PortForward(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportStep {
    SelectFormat,
    UploadFile,
    Preview,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalImportTarget {
    Termius,
    Tabby,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportFormat {
    SshConfig,
    Termius,
    Tabby,
    Csv,
    Putty,
    MobaXterm,
    SecureCrt,
    AwsEc2,
    DigitalOcean,
    Gcp,
    Ansible,
    LintasJson,
}

impl ImportFormat {
    pub const ALL_TILES: [Self; 11] = [
        Self::SshConfig,
        Self::Termius,
        Self::Tabby,
        Self::Csv,
        Self::Putty,
        Self::MobaXterm,
        Self::SecureCrt,
        Self::AwsEc2,
        Self::DigitalOcean,
        Self::Gcp,
        Self::Ansible,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::SshConfig => "~/.ssh/config",
            Self::Termius => "Termius",
            Self::Tabby => "Tabby",
            Self::Csv => "CSV",
            Self::Putty => "PuTTY",
            Self::MobaXterm => "MobaXterm",
            Self::SecureCrt => "SecureCRT",
            Self::AwsEc2 => "AWS EC2",
            Self::DigitalOcean => "DigitalOcean",
            Self::Gcp => "Google Cloud",
            Self::Ansible => "Ansible",
            Self::LintasJson => "Gema Vault Backup",
        }
    }

    pub const fn badge_hint(self) -> &'static str {
        match self {
            Self::SshConfig => "OpenSSH client config (~/.ssh/config)",
            Self::Termius => "Termius JSON export (termius-local-export) or Termius CSV",
            Self::Tabby => "Tabby config.yaml (with optional encrypted vault unlock)",
            Self::Csv => "Comma-separated hosts (label,address,port,user,tags)",
            Self::Putty => "PuTTY .reg session export",
            Self::MobaXterm => "MobaXterm .mxtsessions INI export",
            Self::SecureCrt => "SecureCRT exported host list",
            Self::AwsEc2 => "AWS EC2 describe-instances JSON",
            Self::DigitalOcean => "DigitalOcean droplets JSON",
            Self::Gcp => "Google Cloud instances list JSON",
            Self::Ansible => "Ansible INI, YAML, or JSON inventory",
            Self::LintasJson => "Gema Vault backup archive (.gema.json / .json)",
        }
    }

    pub fn default_path(self) -> String {
        match self {
            Self::SshConfig => user_home_dir()
                .join(".ssh")
                .join("config")
                .to_string_lossy()
                .into_owned(),
            Self::Tabby => default_tabby_config_path().to_string_lossy().into_owned(),
            _ => String::new(),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct ImportPreviewHost {
    pub id: usize,
    pub label: String,
    pub address: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<Zeroizing<String>>,
    pub has_password: bool,
    pub identity_file: Option<String>,
    pub proxy_jump: Option<String>,
    pub os_hint: Option<String>,
    pub tags: Vec<String>,
    pub selected: bool,
}

impl std::fmt::Debug for ImportPreviewHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImportPreviewHost")
            .field("id", &self.id)
            .field("label", &self.label)
            .field("address", &self.address)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "[REDACTED]"))
            .field("has_password", &self.has_password)
            .field("identity_file", &self.identity_file)
            .field("proxy_jump", &self.proxy_jump)
            .field("os_hint", &self.os_hint)
            .field("tags", &self.tags)
            .field("selected", &self.selected)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct ImportPreviewKey {
    pub id: usize,
    pub external_id: String,
    pub label: String,
    pub path: String,
    pub key_type: String,
    pub private_key: Option<Zeroizing<String>>,
    pub passphrase: Option<Zeroizing<String>>,
    pub selected: bool,
}

impl std::fmt::Debug for ImportPreviewKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImportPreviewKey")
            .field("id", &self.id)
            .field("external_id", &self.external_id)
            .field("label", &self.label)
            .field("path", &self.path)
            .field("key_type", &self.key_type)
            .field(
                "private_key",
                &self.private_key.as_ref().map(|_| "[REDACTED]"),
            )
            .field(
                "passphrase",
                &self.passphrase.as_ref().map(|_| "[REDACTED]"),
            )
            .field("selected", &self.selected)
            .finish()
    }
}

#[derive(Debug, Clone)]
pub struct ImportModalState {
    pub step: ImportStep,
    pub format: Option<ImportFormat>,
    pub file_path: String,
    pub password: String,
    pub filter: String,
    pub preview_hosts: Vec<ImportPreviewHost>,
    pub preview_keys: Vec<ImportPreviewKey>,
    pub hosts_expanded: bool,
    pub keys_expanded: bool,
    pub detected_apps: DetectedLocalApps,
    pub needs_vault_passphrase: bool,
    pub vault_passphrase: String,
    pub vault_error: Option<String>,
    pub auto_import_source: Option<LocalImportTarget>,
    pub source_label: String,
    pub error: Option<String>,
}

impl Default for ImportModalState {
    fn default() -> Self {
        Self {
            step: ImportStep::SelectFormat,
            format: None,
            file_path: String::new(),
            password: String::new(),
            filter: String::new(),
            preview_hosts: Vec::new(),
            preview_keys: Vec::new(),
            hosts_expanded: true,
            keys_expanded: true,
            detected_apps: DetectedLocalApps::default(),
            needs_vault_passphrase: false,
            vault_passphrase: String::new(),
            vault_error: None,
            auto_import_source: None,
            source_label: String::new(),
            error: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct HostDraft {
    pub editing_id: Option<String>,
    pub label: String,
    pub address: String,
    pub port: String,
    pub group_id: Option<String>,
    pub username: String,
    pub password: String,
    pub clear_password: bool,
    pub has_existing_password: bool,
    pub identity_id: Option<String>,
    pub key_id: Option<String>,
    pub jump_host_id: Option<String>,
    pub theme: Option<String>,
    pub startup_snippet_id: Option<String>,
    pub backspace: BackspaceMode,
    pub agent_forwarding: bool,
    pub mosh_enabled: bool,
    pub telnet_enabled: bool,
    pub telnet_port: String,
    pub telnet_username: String,
    pub telnet_password: String,
    pub clear_telnet_password: bool,
    pub has_existing_telnet_password: bool,
    pub proxy_type: Option<ProxyType>,
    pub proxy_host: String,
    pub proxy_port: String,
    pub proxy_username: String,
    pub proxy_password: String,
    pub clear_proxy_password: bool,
    pub has_existing_proxy_password: bool,
    pub tags: String,
    pub tag_input: String,
    pub os_hint: Option<String>,
    pub favorite: bool,
    pub env_vars: String,
    pub utf8: bool,
    pub show_password: bool,
    pub show_telnet_password: bool,
    pub show_proxy_password: bool,
    pub show_auth_section: bool,
    pub show_theme_picker: bool,
    pub show_env_row: bool,
    pub show_proxy_row: bool,
    pub error: Option<String>,
}

impl HostDraft {
    pub fn empty(group_id: Option<String>) -> Self {
        Self {
            editing_id: None,
            label: String::new(),
            address: String::new(),
            port: String::new(),
            group_id,
            username: String::new(),
            password: String::new(),
            clear_password: false,
            has_existing_password: false,
            identity_id: None,
            key_id: None,
            jump_host_id: None,
            theme: None,
            startup_snippet_id: None,
            backspace: BackspaceMode::Default,
            agent_forwarding: false,
            mosh_enabled: false,
            telnet_enabled: false,
            telnet_port: String::new(),
            telnet_username: String::new(),
            telnet_password: String::new(),
            clear_telnet_password: false,
            has_existing_telnet_password: false,
            proxy_type: None,
            proxy_host: String::new(),
            proxy_port: String::new(),
            proxy_username: String::new(),
            proxy_password: String::new(),
            clear_proxy_password: false,
            has_existing_proxy_password: false,
            tags: String::new(),
            tag_input: String::new(),
            os_hint: None,
            favorite: false,
            env_vars: String::new(),
            utf8: true,
            show_password: false,
            show_telnet_password: false,
            show_proxy_password: false,
            show_auth_section: false,
            show_theme_picker: false,
            show_env_row: false,
            show_proxy_row: false,
            error: None,
        }
    }

    pub fn from_host(host: &Host) -> Self {
        let show_auth_section = host.identity_id.is_some() || host.key_id.is_some();
        let show_proxy_row = host.proxy_type.is_some();
        Self {
            editing_id: Some(host.id.clone()),
            label: host.label.clone(),
            address: host.address.clone(),
            port: host.port.map(|p| p.to_string()).unwrap_or_default(),
            group_id: host.group_id.clone(),
            username: host.username.clone().unwrap_or_default(),
            password: String::new(),
            clear_password: false,
            has_existing_password: host.has_password,
            identity_id: host.identity_id.clone(),
            key_id: host.key_id.clone(),
            jump_host_id: host.jump_host_id.clone(),
            theme: host.theme.clone(),
            startup_snippet_id: host.startup_snippet_id.clone(),
            backspace: host.backspace,
            agent_forwarding: host.agent_forwarding,
            mosh_enabled: host.mosh_enabled,
            telnet_enabled: host.telnet_enabled,
            telnet_port: host.telnet_port.map(|p| p.to_string()).unwrap_or_default(),
            telnet_username: host.telnet_username.clone().unwrap_or_default(),
            telnet_password: String::new(),
            clear_telnet_password: false,
            has_existing_telnet_password: host.has_telnet_password,
            proxy_type: host.proxy_type,
            proxy_host: host.proxy_host.clone().unwrap_or_default(),
            proxy_port: host.proxy_port.map(|p| p.to_string()).unwrap_or_default(),
            proxy_username: host.proxy_username.clone().unwrap_or_default(),
            proxy_password: String::new(),
            clear_proxy_password: false,
            has_existing_proxy_password: host.has_proxy_password,
            tags: host.tags.join(", "),
            tag_input: String::new(),
            os_hint: host.os_hint.clone(),
            favorite: host.favorite,
            env_vars: String::new(),
            utf8: true,
            show_password: false,
            show_telnet_password: false,
            show_proxy_password: false,
            show_auth_section,
            show_theme_picker: false,
            show_env_row: false,
            show_proxy_row,
            error: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct GroupDraft {
    pub editing_id: Option<String>,
    pub name: String,
    pub parent_id: Option<String>,
    pub default_username: String,
    pub default_port: String,
    pub default_identity_id: Option<String>,
    pub theme: Option<String>,
    pub show_theme_picker: bool,
    pub error: Option<String>,
}

impl GroupDraft {
    pub fn empty(parent_id: Option<String>) -> Self {
        Self {
            editing_id: None,
            name: String::new(),
            parent_id,
            default_username: String::new(),
            default_port: String::new(),
            default_identity_id: None,
            theme: None,
            show_theme_picker: false,
            error: None,
        }
    }

    pub fn from_group(group: &Group) -> Self {
        Self {
            editing_id: Some(group.id.clone()),
            name: group.name.clone(),
            parent_id: group.parent_id.clone(),
            default_username: group.default_username.clone().unwrap_or_default(),
            default_port: group
                .default_port
                .map(|p| p.to_string())
                .unwrap_or_default(),
            default_identity_id: group.default_identity_id.clone(),
            theme: group.theme.clone(),
            show_theme_picker: false,
            error: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct IdentityDraft {
    pub editing_id: Option<String>,
    pub label: String,
    pub username: String,
    pub password: String,
    pub show_password: bool,
    pub clear_password: bool,
    pub has_existing_password: bool,
    pub key_id: Option<String>,
    pub show_key_selector: bool,
    pub error: Option<String>,
}

impl IdentityDraft {
    pub fn empty() -> Self {
        Self {
            editing_id: None,
            label: String::new(),
            username: String::new(),
            password: String::new(),
            show_password: false,
            clear_password: false,
            has_existing_password: false,
            key_id: None,
            show_key_selector: false,
            error: None,
        }
    }

    pub fn from_identity(identity: &Identity) -> Self {
        Self {
            editing_id: Some(identity.id.clone()),
            label: identity.label.clone(),
            username: identity.username.clone(),
            password: String::new(),
            show_password: false,
            clear_password: false,
            has_existing_password: identity.has_password,
            key_id: identity.key_id.clone(),
            show_key_selector: identity.key_id.is_some(),
            error: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyDraftMode {
    Generate,
    Import,
    Fido2,
    Edit,
}

#[derive(Debug, Clone)]
pub struct KeyDraft {
    pub editing_id: Option<String>,
    pub mode: KeyDraftMode,
    pub focus_certificate: bool,
    pub label: String,
    pub key_type: KeyType,
    pub comment: String,
    pub passphrase: String,
    pub show_passphrase: bool,
    pub clear_passphrase: bool,
    pub pem_input: String,
    pub pubkey_input: String,
    pub cert_input: String,
    pub public_key_preview: String,
    pub error: Option<String>,
}

impl KeyDraft {
    pub fn new_generate() -> Self {
        Self {
            editing_id: None,
            mode: KeyDraftMode::Generate,
            focus_certificate: false,
            label: String::new(),
            key_type: KeyType::Ed25519,
            comment: String::new(),
            passphrase: String::new(),
            show_passphrase: false,
            clear_passphrase: false,
            pem_input: String::new(),
            pubkey_input: String::new(),
            cert_input: String::new(),
            public_key_preview: String::new(),
            error: None,
        }
    }

    pub fn new_import() -> Self {
        Self {
            mode: KeyDraftMode::Import,
            ..Self::new_generate()
        }
    }

    pub fn new_certificate() -> Self {
        Self {
            mode: KeyDraftMode::Import,
            focus_certificate: true,
            ..Self::new_generate()
        }
    }

    pub fn new_fido2() -> Self {
        Self {
            mode: KeyDraftMode::Fido2,
            key_type: KeyType::EcdsaSk,
            ..Self::new_generate()
        }
    }

    pub fn from_key(key: &SshKey) -> Self {
        Self {
            editing_id: Some(key.id.clone()),
            mode: KeyDraftMode::Edit,
            focus_certificate: false,
            label: key.label.clone(),
            key_type: key.key_type,
            comment: String::new(),
            passphrase: String::new(),
            show_passphrase: false,
            clear_passphrase: false,
            pem_input: String::new(),
            pubkey_input: String::new(),
            cert_input: String::new(),
            public_key_preview: key.public_key.clone(),
            error: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SnippetDraft {
    pub editing_id: Option<String>,
    pub label: String,
    pub text: String,
    pub tags: String,
    pub error: Option<String>,
}

impl SnippetDraft {
    pub fn empty() -> Self {
        Self {
            editing_id: None,
            label: String::new(),
            text: String::new(),
            tags: String::new(),
            error: None,
        }
    }

    pub fn from_snippet(snippet: &Snippet) -> Self {
        Self {
            editing_id: Some(snippet.id.clone()),
            label: snippet.label.clone(),
            text: snippet.text.clone(),
            tags: snippet.tags.join(", "),
            error: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PfWizardStep {
    #[default]
    Type,
    Bind,
    Host,
    Target,
    Label,
}

#[derive(Debug, Clone)]
pub struct PortForwardDraft {
    pub editing_id: Option<String>,
    pub label: String,
    pub forward_type: PortForwardType,
    pub host_id: Option<String>,
    pub bind_address: String,
    pub bind_port: String,
    pub target_host: String,
    pub target_port: String,
    pub auto_start: bool,
    pub is_wizard: bool,
    pub step: PfWizardStep,
    pub host_search: String,
    pub error: Option<String>,
}

impl PortForwardDraft {
    pub fn empty(forward_type: PortForwardType, default_host_id: Option<String>) -> Self {
        let default_bind = if forward_type == PortForwardType::Remote {
            "0.0.0.0"
        } else {
            "127.0.0.1"
        };
        Self {
            editing_id: None,
            label: String::new(),
            forward_type,
            host_id: default_host_id,
            bind_address: default_bind.to_string(),
            bind_port: String::new(),
            target_host: "127.0.0.1".to_string(),
            target_port: String::new(),
            auto_start: false,
            is_wizard: true,
            step: PfWizardStep::Type,
            host_search: String::new(),
            error: None,
        }
    }

    pub fn from_port_forward(pf: &PortForward) -> Self {
        Self {
            editing_id: Some(pf.id.clone()),
            label: pf.label.clone(),
            forward_type: pf.forward_type,
            host_id: Some(pf.host_id.clone()),
            bind_address: pf.bind_address.clone(),
            bind_port: pf.bind_port.to_string(),
            target_host: pf.target_host.clone().unwrap_or_default(),
            target_port: pf.target_port.map(|p| p.to_string()).unwrap_or_default(),
            auto_start: pf.auto_start,
            is_wizard: false,
            step: PfWizardStep::Type,
            host_search: String::new(),
            error: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SnippetVarInput {
    pub name: String,
    pub default_value: String,
    pub value: String,
}

#[derive(Debug, Clone)]
pub struct SnippetRunModalState {
    pub label: String,
    pub raw_text: String,
    pub target_tab_id: u64,
    pub target_pane_id: u64,
    pub vars: Vec<SnippetVarInput>,
}

impl SnippetRunModalState {
    pub fn rendered_command(&self) -> String {
        let mut map = HashMap::new();
        for v in &self.vars {
            let trimmed = v.value.trim();
            if !trimmed.is_empty() {
                map.insert(v.name.clone(), v.value.clone());
            } else if !v.default_value.is_empty() {
                map.insert(v.name.clone(), v.default_value.clone());
            }
        }
        replace_snippet_variables(&self.raw_text, &map)
    }
}

#[derive(Debug, Clone, Default)]
pub struct PaneFindState {
    pub open: bool,
    pub query: String,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
    pub matches: Vec<SearchMatch>,
    pub current_index: Option<usize>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SftpPaneMode {
    Local,
    Disconnected,
    Connecting { host_id: String, host_label: String },
    Remote { host_id: String, host_label: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SftpSortColumn {
    #[default]
    Name,
    Modified,
    Size,
    Kind,
}

pub fn entry_kind_label(entry: &FileEntry) -> String {
    match entry.kind {
        EntryKind::Dir => "folder".to_string(),
        EntryKind::Symlink => "symlink".to_string(),
        EntryKind::File | EntryKind::Other => Path::new(&entry.name)
            .extension()
            .and_then(|e| e.to_str())
            .filter(|e| !e.is_empty())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_else(|| "file".to_string()),
    }
}

pub struct SftpPaneState {
    pub mode: SftpPaneMode,
    pub generation: u64,
    pub current_path: String,
    pub path_input: String,
    pub filter: String,
    pub show_hidden: bool,
    pub sort_column: SftpSortColumn,
    pub sort_asc: bool,
    pub entries: Vec<FileEntry>,
    pub selected_path: Option<String>,
    pub selected_paths: HashSet<String>,
    pub last_click: Option<(String, Instant)>,
    pub history_back: Vec<String>,
    pub history_forward: Vec<String>,
    pub actions_menu_open: bool,
    pub bookmarks_menu_open: bool,
    pub host_picker_open: bool,
    pub host_picker_search: String,
    pub host_picker_group_id: Option<String>,
    pub connection_logs: Vec<String>,
    pub connect_step: usize,
    pub loading: bool,
    pub loaded_once: bool,
    pub error: Option<String>,
    pub cmd_tx: Option<mpsc::UnboundedSender<SftpCommand>>,
}

impl SftpPaneState {
    fn new_local(home_dir: &Path) -> Self {
        let initial = home_dir.to_string_lossy().to_string();
        Self {
            mode: SftpPaneMode::Local,
            generation: 0,
            current_path: initial.clone(),
            path_input: initial,
            filter: String::new(),
            show_hidden: false,
            sort_column: SftpSortColumn::Name,
            sort_asc: true,
            entries: Vec::new(),
            selected_path: None,
            selected_paths: HashSet::new(),
            last_click: None,
            history_back: Vec::new(),
            history_forward: Vec::new(),
            actions_menu_open: false,
            bookmarks_menu_open: false,
            host_picker_open: false,
            host_picker_search: String::new(),
            host_picker_group_id: None,
            connection_logs: Vec::new(),
            connect_step: 0,
            loading: false,
            loaded_once: false,
            error: None,
            cmd_tx: None,
        }
    }

    fn new_disconnected() -> Self {
        Self {
            mode: SftpPaneMode::Disconnected,
            generation: 0,
            current_path: String::new(),
            path_input: String::new(),
            filter: String::new(),
            show_hidden: false,
            sort_column: SftpSortColumn::Name,
            sort_asc: true,
            entries: Vec::new(),
            selected_path: None,
            selected_paths: HashSet::new(),
            last_click: None,
            history_back: Vec::new(),
            history_forward: Vec::new(),
            actions_menu_open: false,
            bookmarks_menu_open: false,
            host_picker_open: false,
            host_picker_search: String::new(),
            host_picker_group_id: None,
            connection_logs: Vec::new(),
            connect_step: 0,
            loading: false,
            loaded_once: false,
            error: None,
            cmd_tx: None,
        }
    }

    pub fn visible_entries(&self) -> Vec<&FileEntry> {
        let q = self.filter.trim().to_ascii_lowercase();
        let mut out: Vec<&FileEntry> = self
            .entries
            .iter()
            .filter(|e| {
                if !self.show_hidden && e.name.starts_with('.') {
                    return false;
                }
                if q.is_empty() {
                    return true;
                }
                e.name.to_ascii_lowercase().contains(&q)
            })
            .collect();

        out.sort_by(|a, b| {
            let dir_a = a.kind == EntryKind::Dir;
            let dir_b = b.kind == EntryKind::Dir;
            dir_b.cmp(&dir_a).then_with(|| {
                let ord = match self.sort_column {
                    SftpSortColumn::Name => a
                        .name
                        .to_ascii_lowercase()
                        .cmp(&b.name.to_ascii_lowercase()),
                    SftpSortColumn::Size => a.size.cmp(&b.size),
                    SftpSortColumn::Modified => a.modified_epoch.cmp(&b.modified_epoch),
                    SftpSortColumn::Kind => entry_kind_label(a).cmp(&entry_kind_label(b)),
                };
                if self.sort_asc {
                    ord
                } else {
                    ord.reverse()
                }
            })
        });
        out
    }

    pub fn selected_entry(&self) -> Option<&FileEntry> {
        let target = self
            .selected_path
            .as_deref()
            .or_else(|| self.selected_paths.iter().next().map(String::as_str))?;
        self.entries.iter().find(|e| e.path == target)
    }
}

pub struct SftpTransferItem {
    pub progress: TransferProgress,
    pub cancel: Arc<AtomicBool>,
    pub dst_side: SftpPaneSide,
}

pub enum SftpModalState {
    NewFolder {
        side: SftpPaneSide,
        name: String,
        error: Option<String>,
    },
    Rename {
        side: SftpPaneSide,
        old_path: String,
        new_name: String,
        error: Option<String>,
    },
    Chmod {
        side: SftpPaneSide,
        path: String,
        filename: String,
        mode_input: String,
        owner_label: String,
        group_label: String,
        error: Option<String>,
    },
    DeleteConfirm {
        side: SftpPaneSide,
        entry: FileEntry,
    },
}

static LAST_CURSOR_POS: Mutex<Option<(window::Id, Point)>> = Mutex::new(None);

fn record_cursor_pos(win_id: window::Id, pos: Point) {
    if let Ok(mut guard) = LAST_CURSOR_POS.lock() {
        *guard = Some((win_id, pos));
    }
}

fn last_cursor_pos_for(main_win: Option<window::Id>) -> Option<Point> {
    LAST_CURSOR_POS.lock().ok().and_then(|guard| {
        guard.and_then(|(win_id, pos)| {
            if main_win.is_none() || main_win == Some(win_id) {
                Some(pos)
            } else {
                None
            }
        })
    })
}

pub struct SftpState {
    pub left: SftpPaneState,
    pub right: SftpPaneState,
    pub transfers: Vec<SftpTransferItem>,
    pub modal: Option<SftpModalState>,
    pub compare_mode: bool,
    pub bookmarks: HashMap<String, Vec<String>>,
    pub next_generation: u64,
    pub home_dir: PathBuf,
    pub user_data_dir: PathBuf,
}

impl SftpState {
    fn new(home_dir: PathBuf, user_data_dir: PathBuf) -> Self {
        let left = SftpPaneState::new_local(&home_dir);
        let right = SftpPaneState::new_disconnected();
        Self {
            left,
            right,
            transfers: Vec::new(),
            modal: None,
            compare_mode: false,
            bookmarks: HashMap::new(),
            next_generation: 1,
            home_dir,
            user_data_dir,
        }
    }

    pub fn bookmark_key(&self, side: SftpPaneSide) -> Option<String> {
        match &self.pane(side).mode {
            SftpPaneMode::Local => Some("local".to_string()),
            SftpPaneMode::Remote { host_id, .. } => Some(format!("host:{host_id}")),
            _ => None,
        }
    }

    pub fn current_bookmarks(&self, side: SftpPaneSide) -> &[String] {
        self.bookmark_key(side)
            .and_then(|k| self.bookmarks.get(&k))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn is_bookmarked(&self, side: SftpPaneSide) -> bool {
        let cur = &self.pane(side).current_path;
        !cur.is_empty() && self.current_bookmarks(side).iter().any(|b| b == cur)
    }

    pub fn pane(&self, side: SftpPaneSide) -> &SftpPaneState {
        match side {
            SftpPaneSide::Left => &self.left,
            SftpPaneSide::Right => &self.right,
        }
    }

    pub fn pane_mut(&mut self, side: SftpPaneSide) -> &mut SftpPaneState {
        match side {
            SftpPaneSide::Left => &mut self.left,
            SftpPaneSide::Right => &mut self.right,
        }
    }

    pub fn policy_ctx(&self) -> PathPolicyContext {
        PathPolicyContext::new(&self.home_dir, &self.user_data_dir)
            .with_other_home(other_home_dir())
    }
}

#[derive(Debug, Clone)]
pub struct SerialDraft {
    pub ports: Vec<SerialPortInfo>,
    pub path: String,
    pub baud_rate: String,
    pub data_bits: SerialDataBits,
    pub stop_bits: SerialStopBits,
    pub parity: SerialParity,
    pub flow_control: SerialFlowControl,
    pub error: Option<String>,
}

impl SerialDraft {
    pub fn new_scanning() -> Self {
        let ports = list_serial_ports();
        let path = ports.first().map(|p| p.path.clone()).unwrap_or_default();
        Self {
            ports,
            path,
            baud_rate: "115200".to_string(),
            data_bits: SerialDataBits::Eight,
            stop_bits: SerialStopBits::One,
            parity: SerialParity::None,
            flow_control: SerialFlowControl::None,
            error: None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct BrowserProfileDraft {
    pub editing_id: Option<String>,
    pub attach_tab_id: Option<u64>,
    pub label: String,
    pub url: String,
    pub ignore_tls_errors: bool,
    pub tags_input: String,
    pub error: Option<String>,
}

/// Form state of the Remote Desktop drawer.
#[derive(Clone)]
pub struct RemoteDesktopDraft {
    pub editing_id: Option<String>,
    pub label: String,
    pub protocol: RemoteProtocol,
    pub address: String,
    pub port: String,
    pub username: String,
    pub domain: String,
    pub nla: bool,
    pub via_host_id: Option<String>,
    pub password: String,
    pub show_password: bool,
    pub clear_password: bool,
    pub has_existing_password: bool,
    pub error: Option<String>,
}

impl std::fmt::Debug for RemoteDesktopDraft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteDesktopDraft")
            .field("editing_id", &self.editing_id)
            .field("protocol", &self.protocol)
            .field("address", &self.address)
            .field("password", &"<redacted>")
            .finish_non_exhaustive()
    }
}

impl RemoteDesktopDraft {
    pub fn empty() -> Self {
        Self {
            editing_id: None,
            label: String::new(),
            protocol: RemoteProtocol::default(),
            address: String::new(),
            port: String::new(),
            username: String::new(),
            domain: String::new(),
            nla: true,
            via_host_id: None,
            password: String::new(),
            show_password: false,
            clear_password: false,
            has_existing_password: false,
            error: None,
        }
    }

    pub fn from_remote_desktop(desktop: &RemoteDesktop) -> Self {
        Self {
            editing_id: Some(desktop.id.clone()),
            label: desktop.label.clone(),
            protocol: desktop.protocol,
            address: desktop.address.clone(),
            port: desktop.port.map(|p| p.to_string()).unwrap_or_default(),
            username: desktop.username.clone().unwrap_or_default(),
            domain: desktop.domain.clone().unwrap_or_default(),
            nla: desktop.nla,
            via_host_id: desktop.via_host_id.clone(),
            has_existing_password: desktop.has_password,
            ..Self::empty()
        }
    }
}

/// One edit made in the Remote Desktop drawer.
#[derive(Clone)]
pub enum RemoteDraftChange {
    Label(String),
    Protocol(RemoteProtocol),
    Address(String),
    Port(String),
    Username(String),
    Domain(String),
    Nla(bool),
    ViaHost(Option<String>),
    Password(String),
    ToggleShowPassword,
    ClearPassword(bool),
}

/// Never prints what was typed: one of the variants carries the password.
impl std::fmt::Debug for RemoteDraftChange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RemoteDraftChange")
    }
}

#[derive(Debug, Clone)]
pub enum DrawerState {
    RemoteDesktop(Box<RemoteDesktopDraft>),
    Host(Box<HostDraft>),
    Group(GroupDraft),
    Identity(IdentityDraft),
    Key(KeyDraft),
    Snippet(SnippetDraft),
    PortForward(PortForwardDraft),
    Serial(SerialDraft),
    BrowserProfile(BrowserProfileDraft),
}

#[derive(Debug, Clone)]
pub struct DataTransferDraft {
    pub export_include_secrets: bool,
    pub export_password: String,
    pub export_confirm: String,
    pub export_path: String,
    pub import_path: String,
    pub import_password: String,
    pub font_family_input: String,
    pub key_import_dir_input: String,
    pub confirm_before_quit: bool,
    pub autopilot_minutes: u64,
    pub scrollback_input: String,
    pub keepalive_input: String,
    pub timeout_input: String,
    pub log_retention_input: String,
    pub max_log_size_input: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativePickerOutcome {
    Selected(String),
    Cancelled,
    Unavailable,
}

impl DataTransferDraft {
    pub fn from_settings(settings: &Settings) -> Self {
        let default_export = user_home_dir().join("gema-backup.gema.json");
        Self {
            export_include_secrets: true,
            export_password: String::new(),
            export_confirm: String::new(),
            export_path: default_export.to_string_lossy().to_string(),
            import_path: default_export.to_string_lossy().to_string(),
            import_password: String::new(),
            font_family_input: settings.terminal_font_family.clone(),
            key_import_dir_input: settings.key_import_dir.clone(),
            confirm_before_quit: true,
            autopilot_minutes: 30,
            scrollback_input: settings.scrollback.to_string(),
            keepalive_input: settings.keepalive_seconds.to_string(),
            timeout_input: settings.connect_timeout_seconds.to_string(),
            log_retention_input: settings.log_retention_days.to_string(),
            max_log_size_input: settings.max_log_size_mb.to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct CloudImportDraft {
    pub provider: CloudProvider,
    pub file_path: String,
    pub api_token: String,
    pub gcp_project: String,
    pub gcp_zone: String,
    pub busy: bool,
    pub status: Option<(bool, String)>,
}

impl Default for CloudImportDraft {
    fn default() -> Self {
        Self {
            provider: CloudProvider::Ansible,
            file_path: CloudProvider::Ansible.default_file_hint().to_string(),
            api_token: String::new(),
            gcp_project: String::new(),
            gcp_zone: String::new(),
            busy: false,
            status: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NotesViewMode {
    Edit,
    #[default]
    Split,
    Preview,
}

#[derive(Debug)]
pub struct NotesState {
    pub selected_id: Option<String>,
    pub is_editing: bool,
    pub title: String,
    pub host_id: Option<String>,
    pub tags_input: String,
    pub editor: text_editor::Content,
    pub preview_items: Vec<markdown::Item>,
    pub search: String,
    pub tag_filter: Option<String>,
    pub view_mode: NotesViewMode,
    pub confirm_delete: bool,
    pub dirty: bool,
}

impl Default for NotesState {
    fn default() -> Self {
        Self {
            selected_id: None,
            is_editing: false,
            title: String::new(),
            host_id: None,
            tags_input: String::new(),
            editor: text_editor::Content::new(),
            preview_items: Vec::new(),
            search: String::new(),
            tag_filter: None,
            view_mode: NotesViewMode::Edit,
            confirm_delete: false,
            dirty: false,
        }
    }
}

impl NotesState {
    pub fn reset_new(&mut self) {
        self.selected_id = None;
        self.is_editing = true;
        self.title.clear();
        self.host_id = None;
        self.tags_input.clear();
        self.editor = text_editor::Content::new();
        self.preview_items.clear();
        self.confirm_delete = false;
        self.dirty = false;
    }

    pub fn load_note(&mut self, note: &Note) {
        self.selected_id = Some(note.id.clone());
        self.is_editing = true;
        self.title = note.title.clone();
        self.host_id = note.host_id.clone();
        self.tags_input = note.tags.join(", ");
        self.editor = text_editor::Content::with_text(&note.content);
        self.sync_preview();
        self.confirm_delete = false;
        self.dirty = false;
    }

    pub fn sync_preview(&mut self) {
        let text = self.editor.text();
        self.preview_items = markdown::parse(&text).collect();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LogViewMode {
    #[default]
    Terminal,
    Clean,
    #[allow(dead_code)]
    Raw,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedLogSpan {
    pub text: String,
    pub fg: CellColor,
    pub bold: bool,
}

#[derive(Debug, Clone)]
pub struct LogsState {
    pub search: String,
    pub protocol_filter: Option<SessionLogType>,
    pub sort_desc: bool,
    pub saved_only: bool,
    pub confirm_clear: bool,
    pub selected_id: Option<String>,
    pub view_mode: LogViewMode,
    pub content_filter: String,
    pub raw_content: String,
    pub clean_content: String,
    pub terminal_lines: Vec<Vec<RenderedLogSpan>>,
    pub truncated: bool,
    pub load_error: Option<String>,
    pub export_path: String,
}

impl Default for LogsState {
    fn default() -> Self {
        let default_export = user_home_dir().join("session-transcript.txt");
        Self {
            search: String::new(),
            protocol_filter: None,
            sort_desc: true,
            saved_only: false,
            confirm_clear: false,
            selected_id: None,
            view_mode: LogViewMode::Terminal,
            content_filter: String::new(),
            raw_content: String::new(),
            clean_content: String::new(),
            terminal_lines: Vec::new(),
            truncated: false,
            load_error: None,
            export_path: default_export.to_string_lossy().to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct PromptModalState {
    pub prompt: PendingPrompt,
    pub inputs: Vec<String>,
    pub save_to_keychain: bool,
}

impl PromptModalState {
    pub fn from_prompt(prompt: PendingPrompt) -> Self {
        let count = match &prompt.kind {
            PromptKind::HostKeyNew { .. } | PromptKind::HostKeyChanged { .. } => 0,
            PromptKind::Username { .. }
            | PromptKind::Password { .. }
            | PromptKind::Passphrase { .. }
            | PromptKind::VncPassword { .. }
            | PromptKind::RdpPassword { .. } => 1,
            PromptKind::KeyboardInteractive { prompts, .. } => prompts.len(),
        };
        Self {
            prompt,
            inputs: vec![String::new(); count],
            save_to_keychain: false,
        }
    }
}

#[derive(Debug, Clone)]
pub enum SessionTarget {
    Local,
    SavedHost(String),
    QuickSsh {
        host: String,
        port: u16,
        username: Option<String>,
    },
    QuickMosh {
        host: String,
        port: u16,
        username: Option<String>,
    },
    QuickTelnet {
        host: String,
        port: u16,
        username: Option<String>,
    },
    Serial(SerialConfig),
}

#[derive(Debug, Clone)]
pub enum PaneStatus {
    Connecting(ConnectionProgress),
    Connected,
    Failed(String),
    Exited(Option<i32>),
}

pub const COMMAND_PALETTE_INPUT_ID: &str = "gema-command-palette-input";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BroadcastScope {
    #[default]
    CurrentTab,
    AllTabs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BroadcastState {
    pub enabled: bool,
    pub scope: BroadcastScope,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteAction {
    NewLocalTerminal,
    ToggleBroadcast,
    SetBroadcastScope(BroadcastScope),
    SplitVertical,
    SplitHorizontal,
    ToggleTerminalDrawer,
    ToggleTheme,
    OpenSection(VaultSection),
    OpenSftp,
    OpenSettings,
    ConnectHost(String),
    RunSnippet(String),
    ApplyTerminalTheme(String),
    OpenNewHostDrawer,
    OpenSerialDrawer,
    OpenNewNote,
    ToggleAiPanel,
    OpenAiSettings,
    SyncTeamVaults,
    OpenTeamSyncSettings,
    OpenDataImportSettings,
}

#[derive(Debug, Clone)]
pub struct PaletteEntry {
    pub category: &'static str,
    pub title: String,
    pub subtitle: String,
    pub action: PaletteAction,
}

#[derive(Debug, Clone, Default)]
pub struct CommandPaletteState {
    pub open: bool,
    pub query: String,
    pub selected_index: usize,
}

#[derive(Debug, Clone, Default)]
pub struct PaneAutocompleteState {
    pub line_buffer: String,
    pub suggestions: Vec<AutocompleteSuggestion>,
    pub selected_index: usize,
    pub navigating: bool,
    pub dismissed: bool,
}

#[derive(Debug, Clone)]
pub struct AiSettingsDraft {
    pub provider: AiProvider,
    pub base_url: String,
    pub model: String,
    pub temperature_input: String,
    pub system_prompt: String,
    pub agent_mode: AiAgentMode,
    pub api_key_input: String,
    pub has_saved_key: bool,
    pub testing: bool,
    pub test_status: Option<(bool, String)>,
}

impl AiSettingsDraft {
    pub fn from_settings(settings: &Settings, has_saved_key: bool) -> Self {
        Self {
            provider: settings.ai_provider,
            base_url: settings.ai_base_url.clone(),
            model: settings.ai_model.clone(),
            temperature_input: format!("{:.1}", settings.ai_temperature),
            system_prompt: settings.ai_system_prompt.clone(),
            agent_mode: settings.ai_agent_mode,
            api_key_input: String::new(),
            has_saved_key,
            testing: false,
            test_status: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiCommandProposal {
    pub command: String,
    pub classification: CommandClassification,
    pub confirmed_critical: bool,
}

#[derive(Debug, Clone)]
pub struct AiChatEntry {
    pub role: AiRole,
    pub raw_content: String,
    pub markdown_items: Vec<markdown::Item>,
    pub commands: Vec<AiCommandProposal>,
    pub steps: Vec<AgentStepRecord>,
    pub expanded_steps: HashSet<usize>,
}

#[derive(Debug, Clone)]
pub struct AiPendingApprovalUi {
    pub approval: PendingAiApproval,
    pub command_draft: String,
    pub armed_critical: bool,
}

#[derive(Debug, Clone)]
pub struct AiPanelState {
    pub open: bool,
    pub auto_scroll: bool,
    pub input: String,
    pub include_terminal_context: bool,
    pub busy: bool,
    pub error: Option<String>,
    pub messages: Vec<AiChatEntry>,
    pub streaming_draft: String,
    pub live_steps: Vec<AgentStepRecord>,
    pub expanded_live_steps: HashSet<usize>,
}

impl Default for AiPanelState {
    fn default() -> Self {
        Self {
            open: false,
            auto_scroll: true,
            input: String::new(),
            include_terminal_context: true,
            busy: false,
            error: None,
            messages: Vec::new(),
            streaming_draft: String::new(),
            live_steps: Vec::new(),
            expanded_live_steps: HashSet::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ActiveShareState {
    pub share_id: String,
    pub public_url: String,
    pub server_url: String,
    pub mode: ShareAccessMode,
    pub viewer_count: usize,
    pub expires_at: String,
    pub out_tx: mpsc::UnboundedSender<ShareHostOutbound>,
}

#[derive(Debug, Clone)]
pub struct ShareModalState {
    pub pane_id: u64,
    pub tab_id: u64,
    pub title: String,
    pub cols: u16,
    pub rows: u16,
    pub server_url: Option<String>,
    pub mode: ShareAccessMode,
    pub ttl_minutes: u64,
    pub passcode: String,
    pub creating: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AutopilotDialogState {
    pub pane_id: u64,
    pub host_label: String,
    pub host_tags: Vec<String>,
    pub is_production: bool,
    pub duration_minutes: u64,
    pub confirm_input: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HermesTab {
    #[default]
    Overview,
    Sessions,
    Skills,
}

#[derive(Debug, Clone, Default)]
pub struct HermesUiState {
    pub status: Option<HermesStatus>,
    pub sessions: Vec<HermesSession>,
    pub skills: Vec<String>,
    pub loading: bool,
    pub search: String,
    pub active_tab: HermesTab,
    pub error: Option<String>,
    pub last_session_click: Option<(String, Instant)>,
}

impl HermesUiState {
    pub fn is_installed(&self) -> bool {
        self.status.as_ref().is_some_and(|s| s.installed)
    }
}

pub const MAX_BROWSER_CONSOLE_ENTRIES: usize = 80;
pub const MAX_BROWSER_NETWORK_ERRORS: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum BrowserEngineMode {
    #[default]
    Idle,
    ChromiumCdp(String),
    HttpFallback,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BrowserInspectorTab {
    #[default]
    Console,
    Network,
}

#[derive(Debug, Clone)]
pub enum BrowserSurfaceMsg {
    Move {
        x: f32,
        y: f32,
        buttons: u32,
        modifiers: u32,
    },
    Press {
        x: f32,
        y: f32,
        button: BrowserMouseButton,
        buttons: u32,
        click_count: u32,
        modifiers: u32,
    },
    Release {
        x: f32,
        y: f32,
        button: BrowserMouseButton,
        buttons: u32,
        click_count: u32,
        modifiers: u32,
    },
    Wheel {
        x: f32,
        y: f32,
        delta_x: f32,
        delta_y: f32,
        modifiers: u32,
    },
    Key {
        key: String,
        code: String,
        text: Option<String>,
        windows_vk: u32,
        modifiers: u32,
        commands: Vec<String>,
    },
    Resize(u32, u32),
}

#[derive(Debug, Clone)]
pub struct BrowserFrameData {
    pub seq: u64,
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<Vec<u8>>,
}

#[derive(Debug, Clone)]
pub struct BrowserTabState {
    pub id: u64,
    pub profile_id: Option<String>,
    pub label: String,
    pub profile_dir: PathBuf,
    pub url_input: String,
    pub current_url: String,
    pub title: String,
    pub loading: bool,
    pub error: Option<String>,
    pub engine: BrowserEngineMode,
    pub ignore_tls_errors: bool,
    pub inspector_open: bool,
    pub inspector_tab: BrowserInspectorTab,
    pub viewport_width: u32,
    pub viewport_height: u32,
    pub latest_frame: Option<BrowserFrameData>,
    pub next_frame_seq: u64,
    pub frame_size: (u32, u32),
    pub cursor: BrowserCursor,
    pub screencast_active: bool,
    pub fallback_page: Option<FallbackPage>,
    pub console_logs: Vec<BrowserConsoleEntry>,
    pub network_errors: Vec<BrowserNetworkError>,
    pub cached_dom_text: String,
    pub history: Vec<String>,
    pub history_index: Option<usize>,
    pub cmd_tx: Option<mpsc::UnboundedSender<BrowserCommand>>,
    pub focused: bool,
}

pub fn persistent_browser_profile_dir(profile_id: &str) -> PathBuf {
    resolve_data_dir()
        .join("browser_profiles")
        .join(format!("profile-{profile_id}"))
}

impl BrowserTabState {
    pub fn new_ephemeral(id: u64) -> Self {
        let profile_dir = resolve_data_dir().join("browser_profiles").join(format!(
            "ephemeral-{}-{}",
            std::process::id(),
            id
        ));
        Self {
            id,
            profile_id: None,
            label: format!("Incognito {id}"),
            profile_dir,
            url_input: String::new(),
            current_url: String::new(),
            title: String::new(),
            loading: false,
            error: None,
            engine: BrowserEngineMode::Idle,
            ignore_tls_errors: false,
            inspector_open: false,
            inspector_tab: BrowserInspectorTab::Console,
            viewport_width: 1280,
            viewport_height: 800,
            latest_frame: None,
            next_frame_seq: 0,
            frame_size: (1280, 800),
            cursor: BrowserCursor::Default,
            screencast_active: true,
            fallback_page: None,
            console_logs: Vec::new(),
            network_errors: Vec::new(),
            cached_dom_text: String::new(),
            history: Vec::new(),
            history_index: None,
            cmd_tx: None,
            focused: false,
        }
    }

    pub fn new_persistent(id: u64, profile: &BrowserProfile) -> Self {
        let start_url = profile.url.trim().to_string();
        Self {
            id,
            profile_id: Some(profile.id.clone()),
            label: profile.label.clone(),
            profile_dir: persistent_browser_profile_dir(&profile.id),
            url_input: start_url,
            current_url: String::new(),
            title: profile.label.clone(),
            loading: false,
            error: None,
            engine: BrowserEngineMode::Idle,
            ignore_tls_errors: profile.ignore_tls_errors,
            inspector_open: false,
            inspector_tab: BrowserInspectorTab::Console,
            viewport_width: 1280,
            viewport_height: 800,
            latest_frame: None,
            next_frame_seq: 0,
            frame_size: (1280, 800),
            cursor: BrowserCursor::Default,
            screencast_active: true,
            fallback_page: None,
            console_logs: Vec::new(),
            network_errors: Vec::new(),
            cached_dom_text: String::new(),
            history: Vec::new(),
            history_index: None,
            cmd_tx: None,
            focused: false,
        }
    }

    pub fn is_persistent(&self) -> bool {
        self.profile_id.is_some()
    }
}

#[derive(Debug, Clone)]
pub struct BrowserState {
    pub tabs: Vec<BrowserTabState>,
    pub next_tab_id: u64,
    pub include_in_ai: bool,
    pub pending_context_menu_pos: Option<Point>,
}

impl Default for BrowserState {
    fn default() -> Self {
        Self {
            tabs: Vec::new(),
            next_tab_id: 1,
            include_in_ai: true,
            pending_context_menu_pos: None,
        }
    }
}

impl BrowserState {
    pub fn tab(&self, id: u64) -> Option<&BrowserTabState> {
        self.tabs.iter().find(|t| t.id == id)
    }

    pub fn tab_mut(&mut self, id: u64) -> Option<&mut BrowserTabState> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    pub fn tab_for_profile(&self, profile_id: &str) -> Option<&BrowserTabState> {
        self.tabs
            .iter()
            .find(|t| t.profile_id.as_deref() == Some(profile_id))
    }

    pub fn tab_display_title(tab: &BrowserTabState) -> String {
        if tab.profile_id.is_some() {
            return tab.label.clone();
        }
        let title = tab.title.trim();
        if !title.is_empty() {
            return title.to_string();
        }
        let url = tab.current_url.trim();
        if !url.is_empty() && url != "about:blank" {
            let stripped = url
                .strip_prefix("https://")
                .or_else(|| url.strip_prefix("http://"))
                .unwrap_or(url);
            let host = stripped.split('/').next().unwrap_or(stripped);
            if !host.is_empty() {
                return host.to_string();
            }
        }
        "Incognito".to_string()
    }
}

fn build_browser_context_menu_items(
    tab: &BrowserTabState,
    hit: &BrowserContextHit,
) -> Vec<ContextMenuItem> {
    let mut items = Vec::new();
    let sel = hit.selected_text.trim();
    if !sel.is_empty() {
        items.push(ContextMenuItem {
            label: "Copy".to_string(),
            icon: Some(crate::icons::COPY),
            danger: false,
            divider_before: false,
            action: Box::new(Message::BrowserCopySelection),
        });
        if hit.is_editable {
            items.push(ContextMenuItem {
                label: "Cut".to_string(),
                icon: Some(crate::icons::PENCIL),
                danger: false,
                divider_before: false,
                action: Box::new(Message::BrowserCutSelection),
            });
        }
    }
    if hit.is_editable {
        items.push(ContextMenuItem {
            label: "Paste".to_string(),
            icon: Some(crate::icons::FILE_TEXT),
            danger: false,
            divider_before: false,
            action: Box::new(Message::BrowserPasteClipboard),
        });
    }
    items.push(ContextMenuItem {
        label: "Select All".to_string(),
        icon: Some(crate::icons::CHECK),
        danger: false,
        divider_before: false,
        action: Box::new(Message::BrowserSelectAll),
    });

    if !sel.is_empty() {
        let truncated: String = sel.chars().take(1200).collect();
        items.push(ContextMenuItem {
            label: "Ask AI about Selection".to_string(),
            icon: Some(crate::icons::SPARKLES),
            danger: false,
            divider_before: false,
            action: Box::new(Message::BrowserAskAi(format!(
                "Explain or help with this selected text from the page:\n\n{truncated}"
            ))),
        });
    }

    if let Some(ref link) = hit.link_url {
        items.push(ContextMenuItem {
            label: "Open Link in New Tab".to_string(),
            icon: Some(crate::icons::GLOBE),
            danger: false,
            divider_before: true,
            action: Box::new(Message::BrowserOpenUrlInNewTab(link.clone())),
        });
        items.push(ContextMenuItem {
            label: "Copy Link Address".to_string(),
            icon: Some(crate::icons::LINK),
            danger: false,
            divider_before: false,
            action: Box::new(Message::BrowserCopyText(link.clone())),
        });
    }

    if let Some(ref img) = hit.image_url {
        items.push(ContextMenuItem {
            label: "Open Image in New Tab".to_string(),
            icon: Some(crate::icons::GLOBE),
            danger: false,
            divider_before: hit.link_url.is_none(),
            action: Box::new(Message::BrowserOpenUrlInNewTab(img.clone())),
        });
        items.push(ContextMenuItem {
            label: "Copy Image Address".to_string(),
            icon: Some(crate::icons::COPY),
            danger: false,
            divider_before: false,
            action: Box::new(Message::BrowserCopyText(img.clone())),
        });
    }

    let can_back = tab.cmd_tx.is_some() || tab.history_index.is_some_and(|i| i > 0);
    let can_fwd =
        tab.cmd_tx.is_some() || tab.history_index.is_some_and(|i| i + 1 < tab.history.len());
    let mut need_nav_divider = true;
    if can_back {
        items.push(ContextMenuItem {
            label: "Back".to_string(),
            icon: Some(crate::icons::CHEVRON_LEFT),
            danger: false,
            divider_before: std::mem::take(&mut need_nav_divider),
            action: Box::new(Message::BrowserBack),
        });
    }
    if can_fwd {
        items.push(ContextMenuItem {
            label: "Forward".to_string(),
            icon: Some(crate::icons::CHEVRON_RIGHT),
            danger: false,
            divider_before: std::mem::take(&mut need_nav_divider),
            action: Box::new(Message::BrowserForward),
        });
    }
    items.push(ContextMenuItem {
        label: "Reload".to_string(),
        icon: Some(crate::icons::REFRESH),
        danger: false,
        divider_before: std::mem::take(&mut need_nav_divider),
        action: Box::new(Message::BrowserReload),
    });

    let page_url = if !hit.page_url.trim().is_empty() {
        hit.page_url.clone()
    } else {
        tab.current_url.clone()
    };
    if !page_url.is_empty() && page_url != "about:blank" {
        items.push(ContextMenuItem {
            label: "Copy Page URL".to_string(),
            icon: Some(crate::icons::LINK),
            danger: false,
            divider_before: false,
            action: Box::new(Message::BrowserCopyText(page_url)),
        });
    }
    items.push(ContextMenuItem {
        label: "Toggle Inspector".to_string(),
        icon: Some(crate::icons::CODE),
        danger: false,
        divider_before: false,
        action: Box::new(Message::BrowserToggleInspector),
    });

    items
}

impl HermesUiState {
    pub fn filtered_sessions(&self) -> Vec<&HermesSession> {
        let q = self.search.trim().to_ascii_lowercase();
        self.sessions
            .iter()
            .filter(|s| {
                if q.is_empty() {
                    return true;
                }
                s.title.to_ascii_lowercase().contains(&q)
                    || s.id.to_ascii_lowercase().contains(&q)
                    || s.model
                        .as_deref()
                        .is_some_and(|m| m.to_ascii_lowercase().contains(&q))
            })
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SyncAuthMode {
    #[default]
    Login,
    Register,
}

#[derive(Debug, Clone)]
pub struct SyncUiState {
    pub auth_mode: SyncAuthMode,
    pub server_url: String,
    pub email: String,
    pub password: String,
    pub team_name: String,
    pub new_vault_name: String,
    pub invite_code_input: String,
    pub generated_invite_code: Option<String>,
    pub members: Vec<ApiTeamMember>,
    pub share_vault_id: Option<String>,
    pub share_member_id: Option<String>,
    pub share_role: String,
    pub busy: bool,
    pub status: Option<(bool, String)>,
}

impl Default for SyncUiState {
    fn default() -> Self {
        Self {
            auth_mode: SyncAuthMode::Login,
            server_url: String::new(),
            email: String::new(),
            password: String::new(),
            team_name: String::new(),
            new_vault_name: String::new(),
            invite_code_input: String::new(),
            generated_invite_code: None,
            members: Vec::new(),
            share_vault_id: None,
            share_member_id: None,
            share_role: "editor".to_string(),
            busy: false,
            status: None,
        }
    }
}

pub struct PaneSession {
    pub id: u64,
    pub title: String,
    pub target: SessionTarget,
    pub status: PaneStatus,
    pub engine: TerminalEngine,
    pub snapshot: TerminalSnapshot,
    pub cmd_tx: Option<mpsc::UnboundedSender<SessionCommand>>,
    pub cache: Cache,
    pub last_size: TermSize,
    pub find: PaneFindState,
    pub startup_snippet_id: Option<String>,
    pub backspace: BackspaceMode,
    pub logger: Option<SessionLoggerHandle>,
    pub autocomplete: PaneAutocompleteState,
    pub metrics: Option<ServerMetrics>,
    pub metrics_loading: bool,
    pub metrics_error: Option<String>,
    pub connection_logs: Vec<String>,
    pub ever_ready: bool,
    pub reconnecting: bool,
}

impl PaneSession {
    pub(crate) fn new(
        id: u64,
        title: String,
        target: SessionTarget,
        initial_status: PaneStatus,
    ) -> Self {
        let last_size = TermSize::default();
        let engine = TerminalEngine::new(last_size, DEFAULT_SCROLLBACK_LIMIT);
        let snapshot = engine.snapshot();
        let connection_logs = match &initial_status {
            PaneStatus::Connecting(p) => vec![p.message.clone()],
            _ => Vec::new(),
        };
        let ever_ready = matches!(initial_status, PaneStatus::Connected);
        Self {
            id,
            title,
            target,
            status: initial_status,
            engine,
            snapshot,
            cmd_tx: None,
            cache: Cache::default(),
            last_size,
            find: PaneFindState::default(),
            startup_snippet_id: None,
            backspace: BackspaceMode::Default,
            logger: None,
            autocomplete: PaneAutocompleteState::default(),
            metrics: None,
            metrics_loading: false,
            metrics_error: None,
            connection_logs,
            ever_ready,
            reconnecting: false,
        }
    }
}

pub struct SessionTab {
    pub id: u64,
    pub title: String,
    pub custom_title: Option<String>,
    pub owner_window: Option<window::Id>,
    pub panes: pane_grid::State<PaneSession>,
    pub focused_pane: pane_grid::Pane,
}

impl SessionTab {
    pub fn sync_title(&mut self) {
        if let Some(ref custom) = self.custom_title {
            if !custom.is_empty() {
                self.title = custom.clone();
                return;
            }
        }
        let titles: Vec<String> = self
            .panes
            .iter()
            .map(|(_, p)| p.title.clone())
            .filter(|t| !t.trim().is_empty())
            .collect();
        if titles.len() > 1 {
            self.title = titles.join(" | ");
        } else if let Some(first) = titles.into_iter().next() {
            self.title = first;
        }
    }

    pub fn status_color(&self, palette: crate::theme::Palette) -> iced::Color {
        if let Some(pane) = self.panes.get(self.focused_pane) {
            return match pane.status {
                PaneStatus::Connected => palette.ok,
                PaneStatus::Connecting(_) => palette.warn,
                PaneStatus::Failed(_) | PaneStatus::Exited(_) => palette.danger,
            };
        }
        palette.fg_muted
    }

    pub fn is_split(&self) -> bool {
        self.panes.len() > 1
    }

    pub fn is_local_only(&self) -> bool {
        self.panes
            .iter()
            .all(|(_, p)| matches!(p.target, SessionTarget::Local))
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum Message {
    NoOp,
    WindowResized(f32),
    WindowResizedFor(window::Id, f32, f32),
    CursorMoved(Point),
    WindowCursorMoved(window::Id, Point),
    WindowClosed(window::Id),
    WindowKeyPressed(window::Id, keyboard::Key, keyboard::Modifiers),
    WindowShortcut(window::Id, WindowShortcut),
    DragWindow,
    MinimizeWindow,
    MaximizeWindow,
    CloseWindow,
    DismissToast,
    DismissToastAt(u64),
    ToastTick,
    OpenContextMenu(Vec<ContextMenuItem>),
    OpenContextMenuFor(Option<window::Id>, Vec<ContextMenuItem>),
    CloseContextMenu,
    RunContextMenuItem(Box<Message>),
    ActivateTab(ActiveTab),
    ActivateTabInWindow(Option<window::Id>, u64),
    OpenNewLocalTab,
    OpenNewLocalTabInWindow(Option<window::Id>),
    OpenHostTerminal(String),
    CloseSessionTab(u64),
    StartRenameSessionTab(u64),
    RenameSessionTabChanged(String),
    CommitRenameSessionTab,
    CancelRenameSessionTab,
    DuplicateSessionTab(u64),
    ReconnectSessionTab(u64),
    CloseOtherTabs(ActiveTab, Option<window::Id>),
    CloseTabsToRight(ActiveTab, Option<window::Id>),
    DetachPaneToNewTab(u64, pane_grid::Pane),
    TabDragStart {
        tab_id: u64,
        window_id: Option<window::Id>,
    },
    TabDragHoverTab(u64, TabDropKind),
    TabDragLeaveTab(u64),
    TabDragSpringLoadTick,
    TabDragHoverPane {
        tab_id: u64,
        pane: pane_grid::Pane,
        zone: SplitDropZone,
    },
    TabDragLeavePane(u64, pane_grid::Pane),
    TabDragWindowLeft(window::Id),
    TabDragWindowEntered(window::Id),
    ReorderSessionTab {
        source_id: u64,
        target_id: u64,
    },
    MergeSessionTabIntoSplit {
        source_tab_id: u64,
        target_tab_id: u64,
        target_pane: pane_grid::Pane,
        zone: SplitDropZone,
    },
    DetachSessionTabToNewWindow(u64),
    MoveSessionTabToWindow {
        tab_id: u64,
        target_window: Option<window::Id>,
    },
    DragWindowFor(window::Id),
    MinimizeWindowFor(window::Id),
    MaximizeWindowFor(window::Id),
    CloseWindowFor(window::Id),
    SelectSection(VaultSection),
    SelectSettingsSection(SettingsSection),
    ToggleTheme,
    ToggleTerminalDrawer,
    SearchChanged(String),
    QuickConnectSubmit,
    SelectGroup(Option<String>),
    HoverGroupCard(String),
    LeaveGroupCard(String),
    SelectHostCard(Option<String>),
    HoverHostCard(String),
    LeaveHostCard(String),
    OpenHostSftp(String),
    ToggleHostFavorite(String),
    DuplicateHost(String),
    SelectTagFilter(Option<String>),
    ToggleTagFilter(String),
    ClearTagFilters,
    TagSearchChanged(String),
    ToggleHostsView,
    ToggleHostsSort,
    ToggleTagPopover,
    ToggleNewHostMenu,
    CloseNewHostMenu,
    CloseDrawer,
    ToggleDrawerMoreMenu,
    CloseDrawerMoreMenu,
    PromptRemoveHost(String),
    PromptRemoveGroup(String),
    PromptRemoveKey(String),
    PromptRemoveIdentity(String),
    PromptRemoveSnippet(String),
    PromptRemovePortForward(String),
    PromptRemoveRemoteDesktop(String),
    CancelRemoveConfirmModal,
    ConfirmRemoveModalDelete,
    ArmDrawerDelete,
    CancelDrawerDelete,

    // Import Modal Wizard
    OpenImportModal,
    CloseImportModal,
    ImportSelectFormat(ImportFormat),
    ImportAutoDetect(LocalImportTarget),
    ImportBackStep,
    ImportFilePathChanged(String),
    ImportPasswordChanged(String),
    ImportVaultPassphraseChanged(String),
    ImportUnlockTabbyVault,
    ImportBrowseFile,
    ImportBrowseFilePicked(NativePickerOutcome),
    ImportParseFilePreview,
    ImportFilterChanged(String),
    ImportTogglePreviewItem(usize),
    ImportSelectAllPreview(bool),
    ImportTogglePreviewKey(usize),
    ImportSelectAllPreviewKeys(bool),
    ImportToggleHostsSection,
    ImportToggleKeysSection,
    ImportCommitSelected,

    // Host Drawer
    OpenNewHostDrawer,
    OpenEditHostDrawer(String),
    HostDraftLabel(String),
    HostDraftAddress(String),
    HostDraftPort(String),
    HostDraftGroup(Option<String>),
    HostDraftUsername(String),
    HostDraftPassword(String),
    HostDraftToggleShowPassword,
    HostDraftClearPassword(bool),
    HostDraftIdentity(Option<String>),
    HostDraftKey(Option<String>),
    HostDraftJumpHost(Option<String>),
    HostDraftTheme(Option<String>),
    HostDraftToggleThemePicker,
    HostDraftStartupSnippet(Option<String>),
    HostDraftBackspace(BackspaceMode),
    HostDraftAgentForwarding(bool),
    HostDraftMoshEnabled(bool),
    HostDraftTelnetEnabled(bool),
    HostDraftTelnetPort(String),
    HostDraftTelnetUsername(String),
    HostDraftTelnetPassword(String),
    HostDraftToggleShowTelnetPassword,
    HostDraftClearTelnetPassword(bool),
    HostDraftProxyType(Option<ProxyType>),
    HostDraftToggleProxyRow,
    HostDraftProxyHost(String),
    HostDraftProxyPort(String),
    HostDraftProxyUsername(String),
    HostDraftProxyPassword(String),
    HostDraftToggleShowProxyPassword,
    HostDraftClearProxyPassword(bool),
    HostDraftTags(String),
    HostDraftTagInputChanged(String),
    HostDraftAddTagChip,
    HostDraftRemoveTagChip(String),
    HostDraftOsHint(Option<String>),
    HostDraftFavorite(bool),
    HostDraftEnvVarsChanged(String),
    HostDraftToggleEnvRow,
    HostDraftToggleUtf8(bool),
    HostDraftToggleAuthSection,
    SaveHostDraft,
    SaveAndConnectHostDraft,
    DeleteHost(String),

    // Group Drawer extensions
    GroupDraftToggleThemePicker,

    // Serial Drawer
    OpenSerialDrawer,
    RefreshSerialPorts,
    SerialDraftPortSelected(String),
    SerialDraftPath(String),
    SerialDraftBaudRate(String),
    SerialDraftDataBits(SerialDataBits),
    SerialDraftStopBits(SerialStopBits),
    SerialDraftParity(SerialParity),
    SerialDraftFlowControl(SerialFlowControl),
    ConnectSerialDraft,

    // Group Drawer
    OpenNewGroupDrawer,
    OpenEditGroupDrawer(String),
    GroupDraftName(String),
    GroupDraftParent(Option<String>),
    GroupDraftDefaultUsername(String),
    GroupDraftDefaultPort(String),
    GroupDraftDefaultIdentity(Option<String>),
    GroupDraftTheme(Option<String>),
    SaveGroupDraft,
    DeleteGroup(String),

    // Keychain: Identity & SSH Key Drawers
    ToggleKeychainSearch,
    ToggleKeychainNewMenu,
    CloseKeychainNewMenu,
    OpenNewIdentityDrawer,
    OpenEditIdentityDrawer(String),
    IdentityDraftLabel(String),
    IdentityDraftUsername(String),
    IdentityDraftPassword(String),
    IdentityDraftToggleShowPassword,
    IdentityDraftClearPassword(bool),
    IdentityDraftKey(Option<String>),
    IdentityDraftToggleKeySelector,
    SaveIdentityDraft,
    DeleteIdentity(String),

    OpenNewKeyDrawer(KeyDraftMode),
    OpenNewCertificateDrawer,
    OpenEditKeyDrawer(String),
    KeyDraftModeChanged(KeyDraftMode),
    KeyDraftLabel(String),
    KeyDraftType(KeyType),
    KeyDraftComment(String),
    KeyDraftPassphrase(String),
    KeyDraftToggleShowPassphrase,
    KeyDraftClearPassphrase(bool),
    #[allow(dead_code)]
    KeyDraftPem(String),
    KeyPemEditorAction(text_editor::Action),
    KeyDraftPublicKey(String),
    KeyDraftCertificate(String),
    BrowseKeyFile,
    BrowseKeyFilePicked(NativePickerOutcome),
    SaveKeyDraft,
    CopyPublicKey(String),
    DeleteKey(String),

    // Known Hosts
    ImportSshKnownHosts,
    DeleteKnownHost(String),

    // Snippets & Variable Prompt
    SnippetSearchChanged(String),
    SnippetTagFilterChanged(Option<String>),
    OpenNewSnippetDrawer,
    OpenEditSnippetDrawer(String),
    SnippetDraftLabel(String),
    #[allow(dead_code)]
    SnippetDraftText(String),
    SnippetEditorAction(text_editor::Action),
    SnippetDraftTags(String),
    SaveSnippetDraft,
    DeleteSnippet(String),
    CopySnippet(String),
    RunSnippet(String),
    RunSnippetInActivePane(String),
    SnippetVarChanged(usize, String),
    SubmitSnippetRun,
    CancelSnippetRun,

    // Port Forwarding
    PortForwardSearchChanged(String),
    CyclePfSort,
    SetPfSort(PfSortPref),
    TogglePfNewMenu,
    TogglePfSortMenu,
    ClosePfMenus,
    OpenNewPortForwardDrawer(Option<PortForwardType>),
    OpenEditPortForwardDrawer(String),
    DuplicatePortForward(String),
    PortForwardDraftLabel(String),
    PortForwardDraftType(PortForwardType),
    PortForwardDraftHost(Option<String>),
    PortForwardDraftHostSearch(String),
    PortForwardDraftBindAddress(String),
    PortForwardDraftBindPort(String),
    PortForwardDraftTargetHost(String),
    PortForwardDraftTargetPort(String),
    PortForwardDraftAutoStart(bool),
    PortForwardDraftWizardStep(PfWizardStep),
    PortForwardDraftToggleWizard(bool),
    SavePortForwardDraft,
    DeletePortForward(String),
    TogglePortForward(String),

    // Settings & Data Import/Export
    SetThemePreference(ThemePreference),
    SetTerminalTheme(String),
    SetActiveTerminalTheme(u64, String),
    SetCursorStyle(CursorStylePref),
    SetCursorBlink(bool),
    SetTerminalLineHeight(f32),
    SetTerminalFontPreset(String),
    SettingsFontFamilyInput(String),
    SettingsKeyImportDirInput(String),
    BrowseKeyImportDir,
    KeyImportDirPicked(NativePickerOutcome),
    SetConfirmBeforeQuit(bool),
    SettingsAutopilotMinutes(u64),
    CopySystemInfo,
    SetCopyOnSelect(bool),
    SetBell(bool),
    AdjustFontSize(i16),
    SettingsScrollbackInput(String),
    SettingsKeepaliveInput(String),
    SettingsTimeoutInput(String),
    SetLogSessions(bool),
    SettingsLogRetentionInput(String),
    SettingsMaxLogSizeInput(String),
    CommitTerminalSettings,

    // Vault Markdown Notes
    NotesSearchChanged(String),
    NotesTagFilterChanged(Option<String>),
    NotesNew,
    NotesSelect(String),
    NotesTitleChanged(String),
    NotesHostChanged(Option<String>),
    NotesTagsChanged(String),
    NotesViewModeChanged(NotesViewMode),
    NotesEditorAction(text_editor::Action),
    NotesEditorDragAutoScroll {
        lines: i32,
        drag_point: Point,
    },
    NotesSave,
    NotesArmDelete,
    NotesCancelDelete,
    NotesDelete(String),
    NotesCopyContent,
    NotesCopyById(String),
    NotesEditorCopy,
    NotesEditorCut,
    NotesEditorPaste,
    NotesEditorSelectAll,
    NotesClipboardRead(Option<String>),
    NotesLinkClicked(String),

    /// In-app updates (Settings → About).
    Update(crate::updates::UpdateMsg),

    // Session Logs Viewer & Export
    LogsSearchChanged(String),
    LogsProtocolFilterChanged(Option<SessionLogType>),
    LogsToggleSortOrder,
    LogsToggleSavedOnly,
    LogsArmClear,
    LogsCancelClear,
    #[allow(dead_code)]
    LogsSelect(String),
    OpenLogTab(String),
    OpenRemoteDesktop(String),
    RemoteDesktopSearchChanged(String),
    OpenNewRemoteDesktopDrawer,
    OpenEditRemoteDesktopDrawer(String),
    DuplicateRemoteDesktop(String),
    RemoteDraft(RemoteDraftChange),
    SaveRemoteDesktopDraft,
    SaveAndConnectRemoteDesktopDraft,
    DeleteRemoteDesktop(String),
    CloseRemoteTab(u64),
    ReconnectRemote(u64),
    RemoteInput(u64, Vec<RemoteInput>),
    RemoteClipboardSync(u64, bool),
    RemoteFitToWindow(u64, bool),
    /// The canvas area size (width, height in pixels) of a tab.
    RemoteViewport(u64, u16, u16),
    /// The local clipboard text read for a tab (`None` when unreadable).
    RemoteClipboardLocal(u64, Option<String>),
    RemoteTick,
    CloseLogTab(u64),
    LogsRefresh,
    LogsViewModeChanged(LogViewMode),
    LogsContentFilterChanged(String),
    LogsToggleSaved(String),
    LogsDelete(String),
    LogsClearUnsaved,
    LogsPruneOld,
    LogsCopyContent,
    LogsExportPathChanged(String),
    LogsExportSelected,
    DataExportIncludeSecrets(bool),
    DataExportPassword(String),
    DataExportConfirm(String),
    DataExportPath(String),
    BrowseDataExportPath,
    DataExportPathPicked(NativePickerOutcome),
    RunExportLintasJson,
    DataImportPath(String),
    BrowseDataImportPath,
    DataImportPathPicked(NativePickerOutcome),
    DataImportPassword(String),
    RunImportLintasJson,
    RunImportSshDir,

    // Terminal & Split Panes
    SplitActiveSession(Axis),
    CloseActivePane,
    PaneSplitTarget(u64, pane_grid::Pane, Axis),
    PaneCloseTarget(u64, pane_grid::Pane),
    SelectTerminalDrawerTab(TerminalDrawerTab),
    InsertCommandInActivePane(String),
    ReconnectPane(u64, u64),
    PaneClicked(u64, pane_grid::Pane),
    PaneDragged(u64, pane_grid::DragEvent),
    PaneResized(u64, pane_grid::ResizeEvent),
    Terminal(u64, TerminalMessage),
    ClipboardRead(u64, pane_grid::Pane, Option<String>),
    TogglePaneFind(u64, pane_grid::Pane),
    ClosePaneFind(u64, pane_grid::Pane),
    PaneFindQueryChanged(u64, pane_grid::Pane, String),
    PaneFindToggleCase(u64, pane_grid::Pane),
    PaneFindToggleWholeWord(u64, pane_grid::Pane),
    PaneFindToggleRegex(u64, pane_grid::Pane),
    PaneFindNext(u64, pane_grid::Pane),
    PaneFindPrev(u64, pane_grid::Pane),
    CursorBlinkTick,
    OpenSplitTargetMenu(u64, pane_grid::Pane, Axis),
    CloseSplitTargetMenu,
    SplitTargetSearchChanged(String),
    SplitWithLocal,
    SplitWithDuplicate,
    SplitWithHost(String),
    DrawerSnippetSearchChanged(String),
    DuplicateFocusedSession,
    SaveQuickConnectHost,
    ClearTerminalPane(u64, pane_grid::Pane),
    EditFailedHost(String),
    OpenSettings,
    OpenAiSettings,
    OpenVaultSnippets,
    AiPanelResizeStart,
    GlobalMouseUp,
    AiToggleModeMenu,
    AiSidebarSelectMode(AiAgentMode),
    AiComposerAction(text_editor::Action),
    HermesSessionRowClick(String, String),
    Bridge(BridgeEvent),

    // Interactive Prompts
    PromptInputChanged(usize, String),
    PromptSaveToggled(bool),
    SubmitPrompt,
    CancelPrompt,

    // Dual-Pane SFTP & File Editor
    SftpSelectLocal(SftpPaneSide),
    SftpConnectHost(SftpPaneSide, String),
    SftpDisconnect(SftpPaneSide),
    SftpPathInputChanged(SftpPaneSide, String),
    SftpNavigateSubmit(SftpPaneSide),
    SftpNavigateTo(SftpPaneSide, String),
    SftpNavigateUp(SftpPaneSide),
    SftpRefresh(SftpPaneSide),
    SftpToggleHidden(SftpPaneSide),
    SftpToggleHiddenAll,
    SftpToggleCompare,
    SftpToggleSort(SftpPaneSide, SftpSortColumn),
    SftpFilterChanged(SftpPaneSide, String),
    SftpSelectEntry(SftpPaneSide, Option<String>),
    SftpRowClick(SftpPaneSide, FileEntry),
    SftpActivateEntry(SftpPaneSide, FileEntry),
    SftpNavigateBack(SftpPaneSide),
    SftpNavigateForward(SftpPaneSide),
    SftpToggleActionsMenu(SftpPaneSide),
    SftpToggleBookmarksMenu(SftpPaneSide),
    SftpToggleBookmarkCurrent(SftpPaneSide),
    SftpCloseMenus,
    SftpToggleHostPicker(SftpPaneSide, bool),
    SftpHostPickerSearch(SftpPaneSide, String),
    SftpHostPickerSelectGroup(SftpPaneSide, Option<String>),
    SftpSelectAll(SftpPaneSide),
    SftpCancelConnect(SftpPaneSide),
    SftpStartTransfer(SftpPaneSide),
    SftpCancelTransfer(String),
    SftpClearFinishedTransfers,
    SftpOpenNewFolder(SftpPaneSide),
    SftpOpenRename(SftpPaneSide, FileEntry),
    SftpOpenChmod(SftpPaneSide, FileEntry),
    SftpOpenDelete(SftpPaneSide, FileEntry),
    SftpOpenEditFile(SftpPaneSide, FileEntry),
    SftpModalInputChanged(String),
    SftpToggleChmodBit(u32),
    SftpEditorAction(window::Id, text_editor::Action),
    SftpEditorCommand(window::Id, EditorCommand),
    SftpEditorOpenMenu(window::Id, Point),
    SftpEditorCloseMenu(window::Id),
    SftpEditorPressTab(window::Id),
    SftpEditorAutoIndentEnter(window::Id),
    SftpEditorScrollToLine(window::Id, usize),
    SftpEditorToggleFind(window::Id),
    SftpEditorFindQuery(window::Id, String),
    SftpEditorFindStep(window::Id, isize),
    SftpEditorZoom(window::Id, f32),
    WindowCloseRequested(window::Id),
    SftpEditorCancelClose(window::Id),
    SftpEditorSaveAndClose(window::Id),
    /// Closes the window without saving.
    SftpEditorClose(window::Id),
    SftpSubmitModal,
    SftpCancelModal,

    // Phase 4.2: Broadcast Input, Command Palette, & Autocomplete/History
    GlobalKeyPressed(keyboard::Key, keyboard::Modifiers),
    ToggleBroadcast,
    SetBroadcastEnabled(bool),
    SetBroadcastScope(BroadcastScope),
    #[allow(dead_code)]
    OpenCommandPalette,
    CloseCommandPalette,
    CommandPaletteQueryChanged(String),
    CommandPaletteConfirm,
    CommandPaletteRun(PaletteAction),
    TerminalAutocompletePick(u64, pane_grid::Pane, usize),
    SetTerminalAutocomplete(bool),
    SetSaveCommandHistory(bool),
    ClearCommandHistory,

    // Phase 5: AI Terminal Assistant & Settings
    AiProviderChanged(AiProvider),
    AiBaseUrlChanged(String),
    AiModelChanged(String),
    AiTemperatureChanged(String),
    AiSystemPromptChanged(String),
    AiAgentModeChanged(AiAgentMode),
    AiApiKeyInputChanged(String),
    SaveAiSettings,
    ClearAiApiKey,
    TestAiConnection,
    AiConnectionTested(Result<String, String>),
    ToggleAiPanel,
    FocusAiPanel,
    FocusAiComposer,
    UnfocusTerminal,
    AiPromptInputChanged(String),
    AiToggleIncludeContext(bool),
    AiSendPrompt,
    AiQuickPrompt(String),
    AiFixLastError,
    AiStopAgent,
    AiChatCompleted(Result<String, String>),
    AiAgentV2TurnCompleted(Result<InteractiveAgentOutcome, String>),
    AiApprovalEditCommand(String),
    AiApprovePending,
    AiRejectPending,
    AiToggleStepExpand(usize, usize),
    AiToggleLiveStepExpand(usize),
    AiClearChat,
    AiRunProposedCommand(usize, usize),
    AiInsertProposedCommand(usize, usize),
    AiCopyProposedCommand(usize, usize),

    // Per-Session Bounded Autopilot
    OpenAutopilotDialog,
    CloseAutopilotDialog,
    AutopilotDurationChanged(u64),
    AutopilotConfirmInputChanged(String),
    ConfirmEnableAutopilot,
    DisableAutopilot(u64),
    AutopilotTick,

    // Hermes Agent Screen
    HermesRefresh,
    HermesLoaded {
        status: HermesStatus,
        sessions: Vec<HermesSession>,
        skills: Vec<String>,
    },
    HermesTabChanged(HermesTab),
    HermesSearchChanged(String),
    HermesLaunch(HermesLaunchMode, Option<String>, Option<String>),
    HermesDeleteSession(String),
    HermesSessionDeleted(String, Result<(), String>),
    HermesCopySessionId(String),
    HermesCopyInstallCmd,

    // Phase 5.2: Zero-Knowledge E2EE Team Sync & Vault Switcher
    ToggleVaultSwitcher,
    ToggleVaultSwitcherFrom(VaultSwitcherAnchor),
    CloseVaultSwitcher,

    // Live Terminal Session Sharing
    OpenShareModal,
    OpenShareSyncSettings,
    CloseShareModal,
    ShareDraftMode(ShareAccessMode),
    ShareDraftTtl(u64),
    ShareDraftPasscode(String),
    StartTerminalShare,
    TerminalShareStarted(u64, u64, String, Result<CreatedShare, String>),
    ToggleActiveShareMode(u64),
    ActiveShareModeToggled(u64, Result<ShareAccessMode, String>),
    CopyShareLink(u64),
    StopTerminalShare(u64),
    OpenNewTeamVaultModal,
    CloseNewTeamVaultModal,
    NewTeamVaultNameChanged(String),
    SubmitNewTeamVaultModal,
    SelectActiveVault(Option<String>),
    OpenTeamSyncSettings,
    SyncAuthModeChanged(SyncAuthMode),
    SyncServerUrlChanged(String),
    SyncEmailChanged(String),
    SyncPasswordChanged(String),
    SyncTeamNameChanged(String),
    SyncSubmitAuth,
    SyncAuthCompleted(Result<TeamConfig, String>),
    SyncRefreshAccount,
    SyncAccountRefreshed(Result<(TeamConfig, Vec<TeamVault>), String>),
    SyncNowAll,
    SyncNowVault(String),
    SyncCompleted(Result<Vec<SyncSummary>, String>),
    SyncNewVaultNameChanged(String),
    SyncCreateVault,
    SyncVaultCreated(Result<TeamVault, String>),
    SyncGenerateInvite,
    SyncInviteGenerated(Result<String, String>),
    SyncInviteCodeInputChanged(String),
    SyncJoinTeam,
    SyncTeamJoined(Result<String, String>),
    SyncLoadMembers,
    SyncMembersLoaded(Result<Vec<ApiTeamMember>, String>),
    SyncShareVaultChanged(Option<String>),
    SyncShareMemberChanged(Option<String>),
    SyncShareRoleChanged(String),
    SyncShareVaultKey,
    SyncVaultShared(Result<String, String>),
    SyncSignOut,

    // Server Health Dashboard & Cloud Inventory Import
    FetchPaneMetrics(u64, u64),
    ToggleMetricsAutoRefresh(bool),
    MetricsTick,
    CloudImportProviderChanged(CloudProvider),
    CloudImportPathChanged(String),
    BrowseCloudImportPath,
    CloudImportPathPicked(NativePickerOutcome),
    CloudImportTokenChanged(String),
    CloudImportProjectChanged(String),
    CloudImportZoneChanged(String),
    RunCloudFileImport,
    RunCloudApiImport,
    CloudImportCompleted(Result<CloudImportReport, String>),
    OpenDataImportSettings,

    // AI Auto-scroll
    AiTimelineScrolled(f32),

    // Built-in AI Browser (persistent profiles + isolated incognito tabs)
    BrowserProfileSearchChanged(String),
    HoverBrowserProfile(String),
    LeaveBrowserProfile(String),
    OpenNewBrowserProfileDrawer,
    OpenEditBrowserProfileDrawer(String),
    OpenSaveBrowserTabAsProfileDrawer(u64),
    BrowserProfileLabelChanged(String),
    BrowserProfileUrlChanged(String),
    BrowserProfileTagsChanged(String),
    BrowserProfileIgnoreTlsChanged(bool),
    SaveBrowserProfile {
        open_after: bool,
    },
    DeleteBrowserProfile(String),
    ClearBrowserProfileData(String),
    OpenBrowserProfile(String),
    BrowserOpenIncognito,
    BrowserCloseTab(u64),
    BrowserUrlChanged(String),
    BrowserNavigateSubmit,
    BrowserOpenUrl(String),
    BrowserOpenUrlInNewTab(String),
    BrowserBack,
    BrowserForward,
    BrowserReload,
    BrowserToggleIgnoreTls,
    BrowserToggleIncludeAi,
    BrowserToggleInspector,
    BrowserInspectorTabChanged(BrowserInspectorTab),
    BrowserClearInspector,
    BrowserAskAi(String),
    BrowserDebugErrorsWithAi,
    BrowserFallbackLoaded(u64, Result<FallbackPage, String>),
    BrowserRestartEngine,
    BrowserSurface(BrowserSurfaceMsg),
    BrowserFocusSurface,
    BrowserCopySelection,
    BrowserCutSelection,
    BrowserSelectAll,
    BrowserCopyText(String),
    BrowserPasteClipboard,
    BrowserPasteReady(Option<String>),
}

pub struct GemaApp {
    pub store: Arc<VaultStore>,
    pub updates: crate::updates::UpdateState,
    pub bridge: SessionBridge,
    pub theme_mode: ThemeMode,
    pub secrets_available: bool,
    pub active_tab: ActiveTab,
    pub active_section: VaultSection,
    pub active_settings_section: SettingsSection,
    pub active_vault_id: Option<String>,
    pub vault_switcher_open: bool,
    pub vault_switcher_anchor: VaultSwitcherAnchor,
    pub new_team_vault_modal: Option<NewTeamVaultModal>,
    pub context_menu: Option<ContextMenuState>,
    pub main_window_id: Option<window::Id>,
    pub window_width: f32,
    pub window_height: f32,
    pub cursor_pos: Point,
    pub team_config: Option<TeamConfig>,
    pub team_vaults: Vec<TeamVault>,
    pub sync_ui: SyncUiState,
    ws_connected_key: Option<(String, Vec<String>)>,
    pub groups: Vec<Group>,
    pub hosts: Vec<Host>,
    pub identities: Vec<Identity>,
    pub keys: Vec<SshKey>,
    pub known_hosts: Vec<KnownHost>,
    pub snippets: Vec<Snippet>,
    pub port_forwards: Vec<PortForward>,
    pub port_forward_statuses: HashMap<String, PortForwardStatus>,
    pub port_forward_pending: HashSet<String>,
    pub notes: Vec<Note>,
    pub notes_ui: NotesState,
    pub session_logs: Vec<SessionLog>,
    pub logs_ui: LogsState,
    pub logs_dir: PathBuf,
    pub ai_logs_dir: PathBuf,
    pub broadcast: BroadcastState,
    pub command_palette: CommandPaletteState,
    pub ai_draft: AiSettingsDraft,
    pub ai_panel: AiPanelState,
    pub autopilot: Arc<Mutex<AutopilotManager>>,
    pub autopilot_dialog: Option<AutopilotDialogState>,
    pub active_shares: HashMap<u64, ActiveShareState>,
    pub share_modal: Option<ShareModalState>,
    pub ai_agent_cancel: Option<Arc<AtomicBool>>,
    pub ai_progress: Vec<AgentProgressEvent>,
    pub ai_active_pane_id: Option<u64>,
    pub ai_pending_approval: Option<AiPendingApprovalUi>,
    pub ai_chats_by_context: HashMap<String, Vec<AiChatEntry>>,
    pub ai_current_context_key: String,
    pub hermes: HermesUiState,
    pub hermes_service: HermesService,
    pub settings: Settings,
    /// The font that `settings.terminal_font_family` leads to on this computer.
    pub terminal_font: TerminalFont,
    pub selected_group_id: Option<String>,
    pub hovered_group_id: Option<String>,
    pub selected_host_id: Option<String>,
    pub hovered_host_id: Option<String>,
    pub terminal_keyboard_focused: bool,
    pub search_query: String,
    pub tag_filter: Option<String>,
    pub tag_filters: HashSet<String>,
    pub tag_search: String,
    pub tag_popover_open: bool,
    pub new_host_menu_open: bool,
    pub keychain_search_open: bool,
    pub keychain_new_menu_open: bool,
    pub snippet_search: String,
    pub snippet_tag_filter: Option<String>,
    pub pf_search: String,
    pub remote_desktops: Vec<RemoteDesktop>,
    pub remote_search: String,
    pub pf_sort: PfSortPref,
    pub pf_new_menu_open: bool,
    pub pf_sort_menu_open: bool,
    pub drawer: Option<DrawerState>,
    pub drawer_confirm_delete: bool,
    pub drawer_more_menu_open: bool,
    pub remove_confirm_modal: Option<RemoveConfirmModal>,
    pub import_modal: Option<ImportModalState>,
    pub key_pem_editor: text_editor::Content,
    pub snippet_editor: text_editor::Content,
    pub terminal_drawer_open: bool,
    pub terminal_drawer_tab: TerminalDrawerTab,
    pub metrics_auto_refresh: bool,
    pub cursor_blink_on: bool,
    pub split_menu: Option<(u64, pane_grid::Pane, Axis)>,
    pub split_menu_search: String,
    pub drawer_snippet_search: String,
    pub ai_panel_width: f32,
    pub ai_panel_resizing: bool,
    pub ai_mode_menu_open: bool,
    pub ai_composer_content: text_editor::Content,
    pub data_draft: DataTransferDraft,
    pub cloud_import: CloudImportDraft,
    pub active_prompt: Option<PromptModalState>,
    pub prompt_queue: VecDeque<PendingPrompt>,
    pub active_snippet_run: Option<SnippetRunModalState>,
    pub sftp: SftpState,
    pub sftp_editors: Vec<SftpEditorDoc>,
    /// Gema ends once the last editor has closed.
    pub quits_after_editors: bool,
    pub main_window_closed: bool,
    pub detached_windows: Vec<DetachedTerminalWindow>,
    pub renaming_tab: Option<(u64, String)>,
    pub tab_drag: Option<TabDragState>,
    suppress_next_tab_activate: bool,
    pub browser_profiles: Vec<BrowserProfile>,
    pub browser_profile_search: String,
    pub hovered_browser_profile_id: Option<String>,
    pub browser: BrowserState,
    pub toasts: Vec<Toast>,
    pub sessions: Vec<SessionTab>,
    pub open_log_tabs: Vec<OpenLogTab>,
    pub remote_tabs: Vec<RemoteTab>,
    next_toast_id: u64,
    next_tab_id: u64,
    next_pane_id: u64,
}

#[cfg(not(test))]
fn cleanup_stale_browser_profiles() {
    let dir = resolve_data_dir().join("browser_profiles");
    let current_ephemeral = format!("ephemeral-{}-", std::process::id());
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let s = name.to_string_lossy();
            // Never delete `profile-*` directories (those hold persistent user sessions).
            let is_stale_ephemeral = s.starts_with("tab-")
                || (s.starts_with("ephemeral-") && !s.starts_with(&current_ephemeral));
            if is_stale_ephemeral {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
}

fn gema_window_platform_specific() -> window::settings::PlatformSpecific {
    #[cfg(target_os = "linux")]
    {
        window::settings::PlatformSpecific {
            application_id: crate::icons::APP_ID.to_string(),
            ..window::settings::PlatformSpecific::default()
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        window::settings::PlatformSpecific::default()
    }
}

/// Opens a window whose only bar is the one that Gema draws. macOS puts its window
/// buttons on top of that bar; elsewhere Gema draws the buttons as well.
fn open_one_bar_window(size: Size, min_size: Size) -> (window::Id, Task<window::Id>) {
    let (id, open) = window::open(one_bar_window(size, min_size));
    #[cfg(target_os = "macos")]
    let open = open.then(|id| {
        window::run(id, move |window| {
            let height = f64::from(views::TITLEBAR_HEIGHT);
            let ready = window
                .window_handle()
                .is_ok_and(|handle| gema_macos::use_own_title_bar(handle, height));
            if !ready {
                tracing::warn!("could not prepare the title bar");
            }
            id
        })
    });
    (id, open)
}

fn one_bar_window(size: Size, min_size: Size) -> window::Settings {
    #[cfg(not(target_os = "macos"))]
    let platform_specific = gema_window_platform_specific();
    #[cfg(target_os = "macos")]
    let platform_specific = window::settings::PlatformSpecific {
        title_hidden: true,
        titlebar_transparent: true,
        fullsize_content_view: true,
    };
    window::Settings {
        size,
        min_size: Some(min_size),
        decorations: cfg!(target_os = "macos"),
        icon: crate::icons::app_window_icon(),
        platform_specific,
        ..window::Settings::default()
    }
}

fn unfocus_all_inputs() -> Task<Message> {
    operation::focus(WidgetId::new("__gema_terminal_focus_sink__"))
}

impl GemaApp {
    /// Entrypoint constructor using OS Vault DB (`$GEMA_DATA_DIR/vault.db`) and OS Keychain.
    pub fn new() -> (Self, Task<Message>) {
        let db_path = default_vault_db_path();
        let secrets = Arc::new(OsKeyringStore::new());
        match VaultStore::open(&db_path, secrets) {
            Ok(store) => {
                let (mut app, init_task) = Self::new_with_store(Arc::new(store));
                let win_task = app.open_main_window();
                let hermes_task = app.spawn_hermes_refresh();
                let update_task = Task::done(Message::Update(crate::updates::UpdateMsg::AutoCheck));
                (
                    app,
                    Task::batch([win_task, init_task, hermes_task, update_task]),
                )
            }
            Err(err) => {
                tracing::error!(error = %err, "failed to open Vault DB; falling back to ephemeral vault");
                let fallback = Arc::new(
                    VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new()))
                        .expect("in-memory vault should open"),
                );
                let (mut app, task) = Self::new_with_store(fallback);
                let win_task = app.open_main_window();
                app.set_toast(ToastTone::Danger, format!("Failed to open Vault DB: {err}"));
                (app, Task::batch([win_task, task]))
            }
        }
    }

    fn open_main_window(&mut self) -> Task<Message> {
        let (id, task) = open_one_bar_window(Size::new(1280.0, 820.0), Size::new(760.0, 480.0));
        self.main_window_id = Some(id);
        task.discard()
    }

    /// Deterministic constructor injected with an explicit [`VaultStore`] (used by tests).
    pub fn new_with_store(store: Arc<VaultStore>) -> (Self, Task<Message>) {
        let settings = store.get_settings().unwrap_or_default();
        let data_draft = DataTransferDraft::from_settings(&settings);
        let secrets_available = store.get_ai_api_key().is_ok();
        let has_ai_key = store.has_ai_api_key();
        let ai_draft = AiSettingsDraft::from_settings(&settings, has_ai_key);
        let theme_mode = ThemeMode::from_preference(settings.theme);
        let _ = store.prune_session_logs(settings.log_retention_days);

        let mut app = Self {
            store,
            updates: crate::updates::UpdateState::new(),
            bridge: SessionBridge::new(),
            theme_mode,
            secrets_available,
            active_tab: ActiveTab::Vaults,
            active_section: VaultSection::Hosts,
            active_settings_section: SettingsSection::Terminal,
            active_vault_id: None,
            vault_switcher_open: false,
            vault_switcher_anchor: VaultSwitcherAnchor::HostsToolbar,
            new_team_vault_modal: None,
            context_menu: None,
            main_window_id: None,
            window_width: 1280.0,
            window_height: 820.0,
            cursor_pos: Point::ORIGIN,
            team_config: None,
            team_vaults: Vec::new(),
            sync_ui: SyncUiState::default(),
            ws_connected_key: None,
            groups: Vec::new(),
            hosts: Vec::new(),
            identities: Vec::new(),
            keys: Vec::new(),
            known_hosts: Vec::new(),
            snippets: Vec::new(),
            port_forwards: Vec::new(),
            port_forward_statuses: HashMap::new(),
            port_forward_pending: HashSet::new(),
            notes: Vec::new(),
            notes_ui: NotesState::default(),
            session_logs: Vec::new(),
            logs_ui: LogsState::default(),
            logs_dir: default_session_logs_dir(),
            ai_logs_dir: default_ai_logs_dir(),
            broadcast: BroadcastState::default(),
            command_palette: CommandPaletteState::default(),
            ai_draft,
            ai_panel: AiPanelState::default(),
            autopilot: Arc::new(Mutex::new(AutopilotManager::new())),
            autopilot_dialog: None,
            active_shares: HashMap::new(),
            share_modal: None,
            ai_agent_cancel: None,
            ai_progress: Vec::new(),
            ai_active_pane_id: None,
            ai_pending_approval: None,
            ai_chats_by_context: HashMap::new(),
            ai_current_context_key: "workspace".to_string(),
            hermes: HermesUiState::default(),
            hermes_service: HermesService::default(),
            terminal_font: TerminalFont::from_setting(&settings.terminal_font_family),
            settings,
            selected_group_id: None,
            hovered_group_id: None,
            selected_host_id: None,
            hovered_host_id: None,
            terminal_keyboard_focused: true,
            search_query: String::new(),
            tag_filter: None,
            tag_filters: HashSet::new(),
            tag_search: String::new(),
            tag_popover_open: false,
            new_host_menu_open: false,
            keychain_search_open: false,
            keychain_new_menu_open: false,
            snippet_search: String::new(),
            snippet_tag_filter: None,
            pf_search: String::new(),
            remote_desktops: Vec::new(),
            remote_search: String::new(),
            pf_sort: PfSortPref::Az,
            pf_new_menu_open: false,
            pf_sort_menu_open: false,
            drawer: None,
            drawer_confirm_delete: false,
            drawer_more_menu_open: false,
            remove_confirm_modal: None,
            import_modal: None,
            key_pem_editor: text_editor::Content::new(),
            snippet_editor: text_editor::Content::new(),
            terminal_drawer_open: false,
            terminal_drawer_tab: TerminalDrawerTab::Actions,
            metrics_auto_refresh: false,
            cursor_blink_on: true,
            split_menu: None,
            split_menu_search: String::new(),
            drawer_snippet_search: String::new(),
            ai_panel_width: 420.0,
            ai_panel_resizing: false,
            ai_mode_menu_open: false,
            ai_composer_content: text_editor::Content::new(),
            data_draft,
            cloud_import: CloudImportDraft::default(),
            active_prompt: None,
            prompt_queue: VecDeque::new(),
            active_snippet_run: None,
            sftp: SftpState::new(user_home_dir(), resolve_data_dir()),
            sftp_editors: Vec::new(),
            quits_after_editors: false,
            main_window_closed: false,
            detached_windows: Vec::new(),
            renaming_tab: None,
            tab_drag: None,
            suppress_next_tab_activate: false,
            browser_profiles: Vec::new(),
            browser_profile_search: String::new(),
            hovered_browser_profile_id: None,
            browser: BrowserState::default(),
            toasts: Vec::new(),
            sessions: Vec::new(),
            open_log_tabs: Vec::new(),
            remote_tabs: Vec::new(),
            next_toast_id: 1,
            next_tab_id: 1,
            next_pane_id: 1,
        };
        app.refresh_vault();
        #[cfg(not(test))]
        cleanup_stale_browser_profiles();
        (app, Task::none())
    }

    pub fn terminal_receives_keyboard(&self, pane_focused: bool, find_open: bool) -> bool {
        pane_focused
            && self.terminal_keyboard_focused
            && !find_open
            && !self.command_palette.open
            && self.active_prompt.is_none()
            && self.autopilot_dialog.is_none()
            && self.active_snippet_run.is_none()
            && self.split_menu.is_none()
    }

    /// Whether typing may go to a remote desktop. Anything that can hold a text
    /// field or a question closes it, so a password meant for a dialog is never
    /// typed into the remote computer.
    pub fn remote_receives_keyboard(&self) -> bool {
        self.terminal_receives_keyboard(true, false)
            && self.drawer.is_none()
            && self.context_menu.is_none()
            && self.renaming_tab.is_none()
            && self.share_modal.is_none()
            && self.import_modal.is_none()
            && self.remove_confirm_modal.is_none()
            && self.new_team_vault_modal.is_none()
            && self.sftp.modal.is_none()
            && !self.vault_switcher_open
    }

    /// Whether a remote desktop has the keyboard of this window. It then gets the
    /// shortcuts itself. Leaving its tab would also keep the release of Ctrl from it.
    pub fn remote_keeps_shortcuts(&self, win_id: window::Id) -> bool {
        let ActiveTab::Remote(tab_id) = self.active_tab else {
            return false;
        };
        self.detached_windows.iter().all(|w| w.window_id != win_id)
            && self.remote_receives_keyboard()
            && self
                .remote_tabs
                .iter()
                .any(|t| t.id == tab_id && matches!(t.status, RemoteStatus::Connected))
    }

    /// Whether something is open that has to be answered or closed first.
    fn dialog_is_open(&self) -> bool {
        self.command_palette.open
            || self.active_prompt.is_some()
            || self.autopilot_dialog.is_some()
            || self.active_snippet_run.is_some()
            || self.renaming_tab.is_some()
            || self.share_modal.is_some()
            || self.import_modal.is_some()
            || self.remove_confirm_modal.is_some()
            || self.new_team_vault_modal.is_some()
            || self.sftp.modal.is_some()
            || self.tab_drag.as_ref().is_some_and(|d| d.active)
    }

    pub fn is_browser_active(&self) -> bool {
        matches!(self.active_tab, ActiveTab::Browser(_))
    }

    pub fn active_browser_tab(&self) -> Option<&BrowserTabState> {
        match self.active_tab {
            ActiveTab::Browser(id) => self.browser.tab(id),
            _ => self.browser.tabs.last(),
        }
    }

    pub fn active_browser_tab_id(&self) -> Option<u64> {
        self.active_browser_tab().map(|t| t.id)
    }

    pub fn title(&self) -> String {
        match self.active_tab {
            ActiveTab::Vaults => format!("Gema Terminal — {}", self.active_section.label()),
            ActiveTab::Sftp => "Gema Terminal — SFTP".to_string(),
            ActiveTab::Settings => "Gema Terminal — Settings".to_string(),
            ActiveTab::Session(tab_id) => self
                .sessions
                .iter()
                .find(|t| t.id == tab_id)
                .map(|t| format!("Gema Terminal — {}", t.title))
                .unwrap_or_else(|| "Gema Terminal".to_string()),
            ActiveTab::Browser(tab_id) => self
                .browser
                .tab(tab_id)
                .map(|t| format!("Gema Terminal — {}", BrowserState::tab_display_title(t)))
                .unwrap_or_else(|| "Gema Terminal — Browser".to_string()),
            ActiveTab::Log(tab_id) => self
                .open_log_tabs
                .iter()
                .find(|t| t.id == tab_id)
                .map(|t| format!("Gema Terminal — Log: {}", t.title))
                .unwrap_or_else(|| "Gema Terminal — Session Log".to_string()),
            ActiveTab::Remote(tab_id) => self
                .remote_tabs
                .iter()
                .find(|t| t.id == tab_id)
                .map(|t| format!("Gema Terminal — {}", t.title))
                .unwrap_or_else(|| "Gema Terminal — Remote Desktop".to_string()),
        }
    }

    pub fn theme(&self) -> Theme {
        match self.theme_mode {
            ThemeMode::Dark => Theme::Dark,
            ThemeMode::Light => Theme::Light,
        }
    }

    pub fn title_for_window(&self, win: window::Id) -> String {
        if let Some(ed) = self.sftp_editors.iter().find(|e| e.window_id == win) {
            let dot = if ed.dirty { "● " } else { "" };
            return format!("{dot}{} — Gema Editor", ed.filename);
        }
        if let Some(dw) = self.detached_windows.iter().find(|w| w.window_id == win) {
            if let Some(tab) = self.sessions.iter().find(|t| t.id == dw.active_session_id) {
                return format!("Gema Terminal — {}", tab.title);
            }
            return "Gema Terminal".to_string();
        }
        self.title()
    }

    pub fn view_window(&self, win: window::Id) -> iced::Element<'_, Message> {
        if let Some(ed) = self.sftp_editors.iter().find(|e| e.window_id == win) {
            return views::sftp::view_sftp_editor_window(
                ed,
                crate::theme::Palette::for_mode(self.theme_mode),
            );
        }
        crate::shortcuts::with_window_shortcuts(
            self.view_window_content(win),
            win,
            self.remote_keeps_shortcuts(win),
        )
    }

    fn view_window_content(&self, win: window::Id) -> iced::Element<'_, Message> {
        if let Some(dw) = self.detached_windows.iter().find(|w| w.window_id == win) {
            return views::view_detached_terminal_window(
                self,
                crate::theme::Palette::for_mode(self.theme_mode),
                dw,
            );
        }
        self.view()
    }

    pub fn theme_for_window(&self, _win: window::Id) -> Theme {
        self.theme()
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let keys = event::listen_with(|ev, _status, win_id| match ev {
            iced::Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                modified_key,
                modifiers,
                ..
            }) => {
                let is_macos = cfg!(target_os = "macos");
                let primary_mod = if is_macos {
                    modifiers.logo()
                } else {
                    modifiers.control()
                };
                let is_editor_shortcut = primary_mod
                    && !modifiers.alt()
                    && matches!(
                        key.as_ref(),
                        keyboard::Key::Character(c)
                            if c.eq_ignore_ascii_case("s") || c.eq_ignore_ascii_case("f")
                    );
                let nav_key = if matches!(modified_key, keyboard::Key::Unidentified) {
                    &key
                } else {
                    &modified_key
                };
                let handled_nav = matches!(
                    nav_key.as_ref(),
                    keyboard::Key::Named(
                        keyboard::key::Named::Escape
                            | keyboard::key::Named::ArrowUp
                            | keyboard::key::Named::ArrowDown
                            | keyboard::key::Named::Enter
                    )
                );
                let is_sftp_hidden_shortcut = if is_macos {
                    modifiers.logo()
                        && modifiers.shift()
                        && matches!(key.as_ref(), keyboard::Key::Character(c) if c == ".")
                } else {
                    modifiers.control()
                        && !modifiers.alt()
                        && !modifiers.shift()
                        && matches!(key.as_ref(), keyboard::Key::Character(c) if c.eq_ignore_ascii_case("h"))
                };
                if is_editor_shortcut
                    || is_sftp_hidden_shortcut
                    || is_app_shortcut(&key, modifiers, is_macos)
                {
                    Some(Message::WindowKeyPressed(win_id, key, modifiers))
                } else if handled_nav {
                    Some(Message::WindowKeyPressed(
                        win_id,
                        nav_key.clone(),
                        modifiers,
                    ))
                } else {
                    None
                }
            }
            _ => None,
        });
        let ui_events = event::listen_with(|ev, _status, win_id| match ev {
            iced::Event::Window(window::Event::Resized(size)) => {
                Some(Message::WindowResizedFor(win_id, size.width, size.height))
            }
            iced::Event::Mouse(mouse::Event::CursorMoved { position }) => {
                record_cursor_pos(win_id, position);
                None
            }
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                Some(Message::GlobalMouseUp)
            }
            _ => None,
        });
        let mut subs = vec![
            self.bridge.subscription().map(Message::Bridge),
            if self.remote_tabs.iter().any(RemoteTab::needs_tick) {
                iced::time::every(std::time::Duration::from_millis(33)).map(|_| Message::RemoteTick)
            } else {
                Subscription::none()
            },
            window::close_events().map(Message::WindowClosed),
            window::close_requests().map(Message::WindowCloseRequested),
            crate::updates::subscription(self),
            keys,
            ui_events,
        ];
        if self.ai_panel_resizing || self.tab_drag.is_some() {
            subs.push(event::listen_with(|ev, _status, win_id| match ev {
                iced::Event::Mouse(mouse::Event::CursorMoved { position }) => {
                    Some(Message::WindowCursorMoved(win_id, position))
                }
                iced::Event::Mouse(mouse::Event::CursorLeft) => {
                    Some(Message::TabDragWindowLeft(win_id))
                }
                iced::Event::Mouse(mouse::Event::CursorEntered) => {
                    Some(Message::TabDragWindowEntered(win_id))
                }
                _ => None,
            }));
        }
        if self.tab_drag.is_some() {
            subs.push(
                iced::time::every(Duration::from_millis(50))
                    .map(|_| Message::TabDragSpringLoadTick),
            );
        }
        if self.settings.cursor_blink
            && (matches!(self.active_tab, ActiveTab::Session(_))
                || !self.detached_windows.is_empty())
        {
            subs.push(
                iced::time::every(Duration::from_millis(530)).map(|_| Message::CursorBlinkTick),
            );
        }
        if self.terminal_drawer_open
            && self.metrics_auto_refresh
            && matches!(self.active_tab, ActiveTab::Session(_))
        {
            subs.push(
                iced::time::every(std::time::Duration::from_secs(5)).map(|_| Message::MetricsTick),
            );
        }
        if self
            .autopilot
            .lock()
            .expect("autopilot lock")
            .has_any_active(Instant::now())
        {
            subs.push(
                iced::time::every(std::time::Duration::from_secs(1))
                    .map(|_| Message::AutopilotTick),
            );
        }
        if !self.toasts.is_empty() {
            subs.push(iced::time::every(Duration::from_millis(250)).map(|_| Message::ToastTick));
        }
        Subscription::batch(subs)
    }

    pub fn refresh_vault(&mut self) {
        if let Ok(groups) = self.store.list_groups() {
            self.groups = groups;
        }
        if let Ok(hosts) = self.store.list_hosts() {
            self.hosts = hosts;
        }
        if let Ok(identities) = self.store.list_identities() {
            self.identities = identities;
        }
        if let Ok(keys) = self.store.list_keys() {
            self.keys = keys;
        }
        if let Ok(known_hosts) = self.store.list_known_hosts() {
            self.known_hosts = known_hosts;
        }
        if let Ok(snippets) = self.store.list_snippets() {
            self.snippets = snippets;
        }
        if let Ok(remote_desktops) = self.store.list_remote_desktops() {
            self.remote_desktops = remote_desktops;
        }
        if let Ok(port_forwards) = self.store.list_port_forwards() {
            let valid_ids: HashSet<&str> = port_forwards.iter().map(|p| p.id.as_str()).collect();
            self.port_forward_statuses
                .retain(|id, _| valid_ids.contains(id.as_str()));
            self.port_forwards = port_forwards;
        }
        if let Ok(notes) = self.store.list_notes() {
            if let Some(selected_id) = &self.notes_ui.selected_id {
                if !notes.iter().any(|n| &n.id == selected_id) {
                    self.notes_ui.selected_id = None;
                }
            }
            self.notes = notes;
        }
        if let Ok(profiles) = self.store.list_browser_profiles() {
            self.browser_profiles = profiles;
        }
        self.refresh_session_logs();
        self.team_config = self.store.get_team_config().ok().flatten();
        self.team_vaults = self.store.list_team_vaults().unwrap_or_default();
        if let Some(ref active) = self.active_vault_id {
            if !self.team_vaults.iter().any(|v| &v.id == active) {
                self.active_vault_id = None;
            }
        }
        if let Some(ref cfg) = self.team_config {
            if self.sync_ui.server_url.trim().is_empty() {
                self.sync_ui.server_url = cfg.server_url.clone();
            }
            if self.sync_ui.email.trim().is_empty() {
                self.sync_ui.email = cfg.email.clone();
            }
        }
        if let Some(ref gid) = self.selected_group_id {
            if !self
                .groups
                .iter()
                .any(|g| &g.id == gid && g.vault_id == self.active_vault_id)
            {
                self.selected_group_id = None;
            }
        }
        if let Some(ref gid) = self.hovered_group_id {
            if !self
                .groups
                .iter()
                .any(|g| &g.id == gid && g.vault_id == self.active_vault_id)
            {
                self.hovered_group_id = None;
            }
        }
        if let Some(ref hid) = self.hovered_host_id {
            if !self
                .hosts
                .iter()
                .any(|h| &h.id == hid && h.vault_id == self.active_vault_id)
            {
                self.hovered_host_id = None;
            }
        }
        if let Some(ref nid) = self.notes_ui.selected_id {
            if !self
                .notes
                .iter()
                .any(|n| &n.id == nid && n.vault_id == self.active_vault_id)
            {
                self.notes_ui.reset_new();
            }
        }
        if self
            .sync_ui
            .share_vault_id
            .as_ref()
            .is_none_or(|id| !self.team_vaults.iter().any(|v| &v.id == id))
        {
            self.sync_ui.share_vault_id = self.team_vaults.first().map(|v| v.id.clone());
        }
        if let Ok(settings) = self.store.get_settings() {
            self.theme_mode = ThemeMode::from_preference(settings.theme);
            self.set_settings(settings);
        }
        self.sync_realtime_ws();
        self.clear_all_terminal_caches();
    }

    pub fn view(&self) -> iced::Element<'_, Message> {
        views::view_app(self)
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::NoOp => {}
            Message::WindowResized(width) => {
                self.window_width = width.max(480.0);
            }
            Message::WindowResizedFor(win_id, width, height) => {
                if let Some(ed) = self.sftp_editors.iter_mut().find(|e| e.window_id == win_id) {
                    ed.window_width = width.max(560.0);
                    ed.window_height = height.max(380.0);
                } else if let Some(dw) = self
                    .detached_windows
                    .iter_mut()
                    .find(|w| w.window_id == win_id)
                {
                    dw.width = width.max(640.0);
                    dw.height = height.max(420.0);
                } else if self.main_window_id.is_none() || self.main_window_id == Some(win_id) {
                    self.window_width = width.max(480.0);
                    self.window_height = height.max(360.0);
                }
            }
            Message::CursorMoved(pos) => {
                self.cursor_pos = pos;
                if self.ai_panel_resizing {
                    self.ai_panel_width = (self.window_width - pos.x)
                        .clamp(320.0, (self.window_width * 0.8).max(360.0));
                }
            }
            Message::WindowCursorMoved(win_id, pos) => {
                if self.main_window_id.is_none() || self.main_window_id == Some(win_id) {
                    self.cursor_pos = pos;
                    if self.ai_panel_resizing {
                        self.ai_panel_width = (self.window_width - pos.x)
                            .clamp(320.0, (self.window_width * 0.8).max(360.0));
                    }
                }
                if let Some(drag) = &mut self.tab_drag {
                    let is_main =
                        self.main_window_id.is_none() || self.main_window_id == Some(win_id);
                    let owner = if is_main { None } else { Some(win_id) };
                    drag.current_pos = pos;
                    drag.current_window = owner;
                    drag.cursor_outside_window = false;
                    let dx = pos.x - drag.press_pos.x;
                    let dy = pos.y - drag.press_pos.y;
                    if dx * dx + dy * dy >= 64.0 {
                        drag.active = true;
                    }
                    let (ww, wh) = if let Some(dw) =
                        self.detached_windows.iter().find(|w| w.window_id == win_id)
                    {
                        (dw.width, dw.height)
                    } else {
                        (self.window_width, self.window_height)
                    };
                    if drag.active
                        && (pos.y < -24.0
                            || pos.y > wh + 24.0
                            || pos.x < -24.0
                            || pos.x > ww + 24.0)
                    {
                        drag.cursor_outside_window = true;
                    }
                }
            }
            Message::Update(message) => return crate::updates::handle(self, message),
            Message::WindowCloseRequested(win_id) => {
                // Iced closes the other windows by itself.
                if let Some(ed) = self.sftp_editor_mut(win_id) {
                    if !ed.dirty {
                        return self.close_sftp_editor(win_id);
                    }
                    ed.menu = None;
                    ed.confirms_close = true;
                }
            }
            Message::WindowClosed(closed_id) => {
                if self.main_window_id == Some(closed_id) {
                    self.main_window_closed = true;
                    return self.quit();
                }
                if self
                    .detached_windows
                    .iter()
                    .any(|w| w.window_id == closed_id)
                {
                    let owned_tab_ids: Vec<u64> = self
                        .sessions
                        .iter()
                        .filter(|t| t.owner_window == Some(closed_id))
                        .map(|t| t.id)
                        .collect();
                    self.detached_windows.retain(|w| w.window_id != closed_id);
                    for tid in owned_tab_ids {
                        let _ = self.close_session_tab(tid);
                    }
                    return Task::none();
                }
                self.sftp_editors.retain(|e| e.window_id != closed_id);
            }
            Message::WindowKeyPressed(win_id, key, modifiers) => {
                if let Some(ed) = self.sftp_editor_mut(win_id) {
                    let is_escape = key == keyboard::Key::Named(keyboard::key::Named::Escape);
                    if ed.confirms_close {
                        if is_escape {
                            return self.update(Message::SftpEditorCancelClose(win_id));
                        }
                        return Task::none();
                    }
                    if is_escape {
                        if ed.menu.take().is_none() && ed.show_find {
                            return self.update(Message::SftpEditorToggleFind(win_id));
                        }
                        return Task::none();
                    }
                    let primary_mod = if cfg!(target_os = "macos") {
                        modifiers.logo()
                    } else {
                        modifiers.control()
                    };
                    if let keyboard::Key::Character(c) = key.as_ref() {
                        let command = if c.eq_ignore_ascii_case("s") {
                            EditorCommand::Save
                        } else if c.eq_ignore_ascii_case("f") {
                            EditorCommand::Find
                        } else {
                            return Task::none();
                        };
                        if primary_mod && !modifiers.alt() {
                            return self.run_editor_command(win_id, command);
                        }
                    }
                    return Task::none();
                }
                return self.handle_global_key(win_id, key, modifiers);
            }
            Message::WindowShortcut(win_id, shortcut) => {
                return self.handle_window_shortcut(win_id, shortcut);
            }
            Message::GlobalMouseUp => {
                self.ai_panel_resizing = false;
                if let Some(drag) = self.tab_drag.take() {
                    if drag.active {
                        self.suppress_next_tab_activate = true;
                        if let Some((target_tab_id, target_pane, zone)) = drag.hovered_pane {
                            if target_tab_id != drag.source_tab_id {
                                return self.merge_session_tab_into_split(
                                    drag.source_tab_id,
                                    target_tab_id,
                                    target_pane,
                                    zone,
                                );
                            }
                        } else if let Some((target_id, drop_kind)) = drag.hovered_tab {
                            if target_id != drag.source_tab_id {
                                match drop_kind {
                                    TabDropKind::MergeSplit => {
                                        if let Some(target_pane) = self
                                            .sessions
                                            .iter()
                                            .find(|t| t.id == target_id)
                                            .map(|t| t.focused_pane)
                                        {
                                            return self.merge_session_tab_into_split(
                                                drag.source_tab_id,
                                                target_id,
                                                target_pane,
                                                SplitDropZone::Right,
                                            );
                                        }
                                    }
                                    TabDropKind::ReorderBefore | TabDropKind::ReorderAfter => {
                                        let after = drop_kind == TabDropKind::ReorderAfter;
                                        let target_win = self
                                            .sessions
                                            .iter()
                                            .find(|t| t.id == target_id)
                                            .and_then(|t| t.owner_window);
                                        if target_win == drag.source_window {
                                            self.reorder_session_tab_relative(
                                                drag.source_tab_id,
                                                target_id,
                                                after,
                                            );
                                        } else {
                                            let task = self.move_session_tab_to_window(
                                                drag.source_tab_id,
                                                target_win,
                                            );
                                            self.reorder_session_tab_relative(
                                                drag.source_tab_id,
                                                target_id,
                                                after,
                                            );
                                            return task;
                                        }
                                    }
                                }
                            }
                        } else if drag.cursor_outside_window {
                            let same_win_count = self
                                .sessions
                                .iter()
                                .filter(|t| t.owner_window == drag.source_window)
                                .count();
                            if drag.source_window.is_none() || same_win_count > 1 {
                                return self.detach_session_tab_to_new_window(drag.source_tab_id);
                            }
                        }
                    }
                }
            }
            Message::DragWindowFor(win_id) => return window::drag(win_id),
            Message::MinimizeWindowFor(win_id) => return window::minimize(win_id, true),
            Message::MaximizeWindowFor(win_id) => return window::toggle_maximize(win_id),
            Message::CloseWindowFor(win_id) => {
                if self.main_window_id == Some(win_id) {
                    self.close_all_browser_sessions();
                }
                return window::close(win_id);
            }
            Message::DragWindow => {
                return if let Some(id) = self.main_window_id {
                    window::drag(id)
                } else {
                    window::oldest().and_then(window::drag)
                };
            }
            Message::MinimizeWindow => {
                return if let Some(id) = self.main_window_id {
                    window::minimize(id, true)
                } else {
                    window::oldest().and_then(|id| window::minimize(id, true))
                };
            }
            Message::MaximizeWindow => {
                return if let Some(id) = self.main_window_id {
                    window::toggle_maximize(id)
                } else {
                    window::oldest().and_then(window::toggle_maximize)
                };
            }
            Message::CloseWindow => {
                self.close_all_browser_sessions();
                return if let Some(id) = self.main_window_id {
                    window::close(id)
                } else {
                    window::oldest().and_then(window::close)
                };
            }
            Message::DismissToast => {
                if !self.toasts.is_empty() {
                    self.toasts.remove(0);
                }
            }
            Message::DismissToastAt(id) => {
                self.toasts.retain(|t| t.id != id);
            }
            Message::ToastTick => {
                self.prune_expired_toasts(Instant::now());
            }
            Message::OpenContextMenu(items) => {
                self.vault_switcher_open = false;
                self.tag_popover_open = false;
                self.keychain_new_menu_open = false;
                self.pf_new_menu_open = false;
                self.pf_sort_menu_open = false;
                self.context_menu = Some(ContextMenuState {
                    window_id: None,
                    position: last_cursor_pos_for(self.main_window_id).unwrap_or(self.cursor_pos),
                    items,
                });
            }
            Message::OpenContextMenuFor(window_id, items) => {
                self.vault_switcher_open = false;
                self.tag_popover_open = false;
                self.keychain_new_menu_open = false;
                self.pf_new_menu_open = false;
                self.pf_sort_menu_open = false;
                let target_win = window_id.or(self.main_window_id);
                self.context_menu = Some(ContextMenuState {
                    window_id,
                    position: last_cursor_pos_for(target_win).unwrap_or(self.cursor_pos),
                    items,
                });
            }
            Message::CloseContextMenu => {
                self.context_menu = None;
            }
            Message::RunContextMenuItem(inner) => {
                self.context_menu = None;
                return self.update(*inner);
            }

            Message::ActivateTab(tab) => {
                self.active_tab = tab;
                self.hovered_host_id = None;
                self.hovered_group_id = None;
                self.hovered_browser_profile_id = None;
                self.sync_ai_chat_context();
                if matches!(tab, ActiveTab::Session(_)) {
                    self.terminal_keyboard_focused = true;
                    return unfocus_all_inputs();
                }
                if let ActiveTab::Browser(bid) = tab {
                    self.terminal_keyboard_focused = false;
                    if let Some(btab) = self.browser.tab_mut(bid) {
                        btab.focused = true;
                    }
                }
                if let ActiveTab::Log(tab_id) = tab {
                    if let Some(log_id) = self
                        .open_log_tabs
                        .iter()
                        .find(|t| t.id == tab_id)
                        .map(|t| t.log_id.clone())
                    {
                        self.load_selected_log_content(&log_id);
                    }
                }
                if tab == ActiveTab::Sftp {
                    if self.sftp.left.mode == SftpPaneMode::Local && !self.sftp.left.loaded_once {
                        self.sftp_load_local_dir(
                            SftpPaneSide::Left,
                            &self.sftp.left.current_path.clone(),
                            false,
                        );
                    }
                    if self.sftp.right.mode == SftpPaneMode::Local && !self.sftp.right.loaded_once {
                        self.sftp_load_local_dir(
                            SftpPaneSide::Right,
                            &self.sftp.right.current_path.clone(),
                            false,
                        );
                    }
                }
            }
            Message::SelectSection(section) => {
                self.active_section = section;
                self.hovered_host_id = None;
                self.hovered_group_id = None;
                self.hovered_browser_profile_id = None;
                self.drawer = None;
                self.drawer_confirm_delete = false;
                self.vault_switcher_open = false;
                self.tag_popover_open = false;
                self.keychain_new_menu_open = false;
                self.pf_new_menu_open = false;
                self.pf_sort_menu_open = false;
                self.active_tab = ActiveTab::Vaults;
                self.sync_ai_chat_context();
                if section == VaultSection::Logs {
                    self.refresh_session_logs();
                }
            }
            Message::SelectSettingsSection(section) => self.active_settings_section = section,
            Message::ToggleTheme => {
                let next_pref = match self.theme_mode {
                    ThemeMode::Dark => ThemePreference::Light,
                    ThemeMode::Light => ThemePreference::Dark,
                };
                self.apply_settings_update(|s| s.theme = next_pref);
            }
            Message::ToggleTerminalDrawer => {
                self.terminal_drawer_open = !self.terminal_drawer_open;
                if self.terminal_drawer_open {
                    if let ActiveTab::Session(tab_id) = self.active_tab {
                        if let Some(pane_id) = self
                            .sessions
                            .iter()
                            .find(|t| t.id == tab_id)
                            .and_then(|t| t.panes.get(t.focused_pane))
                            .map(|p| p.id)
                        {
                            self.request_pane_metrics(tab_id, pane_id);
                        }
                    }
                }
            }
            Message::SearchChanged(q) => self.search_query = q,
            Message::SelectGroup(group_id) => {
                self.selected_group_id = group_id;
                self.hovered_host_id = None;
                self.hovered_group_id = None;
                self.tag_popover_open = false;
                self.new_host_menu_open = false;
            }
            Message::HoverGroupCard(group_id) => {
                self.hovered_group_id = Some(group_id);
            }
            Message::LeaveGroupCard(group_id) => {
                if self.hovered_group_id.as_deref() == Some(group_id.as_str()) {
                    self.hovered_group_id = None;
                }
            }
            Message::HoverHostCard(host_id) => {
                self.hovered_host_id = Some(host_id);
            }
            Message::LeaveHostCard(host_id) => {
                if self.hovered_host_id.as_deref() == Some(host_id.as_str()) {
                    self.hovered_host_id = None;
                }
            }
            Message::SelectHostCard(host_id) => {
                self.selected_host_id = host_id.clone();
                self.new_host_menu_open = false;
                self.tag_popover_open = false;
                if matches!(self.drawer, Some(DrawerState::Host(_))) {
                    if let Some(id) = host_id {
                        if let Some(host) = self.hosts.iter().find(|h| h.id == id) {
                            self.drawer =
                                Some(DrawerState::Host(Box::new(HostDraft::from_host(host))));
                        }
                    }
                }
            }
            Message::OpenHostSftp(host_id) => {
                self.active_tab = ActiveTab::Sftp;
                if self.sftp.left.mode == SftpPaneMode::Local && !self.sftp.left.loaded_once {
                    self.sftp_load_local_dir(
                        SftpPaneSide::Left,
                        &self.sftp.left.current_path.clone(),
                        false,
                    );
                }
                return self
                    .handle_sftp_message(Message::SftpConnectHost(SftpPaneSide::Right, host_id));
            }
            Message::ToggleHostFavorite(host_id) => {
                self.toggle_host_favorite(&host_id);
            }
            Message::DuplicateHost(host_id) => {
                self.duplicate_host(&host_id);
            }
            Message::SelectTagFilter(tag) => {
                self.tag_filter = tag.clone();
                self.tag_filters.clear();
                if let Some(t) = tag {
                    self.tag_filters.insert(t);
                }
                self.tag_popover_open = false;
            }
            Message::ToggleTagFilter(tag) => {
                if !self.tag_filters.remove(&tag) {
                    self.tag_filters.insert(tag);
                }
                self.tag_filter = if self.tag_filters.len() == 1 {
                    self.tag_filters.iter().next().cloned()
                } else {
                    None
                };
            }
            Message::ClearTagFilters => {
                self.tag_filters.clear();
                self.tag_filter = None;
                self.tag_search.clear();
            }
            Message::TagSearchChanged(q) => {
                self.tag_search = q;
            }
            Message::ToggleTagPopover => {
                self.new_host_menu_open = false;
                self.tag_popover_open = !self.tag_popover_open;
            }
            Message::ToggleNewHostMenu => {
                self.tag_popover_open = false;
                self.new_host_menu_open = !self.new_host_menu_open;
            }
            Message::CloseNewHostMenu => {
                self.new_host_menu_open = false;
            }
            Message::ToggleDrawerMoreMenu => {
                self.drawer_more_menu_open = !self.drawer_more_menu_open;
            }
            Message::CloseDrawerMoreMenu => {
                self.drawer_more_menu_open = false;
            }
            Message::PromptRemoveHost(id) => {
                self.drawer_more_menu_open = false;
                self.remove_confirm_modal = Some(RemoveConfirmModal::Host(id));
            }
            Message::PromptRemoveGroup(id) => {
                self.drawer_more_menu_open = false;
                self.remove_confirm_modal = Some(RemoveConfirmModal::Group(id));
            }
            Message::PromptRemoveKey(id) => {
                self.drawer_more_menu_open = false;
                self.remove_confirm_modal = Some(RemoveConfirmModal::Key(id));
            }
            Message::PromptRemoveIdentity(id) => {
                self.drawer_more_menu_open = false;
                self.remove_confirm_modal = Some(RemoveConfirmModal::Identity(id));
            }
            Message::PromptRemoveSnippet(id) => {
                self.drawer_more_menu_open = false;
                self.remove_confirm_modal = Some(RemoveConfirmModal::Snippet(id));
            }
            Message::PromptRemovePortForward(id) => {
                self.drawer_more_menu_open = false;
                self.remove_confirm_modal = Some(RemoveConfirmModal::PortForward(id));
            }
            Message::PromptRemoveRemoteDesktop(id) => {
                self.drawer_more_menu_open = false;
                self.remove_confirm_modal = Some(RemoveConfirmModal::RemoteDesktop(id));
            }
            Message::CancelRemoveConfirmModal => {
                self.remove_confirm_modal = None;
            }
            Message::ConfirmRemoveModalDelete => {
                if let Some(modal) = self.remove_confirm_modal.take() {
                    match modal {
                        RemoveConfirmModal::Host(id) => {
                            self.handle_host_message(Message::DeleteHost(id))
                        }
                        RemoveConfirmModal::Group(id) => {
                            self.handle_group_message(Message::DeleteGroup(id))
                        }
                        RemoveConfirmModal::Key(id) => {
                            return self.handle_key_message(Message::DeleteKey(id));
                        }
                        RemoveConfirmModal::Identity(id) => {
                            self.handle_identity_message(Message::DeleteIdentity(id));
                        }
                        RemoveConfirmModal::Snippet(id) => {
                            return self.handle_snippet_message(Message::DeleteSnippet(id));
                        }
                        RemoveConfirmModal::PortForward(id) => {
                            self.handle_port_forward_message(Message::DeletePortForward(id));
                        }
                        RemoveConfirmModal::RemoteDesktop(id) => {
                            self.handle_remote_desktop_message(Message::DeleteRemoteDesktop(id));
                        }
                    }
                }
            }
            Message::OpenImportModal => {
                self.new_host_menu_open = false;
                self.import_modal = Some(ImportModalState {
                    detected_apps: detect_local_apps(None, None),
                    ..ImportModalState::default()
                });
            }
            Message::CloseImportModal => {
                self.import_modal = None;
            }
            Message::ImportSelectFormat(fmt) => {
                if let Some(m) = self.import_modal.as_mut() {
                    m.format = Some(fmt);
                    m.file_path = fmt.default_path();
                    m.password.clear();
                    m.preview_hosts.clear();
                    m.preview_keys.clear();
                    m.needs_vault_passphrase = false;
                    m.vault_passphrase.clear();
                    m.vault_error = None;
                    m.auto_import_source = None;
                    m.source_label = fmt.label().to_string();
                    m.error = None;
                    m.step = ImportStep::UploadFile;
                }
            }
            Message::ImportAutoDetect(target) => self.handle_import_auto_detect(target),
            Message::ImportBackStep => {
                if let Some(m) = self.import_modal.as_mut() {
                    m.error = None;
                    m.vault_error = None;
                    m.step = match m.step {
                        ImportStep::SelectFormat | ImportStep::UploadFile => {
                            ImportStep::SelectFormat
                        }
                        ImportStep::Preview => {
                            if m.auto_import_source.is_some() && !m.needs_vault_passphrase {
                                ImportStep::SelectFormat
                            } else {
                                ImportStep::UploadFile
                            }
                        }
                    };
                }
            }
            Message::ImportFilePathChanged(p) => {
                if let Some(m) = self.import_modal.as_mut() {
                    m.file_path = p;
                    m.auto_import_source = None;
                    m.needs_vault_passphrase = false;
                    m.vault_error = None;
                    m.preview_hosts.clear();
                    m.preview_keys.clear();
                    m.error = None;
                }
            }
            Message::ImportPasswordChanged(p) => {
                if let Some(m) = self.import_modal.as_mut() {
                    m.password = p;
                    m.error = None;
                }
            }
            Message::ImportVaultPassphraseChanged(p) => {
                if let Some(m) = self.import_modal.as_mut() {
                    m.vault_passphrase = p;
                    m.vault_error = None;
                }
            }
            Message::ImportUnlockTabbyVault => self.handle_import_unlock_tabby_vault(),
            Message::ImportBrowseFile => {
                return spawn_native_picker(
                    "Select Import File",
                    None,
                    NativePickerMode::OpenFile { filter: None },
                    Message::ImportBrowseFilePicked,
                );
            }
            Message::ImportBrowseFilePicked(outcome) => {
                self.apply_native_picker_outcome(outcome, |app, path| {
                    if let Some(m) = app.import_modal.as_mut() {
                        m.file_path = path;
                        m.error = None;
                    }
                });
            }
            Message::ImportParseFilePreview => self.handle_import_parse_preview(),
            Message::ImportFilterChanged(q) => {
                if let Some(m) = self.import_modal.as_mut() {
                    m.filter = q;
                }
            }
            Message::ImportTogglePreviewItem(idx) => {
                if let Some(m) = self.import_modal.as_mut() {
                    if let Some(item) = m.preview_hosts.iter_mut().find(|h| h.id == idx) {
                        item.selected = !item.selected;
                    }
                }
            }
            Message::ImportSelectAllPreview(selected) => {
                if let Some(m) = self.import_modal.as_mut() {
                    let q = m.filter.trim().to_ascii_lowercase();
                    for item in &mut m.preview_hosts {
                        if q.is_empty()
                            || item.label.to_ascii_lowercase().contains(&q)
                            || item.address.to_ascii_lowercase().contains(&q)
                        {
                            item.selected = selected;
                        }
                    }
                }
            }
            Message::ImportTogglePreviewKey(idx) => {
                if let Some(m) = self.import_modal.as_mut() {
                    if let Some(k) = m.preview_keys.iter_mut().find(|k| k.id == idx) {
                        k.selected = !k.selected;
                    }
                }
            }
            Message::ImportSelectAllPreviewKeys(selected) => {
                if let Some(m) = self.import_modal.as_mut() {
                    let q = m.filter.trim().to_ascii_lowercase();
                    for k in &mut m.preview_keys {
                        if q.is_empty()
                            || k.label.to_ascii_lowercase().contains(&q)
                            || k.key_type.to_ascii_lowercase().contains(&q)
                        {
                            k.selected = selected;
                        }
                    }
                }
            }
            Message::ImportToggleHostsSection => {
                if let Some(m) = self.import_modal.as_mut() {
                    m.hosts_expanded = !m.hosts_expanded;
                }
            }
            Message::ImportToggleKeysSection => {
                if let Some(m) = self.import_modal.as_mut() {
                    m.keys_expanded = !m.keys_expanded;
                }
            }
            Message::ImportCommitSelected => self.handle_import_commit_selected(),
            Message::ToggleKeychainSearch => {
                self.keychain_search_open = !self.keychain_search_open;
            }
            Message::ToggleKeychainNewMenu => {
                self.keychain_new_menu_open = !self.keychain_new_menu_open;
            }
            Message::CloseKeychainNewMenu => {
                self.keychain_new_menu_open = false;
            }
            Message::ToggleHostsView => {
                self.apply_settings_update(|s| {
                    s.hosts_view = match s.hosts_view {
                        HostsViewPref::Grid => HostsViewPref::List,
                        HostsViewPref::List => HostsViewPref::Grid,
                    };
                });
            }
            Message::ToggleHostsSort => {
                self.apply_settings_update(|s| {
                    s.hosts_sort = match s.hosts_sort {
                        HostsSortPref::Az => HostsSortPref::Recent,
                        HostsSortPref::Recent => HostsSortPref::Az,
                    };
                });
            }
            Message::CloseDrawer => {
                self.drawer = None;
                self.drawer_confirm_delete = false;
                self.drawer_more_menu_open = false;
            }
            Message::ArmDrawerDelete => self.drawer_confirm_delete = true,
            Message::CancelDrawerDelete => self.drawer_confirm_delete = false,

            Message::ActivateTabInWindow(win_opt, tab_id) => {
                if self.suppress_next_tab_activate {
                    self.suppress_next_tab_activate = false;
                    return Task::none();
                }
                if let Some(win_id) = win_opt {
                    if let Some(dw) = self
                        .detached_windows
                        .iter_mut()
                        .find(|w| w.window_id == win_id)
                    {
                        dw.active_session_id = tab_id;
                    }
                    self.terminal_keyboard_focused = true;
                    return unfocus_all_inputs();
                }
                return self.update(Message::ActivateTab(ActiveTab::Session(tab_id)));
            }
            Message::OpenNewLocalTab => self.open_local_tab(),
            Message::OpenNewLocalTabInWindow(win_opt) => {
                self.open_local_tab_in_window(win_opt);
            }
            Message::OpenHostTerminal(host_id) => self.open_host_tab(&host_id),
            Message::CloseSessionTab(tab_id) => return self.close_session_tab(tab_id),
            Message::StartRenameSessionTab(tab_id) => {
                if let Some(tab) = self.sessions.iter().find(|t| t.id == tab_id) {
                    let seed = tab
                        .custom_title
                        .clone()
                        .unwrap_or_else(|| tab.title.clone());
                    self.renaming_tab = Some((tab_id, seed));
                }
            }
            Message::RenameSessionTabChanged(val) => {
                if let Some((_, draft)) = &mut self.renaming_tab {
                    *draft = val.chars().take(60).collect();
                }
            }
            Message::CommitRenameSessionTab => {
                if let Some((tab_id, draft)) = self.renaming_tab.take() {
                    self.rename_session_tab(tab_id, &draft);
                }
            }
            Message::CancelRenameSessionTab => {
                self.renaming_tab = None;
            }
            Message::DuplicateSessionTab(tab_id) => {
                self.duplicate_session_tab(tab_id);
            }
            Message::ReconnectSessionTab(tab_id) => {
                self.reconnect_session_tab(tab_id);
            }
            Message::CloseOtherTabs(keep, owner_win) => {
                return self.close_other_tabs(keep, owner_win);
            }
            Message::CloseTabsToRight(anchor, owner_win) => {
                return self.close_tabs_to_right(anchor, owner_win);
            }
            Message::DetachPaneToNewTab(tab_id, pane) => {
                self.detach_pane_to_new_tab(tab_id, pane);
            }
            Message::TabDragStart { tab_id, window_id } => {
                let target_win = window_id.or(self.main_window_id);
                let press_pos = last_cursor_pos_for(target_win).unwrap_or(self.cursor_pos);
                self.suppress_next_tab_activate = false;
                self.tab_drag = Some(TabDragState {
                    source_tab_id: tab_id,
                    source_window: window_id,
                    press_pos,
                    current_pos: press_pos,
                    current_window: window_id,
                    active: false,
                    hovered_tab: None,
                    hover_started_at: None,
                    hovered_pane: None,
                    cursor_outside_window: false,
                });
            }
            Message::TabDragHoverTab(tab_id, kind) => {
                if let Some(drag) = &mut self.tab_drag {
                    if drag.active && drag.source_tab_id != tab_id {
                        let prev_id = drag.hovered_tab.map(|(id, _)| id);
                        drag.hovered_tab = Some((tab_id, kind));
                        drag.hovered_pane = None;
                        if prev_id != Some(tab_id) {
                            drag.hover_started_at = Some((tab_id, Instant::now()));
                        }
                    }
                }
            }
            Message::TabDragLeaveTab(tab_id) => {
                if let Some(drag) = &mut self.tab_drag {
                    if drag.hovered_tab.is_some_and(|(id, _)| id == tab_id) {
                        drag.hovered_tab = None;
                        drag.hover_started_at = None;
                    }
                }
            }
            Message::TabDragSpringLoadTick => {
                let spring_target = self.tab_drag.as_mut().and_then(|drag| {
                    if !drag.active {
                        return None;
                    }
                    let (target_id, started) = drag.hover_started_at?;
                    if started.elapsed() >= Duration::from_millis(150) {
                        drag.hover_started_at = None;
                        Some(target_id)
                    } else {
                        None
                    }
                });
                if let Some(target_id) = spring_target {
                    let owner = self
                        .sessions
                        .iter()
                        .find(|t| t.id == target_id)
                        .map(|t| t.owner_window);
                    match owner {
                        Some(Some(win_id)) => {
                            if let Some(dw) = self
                                .detached_windows
                                .iter_mut()
                                .find(|w| w.window_id == win_id)
                            {
                                dw.active_session_id = target_id;
                            }
                            self.sync_ai_chat_context();
                        }
                        Some(None) => {
                            self.active_tab = ActiveTab::Session(target_id);
                            self.sync_ai_chat_context();
                        }
                        None => {}
                    }
                }
            }
            Message::TabDragHoverPane { tab_id, pane, zone } => {
                if let Some(drag) = &mut self.tab_drag {
                    if drag.source_tab_id != tab_id {
                        drag.hovered_pane = Some((tab_id, pane, zone));
                        drag.hovered_tab = None;
                        drag.hover_started_at = None;
                    }
                }
            }
            Message::TabDragLeavePane(tab_id, pane) => {
                if let Some(drag) = &mut self.tab_drag {
                    if matches!(drag.hovered_pane, Some((t, p, _)) if t == tab_id && p == pane) {
                        drag.hovered_pane = None;
                    }
                }
            }
            Message::TabDragWindowLeft(win_id) => {
                if let Some(drag) = &mut self.tab_drag {
                    let is_main =
                        self.main_window_id.is_none() || self.main_window_id == Some(win_id);
                    let owner = if is_main { None } else { Some(win_id) };
                    if drag.active && drag.current_window == owner {
                        drag.cursor_outside_window = true;
                        drag.hovered_tab = None;
                        drag.hover_started_at = None;
                        drag.hovered_pane = None;
                    }
                }
            }
            Message::TabDragWindowEntered(win_id) => {
                if let Some(drag) = &mut self.tab_drag {
                    let is_main =
                        self.main_window_id.is_none() || self.main_window_id == Some(win_id);
                    drag.current_window = if is_main { None } else { Some(win_id) };
                    drag.cursor_outside_window = false;
                }
            }
            Message::ReorderSessionTab {
                source_id,
                target_id,
            } => {
                self.reorder_session_tab(source_id, target_id);
            }
            Message::MergeSessionTabIntoSplit {
                source_tab_id,
                target_tab_id,
                target_pane,
                zone,
            } => {
                return self.merge_session_tab_into_split(
                    source_tab_id,
                    target_tab_id,
                    target_pane,
                    zone,
                );
            }
            Message::DetachSessionTabToNewWindow(tab_id) => {
                return self.detach_session_tab_to_new_window(tab_id);
            }
            Message::MoveSessionTabToWindow {
                tab_id,
                target_window,
            } => {
                return self.move_session_tab_to_window(tab_id, target_window);
            }
            Message::QuickConnectSubmit => self.handle_quick_connect(),

            Message::OpenNewHostDrawer
            | Message::OpenEditHostDrawer(_)
            | Message::HostDraftLabel(_)
            | Message::HostDraftAddress(_)
            | Message::HostDraftPort(_)
            | Message::HostDraftGroup(_)
            | Message::HostDraftUsername(_)
            | Message::HostDraftPassword(_)
            | Message::HostDraftToggleShowPassword
            | Message::HostDraftClearPassword(_)
            | Message::HostDraftIdentity(_)
            | Message::HostDraftKey(_)
            | Message::HostDraftJumpHost(_)
            | Message::HostDraftTheme(_)
            | Message::HostDraftToggleThemePicker
            | Message::HostDraftStartupSnippet(_)
            | Message::HostDraftBackspace(_)
            | Message::HostDraftAgentForwarding(_)
            | Message::HostDraftMoshEnabled(_)
            | Message::HostDraftTelnetEnabled(_)
            | Message::HostDraftTelnetPort(_)
            | Message::HostDraftTelnetUsername(_)
            | Message::HostDraftTelnetPassword(_)
            | Message::HostDraftToggleShowTelnetPassword
            | Message::HostDraftClearTelnetPassword(_)
            | Message::HostDraftProxyType(_)
            | Message::HostDraftToggleProxyRow
            | Message::HostDraftProxyHost(_)
            | Message::HostDraftProxyPort(_)
            | Message::HostDraftProxyUsername(_)
            | Message::HostDraftProxyPassword(_)
            | Message::HostDraftToggleShowProxyPassword
            | Message::HostDraftClearProxyPassword(_)
            | Message::HostDraftTags(_)
            | Message::HostDraftTagInputChanged(_)
            | Message::HostDraftAddTagChip
            | Message::HostDraftRemoveTagChip(_)
            | Message::HostDraftOsHint(_)
            | Message::HostDraftFavorite(_)
            | Message::HostDraftEnvVarsChanged(_)
            | Message::HostDraftToggleEnvRow
            | Message::HostDraftToggleUtf8(_)
            | Message::HostDraftToggleAuthSection
            | Message::SaveHostDraft
            | Message::SaveAndConnectHostDraft
            | Message::DeleteHost(_) => self.handle_host_message(message),

            Message::GroupDraftToggleThemePicker => self.handle_group_message(message),

            Message::OpenSerialDrawer
            | Message::RefreshSerialPorts
            | Message::SerialDraftPortSelected(_)
            | Message::SerialDraftPath(_)
            | Message::SerialDraftBaudRate(_)
            | Message::SerialDraftDataBits(_)
            | Message::SerialDraftStopBits(_)
            | Message::SerialDraftParity(_)
            | Message::SerialDraftFlowControl(_)
            | Message::ConnectSerialDraft => self.handle_serial_message(message),

            Message::OpenNewGroupDrawer
            | Message::OpenEditGroupDrawer(_)
            | Message::GroupDraftName(_)
            | Message::GroupDraftParent(_)
            | Message::GroupDraftDefaultUsername(_)
            | Message::GroupDraftDefaultPort(_)
            | Message::GroupDraftDefaultIdentity(_)
            | Message::GroupDraftTheme(_)
            | Message::SaveGroupDraft
            | Message::DeleteGroup(_) => self.handle_group_message(message),

            Message::OpenNewIdentityDrawer
            | Message::OpenEditIdentityDrawer(_)
            | Message::IdentityDraftLabel(_)
            | Message::IdentityDraftUsername(_)
            | Message::IdentityDraftPassword(_)
            | Message::IdentityDraftToggleShowPassword
            | Message::IdentityDraftClearPassword(_)
            | Message::IdentityDraftKey(_)
            | Message::IdentityDraftToggleKeySelector
            | Message::SaveIdentityDraft
            | Message::DeleteIdentity(_) => self.handle_identity_message(message),

            Message::OpenNewKeyDrawer(_)
            | Message::OpenNewCertificateDrawer
            | Message::OpenEditKeyDrawer(_)
            | Message::KeyDraftModeChanged(_)
            | Message::KeyDraftLabel(_)
            | Message::KeyDraftType(_)
            | Message::KeyDraftComment(_)
            | Message::KeyDraftPassphrase(_)
            | Message::KeyDraftToggleShowPassphrase
            | Message::KeyDraftClearPassphrase(_)
            | Message::KeyDraftPem(_)
            | Message::KeyPemEditorAction(_)
            | Message::KeyDraftPublicKey(_)
            | Message::KeyDraftCertificate(_)
            | Message::BrowseKeyFile
            | Message::BrowseKeyFilePicked(_)
            | Message::SaveKeyDraft
            | Message::CopyPublicKey(_)
            | Message::DeleteKey(_) => return self.handle_key_message(message),

            Message::ImportSshKnownHosts => self.handle_import_ssh_known_hosts(),
            Message::DeleteKnownHost(id) => match self.store.delete_known_host(&id) {
                Ok(()) => {
                    self.refresh_vault();
                    self.set_toast(ToastTone::Success, "Known host removed");
                }
                Err(err) => self.set_toast(ToastTone::Danger, err.to_string()),
            },

            Message::SnippetSearchChanged(_)
            | Message::SnippetTagFilterChanged(_)
            | Message::OpenNewSnippetDrawer
            | Message::OpenEditSnippetDrawer(_)
            | Message::SnippetDraftLabel(_)
            | Message::SnippetDraftText(_)
            | Message::SnippetEditorAction(_)
            | Message::SnippetDraftTags(_)
            | Message::SaveSnippetDraft
            | Message::DeleteSnippet(_)
            | Message::CopySnippet(_)
            | Message::RunSnippet(_)
            | Message::RunSnippetInActivePane(_)
            | Message::SnippetVarChanged(_, _)
            | Message::SubmitSnippetRun
            | Message::CancelSnippetRun => return self.handle_snippet_message(message),

            Message::PortForwardSearchChanged(_)
            | Message::CyclePfSort
            | Message::SetPfSort(_)
            | Message::TogglePfNewMenu
            | Message::TogglePfSortMenu
            | Message::ClosePfMenus
            | Message::OpenNewPortForwardDrawer(_)
            | Message::OpenEditPortForwardDrawer(_)
            | Message::DuplicatePortForward(_)
            | Message::PortForwardDraftLabel(_)
            | Message::PortForwardDraftType(_)
            | Message::PortForwardDraftHost(_)
            | Message::PortForwardDraftHostSearch(_)
            | Message::PortForwardDraftBindAddress(_)
            | Message::PortForwardDraftBindPort(_)
            | Message::PortForwardDraftTargetHost(_)
            | Message::PortForwardDraftTargetPort(_)
            | Message::PortForwardDraftAutoStart(_)
            | Message::PortForwardDraftWizardStep(_)
            | Message::PortForwardDraftToggleWizard(_)
            | Message::SavePortForwardDraft
            | Message::DeletePortForward(_)
            | Message::TogglePortForward(_) => self.handle_port_forward_message(message),

            Message::SetThemePreference(_)
            | Message::SetTerminalTheme(_)
            | Message::SetActiveTerminalTheme(_, _)
            | Message::SetCursorStyle(_)
            | Message::SetCursorBlink(_)
            | Message::SetTerminalLineHeight(_)
            | Message::SetTerminalFontPreset(_)
            | Message::SettingsFontFamilyInput(_)
            | Message::SettingsKeyImportDirInput(_)
            | Message::BrowseKeyImportDir
            | Message::KeyImportDirPicked(_)
            | Message::SetConfirmBeforeQuit(_)
            | Message::SettingsAutopilotMinutes(_)
            | Message::CopySystemInfo
            | Message::SetCopyOnSelect(_)
            | Message::SetBell(_)
            | Message::AdjustFontSize(_)
            | Message::SettingsScrollbackInput(_)
            | Message::SettingsKeepaliveInput(_)
            | Message::SettingsTimeoutInput(_)
            | Message::SetLogSessions(_)
            | Message::SettingsLogRetentionInput(_)
            | Message::SettingsMaxLogSizeInput(_)
            | Message::SetTerminalAutocomplete(_)
            | Message::SetSaveCommandHistory(_)
            | Message::ClearCommandHistory
            | Message::CommitTerminalSettings
            | Message::DataExportIncludeSecrets(_)
            | Message::DataExportPassword(_)
            | Message::DataExportConfirm(_)
            | Message::DataExportPath(_)
            | Message::BrowseDataExportPath
            | Message::DataExportPathPicked(_)
            | Message::RunExportLintasJson
            | Message::DataImportPath(_)
            | Message::BrowseDataImportPath
            | Message::DataImportPathPicked(_)
            | Message::DataImportPassword(_)
            | Message::RunImportLintasJson
            | Message::RunImportSshDir => return self.handle_settings_message(message),

            Message::NotesSearchChanged(_)
            | Message::NotesTagFilterChanged(_)
            | Message::NotesNew
            | Message::NotesSelect(_)
            | Message::NotesTitleChanged(_)
            | Message::NotesHostChanged(_)
            | Message::NotesTagsChanged(_)
            | Message::NotesViewModeChanged(_)
            | Message::NotesEditorAction(_)
            | Message::NotesEditorDragAutoScroll { .. }
            | Message::NotesSave
            | Message::NotesArmDelete
            | Message::NotesCancelDelete
            | Message::NotesDelete(_)
            | Message::NotesCopyContent
            | Message::NotesCopyById(_)
            | Message::NotesEditorCopy
            | Message::NotesEditorCut
            | Message::NotesEditorPaste
            | Message::NotesEditorSelectAll
            | Message::NotesClipboardRead(_)
            | Message::NotesLinkClicked(_) => return self.handle_notes_message(message),

            Message::LogsSearchChanged(_)
            | Message::LogsProtocolFilterChanged(_)
            | Message::LogsToggleSortOrder
            | Message::LogsToggleSavedOnly
            | Message::LogsArmClear
            | Message::LogsCancelClear
            | Message::LogsSelect(_)
            | Message::OpenLogTab(_)
            | Message::CloseLogTab(_)
            | Message::LogsRefresh
            | Message::LogsViewModeChanged(_)
            | Message::LogsContentFilterChanged(_)
            | Message::LogsToggleSaved(_)
            | Message::LogsDelete(_)
            | Message::LogsClearUnsaved
            | Message::LogsPruneOld
            | Message::LogsCopyContent
            | Message::LogsExportPathChanged(_)
            | Message::LogsExportSelected => return self.handle_logs_message(message),

            Message::RemoteDesktopSearchChanged(_)
            | Message::OpenNewRemoteDesktopDrawer
            | Message::OpenEditRemoteDesktopDrawer(_)
            | Message::DuplicateRemoteDesktop(_)
            | Message::RemoteDraft(_)
            | Message::SaveRemoteDesktopDraft
            | Message::SaveAndConnectRemoteDesktopDraft
            | Message::DeleteRemoteDesktop(_) => self.handle_remote_desktop_message(message),

            Message::OpenRemoteDesktop(_)
            | Message::CloseRemoteTab(_)
            | Message::ReconnectRemote(_)
            | Message::RemoteInput(_, _)
            | Message::RemoteClipboardSync(_, _)
            | Message::RemoteFitToWindow(_, _)
            | Message::RemoteViewport(_, _, _)
            | Message::RemoteClipboardLocal(_, _)
            | Message::RemoteTick => return self.handle_remote_message(message),

            Message::SplitActiveSession(_)
            | Message::CloseActivePane
            | Message::PaneSplitTarget(_, _, _)
            | Message::PaneCloseTarget(_, _)
            | Message::SelectTerminalDrawerTab(_)
            | Message::InsertCommandInActivePane(_)
            | Message::ReconnectPane(_, _)
            | Message::PaneClicked(_, _)
            | Message::PaneDragged(_, _)
            | Message::PaneResized(_, _)
            | Message::Terminal(_, _)
            | Message::ClipboardRead(_, _, _)
            | Message::TogglePaneFind(_, _)
            | Message::ClosePaneFind(_, _)
            | Message::PaneFindQueryChanged(_, _, _)
            | Message::PaneFindToggleCase(_, _)
            | Message::PaneFindToggleWholeWord(_, _)
            | Message::PaneFindToggleRegex(_, _)
            | Message::PaneFindNext(_, _)
            | Message::PaneFindPrev(_, _)
            | Message::CursorBlinkTick
            | Message::OpenSplitTargetMenu(_, _, _)
            | Message::CloseSplitTargetMenu
            | Message::SplitTargetSearchChanged(_)
            | Message::SplitWithLocal
            | Message::SplitWithDuplicate
            | Message::SplitWithHost(_)
            | Message::DrawerSnippetSearchChanged(_)
            | Message::DuplicateFocusedSession
            | Message::SaveQuickConnectHost
            | Message::ClearTerminalPane(_, _)
            | Message::EditFailedHost(_) => return self.handle_terminal_message(message),
            Message::OpenSettings => {
                self.active_tab = ActiveTab::Settings;
            }
            Message::OpenAiSettings => {
                self.ai_mode_menu_open = false;
                self.active_settings_section = SettingsSection::Ai;
                self.active_tab = ActiveTab::Settings;
            }
            Message::OpenVaultSnippets => {
                self.active_tab = ActiveTab::Vaults;
                self.active_section = VaultSection::Snippets;
            }

            Message::Bridge(event) => return self.handle_bridge_event(event),

            Message::PromptInputChanged(idx, value) => {
                if let Some(modal) = &mut self.active_prompt {
                    if let Some(slot) = modal.inputs.get_mut(idx) {
                        *slot = value;
                    }
                }
            }
            Message::PromptSaveToggled(save) => {
                if let Some(modal) = &mut self.active_prompt {
                    modal.save_to_keychain = save;
                }
            }
            Message::SubmitPrompt => self.submit_active_prompt(),
            Message::CancelPrompt => self.cancel_active_prompt(),

            Message::SftpSelectLocal(_)
            | Message::SftpConnectHost(_, _)
            | Message::SftpDisconnect(_)
            | Message::SftpPathInputChanged(_, _)
            | Message::SftpNavigateSubmit(_)
            | Message::SftpNavigateTo(_, _)
            | Message::SftpNavigateUp(_)
            | Message::SftpRefresh(_)
            | Message::SftpToggleHidden(_)
            | Message::SftpToggleHiddenAll
            | Message::SftpToggleCompare
            | Message::SftpToggleSort(_, _)
            | Message::SftpFilterChanged(_, _)
            | Message::SftpSelectEntry(_, _)
            | Message::SftpRowClick(_, _)
            | Message::SftpActivateEntry(_, _)
            | Message::SftpNavigateBack(_)
            | Message::SftpNavigateForward(_)
            | Message::SftpToggleActionsMenu(_)
            | Message::SftpToggleBookmarksMenu(_)
            | Message::SftpToggleBookmarkCurrent(_)
            | Message::SftpCloseMenus
            | Message::SftpToggleHostPicker(_, _)
            | Message::SftpHostPickerSearch(_, _)
            | Message::SftpHostPickerSelectGroup(_, _)
            | Message::SftpSelectAll(_)
            | Message::SftpCancelConnect(_)
            | Message::SftpStartTransfer(_)
            | Message::SftpCancelTransfer(_)
            | Message::SftpClearFinishedTransfers
            | Message::SftpOpenNewFolder(_)
            | Message::SftpOpenRename(_, _)
            | Message::SftpOpenChmod(_, _)
            | Message::SftpOpenDelete(_, _)
            | Message::SftpOpenEditFile(_, _)
            | Message::SftpModalInputChanged(_)
            | Message::SftpToggleChmodBit(_)
            | Message::SftpEditorAction(_, _)
            | Message::SftpEditorCommand(_, _)
            | Message::SftpEditorOpenMenu(_, _)
            | Message::SftpEditorCloseMenu(_)
            | Message::SftpEditorPressTab(_)
            | Message::SftpEditorAutoIndentEnter(_)
            | Message::SftpEditorScrollToLine(_, _)
            | Message::SftpEditorToggleFind(_)
            | Message::SftpEditorFindQuery(_, _)
            | Message::SftpEditorFindStep(_, _)
            | Message::SftpEditorZoom(_, _)
            | Message::SftpEditorCancelClose(_)
            | Message::SftpEditorSaveAndClose(_)
            | Message::SftpEditorClose(_)
            | Message::SftpSubmitModal
            | Message::SftpCancelModal => return self.handle_sftp_message(message),

            Message::GlobalKeyPressed(key, modifiers) => {
                let win_id = self.main_window_id.unwrap_or_else(window::Id::unique);
                return self.handle_global_key(win_id, key, modifiers);
            }
            Message::ToggleBroadcast => self.toggle_broadcast(),
            Message::SetBroadcastEnabled(enabled) => self.set_broadcast_enabled(enabled),
            Message::SetBroadcastScope(scope) => {
                self.broadcast.scope = scope;
                if self.broadcast.enabled {
                    let count = self.active_broadcast_count();
                    self.set_toast(
                        ToastTone::Success,
                        format!("Broadcast scope changed ({count} target pane(s))"),
                    );
                }
            }
            Message::OpenCommandPalette => {
                self.command_palette.open = true;
                self.command_palette.query.clear();
                self.command_palette.selected_index = 0;
                return operation::focus(WidgetId::new(COMMAND_PALETTE_INPUT_ID));
            }
            Message::CloseCommandPalette => {
                self.command_palette.open = false;
            }
            Message::CommandPaletteQueryChanged(q) => {
                self.command_palette.query = q;
                self.command_palette.selected_index = 0;
            }
            Message::CommandPaletteConfirm => {
                if let Some(action) = self
                    .filtered_palette_entries()
                    .get(self.command_palette.selected_index)
                    .map(|e| e.action.clone())
                {
                    return self.run_palette_action(action);
                }
            }
            Message::CommandPaletteRun(action) => {
                return self.run_palette_action(action);
            }
            Message::TerminalAutocompletePick(tab_id, pane, idx) => {
                self.accept_pane_autocomplete(tab_id, pane, Some(idx));
            }
            Message::AiPanelResizeStart => {
                self.ai_panel_resizing = true;
            }
            Message::AiToggleModeMenu => {
                self.ai_mode_menu_open = !self.ai_mode_menu_open;
            }
            Message::AiSidebarSelectMode(mode) => {
                self.ai_mode_menu_open = false;
                self.ai_draft.agent_mode = mode;
                self.apply_settings_update(|s| s.ai_agent_mode = mode);
            }
            Message::AiComposerAction(action) => {
                self.terminal_keyboard_focused = false;
                self.unfocus_active_browser();
                let is_edit = action.is_edit();
                self.ai_composer_content.perform(action);
                if is_edit {
                    self.ai_panel.input = self.ai_composer_content.text();
                }
            }
            Message::FocusAiPanel | Message::UnfocusTerminal => {
                self.terminal_keyboard_focused = false;
                self.unfocus_active_browser();
            }
            Message::FocusAiComposer => {
                self.terminal_keyboard_focused = false;
                self.unfocus_active_browser();
                return operation::focus(WidgetId::new(
                    crate::views::ai_panel::AI_COMPOSER_WIDGET_ID,
                ));
            }
            Message::AiProviderChanged(_)
            | Message::AiBaseUrlChanged(_)
            | Message::AiModelChanged(_)
            | Message::AiTemperatureChanged(_)
            | Message::AiSystemPromptChanged(_)
            | Message::AiAgentModeChanged(_)
            | Message::AiApiKeyInputChanged(_)
            | Message::SaveAiSettings
            | Message::ClearAiApiKey
            | Message::TestAiConnection
            | Message::AiConnectionTested(_)
            | Message::ToggleAiPanel
            | Message::AiPromptInputChanged(_)
            | Message::AiToggleIncludeContext(_)
            | Message::AiSendPrompt
            | Message::AiQuickPrompt(_)
            | Message::AiFixLastError
            | Message::AiStopAgent
            | Message::AiChatCompleted(_)
            | Message::AiAgentV2TurnCompleted(_)
            | Message::AiApprovalEditCommand(_)
            | Message::AiApprovePending
            | Message::AiRejectPending
            | Message::AiToggleStepExpand(_, _)
            | Message::AiToggleLiveStepExpand(_)
            | Message::AiClearChat
            | Message::AiRunProposedCommand(_, _)
            | Message::AiInsertProposedCommand(_, _)
            | Message::AiCopyProposedCommand(_, _)
            | Message::OpenAutopilotDialog
            | Message::CloseAutopilotDialog
            | Message::AutopilotDurationChanged(_)
            | Message::AutopilotConfirmInputChanged(_)
            | Message::ConfirmEnableAutopilot
            | Message::DisableAutopilot(_)
            | Message::AutopilotTick => return self.handle_ai_message(message),
            Message::OpenShareModal
            | Message::OpenShareSyncSettings
            | Message::CloseShareModal
            | Message::ShareDraftMode(_)
            | Message::ShareDraftTtl(_)
            | Message::ShareDraftPasscode(_)
            | Message::StartTerminalShare
            | Message::TerminalShareStarted(_, _, _, _)
            | Message::ToggleActiveShareMode(_)
            | Message::ActiveShareModeToggled(_, _)
            | Message::CopyShareLink(_)
            | Message::StopTerminalShare(_) => return self.handle_share_message(message),
            Message::AiTimelineScrolled(rel_y) => {
                self.ai_panel.auto_scroll = rel_y >= 0.95;
            }
            Message::BrowserProfileSearchChanged(_)
            | Message::HoverBrowserProfile(_)
            | Message::LeaveBrowserProfile(_)
            | Message::OpenNewBrowserProfileDrawer
            | Message::OpenEditBrowserProfileDrawer(_)
            | Message::OpenSaveBrowserTabAsProfileDrawer(_)
            | Message::BrowserProfileLabelChanged(_)
            | Message::BrowserProfileUrlChanged(_)
            | Message::BrowserProfileTagsChanged(_)
            | Message::BrowserProfileIgnoreTlsChanged(_)
            | Message::SaveBrowserProfile { .. }
            | Message::DeleteBrowserProfile(_)
            | Message::ClearBrowserProfileData(_)
            | Message::OpenBrowserProfile(_)
            | Message::BrowserOpenIncognito
            | Message::BrowserCloseTab(_)
            | Message::BrowserUrlChanged(_)
            | Message::BrowserNavigateSubmit
            | Message::BrowserOpenUrl(_)
            | Message::BrowserOpenUrlInNewTab(_)
            | Message::BrowserBack
            | Message::BrowserForward
            | Message::BrowserReload
            | Message::BrowserToggleIgnoreTls
            | Message::BrowserToggleIncludeAi
            | Message::BrowserToggleInspector
            | Message::BrowserInspectorTabChanged(_)
            | Message::BrowserClearInspector
            | Message::BrowserAskAi(_)
            | Message::BrowserDebugErrorsWithAi
            | Message::BrowserFallbackLoaded(_, _)
            | Message::BrowserRestartEngine
            | Message::BrowserSurface(_)
            | Message::BrowserFocusSurface
            | Message::BrowserCopySelection
            | Message::BrowserCutSelection
            | Message::BrowserSelectAll
            | Message::BrowserCopyText(_)
            | Message::BrowserPasteClipboard
            | Message::BrowserPasteReady(_) => return self.handle_browser_message(message),
            Message::HermesRefresh
            | Message::HermesLoaded { .. }
            | Message::HermesTabChanged(_)
            | Message::HermesSearchChanged(_)
            | Message::HermesLaunch(_, _, _)
            | Message::HermesDeleteSession(_)
            | Message::HermesSessionDeleted(_, _)
            | Message::HermesCopySessionId(_)
            | Message::HermesCopyInstallCmd
            | Message::HermesSessionRowClick(_, _) => return self.handle_hermes_message(message),
            Message::ToggleVaultSwitcher
            | Message::ToggleVaultSwitcherFrom(_)
            | Message::CloseVaultSwitcher
            | Message::OpenNewTeamVaultModal
            | Message::CloseNewTeamVaultModal
            | Message::NewTeamVaultNameChanged(_)
            | Message::SubmitNewTeamVaultModal
            | Message::SelectActiveVault(_)
            | Message::OpenTeamSyncSettings
            | Message::SyncAuthModeChanged(_)
            | Message::SyncServerUrlChanged(_)
            | Message::SyncEmailChanged(_)
            | Message::SyncPasswordChanged(_)
            | Message::SyncTeamNameChanged(_)
            | Message::SyncSubmitAuth
            | Message::SyncAuthCompleted(_)
            | Message::SyncRefreshAccount
            | Message::SyncAccountRefreshed(_)
            | Message::SyncNowAll
            | Message::SyncNowVault(_)
            | Message::SyncCompleted(_)
            | Message::SyncNewVaultNameChanged(_)
            | Message::SyncCreateVault
            | Message::SyncVaultCreated(_)
            | Message::SyncGenerateInvite
            | Message::SyncInviteGenerated(_)
            | Message::SyncInviteCodeInputChanged(_)
            | Message::SyncJoinTeam
            | Message::SyncTeamJoined(_)
            | Message::SyncLoadMembers
            | Message::SyncMembersLoaded(_)
            | Message::SyncShareVaultChanged(_)
            | Message::SyncShareMemberChanged(_)
            | Message::SyncShareRoleChanged(_)
            | Message::SyncShareVaultKey
            | Message::SyncVaultShared(_)
            | Message::SyncSignOut => return self.handle_sync_message(message),

            Message::FetchPaneMetrics(tab_id, pane_id) => {
                self.request_pane_metrics(tab_id, pane_id);
            }
            Message::ToggleMetricsAutoRefresh(enabled) => {
                self.metrics_auto_refresh = enabled;
                if enabled {
                    if let ActiveTab::Session(tab_id) = self.active_tab {
                        if let Some(pane_id) = self
                            .sessions
                            .iter()
                            .find(|t| t.id == tab_id)
                            .and_then(|t| t.panes.get(t.focused_pane))
                            .map(|p| p.id)
                        {
                            self.request_pane_metrics(tab_id, pane_id);
                        }
                    }
                }
            }
            Message::MetricsTick => {
                if self.terminal_drawer_open && self.metrics_auto_refresh {
                    if let ActiveTab::Session(tab_id) = self.active_tab {
                        if let Some(pane_id) = self
                            .sessions
                            .iter()
                            .find(|t| t.id == tab_id)
                            .and_then(|t| t.panes.get(t.focused_pane))
                            .map(|p| p.id)
                        {
                            self.request_pane_metrics(tab_id, pane_id);
                        }
                    }
                }
            }
            Message::CloudImportProviderChanged(_)
            | Message::CloudImportPathChanged(_)
            | Message::BrowseCloudImportPath
            | Message::CloudImportPathPicked(_)
            | Message::CloudImportTokenChanged(_)
            | Message::CloudImportProjectChanged(_)
            | Message::CloudImportZoneChanged(_)
            | Message::RunCloudFileImport
            | Message::RunCloudApiImport
            | Message::CloudImportCompleted(_)
            | Message::OpenDataImportSettings => return self.handle_cloud_import_message(message),
        }

        Task::none()
    }

    /// Resolves a saved remote desktop, builds the optional SSH tunnel plan and
    /// starts the connection, whose events are reported under `tab_id`. Returns
    /// the input sender and the saved entry, or `None` after showing why it
    /// could not start.
    fn launch_remote(
        &mut self,
        tab_id: u64,
        remote_id: &str,
        viewport: (u16, u16),
    ) -> Option<(
        tokio::sync::mpsc::UnboundedSender<RemoteInput>,
        RemoteDesktop,
    )> {
        let desktop = match self.store.get_remote_desktop(remote_id) {
            Ok(Some(desktop)) => desktop,
            Ok(None) => {
                self.set_toast(ToastTone::Danger, "This remote desktop no longer exists");
                return None;
            }
            Err(err) => {
                self.set_toast(ToastTone::Danger, err.to_string());
                return None;
            }
        };
        let username = desktop
            .username
            .clone()
            .filter(|u| !u.trim().is_empty())
            .unwrap_or_default();
        if desktop.protocol == RemoteProtocol::Rdp && username.is_empty() {
            self.set_toast(
                ToastTone::Warning,
                "Set a username for this RDP connection first",
            );
            return None;
        }
        let password = match self.store.get_remote_desktop_password(remote_id) {
            Ok(password) => password,
            // Never fall back to plaintext: continue without the saved password
            // and ask for it at connect time instead.
            Err(GemaError::SecretsUnavailable(_)) => {
                self.set_toast(
                    ToastTone::Warning,
                    "OS keychain is unavailable; the saved password was not loaded. \
                     You will be asked for it.",
                );
                None
            }
            Err(err) => {
                self.set_toast(ToastTone::Danger, err.to_string());
                return None;
            }
        };
        let tunnel = match desktop.via_host_id.as_deref() {
            None => None,
            // A missing SSH host must stop the connection, never send it direct.
            Some(via) if !matches!(self.store.get_host(via), Ok(Some(_))) => {
                self.set_toast(
                    ToastTone::Danger,
                    "The SSH host this connection tunnels through no longer exists. \
                     Edit the connection and choose another one.",
                );
                return None;
            }
            Some(via) => match self.build_saved_host_ssh_plan(via, TermSize::default()) {
                Ok((jumps, target, key_id)) => Some(VncTunnelPlan {
                    jumps,
                    target,
                    host_id: via.to_string(),
                    key_id,
                }),
                Err(err) => {
                    self.set_toast(ToastTone::Danger, err.to_string());
                    return None;
                }
            },
        };
        let tunneled = tunnel.is_some();
        let (host, port) = (desktop.address.clone(), desktop.effective_port());
        let store = Arc::clone(&self.store);
        let remote_id = remote_id.to_string();
        let input_tx = match desktop.protocol {
            RemoteProtocol::Vnc => {
                let config = VncConfig {
                    host,
                    port,
                    password,
                };
                self.bridge
                    .start_vnc(tab_id, store, remote_id, config, tunnel)
            }
            RemoteProtocol::Rdp => {
                let (width, height) = if viewport.0 > 0 && viewport.1 > 0 {
                    (viewport.0.clamp(200, 8192), viewport.1.clamp(200, 8192))
                } else {
                    (1280, 720)
                };
                let launch = RdpLaunch {
                    host,
                    port,
                    username,
                    domain: desktop.domain.clone(),
                    nla: desktop.nla,
                    password,
                    width,
                    height,
                };
                self.bridge
                    .start_rdp(tab_id, store, remote_id, launch, tunnel)
            }
        };
        if desktop.protocol == RemoteProtocol::Vnc
            && !tunneled
            && !is_loopback_host(&desktop.address)
        {
            self.set_toast(
                ToastTone::Warning,
                "VNC is not encrypted. Connect through an SSH host outside trusted networks.",
            );
        }
        Some((input_tx, desktop))
    }

    /// Opens a tab for a saved remote desktop and starts connecting.
    fn open_remote_desktop(&mut self, remote_id: &str) {
        let id = self.next_tab_id;
        let Some((input_tx, desktop)) = self.launch_remote(id, remote_id, (0, 0)) else {
            return;
        };
        self.next_tab_id += 1;
        self.remote_tabs.push(RemoteTab {
            id,
            protocol: desktop.protocol,
            remote_id: remote_id.to_string(),
            title: desktop.label,
            status: RemoteStatus::Connecting,
            framebuffer: gema_remote::Framebuffer::new(),
            image: crate::remote::TiledImage::default(),
            dirty: false,
            input_tx,
            clipboard_sync: false,
            last_clipboard: None,
            held_input: None,
            fit_to_window: false,
            viewport: (0, 0),
            last_fit_request: None,
            pending_fit: None,
            pointer: None,
            last_upload: None,
        });
        self.terminal_keyboard_focused = false;
        self.active_tab = ActiveTab::Remote(id);
    }

    /// Restarts a dropped or failed session in the same tab. Does nothing while
    /// the connection is still live or still being established. Replacing the
    /// input sender drops the old one, which ends the old session task.
    fn reconnect_remote(&mut self, tab_id: u64) {
        let Some(tab) = self.remote_tabs.iter().find(|t| t.id == tab_id) else {
            return;
        };
        if !tab.status.can_reconnect() {
            return;
        }
        let (remote_id, viewport) = (tab.remote_id.clone(), tab.viewport);
        let Some((input_tx, desktop)) = self.launch_remote(tab_id, &remote_id, viewport) else {
            return;
        };
        if let Some(tab) = self.remote_tabs.iter_mut().find(|t| t.id == tab_id) {
            tab.protocol = desktop.protocol;
            tab.title = desktop.label;
            tab.status = RemoteStatus::Connecting;
            tab.framebuffer = gema_remote::Framebuffer::new();
            tab.image = crate::remote::TiledImage::default();
            tab.dirty = false;
            tab.pointer = None;
            tab.input_tx = input_tx;
            tab.held_input = None;
            // The server starts over at its own size; apply the window again.
            tab.last_fit_request = None;
            tab.pending_fit = None;
        }
        self.terminal_keyboard_focused = false;
        self.active_tab = ActiveTab::Remote(tab_id);
    }

    pub fn set_toast(&mut self, tone: ToastTone, text: impl Into<String>) {
        let now = Instant::now();
        let text = text.into();
        let duration = tone.default_duration();
        if let Some(last) = self.toasts.last_mut() {
            if last.tone == tone && last.text == text {
                last.created_at = now;
                last.duration = duration;
                return;
            }
        }
        let id = self.next_toast_id;
        self.next_toast_id += 1;
        self.toasts.push(Toast {
            id,
            tone,
            text,
            created_at: now,
            duration,
        });
        if self.toasts.len() > 3 {
            let overflow = self.toasts.len() - 3;
            self.toasts.drain(0..overflow);
        }
    }

    pub fn prune_expired_toasts(&mut self, now: Instant) {
        self.toasts
            .retain(|t| now.saturating_duration_since(t.created_at) < t.duration);
    }

    /// Ends every session and leaves the app.
    /// Ends Gema, after asking about unsaved changes in the file editors.
    pub(crate) fn quit(&mut self) -> Task<Message> {
        if self.has_unsaved_editors() {
            return self.ask_editors_before_quitting();
        }
        self.close_all_browser_sessions();
        let detached_ids: Vec<window::Id> =
            self.detached_windows.iter().map(|w| w.window_id).collect();
        let mut tasks: Vec<Task<Message>> = detached_ids.into_iter().map(window::close).collect();
        tasks.push(iced::exit());
        Task::batch(tasks)
    }

    pub(crate) fn apply_settings_update(&mut self, mutate: impl FnOnce(&mut Settings)) {
        let mut next = self.settings.clone();
        mutate(&mut next);
        match self.store.save_settings(&next) {
            Ok(()) => {
                self.theme_mode = ThemeMode::from_preference(next.theme);
                self.set_settings(next);
                self.clear_all_terminal_caches();
            }
            Err(err) => self.set_toast(ToastTone::Danger, err.to_string()),
        }
    }

    fn set_settings(&mut self, settings: Settings) {
        if settings.terminal_font_family != self.settings.terminal_font_family {
            self.terminal_font = TerminalFont::from_setting(&settings.terminal_font_family);
        }
        self.settings = settings;
    }

    fn clear_all_terminal_caches(&mut self) {
        for tab in &mut self.sessions {
            for (_, pane) in tab.panes.iter_mut() {
                pane.cache.clear();
            }
        }
    }

    /// Walks parent groups (cycle-safe) to return the first non-empty group theme override.
    pub fn resolve_inherited_group_theme(&self, start_group_id: Option<&str>) -> Option<&str> {
        let mut cursor = start_group_id;
        for _ in 0..self.groups.len() {
            let gid = cursor?;
            let group = self.groups.iter().find(|g| g.id == gid)?;
            if let Some(theme) = group
                .theme
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                return Some(theme);
            }
            cursor = group.parent_id.as_deref();
        }
        None
    }

    /// Resolves raw terminal theme preset string for a pane (`host.theme` -> `group.theme` -> `settings.terminal_theme`).
    pub fn resolve_pane_raw_theme(&self, pane: &PaneSession) -> Option<&str> {
        let host_id = match &pane.target {
            SessionTarget::SavedHost(id) => Some(id.as_str()),
            _ => None,
        };
        let host = host_id.and_then(|id| self.hosts.iter().find(|h| h.id == id));
        host.and_then(|h| h.theme.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                host.and_then(|h| self.resolve_inherited_group_theme(h.group_id.as_deref()))
            })
            .or_else(|| {
                let global = self.settings.terminal_theme.trim();
                (!global.is_empty()).then_some(global)
            })
    }

    /// Resolves effective terminal theme preset for a pane (`host.theme` -> `group.theme` -> `settings.terminal_theme`).
    pub fn resolve_pane_theme(&self, pane: &PaneSession) -> &'static TerminalThemeDef {
        resolve_terminal_theme(self.resolve_pane_raw_theme(pane), self.theme_mode)
    }

    fn handle_host_message(&mut self, message: Message) {
        match message {
            Message::OpenNewHostDrawer => {
                self.drawer_confirm_delete = false;
                self.drawer_more_menu_open = false;
                self.new_host_menu_open = false;
                self.drawer = Some(DrawerState::Host(Box::new(HostDraft::empty(
                    self.selected_group_id.clone(),
                ))));
            }
            Message::OpenEditHostDrawer(id) => {
                self.drawer_confirm_delete = false;
                self.drawer_more_menu_open = false;
                self.new_host_menu_open = false;
                if let Some(host) = self.hosts.iter().find(|h| h.id == id) {
                    self.selected_host_id = Some(host.id.clone());
                    self.drawer = Some(DrawerState::Host(Box::new(HostDraft::from_host(host))));
                }
            }
            Message::HostDraftLabel(v) => with_host_draft(&mut self.drawer, |d| d.label = v),
            Message::HostDraftAddress(v) => with_host_draft(&mut self.drawer, |d| d.address = v),
            Message::HostDraftPort(v) => with_host_draft(&mut self.drawer, |d| d.port = v),
            Message::HostDraftGroup(v) => with_host_draft(&mut self.drawer, |d| d.group_id = v),
            Message::HostDraftUsername(v) => with_host_draft(&mut self.drawer, |d| d.username = v),
            Message::HostDraftPassword(v) => with_host_draft(&mut self.drawer, |d| {
                d.password = v;
                d.clear_password = false;
            }),
            Message::HostDraftToggleShowPassword => {
                with_host_draft(&mut self.drawer, |d| d.show_password = !d.show_password);
            }
            Message::HostDraftClearPassword(v) => with_host_draft(&mut self.drawer, |d| {
                d.clear_password = v;
                if v {
                    d.password.clear();
                }
            }),
            Message::HostDraftIdentity(v) => {
                with_host_draft(&mut self.drawer, |d| d.identity_id = v);
            }
            Message::HostDraftKey(v) => with_host_draft(&mut self.drawer, |d| d.key_id = v),
            Message::HostDraftJumpHost(v) => {
                with_host_draft(&mut self.drawer, |d| d.jump_host_id = v);
            }
            Message::HostDraftTheme(v) => with_host_draft(&mut self.drawer, |d| {
                d.theme = v;
                d.show_theme_picker = false;
            }),
            Message::HostDraftToggleThemePicker => {
                with_host_draft(&mut self.drawer, |d| {
                    d.show_theme_picker = !d.show_theme_picker;
                });
            }
            Message::HostDraftStartupSnippet(v) => {
                with_host_draft(&mut self.drawer, |d| d.startup_snippet_id = v);
            }
            Message::HostDraftBackspace(v) => {
                with_host_draft(&mut self.drawer, |d| d.backspace = v);
            }
            Message::HostDraftAgentForwarding(v) => {
                with_host_draft(&mut self.drawer, |d| d.agent_forwarding = v);
            }
            Message::HostDraftMoshEnabled(v) => with_host_draft(&mut self.drawer, |d| {
                d.mosh_enabled = v;
                if v {
                    d.telnet_enabled = false;
                }
            }),
            Message::HostDraftTelnetEnabled(v) => with_host_draft(&mut self.drawer, |d| {
                d.telnet_enabled = v;
                if v {
                    d.mosh_enabled = false;
                }
            }),
            Message::HostDraftTelnetPort(v) => {
                with_host_draft(&mut self.drawer, |d| d.telnet_port = v);
            }
            Message::HostDraftTelnetUsername(v) => {
                with_host_draft(&mut self.drawer, |d| d.telnet_username = v);
            }
            Message::HostDraftTelnetPassword(v) => with_host_draft(&mut self.drawer, |d| {
                d.telnet_password = v;
                d.clear_telnet_password = false;
            }),
            Message::HostDraftToggleShowTelnetPassword => {
                with_host_draft(&mut self.drawer, |d| {
                    d.show_telnet_password = !d.show_telnet_password;
                });
            }
            Message::HostDraftClearTelnetPassword(v) => with_host_draft(&mut self.drawer, |d| {
                d.clear_telnet_password = v;
                if v {
                    d.telnet_password.clear();
                }
            }),
            Message::HostDraftProxyType(v) => {
                with_host_draft(&mut self.drawer, |d| {
                    d.proxy_type = v;
                    if v.is_some() {
                        d.show_proxy_row = true;
                    }
                });
            }
            Message::HostDraftToggleProxyRow => {
                with_host_draft(&mut self.drawer, |d| {
                    d.show_proxy_row = !d.show_proxy_row;
                });
            }
            Message::HostDraftProxyHost(v) => {
                with_host_draft(&mut self.drawer, |d| d.proxy_host = v);
            }
            Message::HostDraftProxyPort(v) => {
                with_host_draft(&mut self.drawer, |d| d.proxy_port = v);
            }
            Message::HostDraftProxyUsername(v) => {
                with_host_draft(&mut self.drawer, |d| d.proxy_username = v);
            }
            Message::HostDraftProxyPassword(v) => with_host_draft(&mut self.drawer, |d| {
                d.proxy_password = v;
                d.clear_proxy_password = false;
            }),
            Message::HostDraftToggleShowProxyPassword => {
                with_host_draft(&mut self.drawer, |d| {
                    d.show_proxy_password = !d.show_proxy_password;
                });
            }
            Message::HostDraftClearProxyPassword(v) => with_host_draft(&mut self.drawer, |d| {
                d.clear_proxy_password = v;
                if v {
                    d.proxy_password.clear();
                }
            }),
            Message::HostDraftTags(v) => with_host_draft(&mut self.drawer, |d| d.tags = v),
            Message::HostDraftTagInputChanged(v) => {
                with_host_draft(&mut self.drawer, |d| d.tag_input = v);
            }
            Message::HostDraftAddTagChip => with_host_draft(&mut self.drawer, |d| {
                let tag = d.tag_input.trim().trim_matches(',').trim().to_string();
                if !tag.is_empty() {
                    let mut list: Vec<String> = d
                        .tags
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect();
                    if !list.iter().any(|t| t.eq_ignore_ascii_case(&tag)) {
                        list.push(tag);
                    }
                    d.tags = list.join(", ");
                }
                d.tag_input.clear();
            }),
            Message::HostDraftRemoveTagChip(rem) => with_host_draft(&mut self.drawer, |d| {
                let list: Vec<String> = d
                    .tags
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case(&rem))
                    .map(str::to_owned)
                    .collect();
                d.tags = list.join(", ");
            }),
            Message::HostDraftOsHint(v) => with_host_draft(&mut self.drawer, |d| d.os_hint = v),
            Message::HostDraftFavorite(v) => with_host_draft(&mut self.drawer, |d| d.favorite = v),
            Message::HostDraftEnvVarsChanged(v) => {
                with_host_draft(&mut self.drawer, |d| d.env_vars = v);
            }
            Message::HostDraftToggleEnvRow => {
                with_host_draft(&mut self.drawer, |d| d.show_env_row = !d.show_env_row);
            }
            Message::HostDraftToggleUtf8(v) => with_host_draft(&mut self.drawer, |d| d.utf8 = v),
            Message::HostDraftToggleAuthSection => {
                with_host_draft(&mut self.drawer, |d| {
                    d.show_auth_section = !d.show_auth_section;
                });
            }
            Message::SaveHostDraft => {
                let _ = self.save_host_draft_internal();
            }
            Message::SaveAndConnectHostDraft => {
                if let Some(saved_id) = self.save_host_draft_internal() {
                    self.open_host_tab(&saved_id);
                }
            }
            Message::DeleteHost(id) => match self.store.delete_host(&id) {
                Ok(()) => {
                    self.drawer = None;
                    self.refresh_vault();
                    self.set_toast(ToastTone::Success, "Host removed");
                }
                Err(err) => self.set_toast(ToastTone::Danger, err.to_string()),
            },
            _ => {}
        }
    }

    fn handle_serial_message(&mut self, message: Message) {
        match message {
            Message::OpenSerialDrawer => {
                self.drawer_confirm_delete = false;
                self.drawer = Some(DrawerState::Serial(SerialDraft::new_scanning()));
            }
            Message::RefreshSerialPorts => {
                with_serial_draft(&mut self.drawer, |d| {
                    d.ports = list_serial_ports();
                    if d.path.trim().is_empty() {
                        if let Some(first) = d.ports.first() {
                            d.path = first.path.clone();
                        }
                    }
                    d.error = None;
                });
            }
            Message::SerialDraftPortSelected(path) | Message::SerialDraftPath(path) => {
                with_serial_draft(&mut self.drawer, |d| {
                    d.path = path;
                    d.error = None;
                });
            }
            Message::SerialDraftBaudRate(baud) => {
                with_serial_draft(&mut self.drawer, |d| {
                    d.baud_rate = baud;
                    d.error = None;
                });
            }
            Message::SerialDraftDataBits(bits) => {
                with_serial_draft(&mut self.drawer, |d| d.data_bits = bits);
            }
            Message::SerialDraftStopBits(stop) => {
                with_serial_draft(&mut self.drawer, |d| d.stop_bits = stop);
            }
            Message::SerialDraftParity(parity) => {
                with_serial_draft(&mut self.drawer, |d| d.parity = parity);
            }
            Message::SerialDraftFlowControl(flow) => {
                with_serial_draft(&mut self.drawer, |d| d.flow_control = flow);
            }
            Message::ConnectSerialDraft => {
                let Some(DrawerState::Serial(mut draft)) = self.drawer.take() else {
                    return;
                };
                let baud_rate = match draft.baud_rate.trim().parse::<u32>() {
                    Ok(b) => b,
                    Err(_) => {
                        draft.error =
                            Some("Baud rate must be between 300 and 4000000.".to_string());
                        self.drawer = Some(DrawerState::Serial(draft));
                        return;
                    }
                };
                let config = SerialConfig {
                    path: draft.path.trim().to_string(),
                    baud_rate,
                    data_bits: draft.data_bits,
                    stop_bits: draft.stop_bits,
                    parity: draft.parity,
                    flow_control: draft.flow_control,
                    channel_capacity: 256,
                };
                if let Err(err) = config.validate() {
                    draft.error = Some(err.to_string());
                    self.drawer = Some(DrawerState::Serial(draft));
                    return;
                }
                self.open_serial_tab(config);
            }
            _ => {}
        }
    }

    fn handle_group_message(&mut self, message: Message) {
        match message {
            Message::OpenNewGroupDrawer => {
                self.drawer_confirm_delete = false;
                self.drawer_more_menu_open = false;
                self.new_host_menu_open = false;
                self.drawer = Some(DrawerState::Group(GroupDraft::empty(
                    self.selected_group_id.clone(),
                )));
            }
            Message::OpenEditGroupDrawer(id) => {
                self.drawer_confirm_delete = false;
                self.drawer_more_menu_open = false;
                self.new_host_menu_open = false;
                if let Some(group) = self.groups.iter().find(|g| g.id == id) {
                    self.drawer = Some(DrawerState::Group(GroupDraft::from_group(group)));
                }
            }
            Message::GroupDraftToggleThemePicker => {
                with_group_draft(&mut self.drawer, |d| {
                    d.show_theme_picker = !d.show_theme_picker;
                });
            }
            Message::GroupDraftName(v) => with_group_draft(&mut self.drawer, |d| d.name = v),
            Message::GroupDraftParent(v) => with_group_draft(&mut self.drawer, |d| d.parent_id = v),
            Message::GroupDraftDefaultUsername(v) => {
                with_group_draft(&mut self.drawer, |d| d.default_username = v);
            }
            Message::GroupDraftDefaultPort(v) => {
                with_group_draft(&mut self.drawer, |d| d.default_port = v);
            }
            Message::GroupDraftDefaultIdentity(v) => {
                with_group_draft(&mut self.drawer, |d| d.default_identity_id = v);
            }
            Message::GroupDraftTheme(v) => {
                with_group_draft(&mut self.drawer, |d| {
                    d.theme = v;
                    d.show_theme_picker = false;
                });
            }
            Message::SaveGroupDraft => {
                let Some(DrawerState::Group(mut draft)) = self.drawer.take() else {
                    return;
                };
                match parse_optional_port(&draft.default_port) {
                    Err(msg) => {
                        draft.error = Some(msg);
                        self.drawer = Some(DrawerState::Group(draft));
                    }
                    Ok(default_port) => {
                        let vault_id = draft
                            .editing_id
                            .as_deref()
                            .and_then(|id| self.groups.iter().find(|g| g.id == id))
                            .map_or_else(|| self.active_vault_id.clone(), |g| g.vault_id.clone());
                        let input = GroupInput {
                            id: draft.editing_id.clone(),
                            name: draft.name.clone(),
                            parent_id: draft.parent_id.clone(),
                            default_username: non_empty(&draft.default_username),
                            default_port,
                            default_identity_id: draft.default_identity_id.clone(),
                            theme: draft.theme.clone(),
                            vault_id,
                        };
                        match self.store.save_group(input) {
                            Ok(saved) => {
                                self.refresh_vault();
                                self.set_toast(
                                    ToastTone::Success,
                                    format!("Saved group '{}'", saved.name),
                                );
                            }
                            Err(err) => {
                                draft.error = Some(err.to_string());
                                self.drawer = Some(DrawerState::Group(draft));
                            }
                        }
                    }
                }
            }
            Message::DeleteGroup(id) => match self.store.delete_group(&id) {
                Ok(()) => {
                    if self.selected_group_id.as_deref() == Some(id.as_str()) {
                        self.selected_group_id = None;
                    }
                    self.drawer = None;
                    self.refresh_vault();
                    self.set_toast(ToastTone::Success, "Group removed");
                }
                Err(err) => self.set_toast(ToastTone::Danger, err.to_string()),
            },
            _ => {}
        }
    }

    fn handle_identity_message(&mut self, message: Message) {
        match message {
            Message::OpenNewIdentityDrawer => {
                self.drawer_confirm_delete = false;
                self.drawer = Some(DrawerState::Identity(IdentityDraft::empty()));
            }
            Message::OpenEditIdentityDrawer(id) => {
                self.drawer_confirm_delete = false;
                if let Some(ident) = self.identities.iter().find(|i| i.id == id) {
                    self.drawer = Some(DrawerState::Identity(IdentityDraft::from_identity(ident)));
                }
            }
            Message::IdentityDraftLabel(v) => {
                with_identity_draft(&mut self.drawer, |d| d.label = v);
            }
            Message::IdentityDraftUsername(v) => {
                with_identity_draft(&mut self.drawer, |d| d.username = v);
            }
            Message::IdentityDraftPassword(v) => with_identity_draft(&mut self.drawer, |d| {
                d.password = v;
                d.clear_password = false;
            }),
            Message::IdentityDraftToggleShowPassword => {
                with_identity_draft(&mut self.drawer, |d| d.show_password = !d.show_password);
            }
            Message::IdentityDraftClearPassword(v) => with_identity_draft(&mut self.drawer, |d| {
                d.clear_password = v;
                if v {
                    d.password.clear();
                }
            }),
            Message::IdentityDraftKey(v) => {
                with_identity_draft(&mut self.drawer, |d| d.key_id = v);
            }
            Message::IdentityDraftToggleKeySelector => {
                with_identity_draft(&mut self.drawer, |d| {
                    d.show_key_selector = !d.show_key_selector;
                });
            }
            Message::SaveIdentityDraft => {
                let Some(DrawerState::Identity(mut draft)) = self.drawer.take() else {
                    return;
                };
                let password = if draft.clear_password {
                    SecretUpdate::Clear
                } else if !draft.password.is_empty() {
                    SecretUpdate::Set(Zeroizing::new(draft.password.clone()))
                } else if draft.editing_id.is_some() {
                    SecretUpdate::Keep
                } else {
                    SecretUpdate::Clear
                };
                let input = IdentityInput {
                    id: draft.editing_id.clone(),
                    label: draft.label.clone(),
                    username: draft.username.clone(),
                    password,
                    key_id: draft.key_id.clone(),
                };
                match self.store.save_identity(input) {
                    Ok(saved) => {
                        self.refresh_vault();
                        self.set_toast(
                            ToastTone::Success,
                            format!("Saved identity '{}'", saved.label),
                        );
                    }
                    Err(err) => {
                        draft.error = Some(err.to_string());
                        self.drawer = Some(DrawerState::Identity(draft));
                    }
                }
            }
            Message::DeleteIdentity(id) => match self.store.delete_identity(&id) {
                Ok(()) => {
                    self.drawer = None;
                    self.refresh_vault();
                    self.set_toast(ToastTone::Success, "Identity removed");
                }
                Err(err) => self.set_toast(ToastTone::Danger, err.to_string()),
            },
            _ => {}
        }
    }

    fn handle_key_message(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::OpenNewKeyDrawer(mode) => {
                self.drawer_confirm_delete = false;
                self.keychain_new_menu_open = false;
                self.key_pem_editor = text_editor::Content::new();
                let draft = match mode {
                    KeyDraftMode::Import => KeyDraft::new_import(),
                    KeyDraftMode::Fido2 => KeyDraft::new_fido2(),
                    KeyDraftMode::Generate | KeyDraftMode::Edit => KeyDraft::new_generate(),
                };
                self.drawer = Some(DrawerState::Key(draft));
            }
            Message::OpenNewCertificateDrawer => {
                self.drawer_confirm_delete = false;
                self.keychain_new_menu_open = false;
                self.key_pem_editor = text_editor::Content::new();
                self.drawer = Some(DrawerState::Key(KeyDraft::new_certificate()));
            }
            Message::OpenEditKeyDrawer(id) => {
                self.drawer_confirm_delete = false;
                self.keychain_new_menu_open = false;
                self.key_pem_editor = text_editor::Content::new();
                if let Some(key) = self.keys.iter().find(|k| k.id == id) {
                    self.drawer = Some(DrawerState::Key(KeyDraft::from_key(key)));
                }
            }
            Message::KeyDraftModeChanged(mode) => {
                with_key_draft(&mut self.drawer, |d| {
                    if d.editing_id.is_none() {
                        d.mode = mode;
                        if mode == KeyDraftMode::Fido2
                            && !matches!(d.key_type, KeyType::Ed25519Sk | KeyType::EcdsaSk)
                        {
                            d.key_type = KeyType::EcdsaSk;
                        }
                        d.error = None;
                    }
                });
            }
            Message::KeyDraftLabel(v) => with_key_draft(&mut self.drawer, |d| d.label = v),
            Message::KeyDraftType(t) => with_key_draft(&mut self.drawer, |d| d.key_type = t),
            Message::KeyDraftComment(v) => with_key_draft(&mut self.drawer, |d| d.comment = v),
            Message::KeyDraftPassphrase(v) => with_key_draft(&mut self.drawer, |d| {
                d.passphrase = v;
                d.clear_passphrase = false;
            }),
            Message::KeyDraftToggleShowPassphrase => with_key_draft(&mut self.drawer, |d| {
                d.show_passphrase = !d.show_passphrase;
            }),
            Message::KeyDraftClearPassphrase(v) => with_key_draft(&mut self.drawer, |d| {
                d.clear_passphrase = v;
                if v {
                    d.passphrase.clear();
                }
            }),
            Message::KeyDraftPem(v) => {
                self.key_pem_editor = text_editor::Content::with_text(&v);
                with_key_draft(&mut self.drawer, |d| d.pem_input = v);
            }
            Message::KeyPemEditorAction(action) => {
                self.key_pem_editor.perform(action);
                let text = self.key_pem_editor.text();
                with_key_draft(&mut self.drawer, |d| d.pem_input = text);
            }
            Message::KeyDraftPublicKey(v) => {
                with_key_draft(&mut self.drawer, |d| d.pubkey_input = v);
            }
            Message::KeyDraftCertificate(v) => {
                with_key_draft(&mut self.drawer, |d| d.cert_input = v);
            }
            Message::BrowseKeyFile => {
                return spawn_native_picker(
                    "Choose a private key",
                    Some(self.settings.key_import_dir.clone()),
                    NativePickerMode::OpenFile { filter: None },
                    Message::BrowseKeyFilePicked,
                );
            }
            Message::BrowseKeyFilePicked(outcome) => {
                self.apply_native_picker_outcome(outcome, Self::load_key_file);
            }
            Message::SaveKeyDraft => {
                let Some(DrawerState::Key(mut draft)) = self.drawer.take() else {
                    return Task::none();
                };
                match self.persist_key_draft(&draft) {
                    Ok(saved) => {
                        self.refresh_vault();
                        self.set_toast(
                            ToastTone::Success,
                            format!("Saved SSH key '{}'", saved.label),
                        );
                    }
                    Err(err) => {
                        draft.error = Some(err);
                        self.drawer = Some(DrawerState::Key(draft));
                    }
                }
            }
            Message::CopyPublicKey(id_or_pub) => {
                let text = self
                    .keys
                    .iter()
                    .find(|k| k.id == id_or_pub)
                    .map(|k| k.public_key.clone())
                    .unwrap_or(id_or_pub);
                self.set_toast(ToastTone::Success, "Public key copied");
                return clipboard::write(text);
            }
            Message::DeleteKey(id) => match self.store.delete_key(&id) {
                Ok(()) => {
                    self.drawer = None;
                    self.refresh_vault();
                    self.set_toast(ToastTone::Success, "SSH key removed");
                }
                Err(err) => self.set_toast(ToastTone::Danger, err.to_string()),
            },
            _ => {}
        }
        Task::none()
    }

    fn persist_key_draft(&self, draft: &KeyDraft) -> Result<SshKey, String> {
        let label = draft.label.trim();
        if label.is_empty() {
            return Err("Key label is required".to_string());
        }

        match draft.mode {
            KeyDraftMode::Generate | KeyDraftMode::Fido2 => {
                let pass = if draft.mode == KeyDraftMode::Fido2 {
                    None
                } else {
                    non_empty(&draft.passphrase)
                };
                let key_type = if draft.mode == KeyDraftMode::Fido2
                    && !matches!(draft.key_type, KeyType::Ed25519Sk | KeyType::EcdsaSk)
                {
                    KeyType::EcdsaSk
                } else {
                    draft.key_type
                };
                let generated = generate_ssh_key(key_type, &draft.comment, pass.as_deref())
                    .map_err(|e| e.to_string())?;
                let passphrase = match pass {
                    Some(p) => SecretUpdate::Set(Zeroizing::new(p)),
                    None => SecretUpdate::Clear,
                };
                self.store
                    .save_key(SshKeyInput {
                        id: None,
                        label: label.to_string(),
                        key_type: generated.key_type,
                        public_key: generated.public_key_openssh,
                        private_key: generated.private_key_pem,
                        encrypted: generated.encrypted,
                        passphrase,
                    })
                    .map_err(|e| e.to_string())
            }
            KeyDraftMode::Import => {
                let pass = non_empty(&draft.passphrase);
                let info = match inspect_private_key(&draft.pem_input, pass.as_deref()) {
                    InspectOutcome::Ready(info) => info,
                    InspectOutcome::NeedsPassphrase => {
                        return Err(
                            "This private key is encrypted; enter a valid passphrase.".to_string()
                        );
                    }
                    InspectOutcome::Invalid(reason) => return Err(reason),
                };
                let passphrase = match pass {
                    Some(p) => SecretUpdate::Set(Zeroizing::new(p)),
                    None => SecretUpdate::Clear,
                };
                self.store
                    .save_key(SshKeyInput {
                        id: None,
                        label: label.to_string(),
                        key_type: info.key_type,
                        public_key: info.public_key_openssh,
                        private_key: Zeroizing::new(draft.pem_input.trim().to_string()),
                        encrypted: info.encrypted,
                        passphrase,
                    })
                    .map_err(|e| e.to_string())
            }
            KeyDraftMode::Edit => {
                let id = draft
                    .editing_id
                    .as_deref()
                    .ok_or_else(|| "Missing SSH key ID".to_string())?;
                let meta = self
                    .store
                    .get_key(id)
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| "SSH key no longer exists".to_string())?;
                let secrets = self.store.get_key_secrets(id).map_err(|e| e.to_string())?;
                let passphrase = if draft.clear_passphrase {
                    SecretUpdate::Clear
                } else if !draft.passphrase.is_empty() {
                    SecretUpdate::Set(Zeroizing::new(draft.passphrase.clone()))
                } else {
                    SecretUpdate::Keep
                };
                self.store
                    .save_key(SshKeyInput {
                        id: Some(meta.id),
                        label: label.to_string(),
                        key_type: meta.key_type,
                        public_key: meta.public_key,
                        private_key: secrets.private_key,
                        encrypted: meta.encrypted,
                        passphrase,
                    })
                    .map_err(|e| e.to_string())
            }
        }
    }

    fn handle_import_ssh_known_hosts(&mut self) {
        let path = user_home_dir().join(".ssh").join("known_hosts");
        match fs::read_to_string(&path) {
            Ok(text) => match import_known_hosts_text(&self.store, &text) {
                Ok(report) => {
                    self.refresh_vault();
                    self.set_toast(
                        ToastTone::Success,
                        format!("Known hosts: {}", describe_report(&report)),
                    );
                }
                Err(err) => self.set_toast(ToastTone::Danger, err.to_string()),
            },
            Err(err) => self.set_toast(
                ToastTone::Warning,
                format!("Could not read {}: {err}", path.display()),
            ),
        }
    }

    fn handle_settings_message(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::SetThemePreference(pref) => self.apply_settings_update(|s| s.theme = pref),
            Message::SetTerminalTheme(id) => {
                self.apply_settings_update(|s| s.terminal_theme = id);
            }
            Message::SetActiveTerminalTheme(tab_id, id) => {
                self.apply_settings_update(|s| s.terminal_theme = id.clone());
                let host_id = self
                    .sessions
                    .iter()
                    .find(|t| t.id == tab_id)
                    .and_then(|t| t.panes.get(t.focused_pane))
                    .and_then(|p| match &p.target {
                        SessionTarget::SavedHost(hid) => Some(hid.clone()),
                        _ => None,
                    });
                if let Some(host_id) = host_id {
                    if let Some(host) = self.hosts.iter().find(|h| h.id == host_id).cloned() {
                        let desired_host_theme = if let Some(gt) =
                            self.resolve_inherited_group_theme(host.group_id.as_deref())
                        {
                            if id.trim().eq_ignore_ascii_case("auto") {
                                Some("auto".to_string())
                            } else if resolve_terminal_theme(Some(gt), self.theme_mode).id
                                == resolve_terminal_theme(Some(&id), self.theme_mode).id
                            {
                                None
                            } else {
                                Some(id.clone())
                            }
                        } else {
                            None
                        };
                        if host.theme != desired_host_theme {
                            let input = HostInput {
                                id: Some(host.id),
                                label: host.label,
                                address: host.address,
                                port: host.port,
                                group_id: host.group_id,
                                tags: host.tags,
                                os_hint: host.os_hint,
                                username: host.username,
                                password: SecretUpdate::Keep,
                                identity_id: host.identity_id,
                                key_id: host.key_id,
                                jump_host_id: host.jump_host_id,
                                theme: desired_host_theme,
                                agent_forwarding: host.agent_forwarding,
                                startup_snippet_id: host.startup_snippet_id,
                                backspace: host.backspace,
                                mosh_enabled: host.mosh_enabled,
                                telnet_enabled: host.telnet_enabled,
                                telnet_port: host.telnet_port,
                                telnet_username: host.telnet_username,
                                telnet_password: SecretUpdate::Keep,
                                proxy_type: host.proxy_type,
                                proxy_host: host.proxy_host,
                                proxy_port: host.proxy_port,
                                proxy_username: host.proxy_username,
                                proxy_password: SecretUpdate::Keep,
                                favorite: host.favorite,
                                vault_id: host.vault_id,
                            };
                            match self.store.save_host(input) {
                                Ok(_) => self.refresh_vault(),
                                Err(err) => self.set_toast(ToastTone::Danger, err.to_string()),
                            }
                        }
                    }
                }
            }
            Message::SetCursorStyle(style) => {
                self.apply_settings_update(|s| s.cursor_style = style);
            }
            Message::SetCursorBlink(enabled) => {
                self.apply_settings_update(|s| s.cursor_blink = enabled);
            }
            Message::SetTerminalLineHeight(lh) => {
                self.apply_settings_update(|s| s.terminal_line_height = lh.clamp(1.0, 2.0));
            }
            Message::SetTerminalFontPreset(family) => {
                if !family.trim().is_empty() {
                    self.data_draft.font_family_input = family.clone();
                    self.apply_settings_update(|s| s.terminal_font_family = family);
                }
            }
            Message::SettingsFontFamilyInput(v) => {
                self.data_draft.font_family_input = v;
            }
            Message::SettingsKeyImportDirInput(v) => {
                self.data_draft.key_import_dir_input = v;
            }
            Message::BrowseKeyImportDir => {
                let initial = self.data_draft.key_import_dir_input.clone();
                return spawn_native_picker(
                    "Select Default Key Folder",
                    Some(initial),
                    NativePickerMode::Directory,
                    Message::KeyImportDirPicked,
                );
            }
            Message::KeyImportDirPicked(outcome) => {
                self.apply_native_picker_outcome(outcome, |app, path| {
                    app.data_draft.key_import_dir_input = path;
                });
            }
            Message::SetConfirmBeforeQuit(v) => {
                self.data_draft.confirm_before_quit = v;
            }
            Message::SettingsAutopilotMinutes(m) => {
                self.data_draft.autopilot_minutes = m;
            }
            Message::CopySystemInfo => {
                let info = format!(
                    "Gema Terminal v{}\nOS: {} ({})\nOS keychain: {}\nTeam sync: {}",
                    env!("CARGO_PKG_VERSION"),
                    std::env::consts::OS,
                    std::env::consts::ARCH,
                    if self.secrets_available {
                        "available"
                    } else {
                        "unavailable"
                    },
                    if self.team_config.is_some() {
                        "connected"
                    } else {
                        "not connected"
                    }
                );
                self.set_toast(ToastTone::Success, "System info copied");
                return clipboard::write(info);
            }
            Message::SetCopyOnSelect(enabled) => {
                self.apply_settings_update(|s| s.copy_on_select = enabled);
            }
            Message::SetBell(enabled) => self.apply_settings_update(|s| s.bell = enabled),
            Message::AdjustFontSize(delta) => {
                self.apply_settings_update(|s| {
                    let updated = i32::from(s.terminal_font_size) + i32::from(delta);
                    s.terminal_font_size = updated.clamp(10, 26) as u16;
                });
            }
            Message::SettingsScrollbackInput(v) => self.data_draft.scrollback_input = v,
            Message::SettingsKeepaliveInput(v) => self.data_draft.keepalive_input = v,
            Message::SettingsTimeoutInput(v) => self.data_draft.timeout_input = v,
            Message::SetLogSessions(enabled) => {
                self.apply_settings_update(|s| s.log_sessions = enabled);
            }
            Message::SetTerminalAutocomplete(enabled) => {
                self.apply_settings_update(|s| s.terminal_autocomplete = enabled);
                if !enabled {
                    for tab in &mut self.sessions {
                        for (_, pane) in tab.panes.iter_mut() {
                            pane.autocomplete.suggestions.clear();
                        }
                    }
                }
            }
            Message::SetSaveCommandHistory(enabled) => {
                self.apply_settings_update(|s| s.save_command_history = enabled);
            }
            Message::ClearCommandHistory => {
                let count = self.settings.command_history.len();
                self.apply_settings_update(|s| s.command_history.clear());
                self.set_toast(
                    ToastTone::Success,
                    format!("Cleared {count} command history item(s)"),
                );
            }
            Message::SettingsLogRetentionInput(v) => self.data_draft.log_retention_input = v,
            Message::SettingsMaxLogSizeInput(v) => self.data_draft.max_log_size_input = v,
            Message::CommitTerminalSettings => {
                let scrollback = self
                    .data_draft
                    .scrollback_input
                    .trim()
                    .parse::<u32>()
                    .map(|n| n.clamp(500, 100_000));
                let keepalive = self
                    .data_draft
                    .keepalive_input
                    .trim()
                    .parse::<u32>()
                    .map(|n| n.clamp(0, 600));
                let timeout = self
                    .data_draft
                    .timeout_input
                    .trim()
                    .parse::<u32>()
                    .map(|n| n.clamp(1, 300));
                let retention = self
                    .data_draft
                    .log_retention_input
                    .trim()
                    .parse::<u32>()
                    .map(|n| n.clamp(1, 3650));
                let max_log_mb = self
                    .data_draft
                    .max_log_size_input
                    .trim()
                    .parse::<u32>()
                    .map(|n| n.clamp(1, 500));

                let next_font = self.data_draft.font_family_input.trim().to_string();
                let next_key_dir = self.data_draft.key_import_dir_input.trim().to_string();

                match (scrollback, keepalive, timeout, retention, max_log_mb) {
                    (Ok(sb), Ok(ka), Ok(to), Ok(ret), Ok(max_mb)) => {
                        self.apply_settings_update(|s| {
                            s.scrollback = sb;
                            s.keepalive_seconds = ka;
                            s.connect_timeout_seconds = to;
                            s.log_retention_days = ret;
                            s.max_log_size_mb = max_mb;
                            if !next_font.is_empty() {
                                s.terminal_font_family = next_font;
                            }
                            if !next_key_dir.is_empty() {
                                s.key_import_dir = next_key_dir;
                            }
                        });
                        self.data_draft.scrollback_input = self.settings.scrollback.to_string();
                        self.data_draft.keepalive_input =
                            self.settings.keepalive_seconds.to_string();
                        self.data_draft.timeout_input =
                            self.settings.connect_timeout_seconds.to_string();
                        self.data_draft.log_retention_input =
                            self.settings.log_retention_days.to_string();
                        self.data_draft.max_log_size_input =
                            self.settings.max_log_size_mb.to_string();
                        self.data_draft.font_family_input =
                            self.settings.terminal_font_family.clone();
                        self.data_draft.key_import_dir_input =
                            self.settings.key_import_dir.clone();
                        self.set_toast(ToastTone::Success, "Settings saved");
                    }
                    _ => self.set_toast(
                        ToastTone::Warning,
                        "Enter valid positive numbers for scrollback, keepalive, timeout, and logging limits",
                    ),
                }
            }
            Message::DataExportIncludeSecrets(v) => self.data_draft.export_include_secrets = v,
            Message::DataExportPassword(v) => self.data_draft.export_password = v,
            Message::DataExportConfirm(v) => self.data_draft.export_confirm = v,
            Message::DataExportPath(v) => self.data_draft.export_path = v,
            Message::BrowseDataExportPath => {
                let initial = self.data_draft.export_path.clone();
                return spawn_native_picker(
                    "Save Gema Vault Backup",
                    Some(initial),
                    NativePickerMode::SaveFile {
                        filter: Some("Gema Vault Backup (*.gema.json *.json) | *.gema.json *.json"),
                    },
                    Message::DataExportPathPicked,
                );
            }
            Message::DataExportPathPicked(outcome) => {
                self.apply_native_picker_outcome(outcome, |app, path| {
                    app.data_draft.export_path = path;
                });
            }
            Message::RunExportLintasJson => self.export_vault_file(),
            Message::DataImportPath(v) => self.data_draft.import_path = v,
            Message::BrowseDataImportPath => {
                let initial = self.data_draft.import_path.clone();
                return spawn_native_picker(
                    "Select Vault Backup File",
                    Some(initial),
                    NativePickerMode::OpenFile {
                        filter: Some("Vault Backup (*.gema.json *.json) | *.gema.json *.json"),
                    },
                    Message::DataImportPathPicked,
                );
            }
            Message::DataImportPathPicked(outcome) => {
                self.apply_native_picker_outcome(outcome, |app, path| {
                    app.data_draft.import_path = path;
                });
            }
            Message::DataImportPassword(v) => self.data_draft.import_password = v,
            Message::RunImportLintasJson => self.import_vault_file(),
            Message::RunImportSshDir => self.import_ssh_dir(),
            _ => {}
        }
        Task::none()
    }

    pub fn export_vault_file(&mut self) {
        let password = if self.data_draft.export_include_secrets {
            if self.data_draft.export_password.chars().count() < 8 {
                self.set_toast(
                    ToastTone::Warning,
                    "Use at least 8 characters for export password",
                );
                return;
            }
            if self.data_draft.export_password != self.data_draft.export_confirm {
                self.set_toast(ToastTone::Warning, "Export passwords do not match");
                return;
            }
            Some(self.data_draft.export_password.as_str())
        } else {
            None
        };

        let path = expand_tilde_path(&self.data_draft.export_path);
        match export_lintas_json(&self.store, password)
            .and_then(|json| write_private_file(&path, &json))
        {
            Ok(()) => self.set_toast(
                ToastTone::Success,
                format!("Exported Vault to {}", path.display()),
            ),
            Err(err) => self.set_toast(ToastTone::Danger, err.to_string()),
        }
    }

    pub fn import_vault_file(&mut self) {
        let path = expand_tilde_path(&self.data_draft.import_path);
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(err) => {
                self.set_toast(
                    ToastTone::Danger,
                    format!("Failed to read {}: {err}", path.display()),
                );
                return;
            }
        };
        let pw = non_empty(&self.data_draft.import_password);
        match import_lintas_json(&self.store, &text, pw.as_deref()) {
            Ok(report) => {
                self.refresh_vault();
                self.set_toast(
                    ToastTone::Success,
                    format!("Imported: {}", describe_report(&report)),
                );
            }
            Err(err) => self.set_toast(ToastTone::Danger, err.to_string()),
        }
    }

    fn import_ssh_dir(&mut self) {
        let home = user_home_dir();
        let config_path = home.join(".ssh").join("config");
        let known_path = home.join(".ssh").join("known_hosts");

        let mut summary_parts = Vec::new();
        if let Ok(config_text) = fs::read_to_string(&config_path) {
            match import_ssh_config_text(&self.store, &config_text, &home, |p| {
                fs::read_to_string(p).ok()
            }) {
                Ok(r) => summary_parts.push(format!("config: {}", describe_report(&r))),
                Err(err) => summary_parts.push(format!("config error: {err}")),
            }
        }
        if let Ok(known_text) = fs::read_to_string(&known_path) {
            match import_known_hosts_text(&self.store, &known_text) {
                Ok(r) => summary_parts.push(format!("known_hosts: {}", describe_report(&r))),
                Err(err) => summary_parts.push(format!("known_hosts error: {err}")),
            }
        }

        if summary_parts.is_empty() {
            self.set_toast(
                ToastTone::Warning,
                "No ~/.ssh/config or ~/.ssh/known_hosts found",
            );
        } else {
            self.refresh_vault();
            self.set_toast(ToastTone::Success, summary_parts.join(" | "));
        }
    }

    fn open_local_tab(&mut self) {
        self.open_local_tab_in_window(None);
    }

    fn open_local_tab_in_window(&mut self, owner_window: Option<window::Id>) {
        let tab_id = self.next_tab_id;
        self.next_tab_id += 1;
        let pane_id = self.next_pane_id;
        self.next_pane_id += 1;

        let pane_session = PaneSession::new(
            pane_id,
            "Local terminal".to_string(),
            SessionTarget::Local,
            PaneStatus::Connected,
        );
        self.bridge
            .spawn_local_pty(tab_id, pane_id, pane_session.last_size);

        let (panes, focused_pane) = pane_grid::State::new(pane_session);
        self.sessions.push(SessionTab {
            id: tab_id,
            title: "Local terminal".to_string(),
            custom_title: None,
            owner_window,
            panes,
            focused_pane,
        });
        if let Some(win_id) = owner_window {
            if let Some(dw) = self
                .detached_windows
                .iter_mut()
                .find(|w| w.window_id == win_id)
            {
                dw.active_session_id = tab_id;
            }
        } else {
            self.active_tab = ActiveTab::Session(tab_id);
        }
        self.terminal_keyboard_focused = true;
        self.drawer = None;
    }

    fn open_host_tab(&mut self, host_id: &str) {
        let Some(host) = self.hosts.iter().find(|h| h.id == host_id).cloned() else {
            return;
        };

        if host.telnet_enabled {
            let (telnet_cfg, proxy) =
                match self.build_saved_host_telnet_config(host_id, TermSize::default()) {
                    Ok(cfg) => cfg,
                    Err(err) => {
                        self.set_toast(ToastTone::Danger, err.to_string());
                        return;
                    }
                };
            let tab_id = self.next_tab_id;
            self.next_tab_id += 1;
            let pane_id = self.next_pane_id;
            self.next_pane_id += 1;

            let mut pane = PaneSession::new(
                pane_id,
                host.label.clone(),
                SessionTarget::SavedHost(host.id),
                PaneStatus::Connecting(ConnectionProgress {
                    step: ConnectionStep::Connecting,
                    message: format!(
                        "Connecting to Telnet {}:{}…",
                        telnet_cfg.host, telnet_cfg.port
                    ),
                }),
            );
            pane.backspace = host.backspace;
            self.bridge.spawn_telnet(tab_id, pane_id, telnet_cfg, proxy);

            let (panes, focused_pane) = pane_grid::State::new(pane);
            self.sessions.push(SessionTab {
                id: tab_id,
                title: host.label,
                custom_title: None,
                owner_window: None,
                panes,
                focused_pane,
            });
            self.active_tab = ActiveTab::Session(tab_id);
            self.terminal_keyboard_focused = true;
            self.drawer = None;
            return;
        }

        let plan = match self.build_saved_host_ssh_plan(host_id, TermSize::default()) {
            Ok(plan) => plan,
            Err(err) => {
                self.set_toast(ToastTone::Danger, err.to_string());
                return;
            }
        };
        let (jumps, config, key_id) = plan;

        let tab_id = self.next_tab_id;
        self.next_tab_id += 1;
        let pane_id = self.next_pane_id;
        self.next_pane_id += 1;

        let mut pane = PaneSession::new(
            pane_id,
            host.label.clone(),
            SessionTarget::SavedHost(host.id.clone()),
            PaneStatus::Connecting(ConnectionProgress {
                step: ConnectionStep::Connecting,
                message: if host.mosh_enabled {
                    format!(
                        "Bootstrapping Mosh via SSH on {}:{}…",
                        config.connection.host, config.connection.port
                    )
                } else if jumps.is_empty() {
                    format!(
                        "Connecting to {}:{}",
                        config.connection.host, config.connection.port
                    )
                } else {
                    format!(
                        "Connecting via {} jump host(s) to {}:{}…",
                        jumps.len(),
                        config.connection.host,
                        config.connection.port
                    )
                },
            }),
        );
        pane.startup_snippet_id = host.startup_snippet_id.clone();
        pane.backspace = host.backspace;

        if host.mosh_enabled {
            self.bridge.spawn_mosh(
                Arc::clone(&self.store),
                tab_id,
                pane_id,
                jumps,
                config,
                Some(host.id),
                key_id,
            );
        } else {
            self.bridge.spawn_ssh(
                Arc::clone(&self.store),
                tab_id,
                pane_id,
                jumps,
                config,
                Some(host.id),
                key_id,
            );
        }

        let (panes, focused_pane) = pane_grid::State::new(pane);
        self.sessions.push(SessionTab {
            id: tab_id,
            title: host.label,
            custom_title: None,
            owner_window: None,
            panes,
            focused_pane,
        });
        self.active_tab = ActiveTab::Session(tab_id);
        self.terminal_keyboard_focused = true;
        self.drawer = None;
    }

    fn resolve_host_startup_command(&self, snippet_id: Option<&str>) -> Option<String> {
        let id = snippet_id?;
        self.snippets
            .iter()
            .find(|s| s.id == id)
            .map(|s| replace_snippet_variables(&s.text, &HashMap::new()))
    }

    fn build_vault_ssh_agent(&self) -> GemaSshAgent {
        let mut entries = Vec::new();
        for key in &self.keys {
            if let Ok(secrets) = self.store.get_key_secrets(&key.id) {
                if let Some(entry) = AgentKeyEntry::from_pem(
                    secrets.private_key.as_str(),
                    secrets.passphrase.as_deref().map(String::as_str),
                    key.label.clone(),
                ) {
                    entries.push(entry);
                }
            }
        }
        GemaSshAgent::with_default_system_agent(entries)
    }

    fn build_saved_host_telnet_config(
        &self,
        host_id: &str,
        term_size: TermSize,
    ) -> Result<(TelnetConfig, Option<ProxyConfig>), GemaError> {
        let (conn, secrets) = self.store.resolve_host_credentials(host_id)?;
        let proxy =
            ProxyConfig::from_resolved(&conn, &secrets, self.settings.connect_timeout_seconds);
        let username = conn
            .telnet_username
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or(conn.username);
        Ok((
            TelnetConfig {
                host: conn.host,
                port: conn.telnet_port.unwrap_or(23),
                username,
                password: secrets.telnet_password,
                timeout_seconds: self.settings.connect_timeout_seconds,
                startup_command: self
                    .resolve_host_startup_command(conn.startup_snippet_id.as_deref()),
                size: term_size,
                channel_capacity: 256,
            },
            proxy,
        ))
    }

    fn open_quick_telnet_tab(&mut self, host: String, port: u16, username: Option<String>) {
        let tab_id = self.next_tab_id;
        self.next_tab_id += 1;
        let pane_id = self.next_pane_id;
        self.next_pane_id += 1;

        let title = match &username {
            Some(u) if port == 23 => format!("telnet://{u}@{host}"),
            Some(u) => format!("telnet://{u}@{host}:{port}"),
            None if port == 23 => format!("telnet://{host}"),
            None => format!("telnet://{host}:{port}"),
        };

        let pane = PaneSession::new(
            pane_id,
            title.clone(),
            SessionTarget::QuickTelnet {
                host: host.clone(),
                port,
                username: username.clone(),
            },
            PaneStatus::Connecting(ConnectionProgress {
                step: ConnectionStep::Connecting,
                message: format!("Connecting to Telnet {host}:{port}…"),
            }),
        );

        self.bridge.spawn_telnet(
            tab_id,
            pane_id,
            TelnetConfig {
                host,
                port,
                username,
                password: None,
                timeout_seconds: self.settings.connect_timeout_seconds,
                startup_command: None,
                size: pane.last_size,
                channel_capacity: 256,
            },
            None,
        );

        let (panes, focused_pane) = pane_grid::State::new(pane);
        self.sessions.push(SessionTab {
            id: tab_id,
            title,
            custom_title: None,
            owner_window: None,
            panes,
            focused_pane,
        });
        self.active_tab = ActiveTab::Session(tab_id);
        self.terminal_keyboard_focused = true;
        self.drawer = None;
    }

    fn open_serial_tab(&mut self, config: SerialConfig) {
        let tab_id = self.next_tab_id;
        self.next_tab_id += 1;
        let pane_id = self.next_pane_id;
        self.next_pane_id += 1;

        let title = format!("Serial: {}", config.path);
        let pane = PaneSession::new(
            pane_id,
            title.clone(),
            SessionTarget::Serial(config.clone()),
            PaneStatus::Connecting(ConnectionProgress {
                step: ConnectionStep::Connecting,
                message: format!(
                    "Opening serial port {} @ {} baud…",
                    config.path, config.baud_rate
                ),
            }),
        );

        self.bridge.spawn_serial(tab_id, pane_id, config);

        let (panes, focused_pane) = pane_grid::State::new(pane);
        self.sessions.push(SessionTab {
            id: tab_id,
            title,
            custom_title: None,
            owner_window: None,
            panes,
            focused_pane,
        });
        self.active_tab = ActiveTab::Session(tab_id);
        self.terminal_keyboard_focused = true;
        self.drawer = None;
    }

    fn build_saved_host_ssh_plan(
        &self,
        host_id: &str,
        term_size: TermSize,
    ) -> Result<(Vec<HopLaunchSpec>, SshInteractiveConfig, Option<String>), GemaError> {
        let mut chain = self.store.resolve_host_jump_chain(host_id)?;
        let Some((conn, secrets, known_hosts)) = chain.pop() else {
            return Err(GemaError::NotFound(format!("host {host_id}")));
        };
        let agent = self.build_vault_ssh_agent();

        let jumps = chain
            .into_iter()
            .map(|(j_conn, j_secrets, j_known)| {
                let hop_host_id = j_conn.host_id.clone();
                let hop_key_id = j_conn.key_id.clone();
                HopLaunchSpec {
                    config: SshInteractiveConfig {
                        connection: j_conn,
                        secrets: j_secrets,
                        known_hosts: j_known,
                        keepalive_seconds: self.settings.keepalive_seconds,
                        timeout_seconds: self.settings.connect_timeout_seconds,
                        term_size,
                        channel_capacity: 256,
                        progress_tx: None,
                        agent: Some(agent.clone()),
                    },
                    host_id: hop_host_id,
                    key_id: hop_key_id,
                }
            })
            .collect();

        let key_id = conn.key_id.clone();
        let config = SshInteractiveConfig {
            connection: conn,
            secrets,
            known_hosts,
            keepalive_seconds: self.settings.keepalive_seconds,
            timeout_seconds: self.settings.connect_timeout_seconds,
            term_size,
            channel_capacity: 256,
            progress_tx: None,
            agent: Some(agent),
        };
        Ok((jumps, config, key_id))
    }

    fn open_quick_ssh_or_mosh_tab(
        &mut self,
        host: String,
        port: u16,
        username: Option<String>,
        is_mosh: bool,
    ) {
        let tab_id = self.next_tab_id;
        self.next_tab_id += 1;
        let pane_id = self.next_pane_id;
        self.next_pane_id += 1;

        let title_base = match &username {
            Some(u) if port == 22 => format!("{u}@{host}"),
            Some(u) => format!("{u}@{host}:{port}"),
            None if port == 22 => host.clone(),
            None => format!("{host}:{port}"),
        };
        let title = if is_mosh {
            format!("mosh://{title_base}")
        } else {
            title_base
        };

        let known_hosts = self.store.find_known_hosts(&host, port).unwrap_or_default();

        let target = if is_mosh {
            SessionTarget::QuickMosh {
                host: host.clone(),
                port,
                username: username.clone(),
            }
        } else {
            SessionTarget::QuickSsh {
                host: host.clone(),
                port,
                username: username.clone(),
            }
        };

        let pane = PaneSession::new(
            pane_id,
            title.clone(),
            target,
            PaneStatus::Connecting(ConnectionProgress {
                step: ConnectionStep::Connecting,
                message: if is_mosh {
                    format!("Bootstrapping Mosh via SSH on {host}:{port}…")
                } else {
                    format!("Connecting to {host}:{port}")
                },
            }),
        );

        let connection = ResolvedConnection {
            host,
            port,
            username,
            identity_id: None,
            key_id: None,
            theme: None,
            host_id: String::new(),
            jump_host_id: None,
            agent_forwarding: false,
            startup_snippet_id: None,
            backspace: BackspaceMode::Default,
            mosh_enabled: is_mosh,
            telnet_enabled: false,
            telnet_port: None,
            telnet_username: None,
            proxy_type: None,
            proxy_host: None,
            proxy_port: None,
            proxy_username: None,
        };

        let config = SshInteractiveConfig {
            connection,
            secrets: ResolvedSecrets::default(),
            known_hosts,
            keepalive_seconds: self.settings.keepalive_seconds,
            timeout_seconds: self.settings.connect_timeout_seconds,
            term_size: pane.last_size,
            channel_capacity: 256,
            progress_tx: None,
            agent: Some(self.build_vault_ssh_agent()),
        };

        if is_mosh {
            self.bridge.spawn_mosh(
                Arc::clone(&self.store),
                tab_id,
                pane_id,
                Vec::new(),
                config,
                None,
                None,
            );
        } else {
            self.bridge.spawn_ssh(
                Arc::clone(&self.store),
                tab_id,
                pane_id,
                Vec::new(),
                config,
                None,
                None,
            );
        }

        let (panes, focused_pane) = pane_grid::State::new(pane);
        self.sessions.push(SessionTab {
            id: tab_id,
            title,
            custom_title: None,
            owner_window: None,
            panes,
            focused_pane,
        });
        self.active_tab = ActiveTab::Session(tab_id);
        self.terminal_keyboard_focused = true;
        self.drawer = None;
    }

    fn handle_quick_connect(&mut self) {
        let query = self.search_query.trim().to_string();
        if query.is_empty() {
            return;
        }

        if let Some(matched) = self
            .hosts
            .iter()
            .find(|h| h.label.eq_ignore_ascii_case(&query))
            .map(|h| h.id.clone())
        {
            self.open_host_tab(&matched);
            return;
        }

        match parse_quick_connect(&query) {
            Some(target) => match target.protocol {
                None | Some(QuickConnectProtocol::Ssh) => {
                    self.open_quick_ssh_or_mosh_tab(
                        target.host,
                        target.port,
                        target.username,
                        false,
                    );
                }
                Some(QuickConnectProtocol::Telnet) => {
                    self.open_quick_telnet_tab(target.host, target.port, target.username);
                }
                Some(QuickConnectProtocol::Mosh) => {
                    self.open_quick_ssh_or_mosh_tab(
                        target.host,
                        target.port,
                        target.username,
                        true,
                    );
                }
            },
            None => self.set_toast(
                ToastTone::Warning,
                "Enter a host label or valid `ssh user@hostname` target",
            ),
        }
    }

    fn close_session_tab(&mut self, tab_id: u64) -> Task<Message> {
        let mut close_win_task = Task::none();
        if let Some(pos) = self.sessions.iter().position(|t| t.id == tab_id) {
            let mut tab = self.sessions.remove(pos);
            let owner_window = tab.owner_window;
            for (_, pane) in tab.panes.iter_mut() {
                if let Ok(mut mgr) = self.autopilot.lock() {
                    mgr.disable(pane.id);
                }
                if let Some(share) = self.active_shares.remove(&pane.id) {
                    let _ = share.out_tx.send(ShareHostOutbound::Stop);
                    if let Ok(Some(tok)) = self.store.get_sync_token() {
                        let srv = share.server_url;
                        let sid = share.share_id;
                        tokio::spawn(async move {
                            let _ = stop_terminal_share(&srv, tok.as_str(), &sid).await;
                        });
                    }
                }
                if let Some(tx) = &pane.cmd_tx {
                    let _ = tx.send(SessionCommand::Close);
                }
                if let Some(mut logger) = pane.logger.take() {
                    let _ = logger.finish(&self.store);
                }
            }
            if let Ok(profiles) = self.store.list_browser_profiles() {
                self.browser_profiles = profiles;
            }
            self.refresh_session_logs();
            if self
                .renaming_tab
                .as_ref()
                .is_some_and(|(id, _)| *id == tab_id)
            {
                self.renaming_tab = None;
            }
            if let Some(win_id) = owner_window {
                close_win_task = self.reconcile_detached_window_after_removal(win_id, Some(tab_id));
            } else if self.active_tab == ActiveTab::Session(tab_id) {
                self.active_tab = self
                    .sessions
                    .iter()
                    .rev()
                    .find(|t| t.owner_window.is_none())
                    .map(|t| ActiveTab::Session(t.id))
                    .unwrap_or(ActiveTab::Vaults);
            }
            self.sync_ai_chat_context();
        }
        close_win_task
    }

    fn reconcile_detached_window_after_removal(
        &mut self,
        win_id: window::Id,
        removed_tab_id: Option<u64>,
    ) -> Task<Message> {
        let next_tab_id = self
            .sessions
            .iter()
            .rev()
            .find(|t| t.owner_window == Some(win_id))
            .map(|t| t.id);
        match next_tab_id {
            Some(next_id) => {
                if let Some(dw) = self
                    .detached_windows
                    .iter_mut()
                    .find(|w| w.window_id == win_id)
                {
                    if removed_tab_id.is_none() || Some(dw.active_session_id) == removed_tab_id {
                        dw.active_session_id = next_id;
                    }
                }
                Task::none()
            }
            None => {
                self.detached_windows.retain(|w| w.window_id != win_id);
                window::close(win_id)
            }
        }
    }

    pub fn rename_session_tab(&mut self, tab_id: u64, raw_title: &str) {
        let trimmed: String = raw_title.trim().chars().take(60).collect();
        if let Some(tab) = self.sessions.iter_mut().find(|t| t.id == tab_id) {
            tab.custom_title = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            };
            tab.sync_title();
        }
    }

    fn duplicate_session_tab(&mut self, tab_id: u64) {
        let Some((target, owner_window)) =
            self.sessions.iter().find(|t| t.id == tab_id).and_then(|t| {
                t.panes
                    .get(t.focused_pane)
                    .map(|p| (p.target.clone(), t.owner_window))
            })
        else {
            return;
        };
        let prev_len = self.sessions.len();
        match target {
            SessionTarget::SavedHost(host_id) => self.open_host_tab(&host_id),
            SessionTarget::QuickSsh {
                host,
                port,
                username,
            } => self.open_quick_ssh_or_mosh_tab(host, port, username, false),
            SessionTarget::QuickMosh {
                host,
                port,
                username,
            } => self.open_quick_ssh_or_mosh_tab(host, port, username, true),
            SessionTarget::QuickTelnet {
                host,
                port,
                username,
            } => self.open_quick_telnet_tab(host, port, username),
            SessionTarget::Serial(cfg) => {
                self.open_serial_tab(cfg);
            }
            SessionTarget::Local => self.open_local_tab_in_window(owner_window),
        }
        if owner_window.is_some() && self.sessions.len() > prev_len {
            if let Some(new_tab) = self.sessions.last_mut() {
                new_tab.owner_window = owner_window;
                let new_id = new_tab.id;
                if let Some(win_id) = owner_window {
                    if let Some(dw) = self
                        .detached_windows
                        .iter_mut()
                        .find(|w| w.window_id == win_id)
                    {
                        dw.active_session_id = new_id;
                    }
                }
            }
            self.active_tab = self
                .sessions
                .iter()
                .rev()
                .find(|t| t.owner_window.is_none())
                .map(|t| ActiveTab::Session(t.id))
                .unwrap_or(ActiveTab::Vaults);
        }
    }

    fn reconnect_session_tab(&mut self, tab_id: u64) {
        let Some(pane_id) = self
            .sessions
            .iter()
            .find(|t| t.id == tab_id)
            .and_then(|t| t.panes.get(t.focused_pane))
            .map(|p| p.id)
        else {
            return;
        };
        self.reconnect_pane(tab_id, pane_id);
    }

    fn window_closable_tabs(&self, owner_win: Option<window::Id>) -> Vec<ActiveTab> {
        if owner_win.is_some() {
            return self
                .sessions
                .iter()
                .filter(|t| t.owner_window == owner_win)
                .map(|t| ActiveTab::Session(t.id))
                .collect();
        }
        let mut tabs: Vec<ActiveTab> = self
            .sessions
            .iter()
            .filter(|t| t.owner_window.is_none())
            .map(|t| ActiveTab::Session(t.id))
            .collect();
        tabs.extend(self.open_log_tabs.iter().map(|t| ActiveTab::Log(t.id)));
        tabs.extend(self.remote_tabs.iter().map(|t| ActiveTab::Remote(t.id)));
        tabs.extend(self.browser.tabs.iter().map(|t| ActiveTab::Browser(t.id)));
        tabs
    }

    fn close_active_tab_entry(&mut self, tab: ActiveTab) -> Task<Message> {
        match tab {
            ActiveTab::Session(id) => self.close_session_tab(id),
            ActiveTab::Log(id) => self.update(Message::CloseLogTab(id)),
            ActiveTab::Remote(id) => self.update(Message::CloseRemoteTab(id)),
            ActiveTab::Browser(id) => self.handle_browser_message(Message::BrowserCloseTab(id)),
            ActiveTab::Vaults | ActiveTab::Sftp | ActiveTab::Settings => Task::none(),
        }
    }

    fn close_other_tabs(
        &mut self,
        keep: ActiveTab,
        owner_win: Option<window::Id>,
    ) -> Task<Message> {
        let to_close: Vec<ActiveTab> = self
            .window_closable_tabs(owner_win)
            .into_iter()
            .filter(|t| *t != keep)
            .collect();
        let mut tasks = Vec::new();
        for t in to_close {
            tasks.push(self.close_active_tab_entry(t));
        }
        Task::batch(tasks)
    }

    fn close_tabs_to_right(
        &mut self,
        anchor: ActiveTab,
        owner_win: Option<window::Id>,
    ) -> Task<Message> {
        let tabs = self.window_closable_tabs(owner_win);
        let Some(pos) = tabs.iter().position(|t| *t == anchor) else {
            return Task::none();
        };
        let to_close: Vec<ActiveTab> = tabs.into_iter().skip(pos + 1).collect();
        let mut tasks = Vec::new();
        for t in to_close {
            tasks.push(self.close_active_tab_entry(t));
        }
        Task::batch(tasks)
    }

    pub fn reorder_session_tab(&mut self, source_id: u64, target_id: u64) {
        if source_id == target_id {
            return;
        }
        let Some(src_idx) = self.sessions.iter().position(|t| t.id == source_id) else {
            return;
        };
        let Some(dst_idx) = self.sessions.iter().position(|t| t.id == target_id) else {
            return;
        };
        if self.sessions[src_idx].owner_window != self.sessions[dst_idx].owner_window {
            return;
        }
        let tab = self.sessions.remove(src_idx);
        let insert_idx = dst_idx.min(self.sessions.len());
        self.sessions.insert(insert_idx, tab);
    }

    pub fn reorder_session_tab_relative(&mut self, source_id: u64, target_id: u64, after: bool) {
        if source_id == target_id {
            return;
        }
        let Some(src_idx) = self.sessions.iter().position(|t| t.id == source_id) else {
            return;
        };
        let Some(dst_idx) = self.sessions.iter().position(|t| t.id == target_id) else {
            return;
        };
        if self.sessions[src_idx].owner_window != self.sessions[dst_idx].owner_window {
            return;
        }
        let tab = self.sessions.remove(src_idx);
        let Some(new_dst_idx) = self.sessions.iter().position(|t| t.id == target_id) else {
            self.sessions.push(tab);
            return;
        };
        let insert_idx = if after { new_dst_idx + 1 } else { new_dst_idx };
        self.sessions
            .insert(insert_idx.min(self.sessions.len()), tab);
    }

    fn active_session_for_window(&self, win_id: window::Id) -> Option<u64> {
        if let Some(dw) = self.detached_windows.iter().find(|w| w.window_id == win_id) {
            return Some(dw.active_session_id);
        }
        if self.main_window_id.is_none() || self.main_window_id == Some(win_id) {
            return match self.active_tab {
                ActiveTab::Session(id) => Some(id),
                _ => None,
            };
        }
        None
    }

    fn close_pane_in_tab(&mut self, tab_id: u64, closing: pane_grid::Pane) -> Task<Message> {
        let mut remove_tab = false;
        let mut finalized_any = false;
        if let Some(tab) = self.sessions.iter_mut().find(|t| t.id == tab_id) {
            if tab.panes.len() <= 1 {
                remove_tab = true;
            } else {
                if let Some(pane) = tab.panes.get_mut(closing) {
                    if let Ok(mut mgr) = self.autopilot.lock() {
                        mgr.disable(pane.id);
                    }
                    if let Some(share) = self.active_shares.remove(&pane.id) {
                        let _ = share.out_tx.send(ShareHostOutbound::Stop);
                        if let Ok(Some(tok)) = self.store.get_sync_token() {
                            let srv = share.server_url;
                            let sid = share.share_id;
                            tokio::spawn(async move {
                                let _ = stop_terminal_share(&srv, tok.as_str(), &sid).await;
                            });
                        }
                    }
                    if let Some(tx) = &pane.cmd_tx {
                        let _ = tx.send(SessionCommand::Close);
                    }
                    if let Some(mut logger) = pane.logger.take() {
                        let _ = logger.finish(&self.store);
                        finalized_any = true;
                    }
                }
                if let Some((_, sibling)) = tab.panes.close(closing) {
                    if tab.focused_pane == closing {
                        tab.focused_pane = sibling;
                    }
                    tab.sync_title();
                }
            }
        }
        if remove_tab {
            return self.close_session_tab(tab_id);
        }
        if finalized_any {
            if let Ok(profiles) = self.store.list_browser_profiles() {
                self.browser_profiles = profiles;
            }
            self.refresh_session_logs();
        }
        self.sync_ai_chat_context();
        Task::none()
    }

    pub fn merge_session_tab_into_split(
        &mut self,
        source_tab_id: u64,
        target_tab_id: u64,
        target_pane: pane_grid::Pane,
        zone: SplitDropZone,
    ) -> Task<Message> {
        if source_tab_id == target_tab_id {
            return Task::none();
        }
        let Some(src_idx) = self.sessions.iter().position(|t| t.id == source_tab_id) else {
            return Task::none();
        };
        if !self.sessions.iter().any(|t| t.id == target_tab_id) {
            return Task::none();
        }
        let source_tab = self.sessions.remove(src_idx);
        let src_owner = source_tab.owner_window;
        let source_panes: Vec<PaneSession> = source_tab.panes.panes.into_values().collect();
        if source_panes.is_empty() {
            return Task::none();
        }
        let axis = match zone {
            SplitDropZone::Left | SplitDropZone::Right => Axis::Vertical,
            SplitDropZone::Top | SplitDropZone::Bottom => Axis::Horizontal,
        };
        let swap_first = matches!(zone, SplitDropZone::Left | SplitDropZone::Top);
        let target_owner = {
            let Some(target_tab) = self.sessions.iter_mut().find(|t| t.id == target_tab_id) else {
                return Task::none();
            };
            let mut anchor_pane = if target_tab.panes.get(target_pane).is_some() {
                target_pane
            } else {
                target_tab.focused_pane
            };
            let mut last_new = anchor_pane;
            for (idx, pane_session) in source_panes.into_iter().enumerate() {
                let split_axis = if idx == 0 { axis } else { Axis::Vertical };
                if let Some((new_pane, _)) =
                    target_tab
                        .panes
                        .split(split_axis, anchor_pane, pane_session)
                {
                    if idx == 0 && swap_first {
                        target_tab.panes.swap(anchor_pane, new_pane);
                    }
                    anchor_pane = new_pane;
                    last_new = new_pane;
                }
            }
            target_tab.focused_pane = last_new;
            target_tab.sync_title();
            target_tab.owner_window
        };
        if let Some(win_id) = target_owner {
            if let Some(dw) = self
                .detached_windows
                .iter_mut()
                .find(|w| w.window_id == win_id)
            {
                dw.active_session_id = target_tab_id;
            }
        } else {
            self.active_tab = ActiveTab::Session(target_tab_id);
        }
        let close_task = if let Some(src_win) = src_owner {
            self.reconcile_detached_window_after_removal(src_win, Some(source_tab_id))
        } else {
            Task::none()
        };
        self.sync_ai_chat_context();
        close_task
    }

    pub fn detach_pane_to_new_tab(&mut self, tab_id: u64, pane: pane_grid::Pane) {
        let Some(pos) = self.sessions.iter().position(|t| t.id == tab_id) else {
            return;
        };
        if self.sessions[pos].panes.len() <= 1 {
            return;
        }
        let (extracted, owner_window) = {
            let tab = &mut self.sessions[pos];
            let owner = tab.owner_window;
            let Some((pane_session, sibling)) = tab.panes.close(pane) else {
                return;
            };
            if tab.focused_pane == pane {
                tab.focused_pane = sibling;
            }
            tab.sync_title();
            (pane_session, owner)
        };
        let new_tab_id = self.next_tab_id;
        self.next_tab_id += 1;
        let title = extracted.title.clone();
        let (panes, focused_pane) = pane_grid::State::new(extracted);
        let insert_idx = (pos + 1).min(self.sessions.len());
        self.sessions.insert(
            insert_idx,
            SessionTab {
                id: new_tab_id,
                title,
                custom_title: None,
                owner_window,
                panes,
                focused_pane,
            },
        );
        if let Some(win_id) = owner_window {
            if let Some(dw) = self
                .detached_windows
                .iter_mut()
                .find(|w| w.window_id == win_id)
            {
                dw.active_session_id = new_tab_id;
            }
        } else {
            self.active_tab = ActiveTab::Session(new_tab_id);
        }
        self.sync_ai_chat_context();
    }

    pub fn detach_session_tab_to_new_window(&mut self, tab_id: u64) -> Task<Message> {
        if !self.sessions.iter().any(|t| t.id == tab_id) {
            return Task::none();
        }
        let (window_id, open_task) =
            open_one_bar_window(Size::new(1120.0, 720.0), Size::new(640.0, 420.0));
        let origin_win = {
            let tab = self
                .sessions
                .iter_mut()
                .find(|t| t.id == tab_id)
                .expect("checked");
            let origin = tab.owner_window;
            tab.owner_window = Some(window_id);
            origin
        };
        self.detached_windows.push(DetachedTerminalWindow {
            window_id,
            active_session_id: tab_id,
            width: 1120.0,
            height: 720.0,
        });
        let close_origin_task = if let Some(src_win) = origin_win {
            self.reconcile_detached_window_after_removal(src_win, Some(tab_id))
        } else {
            if self.active_tab == ActiveTab::Session(tab_id) {
                self.active_tab = self
                    .sessions
                    .iter()
                    .rev()
                    .find(|t| t.owner_window.is_none())
                    .map(|t| ActiveTab::Session(t.id))
                    .unwrap_or(ActiveTab::Vaults);
            }
            Task::none()
        };
        self.sync_ai_chat_context();
        Task::batch([open_task.discard(), close_origin_task])
    }

    pub fn move_session_tab_to_window(
        &mut self,
        tab_id: u64,
        target_window: Option<window::Id>,
    ) -> Task<Message> {
        let Some(origin_win) = self.sessions.iter_mut().find(|t| t.id == tab_id).map(|t| {
            let prev = t.owner_window;
            t.owner_window = target_window;
            prev
        }) else {
            return Task::none();
        };
        if origin_win == target_window {
            return Task::none();
        }
        let close_origin_task = if let Some(src_win) = origin_win {
            self.reconcile_detached_window_after_removal(src_win, Some(tab_id))
        } else {
            if self.active_tab == ActiveTab::Session(tab_id) {
                self.active_tab = self
                    .sessions
                    .iter()
                    .rev()
                    .find(|t| t.owner_window.is_none())
                    .map(|t| ActiveTab::Session(t.id))
                    .unwrap_or(ActiveTab::Vaults);
            }
            Task::none()
        };
        let focus_target = if let Some(dst_win) = target_window {
            if let Some(dw) = self
                .detached_windows
                .iter_mut()
                .find(|w| w.window_id == dst_win)
            {
                dw.active_session_id = tab_id;
            }
            window::gain_focus(dst_win)
        } else {
            self.active_tab = ActiveTab::Session(tab_id);
            if let Some(main_id) = self.main_window_id {
                window::gain_focus(main_id)
            } else {
                Task::none()
            }
        };
        self.sync_ai_chat_context();
        Task::batch([close_origin_task, focus_target])
    }

    fn handle_terminal_message(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::SplitActiveSession(axis) => {
                if let ActiveTab::Session(tab_id) = self.active_tab {
                    if let Some(focused) = self
                        .sessions
                        .iter()
                        .find(|t| t.id == tab_id)
                        .map(|t| t.focused_pane)
                    {
                        self.split_tab_with_target(tab_id, focused, axis, None);
                    }
                }
            }
            Message::OpenSplitTargetMenu(tab_id, pane, axis) => {
                self.context_menu = None;
                self.split_menu = Some((tab_id, pane, axis));
                self.split_menu_search.clear();
            }
            Message::CloseSplitTargetMenu => {
                self.split_menu = None;
            }
            Message::SplitTargetSearchChanged(q) => {
                self.terminal_keyboard_focused = false;
                self.split_menu_search = q;
            }
            Message::SplitWithDuplicate => {
                if let Some((tab_id, pane, axis)) = self.split_menu.take() {
                    self.split_tab_with_target(tab_id, pane, axis, None);
                }
            }
            Message::SplitWithLocal => {
                if let Some((tab_id, pane, axis)) = self.split_menu.take() {
                    self.split_tab_with_target(tab_id, pane, axis, Some(SessionTarget::Local));
                }
            }
            Message::SplitWithHost(host_id) => {
                if let Some((tab_id, pane, axis)) = self.split_menu.take() {
                    self.split_tab_with_target(
                        tab_id,
                        pane,
                        axis,
                        Some(SessionTarget::SavedHost(host_id)),
                    );
                }
            }
            Message::DrawerSnippetSearchChanged(q) => {
                self.terminal_keyboard_focused = false;
                self.drawer_snippet_search = q;
            }
            Message::DuplicateFocusedSession => {
                if let ActiveTab::Session(tab_id) = self.active_tab {
                    let target = self
                        .sessions
                        .iter()
                        .find(|t| t.id == tab_id)
                        .and_then(|t| t.panes.get(t.focused_pane))
                        .map(|p| p.target.clone());
                    match target {
                        Some(SessionTarget::SavedHost(host_id)) => self.open_host_tab(&host_id),
                        Some(SessionTarget::QuickSsh {
                            host,
                            port,
                            username,
                        }) => self.open_quick_ssh_or_mosh_tab(host, port, username, false),
                        Some(SessionTarget::QuickMosh {
                            host,
                            port,
                            username,
                        }) => self.open_quick_ssh_or_mosh_tab(host, port, username, true),
                        Some(SessionTarget::QuickTelnet {
                            host,
                            port,
                            username,
                        }) => self.open_quick_telnet_tab(host, port, username),
                        Some(SessionTarget::Serial(cfg)) => {
                            self.open_serial_tab(cfg);
                        }
                        _ => self.open_local_tab(),
                    }
                }
            }
            Message::SaveQuickConnectHost => {
                if let ActiveTab::Session(tab_id) = self.active_tab {
                    let target = self
                        .sessions
                        .iter()
                        .find(|t| t.id == tab_id)
                        .and_then(|t| t.panes.get(t.focused_pane))
                        .map(|p| p.target.clone());
                    let mut draft = HostDraft::empty(None);
                    match target {
                        Some(SessionTarget::QuickSsh {
                            host,
                            port,
                            username,
                        }) => {
                            draft.label = host.clone();
                            draft.address = host;
                            draft.port = port.to_string();
                            draft.username = username.unwrap_or_default();
                        }
                        Some(SessionTarget::QuickMosh {
                            host,
                            port,
                            username,
                        }) => {
                            draft.label = host.clone();
                            draft.address = host;
                            draft.port = port.to_string();
                            draft.username = username.unwrap_or_default();
                            draft.mosh_enabled = true;
                        }
                        Some(SessionTarget::QuickTelnet {
                            host,
                            port,
                            username,
                        }) => {
                            draft.label = host.clone();
                            draft.address = host;
                            draft.telnet_enabled = true;
                            draft.telnet_port = port.to_string();
                            draft.telnet_username = username.unwrap_or_default();
                        }
                        _ => return Task::none(),
                    }
                    self.active_tab = ActiveTab::Vaults;
                    self.active_section = VaultSection::Hosts;
                    self.drawer = Some(DrawerState::Host(Box::new(draft)));
                }
            }
            Message::EditFailedHost(host_id) => {
                if let Some(host) = self.hosts.iter().find(|h| h.id == host_id).cloned() {
                    self.active_tab = ActiveTab::Vaults;
                    self.active_section = VaultSection::Hosts;
                    self.selected_host_id = Some(host_id);
                    self.drawer = Some(DrawerState::Host(Box::new(HostDraft::from_host(&host))));
                }
            }
            Message::ClearTerminalPane(tab_id, pane) => {
                self.update_grid_pane(tab_id, pane, |session| {
                    session.engine.feed(b"\x1b[2J\x1b[H");
                    session.snapshot = session.engine.snapshot();
                    session.cache.clear();
                });
            }
            Message::CursorBlinkTick => {
                self.cursor_blink_on = !self.cursor_blink_on;
                if let ActiveTab::Session(tab_id) = self.active_tab {
                    if let Some(tab) = self.sessions.iter_mut().find(|t| t.id == tab_id) {
                        let focused = tab.focused_pane;
                        if let Some(pane) = tab.panes.get_mut(focused) {
                            pane.cache.clear();
                        }
                    }
                }
            }
            Message::CloseActivePane => {
                if let ActiveTab::Session(tab_id) = self.active_tab {
                    if let Some(closing) = self
                        .sessions
                        .iter()
                        .find(|t| t.id == tab_id)
                        .map(|t| t.focused_pane)
                    {
                        return self.close_pane_in_tab(tab_id, closing);
                    }
                }
            }
            Message::PaneSplitTarget(tab_id, pane, axis) => {
                if let Some(tab) = self.sessions.iter_mut().find(|t| t.id == tab_id) {
                    tab.focused_pane = pane;
                }
                self.split_tab_with_target(tab_id, pane, axis, None);
            }
            Message::PaneCloseTarget(tab_id, pane) => {
                return self.close_pane_in_tab(tab_id, pane);
            }
            Message::SelectTerminalDrawerTab(drawer_tab) => {
                self.terminal_drawer_open = true;
                self.terminal_drawer_tab = drawer_tab;
                if drawer_tab == TerminalDrawerTab::Metrics {
                    if let ActiveTab::Session(tab_id) = self.active_tab {
                        if let Some(pane_id) = self
                            .sessions
                            .iter()
                            .find(|t| t.id == tab_id)
                            .and_then(|t| t.panes.get(t.focused_pane))
                            .map(|p| p.id)
                        {
                            self.request_pane_metrics(tab_id, pane_id);
                        }
                    }
                }
            }
            Message::InsertCommandInActivePane(cmd) => {
                if self.write_to_focused_terminal(cmd.as_bytes()) {
                    self.set_toast(ToastTone::Success, "Inserted command into active terminal");
                } else {
                    self.set_toast(
                        ToastTone::Warning,
                        "Open a connected terminal session first",
                    );
                }
            }
            Message::ReconnectPane(tab_id, pane_id) => {
                self.reconnect_pane(tab_id, pane_id);
            }
            Message::PaneClicked(tab_id, pane) => {
                self.split_menu = None;
                if let Some(tab) = self.sessions.iter_mut().find(|t| t.id == tab_id) {
                    tab.focused_pane = pane;
                }
            }
            Message::PaneDragged(tab_id, drag) => {
                if let Some(tab) = self.sessions.iter_mut().find(|t| t.id == tab_id) {
                    if let pane_grid::DragEvent::Dropped { pane, target } = drag {
                        tab.panes.drop(pane, target);
                    }
                }
            }
            Message::PaneResized(tab_id, resize) => {
                if let Some(tab) = self.sessions.iter_mut().find(|t| t.id == tab_id) {
                    tab.panes.resize(resize.split, resize.ratio);
                }
            }
            Message::Terminal(tab_id, term_msg) => {
                return self.handle_terminal_canvas_msg(tab_id, term_msg);
            }
            Message::ClipboardRead(tab_id, pane, maybe_text) => {
                if let Some(text) = maybe_text.filter(|s| !s.is_empty()) {
                    self.dispatch_terminal_bytes(tab_id, pane, text.as_bytes());
                }
            }
            Message::TogglePaneFind(tab_id, pane) => {
                self.update_grid_pane(tab_id, pane, |session| {
                    session.find.open = !session.find.open;
                    if !session.find.open {
                        session.find.matches.clear();
                        session.find.current_index = None;
                        session.find.error = None;
                    } else {
                        recompute_pane_find(session, true);
                    }
                    session.cache.clear();
                });
            }
            Message::ClosePaneFind(tab_id, pane) => {
                self.terminal_keyboard_focused = true;
                self.update_grid_pane(tab_id, pane, |session| {
                    session.find.open = false;
                    session.find.matches.clear();
                    session.find.current_index = None;
                    session.find.error = None;
                    session.cache.clear();
                });
                return unfocus_all_inputs();
            }
            Message::PaneFindQueryChanged(tab_id, pane, query) => {
                self.terminal_keyboard_focused = false;
                self.update_grid_pane(tab_id, pane, |session| {
                    session.find.query = query;
                    recompute_pane_find(session, true);
                });
            }
            Message::PaneFindToggleCase(tab_id, pane) => {
                self.update_grid_pane(tab_id, pane, |session| {
                    session.find.case_sensitive = !session.find.case_sensitive;
                    recompute_pane_find(session, true);
                });
            }
            Message::PaneFindToggleWholeWord(tab_id, pane) => {
                self.update_grid_pane(tab_id, pane, |session| {
                    session.find.whole_word = !session.find.whole_word;
                    recompute_pane_find(session, true);
                });
            }
            Message::PaneFindToggleRegex(tab_id, pane) => {
                self.update_grid_pane(tab_id, pane, |session| {
                    session.find.regex = !session.find.regex;
                    recompute_pane_find(session, true);
                });
            }
            Message::PaneFindNext(tab_id, pane) => {
                self.update_grid_pane(tab_id, pane, |session| step_pane_find(session, 1));
            }
            Message::PaneFindPrev(tab_id, pane) => {
                self.update_grid_pane(tab_id, pane, |session| step_pane_find(session, -1));
            }
            _ => {}
        }
        Task::none()
    }

    fn split_tab_with_target(
        &mut self,
        tab_id: u64,
        base_pane: pane_grid::Pane,
        axis: Axis,
        explicit_target: Option<SessionTarget>,
    ) {
        let resolved_target = explicit_target.or_else(|| {
            self.sessions
                .iter()
                .find(|t| t.id == tab_id)
                .and_then(|t| t.panes.get(base_pane))
                .map(|p| p.target.clone())
        });

        let new_pane_id = self.next_pane_id;
        self.next_pane_id += 1;

        enum SplitLaunch {
            Local,
            Ssh(
                Vec<HopLaunchSpec>,
                Box<SshInteractiveConfig>,
                Option<String>,
                Option<String>,
            ),
            Mosh(
                Vec<HopLaunchSpec>,
                Box<SshInteractiveConfig>,
                Option<String>,
                Option<String>,
            ),
            Telnet(TelnetConfig, Option<ProxyConfig>),
        }

        let (new_pane, launch) = match resolved_target {
            Some(SessionTarget::SavedHost(host_id)) => {
                let host_rec = self.hosts.iter().find(|h| h.id == host_id).cloned();
                let title = host_rec
                    .as_ref()
                    .map(|h| h.label.clone())
                    .unwrap_or_else(|| host_id.clone());
                if host_rec.as_ref().is_some_and(|h| h.telnet_enabled) {
                    match self.build_saved_host_telnet_config(&host_id, TermSize::default()) {
                        Ok((cfg, proxy)) => {
                            let mut pane = PaneSession::new(
                                new_pane_id,
                                title,
                                SessionTarget::SavedHost(host_id),
                                PaneStatus::Connecting(ConnectionProgress {
                                    step: ConnectionStep::Connecting,
                                    message: format!(
                                        "Connecting to Telnet {}:{}…",
                                        cfg.host, cfg.port
                                    ),
                                }),
                            );
                            pane.backspace = host_rec
                                .as_ref()
                                .map(|h| h.backspace)
                                .unwrap_or(BackspaceMode::Default);
                            (pane, SplitLaunch::Telnet(cfg, proxy))
                        }
                        Err(err) => {
                            self.set_toast(ToastTone::Danger, err.to_string());
                            return;
                        }
                    }
                } else {
                    let is_mosh = host_rec.as_ref().is_some_and(|h| h.mosh_enabled);
                    match self.build_saved_host_ssh_plan(&host_id, TermSize::default()) {
                        Ok((jumps, config, key_id)) => {
                            let mut pane = PaneSession::new(
                                new_pane_id,
                                title,
                                SessionTarget::SavedHost(host_id.clone()),
                                PaneStatus::Connecting(ConnectionProgress {
                                    step: ConnectionStep::Connecting,
                                    message: if is_mosh {
                                        format!(
                                            "Bootstrapping Mosh via SSH on {}:{}…",
                                            config.connection.host, config.connection.port
                                        )
                                    } else {
                                        format!(
                                            "Connecting to {}:{}",
                                            config.connection.host, config.connection.port
                                        )
                                    },
                                }),
                            );
                            pane.startup_snippet_id =
                                host_rec.as_ref().and_then(|h| h.startup_snippet_id.clone());
                            pane.backspace = host_rec
                                .as_ref()
                                .map(|h| h.backspace)
                                .unwrap_or(BackspaceMode::Default);
                            let launch = if is_mosh {
                                SplitLaunch::Mosh(jumps, Box::new(config), Some(host_id), key_id)
                            } else {
                                SplitLaunch::Ssh(jumps, Box::new(config), Some(host_id), key_id)
                            };
                            (pane, launch)
                        }
                        Err(err) => {
                            self.set_toast(ToastTone::Danger, err.to_string());
                            return;
                        }
                    }
                }
            }
            Some(SessionTarget::QuickSsh {
                host,
                port,
                username,
            }) => {
                let title = match &username {
                    Some(u) => format!("{u}@{host}"),
                    None => host.clone(),
                };
                let pane = PaneSession::new(
                    new_pane_id,
                    title,
                    SessionTarget::QuickSsh {
                        host: host.clone(),
                        port,
                        username: username.clone(),
                    },
                    PaneStatus::Connecting(ConnectionProgress {
                        step: ConnectionStep::Connecting,
                        message: format!("Connecting to {host}:{port}…"),
                    }),
                );
                let known_hosts = self.store.find_known_hosts(&host, port).unwrap_or_default();
                let cfg = SshInteractiveConfig {
                    connection: ResolvedConnection {
                        host,
                        port,
                        username,
                        identity_id: None,
                        key_id: None,
                        theme: None,
                        host_id: String::new(),
                        jump_host_id: None,
                        agent_forwarding: false,
                        startup_snippet_id: None,
                        backspace: BackspaceMode::Default,
                        mosh_enabled: false,
                        telnet_enabled: false,
                        telnet_port: None,
                        telnet_username: None,
                        proxy_type: None,
                        proxy_host: None,
                        proxy_port: None,
                        proxy_username: None,
                    },
                    secrets: ResolvedSecrets::default(),
                    known_hosts,
                    keepalive_seconds: self.settings.keepalive_seconds,
                    timeout_seconds: self.settings.connect_timeout_seconds,
                    term_size: pane.last_size,
                    channel_capacity: 256,
                    progress_tx: None,
                    agent: Some(self.build_vault_ssh_agent()),
                };
                (
                    pane,
                    SplitLaunch::Ssh(Vec::new(), Box::new(cfg), None, None),
                )
            }
            Some(SessionTarget::QuickMosh {
                host,
                port,
                username,
            }) => {
                let title = match &username {
                    Some(u) => format!("mosh {u}@{host}"),
                    None => format!("mosh {host}"),
                };
                let pane = PaneSession::new(
                    new_pane_id,
                    title,
                    SessionTarget::QuickMosh {
                        host: host.clone(),
                        port,
                        username: username.clone(),
                    },
                    PaneStatus::Connecting(ConnectionProgress {
                        step: ConnectionStep::Connecting,
                        message: format!("Bootstrapping Mosh via SSH on {host}:{port}…"),
                    }),
                );
                let known_hosts = self.store.find_known_hosts(&host, port).unwrap_or_default();
                let cfg = SshInteractiveConfig {
                    connection: ResolvedConnection {
                        host,
                        port,
                        username,
                        identity_id: None,
                        key_id: None,
                        theme: None,
                        host_id: String::new(),
                        jump_host_id: None,
                        agent_forwarding: false,
                        startup_snippet_id: None,
                        backspace: BackspaceMode::Default,
                        mosh_enabled: true,
                        telnet_enabled: false,
                        telnet_port: None,
                        telnet_username: None,
                        proxy_type: None,
                        proxy_host: None,
                        proxy_port: None,
                        proxy_username: None,
                    },
                    secrets: ResolvedSecrets::default(),
                    known_hosts,
                    keepalive_seconds: self.settings.keepalive_seconds,
                    timeout_seconds: self.settings.connect_timeout_seconds,
                    term_size: pane.last_size,
                    channel_capacity: 256,
                    progress_tx: None,
                    agent: Some(self.build_vault_ssh_agent()),
                };
                (
                    pane,
                    SplitLaunch::Mosh(Vec::new(), Box::new(cfg), None, None),
                )
            }
            Some(SessionTarget::QuickTelnet {
                host,
                port,
                username,
            }) => {
                let title = format!("telnet {host}:{port}");
                let pane = PaneSession::new(
                    new_pane_id,
                    title,
                    SessionTarget::QuickTelnet {
                        host: host.clone(),
                        port,
                        username: username.clone(),
                    },
                    PaneStatus::Connecting(ConnectionProgress {
                        step: ConnectionStep::Connecting,
                        message: format!("Connecting to Telnet {host}:{port}…"),
                    }),
                );
                let cfg = TelnetConfig {
                    host,
                    port,
                    username,
                    password: None,
                    timeout_seconds: self.settings.connect_timeout_seconds,
                    startup_command: None,
                    size: pane.last_size,
                    channel_capacity: 256,
                };
                (pane, SplitLaunch::Telnet(cfg, None))
            }
            _ => {
                let pane = PaneSession::new(
                    new_pane_id,
                    "Local terminal".to_string(),
                    SessionTarget::Local,
                    PaneStatus::Connected,
                );
                (pane, SplitLaunch::Local)
            }
        };

        let pane_size = new_pane.last_size;
        let mut did_split = false;
        if let Some(tab) = self.sessions.iter_mut().find(|t| t.id == tab_id) {
            if let Some((created, _)) = tab.panes.split(axis, base_pane, new_pane) {
                tab.focused_pane = created;
                tab.sync_title();
                did_split = true;
                match launch {
                    SplitLaunch::Ssh(jumps, config, host_id, key_id) => {
                        self.bridge.spawn_ssh(
                            Arc::clone(&self.store),
                            tab_id,
                            new_pane_id,
                            jumps,
                            *config,
                            host_id,
                            key_id,
                        );
                    }
                    SplitLaunch::Mosh(jumps, config, host_id, key_id) => {
                        self.bridge.spawn_mosh(
                            Arc::clone(&self.store),
                            tab_id,
                            new_pane_id,
                            jumps,
                            *config,
                            host_id,
                            key_id,
                        );
                    }
                    SplitLaunch::Telnet(cfg, proxy) => {
                        self.bridge.spawn_telnet(tab_id, new_pane_id, cfg, proxy);
                    }
                    SplitLaunch::Local => {
                        self.bridge.spawn_local_pty(tab_id, new_pane_id, pane_size);
                    }
                }
            }
        }
        if did_split {
            self.sync_ai_chat_context();
        }
    }

    fn reconnect_pane(&mut self, tab_id: u64, pane_id: u64) {
        let mut stale_logger = None;
        self.update_pane_session(tab_id, pane_id, |pane| {
            stale_logger = pane.logger.take();
        });
        if let Some(mut logger) = stale_logger {
            let _ = logger.finish(&self.store);
            if let Ok(profiles) = self.store.list_browser_profiles() {
                self.browser_profiles = profiles;
            }
            self.refresh_session_logs();
        }

        let Some(target) = self
            .sessions
            .iter()
            .find(|t| t.id == tab_id)
            .and_then(|t| t.panes.iter().find(|(_, p)| p.id == pane_id))
            .map(|(_, p)| (p.target.clone(), p.last_size))
        else {
            return;
        };

        let (session_target, last_size) = target;
        match session_target {
            SessionTarget::Local => {
                self.update_pane_session(tab_id, pane_id, |pane| {
                    pane.status = PaneStatus::Connected;
                    pane.cmd_tx = None;
                });
                self.bridge.spawn_local_pty(tab_id, pane_id, last_size);
            }
            SessionTarget::SavedHost(host_id) => {
                let host_rec = self.hosts.iter().find(|h| h.id == host_id).cloned();
                let backspace = host_rec
                    .as_ref()
                    .map(|h| h.backspace)
                    .unwrap_or(BackspaceMode::Default);
                if host_rec.as_ref().is_some_and(|h| h.telnet_enabled) {
                    let (telnet_cfg, proxy) =
                        match self.build_saved_host_telnet_config(&host_id, last_size) {
                            Ok(cfg) => cfg,
                            Err(err) => {
                                self.update_pane_session(tab_id, pane_id, |pane| {
                                    pane.status = PaneStatus::Failed(err.to_string());
                                });
                                return;
                            }
                        };
                    let connect_msg = format!(
                        "Reconnecting to Telnet {}:{}…",
                        telnet_cfg.host, telnet_cfg.port
                    );
                    self.update_pane_session(tab_id, pane_id, |pane| {
                        pane.status = PaneStatus::Connecting(ConnectionProgress {
                            step: ConnectionStep::Connecting,
                            message: connect_msg,
                        });
                        pane.cmd_tx = None;
                        pane.startup_snippet_id = None;
                        pane.backspace = backspace;
                    });
                    self.bridge.spawn_telnet(tab_id, pane_id, telnet_cfg, proxy);
                    return;
                }

                let is_mosh = host_rec.as_ref().is_some_and(|h| h.mosh_enabled);
                let (jumps, config, key_id) =
                    match self.build_saved_host_ssh_plan(&host_id, last_size) {
                        Ok(plan) => plan,
                        Err(err) => {
                            self.update_pane_session(tab_id, pane_id, |pane| {
                                pane.status = PaneStatus::Failed(err.to_string());
                            });
                            return;
                        }
                    };
                let startup_snippet = host_rec.and_then(|h| h.startup_snippet_id);
                let connect_msg = if is_mosh {
                    format!(
                        "Reconnecting Mosh to {}:{}…",
                        config.connection.host, config.connection.port
                    )
                } else {
                    format!(
                        "Reconnecting to {}:{}",
                        config.connection.host, config.connection.port
                    )
                };
                self.update_pane_session(tab_id, pane_id, |pane| {
                    pane.connection_logs.push(connect_msg.clone());
                    if pane.ever_ready {
                        pane.reconnecting = true;
                    } else {
                        pane.status = PaneStatus::Connecting(ConnectionProgress {
                            step: ConnectionStep::Connecting,
                            message: connect_msg,
                        });
                    }
                    pane.cmd_tx = None;
                    pane.startup_snippet_id = startup_snippet;
                    pane.backspace = backspace;
                });
                if is_mosh {
                    self.bridge.spawn_mosh(
                        Arc::clone(&self.store),
                        tab_id,
                        pane_id,
                        jumps,
                        config,
                        Some(host_id),
                        key_id,
                    );
                } else {
                    self.bridge.spawn_ssh(
                        Arc::clone(&self.store),
                        tab_id,
                        pane_id,
                        jumps,
                        config,
                        Some(host_id),
                        key_id,
                    );
                }
            }
            SessionTarget::QuickTelnet {
                host,
                port,
                username,
            } => {
                self.update_pane_session(tab_id, pane_id, |pane| {
                    pane.status = PaneStatus::Connecting(ConnectionProgress {
                        step: ConnectionStep::Connecting,
                        message: format!("Reconnecting to Telnet {host}:{port}…"),
                    });
                    pane.cmd_tx = None;
                });
                self.bridge.spawn_telnet(
                    tab_id,
                    pane_id,
                    TelnetConfig {
                        host,
                        port,
                        username,
                        password: None,
                        timeout_seconds: self.settings.connect_timeout_seconds,
                        startup_command: None,
                        size: last_size,
                        channel_capacity: 256,
                    },
                    None,
                );
            }
            SessionTarget::Serial(config) => {
                self.update_pane_session(tab_id, pane_id, |pane| {
                    pane.status = PaneStatus::Connecting(ConnectionProgress {
                        step: ConnectionStep::Connecting,
                        message: format!(
                            "Reopening serial port {} @ {} baud…",
                            config.path, config.baud_rate
                        ),
                    });
                    pane.cmd_tx = None;
                });
                self.bridge.spawn_serial(tab_id, pane_id, config);
            }
            SessionTarget::QuickSsh {
                host,
                port,
                username,
            }
            | SessionTarget::QuickMosh {
                host,
                port,
                username,
            } => {
                let is_mosh = matches!(
                    self.sessions
                        .iter()
                        .find(|t| t.id == tab_id)
                        .and_then(|t| t.panes.iter().find(|(_, p)| p.id == pane_id))
                        .map(|(_, p)| &p.target),
                    Some(SessionTarget::QuickMosh { .. })
                );
                let known_hosts = self.store.find_known_hosts(&host, port).unwrap_or_default();
                self.update_pane_session(tab_id, pane_id, |pane| {
                    pane.status = PaneStatus::Connecting(ConnectionProgress {
                        step: ConnectionStep::Connecting,
                        message: if is_mosh {
                            format!("Reconnecting Mosh to {host}:{port}…")
                        } else {
                            format!("Reconnecting to {host}:{port}")
                        },
                    });
                    pane.cmd_tx = None;
                });
                let connection = ResolvedConnection {
                    host,
                    port,
                    username,
                    identity_id: None,
                    key_id: None,
                    theme: None,
                    host_id: String::new(),
                    jump_host_id: None,
                    agent_forwarding: false,
                    startup_snippet_id: None,
                    backspace: BackspaceMode::Default,
                    mosh_enabled: is_mosh,
                    telnet_enabled: false,
                    telnet_port: None,
                    telnet_username: None,
                    proxy_type: None,
                    proxy_host: None,
                    proxy_port: None,
                    proxy_username: None,
                };
                let cfg = SshInteractiveConfig {
                    connection,
                    secrets: ResolvedSecrets::default(),
                    known_hosts,
                    keepalive_seconds: self.settings.keepalive_seconds,
                    timeout_seconds: self.settings.connect_timeout_seconds,
                    term_size: last_size,
                    channel_capacity: 256,
                    progress_tx: None,
                    agent: Some(self.build_vault_ssh_agent()),
                };
                if is_mosh {
                    self.bridge.spawn_mosh(
                        Arc::clone(&self.store),
                        tab_id,
                        pane_id,
                        Vec::new(),
                        cfg,
                        None,
                        None,
                    );
                } else {
                    self.bridge.spawn_ssh(
                        Arc::clone(&self.store),
                        tab_id,
                        pane_id,
                        Vec::new(),
                        cfg,
                        None,
                        None,
                    );
                }
            }
        }
    }

    fn handle_terminal_canvas_msg(&mut self, tab_id: u64, msg: TerminalMessage) -> Task<Message> {
        match msg {
            TerminalMessage::Input(pane, bytes) => {
                self.cursor_blink_on = true;
                if let Some(tab) = self.sessions.iter_mut().find(|t| t.id == tab_id) {
                    tab.focused_pane = pane;
                }
                self.update_pane_command_tracker(tab_id, pane, &bytes);
                self.dispatch_terminal_bytes(tab_id, pane, &bytes);
                return Task::none();
            }
            TerminalMessage::AutocompleteShiftTab(pane) => {
                self.update_grid_pane(tab_id, pane, |session| {
                    let len = session.autocomplete.suggestions.len();
                    if len == 0 {
                        session.autocomplete.selected_index = 0;
                        session.autocomplete.navigating = false;
                        return;
                    }
                    if session.autocomplete.navigating {
                        let cur = session.autocomplete.selected_index.min(len - 1);
                        session.autocomplete.selected_index = (cur + 1) % len;
                    } else {
                        session.autocomplete.selected_index %= len;
                        session.autocomplete.navigating = true;
                    }
                });
                return Task::none();
            }
            TerminalMessage::AutocompleteMove(pane, delta) => {
                self.update_grid_pane(tab_id, pane, |session| {
                    let len = session.autocomplete.suggestions.len();
                    if len == 0 {
                        session.autocomplete.selected_index = 0;
                        session.autocomplete.navigating = false;
                        return;
                    }
                    let cur = session.autocomplete.selected_index.min(len - 1) as isize;
                    let next = (cur + delta as isize).rem_euclid(len as isize) as usize;
                    session.autocomplete.selected_index = next;
                    session.autocomplete.navigating = true;
                });
                return Task::none();
            }
            TerminalMessage::AutocompleteAccept(pane) => {
                self.accept_pane_autocomplete(tab_id, pane, None);
                return Task::none();
            }
            TerminalMessage::AutocompleteDismiss(pane) => {
                self.update_grid_pane(tab_id, pane, |session| {
                    session.autocomplete.suggestions.clear();
                    session.autocomplete.selected_index = 0;
                    session.autocomplete.navigating = false;
                    session.autocomplete.dismissed = true;
                });
                return Task::none();
            }
            _ => {}
        }

        let Some(tab) = self.sessions.iter_mut().find(|t| t.id == tab_id) else {
            return Task::none();
        };

        match msg {
            TerminalMessage::Input(_, _)
            | TerminalMessage::AutocompleteShiftTab(_)
            | TerminalMessage::AutocompleteMove(_, _)
            | TerminalMessage::AutocompleteAccept(_)
            | TerminalMessage::AutocompleteDismiss(_) => {}
            TerminalMessage::Copy(pane) => {
                if let Some(session) = tab.panes.get(pane) {
                    if let Some(selected) = session.engine.selected_text().filter(|s| !s.is_empty())
                    {
                        return clipboard::write(selected);
                    }
                }
            }
            TerminalMessage::Paste(pane) => {
                tab.focused_pane = pane;
                return clipboard::read().map(move |opt| Message::ClipboardRead(tab_id, pane, opt));
            }
            TerminalMessage::Find(pane) => {
                tab.focused_pane = pane;
                if let Some(session) = tab.panes.get_mut(pane) {
                    session.find.open = true;
                    recompute_pane_find(session, true);
                    session.cache.clear();
                }
            }
            TerminalMessage::StartSelection(pane, col, row) => {
                tab.focused_pane = pane;
                self.terminal_keyboard_focused = true;
                if let Some(session) = tab.panes.get_mut(pane) {
                    session.engine.start_selection(col, row);
                    session.snapshot = session.engine.snapshot();
                    session.cache.clear();
                }
                return unfocus_all_inputs();
            }
            TerminalMessage::UpdateSelection(pane, col, row) => {
                if let Some(session) = tab.panes.get_mut(pane) {
                    session.engine.update_selection(col, row);
                    session.snapshot = session.engine.snapshot();
                    session.cache.clear();
                }
            }
            TerminalMessage::FinishSelection(pane) => {
                tab.focused_pane = pane;
                if self.settings.copy_on_select {
                    if let Some(session) = tab.panes.get(pane) {
                        if let Some(selected) =
                            session.engine.selected_text().filter(|s| !s.is_empty())
                        {
                            return clipboard::write(selected);
                        }
                    }
                }
            }
            TerminalMessage::Scroll(pane, delta) => {
                if let Some(session) = tab.panes.get_mut(pane) {
                    session.engine.scroll_display(delta);
                    session.snapshot = session.engine.snapshot();
                    session.cache.clear();
                }
            }
            TerminalMessage::ContextMenu(pane) => {
                tab.focused_pane = pane;
                let owner_win = tab.owner_window;
                let items = vec![
                    ContextMenuItem {
                        label: "Copy".into(),
                        icon: Some(icons::COPY),
                        divider_before: false,
                        danger: false,
                        action: Box::new(Message::Terminal(tab_id, TerminalMessage::Copy(pane))),
                    },
                    ContextMenuItem {
                        label: "Paste".into(),
                        icon: Some(icons::TERMINAL_PROMPT),
                        divider_before: false,
                        danger: false,
                        action: Box::new(Message::Terminal(tab_id, TerminalMessage::Paste(pane))),
                    },
                    ContextMenuItem {
                        label: "Find in terminal…".into(),
                        icon: Some(icons::SEARCH),
                        divider_before: true,
                        danger: false,
                        action: Box::new(Message::TogglePaneFind(tab_id, pane)),
                    },
                    ContextMenuItem {
                        label: "Clear screen".into(),
                        icon: Some(icons::TRASH),
                        divider_before: false,
                        danger: false,
                        action: Box::new(Message::ClearTerminalPane(tab_id, pane)),
                    },
                    ContextMenuItem {
                        label: "Configure theme & font…".into(),
                        icon: Some(icons::PALETTE),
                        divider_before: true,
                        danger: false,
                        action: Box::new(Message::SelectTerminalDrawerTab(
                            TerminalDrawerTab::Themes,
                        )),
                    },
                    ContextMenuItem {
                        label: "Split right".into(),
                        icon: Some(icons::COLUMNS),
                        divider_before: true,
                        danger: false,
                        action: Box::new(Message::PaneSplitTarget(tab_id, pane, Axis::Vertical)),
                    },
                    ContextMenuItem {
                        label: "Split down".into(),
                        icon: Some(icons::ROWS),
                        divider_before: false,
                        danger: false,
                        action: Box::new(Message::PaneSplitTarget(tab_id, pane, Axis::Horizontal)),
                    },
                ];
                return self.update(Message::OpenContextMenuFor(owner_win, items));
            }
            TerminalMessage::Resize(pane, new_size) => {
                if let Some(session) = tab.panes.get_mut(pane) {
                    if session.last_size != new_size {
                        session.last_size = new_size;
                        session.engine.resize(new_size);
                        if let Some(tx) = &session.cmd_tx {
                            let _ = tx.send(SessionCommand::Resize(new_size));
                        }
                        if let Some(share) = self.active_shares.get(&session.id) {
                            let _ = share.out_tx.send(ShareHostOutbound::Resize {
                                cols: new_size.cols,
                                rows: new_size.rows,
                            });
                        }
                        session.snapshot = session.engine.snapshot();
                        session.cache.clear();
                    }
                }
            }
        }
        Task::none()
    }

    fn handle_bridge_event(&mut self, event: BridgeEvent) -> Task<Message> {
        match event {
            BridgeEvent::Progress {
                tab_id,
                pane_id,
                progress,
            } => {
                self.update_pane_session(tab_id, pane_id, |pane| {
                    if pane.connection_logs.last().map(String::as_str)
                        != Some(progress.message.as_str())
                    {
                        pane.connection_logs.push(progress.message.clone());
                    }
                    if !pane.ever_ready {
                        pane.status = PaneStatus::Connecting(progress);
                    }
                });
            }
            BridgeEvent::Prompt(prompt) => {
                if self.active_prompt.is_none() {
                    self.active_prompt = Some(PromptModalState::from_prompt(prompt));
                } else {
                    self.prompt_queue.push_back(prompt);
                }
            }
            BridgeEvent::Connected {
                tab_id,
                pane_id,
                cmd_tx,
            } => {
                let mut pending_startup = None;
                let mut prev_logger = None;
                let mut start_spec: Option<(String, SessionTarget)> = None;
                self.update_pane_session(tab_id, pane_id, |pane| {
                    pane.status = PaneStatus::Connected;
                    pane.ever_ready = true;
                    pane.reconnecting = false;
                    pane.connection_logs
                        .push("Interactive shell ready".to_string());
                    let _ = cmd_tx.send(SessionCommand::Resize(pane.last_size));
                    pane.cmd_tx = Some(cmd_tx);
                    pending_startup = pane.startup_snippet_id.take();
                    prev_logger = pane.logger.take();
                    start_spec = Some((pane.title.clone(), pane.target.clone()));
                });
                if let Some(mut old_logger) = prev_logger {
                    let _ = old_logger.finish(&self.store);
                }
                if let Some((pane_title, target)) = start_spec {
                    if let Some(new_logger) =
                        self.start_pane_logger(tab_id, pane_id, &pane_title, &target)
                    {
                        tracing::debug!(log_id = %new_logger.log_id(), "session recording started");
                        self.update_pane_session(tab_id, pane_id, |pane| {
                            pane.logger = Some(new_logger);
                        });
                    }
                    if let Ok(profiles) = self.store.list_browser_profiles() {
                        self.browser_profiles = profiles;
                    }
                    self.refresh_session_logs();
                }
                if let Some(snippet_id) = pending_startup {
                    self.trigger_snippet_in_pane(tab_id, pane_id, &snippet_id);
                }
            }
            BridgeEvent::Output {
                tab_id,
                pane_id,
                bytes,
            } => {
                if let Some(share) = self.active_shares.get(&pane_id) {
                    let _ = share.out_tx.send(ShareHostOutbound::Output(bytes.clone()));
                }
                self.update_pane_session(tab_id, pane_id, |pane| {
                    if let Some(logger) = &pane.logger {
                        logger.append(&bytes);
                    }
                    pane.engine.feed(&bytes);
                    pane.snapshot = pane.engine.snapshot();
                    if pane.snapshot.is_alt_screen {
                        pane.autocomplete.line_buffer.clear();
                        pane.autocomplete.suggestions.clear();
                        pane.autocomplete.selected_index = 0;
                        pane.autocomplete.navigating = false;
                        pane.autocomplete.dismissed = false;
                    }
                    if pane.find.open && !pane.find.query.is_empty() {
                        recompute_pane_find(pane, false);
                    }
                    pane.cache.clear();
                });
            }
            BridgeEvent::TitleChanged {
                tab_id,
                pane_id,
                title,
            } => {
                let mut updated = false;
                if let Some(tab) = self.sessions.iter_mut().find(|t| t.id == tab_id) {
                    if let Some(gp) = find_pane_id_mut(&mut tab.panes, pane_id) {
                        gp.title = title.clone();
                        tab.sync_title();
                        updated = true;
                    }
                }
                if !updated {
                    for tab in &mut self.sessions {
                        if let Some(gp) = find_pane_id_mut(&mut tab.panes, pane_id) {
                            gp.title = title;
                            tab.sync_title();
                            break;
                        }
                    }
                }
            }
            BridgeEvent::Exited {
                tab_id,
                pane_id,
                code,
            } => {
                self.stop_share_for_pane(pane_id);
                let mut finished_logger = None;
                self.update_pane_session(tab_id, pane_id, |pane| {
                    pane.cmd_tx = None;
                    pane.status = PaneStatus::Exited(code);
                    let notice = format!("\r\n[Session exited with status {:?}]\r\n", code);
                    if let Some(logger) = &pane.logger {
                        logger.append(notice.as_bytes());
                    }
                    finished_logger = pane.logger.take();
                    pane.engine.feed(notice.as_bytes());
                    pane.snapshot = pane.engine.snapshot();
                    pane.cache.clear();
                });
                if let Some(mut logger) = finished_logger {
                    let _ = logger.finish(&self.store);
                    if let Ok(profiles) = self.store.list_browser_profiles() {
                        self.browser_profiles = profiles;
                    }
                    self.refresh_session_logs();
                }
            }
            BridgeEvent::Failed {
                tab_id,
                pane_id,
                message,
            } => {
                self.stop_share_for_pane(pane_id);
                let mut finished_logger = None;
                self.update_pane_session(tab_id, pane_id, |pane| {
                    pane.cmd_tx = None;
                    pane.reconnecting = false;
                    pane.connection_logs.push(format!("Error: {message}"));
                    finished_logger = pane.logger.take();
                    pane.status = PaneStatus::Failed(message);
                });
                if let Some(mut logger) = finished_logger {
                    let _ = logger.finish(&self.store);
                    if let Ok(profiles) = self.store.list_browser_profiles() {
                        self.browser_profiles = profiles;
                    }
                    self.refresh_session_logs();
                }
            }
            BridgeEvent::PortForwardState {
                id,
                active,
                bound_port,
                error,
            } => {
                self.port_forward_pending.remove(&id);
                let label = self
                    .port_forwards
                    .iter()
                    .find(|p| p.id == id)
                    .map(|p| p.label.clone())
                    .unwrap_or_else(|| id.clone());
                self.port_forward_statuses.insert(
                    id.clone(),
                    PortForwardStatus {
                        rule_id: id,
                        active,
                        bound_port,
                        error: error.clone(),
                    },
                );
                if let Some(err) = error {
                    self.set_toast(ToastTone::Danger, format!("{label}: {err}"));
                } else if active {
                    self.set_toast(
                        ToastTone::Success,
                        format!(
                            "Started forwarding \"{label}\"{}",
                            bound_port.map(|p| format!(" (:{p})")).unwrap_or_default()
                        ),
                    );
                } else {
                    self.set_toast(
                        ToastTone::Success,
                        format!("Stopped forwarding \"{label}\""),
                    );
                }
            }
            BridgeEvent::SftpConnected {
                side,
                generation,
                cmd_tx,
                cwd,
                entries,
            } => {
                let pane = self.sftp.pane_mut(side);
                if pane.generation == generation {
                    if let SftpPaneMode::Connecting {
                        host_id,
                        host_label,
                    } = pane.mode.clone()
                    {
                        pane.mode = SftpPaneMode::Remote {
                            host_id,
                            host_label,
                        };
                    }
                    pane.cmd_tx = Some(cmd_tx);
                    pane.current_path = cwd.clone();
                    pane.path_input = cwd.clone();
                    pane.entries = entries;
                    pane.selected_path = None;
                    pane.selected_paths.clear();
                    pane.history_back.clear();
                    pane.history_forward.clear();
                    pane.host_picker_open = false;
                    pane.connect_step = 3;
                    pane.connection_logs
                        .push(format!("SFTP subsystem ready at {cwd}"));
                    pane.loading = false;
                    pane.loaded_once = true;
                    pane.error = None;
                }
            }
            BridgeEvent::SftpDirListed {
                side,
                generation,
                cwd,
                entries,
            } => {
                let pane = self.sftp.pane_mut(side);
                if pane.generation == generation {
                    pane.current_path = cwd.clone();
                    pane.path_input = cwd;
                    pane.entries = entries;
                    pane.selected_path = None;
                    pane.loading = false;
                    pane.loaded_once = true;
                    pane.error = None;
                }
            }
            BridgeEvent::SftpActionDone {
                side,
                generation,
                message,
                refresh_cwd,
            } => {
                let mut cwd_to_refresh = None;
                {
                    let pane = self.sftp.pane_mut(side);
                    if pane.generation == generation {
                        pane.loading = false;
                        pane.error = None;
                        if refresh_cwd {
                            cwd_to_refresh = Some((pane.cmd_tx.clone(), pane.current_path.clone()));
                        }
                    }
                }
                if let Some((Some(tx), cwd)) = cwd_to_refresh {
                    let _ = tx.send(SftpCommand::List(cwd));
                }
                self.set_toast(ToastTone::Success, message);
            }
            BridgeEvent::SftpFileSaved {
                side,
                generation,
                path,
                result,
            } => return self.sftp_file_saved(side, generation, &path, result),
            BridgeEvent::SftpFileLoaded {
                side,
                generation,
                path,
                filename,
                content,
            } => {
                let matches_gen = {
                    let pane = self.sftp.pane_mut(side);
                    if pane.generation == generation {
                        pane.loading = false;
                        true
                    } else {
                        false
                    }
                };
                if matches_gen {
                    return self.open_sftp_editor_window(side, path, filename, content, false);
                }
            }
            BridgeEvent::SftpError {
                side,
                generation,
                message,
            } => {
                let pane = self.sftp.pane_mut(side);
                if pane.generation == generation {
                    pane.loading = false;
                    if matches!(pane.mode, SftpPaneMode::Connecting { .. }) {
                        pane.mode = SftpPaneMode::Disconnected;
                        pane.cmd_tx = None;
                    }
                    pane.error = Some(message.clone());
                    self.set_toast(ToastTone::Danger, message);
                }
            }
            BridgeEvent::SftpTransferProgress(progress) => {
                let mut refresh_dst = None;
                let mut err_toast = None;
                if let Some(item) = self
                    .sftp
                    .transfers
                    .iter_mut()
                    .find(|t| t.progress.id == progress.id)
                {
                    let was_done = item.progress.state == TransferState::Completed;
                    item.progress = progress.clone();
                    if progress.state == TransferState::Completed && !was_done {
                        refresh_dst = Some(item.dst_side);
                    } else if progress.state == TransferState::Failed {
                        err_toast = progress.error.clone();
                    }
                }
                if let Some(dst_side) = refresh_dst {
                    self.sftp_refresh(dst_side);
                }
                if let Some(err) = err_toast {
                    self.set_toast(ToastTone::Danger, err);
                }
            }
            BridgeEvent::Metrics {
                tab_id,
                pane_id,
                result,
            } => {
                self.update_pane_session(tab_id, pane_id, |pane| {
                    pane.metrics_loading = false;
                    match result {
                        Ok(metrics) => {
                            pane.metrics = Some(metrics);
                            pane.metrics_error = None;
                        }
                        Err(err) => {
                            pane.metrics_error = Some(err);
                        }
                    }
                });
            }
            BridgeEvent::AiAgentProgress(ev) => {
                if let Some(slot) = self.ai_progress.iter_mut().find(|item| {
                    item.round == ev.round
                        && item.command == ev.command
                        && item.state == AgentProgressState::Running
                }) {
                    *slot = ev;
                } else {
                    self.ai_progress.push(ev);
                }
                return self.maybe_auto_scroll_ai();
            }
            BridgeEvent::AiStreamReset => {
                self.ai_panel.streaming_draft.clear();
            }
            BridgeEvent::AiStreamDelta(chunk) => {
                self.ai_panel.streaming_draft.push_str(&chunk);
                return self.maybe_auto_scroll_ai();
            }
            BridgeEvent::AiStepUpdate(step) => {
                if let Some(slot) = self
                    .ai_panel
                    .live_steps
                    .iter_mut()
                    .find(|s| s.id == step.id)
                {
                    *slot = step;
                } else {
                    self.ai_panel.live_steps.push(step);
                }
                return self.maybe_auto_scroll_ai();
            }
            BridgeEvent::AiApprovalRequested(pending) => {
                let draft = pending.info.target.clone();
                self.ai_pending_approval = Some(AiPendingApprovalUi {
                    approval: pending,
                    command_draft: draft,
                    armed_critical: false,
                });
                return self.maybe_auto_scroll_ai();
            }
            BridgeEvent::SyncVaultUpdated {
                vault_id,
                version,
                key_epoch,
            } => {
                if !self.sync_ui.busy {
                    if let Some(local_v) = self.team_vaults.iter().find(|v| v.id == vault_id) {
                        let epoch_bumped = key_epoch.is_some_and(|e| e > local_v.key_epoch);
                        if epoch_bumped {
                            return self.update(Message::SyncRefreshAccount);
                        }
                        if version > local_v.last_version {
                            return self.update(Message::SyncNowVault(vault_id));
                        }
                    }
                }
            }
            BridgeEvent::VaultChanged => self.refresh_vault(),
            BridgeEvent::ShareViewerInput {
                tab_id,
                pane_id,
                bytes,
            } => {
                // Defense in depth: only forward viewer keystrokes when host is in Interactive mode.
                if self
                    .active_shares
                    .get(&pane_id)
                    .is_some_and(|s| s.mode == ShareAccessMode::Interactive)
                {
                    if let Some(tab) = self.sessions.iter().find(|t| t.id == tab_id) {
                        if let Some(pane) = tab
                            .panes
                            .iter()
                            .find(|(_, s)| s.id == pane_id)
                            .map(|(_, s)| s)
                        {
                            if let Some(tx) = &pane.cmd_tx {
                                let _ = tx.send(SessionCommand::Write(bytes));
                            }
                        }
                    }
                }
            }
            BridgeEvent::ShareViewerCount { pane_id, count } => {
                if let Some(share) = self.active_shares.get_mut(&pane_id) {
                    share.viewer_count = count;
                }
            }
            BridgeEvent::ShareModeUpdated { pane_id, mode } => {
                if let Some(share) = self.active_shares.get_mut(&pane_id) {
                    share.mode = mode;
                }
            }
            BridgeEvent::ShareEnded { pane_id, reason } => {
                if self.active_shares.remove(&pane_id).is_some() {
                    self.set_toast(
                        ToastTone::Warning,
                        format!("Terminal share ended: {reason}"),
                    );
                }
            }
            BridgeEvent::Remote { tab_id, event } => {
                if let Some(tab) = self.remote_tabs.iter_mut().find(|t| t.id == tab_id) {
                    if let RemoteEvent::Clipboard(text) = &event {
                        return match tab.accept_remote_clipboard(text) {
                            Some(clean) => clipboard::write(clean),
                            None => Task::none(),
                        };
                    }
                    tab.apply_event(event);
                }
            }
            BridgeEvent::RemotePixels { tab_id, events } => {
                if let Some(tab) = self.remote_tabs.iter_mut().find(|t| t.id == tab_id) {
                    for event in events {
                        tab.apply_event(event);
                    }
                    // Shown with this very redraw when the last upload is old
                    // enough; otherwise the tick picks it up.
                    tab.refresh_image_at(Instant::now());
                }
            }
            BridgeEvent::Browser { tab_id, event } => match event {
                BrowserEvent::Ready { engine } => {
                    if let Some(tab) = self.browser.tab_mut(tab_id) {
                        tab.engine = BrowserEngineMode::ChromiumCdp(engine);
                        tab.error = None;
                    }
                }
                BrowserEvent::Frame(frame) => {
                    if let Some(tab) = self.browser.tab_mut(tab_id) {
                        tab.next_frame_seq = tab.next_frame_seq.wrapping_add(1);
                        tab.latest_frame = Some(BrowserFrameData {
                            seq: tab.next_frame_seq,
                            width: frame.width,
                            height: frame.height,
                            rgba: frame.rgba,
                        });
                        if frame.width > 0 && frame.height > 0 {
                            tab.frame_size = (frame.width, frame.height);
                        }
                        tab.loading = false;
                        if let Some(tx) = &tab.cmd_tx {
                            let _ = tx.send(BrowserCommand::AckScreencastFrame(frame.session_id));
                        }
                    }
                }
                BrowserEvent::CursorChanged(cursor) => {
                    if let Some(tab) = self.browser.tab_mut(tab_id) {
                        tab.cursor = cursor;
                    }
                }
                BrowserEvent::Navigated { url, title } => {
                    if let Some(tab) = self.browser.tab_mut(tab_id) {
                        if !url.is_empty() && url != "about:blank" {
                            tab.current_url = url.clone();
                            tab.url_input = url;
                        }
                        if let Some(t) = title.filter(|s| !s.trim().is_empty()) {
                            tab.title = t;
                        }
                        tab.loading = false;
                        tab.error = None;
                    }
                }
                BrowserEvent::TitleChanged(title) => {
                    if !title.trim().is_empty() {
                        if let Some(tab) = self.browser.tab_mut(tab_id) {
                            tab.title = title;
                        }
                    }
                }
                BrowserEvent::LoadState(loading) => {
                    if let Some(tab) = self.browser.tab_mut(tab_id) {
                        tab.loading = loading;
                    }
                }
                BrowserEvent::Console(entry) => {
                    if let Some(tab) = self.browser.tab_mut(tab_id) {
                        if tab.console_logs.len() >= MAX_BROWSER_CONSOLE_ENTRIES {
                            let drop_n = tab.console_logs.len() + 1 - MAX_BROWSER_CONSOLE_ENTRIES;
                            tab.console_logs.drain(0..drop_n);
                        }
                        tab.console_logs.push(entry);
                    }
                }
                BrowserEvent::NetworkError(err) => {
                    if let Some(tab) = self.browser.tab_mut(tab_id) {
                        if tab.network_errors.len() >= MAX_BROWSER_NETWORK_ERRORS {
                            let drop_n = tab.network_errors.len() + 1 - MAX_BROWSER_NETWORK_ERRORS;
                            tab.network_errors.drain(0..drop_n);
                        }
                        tab.network_errors.push(err);
                    }
                }
                BrowserEvent::ClipboardWrite(txt) => {
                    if !txt.is_empty() {
                        self.set_toast(ToastTone::Success, "Copied to clipboard");
                        return clipboard::write(txt);
                    }
                }
                BrowserEvent::ContextMenu(hit) => {
                    if self.active_tab == ActiveTab::Browser(tab_id) {
                        let pos =
                            self.browser
                                .pending_context_menu_pos
                                .take()
                                .unwrap_or_else(|| {
                                    last_cursor_pos_for(self.main_window_id)
                                        .unwrap_or(self.cursor_pos)
                                });
                        if let Some(tab) = self.browser.tab(tab_id) {
                            let items = build_browser_context_menu_items(tab, &hit);
                            if !items.is_empty() {
                                self.vault_switcher_open = false;
                                self.tag_popover_open = false;
                                self.keychain_new_menu_open = false;
                                self.pf_new_menu_open = false;
                                self.pf_sort_menu_open = false;
                                self.context_menu = Some(ContextMenuState {
                                    window_id: None,
                                    position: pos,
                                    items,
                                });
                            }
                        }
                    }
                }
                BrowserEvent::Error(msg) => {
                    if let Some(tab) = self.browser.tab_mut(tab_id) {
                        tab.loading = false;
                        tab.error = Some(msg);
                        if matches!(tab.engine, BrowserEngineMode::Idle) {
                            tab.engine = BrowserEngineMode::HttpFallback;
                        }
                    }
                }
                BrowserEvent::NavigateRequested(url) => {
                    if tab_id == 0 {
                        return self.update(Message::BrowserOpenUrl(url));
                    }
                    return self.browser_navigate_tab_to(tab_id, &url);
                }
            },
        }
        Task::none()
    }

    fn update_grid_pane(
        &mut self,
        tab_id: u64,
        pane: pane_grid::Pane,
        update: impl FnOnce(&mut PaneSession),
    ) {
        if let Some(tab) = self.sessions.iter_mut().find(|t| t.id == tab_id) {
            if let Some(session) = tab.panes.get_mut(pane) {
                update(session);
            }
        }
    }

    fn handle_snippet_message(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::SnippetSearchChanged(q) => self.snippet_search = q,
            Message::SnippetTagFilterChanged(tag) => self.snippet_tag_filter = tag,
            Message::OpenNewSnippetDrawer => {
                self.drawer_confirm_delete = false;
                self.snippet_editor = text_editor::Content::new();
                self.drawer = Some(DrawerState::Snippet(SnippetDraft::empty()));
            }
            Message::OpenEditSnippetDrawer(id) => {
                self.drawer_confirm_delete = false;
                if let Some(snippet) = self.snippets.iter().find(|s| s.id == id) {
                    self.snippet_editor = text_editor::Content::with_text(&snippet.text);
                    self.drawer = Some(DrawerState::Snippet(SnippetDraft::from_snippet(snippet)));
                }
            }
            Message::SnippetDraftLabel(v) => with_snippet_draft(&mut self.drawer, |d| d.label = v),
            Message::SnippetDraftText(v) => {
                self.snippet_editor = text_editor::Content::with_text(&v);
                with_snippet_draft(&mut self.drawer, |d| d.text = v);
            }
            Message::SnippetEditorAction(action) => {
                self.snippet_editor.perform(action);
                let text = self.snippet_editor.text();
                with_snippet_draft(&mut self.drawer, |d| d.text = text);
            }
            Message::SnippetDraftTags(v) => with_snippet_draft(&mut self.drawer, |d| d.tags = v),
            Message::SaveSnippetDraft => {
                let Some(DrawerState::Snippet(mut draft)) = self.drawer.take() else {
                    return Task::none();
                };
                let existing = draft
                    .editing_id
                    .as_deref()
                    .and_then(|id| self.snippets.iter().find(|s| s.id == id))
                    .cloned();
                let input = SnippetInput {
                    id: draft.editing_id.clone(),
                    label: draft.label.clone(),
                    text: draft.text.clone(),
                    tags: parse_csv_tags(&draft.tags),
                    vault_id: existing.map_or_else(|| self.active_vault_id.clone(), |s| s.vault_id),
                };
                match self.store.save_snippet(input) {
                    Ok(saved) => {
                        self.refresh_vault();
                        self.set_toast(
                            ToastTone::Success,
                            format!("Saved snippet '{}'", saved.label),
                        );
                    }
                    Err(err) => {
                        draft.error = Some(err.to_string());
                        self.drawer = Some(DrawerState::Snippet(draft));
                    }
                }
            }
            Message::DeleteSnippet(id) => match self.store.delete_snippet(&id) {
                Ok(()) => {
                    self.drawer = None;
                    self.refresh_vault();
                    self.set_toast(ToastTone::Success, "Snippet removed");
                }
                Err(err) => self.set_toast(ToastTone::Danger, err.to_string()),
            },
            Message::CopySnippet(id) => {
                if let Some(snippet) = self.snippets.iter().find(|s| s.id == id).cloned() {
                    self.set_toast(
                        ToastTone::Success,
                        format!("Copied '{}' to clipboard", snippet.label),
                    );
                    return clipboard::write(snippet.text);
                }
            }
            Message::RunSnippet(id) | Message::RunSnippetInActivePane(id) => {
                let Some((tab_id, pane_id)) = self.active_or_first_terminal_pane() else {
                    self.set_toast(
                        ToastTone::Warning,
                        "Open a terminal session to run this snippet",
                    );
                    return Task::none();
                };
                self.trigger_snippet_in_pane(tab_id, pane_id, &id);
            }
            Message::SnippetVarChanged(idx, value) => {
                if let Some(modal) = &mut self.active_snippet_run {
                    if let Some(slot) = modal.vars.get_mut(idx) {
                        slot.value = value;
                    }
                }
            }
            Message::SubmitSnippetRun => {
                if let Some(modal) = self.active_snippet_run.take() {
                    let rendered = modal.rendered_command();
                    self.write_snippet_text_to_pane(
                        modal.target_tab_id,
                        modal.target_pane_id,
                        &modal.label,
                        rendered,
                    );
                }
            }
            Message::CancelSnippetRun => {
                self.active_snippet_run = None;
            }
            _ => {}
        }
        Task::none()
    }

    fn active_or_first_terminal_pane(&self) -> Option<(u64, u64)> {
        if let ActiveTab::Session(tab_id) = self.active_tab {
            if let Some(tab) = self.sessions.iter().find(|t| t.id == tab_id) {
                if let Some(pane) = tab.panes.get(tab.focused_pane) {
                    if pane.cmd_tx.is_some() {
                        return Some((tab.id, pane.id));
                    }
                }
            }
        }
        for tab in &self.sessions {
            if let Some(pane) = tab.panes.get(tab.focused_pane) {
                if pane.cmd_tx.is_some() {
                    return Some((tab.id, pane.id));
                }
            }
            for (_, pane) in tab.panes.iter() {
                if pane.cmd_tx.is_some() {
                    return Some((tab.id, pane.id));
                }
            }
        }
        None
    }

    fn trigger_snippet_in_pane(&mut self, tab_id: u64, pane_id: u64, snippet_id: &str) {
        let Some(snippet) = self.snippets.iter().find(|s| s.id == snippet_id).cloned() else {
            return;
        };
        let vars = parse_snippet_variables(&snippet.text);
        if vars.is_empty() {
            self.write_snippet_text_to_pane(tab_id, pane_id, &snippet.label, snippet.text);
        } else {
            self.active_snippet_run = Some(SnippetRunModalState {
                label: snippet.label,
                raw_text: snippet.text,
                target_tab_id: tab_id,
                target_pane_id: pane_id,
                vars: vars
                    .into_iter()
                    .map(|v| SnippetVarInput {
                        name: v.name,
                        value: v.default_value.clone(),
                        default_value: v.default_value,
                    })
                    .collect(),
            });
        }
    }

    fn write_snippet_text_to_pane(
        &mut self,
        tab_id: u64,
        pane_id: u64,
        label: &str,
        mut text: String,
    ) {
        if !text.ends_with('\n') && !text.ends_with('\r') {
            text.push('\n');
        }
        let mut sent = false;
        let mut target_tab_info: Option<(u64, String, Option<window::Id>)> = None;
        if let Some(tab) = self.sessions.iter_mut().find(|t| t.id == tab_id) {
            if let Some(pane) = find_pane_id_mut(&mut tab.panes, pane_id) {
                target_tab_info = Some((tab.id, tab.title.clone(), tab.owner_window));
                if let Some(tx) = &pane.cmd_tx {
                    sent = tx
                        .send(SessionCommand::Write(text.clone().into_bytes()))
                        .is_ok();
                }
            }
        }
        if target_tab_info.is_none() {
            for tab in &mut self.sessions {
                if let Some(pane) = find_pane_id_mut(&mut tab.panes, pane_id) {
                    target_tab_info = Some((tab.id, tab.title.clone(), tab.owner_window));
                    if let Some(tx) = &pane.cmd_tx {
                        sent = tx.send(SessionCommand::Write(text.into_bytes())).is_ok();
                    }
                    break;
                }
            }
        }
        if sent {
            if let Some((actual_tab_id, tab_title, owner_win)) = target_tab_info {
                if owner_win.is_none() {
                    self.active_tab = ActiveTab::Session(actual_tab_id);
                }
                self.set_toast(ToastTone::Success, format!("Ran '{label}' in {tab_title}"));
            }
        } else {
            self.set_toast(
                ToastTone::Warning,
                "Target terminal session is no longer connected",
            );
        }
    }

    fn handle_port_forward_message(&mut self, message: Message) {
        match message {
            Message::PortForwardSearchChanged(q) => self.pf_search = q,
            Message::CyclePfSort => self.pf_sort = self.pf_sort.next(),
            Message::SetPfSort(pref) => {
                self.pf_sort = pref;
                self.pf_sort_menu_open = false;
            }
            Message::TogglePfNewMenu => {
                self.pf_sort_menu_open = false;
                self.pf_new_menu_open = !self.pf_new_menu_open;
            }
            Message::TogglePfSortMenu => {
                self.pf_new_menu_open = false;
                self.pf_sort_menu_open = !self.pf_sort_menu_open;
            }
            Message::ClosePfMenus => {
                self.pf_new_menu_open = false;
                self.pf_sort_menu_open = false;
            }
            Message::OpenNewPortForwardDrawer(kind) => {
                self.drawer_confirm_delete = false;
                self.pf_new_menu_open = false;
                self.pf_sort_menu_open = false;
                let default_host = self.hosts.first().map(|h| h.id.clone());
                let mut draft =
                    PortForwardDraft::empty(kind.unwrap_or(PortForwardType::Local), default_host);
                if kind.is_some() {
                    draft.step = PfWizardStep::Bind;
                }
                self.drawer = Some(DrawerState::PortForward(draft));
            }
            Message::OpenEditPortForwardDrawer(id) => {
                self.drawer_confirm_delete = false;
                self.pf_new_menu_open = false;
                self.pf_sort_menu_open = false;
                if let Some(pf) = self.port_forwards.iter().find(|p| p.id == id) {
                    self.drawer = Some(DrawerState::PortForward(
                        PortForwardDraft::from_port_forward(pf),
                    ));
                }
            }
            Message::DuplicatePortForward(id) => {
                let Some(rule) = self.port_forwards.iter().find(|p| p.id == id).cloned() else {
                    return;
                };
                let next_port = if rule.bind_port < u16::MAX {
                    rule.bind_port + 1
                } else {
                    rule.bind_port
                };
                let input = PortForwardInput {
                    id: None,
                    label: format!("{} (copy)", rule.label),
                    forward_type: rule.forward_type,
                    host_id: rule.host_id,
                    bind_address: Some(rule.bind_address),
                    bind_port: next_port,
                    target_host: rule.target_host,
                    target_port: rule.target_port,
                    auto_start: false,
                    vault_id: rule.vault_id,
                };
                match self.store.save_port_forward(input) {
                    Ok(saved) => {
                        self.refresh_vault();
                        self.set_toast(ToastTone::Success, format!("Duplicated '{}'", saved.label));
                    }
                    Err(err) => self.set_toast(ToastTone::Danger, err.to_string()),
                }
            }
            Message::PortForwardDraftLabel(v) => {
                with_port_forward_draft(&mut self.drawer, |d| d.label = v);
            }
            Message::PortForwardDraftType(t) => {
                with_port_forward_draft(&mut self.drawer, |d| {
                    d.forward_type = t;
                    if d.bind_address == "127.0.0.1" && t == PortForwardType::Remote {
                        d.bind_address = "0.0.0.0".to_string();
                    } else if d.bind_address == "0.0.0.0" && t != PortForwardType::Remote {
                        d.bind_address = "127.0.0.1".to_string();
                    }
                });
            }
            Message::PortForwardDraftHost(h) => {
                with_port_forward_draft(&mut self.drawer, |d| d.host_id = h);
            }
            Message::PortForwardDraftHostSearch(q) => {
                with_port_forward_draft(&mut self.drawer, |d| d.host_search = q);
            }
            Message::PortForwardDraftBindAddress(v) => {
                with_port_forward_draft(&mut self.drawer, |d| d.bind_address = v);
            }
            Message::PortForwardDraftBindPort(v) => {
                with_port_forward_draft(&mut self.drawer, |d| d.bind_port = v);
            }
            Message::PortForwardDraftTargetHost(v) => {
                with_port_forward_draft(&mut self.drawer, |d| d.target_host = v);
            }
            Message::PortForwardDraftTargetPort(v) => {
                with_port_forward_draft(&mut self.drawer, |d| d.target_port = v);
            }
            Message::PortForwardDraftAutoStart(v) => {
                with_port_forward_draft(&mut self.drawer, |d| d.auto_start = v);
            }
            Message::PortForwardDraftWizardStep(step) => {
                with_port_forward_draft(&mut self.drawer, |d| {
                    d.step = step;
                    d.error = None;
                });
            }
            Message::PortForwardDraftToggleWizard(is_wizard) => {
                with_port_forward_draft(&mut self.drawer, |d| {
                    d.is_wizard = is_wizard;
                    d.error = None;
                });
            }
            Message::SavePortForwardDraft => {
                let Some(DrawerState::PortForward(mut draft)) = self.drawer.take() else {
                    return;
                };
                let host_id = match draft
                    .host_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    Some(id) => id.to_string(),
                    None => {
                        draft.error = Some("Select a target SSH host".to_string());
                        self.drawer = Some(DrawerState::PortForward(draft));
                        return;
                    }
                };
                let bind_port = match parse_required_port(&draft.bind_port, "Bind port") {
                    Ok(port) => port,
                    Err(msg) => {
                        draft.error = Some(msg);
                        self.drawer = Some(DrawerState::PortForward(draft));
                        return;
                    }
                };
                let (target_host, target_port) = match draft.forward_type {
                    PortForwardType::Dynamic => (None, None),
                    PortForwardType::Local | PortForwardType::Remote => {
                        let th =
                            non_empty(&draft.target_host).unwrap_or_else(|| "127.0.0.1".into());
                        let tp = match parse_required_port(&draft.target_port, "Target port") {
                            Ok(port) => port,
                            Err(msg) => {
                                draft.error = Some(msg);
                                self.drawer = Some(DrawerState::PortForward(draft));
                                return;
                            }
                        };
                        (Some(th), Some(tp))
                    }
                };

                let existing = draft
                    .editing_id
                    .as_deref()
                    .and_then(|id| self.port_forwards.iter().find(|p| p.id == id))
                    .cloned();

                let input = PortForwardInput {
                    id: draft.editing_id.clone(),
                    label: draft.label.clone(),
                    forward_type: draft.forward_type,
                    host_id,
                    bind_address: non_empty(&draft.bind_address),
                    bind_port,
                    target_host,
                    target_port,
                    auto_start: draft.auto_start,
                    vault_id: existing.map_or_else(|| self.active_vault_id.clone(), |p| p.vault_id),
                };

                match self.store.save_port_forward(input) {
                    Ok(saved) => {
                        self.refresh_vault();
                        self.set_toast(
                            ToastTone::Success,
                            format!("Saved forwarding '{}'", saved.label),
                        );
                    }
                    Err(err) => {
                        draft.error = Some(err.to_string());
                        self.drawer = Some(DrawerState::PortForward(draft));
                    }
                }
            }
            Message::DeletePortForward(id) => {
                if self.is_port_forward_active(&id) {
                    self.bridge.stop_port_forward(&id);
                }
                self.port_forward_pending.remove(&id);
                self.port_forward_statuses.remove(&id);
                match self.store.delete_port_forward(&id) {
                    Ok(()) => {
                        self.drawer = None;
                        self.refresh_vault();
                        self.set_toast(ToastTone::Success, "Port forwarding removed");
                    }
                    Err(err) => self.set_toast(ToastTone::Danger, err.to_string()),
                }
            }
            Message::TogglePortForward(id) => {
                if self.port_forward_pending.contains(&id) {
                    return;
                }
                if self.is_port_forward_active(&id) {
                    self.port_forward_pending.insert(id.clone());
                    self.bridge.stop_port_forward(&id);
                    return;
                }
                let Some(rule) = self.port_forwards.iter().find(|p| p.id == id).cloned() else {
                    return;
                };
                match self.build_saved_host_ssh_plan(&rule.host_id, TermSize::default()) {
                    Ok((jumps, config, key_id)) => {
                        self.port_forward_pending.insert(id);
                        self.bridge.start_port_forward(
                            Arc::clone(&self.store),
                            rule.clone(),
                            jumps,
                            config,
                            rule.host_id,
                            key_id,
                        );
                    }
                    Err(err) => {
                        self.port_forward_statuses.insert(
                            id.clone(),
                            PortForwardStatus {
                                rule_id: id,
                                active: false,
                                bound_port: None,
                                error: Some(err.to_string()),
                            },
                        );
                        self.set_toast(ToastTone::Danger, err.to_string());
                    }
                }
            }
            _ => {}
        }
    }

    pub fn is_port_forward_active(&self, id: &str) -> bool {
        self.port_forward_statuses.get(id).is_some_and(|s| s.active)
    }

    pub fn visible_snippets(&self) -> Vec<&Snippet> {
        let q = self.snippet_search.trim().to_ascii_lowercase();
        self.snippets
            .iter()
            .filter(|s| {
                if s.vault_id != self.active_vault_id {
                    return false;
                }
                if let Some(ref tag) = self.snippet_tag_filter {
                    if !s.tags.iter().any(|t| t == tag) {
                        return false;
                    }
                }
                if q.is_empty() {
                    return true;
                }
                s.label.to_ascii_lowercase().contains(&q)
                    || s.text.to_ascii_lowercase().contains(&q)
                    || s.tags.iter().any(|t| t.to_ascii_lowercase().contains(&q))
            })
            .collect()
    }

    pub fn snippet_tags(&self) -> Vec<String> {
        let mut tags = Vec::new();
        for snippet in &self.snippets {
            if snippet.vault_id != self.active_vault_id {
                continue;
            }
            for tag in &snippet.tags {
                if !tags.contains(tag) {
                    tags.push(tag.clone());
                }
            }
        }
        tags.sort_by_key(|a| a.to_ascii_lowercase());
        tags
    }

    fn handle_remote_desktop_message(&mut self, message: Message) {
        match message {
            Message::RemoteDesktopSearchChanged(q) => self.remote_search = q,
            Message::OpenNewRemoteDesktopDrawer => {
                self.drawer = Some(DrawerState::RemoteDesktop(Box::new(
                    RemoteDesktopDraft::empty(),
                )));
            }
            Message::OpenEditRemoteDesktopDrawer(id) => {
                if let Some(desktop) = self.remote_desktops.iter().find(|d| d.id == id) {
                    self.drawer = Some(DrawerState::RemoteDesktop(Box::new(
                        RemoteDesktopDraft::from_remote_desktop(desktop),
                    )));
                }
            }
            Message::DuplicateRemoteDesktop(id) => {
                let Some(desktop) = self.remote_desktops.iter().find(|d| d.id == id).cloned()
                else {
                    return;
                };
                let had_password = desktop.has_password;
                let label = format!("{} (copy)", desktop.label);
                let input = RemoteDesktopInput {
                    id: None,
                    label,
                    ..RemoteDesktopInput::keep_from(desktop)
                };
                match self.store.save_remote_desktop(input) {
                    Ok(saved) => {
                        self.refresh_vault();
                        let note = if had_password {
                            " (the password was not copied)"
                        } else {
                            ""
                        };
                        self.set_toast(
                            ToastTone::Success,
                            format!("Duplicated '{}'{note}", saved.label),
                        );
                    }
                    Err(err) => self.set_toast(ToastTone::Danger, err.to_string()),
                }
            }
            Message::RemoteDraft(change) => {
                if let Some(DrawerState::RemoteDesktop(d)) = &mut self.drawer {
                    match change {
                        RemoteDraftChange::Label(v) => d.label = v,
                        RemoteDraftChange::Protocol(v) => d.protocol = v,
                        RemoteDraftChange::Address(v) => d.address = v,
                        RemoteDraftChange::Port(v) => d.port = v,
                        RemoteDraftChange::Username(v) => d.username = v,
                        RemoteDraftChange::Domain(v) => d.domain = v,
                        RemoteDraftChange::Nla(v) => d.nla = v,
                        RemoteDraftChange::ViaHost(v) => d.via_host_id = v,
                        RemoteDraftChange::Password(v) => {
                            d.password = v;
                            d.clear_password = false;
                        }
                        RemoteDraftChange::ToggleShowPassword => {
                            d.show_password = !d.show_password;
                        }
                        RemoteDraftChange::ClearPassword(v) => {
                            d.clear_password = v;
                            if v {
                                d.password.clear();
                            }
                        }
                    }
                }
            }
            Message::SaveRemoteDesktopDraft => {
                self.save_remote_desktop_draft();
            }
            Message::SaveAndConnectRemoteDesktopDraft => {
                if let Some(id) = self.save_remote_desktop_draft() {
                    self.open_remote_desktop(&id);
                }
            }
            Message::DeleteRemoteDesktop(id) => match self.store.delete_remote_desktop(&id) {
                Ok(()) => {
                    self.drawer = None;
                    self.refresh_vault();
                    self.set_toast(ToastTone::Success, "Remote desktop removed");
                }
                Err(err) => self.set_toast(ToastTone::Danger, err.to_string()),
            },
            _ => {}
        }
    }

    /// Saves the open Remote Desktop drawer and returns the entry's id. On a
    /// problem the drawer stays open and shows it.
    fn save_remote_desktop_draft(&mut self) -> Option<String> {
        let Some(DrawerState::RemoteDesktop(draft)) = &self.drawer else {
            return None;
        };
        let is_rdp = draft.protocol == RemoteProtocol::Rdp;
        let result = parse_optional_port(&draft.port).and_then(|port| {
            // Through an SSH host the desktop usually runs on that same machine.
            let address = match non_empty(&draft.address) {
                Some(address) => address,
                None if draft.via_host_id.is_some() => "127.0.0.1".to_string(),
                None => return Err("Address is required".to_string()),
            };
            if is_rdp && draft.username.trim().is_empty() {
                return Err("Username is required for RDP".to_string());
            }
            self.store
                .save_remote_desktop(RemoteDesktopInput {
                    id: draft.editing_id.clone(),
                    label: draft.label.clone(),
                    protocol: draft.protocol,
                    address,
                    port,
                    username: non_empty(&draft.username).filter(|_| is_rdp),
                    domain: non_empty(&draft.domain).filter(|_| is_rdp),
                    nla: draft.nla,
                    via_host_id: draft.via_host_id.clone(),
                    password: resolve_secret_update(
                        draft.clear_password,
                        &draft.password,
                        draft.editing_id.is_some(),
                    ),
                })
                .map_err(|err| err.to_string())
        });
        match result {
            Ok(saved) => {
                self.drawer = None;
                self.refresh_vault();
                self.set_toast(ToastTone::Success, format!("Saved '{}'", saved.label));
                Some(saved.id)
            }
            Err(msg) => {
                if let Some(DrawerState::RemoteDesktop(draft)) = &mut self.drawer {
                    draft.error = Some(msg);
                }
                None
            }
        }
    }

    /// Saved remote desktops matching the search box.
    pub fn visible_remote_desktops(&self) -> Vec<&RemoteDesktop> {
        let q = self.remote_search.trim().to_lowercase();
        self.remote_desktops
            .iter()
            .filter(|d| {
                q.is_empty()
                    || d.label.to_lowercase().contains(&q)
                    || d.address.to_lowercase().contains(&q)
                    || d.protocol.label().to_lowercase().contains(&q)
                    || d.username
                        .as_deref()
                        .is_some_and(|u| u.to_lowercase().contains(&q))
            })
            .collect()
    }

    pub fn visible_port_forwards(&self) -> Vec<&PortForward> {
        let q = self.pf_search.trim().to_ascii_lowercase();
        let mut out: Vec<&PortForward> = self
            .port_forwards
            .iter()
            .filter(|pf| {
                if pf.vault_id != self.active_vault_id {
                    return false;
                }
                if q.is_empty() {
                    return true;
                }
                let host = self.hosts.iter().find(|h| h.id == pf.host_id);
                pf.label.to_ascii_lowercase().contains(&q)
                    || pf.forward_type.as_str().contains(&q)
                    || pf.bind_port.to_string().contains(&q)
                    || pf.target_port.is_some_and(|p| p.to_string().contains(&q))
                    || pf
                        .target_host
                        .as_deref()
                        .is_some_and(|h| h.to_ascii_lowercase().contains(&q))
                    || host.is_some_and(|h| {
                        h.label.to_ascii_lowercase().contains(&q)
                            || h.address.to_ascii_lowercase().contains(&q)
                    })
            })
            .collect();
        match self.pf_sort {
            PfSortPref::Az => out.sort_by(|a, b| {
                a.label
                    .to_ascii_lowercase()
                    .cmp(&b.label.to_ascii_lowercase())
            }),
            PfSortPref::Za => out.sort_by(|a, b| {
                b.label
                    .to_ascii_lowercase()
                    .cmp(&a.label.to_ascii_lowercase())
            }),
            PfSortPref::Newest => out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at)),
            PfSortPref::Oldest => out.sort_by(|a, b| a.updated_at.cmp(&b.updated_at)),
        }
        out
    }

    fn update_pane_session(
        &mut self,
        tab_id: u64,
        pane_id: u64,
        update: impl FnOnce(&mut PaneSession),
    ) {
        if let Some(tab) = self.sessions.iter_mut().find(|t| t.id == tab_id) {
            if let Some(pane) = find_pane_id_mut(&mut tab.panes, pane_id) {
                update(pane);
                return;
            }
        }
        for tab in &mut self.sessions {
            if let Some(pane) = find_pane_id_mut(&mut tab.panes, pane_id) {
                update(pane);
                return;
            }
        }
    }

    fn submit_active_prompt(&mut self) {
        let Some(modal) = self.active_prompt.take() else {
            return;
        };

        let reply = match &modal.prompt.kind {
            PromptKind::HostKeyNew { .. } | PromptKind::HostKeyChanged { .. } => {
                PromptReply::HostKey(HostKeyDecision::Accept)
            }
            PromptKind::Username { .. } => {
                let name = modal
                    .inputs
                    .first()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                PromptReply::Username(name)
            }
            PromptKind::Password { .. }
            | PromptKind::Passphrase { .. }
            | PromptKind::VncPassword { .. }
            | PromptKind::RdpPassword { .. } => {
                let value = modal.inputs.first().cloned().unwrap_or_default();
                PromptReply::Secret(Some(SecretPromptAnswer {
                    value: Zeroizing::new(value),
                    save: modal.save_to_keychain,
                }))
            }
            PromptKind::KeyboardInteractive { .. } => {
                let answers = modal
                    .inputs
                    .into_iter()
                    .map(Zeroizing::new)
                    .collect::<Vec<_>>();
                PromptReply::KeyboardInteractive(Some(answers))
            }
        };
        modal.prompt.respond(reply);
        self.advance_prompt_queue();
    }

    fn cancel_active_prompt(&mut self) {
        if let Some(modal) = self.active_prompt.take() {
            modal.prompt.cancel();
            self.advance_prompt_queue();
        }
    }

    fn advance_prompt_queue(&mut self) {
        if self.active_prompt.is_none() {
            if let Some(next) = self.prompt_queue.pop_front() {
                self.active_prompt = Some(PromptModalState::from_prompt(next));
            }
        }
    }

    /// Returns `(id, name)` pairs from root group down to `group_id`.
    pub fn group_breadcrumb_trail(&self, group_id: &str) -> Vec<(&str, &str)> {
        let mut trail = Vec::new();
        let mut seen = HashSet::new();
        let mut cursor = Some(group_id);
        while let Some(id) = cursor {
            if !seen.insert(id) {
                break;
            }
            if let Some(group) = self.groups.iter().find(|g| g.id == id) {
                trail.push((group.id.as_str(), group.name.as_str()));
                cursor = group.parent_id.as_deref();
            } else {
                break;
            }
        }
        trail.reverse();
        trail
    }

    /// Filtered groups visible at the current breadcrumb level.
    pub fn visible_groups(&self) -> Vec<&Group> {
        let q = self.search_query.trim().to_ascii_lowercase();
        self.groups
            .iter()
            .filter(|g| {
                if g.vault_id != self.active_vault_id {
                    return false;
                }
                if !q.is_empty() {
                    return g.name.to_ascii_lowercase().contains(&q);
                }
                g.parent_id == self.selected_group_id
            })
            .collect()
    }

    /// Filtered & sorted hosts visible at the current breadcrumb level.
    pub fn visible_hosts(&self) -> Vec<&Host> {
        let q = self.search_query.trim().to_ascii_lowercase();
        let mut out: Vec<&Host> = self
            .hosts
            .iter()
            .filter(|h| {
                if h.vault_id != self.active_vault_id {
                    return false;
                }
                if !self.tag_filters.is_empty() {
                    if !h.tags.iter().any(|t| self.tag_filters.contains(t)) {
                        return false;
                    }
                } else if let Some(ref tag) = self.tag_filter {
                    if !h.tags.iter().any(|t| t == tag) {
                        return false;
                    }
                }
                if !q.is_empty() {
                    return h.label.to_ascii_lowercase().contains(&q)
                        || h.address.to_ascii_lowercase().contains(&q)
                        || h.username
                            .as_deref()
                            .is_some_and(|u| u.to_ascii_lowercase().contains(&q))
                        || h.tags.iter().any(|t| t.to_ascii_lowercase().contains(&q));
                }
                h.group_id == self.selected_group_id
            })
            .collect();

        match self.settings.hosts_sort {
            HostsSortPref::Az => out.sort_by(|a, b| {
                b.favorite.cmp(&a.favorite).then_with(|| {
                    a.label
                        .to_ascii_lowercase()
                        .cmp(&b.label.to_ascii_lowercase())
                })
            }),
            HostsSortPref::Recent => {
                out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
            }
        }
        out
    }

    #[cfg(test)]
    pub fn host_count_in_group(&self, group_id: &str) -> usize {
        self.hosts
            .iter()
            .filter(|h| {
                h.vault_id == self.active_vault_id && h.group_id.as_deref() == Some(group_id)
            })
            .count()
    }

    pub fn host_count_deep(&self, group_id: &str) -> usize {
        let mut visited = HashSet::new();
        let mut stack = vec![group_id.to_string()];
        while let Some(gid) = stack.pop() {
            if !visited.insert(gid.clone()) {
                continue;
            }
            for child in &self.groups {
                if child.vault_id == self.active_vault_id
                    && child.parent_id.as_deref() == Some(gid.as_str())
                {
                    stack.push(child.id.clone());
                }
            }
        }
        self.hosts
            .iter()
            .filter(|h| {
                h.vault_id == self.active_vault_id
                    && h.group_id
                        .as_deref()
                        .is_some_and(|gid| visited.contains(gid))
            })
            .count()
    }

    pub fn group_descendant_ids(&self, group_id: &str) -> HashSet<String> {
        let mut ids = HashSet::new();
        let mut stack = vec![group_id.to_string()];
        while let Some(gid) = stack.pop() {
            if !ids.insert(gid.clone()) {
                continue;
            }
            for child in &self.groups {
                if child.parent_id.as_deref() == Some(gid.as_str()) {
                    stack.push(child.id.clone());
                }
            }
        }
        ids
    }

    pub fn group_path_label(&self, group_id: &str) -> String {
        let mut parts = Vec::new();
        let mut cur = Some(group_id.to_string());
        let mut seen = HashSet::new();
        while let Some(id) = cur {
            if !seen.insert(id.clone()) {
                break;
            }
            if let Some(g) = self.groups.iter().find(|g| g.id == id) {
                parts.push(g.name.clone());
                cur = g.parent_id.clone();
            } else {
                break;
            }
        }
        parts.reverse();
        parts.join(" / ")
    }

    fn save_host_draft_internal(&mut self) -> Option<String> {
        let Some(DrawerState::Host(mut draft)) = self.drawer.take() else {
            return None;
        };
        let port = match parse_optional_port(&draft.port) {
            Ok(p) => p,
            Err(msg) => {
                draft.error = Some(msg);
                self.drawer = Some(DrawerState::Host(draft));
                return None;
            }
        };
        let telnet_port = match parse_optional_port(&draft.telnet_port) {
            Ok(p) => p,
            Err(msg) => {
                draft.error = Some(format!("Telnet {msg}"));
                self.drawer = Some(DrawerState::Host(draft));
                return None;
            }
        };
        let proxy_port = match parse_optional_port(&draft.proxy_port) {
            Ok(p) => p,
            Err(msg) => {
                draft.error = Some(format!("Proxy {msg}"));
                self.drawer = Some(DrawerState::Host(draft));
                return None;
            }
        };
        if draft.proxy_type.is_some() && draft.proxy_host.trim().is_empty() {
            draft.error = Some("Proxy host is required when proxy is enabled.".to_string());
            self.drawer = Some(DrawerState::Host(draft));
            return None;
        }

        let existing = draft
            .editing_id
            .as_deref()
            .and_then(|id| self.hosts.iter().find(|h| h.id == id))
            .cloned();

        let password_update = resolve_secret_update(
            draft.clear_password,
            &draft.password,
            draft.editing_id.is_some(),
        );
        let telnet_password_update = resolve_secret_update(
            draft.clear_telnet_password,
            &draft.telnet_password,
            draft.editing_id.is_some(),
        );
        let proxy_password_update = resolve_secret_update(
            draft.clear_proxy_password,
            &draft.proxy_password,
            draft.editing_id.is_some(),
        );

        let mut tags: Vec<String> = draft
            .tags
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        let pending_tag = draft.tag_input.trim().trim_matches(',').trim();
        if !pending_tag.is_empty() && !tags.iter().any(|t| t.eq_ignore_ascii_case(pending_tag)) {
            tags.push(pending_tag.to_string());
        }

        let input = HostInput {
            id: draft.editing_id.clone(),
            label: draft.label.clone(),
            address: draft.address.clone(),
            port,
            group_id: draft.group_id.clone(),
            tags,
            os_hint: draft.os_hint.clone(),
            username: non_empty(&draft.username),
            password: password_update,
            identity_id: draft.identity_id.clone(),
            key_id: draft.key_id.clone(),
            jump_host_id: draft.jump_host_id.clone(),
            theme: draft.theme.clone(),
            agent_forwarding: draft.agent_forwarding,
            startup_snippet_id: draft.startup_snippet_id.clone(),
            backspace: draft.backspace,
            mosh_enabled: draft.mosh_enabled,
            telnet_enabled: draft.telnet_enabled,
            telnet_port,
            telnet_username: non_empty(&draft.telnet_username),
            telnet_password: telnet_password_update,
            proxy_type: draft.proxy_type,
            proxy_host: non_empty(&draft.proxy_host),
            proxy_port,
            proxy_username: non_empty(&draft.proxy_username),
            proxy_password: proxy_password_update,
            favorite: draft.favorite,
            vault_id: existing
                .as_ref()
                .map_or_else(|| self.active_vault_id.clone(), |h| h.vault_id.clone()),
        };

        match self.store.save_host(input) {
            Ok(saved) => {
                self.refresh_vault();
                self.set_toast(ToastTone::Success, format!("Saved host '{}'", saved.label));
                Some(saved.id)
            }
            Err(err) => {
                draft.error = Some(err.to_string());
                self.drawer = Some(DrawerState::Host(draft));
                None
            }
        }
    }

    fn toggle_host_favorite(&mut self, host_id: &str) {
        let Some(h) = self.hosts.iter().find(|h| h.id == host_id).cloned() else {
            return;
        };
        let input = HostInput {
            id: Some(h.id),
            label: h.label,
            address: h.address,
            port: h.port,
            group_id: h.group_id,
            tags: h.tags,
            os_hint: h.os_hint,
            username: h.username,
            password: SecretUpdate::Keep,
            identity_id: h.identity_id,
            key_id: h.key_id,
            jump_host_id: h.jump_host_id,
            theme: h.theme,
            agent_forwarding: h.agent_forwarding,
            startup_snippet_id: h.startup_snippet_id,
            backspace: h.backspace,
            mosh_enabled: h.mosh_enabled,
            telnet_enabled: h.telnet_enabled,
            telnet_port: h.telnet_port,
            telnet_username: h.telnet_username,
            telnet_password: SecretUpdate::Keep,
            proxy_type: h.proxy_type,
            proxy_host: h.proxy_host,
            proxy_port: h.proxy_port,
            proxy_username: h.proxy_username,
            proxy_password: SecretUpdate::Keep,
            favorite: !h.favorite,
            vault_id: h.vault_id,
        };
        if let Ok(saved) = self.store.save_host(input) {
            self.refresh_vault();
            self.set_toast(
                ToastTone::Success,
                if saved.favorite {
                    format!("Pinned '{}' to Favorites", saved.label)
                } else {
                    format!("Unpinned '{}' from Favorites", saved.label)
                },
            );
        }
    }

    fn duplicate_host(&mut self, host_id: &str) {
        let Some(h) = self.hosts.iter().find(|h| h.id == host_id).cloned() else {
            return;
        };
        let input = HostInput {
            id: None,
            label: format!("{} (Copy)", h.label),
            address: h.address,
            port: h.port,
            group_id: h.group_id,
            tags: h.tags,
            os_hint: h.os_hint,
            username: h.username,
            password: SecretUpdate::Keep,
            identity_id: h.identity_id,
            key_id: h.key_id,
            jump_host_id: h.jump_host_id,
            theme: h.theme,
            agent_forwarding: h.agent_forwarding,
            startup_snippet_id: h.startup_snippet_id,
            backspace: h.backspace,
            mosh_enabled: h.mosh_enabled,
            telnet_enabled: h.telnet_enabled,
            telnet_port: h.telnet_port,
            telnet_username: h.telnet_username,
            telnet_password: SecretUpdate::Keep,
            proxy_type: h.proxy_type,
            proxy_host: h.proxy_host,
            proxy_port: h.proxy_port,
            proxy_username: h.proxy_username,
            proxy_password: SecretUpdate::Keep,
            favorite: false,
            vault_id: h.vault_id,
        };
        match self.store.save_host(input) {
            Ok(saved) => {
                self.refresh_vault();
                self.selected_host_id = Some(saved.id);
                self.set_toast(
                    ToastTone::Success,
                    format!("Duplicated host '{}'", saved.label),
                );
            }
            Err(err) => self.set_toast(ToastTone::Danger, err.to_string()),
        }
    }

    fn apply_external_preview_into_modal(
        modal: &mut ImportModalState,
        preview: ExternalImportPreview,
        source_label: String,
    ) {
        modal.preview_hosts = preview
            .hosts
            .into_iter()
            .enumerate()
            .map(|(i, h)| ImportPreviewHost {
                id: i,
                label: h.label,
                address: h.address,
                port: h.port,
                username: h.username,
                has_password: h.has_password,
                password: h.password,
                identity_file: h.identity_file,
                proxy_jump: h.proxy_jump,
                os_hint: h.os_hint,
                tags: h.tags,
                selected: true,
            })
            .collect();
        modal.preview_keys = preview
            .keys
            .into_iter()
            .enumerate()
            .map(|(i, k)| ImportPreviewKey {
                id: i,
                external_id: k.id,
                label: k.label,
                path: k.path,
                key_type: k.key_type,
                private_key: k.private_key,
                passphrase: k.passphrase,
                selected: true,
            })
            .collect();
        modal.hosts_expanded = true;
        modal.keys_expanded = true;
        modal.needs_vault_passphrase = preview.needs_vault_passphrase;
        modal.source_label = source_label;
        modal.filter.clear();
        modal.error = None;
    }

    fn handle_import_auto_detect(&mut self, target: LocalImportTarget) {
        let Some(modal) = self.import_modal.as_mut() else {
            return;
        };
        let res = match target {
            LocalImportTarget::Termius => read_local_termius(None),
            LocalImportTarget::Tabby => {
                let pw =
                    (!modal.vault_passphrase.is_empty()).then_some(modal.vault_passphrase.as_str());
                read_local_tabby(None, pw)
            }
        };
        match res {
            Ok(preview) => {
                if target == LocalImportTarget::Tabby && preview.needs_vault_passphrase {
                    modal.format = Some(ImportFormat::Tabby);
                    modal.file_path = default_tabby_config_path().to_string_lossy().into_owned();
                    modal.auto_import_source = Some(LocalImportTarget::Tabby);
                    Self::apply_external_preview_into_modal(
                        modal,
                        preview,
                        "Tabby (Local)".to_string(),
                    );
                    modal.step = ImportStep::UploadFile;
                    return;
                }
                if preview.hosts.is_empty() && preview.keys.is_empty() {
                    let name = match target {
                        LocalImportTarget::Termius => "Termius",
                        LocalImportTarget::Tabby => "Tabby",
                    };
                    self.set_toast(
                        ToastTone::Info,
                        format!("No SSH hosts found in local {name}."),
                    );
                    return;
                }
                let label = match target {
                    LocalImportTarget::Termius => "Termius (Local)".to_string(),
                    LocalImportTarget::Tabby => "Tabby (Local)".to_string(),
                };
                modal.format = Some(match target {
                    LocalImportTarget::Termius => ImportFormat::Termius,
                    LocalImportTarget::Tabby => ImportFormat::Tabby,
                });
                modal.auto_import_source = Some(target);
                Self::apply_external_preview_into_modal(modal, preview, label);
                modal.step = ImportStep::Preview;
            }
            Err(err) => {
                let msg = err.to_string();
                modal.error = Some(msg.clone());
                self.set_toast(ToastTone::Danger, msg);
            }
        }
    }

    fn handle_import_unlock_tabby_vault(&mut self) {
        let Some(modal) = self.import_modal.as_mut() else {
            return;
        };
        if modal.vault_passphrase.is_empty() {
            modal.vault_error = Some("Please enter a passphrase.".to_string());
            return;
        }
        let pw = modal.vault_passphrase.clone();
        let preview = if modal.auto_import_source == Some(LocalImportTarget::Tabby) {
            match read_local_tabby(None, Some(&pw)) {
                Ok(p) => p,
                Err(err) => {
                    modal.vault_error = Some(err.to_string());
                    return;
                }
            }
        } else {
            let path_str = modal.file_path.trim().to_string();
            let expanded = if let Some(rest) = path_str.strip_prefix("~/") {
                user_home_dir().join(rest)
            } else {
                PathBuf::from(&path_str)
            };
            let content = match fs::read_to_string(&expanded) {
                Ok(c) => c,
                Err(err) => {
                    modal.vault_error =
                        Some(format!("Failed to read {}: {err}", expanded.display()));
                    return;
                }
            };
            parse_tabby_config(&content, Some(&pw))
        };

        if preview.needs_vault_passphrase {
            modal.vault_error =
                Some("Incorrect passphrase. Could not decrypt Tabby vault.".to_string());
            return;
        }
        let label = if modal.auto_import_source == Some(LocalImportTarget::Tabby) {
            "Tabby (Local)".to_string()
        } else {
            "Tabby".to_string()
        };
        modal.vault_error = None;
        Self::apply_external_preview_into_modal(modal, preview, label);
        modal.step = ImportStep::Preview;
        self.set_toast(ToastTone::Success, "Tabby vault unlocked successfully!");
    }

    fn handle_import_parse_preview(&mut self) {
        let Some(modal) = self.import_modal.as_mut() else {
            return;
        };
        let Some(fmt) = modal.format else {
            modal.error = Some("Select an import format first.".to_string());
            return;
        };
        if fmt == ImportFormat::Tabby
            && modal.needs_vault_passphrase
            && (!modal.preview_hosts.is_empty() || !modal.preview_keys.is_empty())
            && modal.vault_passphrase.is_empty()
        {
            modal.error = None;
            modal.step = ImportStep::Preview;
            return;
        }
        let path_str = modal.file_path.trim().to_string();
        if path_str.is_empty() {
            modal.error = Some("Enter or browse for a file path.".to_string());
            return;
        }
        let expanded = if let Some(rest) = path_str.strip_prefix("~/") {
            user_home_dir().join(rest)
        } else {
            PathBuf::from(&path_str)
        };
        let content = match fs::read_to_string(&expanded) {
            Ok(c) => c,
            Err(err) => {
                modal.error = Some(format!("Failed to read {}: {err}", expanded.display()));
                return;
            }
        };

        if fmt == ImportFormat::LintasJson {
            let pw = (!modal.password.is_empty()).then_some(modal.password.as_str());
            match import_lintas_json(&self.store, &content, pw) {
                Ok(report) => {
                    self.refresh_vault();
                    self.import_modal = None;
                    self.set_toast(ToastTone::Success, describe_report(&report));
                }
                Err(err) => {
                    modal.error = Some(err.to_string());
                }
            }
            return;
        }

        if fmt == ImportFormat::Termius {
            let preview = parse_termius_export(&content);
            if preview.hosts.is_empty() && preview.keys.is_empty() {
                modal.error = Some(format!(
                    "No Termius hosts or keys were detected in {}.",
                    expanded.display()
                ));
                return;
            }
            Self::apply_external_preview_into_modal(modal, preview, "Termius".to_string());
            modal.step = ImportStep::Preview;
            return;
        }

        if fmt == ImportFormat::Tabby {
            let had_pw = !modal.vault_passphrase.is_empty();
            let preview =
                parse_tabby_config(&content, had_pw.then_some(modal.vault_passphrase.as_str()));
            if preview.hosts.is_empty()
                && preview.keys.is_empty()
                && !preview.needs_vault_passphrase
            {
                modal.error = Some(format!(
                    "No Tabby SSH profiles were detected in {}.",
                    expanded.display()
                ));
                return;
            }
            let locked = preview.needs_vault_passphrase;
            Self::apply_external_preview_into_modal(modal, preview, "Tabby".to_string());
            if locked && had_pw {
                modal.vault_error =
                    Some("Incorrect passphrase. Could not decrypt Tabby vault.".to_string());
            }
            modal.step = if locked {
                ImportStep::UploadFile
            } else {
                ImportStep::Preview
            };
            return;
        }

        let candidates: Vec<ImportPreviewHost> = match fmt {
            ImportFormat::SshConfig => {
                let res =
                    parse_ssh_config(&content, &user_home_dir(), |p| fs::read_to_string(p).ok());
                res.hosts
                    .into_iter()
                    .enumerate()
                    .map(|(i, h)| ImportPreviewHost {
                        id: i,
                        label: h.alias,
                        address: h.host_name,
                        port: h.port.unwrap_or(22),
                        username: h.user,
                        password: None,
                        has_password: false,
                        identity_file: h.identity_file.map(|p| p.to_string_lossy().into_owned()),
                        proxy_jump: h.proxy_jump,
                        os_hint: None,
                        tags: vec!["ssh-config".to_string()],
                        selected: true,
                    })
                    .collect()
            }
            ImportFormat::Ansible => match parse_ansible_inventory(&content) {
                Ok(list) => preview_from_cloud(list, "ansible"),
                Err(err) => {
                    modal.error = Some(err.to_string());
                    return;
                }
            },
            ImportFormat::AwsEc2 => match parse_aws_ec2_json(&content) {
                Ok(list) => preview_from_cloud(list, "aws"),
                Err(err) => {
                    modal.error = Some(err.to_string());
                    return;
                }
            },
            ImportFormat::DigitalOcean => match parse_digitalocean_json(&content) {
                Ok(list) => preview_from_cloud(list, "digitalocean"),
                Err(err) => {
                    modal.error = Some(err.to_string());
                    return;
                }
            },
            ImportFormat::Gcp => match parse_gcp_compute_json(&content) {
                Ok(list) => preview_from_cloud(list, "gcp"),
                Err(err) => {
                    modal.error = Some(err.to_string());
                    return;
                }
            },
            ImportFormat::Csv => parse_csv_hosts_preview(&content),
            ImportFormat::Putty => parse_putty_reg_preview(&content),
            ImportFormat::MobaXterm | ImportFormat::SecureCrt => {
                parse_generic_ini_preview(&content, fmt.label().to_ascii_lowercase())
            }
            ImportFormat::LintasJson | ImportFormat::Termius | ImportFormat::Tabby => {
                unreachable!()
            }
        };

        if candidates.is_empty() {
            modal.error = Some(format!(
                "No host entries were detected in {}.",
                expanded.display()
            ));
            return;
        }
        modal.preview_hosts = candidates;
        modal.preview_keys.clear();
        modal.needs_vault_passphrase = false;
        modal.filter.clear();
        modal.error = None;
        modal.step = ImportStep::Preview;
    }

    fn handle_import_commit_selected(&mut self) {
        let Some(modal) = self.import_modal.take() else {
            return;
        };
        let ext_hosts: Vec<ExternalPreviewHost> = modal
            .preview_hosts
            .into_iter()
            .filter(|h| h.selected)
            .map(|h| ExternalPreviewHost {
                id: h.id.to_string(),
                label: h.label,
                address: h.address,
                port: h.port,
                username: h.username,
                has_password: h.has_password,
                password: h.password,
                identity_file: h.identity_file,
                proxy_jump: h.proxy_jump,
                os_hint: h.os_hint,
                tags: h.tags,
            })
            .collect();
        let ext_keys: Vec<ExternalPreviewKey> = modal
            .preview_keys
            .into_iter()
            .filter(|k| k.selected)
            .map(|k| ExternalPreviewKey {
                id: k.external_id,
                label: k.label,
                path: k.path,
                key_type: k.key_type,
                private_key: k.private_key,
                passphrase: k.passphrase,
            })
            .collect();

        if ext_hosts.is_empty() && ext_keys.is_empty() {
            self.set_toast(ToastTone::Warning, "No hosts or keys selected to import");
            return;
        }

        match import_external_selection(
            &self.store,
            &ext_hosts,
            &ext_keys,
            self.selected_group_id.as_deref(),
            self.active_vault_id.as_deref(),
        ) {
            Ok(report) => {
                self.refresh_vault();
                let mut msg = format!("Imported {} host(s)", report.hosts_imported);
                if report.keys_imported > 0 {
                    msg.push_str(&format!(" and {} key(s)", report.keys_imported));
                }
                msg.push_str(" into active vault");
                if report.duplicates_skipped > 0 {
                    msg.push_str(&format!(
                        " ({} duplicate(s) skipped)",
                        report.duplicates_skipped
                    ));
                }
                self.set_toast(ToastTone::Success, msg);
            }
            Err(err) => {
                self.set_toast(ToastTone::Danger, err.to_string());
            }
        }
    }

    pub fn all_tags(&self) -> Vec<String> {
        let mut tags = Vec::new();
        for host in &self.hosts {
            if host.vault_id != self.active_vault_id {
                continue;
            }
            for tag in &host.tags {
                if !tags.contains(tag) {
                    tags.push(tag.clone());
                }
            }
        }
        tags.sort_by_key(|a| a.to_ascii_lowercase());
        tags
    }

    #[cfg(test)]
    pub fn set_logs_dir(&mut self, dir: PathBuf) {
        self.logs_dir = dir;
    }

    fn start_pane_logger(
        &self,
        tab_id: u64,
        pane_id: u64,
        pane_title: &str,
        target: &SessionTarget,
    ) -> Option<SessionLoggerHandle> {
        if !self.settings.log_sessions {
            return None;
        }
        let (session_type, host_id, host_label, target_addr) = match target {
            SessionTarget::Local => (
                SessionLogType::Local,
                None,
                "Local terminal".to_string(),
                "local-pty".to_string(),
            ),
            SessionTarget::SavedHost(id) => {
                let host = self.hosts.iter().find(|h| &h.id == id);
                let session_type = match host {
                    Some(h) if h.telnet_enabled => SessionLogType::Telnet,
                    Some(h) if h.mosh_enabled => SessionLogType::Mosh,
                    _ => SessionLogType::Ssh,
                };
                let label = host
                    .map(|h| h.label.clone())
                    .unwrap_or_else(|| pane_title.to_string());
                let addr = host
                    .map(|h| {
                        let port = if h.telnet_enabled {
                            h.telnet_port.unwrap_or(23)
                        } else {
                            h.port.unwrap_or(22)
                        };
                        format!("{}:{port}", h.address)
                    })
                    .unwrap_or_else(|| pane_title.to_string());
                (session_type, Some(id.clone()), label, addr)
            }
            SessionTarget::QuickSsh {
                host,
                port,
                username,
            } => {
                let target_addr = match username {
                    Some(u) => format!("{u}@{host}:{port}"),
                    None => format!("{host}:{port}"),
                };
                (
                    SessionLogType::Ssh,
                    None,
                    pane_title.to_string(),
                    target_addr,
                )
            }
            SessionTarget::QuickMosh {
                host,
                port,
                username,
            } => {
                let target_addr = match username {
                    Some(u) => format!("{u}@{host}:{port}"),
                    None => format!("{host}:{port}"),
                };
                (
                    SessionLogType::Mosh,
                    None,
                    pane_title.to_string(),
                    target_addr,
                )
            }
            SessionTarget::QuickTelnet {
                host,
                port,
                username,
            } => {
                let target_addr = match username {
                    Some(u) => format!("{u}@{host}:{port}"),
                    None => format!("{host}:{port}"),
                };
                (
                    SessionLogType::Telnet,
                    None,
                    pane_title.to_string(),
                    target_addr,
                )
            }
            SessionTarget::Serial(cfg) => (
                SessionLogType::Serial,
                None,
                pane_title.to_string(),
                format!("{} @ {}", cfg.path, cfg.baud_rate),
            ),
        };

        let meta = SessionLogStartMeta {
            session_id: format!("tab-{tab_id}-pane-{pane_id}"),
            host_id,
            host_label,
            session_type,
            target: target_addr,
            max_log_size_mb: self.settings.max_log_size_mb,
        };
        match SessionLoggerHandle::start(&self.store, &self.logs_dir, meta) {
            Ok(handle) => Some(handle),
            Err(err) => {
                tracing::warn!(error = %err, "failed to start session logger");
                None
            }
        }
    }

    pub fn filtered_notes(&self) -> Vec<&Note> {
        let q = self.notes_ui.search.trim().to_ascii_lowercase();
        self.notes
            .iter()
            .filter(|note| {
                if note.vault_id != self.active_vault_id {
                    return false;
                }
                if let Some(tag) = &self.notes_ui.tag_filter {
                    if !note.tags.iter().any(|t| t == tag) {
                        return false;
                    }
                }
                if q.is_empty() {
                    return true;
                }
                note.title.to_ascii_lowercase().contains(&q)
                    || note.content.to_ascii_lowercase().contains(&q)
                    || note
                        .tags
                        .iter()
                        .any(|t| t.to_ascii_lowercase().contains(&q))
                    || note.host_id.as_deref().is_some_and(|hid| {
                        self.hosts
                            .iter()
                            .any(|h| h.id == hid && h.label.to_ascii_lowercase().contains(&q))
                    })
            })
            .collect()
    }

    pub fn note_tags(&self) -> Vec<String> {
        let mut tags = Vec::new();
        for note in &self.notes {
            if note.vault_id != self.active_vault_id {
                continue;
            }
            for tag in &note.tags {
                if !tags.contains(tag) {
                    tags.push(tag.clone());
                }
            }
        }
        tags.sort_by_key(|a| a.to_ascii_lowercase());
        tags
    }

    pub fn host_label_for_id(&self, host_id: &str) -> Option<&str> {
        self.hosts
            .iter()
            .find(|h| h.id == host_id)
            .map(|h| h.label.as_str())
    }

    fn handle_notes_message(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::NotesSearchChanged(q) => self.notes_ui.search = q,
            Message::NotesTagFilterChanged(tag) => self.notes_ui.tag_filter = tag,
            Message::NotesNew => self.notes_ui.reset_new(),
            Message::NotesSelect(id) => {
                if let Some(note) = self.notes.iter().find(|n| n.id == id).cloned() {
                    self.notes_ui.load_note(&note);
                }
            }
            Message::NotesTitleChanged(title) => {
                self.notes_ui.title = title;
                self.notes_ui.is_editing = true;
                self.notes_ui.dirty = true;
            }
            Message::NotesHostChanged(host_id) => {
                self.notes_ui.host_id = host_id;
                self.notes_ui.is_editing = true;
                self.notes_ui.dirty = true;
            }
            Message::NotesTagsChanged(tags) => {
                self.notes_ui.tags_input = tags;
                self.notes_ui.is_editing = true;
                self.notes_ui.dirty = true;
            }
            Message::NotesViewModeChanged(mode) => self.notes_ui.view_mode = mode,
            Message::NotesEditorAction(action) => {
                let is_edit = action.is_edit();
                self.notes_ui.editor.perform(action);
                if is_edit {
                    self.notes_ui.sync_preview();
                    self.notes_ui.is_editing = true;
                    self.notes_ui.dirty = true;
                }
            }
            Message::NotesEditorDragAutoScroll { lines, drag_point } => {
                if lines != 0 {
                    self.notes_ui
                        .editor
                        .perform(text_editor::Action::Scroll { lines });
                }
                self.notes_ui
                    .editor
                    .perform(text_editor::Action::Drag(drag_point));
            }
            Message::NotesSave => {
                let title = self.notes_ui.title.trim().to_string();
                if title.is_empty() {
                    self.set_toast(ToastTone::Warning, "Note title cannot be empty");
                    return Task::none();
                }
                let content = self.notes_ui.editor.text();
                let tags: Vec<String> = self
                    .notes_ui
                    .tags_input
                    .split(',')
                    .map(|t| t.trim().to_string())
                    .filter(|t| !t.is_empty())
                    .collect();
                let vault_id = self
                    .notes_ui
                    .selected_id
                    .as_deref()
                    .and_then(|id| self.notes.iter().find(|n| n.id == id))
                    .map_or_else(|| self.active_vault_id.clone(), |n| n.vault_id.clone());
                match self.store.save_note(NoteInput {
                    id: self.notes_ui.selected_id.clone(),
                    title,
                    content,
                    tags,
                    vault_id,
                    host_id: self.notes_ui.host_id.clone(),
                }) {
                    Ok(saved) => {
                        self.refresh_vault();
                        self.notes_ui.load_note(&saved);
                        self.set_toast(ToastTone::Success, format!("Saved note '{}'", saved.title));
                    }
                    Err(err) => self.set_toast(ToastTone::Danger, err.to_string()),
                }
            }
            Message::NotesArmDelete => self.notes_ui.confirm_delete = true,
            Message::NotesCancelDelete => self.notes_ui.confirm_delete = false,
            Message::NotesDelete(id) => match self.store.delete_note(&id) {
                Ok(()) => {
                    if self.notes_ui.selected_id.as_deref() == Some(id.as_str()) {
                        self.notes_ui.reset_new();
                        self.notes_ui.is_editing = false;
                    }
                    self.refresh_vault();
                    self.set_toast(ToastTone::Success, "Note deleted");
                }
                Err(err) => self.set_toast(ToastTone::Danger, err.to_string()),
            },
            Message::NotesCopyContent => {
                let text = self.notes_ui.editor.text();
                self.set_toast(ToastTone::Success, "Copied note Markdown to clipboard");
                return clipboard::write(text);
            }
            Message::NotesCopyById(id) => {
                if let Some(note) = self.notes.iter().find(|n| n.id == id) {
                    let text = note.content.clone();
                    self.set_toast(ToastTone::Success, "Copied note content");
                    return clipboard::write(text);
                }
            }
            Message::NotesEditorCopy => {
                if let Some(sel) = self.notes_ui.editor.selection().filter(|s| !s.is_empty()) {
                    self.set_toast(ToastTone::Info, "Copied selection");
                    return clipboard::write(sel);
                }
                let text = self.notes_ui.editor.text();
                if !text.is_empty() {
                    self.set_toast(ToastTone::Info, "Copied note content");
                    return clipboard::write(text);
                }
            }
            Message::NotesEditorCut => {
                if let Some(sel) = self.notes_ui.editor.selection().filter(|s| !s.is_empty()) {
                    self.notes_ui
                        .editor
                        .perform(text_editor::Action::Edit(text_editor::Edit::Delete));
                    self.notes_ui.sync_preview();
                    self.notes_ui.is_editing = true;
                    self.notes_ui.dirty = true;
                    self.set_toast(ToastTone::Info, "Cut selection");
                    return clipboard::write(sel);
                }
            }
            Message::NotesEditorPaste => {
                return clipboard::read().map(Message::NotesClipboardRead);
            }
            Message::NotesClipboardRead(Some(text)) => {
                if !text.is_empty() {
                    self.notes_ui.editor.perform(text_editor::Action::Edit(
                        text_editor::Edit::Paste(Arc::new(text)),
                    ));
                    self.notes_ui.sync_preview();
                    self.notes_ui.is_editing = true;
                    self.notes_ui.dirty = true;
                }
            }
            Message::NotesClipboardRead(None) => {}
            Message::NotesEditorSelectAll => {
                self.notes_ui.editor.perform(text_editor::Action::SelectAll);
            }
            Message::NotesLinkClicked(uri) => {
                self.set_toast(ToastTone::Success, format!("Copied link: {uri}"));
                return clipboard::write(uri);
            }
            _ => {}
        }
        Task::none()
    }

    pub fn refresh_session_logs(&mut self) {
        let search = self.logs_ui.search.trim();
        let search_arg = if search.is_empty() {
            None
        } else {
            Some(search)
        };
        if let Ok(logs) =
            self.store
                .list_session_logs(search_arg, self.logs_ui.protocol_filter, Some(500))
        {
            self.session_logs = logs;
            if let Some(selected_id) = self.logs_ui.selected_id.clone() {
                if !self.session_logs.iter().any(|l| l.id == selected_id) {
                    self.clear_selected_log_view();
                } else {
                    self.load_selected_log_content(&selected_id);
                }
            }
        }
    }

    fn clear_selected_log_view(&mut self) {
        self.logs_ui.selected_id = None;
        self.logs_ui.raw_content.clear();
        self.logs_ui.clean_content.clear();
        self.logs_ui.terminal_lines.clear();
        self.logs_ui.truncated = false;
        self.logs_ui.load_error = None;
    }

    fn load_selected_log_content(&mut self, log_id: &str) {
        const MAX_PREVIEW_BYTES: usize = 2 * 1024 * 1024;
        self.logs_ui.selected_id = Some(log_id.to_string());
        self.logs_ui.load_error = None;
        self.logs_ui.truncated = false;

        let Some(entry) = self.session_logs.iter().find(|l| l.id == log_id).cloned() else {
            self.clear_selected_log_view();
            return;
        };

        let path = Path::new(&entry.file_path);
        let Ok(canon_dir) = fs::canonicalize(&self.logs_dir) else {
            self.logs_ui.raw_content.clear();
            self.logs_ui.clean_content.clear();
            self.logs_ui.terminal_lines.clear();
            self.logs_ui.load_error = Some("Session logs directory does not exist yet".to_string());
            return;
        };
        let Ok(canon_file) = fs::canonicalize(path) else {
            self.logs_ui.raw_content.clear();
            self.logs_ui.clean_content.clear();
            self.logs_ui.terminal_lines.clear();
            self.logs_ui.load_error = Some("Log file is missing on disk".to_string());
            return;
        };
        if !canon_file.starts_with(&canon_dir) {
            self.logs_ui.raw_content.clear();
            self.logs_ui.clean_content.clear();
            self.logs_ui.terminal_lines.clear();
            self.logs_ui.load_error =
                Some("Blocked reading file outside the session logs directory".to_string());
            return;
        }

        match fs::read(&canon_file) {
            Ok(bytes) => {
                let (slice, truncated) = if bytes.len() > MAX_PREVIEW_BYTES {
                    (&bytes[..MAX_PREVIEW_BYTES], true)
                } else {
                    (bytes.as_slice(), false)
                };
                let raw = String::from_utf8_lossy(slice).into_owned();
                let clean = strip_ansi_sequences(&raw);
                let terminal_lines = replay_ansi_log_lines(&raw);
                self.logs_ui.raw_content = raw;
                self.logs_ui.clean_content = clean;
                self.logs_ui.terminal_lines = terminal_lines;
                self.logs_ui.truncated = truncated;
            }
            Err(err) => {
                self.logs_ui.raw_content.clear();
                self.logs_ui.clean_content.clear();
                self.logs_ui.terminal_lines.clear();
                self.logs_ui.load_error = Some(format!("Failed to read log file: {err}"));
            }
        }
    }

    pub fn visible_session_logs(&self) -> Vec<&SessionLog> {
        let mut out: Vec<&SessionLog> = self
            .session_logs
            .iter()
            .filter(|log| !self.logs_ui.saved_only || log.saved)
            .collect();
        if self.logs_ui.sort_desc {
            out.sort_by(|a, b| b.started_at.cmp(&a.started_at));
        } else {
            out.sort_by(|a, b| a.started_at.cmp(&b.started_at));
        }
        out
    }

    pub fn is_log_currently_recording(&self, log_id: &str) -> bool {
        self.sessions.iter().any(|tab| {
            tab.panes
                .iter()
                .any(|(_, pane)| pane.logger.as_ref().is_some_and(|l| l.log_id() == log_id))
        })
    }

    fn handle_remote_message(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::OpenRemoteDesktop(remote_id) => {
                self.open_remote_desktop(&remote_id);
            }
            Message::CloseRemoteTab(tab_id) => {
                self.remote_tabs.retain(|t| t.id != tab_id);
                if self.active_tab == ActiveTab::Remote(tab_id) {
                    self.active_tab = self
                        .remote_tabs
                        .last()
                        .map(|t| ActiveTab::Remote(t.id))
                        .unwrap_or(ActiveTab::Vaults);
                }
            }
            Message::ReconnectRemote(tab_id) => self.reconnect_remote(tab_id),
            Message::RemoteInput(tab_id, mut inputs) => {
                // The picture only sends keys after it was clicked, so a click
                // is what hands it the keyboard.
                if inputs
                    .iter()
                    .any(|i| matches!(i, RemoteInput::Pointer { buttons, .. } if *buttons != 0))
                {
                    self.terminal_keyboard_focused = true;
                }
                let typing = self.remote_receives_keyboard();
                let Some(tab) = self.remote_tabs.iter_mut().find(|t| t.id == tab_id) else {
                    return Task::none();
                };
                // Releases always pass, so no key stays stuck on the remote side.
                if !typing || !matches!(tab.status, RemoteStatus::Connected) {
                    inputs.retain(|i| !matches!(i, RemoteInput::Key { down: true, .. }));
                }
                if let Some((_, held)) = &mut tab.held_input {
                    held.extend(inputs);
                    return Task::none();
                }
                // A Control/Super press starts a copy or paste shortcut: hold
                // the keys until the local clipboard has been read and sent.
                let push_clipboard = tab.clipboard_sync
                    && inputs.iter().any(|i| {
                        matches!(i, RemoteInput::Key { keysym, down: true }
                            if crate::remote::is_clipboard_modifier(*keysym))
                    });
                if push_clipboard {
                    tab.held_input = Some((Instant::now(), inputs));
                    return clipboard::read()
                        .map(move |text| Message::RemoteClipboardLocal(tab_id, text));
                }
                for input in inputs {
                    let _ = tab.input_tx.send(input);
                }
            }
            Message::RemoteClipboardSync(tab_id, on) => {
                if let Some(tab) = self
                    .remote_tabs
                    .iter_mut()
                    .find(|t| t.id == tab_id && t.protocol.supports_clipboard_sync())
                {
                    tab.clipboard_sync = on;
                    tab.last_clipboard = None;
                }
            }
            Message::RemoteClipboardLocal(tab_id, text) => {
                let Some(tab) = self.remote_tabs.iter_mut().find(|t| t.id == tab_id) else {
                    return Task::none();
                };
                let Some(text) = text else {
                    tab.release_held_input();
                    return Task::none();
                };
                let prepared = tab.prepare_local_clipboard(&text);
                if let Ok(Some(ready)) = &prepared {
                    let _ = tab.input_tx.send(RemoteInput::Clipboard(ready.clone()));
                }
                tab.release_held_input();
                match prepared {
                    Ok(_) | Err(crate::remote::ClipboardSkip::Empty) => {}
                    Err(skip) => {
                        let why = match skip {
                            crate::remote::ClipboardSkip::TooLarge => {
                                "the clipboard is too large to sync"
                            }
                            _ => "VNC clipboard sync supports Latin-1 text only",
                        };
                        self.set_toast(ToastTone::Warning, format!("Not synced: {why}."));
                    }
                }
            }
            Message::RemoteFitToWindow(tab_id, on) => {
                if let Some(tab) = self
                    .remote_tabs
                    .iter_mut()
                    .find(|t| t.id == tab_id && t.protocol.supports_fit_to_window())
                {
                    tab.fit_to_window = on;
                    tab.last_fit_request = None;
                    tab.pending_fit = None;
                }
            }
            Message::RemoteViewport(tab_id, width, height) => {
                if let Some(tab) = self.remote_tabs.iter_mut().find(|t| t.id == tab_id) {
                    tab.viewport = (width, height);
                }
            }
            Message::RemoteTick => {
                let now = Instant::now();
                for tab in &mut self.remote_tabs {
                    tab.refresh_image_at(now);
                    if tab
                        .held_input
                        .as_ref()
                        .is_some_and(|(since, _)| now.duration_since(*since) >= CLIPBOARD_HOLD)
                    {
                        tab.release_held_input();
                    }
                    if let Some((width, height)) = tab.fit_request(now) {
                        let _ = tab.input_tx.send(RemoteInput::Resize { width, height });
                    }
                }
            }
            _ => {}
        }
        Task::none()
    }

    fn handle_logs_message(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::LogsSearchChanged(q) => {
                self.logs_ui.search = q;
                if let Ok(profiles) = self.store.list_browser_profiles() {
                    self.browser_profiles = profiles;
                }
                self.refresh_session_logs();
            }
            Message::LogsProtocolFilterChanged(proto) => {
                self.logs_ui.protocol_filter = proto;
                if let Ok(profiles) = self.store.list_browser_profiles() {
                    self.browser_profiles = profiles;
                }
                self.refresh_session_logs();
            }
            Message::LogsToggleSortOrder => {
                self.logs_ui.sort_desc = !self.logs_ui.sort_desc;
            }
            Message::LogsToggleSavedOnly => {
                self.logs_ui.saved_only = !self.logs_ui.saved_only;
            }
            Message::LogsArmClear => {
                self.logs_ui.confirm_clear = true;
            }
            Message::LogsCancelClear => {
                self.logs_ui.confirm_clear = false;
            }
            Message::LogsSelect(id) => {
                self.load_selected_log_content(&id);
            }
            Message::OpenLogTab(log_id) => {
                self.load_selected_log_content(&log_id);
                if let Some(existing) = self.open_log_tabs.iter().find(|t| t.log_id == log_id) {
                    self.active_tab = ActiveTab::Log(existing.id);
                } else {
                    let tab_id = self.next_tab_id;
                    self.next_tab_id += 1;
                    let title = self
                        .session_logs
                        .iter()
                        .find(|l| l.id == log_id)
                        .map(|l| l.host_label.clone())
                        .unwrap_or_else(|| "Session Log".to_string());
                    self.open_log_tabs.push(OpenLogTab {
                        id: tab_id,
                        log_id,
                        title,
                    });
                    self.active_tab = ActiveTab::Log(tab_id);
                }
            }
            Message::CloseLogTab(tab_id) => {
                self.open_log_tabs.retain(|t| t.id != tab_id);
                if self.active_tab == ActiveTab::Log(tab_id) {
                    self.active_tab = self
                        .open_log_tabs
                        .last()
                        .map(|t| ActiveTab::Log(t.id))
                        .unwrap_or(ActiveTab::Vaults);
                }
            }
            Message::LogsRefresh => {
                if let Ok(profiles) = self.store.list_browser_profiles() {
                    self.browser_profiles = profiles;
                }
                self.refresh_session_logs();
            }
            Message::LogsViewModeChanged(mode) => self.logs_ui.view_mode = mode,
            Message::LogsContentFilterChanged(q) => self.logs_ui.content_filter = q,
            Message::LogsToggleSaved(id) => {
                let next_saved = self
                    .session_logs
                    .iter()
                    .find(|l| l.id == id)
                    .map(|l| !l.saved)
                    .unwrap_or(true);
                match self.store.toggle_session_log_saved(&id, next_saved) {
                    Ok(Some(updated)) => {
                        if let Ok(profiles) = self.store.list_browser_profiles() {
                            self.browser_profiles = profiles;
                        }
                        self.refresh_session_logs();
                        let state = if updated.saved {
                            "Pinned session log (protected from pruning)"
                        } else {
                            "Unpinned session log"
                        };
                        self.set_toast(ToastTone::Success, state);
                    }
                    Ok(None) => self.set_toast(ToastTone::Warning, "Session log not found"),
                    Err(err) => self.set_toast(ToastTone::Danger, err.to_string()),
                }
            }
            Message::LogsDelete(id) => match self.store.delete_session_log(&id) {
                Ok(()) => {
                    self.open_log_tabs.retain(|t| t.log_id != id);
                    if let ActiveTab::Log(tab_id) = self.active_tab {
                        if !self.open_log_tabs.iter().any(|t| t.id == tab_id) {
                            self.active_tab = ActiveTab::Vaults;
                        }
                    }
                    if self.logs_ui.selected_id.as_deref() == Some(id.as_str()) {
                        self.clear_selected_log_view();
                    }
                    if let Ok(profiles) = self.store.list_browser_profiles() {
                        self.browser_profiles = profiles;
                    }
                    self.refresh_session_logs();
                    self.set_toast(ToastTone::Success, "Session log deleted");
                }
                Err(err) => self.set_toast(ToastTone::Danger, err.to_string()),
            },
            Message::LogsClearUnsaved => {
                self.logs_ui.confirm_clear = false;
                match self.store.clear_unsaved_session_logs() {
                    Ok(res) => {
                        if let Ok(profiles) = self.store.list_browser_profiles() {
                            self.browser_profiles = profiles;
                        }
                        self.refresh_session_logs();
                        self.set_toast(
                            ToastTone::Success,
                            format!(
                                "Cleared {} unsaved log(s) ({})",
                                res.pruned_count,
                                format_byte_count(res.freed_bytes)
                            ),
                        );
                    }
                    Err(err) => self.set_toast(ToastTone::Danger, err.to_string()),
                }
            }
            Message::LogsPruneOld => {
                match self
                    .store
                    .prune_session_logs(self.settings.log_retention_days)
                {
                    Ok(res) => {
                        if let Ok(profiles) = self.store.list_browser_profiles() {
                            self.browser_profiles = profiles;
                        }
                        self.refresh_session_logs();
                        self.set_toast(
                            ToastTone::Success,
                            format!(
                                "Pruned {} log(s) older than {}d ({})",
                                res.pruned_count,
                                self.settings.log_retention_days,
                                format_byte_count(res.freed_bytes)
                            ),
                        );
                    }
                    Err(err) => self.set_toast(ToastTone::Danger, err.to_string()),
                }
            }
            Message::LogsCopyContent => {
                let content = match self.logs_ui.view_mode {
                    LogViewMode::Terminal | LogViewMode::Clean => {
                        self.logs_ui.clean_content.clone()
                    }
                    LogViewMode::Raw => self.logs_ui.raw_content.clone(),
                };
                self.set_toast(ToastTone::Success, "Copied transcript to clipboard");
                return clipboard::write(content);
            }
            Message::LogsExportPathChanged(path) => self.logs_ui.export_path = path,
            Message::LogsExportSelected => {
                if self.logs_ui.selected_id.is_none() {
                    self.set_toast(ToastTone::Warning, "Select a session log first");
                    return Task::none();
                }
                let raw_path = expand_tilde_path(&self.logs_ui.export_path);
                let safe_path = match assert_local_write_allowed(&raw_path, &self.sftp.policy_ctx())
                {
                    Ok(p) => p,
                    Err(err) => {
                        self.set_toast(ToastTone::Danger, err.to_string());
                        return Task::none();
                    }
                };
                match write_private_file(&safe_path, &self.logs_ui.clean_content) {
                    Ok(()) => self.set_toast(
                        ToastTone::Success,
                        format!(
                            "Exported clean transcript (0600) to {}",
                            safe_path.display()
                        ),
                    ),
                    Err(err) => self.set_toast(ToastTone::Danger, err.to_string()),
                }
            }
            _ => {}
        }
        Task::none()
    }

    fn handle_window_shortcut(
        &mut self,
        win_id: window::Id,
        shortcut: WindowShortcut,
    ) -> Task<Message> {
        if self.dialog_is_open() || self.remote_keeps_shortcuts(win_id) {
            return Task::none();
        }
        let detached = self
            .detached_windows
            .iter()
            .find(|w| w.window_id == win_id)
            .map(|w| ActiveTab::Session(w.active_session_id));
        let owner = detached.map(|_| win_id);
        let current = detached.unwrap_or(self.active_tab);
        // Menus belong to the tab that is about to change.
        self.context_menu = None;
        self.split_menu = None;
        match shortcut {
            WindowShortcut::NewLocalTerminal => {
                self.open_local_tab_in_window(owner);
                unfocus_all_inputs()
            }
            WindowShortcut::ToggleAi => {
                let toggle = self.update(Message::ToggleAiPanel);
                // The assistant is shown in the main window only.
                match self.main_window_id {
                    Some(main) if owner.is_some() && self.ai_panel.open => {
                        Task::batch([toggle, window::gain_focus(main)])
                    }
                    _ => toggle,
                }
            }
            WindowShortcut::CloseTab => match current {
                ActiveTab::Session(tab_id) => {
                    let focused = self
                        .sessions
                        .iter()
                        .find(|t| t.id == tab_id)
                        .map(|t| t.focused_pane);
                    match focused {
                        Some(pane) => self.close_pane_in_tab(tab_id, pane),
                        None => Task::none(),
                    }
                }
                ActiveTab::Settings => self.update(Message::ActivateTab(ActiveTab::Vaults)),
                other => self.close_active_tab_entry(other),
            },
            WindowShortcut::GoToTab(number) => {
                let tab = number
                    .checked_sub(1)
                    .and_then(|i| self.window_tabs(owner).get(i).copied());
                self.show_tab_from_keyboard(owner, tab)
            }
            WindowShortcut::NextTab | WindowShortcut::PreviousTab => {
                let mut tabs = self.window_tabs(owner);
                // The tab of Settings is only there while it is shown.
                if current == ActiveTab::Settings {
                    tabs.insert(2, current);
                }
                let step = if shortcut == WindowShortcut::NextTab {
                    1
                } else {
                    tabs.len().saturating_sub(1)
                };
                let tab = tabs
                    .iter()
                    .position(|t| *t == current)
                    .map(|i| tabs[(i + step) % tabs.len()]);
                self.show_tab_from_keyboard(owner, tab)
            }
        }
    }

    /// The tabs of a window from left to right, without the passing one of Settings.
    fn window_tabs(&self, owner_win: Option<window::Id>) -> Vec<ActiveTab> {
        let mut tabs = match owner_win {
            Some(_) => Vec::new(),
            None => vec![ActiveTab::Vaults, ActiveTab::Sftp],
        };
        tabs.extend(self.window_closable_tabs(owner_win));
        tabs
    }

    fn show_tab_from_keyboard(
        &mut self,
        owner: Option<window::Id>,
        tab: Option<ActiveTab>,
    ) -> Task<Message> {
        let Some(tab) = tab else {
            return Task::none();
        };
        if let (Some(_), ActiveTab::Session(tab_id)) = (owner, tab) {
            // Left over from dragging a tab; it is meant for the mouse.
            self.suppress_next_tab_activate = false;
            return self.update(Message::ActivateTabInWindow(owner, tab_id));
        }
        let show = self.update(Message::ActivateTab(tab));
        if matches!(tab, ActiveTab::Remote(_)) {
            // A remote desktop takes the keyboard when it is clicked. Until then
            // the same keys must lead on to the next tab.
            self.terminal_keyboard_focused = false;
        }
        Task::batch([unfocus_all_inputs(), show])
    }

    fn handle_global_key(
        &mut self,
        win_id: window::Id,
        key: keyboard::Key,
        modifiers: keyboard::Modifiers,
    ) -> Task<Message> {
        let is_macos = cfg!(target_os = "macos");
        if is_command_palette_shortcut(&key, modifiers, is_macos) {
            if self.command_palette.open {
                self.command_palette.open = false;
                return Task::none();
            } else {
                self.command_palette.open = true;
                self.command_palette.query.clear();
                self.command_palette.selected_index = 0;
                return operation::focus(WidgetId::new(COMMAND_PALETTE_INPUT_ID));
            }
        }
        let remote_has_keyboard = self.remote_keeps_shortcuts(win_id);
        if is_settings_shortcut(&key, modifiers, is_macos) && !remote_has_keyboard {
            self.command_palette.open = false;
            let open = self.update(Message::ActivateTab(ActiveTab::Settings));
            // Settings are shown in the main window only.
            return match self.main_window_id {
                Some(main) if main != win_id => Task::batch([open, window::gain_focus(main)]),
                _ => open,
            };
        }
        if self.renaming_tab.is_none()
            && !self.command_palette.open
            && self.active_prompt.is_none()
            && self.autopilot_dialog.is_none()
            && self.active_snippet_run.is_none()
            && self.terminal_keyboard_focused
        {
            if let Some(shortcut) = match_terminal_shortcut(&key, modifiers, is_macos) {
                if let Some(tab_id) = self.active_session_for_window(win_id) {
                    if let Some(focused) = self
                        .sessions
                        .iter()
                        .find(|t| t.id == tab_id)
                        .map(|t| t.focused_pane)
                    {
                        match shortcut {
                            TerminalShortcut::SplitRight => {
                                self.split_tab_with_target(tab_id, focused, Axis::Vertical, None);
                                return Task::none();
                            }
                            TerminalShortcut::SplitDown => {
                                self.split_tab_with_target(tab_id, focused, Axis::Horizontal, None);
                                return Task::none();
                            }
                        }
                    }
                }
            }
        }
        if matches!(self.active_tab, ActiveTab::Sftp) {
            let is_hidden_toggle = if is_macos {
                modifiers.logo()
                    && modifiers.shift()
                    && matches!(key.as_ref(), keyboard::Key::Character(c) if c == ".")
            } else {
                modifiers.control()
                    && !modifiers.alt()
                    && !modifiers.shift()
                    && matches!(key.as_ref(), keyboard::Key::Character(c) if c.eq_ignore_ascii_case("h"))
            };
            if is_hidden_toggle {
                return self.update(Message::SftpToggleHiddenAll);
            }
        }
        if is_broadcast_shortcut(&key, modifiers, is_macos) && !remote_has_keyboard {
            self.toggle_broadcast();
            return Task::none();
        }
        if self.renaming_tab.is_some()
            && matches!(
                key.as_ref(),
                keyboard::Key::Named(keyboard::key::Named::Escape)
            )
        {
            self.renaming_tab = None;
            return Task::none();
        }
        if !self.command_palette.open
            && self.import_modal.is_some()
            && matches!(
                key.as_ref(),
                keyboard::Key::Named(keyboard::key::Named::Escape)
            )
        {
            self.import_modal = None;
            return Task::none();
        }
        if !self.command_palette.open
            && self.remove_confirm_modal.is_some()
            && matches!(
                key.as_ref(),
                keyboard::Key::Named(keyboard::key::Named::Escape)
            )
        {
            self.remove_confirm_modal = None;
            return Task::none();
        }
        if !self.command_palette.open
            && self.context_menu.is_some()
            && matches!(
                key.as_ref(),
                keyboard::Key::Named(keyboard::key::Named::Escape)
            )
        {
            self.context_menu = None;
            return Task::none();
        }
        if !self.command_palette.open
            && self.new_team_vault_modal.is_some()
            && matches!(
                key.as_ref(),
                keyboard::Key::Named(keyboard::key::Named::Escape)
            )
        {
            self.new_team_vault_modal = None;
            return Task::none();
        }
        if !self.command_palette.open
            && self.autopilot_dialog.is_some()
            && matches!(
                key.as_ref(),
                keyboard::Key::Named(keyboard::key::Named::Escape)
            )
        {
            self.autopilot_dialog = None;
            return Task::none();
        }
        if !self.command_palette.open
            && (self.vault_switcher_open
                || self.new_host_menu_open
                || self.drawer_more_menu_open
                || self.keychain_new_menu_open
                || self.pf_new_menu_open
                || self.pf_sort_menu_open
                || self.sftp.left.actions_menu_open
                || self.sftp.left.bookmarks_menu_open
                || self.sftp.right.actions_menu_open
                || self.sftp.right.bookmarks_menu_open
                || self.split_menu.is_some()
                || self.ai_mode_menu_open)
            && matches!(
                key.as_ref(),
                keyboard::Key::Named(keyboard::key::Named::Escape)
            )
        {
            self.vault_switcher_open = false;
            self.new_host_menu_open = false;
            self.drawer_more_menu_open = false;
            self.keychain_new_menu_open = false;
            self.pf_new_menu_open = false;
            self.pf_sort_menu_open = false;
            self.sftp.left.actions_menu_open = false;
            self.sftp.left.bookmarks_menu_open = false;
            self.sftp.right.actions_menu_open = false;
            self.sftp.right.bookmarks_menu_open = false;
            self.split_menu = None;
            self.ai_mode_menu_open = false;
            return Task::none();
        }
        if self.command_palette.open {
            if let keyboard::Key::Named(named) = key.as_ref() {
                match named {
                    keyboard::key::Named::Escape => {
                        self.command_palette.open = false;
                    }
                    keyboard::key::Named::ArrowDown => {
                        self.move_command_palette_selection(1);
                    }
                    keyboard::key::Named::ArrowUp => {
                        self.move_command_palette_selection(-1);
                    }
                    keyboard::key::Named::Enter => {
                        if let Some(action) = self
                            .filtered_palette_entries()
                            .get(self.command_palette.selected_index)
                            .map(|e| e.action.clone())
                        {
                            return self.run_palette_action(action);
                        }
                    }
                    _ => {}
                }
            }
        }
        Task::none()
    }

    fn toggle_broadcast(&mut self) {
        self.set_broadcast_enabled(!self.broadcast.enabled);
    }

    fn set_broadcast_enabled(&mut self, enabled: bool) {
        self.broadcast.enabled = enabled;
        if enabled {
            let count = self.active_broadcast_count();
            let scope_label = match self.broadcast.scope {
                BroadcastScope::CurrentTab => "current tab",
                BroadcastScope::AllTabs => "all tabs",
            };
            self.set_toast(
                ToastTone::Success,
                format!("Broadcast Input ON ({scope_label}: {count} pane(s))"),
            );
        } else {
            self.set_toast(ToastTone::Success, "Broadcast Input OFF");
        }
    }

    fn active_broadcast_count(&self) -> usize {
        if let ActiveTab::Session(tab_id) = self.active_tab {
            self.broadcast_target_count(tab_id)
        } else {
            match self.broadcast.scope {
                BroadcastScope::CurrentTab => self
                    .sessions
                    .first()
                    .map(|t| t.panes.iter().filter(|(_, p)| p.cmd_tx.is_some()).count())
                    .unwrap_or(0),
                BroadcastScope::AllTabs => self
                    .sessions
                    .iter()
                    .flat_map(|t| t.panes.iter())
                    .filter(|(_, p)| p.cmd_tx.is_some())
                    .count(),
            }
        }
    }

    pub fn broadcast_target_count(&self, tab_id: u64) -> usize {
        match self.broadcast.scope {
            BroadcastScope::CurrentTab => self
                .sessions
                .iter()
                .find(|t| t.id == tab_id)
                .map(|t| t.panes.iter().filter(|(_, p)| p.cmd_tx.is_some()).count())
                .unwrap_or(0),
            BroadcastScope::AllTabs => self
                .sessions
                .iter()
                .flat_map(|t| t.panes.iter())
                .filter(|(_, p)| p.cmd_tx.is_some())
                .count(),
        }
    }

    pub fn is_pane_broadcast_target(&self, tab_id: u64, pane_id: u64) -> bool {
        if !self.broadcast.enabled {
            return false;
        }
        match self.broadcast.scope {
            BroadcastScope::AllTabs => self
                .sessions
                .iter()
                .flat_map(|t| t.panes.iter())
                .any(|(_, p)| p.id == pane_id && p.cmd_tx.is_some()),
            BroadcastScope::CurrentTab => self
                .sessions
                .iter()
                .find(|t| t.id == tab_id)
                .is_some_and(|t| {
                    t.panes
                        .iter()
                        .any(|(_, p)| p.id == pane_id && p.cmd_tx.is_some())
                }),
        }
    }

    fn dispatch_terminal_bytes(&mut self, tab_id: u64, source_pane: pane_grid::Pane, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        if self.broadcast.enabled {
            match self.broadcast.scope {
                BroadcastScope::CurrentTab => {
                    if let Some(tab) = self.sessions.iter_mut().find(|t| t.id == tab_id) {
                        for (_, session) in tab.panes.iter_mut() {
                            if let Some(tx) = &session.cmd_tx {
                                session.engine.scroll_display(-100_000);
                                let _ = tx.send(SessionCommand::Write(bytes.to_vec()));
                                session.snapshot = session.engine.snapshot();
                                session.cache.clear();
                            }
                        }
                    }
                }
                BroadcastScope::AllTabs => {
                    for tab in &mut self.sessions {
                        for (_, session) in tab.panes.iter_mut() {
                            if let Some(tx) = &session.cmd_tx {
                                session.engine.scroll_display(-100_000);
                                let _ = tx.send(SessionCommand::Write(bytes.to_vec()));
                                session.snapshot = session.engine.snapshot();
                                session.cache.clear();
                            }
                        }
                    }
                }
            }
            return;
        }

        if let Some(tab) = self.sessions.iter_mut().find(|t| t.id == tab_id) {
            if let Some(session) = tab.panes.get_mut(source_pane) {
                session.engine.scroll_display(-100_000);
                if let Some(tx) = &session.cmd_tx {
                    let _ = tx.send(SessionCommand::Write(bytes.to_vec()));
                }
                session.snapshot = session.engine.snapshot();
                session.cache.clear();
            }
        }
    }

    fn update_pane_command_tracker(&mut self, tab_id: u64, pane: pane_grid::Pane, bytes: &[u8]) {
        let mut alt_screen = false;
        let mut line_buffer = String::new();
        let mut dismissed = false;
        let mut found = false;

        if let Some(tab) = self.sessions.iter().find(|t| t.id == tab_id) {
            if let Some(session) = tab.panes.get(pane) {
                alt_screen = session.snapshot.is_alt_screen;
                line_buffer = session.autocomplete.line_buffer.clone();
                dismissed = session.autocomplete.dismissed;
                found = true;
            }
        }
        if !found {
            return;
        }

        if alt_screen {
            self.update_grid_pane(tab_id, pane, |session| {
                session.autocomplete.line_buffer.clear();
                session.autocomplete.suggestions.clear();
                session.autocomplete.selected_index = 0;
                session.autocomplete.navigating = false;
                session.autocomplete.dismissed = false;
            });
            return;
        }

        let mut committed_cmd: Option<String> = None;
        if bytes.contains(&b'\r') || bytes.contains(&b'\n') {
            if !line_buffer.is_empty() {
                committed_cmd = Some(std::mem::take(&mut line_buffer));
            }
            dismissed = false;
        } else if bytes.contains(&0x03)
            || bytes.contains(&0x04)
            || bytes.contains(&0x15)
            || bytes.starts_with(b"\x1b")
        {
            line_buffer.clear();
            dismissed = false;
        } else if bytes.contains(&b'\t') {
            // Plain Tab runs default shell completion and dismisses the suggestion popup.
            dismissed = true;
        } else if bytes == b"\x7f" || bytes == b"\x08" {
            line_buffer.pop();
            dismissed = false;
        } else if bytes == b"\x17" {
            while line_buffer.ends_with(' ') {
                line_buffer.pop();
            }
            while line_buffer.chars().last().is_some_and(|c| c != ' ') {
                line_buffer.pop();
            }
            dismissed = false;
        } else if let Ok(text) = std::str::from_utf8(bytes) {
            if !text.chars().any(char::is_control) {
                line_buffer.push_str(text);
                dismissed = false;
            }
        }

        if let Some(cmd) = committed_cmd {
            if self.settings.save_command_history
                && record_command_history(&mut self.settings.command_history, &cmd, 200)
            {
                let _ = self.store.save_settings(&self.settings);
            }
        }

        let suggestions = if self.settings.terminal_autocomplete && !dismissed {
            compute_suggestions(
                &line_buffer,
                &self.snippets,
                &self.settings.command_history,
                8,
            )
        } else {
            Vec::new()
        };

        self.update_grid_pane(tab_id, pane, |session| {
            session.autocomplete.line_buffer = line_buffer;
            session.autocomplete.suggestions = suggestions;
            session.autocomplete.selected_index = 0;
            session.autocomplete.navigating = false;
            session.autocomplete.dismissed = dismissed;
        });
    }

    fn accept_pane_autocomplete(
        &mut self,
        tab_id: u64,
        pane: pane_grid::Pane,
        explicit_idx: Option<usize>,
    ) {
        let pick: Option<(AutocompleteSuggestion, BackspaceMode)> = self
            .sessions
            .iter()
            .find(|t| t.id == tab_id)
            .and_then(|t| t.panes.get(pane))
            .and_then(|session| {
                let idx = explicit_idx.unwrap_or(session.autocomplete.selected_index);
                session
                    .autocomplete
                    .suggestions
                    .get(idx)
                    .cloned()
                    .map(|s| (s, session.backspace))
            });

        let Some((suggestion, backspace)) = pick else {
            return;
        };

        let bs_byte = match backspace {
            BackspaceMode::CtrlH => 0x08u8,
            BackspaceMode::Default | BackspaceMode::Ascii127 => 0x7fu8,
        };
        let mut payload = vec![bs_byte; suggestion.replace_len];
        payload.extend_from_slice(suggestion.insert_text.as_bytes());
        self.dispatch_terminal_bytes(tab_id, pane, &payload);

        self.update_grid_pane(tab_id, pane, |session| {
            for _ in 0..suggestion.replace_len {
                session.autocomplete.line_buffer.pop();
            }
            session
                .autocomplete
                .line_buffer
                .push_str(&suggestion.insert_text);
            session.autocomplete.suggestions.clear();
            session.autocomplete.selected_index = 0;
            session.autocomplete.navigating = false;
            session.autocomplete.dismissed = false;
        });
    }

    pub fn filtered_palette_entries(&self) -> Vec<PaletteEntry> {
        let mut entries = Vec::new();
        entries.push(PaletteEntry {
            category: "Commands",
            title: "New local terminal".to_string(),
            subtitle: "Open a new local shell tab".to_string(),
            action: PaletteAction::NewLocalTerminal,
        });
        entries.push(PaletteEntry {
            category: "Commands",
            title: format!(
                "{} Broadcast Input ({})",
                if self.broadcast.enabled {
                    "Disable"
                } else {
                    "Enable"
                },
                shortcut_hint(ShortcutHint::Broadcast, cfg!(target_os = "macos"))
            ),
            subtitle: "Send typed keystrokes simultaneously across multiple panes".to_string(),
            action: PaletteAction::ToggleBroadcast,
        });
        entries.push(PaletteEntry {
            category: "Commands",
            title: "Broadcast Scope: Current Tab".to_string(),
            subtitle: "Limit broadcast input to panes in the active tab".to_string(),
            action: PaletteAction::SetBroadcastScope(BroadcastScope::CurrentTab),
        });
        entries.push(PaletteEntry {
            category: "Commands",
            title: "Broadcast Scope: All Tabs".to_string(),
            subtitle: "Broadcast input to connected panes across every open tab".to_string(),
            action: PaletteAction::SetBroadcastScope(BroadcastScope::AllTabs),
        });
        if matches!(self.active_tab, ActiveTab::Session(_)) {
            entries.push(PaletteEntry {
                category: "Commands",
                title: "Split Pane Right".to_string(),
                subtitle: "Split active terminal horizontally into side-by-side panes".to_string(),
                action: PaletteAction::SplitVertical,
            });
            entries.push(PaletteEntry {
                category: "Commands",
                title: "Split Pane Down".to_string(),
                subtitle: "Split active terminal vertically into stacked panes".to_string(),
                action: PaletteAction::SplitHorizontal,
            });
            entries.push(PaletteEntry {
                category: "Commands",
                title: "Toggle Session Inspector Drawer".to_string(),
                subtitle: "Open or close split controls, snippets, and broadcasts".to_string(),
                action: PaletteAction::ToggleTerminalDrawer,
            });
        }
        entries.push(PaletteEntry {
            category: "Commands",
            title: "New Host…".to_string(),
            subtitle: "Create an SSH, Mosh, or Telnet host entry".to_string(),
            action: PaletteAction::OpenNewHostDrawer,
        });
        entries.push(PaletteEntry {
            category: "Commands",
            title: "Open Serial Port Connection…".to_string(),
            subtitle: "Scan and connect to USB/UART serial consoles".to_string(),
            action: PaletteAction::OpenSerialDrawer,
        });
        entries.push(PaletteEntry {
            category: "Commands",
            title: "New Markdown Note".to_string(),
            subtitle: "Create a new Vault Markdown runbook or note".to_string(),
            action: PaletteAction::OpenNewNote,
        });
        entries.push(PaletteEntry {
            category: "Commands",
            title: "Toggle Light / Dark UI Theme".to_string(),
            subtitle: "Switch between Light and Dark application palettes".to_string(),
            action: PaletteAction::ToggleTheme,
        });

        entries.push(PaletteEntry {
            category: "Commands",
            title: "Toggle AI Assistant Sidebar".to_string(),
            subtitle: "Ask BYOK AI about active terminal output and risk-checked commands"
                .to_string(),
            action: PaletteAction::ToggleAiPanel,
        });
        entries.push(PaletteEntry {
            category: "Navigation",
            title: "Open AI Assistant Settings".to_string(),
            subtitle: "Configure Ollama, OpenAI, Anthropic, Gemini, and Keychain API key"
                .to_string(),
            action: PaletteAction::OpenAiSettings,
        });
        entries.push(PaletteEntry {
            category: "Commands",
            title: "Sync Team Vaults Now".to_string(),
            subtitle: "Encrypt and synchronize all shared E2EE Team Vaults".to_string(),
            action: PaletteAction::SyncTeamVaults,
        });
        entries.push(PaletteEntry {
            category: "Navigation",
            title: "Open Team Sync Settings".to_string(),
            subtitle: "Sign in, manage shared vaults, invites, and X25519 key sharing".to_string(),
            action: PaletteAction::OpenTeamSyncSettings,
        });
        entries.push(PaletteEntry {
            category: "Commands",
            title: "Import Cloud / Ansible Inventory".to_string(),
            subtitle: "Import hosts from Ansible, AWS EC2, DigitalOcean, or GCP".to_string(),
            action: PaletteAction::OpenDataImportSettings,
        });

        let nav_targets = [
            (
                VaultSection::Hosts,
                "Hosts",
                "Browse saved SSH, Mosh, and Telnet hosts",
            ),
            (
                VaultSection::RemoteDesktop,
                "Remote Desktop",
                "Connect to saved VNC and RDP desktops",
            ),
            (
                VaultSection::Keychain,
                "Keychain",
                "Manage identities and SSH keys",
            ),
            (
                VaultSection::PortForwarding,
                "Port Forwarding",
                "Configure Local, Remote, and SOCKS5 tunnels",
            ),
            (
                VaultSection::Snippets,
                "Snippets",
                "Manage and run reusable command templates",
            ),
            (
                VaultSection::KnownHosts,
                "Known Hosts",
                "Inspect trusted host key fingerprints",
            ),
            (
                VaultSection::Notes,
                "Notes",
                "Browse and edit Markdown Vault notes",
            ),
            (
                VaultSection::Logs,
                "Logs",
                "Inspect and export 0600 session transcripts",
            ),
            (
                VaultSection::Browser,
                "Browser",
                "Open isolated multi-tab AI Web Browser",
            ),
            (
                VaultSection::Hermes,
                "Hermes Agent",
                "AI terminal assistant and bounded Autopilot mode",
            ),
        ];
        for (section, label, desc) in nav_targets {
            entries.push(PaletteEntry {
                category: "Navigation",
                title: format!("Go to {label}"),
                subtitle: desc.to_string(),
                action: PaletteAction::OpenSection(section),
            });
        }
        entries.push(PaletteEntry {
            category: "Navigation",
            title: "Open SFTP File Manager".to_string(),
            subtitle: "Dual-pane local and remote SSH file browser".to_string(),
            action: PaletteAction::OpenSftp,
        });
        entries.push(PaletteEntry {
            category: "Navigation",
            title: "Open Settings".to_string(),
            subtitle: "Appearance, terminal font, logging, and import/export".to_string(),
            action: PaletteAction::OpenSettings,
        });

        for host in &self.hosts {
            let port = if host.telnet_enabled {
                host.telnet_port.unwrap_or(23)
            } else {
                host.port.unwrap_or(22)
            };
            let proto = if host.telnet_enabled {
                "Telnet"
            } else if host.mosh_enabled {
                "Mosh"
            } else {
                "SSH"
            };
            entries.push(PaletteEntry {
                category: "Hosts",
                title: host.label.clone(),
                subtitle: format!("{proto} · {}:{}", host.address, port),
                action: PaletteAction::ConnectHost(host.id.clone()),
            });
        }

        for snippet in &self.snippets {
            let first_line = snippet
                .text
                .lines()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("")
                .trim()
                .to_string();
            entries.push(PaletteEntry {
                category: "Snippets",
                title: snippet.label.clone(),
                subtitle: first_line,
                action: PaletteAction::RunSnippet(snippet.id.clone()),
            });
        }

        for theme in TERMINAL_THEMES {
            entries.push(PaletteEntry {
                category: "Themes",
                title: format!("Theme: {}", theme.name),
                subtitle: "Apply terminal color palette".to_string(),
                action: PaletteAction::ApplyTerminalTheme(theme.id.to_string()),
            });
        }

        let query = self.command_palette.query.trim();
        let mut scored: Vec<(i32, usize, PaletteEntry)> = entries
            .into_iter()
            .enumerate()
            .filter_map(|(idx, entry)| {
                let haystack = format!("{} {} {}", entry.category, entry.title, entry.subtitle);
                fuzzy_score(query, &haystack).map(|score| (score, idx, entry))
            })
            .collect();

        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        scored
            .into_iter()
            .take(40)
            .map(|(_, _, entry)| entry)
            .collect()
    }

    fn move_command_palette_selection(&mut self, delta: i32) {
        let len = self.filtered_palette_entries().len();
        if len == 0 {
            self.command_palette.selected_index = 0;
            return;
        }
        let cur = self.command_palette.selected_index.min(len - 1) as isize;
        let next = (cur + delta as isize).rem_euclid(len as isize) as usize;
        self.command_palette.selected_index = next;
    }

    fn run_palette_action(&mut self, action: PaletteAction) -> Task<Message> {
        self.command_palette.open = false;
        match action {
            PaletteAction::NewLocalTerminal => self.update(Message::OpenNewLocalTab),
            PaletteAction::ToggleBroadcast => self.update(Message::ToggleBroadcast),
            PaletteAction::SetBroadcastScope(scope) => {
                self.broadcast.enabled = true;
                self.update(Message::SetBroadcastScope(scope))
            }
            PaletteAction::SplitVertical => {
                self.update(Message::SplitActiveSession(Axis::Vertical))
            }
            PaletteAction::SplitHorizontal => {
                self.update(Message::SplitActiveSession(Axis::Horizontal))
            }
            PaletteAction::ToggleTerminalDrawer => self.update(Message::ToggleTerminalDrawer),
            PaletteAction::ToggleTheme => self.update(Message::ToggleTheme),
            PaletteAction::OpenSection(section) => self.update(Message::SelectSection(section)),
            PaletteAction::OpenSftp => self.update(Message::ActivateTab(ActiveTab::Sftp)),
            PaletteAction::OpenSettings => self.update(Message::ActivateTab(ActiveTab::Settings)),
            PaletteAction::ConnectHost(id) => self.update(Message::OpenHostTerminal(id)),
            PaletteAction::RunSnippet(id) => self.update(Message::RunSnippet(id)),
            PaletteAction::ApplyTerminalTheme(id) => {
                if let ActiveTab::Session(tab_id) = self.active_tab {
                    self.update(Message::SetActiveTerminalTheme(tab_id, id))
                } else {
                    self.update(Message::SetTerminalTheme(id))
                }
            }
            PaletteAction::OpenNewHostDrawer => self.update(Message::OpenNewHostDrawer),
            PaletteAction::OpenSerialDrawer => self.update(Message::OpenSerialDrawer),
            PaletteAction::OpenNewNote => {
                let _ = self.update(Message::SelectSection(VaultSection::Notes));
                self.update(Message::NotesNew)
            }
            PaletteAction::ToggleAiPanel => self.update(Message::ToggleAiPanel),
            PaletteAction::OpenAiSettings => {
                self.active_settings_section = SettingsSection::Ai;
                self.update(Message::ActivateTab(ActiveTab::Settings))
            }
            PaletteAction::SyncTeamVaults => self.update(Message::SyncNowAll),
            PaletteAction::OpenTeamSyncSettings => self.update(Message::OpenTeamSyncSettings),
            PaletteAction::OpenDataImportSettings => self.update(Message::OpenDataImportSettings),
        }
    }

    #[cfg(test)]
    pub fn set_ai_logs_dir(&mut self, dir: PathBuf) {
        self.ai_logs_dir = dir;
    }

    fn focused_terminal_context(&self) -> Option<String> {
        let tab = match self.active_tab {
            ActiveTab::Session(id) => self.sessions.iter().find(|t| t.id == id),
            _ => self.sessions.last(),
        }?;
        let pane = tab.panes.get(tab.focused_pane)?;
        let lines: Vec<String> = pane
            .snapshot
            .rows
            .iter()
            .map(|row| {
                row.iter()
                    .filter(|cell| !cell.wide_char_spacer)
                    .map(|cell| cell.ch)
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .filter(|line| !line.is_empty())
            .collect();
        if lines.is_empty() {
            None
        } else {
            Some(lines.join("\n"))
        }
    }

    fn active_session_audit_meta(&self) -> (String, Option<String>) {
        let tab = match self.active_tab {
            ActiveTab::Session(id) => self.sessions.iter().find(|t| t.id == id),
            _ => self.sessions.last(),
        };
        let Some(tab) = tab else {
            return ("no-session".to_string(), None);
        };
        let host_label = tab.panes.get(tab.focused_pane).and_then(|pane| {
            if let SessionTarget::SavedHost(id) = &pane.target {
                self.host_label_for_id(id).map(str::to_string)
            } else {
                None
            }
        });
        (tab.title.clone(), host_label)
    }

    fn build_ai_request_config(&self, override_key: Option<&str>) -> AiRequestConfig {
        let key = override_key
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| Zeroizing::new(s.to_string()))
            .or_else(|| self.store.get_ai_api_key().ok().flatten());
        AiRequestConfig {
            provider: self.ai_draft.provider,
            base_url: self.ai_draft.base_url.clone(),
            model: self.ai_draft.model.clone(),
            api_key: key,
            temperature: self.settings.ai_temperature,
        }
    }

    pub fn focused_pane_info(&self) -> Option<(u64, String, Vec<String>, bool)> {
        let tab = match self.active_tab {
            ActiveTab::Session(id) => self.sessions.iter().find(|t| t.id == id),
            _ => self.sessions.last(),
        }?;
        let pane = tab.panes.get(tab.focused_pane)?;
        let connected = matches!(pane.status, PaneStatus::Connected) && pane.cmd_tx.is_some();
        let (label, tags) = match &pane.target {
            SessionTarget::SavedHost(hid) => self
                .hosts
                .iter()
                .find(|h| &h.id == hid)
                .map(|h| (h.label.clone(), h.tags.clone()))
                .unwrap_or_else(|| (pane.title.clone(), Vec::new())),
            _ => (pane.title.clone(), Vec::new()),
        };
        Some((pane.id, label, tags, connected))
    }

    pub fn autopilot_remaining_for_focused(&self) -> Option<(u64, String, u64)> {
        let (pane_id, label, _, _) = self.focused_pane_info()?;
        let left = self
            .autopilot
            .lock()
            .ok()?
            .remaining_secs(pane_id, Instant::now())?;
        Some((pane_id, label, left))
    }

    pub fn active_ai_context_key(&self) -> String {
        if let ActiveTab::Browser(tab_id) = self.active_tab {
            return match self
                .browser
                .tab(tab_id)
                .and_then(|t| t.profile_id.as_deref())
            {
                Some(pid) => format!("browser:profile:{pid}"),
                None => format!("browser:tab:{tab_id}"),
            };
        }
        let tab = match self.active_tab {
            ActiveTab::Session(id) => self.sessions.iter().find(|t| t.id == id),
            _ => None,
        };
        let Some(tab) = tab else {
            return "workspace".to_string();
        };
        if let Some(pane) = tab.panes.get(tab.focused_pane) {
            match &pane.target {
                SessionTarget::SavedHost(hid) => return format!("host:{hid}"),
                _ => return format!("pane:{}", pane.id),
            }
        }
        "workspace".to_string()
    }

    pub fn sync_ai_chat_context(&mut self) {
        self.sync_browser_screencast_states();
        if self.ai_panel.busy {
            return;
        }
        let next_key = self.active_ai_context_key();
        if next_key == self.ai_current_context_key {
            return;
        }
        let prev_key = std::mem::replace(&mut self.ai_current_context_key, next_key.clone());
        let current_msgs = std::mem::take(&mut self.ai_panel.messages);
        if !current_msgs.is_empty() {
            self.ai_chats_by_context.insert(prev_key, current_msgs);
        } else {
            self.ai_chats_by_context.remove(&prev_key);
        }
        self.ai_panel.messages = self
            .ai_chats_by_context
            .get(&next_key)
            .cloned()
            .unwrap_or_default();
        self.ai_panel.error = None;
        self.ai_panel.streaming_draft.clear();
        self.ai_panel.live_steps.clear();
        self.ai_panel.expanded_live_steps.clear();
    }

    pub(crate) fn build_browser_context_summary(&self) -> Option<BrowserContextSummary> {
        if !self.browser.include_in_ai {
            return None;
        }
        let btab = self.active_browser_tab()?;
        let has_content = !btab.current_url.is_empty()
            || !btab.console_logs.is_empty()
            || !btab.network_errors.is_empty()
            || !btab.cached_dom_text.is_empty()
            || btab.fallback_page.is_some();
        if !has_content && !self.is_browser_active() {
            return None;
        }
        let engine = match &btab.engine {
            BrowserEngineMode::Idle => "Standby",
            BrowserEngineMode::ChromiumCdp(name) => name.as_str(),
            BrowserEngineMode::HttpFallback => "HTTP Reader Fallback",
        }
        .to_string();
        let page_text = if let Some(fb) = &btab.fallback_page {
            format!("HTTP {}\n{}", fb.status, fb.body_text)
        } else {
            btab.cached_dom_text.clone()
        };
        let mut console_errors: Vec<String> = btab
            .console_logs
            .iter()
            .filter(|c| matches!(c.level.as_str(), "error" | "assert" | "warn" | "warning"))
            .rev()
            .take(15)
            .map(|c| format!("[{}] {}", c.level, c.text))
            .collect();
        console_errors.reverse();
        let network_errors = btab
            .network_errors
            .iter()
            .rev()
            .take(15)
            .rev()
            .map(|e| {
                let st = e
                    .status
                    .map(|s| format!("HTTP {s}"))
                    .unwrap_or_else(|| e.reason.clone());
                format!("{} {} -> {}", e.method, e.url, st)
            })
            .collect();

        Some(BrowserContextSummary {
            url: if btab.current_url.is_empty() {
                "about:blank".to_string()
            } else {
                btab.current_url.clone()
            },
            title: BrowserState::tab_display_title(btab),
            engine,
            page_text,
            console_errors,
            network_errors,
        })
    }

    fn build_ai_env_context(&self) -> (AgentEnvironmentContext, String, bool, ExecShellKind) {
        let open_tabs: Vec<String> = self.sessions.iter().map(|t| t.title.clone()).collect();
        let browser_context = self.build_browser_context_summary();
        let tab = match self.active_tab {
            ActiveTab::Session(id) => self.sessions.iter().find(|t| t.id == id),
            _ => self.sessions.last(),
        };
        let Some(tab) = tab else {
            let (session_label, target_kind) = if self.is_browser_active() {
                let ses = self
                    .active_browser_tab()
                    .map(|t| format!("Built-in Browser ({})", BrowserState::tab_display_title(t)))
                    .unwrap_or_else(|| "Built-in Browser".to_string());
                (ses, "Web Browser".to_string())
            } else {
                ("Workspace".to_string(), "No active session".to_string())
            };
            return (
                AgentEnvironmentContext {
                    session_label,
                    target_kind,
                    os_hint: Some(std::env::consts::OS.to_string()),
                    open_tabs,
                    browser_context,
                    ..Default::default()
                },
                String::new(),
                false,
                ExecShellKind::Posix,
            );
        };
        let Some(pane) = tab.panes.get(tab.focused_pane) else {
            return (
                AgentEnvironmentContext {
                    session_label: tab.title.clone(),
                    target_kind: "Session".to_string(),
                    open_tabs,
                    browser_context,
                    ..Default::default()
                },
                String::new(),
                false,
                ExecShellKind::Posix,
            );
        };

        let terminal_screen = if self.ai_panel.include_terminal_context {
            self.focused_terminal_context()
        } else {
            None
        };
        let scrollback = pane.engine.scrollback_text(300);

        let mut env = AgentEnvironmentContext {
            session_label: pane.title.clone(),
            target_kind: "Remote SSH".to_string(),
            open_tabs,
            terminal_screen,
            browser_context,
            ..Default::default()
        };
        let mut is_local = false;

        match &pane.target {
            SessionTarget::Local => {
                is_local = true;
                env.target_kind = "Local PTY".to_string();
                env.os_hint = Some(std::env::consts::OS.to_string());
                env.username = std::env::var("USER").ok();
            }
            SessionTarget::SavedHost(hid) => {
                if let Some(h) = self.hosts.iter().find(|h| &h.id == hid) {
                    env.session_label = h.label.clone();
                    env.os_hint = h.os_hint.clone();
                    env.host_address = Some(h.address.clone());
                    env.username = h.username.clone();
                    env.tags = h.tags.clone();
                    env.is_production = is_production_host(&h.tags);
                }
            }
            SessionTarget::QuickSsh { host, username, .. } => {
                env.target_kind = "Quick SSH".to_string();
                env.host_address = Some(host.clone());
                env.username = username.clone();
            }
            SessionTarget::QuickMosh { host, username, .. } => {
                env.target_kind = "Mosh".to_string();
                env.host_address = Some(host.clone());
                env.username = username.clone();
            }
            SessionTarget::QuickTelnet { host, username, .. } => {
                env.target_kind = "Telnet".to_string();
                env.host_address = Some(host.clone());
                env.username = username.clone();
            }
            SessionTarget::Serial(cfg) => {
                env.target_kind = format!("Serial ({})", cfg.path);
            }
        }

        env.dialect = self.pane_command_dialect(pane);
        let prompt = scrollback.lines().last().unwrap_or_default();
        // A Windows prompt is stronger than old text of a router on the screen.
        let at_windows_prompt =
            is_local && cfg!(windows) && ExecShellKind::from_windows_prompt(prompt).is_some();
        let shell_kind = if env.is_router_os() && !at_windows_prompt {
            ExecShellKind::RouterOs
        } else if is_local {
            ExecShellKind::for_local(&default_shell_program(), cfg!(windows), prompt)
        } else {
            ExecShellKind::Posix
        };
        env.shell_name = match shell_kind {
            ExecShellKind::Cmd => Some("cmd.exe".to_string()),
            ExecShellKind::PowerShell => Some("PowerShell".to_string()),
            ExecShellKind::Posix | ExecShellKind::RouterOs => None,
        };
        (env, scrollback, is_local, shell_kind)
    }

    fn focused_command_dialect(&self) -> CommandDialect {
        let tab = match self.active_tab {
            ActiveTab::Session(id) => self.sessions.iter().find(|t| t.id == id),
            _ => self.sessions.last(),
        };
        tab.and_then(|tab| tab.panes.get(tab.focused_pane))
            .map_or(CommandDialect::Posix, |pane| {
                self.pane_command_dialect(pane)
            })
    }

    /// Rules for commands in a pane. A remote computer counts as Windows when its saved
    /// details say so or when it shows a Windows prompt.
    fn pane_command_dialect(&self, pane: &PaneSession) -> CommandDialect {
        if matches!(pane.target, SessionTarget::Local) {
            return local_dialect();
        }
        let screen = pane.engine.scrollback_text(300);
        let prompt = screen.lines().last().unwrap_or_default();
        if ExecShellKind::from_windows_prompt(prompt).is_some() {
            return CommandDialect::Windows;
        }
        match &pane.target {
            SessionTarget::SavedHost(id) => self.hosts.iter().find(|host| &host.id == id),
            _ => None,
        }
        .map_or(CommandDialect::Posix, |host| {
            remote_dialect(
                host.os_hint.as_deref(),
                &host.label,
                &host.address,
                &host.tags,
            )
        })
    }

    fn collect_workspace_docs(&self) -> (Vec<WorkspaceDocEntry>, usize) {
        let mut docs = Vec::new();
        let mut skipped_secrets = 0usize;
        for note in &self.notes {
            if is_secret_titled_doc(&note.title, &note.tags) {
                skipped_secrets += 1;
                continue;
            }
            docs.push(WorkspaceDocEntry {
                kind: "Note",
                title: note.title.clone(),
                tags: note.tags.clone(),
                body: note.content.clone(),
            });
        }
        for snip in &self.snippets {
            if is_secret_titled_doc(&snip.label, &snip.tags) {
                skipped_secrets += 1;
                continue;
            }
            docs.push(WorkspaceDocEntry {
                kind: "Snippet",
                title: snip.label.clone(),
                tags: snip.tags.clone(),
                body: snip.text.clone(),
            });
        }
        (docs, skipped_secrets)
    }

    pub fn focused_active_share(&self) -> Option<(u64, &ActiveShareState)> {
        let (pane_id, _, _, _) = self.focused_pane_info()?;
        let share = self.active_shares.get(&pane_id)?;
        Some((pane_id, share))
    }

    fn stop_share_for_pane(&mut self, pane_id: u64) {
        if let Some(share) = self.active_shares.remove(&pane_id) {
            let _ = share.out_tx.send(ShareHostOutbound::Stop);
            if let Ok(Some(tok)) = self.store.get_sync_token() {
                let srv = share.server_url;
                let sid = share.share_id;
                tokio::spawn(async move {
                    let _ = stop_terminal_share(&srv, tok.as_str(), &sid).await;
                });
            }
        }
    }

    fn handle_share_message(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::OpenShareModal => {
                let tab_id = match self.active_tab {
                    ActiveTab::Session(id) => id,
                    _ => return Task::none(),
                };
                let Some(tab) = self.sessions.iter().find(|t| t.id == tab_id) else {
                    return Task::none();
                };
                let Some(pane) = tab.panes.get(tab.focused_pane) else {
                    return Task::none();
                };
                if !matches!(pane.status, PaneStatus::Connected) {
                    self.set_toast(
                        ToastTone::Warning,
                        "Connect the terminal session before sharing",
                    );
                    return Task::none();
                }
                if let Some(existing) = self.active_shares.get(&pane.id) {
                    let url = existing.public_url.clone();
                    self.set_toast(ToastTone::Success, format!("Copied share link: {url}"));
                    return clipboard::write(url);
                }
                let server_url = self
                    .team_config
                    .as_ref()
                    .map(|c| c.server_url.clone())
                    .filter(|s| !s.trim().is_empty());
                self.terminal_keyboard_focused = false;
                self.share_modal = Some(ShareModalState {
                    pane_id: pane.id,
                    tab_id,
                    title: pane.title.clone(),
                    cols: pane.last_size.cols,
                    rows: pane.last_size.rows,
                    server_url,
                    mode: ShareAccessMode::ViewOnly,
                    ttl_minutes: 60,
                    passcode: String::new(),
                    creating: false,
                    error: None,
                });
            }
            Message::OpenShareSyncSettings => {
                self.share_modal = None;
                self.active_tab = ActiveTab::Settings;
                self.active_settings_section = SettingsSection::Sync;
            }
            Message::CloseShareModal => {
                self.share_modal = None;
                if matches!(self.active_tab, ActiveTab::Session(_)) {
                    self.terminal_keyboard_focused = true;
                }
            }
            Message::ShareDraftMode(mode) => {
                if let Some(modal) = &mut self.share_modal {
                    modal.mode = mode;
                    modal.error = None;
                }
            }
            Message::ShareDraftTtl(ttl) => {
                if let Some(modal) = &mut self.share_modal {
                    modal.ttl_minutes = ttl;
                }
            }
            Message::ShareDraftPasscode(pin) => {
                if let Some(modal) = &mut self.share_modal {
                    modal.passcode = pin;
                    modal.error = None;
                }
            }
            Message::StartTerminalShare => {
                let Some(modal) = self.share_modal.as_mut() else {
                    return Task::none();
                };
                if modal.creating {
                    return Task::none();
                }
                let Some(server_url) = modal.server_url.clone() else {
                    modal.error = Some(
                        "Sign in to your Gema Server in Settings -> Team & Sync first.".into(),
                    );
                    return Task::none();
                };
                let Ok(Some(token)) = self.store.get_sync_token() else {
                    modal.error = Some(
                        "Missing Gema Server session token; sign in under Settings -> Team & Sync."
                            .into(),
                    );
                    return Task::none();
                };
                modal.creating = true;
                modal.error = None;

                let tab_id = modal.tab_id;
                let pane_id = modal.pane_id;
                let req = CreateShareRequest {
                    title: modal.title.clone(),
                    cols: modal.cols,
                    rows: modal.rows,
                    mode: modal.mode,
                    ttl_minutes: modal.ttl_minutes,
                    passcode: {
                        let trimmed = modal.passcode.trim().to_string();
                        (!trimmed.is_empty()).then_some(trimmed)
                    },
                };
                let srv = server_url.clone();
                return Task::perform(
                    async move {
                        create_terminal_share(&srv, token.as_str(), &req)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    move |res| Message::TerminalShareStarted(tab_id, pane_id, server_url, res),
                );
            }
            Message::TerminalShareStarted(tab_id, pane_id, server_url, res) => match res {
                Ok(created) => {
                    self.share_modal = None;
                    if matches!(self.active_tab, ActiveTab::Session(_)) {
                        self.terminal_keyboard_focused = true;
                    }
                    let out_tx = self.bridge.start_share_relay(
                        tab_id,
                        pane_id,
                        server_url.clone(),
                        created.share_id.clone(),
                        created.host_token.clone(),
                    );
                    if let Some(tab) = self.sessions.iter().find(|t| t.id == tab_id) {
                        if let Some(pane) = tab
                            .panes
                            .iter()
                            .find(|(_, s)| s.id == pane_id)
                            .map(|(_, s)| s)
                        {
                            let initial_text = pane.engine.visible_text();
                            if !initial_text.trim().is_empty() {
                                let formatted = initial_text.replace('\n', "\r\n");
                                let _ = out_tx.send(ShareHostOutbound::Output(
                                    format!("{formatted}\r\n").into_bytes(),
                                ));
                            }
                        }
                    }
                    let url = created.public_url.clone();
                    self.active_shares.insert(
                        pane_id,
                        ActiveShareState {
                            share_id: created.share_id,
                            public_url: created.public_url,
                            server_url,
                            mode: created.mode,
                            viewer_count: 0,
                            expires_at: created.expires_at,
                            out_tx,
                        },
                    );
                    self.set_toast(
                        ToastTone::Success,
                        format!("Live share started (link copied): {url}"),
                    );
                    return clipboard::write(url);
                }
                Err(err) => {
                    if let Some(modal) = &mut self.share_modal {
                        modal.creating = false;
                        modal.error = Some(err.clone());
                    }
                    self.set_toast(ToastTone::Danger, err);
                }
            },
            Message::ToggleActiveShareMode(pane_id) => {
                let Some(share) = self.active_shares.get(&pane_id) else {
                    return Task::none();
                };
                let next_mode = share.mode.toggled();
                let srv = share.server_url.clone();
                let sid = share.share_id.clone();
                let Ok(Some(token)) = self.store.get_sync_token() else {
                    self.set_toast(ToastTone::Danger, "Missing Gema Server token");
                    return Task::none();
                };
                return Task::perform(
                    async move {
                        update_terminal_share_mode(&srv, token.as_str(), &sid, next_mode)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    move |res| Message::ActiveShareModeToggled(pane_id, res),
                );
            }
            Message::ActiveShareModeToggled(pane_id, res) => match res {
                Ok(mode) => {
                    if let Some(share) = self.active_shares.get_mut(&pane_id) {
                        share.mode = mode;
                    }
                    let tone = if mode == ShareAccessMode::Interactive {
                        ToastTone::Warning
                    } else {
                        ToastTone::Success
                    };
                    self.set_toast(tone, format!("Share mode switched to {}", mode.label()));
                }
                Err(err) => self.set_toast(ToastTone::Danger, err),
            },
            Message::CopyShareLink(pane_id) => {
                if let Some(share) = self.active_shares.get(&pane_id) {
                    let url = share.public_url.clone();
                    self.set_toast(ToastTone::Success, format!("Copied share link: {url}"));
                    return clipboard::write(url);
                }
            }
            Message::StopTerminalShare(pane_id) => {
                self.stop_share_for_pane(pane_id);
                self.set_toast(ToastTone::Success, "Live terminal share stopped");
            }
            _ => {}
        }
        Task::none()
    }

    fn spawn_hermes_refresh(&mut self) -> Task<Message> {
        self.hermes.loading = true;
        self.hermes.error = None;
        let svc = self.hermes_service.clone();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    let status = svc.get_status();
                    let (sessions, skills) = if status.installed {
                        (svc.list_sessions(100), svc.list_skills())
                    } else {
                        (Vec::new(), Vec::new())
                    };
                    (status, sessions, skills)
                })
                .await
                .unwrap_or_default()
            },
            |(status, sessions, skills)| Message::HermesLoaded {
                status,
                sessions,
                skills,
            },
        )
    }

    fn unfocus_active_browser(&mut self) {
        if let ActiveTab::Browser(id) = self.active_tab {
            if let Some(tab) = self.browser.tab_mut(id) {
                tab.focused = false;
            }
        }
    }

    fn close_all_browser_sessions(&mut self) {
        for tab in &mut self.browser.tabs {
            if let Some(tx) = tab.cmd_tx.take() {
                let _ = tx.send(BrowserCommand::Close);
            }
        }
    }

    fn open_ephemeral_browser_tab(&mut self) -> u64 {
        let id = self.browser.next_tab_id;
        self.browser.next_tab_id += 1;
        self.browser.tabs.push(BrowserTabState::new_ephemeral(id));
        id
    }

    fn open_persistent_browser_tab(&mut self, profile: &BrowserProfile) -> u64 {
        if let Some(existing_id) = self.browser.tab_for_profile(&profile.id).map(|t| t.id) {
            return existing_id;
        }
        let id = self.browser.next_tab_id;
        self.browser.next_tab_id += 1;
        self.browser
            .tabs
            .push(BrowserTabState::new_persistent(id, profile));
        id
    }

    fn maybe_auto_scroll_ai(&self) -> Task<Message> {
        if self.ai_panel.open && self.ai_panel.auto_scroll {
            operation::snap_to_end(WidgetId::new(crate::views::ai_panel::AI_TIMELINE_SCROLL_ID))
        } else {
            Task::none()
        }
    }

    fn sync_browser_screencast_states(&mut self) {
        let active_bid = match self.active_tab {
            ActiveTab::Browser(id) => Some(id),
            _ => None,
        };
        for tab in &mut self.browser.tabs {
            let want_active = active_bid == Some(tab.id);
            if tab.screencast_active != want_active {
                tab.screencast_active = want_active;
                if let Some(tx) = &tab.cmd_tx {
                    let _ = tx.send(BrowserCommand::SetScreencastActive(want_active));
                }
            }
        }
    }

    /// Starts the isolated Chrome/Chromium CDP process for `tab_id` if not yet running.
    /// Returns `true` when freshly launched with `initial_url` so callers avoid double navigation.
    fn ensure_browser_engine_started_for(
        &mut self,
        tab_id: u64,
        initial_url: Option<&str>,
    ) -> bool {
        let Some(tab) = self.browser.tab(tab_id) else {
            return false;
        };
        if tab.cmd_tx.is_some() {
            return false;
        }
        let Some(binary) = find_chromium_binary() else {
            if let Some(tab) = self.browser.tab_mut(tab_id) {
                tab.engine = BrowserEngineMode::HttpFallback;
            }
            return false;
        };
        let profile_dir = tab.profile_dir.clone();
        let cleanup_on_exit = !tab.is_persistent();
        let vw = tab.viewport_width;
        let vh = tab.viewport_height;
        let ignore_tls = tab.ignore_tls_errors;
        let start_url = initial_url
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("about:blank")
            .to_string();
        let tx = self.bridge.start_browser_cdp(
            tab_id,
            binary,
            profile_dir,
            cleanup_on_exit,
            start_url,
            vw,
            vh,
            ignore_tls,
        );
        if let Some(tab) = self.browser.tab_mut(tab_id) {
            tab.cmd_tx = Some(tx);
            tab.engine = BrowserEngineMode::ChromiumCdp("Starting Chromium…".to_string());
        }
        true
    }

    fn push_browser_history_for(&mut self, tab_id: u64, url: &str) {
        if url.is_empty() || url == "about:blank" {
            return;
        }
        let Some(tab) = self.browser.tab_mut(tab_id) else {
            return;
        };
        if let Some(idx) = tab.history_index {
            if tab.history.get(idx).is_some_and(|u| u == url) {
                return;
            }
            if idx + 1 < tab.history.len() {
                tab.history.truncate(idx + 1);
            }
        }
        tab.history.push(url.to_string());
        tab.history_index = Some(tab.history.len() - 1);
    }

    fn browser_navigate_tab_to(&mut self, tab_id: u64, raw_url: &str) -> Task<Message> {
        let normalized = match normalize_browser_url(raw_url) {
            Ok(u) => u,
            Err(err) => {
                let msg = err.to_string();
                if let Some(tab) = self.browser.tab_mut(tab_id) {
                    tab.error = Some(msg.clone());
                }
                self.set_toast(ToastTone::Warning, msg);
                return Task::none();
            }
        };

        if let Some(tab) = self.browser.tab_mut(tab_id) {
            tab.url_input = normalized.clone();
            tab.current_url = normalized.clone();
            tab.loading = true;
            tab.error = None;
            tab.cursor = BrowserCursor::Default;
        }
        self.push_browser_history_for(tab_id, &normalized);

        let just_started = self.ensure_browser_engine_started_for(tab_id, Some(&normalized));
        if let Some(tab) = self.browser.tab(tab_id) {
            if let Some(tx) = &tab.cmd_tx {
                if !just_started {
                    let _ = tx.send(BrowserCommand::Navigate(normalized));
                }
                return Task::none();
            }
        }

        let ignore_tls = self
            .browser
            .tab(tab_id)
            .is_some_and(|t| t.ignore_tls_errors);
        Task::perform(
            async move {
                fetch_fallback_page(&normalized, ignore_tls)
                    .await
                    .map_err(|e| e.to_string())
            },
            move |res| Message::BrowserFallbackLoaded(tab_id, res),
        )
    }

    fn browser_load_history_entry_for(&mut self, tab_id: u64, url: String) -> Task<Message> {
        let Some(tab) = self.browser.tab_mut(tab_id) else {
            return Task::none();
        };
        tab.url_input = url.clone();
        tab.current_url = url.clone();
        tab.loading = true;
        tab.error = None;
        let ignore_tls = tab.ignore_tls_errors;
        Task::perform(
            async move {
                fetch_fallback_page(&url, ignore_tls)
                    .await
                    .map_err(|e| e.to_string())
            },
            move |res| Message::BrowserFallbackLoaded(tab_id, res),
        )
    }

    fn handle_browser_message(&mut self, message: Message) -> Task<Message> {
        let active_id_opt = self.active_browser_tab_id();
        match message {
            Message::BrowserProfileSearchChanged(q) => {
                self.browser_profile_search = q;
            }
            Message::HoverBrowserProfile(id) => {
                self.hovered_browser_profile_id = Some(id);
            }
            Message::LeaveBrowserProfile(id) => {
                if self.hovered_browser_profile_id.as_deref() == Some(id.as_str()) {
                    self.hovered_browser_profile_id = None;
                }
            }
            Message::OpenNewBrowserProfileDrawer => {
                self.drawer_confirm_delete = false;
                self.drawer = Some(DrawerState::BrowserProfile(BrowserProfileDraft::default()));
            }
            Message::OpenEditBrowserProfileDrawer(profile_id) => {
                if let Some(p) = self.browser_profiles.iter().find(|p| p.id == profile_id) {
                    self.drawer_confirm_delete = false;
                    self.drawer = Some(DrawerState::BrowserProfile(BrowserProfileDraft {
                        editing_id: Some(p.id.clone()),
                        attach_tab_id: None,
                        label: p.label.clone(),
                        url: p.url.clone(),
                        ignore_tls_errors: p.ignore_tls_errors,
                        tags_input: p.tags.join(", "),
                        error: None,
                    }));
                }
            }
            Message::OpenSaveBrowserTabAsProfileDrawer(tab_id) => {
                if let Some(tab) = self.browser.tab(tab_id) {
                    self.active_tab = ActiveTab::Vaults;
                    self.active_section = VaultSection::Browser;
                    self.drawer_confirm_delete = false;
                    let suggested_label = if tab.title.trim().is_empty() {
                        BrowserState::tab_display_title(tab)
                    } else {
                        tab.title.trim().to_string()
                    };
                    self.drawer = Some(DrawerState::BrowserProfile(BrowserProfileDraft {
                        editing_id: None,
                        attach_tab_id: Some(tab_id),
                        label: suggested_label,
                        url: tab.current_url.clone(),
                        ignore_tls_errors: tab.ignore_tls_errors,
                        tags_input: String::new(),
                        error: None,
                    }));
                }
            }
            Message::BrowserProfileLabelChanged(v) => {
                if let Some(DrawerState::BrowserProfile(d)) = &mut self.drawer {
                    d.label = v;
                    d.error = None;
                }
            }
            Message::BrowserProfileUrlChanged(v) => {
                if let Some(DrawerState::BrowserProfile(d)) = &mut self.drawer {
                    d.url = v;
                    d.error = None;
                }
            }
            Message::BrowserProfileTagsChanged(v) => {
                if let Some(DrawerState::BrowserProfile(d)) = &mut self.drawer {
                    d.tags_input = v;
                }
            }
            Message::BrowserProfileIgnoreTlsChanged(v) => {
                if let Some(DrawerState::BrowserProfile(d)) = &mut self.drawer {
                    d.ignore_tls_errors = v;
                }
            }
            Message::SaveBrowserProfile { open_after } => {
                let Some(DrawerState::BrowserProfile(draft)) = self.drawer.clone() else {
                    return Task::none();
                };
                let label = draft.label.trim().to_string();
                if label.is_empty() {
                    if let Some(DrawerState::BrowserProfile(d)) = &mut self.drawer {
                        d.error = Some("Browser name is required".to_string());
                    }
                    return Task::none();
                }
                let raw_url = draft.url.trim().to_string();
                let clean_url = if raw_url.is_empty() {
                    String::new()
                } else {
                    match normalize_browser_url(&raw_url) {
                        Ok(norm) => norm,
                        Err(err) => {
                            if let Some(DrawerState::BrowserProfile(d)) = &mut self.drawer {
                                d.error = Some(err.to_string());
                            }
                            return Task::none();
                        }
                    }
                };
                let tags: Vec<String> = draft
                    .tags_input
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                let input = BrowserProfileInput {
                    label,
                    url: clean_url,
                    ignore_tls_errors: draft.ignore_tls_errors,
                    tags,
                };
                let saved = match &draft.editing_id {
                    Some(id) => self.store.update_browser_profile(id, input),
                    None => self.store.create_browser_profile(input),
                };
                match saved {
                    Ok(profile) => {
                        self.drawer = None;
                        self.refresh_vault();
                        if let Some(open_tab) = self
                            .browser
                            .tabs
                            .iter_mut()
                            .find(|t| t.profile_id.as_deref() == Some(profile.id.as_str()))
                        {
                            open_tab.label = profile.label.clone();
                            open_tab.ignore_tls_errors = profile.ignore_tls_errors;
                        }
                        self.set_toast(
                            ToastTone::Success,
                            format!("Saved browser '{}'", profile.label),
                        );
                        if open_after {
                            if let Some(ephem_id) = draft.attach_tab_id {
                                let _ =
                                    self.handle_browser_message(Message::BrowserCloseTab(ephem_id));
                            }
                            return self
                                .handle_browser_message(Message::OpenBrowserProfile(profile.id));
                        }
                    }
                    Err(err) => {
                        if let Some(DrawerState::BrowserProfile(d)) = &mut self.drawer {
                            d.error = Some(err.to_string());
                        }
                    }
                }
            }
            Message::DeleteBrowserProfile(id) => {
                if let Some(open_id) = self.browser.tab_for_profile(&id).map(|t| t.id) {
                    let _ = self.handle_browser_message(Message::BrowserCloseTab(open_id));
                }
                match self.store.delete_browser_profile(&id) {
                    Ok(()) => {
                        let _ = fs::remove_dir_all(persistent_browser_profile_dir(&id));
                        if matches!(
                            &self.drawer,
                            Some(DrawerState::BrowserProfile(d)) if d.editing_id.as_deref() == Some(id.as_str())
                        ) {
                            self.drawer = None;
                        }
                        self.refresh_vault();
                        self.set_toast(ToastTone::Success, "Browser profile deleted");
                    }
                    Err(err) => self.set_toast(ToastTone::Danger, err.to_string()),
                }
            }
            Message::ClearBrowserProfileData(id) => {
                if let Some(open_id) = self.browser.tab_for_profile(&id).map(|t| t.id) {
                    let _ = self.handle_browser_message(Message::BrowserCloseTab(open_id));
                }
                let dir = persistent_browser_profile_dir(&id);
                if dir.exists() {
                    if let Err(err) = fs::remove_dir_all(&dir) {
                        self.set_toast(
                            ToastTone::Danger,
                            format!("Failed to clear session data: {err}"),
                        );
                        return Task::none();
                    }
                }
                self.set_toast(
                    ToastTone::Success,
                    "Cleared saved cookies, cache, and storage for browser profile",
                );
            }
            Message::OpenBrowserProfile(id) => {
                let Some(profile) = self.browser_profiles.iter().find(|p| p.id == id).cloned()
                else {
                    return Task::none();
                };
                let already_open = self.browser.tab_for_profile(&id).map(|t| t.id);
                let tab_id =
                    already_open.unwrap_or_else(|| self.open_persistent_browser_tab(&profile));
                self.active_tab = ActiveTab::Browser(tab_id);
                self.terminal_keyboard_focused = false;
                self.sync_ai_chat_context();
                if already_open.is_some() {
                    return Task::none();
                }
                if !profile.url.trim().is_empty() {
                    return self.browser_navigate_tab_to(tab_id, &profile.url);
                }
                self.ensure_browser_engine_started_for(tab_id, None);
            }
            Message::BrowserOpenIncognito => {
                let tab_id = self.open_ephemeral_browser_tab();
                self.active_tab = ActiveTab::Browser(tab_id);
                self.terminal_keyboard_focused = false;
                self.sync_ai_chat_context();
            }
            Message::BrowserCloseTab(id) => {
                if let Some(pos) = self.browser.tabs.iter().position(|t| t.id == id) {
                    let mut removed = self.browser.tabs.remove(pos);
                    if let Some(tx) = removed.cmd_tx.take() {
                        let _ = tx.send(BrowserCommand::Close);
                    }
                    if self.active_tab == ActiveTab::Browser(id) {
                        if !self.browser.tabs.is_empty() {
                            let next_idx = pos.min(self.browser.tabs.len() - 1);
                            self.active_tab = ActiveTab::Browser(self.browser.tabs[next_idx].id);
                        } else {
                            self.active_tab = ActiveTab::Vaults;
                            self.active_section = VaultSection::Browser;
                        }
                        self.sync_ai_chat_context();
                        return Task::none();
                    }
                }
            }
            Message::BrowserUrlChanged(val) => {
                if let Some(id) = active_id_opt {
                    if let Some(tab) = self.browser.tab_mut(id) {
                        tab.url_input = val;
                        tab.focused = false;
                    }
                }
            }
            Message::BrowserNavigateSubmit => {
                let Some(id) = active_id_opt else {
                    return Task::none();
                };
                let raw = self
                    .browser
                    .tab_mut(id)
                    .map(|t| {
                        t.focused = true;
                        t.url_input.clone()
                    })
                    .unwrap_or_default();
                let nav_task = self.browser_navigate_tab_to(id, &raw);
                return Task::batch([unfocus_all_inputs(), nav_task]);
            }
            Message::BrowserOpenUrl(url) => {
                let target_id = if let ActiveTab::Browser(cur_id) = self.active_tab {
                    if self
                        .browser
                        .tab(cur_id)
                        .is_some_and(|t| t.current_url.is_empty())
                    {
                        cur_id
                    } else {
                        self.open_ephemeral_browser_tab()
                    }
                } else {
                    self.open_ephemeral_browser_tab()
                };
                self.active_tab = ActiveTab::Browser(target_id);
                self.terminal_keyboard_focused = false;
                self.sync_ai_chat_context();
                return self.browser_navigate_tab_to(target_id, &url);
            }
            Message::BrowserOpenUrlInNewTab(url) => {
                let target_id = self.open_ephemeral_browser_tab();
                self.active_tab = ActiveTab::Browser(target_id);
                self.terminal_keyboard_focused = false;
                self.sync_ai_chat_context();
                return self.browser_navigate_tab_to(target_id, &url);
            }
            Message::BrowserBack => {
                let Some(id) = active_id_opt else {
                    return Task::none();
                };
                let Some(tab) = self.browser.tab_mut(id) else {
                    return Task::none();
                };
                if let Some(tx) = &tab.cmd_tx {
                    let _ = tx.send(BrowserCommand::Back);
                } else if let Some(idx) = tab.history_index {
                    if idx > 0 {
                        let next_idx = idx - 1;
                        tab.history_index = Some(next_idx);
                        if let Some(url) = tab.history.get(next_idx).cloned() {
                            return self.browser_load_history_entry_for(id, url);
                        }
                    }
                }
            }
            Message::BrowserForward => {
                let Some(id) = active_id_opt else {
                    return Task::none();
                };
                let Some(tab) = self.browser.tab_mut(id) else {
                    return Task::none();
                };
                if let Some(tx) = &tab.cmd_tx {
                    let _ = tx.send(BrowserCommand::Forward);
                } else if let Some(idx) = tab.history_index {
                    if idx + 1 < tab.history.len() {
                        let next_idx = idx + 1;
                        tab.history_index = Some(next_idx);
                        if let Some(url) = tab.history.get(next_idx).cloned() {
                            return self.browser_load_history_entry_for(id, url);
                        }
                    }
                }
            }
            Message::BrowserReload => {
                let Some(id) = active_id_opt else {
                    return Task::none();
                };
                let Some(tab) = self.browser.tab_mut(id) else {
                    return Task::none();
                };
                if let Some(tx) = &tab.cmd_tx {
                    tab.loading = true;
                    let _ = tx.send(BrowserCommand::Reload);
                } else if !tab.current_url.is_empty() {
                    let url = tab.current_url.clone();
                    return self.browser_load_history_entry_for(id, url);
                }
            }
            Message::BrowserToggleIgnoreTls => {
                let Some(id) = active_id_opt else {
                    return Task::none();
                };
                let target = {
                    let Some(tab) = self.browser.tab_mut(id) else {
                        return Task::none();
                    };
                    tab.ignore_tls_errors = !tab.ignore_tls_errors;
                    if let Some(tx) = tab.cmd_tx.take() {
                        let _ = tx.send(BrowserCommand::Close);
                    }
                    tab.latest_frame = None;
                    tab.cursor = BrowserCursor::Default;
                    tab.screencast_active = true;
                    if tab.current_url.is_empty() {
                        None
                    } else {
                        Some(tab.current_url.clone())
                    }
                };
                if let Some(url) = target {
                    return self.browser_navigate_tab_to(id, &url);
                }
            }
            Message::BrowserToggleIncludeAi => {
                self.browser.include_in_ai = !self.browser.include_in_ai;
            }
            Message::BrowserToggleInspector => {
                if let Some(id) = active_id_opt {
                    if let Some(tab) = self.browser.tab_mut(id) {
                        tab.inspector_open = !tab.inspector_open;
                    }
                }
            }
            Message::BrowserInspectorTabChanged(inspector_tab) => {
                if let Some(id) = active_id_opt {
                    if let Some(tab) = self.browser.tab_mut(id) {
                        tab.inspector_tab = inspector_tab;
                        tab.inspector_open = true;
                    }
                }
            }
            Message::BrowserClearInspector => {
                if let Some(id) = active_id_opt {
                    if let Some(tab) = self.browser.tab_mut(id) {
                        tab.console_logs.clear();
                        tab.network_errors.clear();
                    }
                }
            }
            Message::BrowserAskAi(prompt) => {
                self.ai_panel.open = true;
                self.ai_panel.auto_scroll = true;
                self.browser.include_in_ai = true;
                self.terminal_keyboard_focused = false;
                self.unfocus_active_browser();
                self.sync_ai_chat_context();
                if !prompt.trim().is_empty() {
                    self.ai_panel.input = prompt;
                    return self.handle_ai_message(Message::AiSendPrompt);
                }
                return self.maybe_auto_scroll_ai();
            }
            Message::BrowserDebugErrorsWithAi => {
                self.ai_panel.open = true;
                self.ai_panel.auto_scroll = true;
                self.browser.include_in_ai = true;
                self.terminal_keyboard_focused = false;
                self.unfocus_active_browser();
                self.sync_ai_chat_context();
                let (target, console_n, net_n) = self
                    .active_browser_tab()
                    .map(|t| {
                        let u = if t.current_url.is_empty() {
                            "the active browser page".to_string()
                        } else {
                            t.current_url.clone()
                        };
                        (u, t.console_logs.len(), t.network_errors.len())
                    })
                    .unwrap_or_else(|| ("the active browser page".to_string(), 0, 0));
                self.ai_panel.input = format!(
                    "Inspect the built-in browser page ({target}), {console_n} console entries, and {net_n} network failures to diagnose the root cause and propose concrete fixes."
                );
                return self.handle_ai_message(Message::AiSendPrompt);
            }
            Message::BrowserFallbackLoaded(tab_id, res) => {
                let Some(tab) = self.browser.tab_mut(tab_id) else {
                    return Task::none();
                };
                tab.loading = false;
                match res {
                    Ok(page) => {
                        tab.engine = BrowserEngineMode::HttpFallback;
                        tab.current_url = page.url.clone();
                        tab.url_input = page.url.clone();
                        tab.title = page.title.clone();
                        tab.cached_dom_text = page.body_text.clone();
                        tab.error = None;
                        if page.status >= 400 {
                            if tab.network_errors.len() >= MAX_BROWSER_NETWORK_ERRORS {
                                tab.network_errors.remove(0);
                            }
                            tab.network_errors.push(BrowserNetworkError {
                                method: "GET".to_string(),
                                url: page.url.clone(),
                                status: Some(page.status),
                                reason: format!("HTTP {}", page.status),
                            });
                        }
                        tab.fallback_page = Some(page);
                    }
                    Err(err) => {
                        tab.error = Some(err.clone());
                        if tab.network_errors.len() >= MAX_BROWSER_NETWORK_ERRORS {
                            tab.network_errors.remove(0);
                        }
                        tab.network_errors.push(BrowserNetworkError {
                            method: "GET".to_string(),
                            url: tab.current_url.clone(),
                            status: None,
                            reason: err,
                        });
                    }
                }
            }
            Message::BrowserRestartEngine => {
                let Some(id) = active_id_opt else {
                    return Task::none();
                };
                let target = {
                    let Some(tab) = self.browser.tab_mut(id) else {
                        return Task::none();
                    };
                    if let Some(tx) = tab.cmd_tx.take() {
                        let _ = tx.send(BrowserCommand::Close);
                    }
                    tab.latest_frame = None;
                    tab.cursor = BrowserCursor::Default;
                    tab.screencast_active = true;
                    tab.error = None;
                    tab.engine = BrowserEngineMode::Idle;
                    if tab.current_url.is_empty() {
                        None
                    } else {
                        Some(tab.current_url.clone())
                    }
                };
                if let Some(url) = target {
                    return self.browser_navigate_tab_to(id, &url);
                }
                self.ensure_browser_engine_started_for(id, None);
            }
            Message::BrowserFocusSurface => {
                if let Some(id) = active_id_opt {
                    if let Some(tab) = self.browser.tab_mut(id) {
                        tab.focused = true;
                    }
                }
                self.terminal_keyboard_focused = false;
                return unfocus_all_inputs();
            }
            Message::BrowserCopySelection => {
                if let Some(tx) = self.active_browser_tab().and_then(|t| t.cmd_tx.as_ref()) {
                    let _ = tx.send(BrowserCommand::CopySelection);
                }
            }
            Message::BrowserCutSelection => {
                if let Some(tx) = self.active_browser_tab().and_then(|t| t.cmd_tx.as_ref()) {
                    let _ = tx.send(BrowserCommand::CutSelection);
                }
            }
            Message::BrowserSelectAll => {
                if let Some(tx) = self.active_browser_tab().and_then(|t| t.cmd_tx.as_ref()) {
                    let _ = tx.send(BrowserCommand::SelectAll);
                }
            }
            Message::BrowserCopyText(txt) => {
                if !txt.is_empty() {
                    self.set_toast(ToastTone::Success, "Copied to clipboard");
                    return clipboard::write(txt);
                }
            }
            Message::BrowserPasteClipboard => {
                return clipboard::read().map(Message::BrowserPasteReady);
            }
            Message::BrowserPasteReady(Some(txt)) => {
                if !txt.is_empty() {
                    if let Some(tx) = self.active_browser_tab().and_then(|t| t.cmd_tx.as_ref()) {
                        let _ = tx.send(BrowserCommand::InsertText(txt));
                    }
                }
            }
            Message::BrowserSurface(ev) => {
                let Some(id) = active_id_opt else {
                    return Task::none();
                };
                let Some(tab) = self.browser.tab_mut(id) else {
                    return Task::none();
                };
                let tx_opt = tab.cmd_tx.clone();
                match ev {
                    BrowserSurfaceMsg::Move {
                        x,
                        y,
                        buttons,
                        modifiers,
                    } => {
                        if let Some(tx) = tx_opt {
                            let _ = tx.send(BrowserCommand::MouseMove {
                                x,
                                y,
                                buttons,
                                modifiers,
                            });
                        }
                    }
                    BrowserSurfaceMsg::Press {
                        x,
                        y,
                        button,
                        buttons,
                        click_count,
                        modifiers,
                    } => {
                        tab.focused = true;
                        self.terminal_keyboard_focused = false;
                        self.context_menu = None;
                        if let Some(tx) = tx_opt {
                            let _ = tx.send(BrowserCommand::MouseDown {
                                x,
                                y,
                                button,
                                buttons,
                                click_count,
                                modifiers,
                            });
                        }
                        return unfocus_all_inputs();
                    }
                    BrowserSurfaceMsg::Release {
                        x,
                        y,
                        button,
                        buttons,
                        click_count,
                        modifiers,
                    } => {
                        if let Some(tx) = tx_opt {
                            let _ = tx.send(BrowserCommand::MouseUp {
                                x,
                                y,
                                button,
                                buttons,
                                click_count,
                                modifiers,
                            });
                            if button == BrowserMouseButton::Right {
                                self.browser.pending_context_menu_pos = Some(
                                    last_cursor_pos_for(self.main_window_id)
                                        .unwrap_or(self.cursor_pos),
                                );
                                let _ = tx.send(BrowserCommand::ContextHitTest { x, y });
                            }
                        }
                    }
                    BrowserSurfaceMsg::Wheel {
                        x,
                        y,
                        delta_x,
                        delta_y,
                        modifiers,
                    } => {
                        if let Some(tx) = tx_opt {
                            let _ = tx.send(BrowserCommand::Wheel {
                                x,
                                y,
                                delta_x,
                                delta_y,
                                modifiers,
                            });
                        }
                    }
                    BrowserSurfaceMsg::Key {
                        key,
                        code,
                        text,
                        windows_vk,
                        modifiers,
                        commands,
                    } => {
                        if let Some(tx) = tx_opt {
                            let _ = tx.send(BrowserCommand::KeyPress {
                                key,
                                code,
                                text,
                                windows_vk,
                                modifiers,
                                commands,
                            });
                        }
                    }
                    BrowserSurfaceMsg::Resize(w, h) => {
                        let cw = w.clamp(360, 2560);
                        let ch = h.clamp(240, 1600);
                        if cw.abs_diff(tab.viewport_width) >= 8
                            || ch.abs_diff(tab.viewport_height) >= 8
                        {
                            tab.viewport_width = cw;
                            tab.viewport_height = ch;
                            if let Some(tx) = tx_opt {
                                let _ = tx.send(BrowserCommand::Resize {
                                    width: cw,
                                    height: ch,
                                });
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        Task::none()
    }

    fn handle_hermes_message(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::HermesRefresh => return self.spawn_hermes_refresh(),
            Message::HermesLoaded {
                status,
                sessions,
                skills,
            } => {
                self.hermes.loading = false;
                self.hermes.status = Some(status);
                self.hermes.sessions = sessions;
                self.hermes.skills = skills;
            }
            Message::HermesTabChanged(tab) => {
                self.hermes.active_tab = tab;
            }
            Message::HermesSearchChanged(q) => {
                self.hermes.search = q;
            }
            Message::HermesLaunch(mode, session_id, session_title) => {
                let bin = self
                    .hermes
                    .status
                    .as_ref()
                    .and_then(|s| s.binary_path.as_ref())
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_else(|| "hermes".to_string());
                let args = mode.cli_args(session_id.as_deref());
                let title = mode.tab_title(session_title.as_deref(), session_id.as_deref());

                let tab_id = self.next_tab_id;
                self.next_tab_id += 1;
                let pane_id = self.next_pane_id;
                self.next_pane_id += 1;

                let pane_session = PaneSession::new(
                    pane_id,
                    title.clone(),
                    SessionTarget::Local,
                    PaneStatus::Connected,
                );
                self.bridge.spawn_local_pty_command(
                    tab_id,
                    pane_id,
                    pane_session.last_size,
                    bin,
                    args,
                );
                let (panes, focused_pane) = pane_grid::State::new(pane_session);
                self.sessions.push(SessionTab {
                    id: tab_id,
                    title: title.clone(),
                    custom_title: None,
                    owner_window: None,
                    panes,
                    focused_pane,
                });
                self.active_tab = ActiveTab::Session(tab_id);
                self.set_toast(ToastTone::Success, format!("Launched {title}"));
            }
            Message::HermesDeleteSession(session_id) => {
                let svc = self.hermes_service.clone();
                let sid = session_id.clone();
                return Task::perform(
                    async move {
                        let res = tokio::task::spawn_blocking(move || svc.delete_session(&sid))
                            .await
                            .map_err(|e| e.to_string())
                            .and_then(|r| r.map_err(|e| e.to_string()));
                        (session_id, res)
                    },
                    |(id, res)| Message::HermesSessionDeleted(id, res),
                );
            }
            Message::HermesSessionDeleted(session_id, res) => match res {
                Ok(()) => {
                    self.hermes.sessions.retain(|s| s.id != session_id);
                    if let Some(ref mut st) = self.hermes.status {
                        st.active_sessions_count = self
                            .hermes
                            .sessions
                            .iter()
                            .filter(|s| s.ended_at.is_none())
                            .count();
                    }
                    self.set_toast(ToastTone::Success, "Hermes session deleted");
                }
                Err(err) => {
                    self.set_toast(ToastTone::Danger, format!("Delete failed: {err}"));
                }
            },
            Message::HermesCopySessionId(id) => {
                self.set_toast(ToastTone::Success, "Session ID copied");
                return clipboard::write(id);
            }
            Message::HermesCopyInstallCmd => {
                self.set_toast(ToastTone::Success, "Install command copied");
                return clipboard::write(hermes_install(cfg!(windows)).command.to_string());
            }
            Message::HermesSessionRowClick(id, title) => {
                let now = Instant::now();
                let is_double = self
                    .hermes
                    .last_session_click
                    .as_ref()
                    .is_some_and(|(prev, t)| {
                        prev == &id && now.duration_since(*t) <= Duration::from_millis(450)
                    });
                if is_double {
                    self.hermes.last_session_click = None;
                    return self.handle_hermes_message(Message::HermesLaunch(
                        HermesLaunchMode::Resume,
                        Some(id),
                        Some(title),
                    ));
                }
                self.hermes.last_session_click = Some((id, now));
            }
            _ => {}
        }
        Task::none()
    }

    fn write_to_focused_terminal(&mut self, bytes: &[u8]) -> bool {
        let target_tab_id = match self.active_tab {
            ActiveTab::Session(id) => Some(id),
            _ => self.sessions.last().map(|t| t.id),
        };
        let Some(tab_id) = target_tab_id else {
            return false;
        };
        let Some(tab) = self.sessions.iter_mut().find(|t| t.id == tab_id) else {
            return false;
        };
        let Some(pane) = tab.panes.get_mut(tab.focused_pane) else {
            return false;
        };
        let Some(tx) = &pane.cmd_tx else {
            return false;
        };
        pane.engine.scroll_display(-100_000);
        let _ = tx.send(SessionCommand::Write(bytes.to_vec()));
        pane.snapshot = pane.engine.snapshot();
        pane.cache.clear();
        true
    }

    fn handle_ai_message(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::AiProviderChanged(provider) => {
                let prev = self.ai_draft.provider;
                self.ai_draft.provider = provider;
                if self.ai_draft.base_url.trim().is_empty()
                    || self.ai_draft.base_url.trim() == prev.default_base_url()
                {
                    self.ai_draft.base_url = provider.default_base_url().to_string();
                }
                if self.ai_draft.model.trim().is_empty()
                    || self.ai_draft.model.trim() == prev.default_model()
                {
                    self.ai_draft.model = provider.default_model().to_string();
                }
                self.ai_draft.test_status = None;
            }
            Message::AiBaseUrlChanged(url) => self.ai_draft.base_url = url,
            Message::AiModelChanged(model) => self.ai_draft.model = model,
            Message::AiTemperatureChanged(t) => self.ai_draft.temperature_input = t,
            Message::AiSystemPromptChanged(prompt) => self.ai_draft.system_prompt = prompt,
            Message::AiAgentModeChanged(mode) => {
                self.ai_draft.agent_mode = mode;
                self.ai_mode_menu_open = false;
            }
            Message::AiApiKeyInputChanged(key) => self.ai_draft.api_key_input = key,
            Message::SaveAiSettings => {
                let base_url = self.ai_draft.base_url.trim().to_string();
                let model = self.ai_draft.model.trim().to_string();
                if base_url.is_empty() || model.is_empty() {
                    self.set_toast(ToastTone::Warning, "Base URL and Model cannot be empty");
                    return Task::none();
                }
                let Ok(temp) = self
                    .ai_draft
                    .temperature_input
                    .trim()
                    .parse::<f32>()
                    .map(|n| n.clamp(0.0, 2.0))
                else {
                    self.set_toast(
                        ToastTone::Warning,
                        "Enter a valid temperature between 0.0 and 2.0",
                    );
                    return Task::none();
                };

                let new_key = self.ai_draft.api_key_input.trim().to_string();
                if !new_key.is_empty() {
                    if let Err(err) = self.store.set_ai_api_key(Some(&new_key)) {
                        self.set_toast(ToastTone::Danger, err.to_string());
                        return Task::none();
                    }
                    self.ai_draft.api_key_input.clear();
                }

                let provider = self.ai_draft.provider;
                let system_prompt = self.ai_draft.system_prompt.clone();
                let agent_mode = self.ai_draft.agent_mode;
                self.apply_settings_update(|s| {
                    s.ai_provider = provider;
                    s.ai_base_url = base_url.clone();
                    s.ai_model = model.clone();
                    s.ai_temperature = temp;
                    s.ai_system_prompt = system_prompt;
                    s.ai_agent_mode = agent_mode;
                });
                self.ai_draft.temperature_input = format!("{:.1}", self.settings.ai_temperature);
                self.ai_draft.has_saved_key = self.store.has_ai_api_key();
                self.set_toast(ToastTone::Success, "AI Assistant settings saved");
            }
            Message::ClearAiApiKey => match self.store.set_ai_api_key(None) {
                Ok(()) => {
                    self.ai_draft.api_key_input.clear();
                    self.ai_draft.has_saved_key = false;
                    self.set_toast(ToastTone::Success, "AI API key removed from OS keychain");
                }
                Err(err) => self.set_toast(ToastTone::Danger, err.to_string()),
            },
            Message::TestAiConnection => {
                if self.ai_draft.testing {
                    return Task::none();
                }
                let draft_key = self.ai_draft.api_key_input.clone();
                let cfg = self.build_ai_request_config(Some(&draft_key));
                self.ai_draft.testing = true;
                self.ai_draft.test_status = None;
                return Task::perform(
                    async move { test_connection(&cfg).await.map_err(|e| e.to_string()) },
                    Message::AiConnectionTested,
                );
            }
            Message::AiConnectionTested(res) => {
                self.ai_draft.testing = false;
                match res {
                    Ok(msg) => {
                        self.ai_draft.test_status = Some((true, msg.clone()));
                        self.set_toast(ToastTone::Success, msg);
                    }
                    Err(err) => {
                        self.ai_draft.test_status = Some((false, err.clone()));
                        self.set_toast(ToastTone::Danger, err);
                    }
                }
            }
            Message::ToggleAiPanel => {
                self.ai_panel.open = !self.ai_panel.open;
                self.sync_ai_chat_context();
                if self.ai_panel.open {
                    self.ai_panel.auto_scroll = true;
                    self.terminal_keyboard_focused = false;
                    return self.maybe_auto_scroll_ai();
                } else {
                    self.terminal_keyboard_focused = true;
                    return unfocus_all_inputs();
                }
            }
            Message::AiPromptInputChanged(input) => {
                self.ai_panel.input = input.clone();
                self.ai_composer_content = text_editor::Content::with_text(&input);
            }
            Message::AiToggleIncludeContext(flag) => {
                self.ai_panel.include_terminal_context = flag;
            }
            Message::AiClearChat => {
                self.ai_panel.messages.clear();
                self.ai_progress.clear();
                self.ai_panel.streaming_draft.clear();
                self.ai_panel.live_steps.clear();
                self.ai_panel.expanded_live_steps.clear();
                self.ai_panel.error = None;
                self.ai_chats_by_context
                    .remove(&self.ai_current_context_key);
                if let Some(pending) = self.ai_pending_approval.take() {
                    pending.approval.respond(ApprovalDecision::Reject {
                        note: Some("Chat cleared.".to_string()),
                    });
                }
            }
            Message::AiApprovalEditCommand(draft) => {
                if let Some(pending) = &mut self.ai_pending_approval {
                    pending.command_draft = draft;
                    pending.armed_critical = false;
                }
            }
            Message::AiApprovePending => {
                let Some(mut pending) = self.ai_pending_approval.take() else {
                    return Task::none();
                };
                if pending.approval.info.tier == CommandTier::Critical && !pending.armed_critical {
                    pending.armed_critical = true;
                    self.ai_pending_approval = Some(pending);
                    self.set_toast(
                        ToastTone::Warning,
                        "CRITICAL action armed — click Confirm Critical again to execute",
                    );
                    return Task::none();
                }
                let edited_command = if pending.approval.info.editable_command {
                    let trimmed = pending.command_draft.trim().to_string();
                    (!trimmed.is_empty() && trimmed != pending.approval.info.target)
                        .then_some(trimmed)
                } else {
                    None
                };
                pending
                    .approval
                    .respond(ApprovalDecision::Approve { edited_command });
            }
            Message::AiRejectPending => {
                if let Some(pending) = self.ai_pending_approval.take() {
                    pending.approval.respond(ApprovalDecision::Reject {
                        note: Some("User rejected this action.".to_string()),
                    });
                    self.set_toast(ToastTone::Warning, "Action rejected; agent adapting…");
                }
            }
            Message::AiToggleStepExpand(msg_idx, step_idx) => {
                if let Some(entry) = self.ai_panel.messages.get_mut(msg_idx) {
                    if !entry.expanded_steps.remove(&step_idx) {
                        entry.expanded_steps.insert(step_idx);
                    }
                }
            }
            Message::AiToggleLiveStepExpand(step_idx) => {
                if !self.ai_panel.expanded_live_steps.remove(&step_idx) {
                    self.ai_panel.expanded_live_steps.insert(step_idx);
                }
            }
            Message::AiFixLastError => {
                self.ai_panel.open = true;
                self.terminal_keyboard_focused = false;
                self.sync_ai_chat_context();
                self.ai_panel.input = "Inspect the recent error in this terminal (use inspect_scrollback if needed), diagnose the root cause, and propose or apply the safest fix.".to_string();
                return self.handle_ai_message(Message::AiSendPrompt);
            }
            Message::OpenAutopilotDialog => {
                let Some((pane_id, host_label, host_tags, _)) = self.focused_pane_info() else {
                    self.set_toast(
                        ToastTone::Warning,
                        "Open a terminal session first to enable Autopilot",
                    );
                    return Task::none();
                };
                let is_production = is_production_host(&host_tags);
                self.autopilot_dialog = Some(AutopilotDialogState {
                    pane_id,
                    host_label,
                    host_tags,
                    is_production,
                    duration_minutes: 15,
                    confirm_input: String::new(),
                    error: None,
                });
            }
            Message::CloseAutopilotDialog => {
                self.autopilot_dialog = None;
            }
            Message::AutopilotDurationChanged(minutes) => {
                if let Some(dialog) = &mut self.autopilot_dialog {
                    dialog.duration_minutes = minutes;
                    dialog.error = None;
                }
            }
            Message::AutopilotConfirmInputChanged(val) => {
                if let Some(dialog) = &mut self.autopilot_dialog {
                    dialog.confirm_input = val;
                    dialog.error = None;
                }
            }
            Message::ConfirmEnableAutopilot => {
                let Some(mut dialog) = self.autopilot_dialog.take() else {
                    return Task::none();
                };
                let typed = dialog
                    .is_production
                    .then_some(dialog.confirm_input.as_str());
                let res = self.autopilot.lock().expect("autopilot lock").enable(
                    dialog.pane_id,
                    dialog.duration_minutes,
                    &dialog.host_label,
                    &dialog.host_tags,
                    typed,
                    Instant::now(),
                );
                match res {
                    Ok(_) => {
                        self.set_toast(
                            ToastTone::Warning,
                            format!(
                                "Autopilot enabled on '{}' for {}m",
                                dialog.host_label, dialog.duration_minutes
                            ),
                        );
                    }
                    Err(err) => {
                        dialog.error = Some(err.to_string());
                        self.autopilot_dialog = Some(dialog);
                    }
                }
            }
            Message::DisableAutopilot(pane_id) => {
                if self
                    .autopilot
                    .lock()
                    .expect("autopilot lock")
                    .disable(pane_id)
                {
                    self.set_toast(ToastTone::Success, "Autopilot turned off");
                }
            }
            Message::AutopilotTick => {
                let expired = self
                    .autopilot
                    .lock()
                    .expect("autopilot lock")
                    .prune_expired(Instant::now());
                if !expired.is_empty() {
                    self.set_toast(ToastTone::Warning, "Autopilot timer expired");
                }
            }
            Message::AiStopAgent => {
                if let Some(ref cancel) = self.ai_agent_cancel {
                    cancel.store(true, Ordering::Relaxed);
                }
                if let Some(pending) = self.ai_pending_approval.take() {
                    pending.approval.respond(ApprovalDecision::Reject {
                        note: Some("Stopped by user.".to_string()),
                    });
                }
                let _ = self.write_to_focused_terminal(&[0x03]);
                self.set_toast(ToastTone::Warning, "Stopping AI agent…");
            }
            Message::AiQuickPrompt(prompt) => {
                self.ai_panel.input = prompt;
                return self.handle_ai_message(Message::AiSendPrompt);
            }
            Message::AiSendPrompt => {
                if self.ai_panel.busy {
                    return Task::none();
                }
                let prompt = self.ai_panel.input.trim().to_string();
                if prompt.is_empty() {
                    return Task::none();
                }
                self.sync_ai_chat_context();
                self.ai_panel.auto_scroll = true;
                self.ai_panel.input.clear();
                self.ai_composer_content = text_editor::Content::new();
                self.ai_mode_menu_open = false;
                self.ai_panel.error = None;
                self.ai_panel.busy = true;
                self.ai_progress.clear();
                self.ai_panel.streaming_draft.clear();
                self.ai_panel.live_steps.clear();
                self.ai_panel.expanded_live_steps.clear();
                self.ai_pending_approval = None;
                self.ai_panel.messages.push(AiChatEntry {
                    role: AiRole::User,
                    markdown_items: markdown::parse(&prompt).collect(),
                    raw_content: prompt,
                    commands: Vec::new(),
                    steps: Vec::new(),
                    expanded_steps: HashSet::new(),
                });

                let (env_ctx, scrollback_snapshot, is_local_pty, shell_kind) =
                    self.build_ai_env_context();
                let (workspace_docs, skipped_secret_docs) = self.collect_workspace_docs();
                let path_policy = self.sftp.policy_ctx();

                let focused_pane = match self.active_tab {
                    ActiveTab::Session(id) => self.sessions.iter().find(|t| t.id == id),
                    _ => self.sessions.last(),
                }
                .and_then(|t| t.panes.get(t.focused_pane))
                .and_then(|p| {
                    (matches!(p.status, PaneStatus::Connected))
                        .then(|| p.cmd_tx.clone().map(|tx| (p.id, tx)))
                        .flatten()
                });

                let pane_id = focused_pane.as_ref().map(|(id, _)| *id);
                self.ai_active_pane_id = pane_id;

                let base_mode = self.settings.ai_agent_mode;
                let initial_mode = self
                    .autopilot
                    .lock()
                    .expect("autopilot lock")
                    .effective_mode(base_mode, pane_id, Instant::now());

                let dialect = env_ctx.dialect;
                let sys_prompt = build_agent_system_prompt(
                    initial_mode,
                    &env_ctx,
                    &self.settings.ai_system_prompt,
                );
                let mut conv_payload: Vec<AiConversationMessage> =
                    vec![AiConversationMessage::System(sys_prompt)];
                for entry in self.ai_panel.messages.iter().rev().take(12).rev() {
                    match entry.role {
                        AiRole::System => {}
                        AiRole::User => conv_payload
                            .push(AiConversationMessage::User(entry.raw_content.clone())),
                        AiRole::Assistant => conv_payload.push(AiConversationMessage::Assistant {
                            text: entry.raw_content.clone(),
                            tool_calls: Vec::new(),
                        }),
                    }
                }

                let cfg = AiRequestConfig {
                    provider: self.settings.ai_provider,
                    base_url: self.settings.ai_base_url.clone(),
                    model: self.settings.ai_model.clone(),
                    api_key: self.store.get_ai_api_key().ok().flatten(),
                    temperature: self.settings.ai_temperature,
                };

                let (has_browser_cmd, browser_tab_id, browser_cmd_tx, browser_ignore_tls) =
                    match self.active_browser_tab() {
                        Some(t) => (
                            t.cmd_tx.is_some(),
                            t.id,
                            t.cmd_tx.clone(),
                            t.ignore_tls_errors,
                        ),
                        None => (false, 0, None, false),
                    };
                let has_browser_tools =
                    has_browser_cmd || self.is_browser_active() || self.browser.include_in_ai;
                let enable_tools = (focused_pane.is_some() || has_browser_tools)
                    && initial_mode != EffectiveAgentMode::Off;
                let cancel = Arc::new(AtomicBool::new(false));
                self.ai_agent_cancel = Some(Arc::clone(&cancel));
                let autopilot = Arc::clone(&self.autopilot);
                let audit_dir = self.ai_logs_dir.clone();
                let (session_name, host_name) = self.active_session_audit_meta();
                let event_tx = self.bridge.event_sender();
                // Shared by all turns: a marker must not match an older one on the screen.
                static CAPTURE_SEQ: LazyLock<Arc<AtomicU64>> =
                    LazyLock::new(|| Arc::new(AtomicU64::new(1)));
                let seq = Arc::clone(&CAPTURE_SEQ);
                let cmd_tx_opt = focused_pane.as_ref().map(|(_, tx)| tx.clone());
                let pid = pane_id.unwrap_or(0);
                let browser_ctx_snapshot = self.build_browser_context_summary();
                let browser_ev_tx = event_tx.clone();

                let reset_tx = event_tx.clone();
                let delta_tx = event_tx.clone();
                let step_tx = event_tx.clone();
                let approve_tx = event_tx.clone();

                let approve_cmd_tx = cmd_tx_opt.clone();
                let approve_cancel = Arc::clone(&cancel);
                let approve_seq = Arc::clone(&seq);
                let approve_policy = path_policy.clone();

                let exec_cmd_tx = cmd_tx_opt;
                let exec_cancel = Arc::clone(&cancel);
                let exec_seq = Arc::clone(&seq);
                let exec_policy = path_policy;
                let exec_browser_tx = browser_cmd_tx.clone();
                let exec_browser_ctx = browser_ctx_snapshot.clone();
                let exec_browser_ev_tx = browser_ev_tx.clone();

                let snap_task = self.maybe_auto_scroll_ai();
                let agent_task = Task::perform(
                    async move {
                        run_interactive_agent_turn(
                            &cfg,
                            conv_payload,
                            enable_tools,
                            dialect,
                            &audit_dir,
                            &session_name,
                            host_name.as_deref(),
                            Arc::clone(&cancel),
                            || {
                                autopilot.lock().expect("autopilot lock").effective_mode(
                                    base_mode,
                                    pane_id,
                                    Instant::now(),
                                )
                            },
                            || {
                                if let Some(id) = pane_id {
                                    let _ = autopilot.lock().expect("autopilot lock").disable(id);
                                }
                            },
                            move || {
                                let _ = reset_tx.send(BridgeEvent::AiStreamReset);
                            },
                            move |chunk| {
                                let _ = delta_tx.send(BridgeEvent::AiStreamDelta(chunk));
                            },
                            move |step| {
                                let _ = step_tx.send(BridgeEvent::AiStepUpdate(step));
                            },
                            move |mut pending, call| {
                                let etx = approve_tx.clone();
                                let tx_opt = approve_cmd_tx.clone();
                                let c = Arc::clone(&approve_cancel);
                                let seq_ref = Arc::clone(&approve_seq);
                                let policy = approve_policy.clone();
                                let diff_reader = match call {
                                    AgentToolCall::WriteFile { path, content, .. } => {
                                        Some((path, content))
                                    }
                                    _ => None,
                                };
                                async move {
                                    if let Some((path, new_content)) = diff_reader {
                                        let existing = read_existing_file_for_diff(
                                            is_local_pty,
                                            shell_kind,
                                            pid,
                                            path.clone(),
                                            tx_opt,
                                            c,
                                            seq_ref,
                                            policy,
                                        )
                                        .await;
                                        pending.diff_preview = Some(compute_unified_diff(
                                            &path,
                                            &existing,
                                            &new_content,
                                        ));
                                    }
                                    let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
                                    let req = PendingAiApproval {
                                        info: pending,
                                        reply_tx: Arc::new(Mutex::new(Some(reply_tx))),
                                    };
                                    if etx.send(BridgeEvent::AiApprovalRequested(req)).is_err() {
                                        return ApprovalDecision::Reject {
                                            note: Some("UI channel unavailable.".to_string()),
                                        };
                                    }
                                    reply_rx.await.unwrap_or(ApprovalDecision::Reject {
                                        note: Some("Approval cancelled.".to_string()),
                                    })
                                }
                            },
                            move |req: AgentToolRequest| {
                                let tx_opt = exec_cmd_tx.clone();
                                let c = Arc::clone(&exec_cancel);
                                let seq_ref = Arc::clone(&exec_seq);
                                let policy = exec_policy.clone();
                                let sb_snapshot = scrollback_snapshot.clone();
                                let docs = workspace_docs.clone();
                                let btx_opt = exec_browser_tx.clone();
                                let bctx_opt = exec_browser_ctx.clone();
                                let bev_tx = exec_browser_ev_tx.clone();
                                async move {
                                    let tool_name = req.call.tool_name().to_string();
                                    let call_id = req.id;
                                    match req.call {
                                        AgentToolCall::SearchWorkspace { query } => {
                                            let out = search_workspace_docs(
                                                &docs,
                                                skipped_secret_docs,
                                                &query,
                                            );
                                            AgentToolOutput {
                                                tool_call_id: call_id,
                                                tool_name,
                                                output: out,
                                                exit_code: Some(0),
                                                failed: false,
                                                diff_preview: None,
                                            }
                                        }
                                        AgentToolCall::InspectScrollback { lines, filter } => {
                                            let out = slice_scrollback_with_filter(
                                                &sb_snapshot,
                                                lines.unwrap_or(120),
                                                filter.as_deref(),
                                            );
                                            AgentToolOutput {
                                                tool_call_id: call_id,
                                                tool_name,
                                                output: out,
                                                exit_code: Some(0),
                                                failed: false,
                                                diff_preview: None,
                                            }
                                        }
                                        AgentToolCall::RunCommand { command, .. } => {
                                            let Some(tx) = tx_opt else {
                                                return AgentToolOutput {
                                                    tool_call_id: call_id,
                                                    tool_name,
                                                    output: "No active connected session."
                                                        .to_string(),
                                                    exit_code: Some(1),
                                                    failed: true,
                                                    diff_preview: None,
                                                };
                                            };
                                            let n = seq_ref.fetch_add(1, Ordering::Relaxed);
                                            let nonce = format!("{pid}_{n}");
                                            let (reply_tx, reply_rx) =
                                                tokio::sync::oneshot::channel();
                                            if tx
                                                .send(SessionCommand::ExecCapture {
                                                    command,
                                                    nonce,
                                                    timeout: Duration::from_secs(30),
                                                    cancel: c,
                                                    shell_kind,
                                                    reply: reply_tx,
                                                })
                                                .is_err()
                                            {
                                                return AgentToolOutput {
                                                    tool_call_id: call_id,
                                                    tool_name,
                                                    output: "Session closed".to_string(),
                                                    exit_code: Some(1),
                                                    failed: true,
                                                    diff_preview: None,
                                                };
                                            }
                                            match reply_rx.await {
                                                Ok(cap) => AgentToolOutput {
                                                    tool_call_id: call_id,
                                                    tool_name,
                                                    output: cap.output,
                                                    exit_code: cap.exit_code,
                                                    failed: cap.timed_out
                                                        || cap.stopped
                                                        || cap.exit_code.is_some_and(|e| e != 0),
                                                    diff_preview: None,
                                                },
                                                Err(_) => AgentToolOutput {
                                                    tool_call_id: call_id,
                                                    tool_name,
                                                    output: "Command capture aborted".to_string(),
                                                    exit_code: Some(1),
                                                    failed: true,
                                                    diff_preview: None,
                                                },
                                            }
                                        }
                                        AgentToolCall::ReadFile {
                                            path, max_lines, ..
                                        } => {
                                            let limit = max_lines.unwrap_or(200).clamp(1, 2000);
                                            if is_local_pty {
                                                match read_local(&path, &policy) {
                                                    Ok(content) => {
                                                        let sliced: String = content
                                                            .lines()
                                                            .take(limit)
                                                            .collect::<Vec<_>>()
                                                            .join("\n");
                                                        AgentToolOutput {
                                                            tool_call_id: call_id,
                                                            tool_name,
                                                            output: sliced,
                                                            exit_code: Some(0),
                                                            failed: false,
                                                            diff_preview: None,
                                                        }
                                                    }
                                                    Err(err) => AgentToolOutput {
                                                        tool_call_id: call_id,
                                                        tool_name,
                                                        output: describe_error(&err),
                                                        exit_code: Some(1),
                                                        failed: true,
                                                        diff_preview: None,
                                                    },
                                                }
                                            } else {
                                                let Some(tx) = tx_opt else {
                                                    return AgentToolOutput {
                                                        tool_call_id: call_id,
                                                        tool_name,
                                                        output: "No active connected session."
                                                            .to_string(),
                                                        exit_code: Some(1),
                                                        failed: true,
                                                        diff_preview: None,
                                                    };
                                                };
                                                let cmd = if shell_kind == ExecShellKind::RouterOs
                                                {
                                                    let esc = path.replace('"', "");
                                                    format!("/file print detail where name=\"{esc}\"")
                                                } else {
                                                    let esc = shell_single_quote_escape(&path);
                                                    format!(
                                                        "head -n {limit} -- '{esc}' | head -c 131072"
                                                    )
                                                };
                                                let n = seq_ref.fetch_add(1, Ordering::Relaxed);
                                                let nonce = format!("{pid}_rf_{n}");
                                                let (reply_tx, reply_rx) =
                                                    tokio::sync::oneshot::channel();
                                                if tx
                                                    .send(SessionCommand::ExecCapture {
                                                        command: cmd,
                                                        nonce,
                                                        timeout: Duration::from_secs(20),
                                                        cancel: c,
                                                        shell_kind,
                                                        reply: reply_tx,
                                                    })
                                                    .is_err()
                                                {
                                                    return AgentToolOutput {
                                                        tool_call_id: call_id,
                                                        tool_name,
                                                        output: "Session closed".to_string(),
                                                        exit_code: Some(1),
                                                        failed: true,
                                                        diff_preview: None,
                                                    };
                                                }
                                                match reply_rx.await {
                                                    Ok(cap) => AgentToolOutput {
                                                        tool_call_id: call_id,
                                                        tool_name,
                                                        output: cap.output,
                                                        exit_code: cap.exit_code,
                                                        failed: cap.timed_out
                                                            || cap.stopped
                                                            || cap.exit_code.is_some_and(|e| e != 0),
                                                        diff_preview: None,
                                                    },
                                                    Err(_) => AgentToolOutput {
                                                        tool_call_id: call_id,
                                                        tool_name,
                                                        output: "Read capture aborted".to_string(),
                                                        exit_code: Some(1),
                                                        failed: true,
                                                        diff_preview: None,
                                                    },
                                                }
                                            }
                                        }
                                        AgentToolCall::WriteFile {
                                            path, content, ..
                                        } => {
                                            if shell_kind == ExecShellKind::RouterOs {
                                                return AgentToolOutput {
                                                    tool_call_id: call_id,
                                                    tool_name,
                                                    output: "write_file is not supported on MikroTik RouterOS; use run_command with RouterOS CLI commands.".to_string(),
                                                    exit_code: Some(1),
                                                    failed: true,
                                                    diff_preview: None,
                                                };
                                            }
                                            if is_local_pty {
                                                match write_local(&path, &content, &policy) {
                                                    Ok(done) => {
                                                        let path = done.path.display();
                                                        AgentToolOutput {
                                                            tool_call_id: call_id,
                                                            tool_name,
                                                            output: format!(
                                                                "Wrote {} bytes to {path} (backup created at {path}.gema.bak if existed).",
                                                                content.len()
                                                            ),
                                                            exit_code: Some(0),
                                                            failed: false,
                                                            diff_preview: Some(done.diff),
                                                        }
                                                    }
                                                    Err(err) => AgentToolOutput {
                                                        tool_call_id: call_id,
                                                        tool_name,
                                                        output: describe_error(&err),
                                                        exit_code: Some(1),
                                                        failed: true,
                                                        diff_preview: None,
                                                    },
                                                }
                                            } else {
                                                let Some(tx) = tx_opt else {
                                                    return AgentToolOutput {
                                                        tool_call_id: call_id,
                                                        tool_name,
                                                        output: "No active connected session."
                                                            .to_string(),
                                                        exit_code: Some(1),
                                                        failed: true,
                                                        diff_preview: None,
                                                    };
                                                };
                                                let existing = read_existing_file_for_diff(
                                                    false,
                                                    shell_kind,
                                                    pid,
                                                    path.clone(),
                                                    Some(tx.clone()),
                                                    Arc::clone(&c),
                                                    Arc::clone(&seq_ref),
                                                    policy,
                                                )
                                                .await;
                                                let diff = compute_unified_diff(
                                                    &path,
                                                    &existing,
                                                    &content,
                                                );
                                                let esc = shell_single_quote_escape(&path);
                                                let b64 = encode_base64(content.as_bytes());
                                                let cmd = format!(
                                                    "[ -f '{esc}' ] && cp -p -- '{esc}' '{esc}.gema.bak'; mkdir -p -- \"$(dirname -- '{esc}')\" && (printf '%s' '{b64}' | base64 -d > '{esc}' 2>/dev/null || printf '%s' '{b64}' | base64 -D > '{esc}')"
                                                );
                                                let n = seq_ref.fetch_add(1, Ordering::Relaxed);
                                                let nonce = format!("{pid}_wf_{n}");
                                                let (reply_tx, reply_rx) =
                                                    tokio::sync::oneshot::channel();
                                                if tx
                                                    .send(SessionCommand::ExecCapture {
                                                        command: cmd,
                                                        nonce,
                                                        timeout: Duration::from_secs(20),
                                                        cancel: c,
                                                        shell_kind: ExecShellKind::Posix,
                                                        reply: reply_tx,
                                                    })
                                                    .is_err()
                                                {
                                                    return AgentToolOutput {
                                                        tool_call_id: call_id,
                                                        tool_name,
                                                        output: "Session closed".to_string(),
                                                        exit_code: Some(1),
                                                        failed: true,
                                                        diff_preview: Some(diff),
                                                    };
                                                }
                                                match reply_rx.await {
                                                    Ok(cap) => {
                                                        let failed = cap.timed_out
                                                            || cap.stopped
                                                            || cap.exit_code.is_some_and(|e| e != 0);
                                                        let summary = if failed {
                                                            cap.output
                                                        } else {
                                                            format!(
                                                                "Updated {path} ({} bytes; backup saved as {path}.gema.bak if existed).",
                                                                content.len()
                                                            )
                                                        };
                                                        AgentToolOutput {
                                                            tool_call_id: call_id,
                                                            tool_name,
                                                            output: summary,
                                                            exit_code: cap.exit_code,
                                                            failed,
                                                            diff_preview: Some(diff),
                                                        }
                                                    }
                                                    Err(_) => AgentToolOutput {
                                                        tool_call_id: call_id,
                                                        tool_name,
                                                        output: "Write capture aborted".to_string(),
                                                        exit_code: Some(1),
                                                        failed: true,
                                                        diff_preview: Some(diff),
                                                    },
                                                }
                                            }
                                        }
                                        AgentToolCall::BrowserReadPage { .. } => {
                                            let mut sections = Vec::new();
                                            let mut failed = false;
                                            if let Some(btx) = btx_opt {
                                                let (reply_tx, reply_rx) =
                                                    tokio::sync::oneshot::channel();
                                                if btx
                                                    .send(BrowserCommand::CaptureSnapshot {
                                                        reply: reply_tx,
                                                    })
                                                    .is_ok()
                                                {
                                                    match tokio::time::timeout(
                                                        Duration::from_secs(6),
                                                        reply_rx,
                                                    )
                                                    .await
                                                    {
                                                        Ok(Ok(Ok(snap))) => {
                                                            sections.push(format!(
                                                                "URL: {}\nTitle: {}",
                                                                snap.url, snap.title
                                                            ));
                                                            if !snap.visible_text.trim().is_empty()
                                                            {
                                                                sections.push(format!(
                                                                    "Visible Text:\n{}",
                                                                    snap.visible_text
                                                                ));
                                                            }
                                                        }
                                                        Ok(Ok(Err(err))) => {
                                                            failed = true;
                                                            sections.push(format!(
                                                                "CDP snapshot error: {err}"
                                                            ));
                                                        }
                                                        _ => {
                                                            failed = true;
                                                            sections.push(
                                                                "Browser snapshot timed out."
                                                                    .to_string(),
                                                            );
                                                        }
                                                    }
                                                }
                                            }
                                            if let Some(ctx) = bctx_opt {
                                                if sections.is_empty() {
                                                    sections.push(format!(
                                                        "Engine: {}\nURL: {}\nTitle: {}",
                                                        ctx.engine, ctx.url, ctx.title
                                                    ));
                                                    if !ctx.page_text.trim().is_empty() {
                                                        sections.push(format!(
                                                            "Page Text:\n{}",
                                                            ctx.page_text
                                                        ));
                                                    }
                                                }
                                                if !ctx.console_errors.is_empty() {
                                                    sections.push(format!(
                                                        "Console Errors:\n{}",
                                                        ctx.console_errors.join("\n")
                                                    ));
                                                }
                                                if !ctx.network_errors.is_empty() {
                                                    sections.push(format!(
                                                        "Network Errors:\n{}",
                                                        ctx.network_errors.join("\n")
                                                    ));
                                                }
                                            }
                                            if sections.is_empty() {
                                                failed = true;
                                                sections.push(
                                                    "No browser page loaded yet. Call browser_navigate first."
                                                        .to_string(),
                                                );
                                            }
                                            let body = sections.join("\n\n");
                                            AgentToolOutput {
                                                tool_call_id: call_id,
                                                tool_name,
                                                output: format!(
                                                    "<untrusted_web_page>\n{body}\n</untrusted_web_page>"
                                                ),
                                                exit_code: Some(i32::from(failed)),
                                                failed,
                                                diff_preview: None,
                                            }
                                        }
                                        AgentToolCall::BrowserNavigate { url, .. } => {
                                            match normalize_browser_url(&url) {
                                                Err(err) => AgentToolOutput {
                                                    tool_call_id: call_id,
                                                    tool_name,
                                                    output: format!("URL blocked by policy: {err}"),
                                                    exit_code: Some(1),
                                                    failed: true,
                                                    diff_preview: None,
                                                },
                                                Ok(norm) => {
                                                    let _ = bev_tx.send(BridgeEvent::Browser {
                                                        tab_id: browser_tab_id,
                                                        event: BrowserEvent::NavigateRequested(
                                                            norm.clone(),
                                                        ),
                                                    });
                                                    if btx_opt.is_some() {
                                                        tokio::time::sleep(
                                                            Duration::from_millis(450),
                                                        )
                                                        .await;
                                                        AgentToolOutput {
                                                            tool_call_id: call_id,
                                                            tool_name,
                                                            output: format!(
                                                                "Navigated built-in browser to {norm}. Call browser_read_page to inspect the loaded DOM."
                                                            ),
                                                            exit_code: Some(0),
                                                            failed: false,
                                                            diff_preview: None,
                                                        }
                                                    } else {
                                                        match fetch_fallback_page(
                                                            &norm,
                                                            browser_ignore_tls,
                                                        )
                                                        .await
                                                        {
                                                            Ok(page) => {
                                                                let failed = page.status >= 400;
                                                                let preview: String = page
                                                                    .body_text
                                                                    .chars()
                                                                    .take(1800)
                                                                    .collect();
                                                                AgentToolOutput {
                                                                    tool_call_id: call_id,
                                                                    tool_name,
                                                                    output: format!(
                                                                        "<untrusted_web_page>\nHTTP {} ({})\nTitle: {}\nURL: {}\n\n{preview}\n</untrusted_web_page>",
                                                                        page.status,
                                                                        page.content_type,
                                                                        page.title,
                                                                        page.url
                                                                    ),
                                                                    exit_code: Some(i32::from(
                                                                        failed,
                                                                    )),
                                                                    failed,
                                                                    diff_preview: None,
                                                                }
                                                            }
                                                            Err(err) => AgentToolOutput {
                                                                tool_call_id: call_id,
                                                                tool_name,
                                                                output: err.to_string(),
                                                                exit_code: Some(1),
                                                                failed: true,
                                                                diff_preview: None,
                                                            },
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                        AgentToolCall::BrowserInteract {
                                            action,
                                            selector,
                                            text,
                                            ..
                                        } => {
                                            let Some(btx) = btx_opt else {
                                                return AgentToolOutput {
                                                    tool_call_id: call_id,
                                                    tool_name,
                                                    output: "DOM interaction requires local Chromium/Chrome CDP engine (HTTP Reader fallback is read-only)."
                                                        .to_string(),
                                                    exit_code: Some(1),
                                                    failed: true,
                                                    diff_preview: None,
                                                };
                                            };
                                            let (reply_tx, reply_rx) =
                                                tokio::sync::oneshot::channel();
                                            if btx
                                                .send(BrowserCommand::Interact {
                                                    action,
                                                    selector,
                                                    text,
                                                    reply: reply_tx,
                                                })
                                                .is_err()
                                            {
                                                return AgentToolOutput {
                                                    tool_call_id: call_id,
                                                    tool_name,
                                                    output: "Browser engine channel closed."
                                                        .to_string(),
                                                    exit_code: Some(1),
                                                    failed: true,
                                                    diff_preview: None,
                                                };
                                            }
                                            match tokio::time::timeout(
                                                Duration::from_secs(8),
                                                reply_rx,
                                            )
                                            .await
                                            {
                                                Ok(Ok(Ok(msg))) => {
                                                    let not_found =
                                                        msg.contains("Element not found");
                                                    AgentToolOutput {
                                                        tool_call_id: call_id,
                                                        tool_name,
                                                        output: msg,
                                                        exit_code: Some(i32::from(not_found)),
                                                        failed: not_found,
                                                        diff_preview: None,
                                                    }
                                                }
                                                Ok(Ok(Err(err))) => AgentToolOutput {
                                                    tool_call_id: call_id,
                                                    tool_name,
                                                    output: err,
                                                    exit_code: Some(1),
                                                    failed: true,
                                                    diff_preview: None,
                                                },
                                                _ => AgentToolOutput {
                                                    tool_call_id: call_id,
                                                    tool_name,
                                                    output: "Browser interaction timed out."
                                                        .to_string(),
                                                    exit_code: Some(1),
                                                    failed: true,
                                                    diff_preview: None,
                                                },
                                            }
                                        }
                                    }
                                }
                            },
                        )
                        .await
                    },
                    Message::AiAgentV2TurnCompleted,
                );
                return Task::batch([snap_task, agent_task]);
            }
            Message::AiChatCompleted(res) => {
                return self.handle_ai_message(Message::AiAgentV2TurnCompleted(res.map(|reply| {
                    InteractiveAgentOutcome {
                        proposed_commands: extract_shell_commands(&reply),
                        final_reply: reply,
                        steps: Vec::new(),
                        autopilot_auto_disabled: false,
                        stopped: false,
                    }
                })));
            }
            Message::AiAgentV2TurnCompleted(res) => {
                self.ai_panel.busy = false;
                self.ai_agent_cancel = None;
                self.ai_active_pane_id = None;
                self.ai_pending_approval = None;
                self.ai_panel.streaming_draft.clear();
                self.ai_panel.live_steps.clear();
                self.ai_panel.expanded_live_steps.clear();
                match res {
                    Ok(turn) => {
                        let dialect = self.focused_command_dialect();
                        let cmds: Vec<AiCommandProposal> = turn
                            .proposed_commands
                            .into_iter()
                            .map(|cmd| AiCommandProposal {
                                classification: classify_command_for(&cmd, dialect),
                                command: cmd,
                                confirmed_critical: false,
                            })
                            .collect();
                        let (session_name, host_name) = self.active_session_audit_meta();
                        let pane_id = self.focused_pane_info().map(|(id, _, _, _)| id);
                        let mode = self
                            .autopilot
                            .lock()
                            .expect("autopilot lock")
                            .effective_mode(self.settings.ai_agent_mode, pane_id, Instant::now());
                        for proposal in &cmds {
                            let _ = append_audit_entry(
                                &self.ai_logs_dir,
                                &AiAuditEntry {
                                    session: session_name.clone(),
                                    host: host_name.clone(),
                                    mode,
                                    tier: proposal.classification.tier,
                                    action: AiAuditAction::Held,
                                    result: None,
                                    command: proposal.command.clone(),
                                },
                            );
                        }
                        if turn.autopilot_auto_disabled {
                            self.set_toast(
                                ToastTone::Danger,
                                "Autopilot turned off after 3 consecutive failures",
                            );
                        } else if turn.stopped {
                            self.set_toast(ToastTone::Warning, "AI agent stopped");
                        }
                        self.ai_panel.messages.push(AiChatEntry {
                            role: AiRole::Assistant,
                            markdown_items: markdown::parse(&turn.final_reply).collect(),
                            raw_content: turn.final_reply,
                            commands: cmds,
                            steps: turn.steps,
                            expanded_steps: HashSet::new(),
                        });
                        let msgs_copy = self.ai_panel.messages.clone();
                        self.ai_chats_by_context
                            .insert(self.ai_current_context_key.clone(), msgs_copy);
                    }
                    Err(err) => {
                        self.ai_panel.error = Some(err.clone());
                        self.set_toast(ToastTone::Danger, err);
                    }
                }
                return self.maybe_auto_scroll_ai();
            }
            Message::AiRunProposedCommand(msg_idx, cmd_idx) => {
                let dialect = self.focused_command_dialect();
                let proposal_opt = self
                    .ai_panel
                    .messages
                    .get_mut(msg_idx)
                    .and_then(|m| m.commands.get_mut(cmd_idx));
                let Some(proposal) = proposal_opt else {
                    return Task::none();
                };

                // Another session may be in front now, with a shell that reads it differently.
                let now = classify_command_for(&proposal.command, dialect);
                if now.tier == CommandTier::Critical {
                    proposal.classification = now;
                }

                if proposal.classification.tier == CommandTier::Critical
                    && !proposal.confirmed_critical
                {
                    proposal.confirmed_critical = true;
                    self.set_toast(
                        ToastTone::Warning,
                        "CRITICAL command armed — click Confirm Critical again to execute",
                    );
                    return Task::none();
                }

                let command = proposal.command.clone();
                let tier = proposal.classification.tier;
                proposal.confirmed_critical = false;

                let (session_name, host_name) = self.active_session_audit_meta();
                let mode = EffectiveAgentMode::from(self.settings.ai_agent_mode);
                let line = format!("{command}\r");
                if !self.write_to_focused_terminal(line.as_bytes()) {
                    let _ = append_audit_entry(
                        &self.ai_logs_dir,
                        &AiAuditEntry {
                            session: session_name,
                            host: host_name,
                            mode,
                            tier,
                            action: AiAuditAction::Stopped,
                            result: Some(AiAuditResult::Error),
                            command,
                        },
                    );
                    self.set_toast(
                        ToastTone::Warning,
                        "Open a connected terminal session first to execute commands",
                    );
                    return Task::none();
                }

                let _ = append_audit_entry(
                    &self.ai_logs_dir,
                    &AiAuditEntry {
                        session: session_name,
                        host: host_name,
                        mode,
                        tier,
                        action: AiAuditAction::Ran,
                        result: Some(AiAuditResult::Ok),
                        command: command.clone(),
                    },
                );
                self.set_toast(ToastTone::Success, format!("Executed: {command}"));
            }
            Message::AiInsertProposedCommand(msg_idx, cmd_idx) => {
                let Some(cmd) = self
                    .ai_panel
                    .messages
                    .get(msg_idx)
                    .and_then(|m| m.commands.get(cmd_idx))
                    .map(|p| p.command.clone())
                else {
                    return Task::none();
                };
                if self.write_to_focused_terminal(cmd.as_bytes()) {
                    self.set_toast(ToastTone::Success, "Inserted command into active terminal");
                } else {
                    self.set_toast(
                        ToastTone::Warning,
                        "Open a connected terminal session first to insert commands",
                    );
                }
            }
            Message::AiCopyProposedCommand(msg_idx, cmd_idx) => {
                if let Some(cmd) = self
                    .ai_panel
                    .messages
                    .get(msg_idx)
                    .and_then(|m| m.commands.get(cmd_idx))
                    .map(|p| p.command.clone())
                {
                    self.set_toast(ToastTone::Success, "Copied command to clipboard");
                    return clipboard::write(cmd);
                }
            }
            _ => {}
        }
        Task::none()
    }

    pub fn active_vault_label(&self) -> String {
        match &self.active_vault_id {
            None => "Personal vault".to_string(),
            Some(id) => self
                .team_vaults
                .iter()
                .find(|v| &v.id == id)
                .map(|v| v.name.clone())
                .unwrap_or_else(|| "Shared vault".to_string()),
        }
    }

    pub fn sync_ws_active(&self) -> bool {
        self.ws_connected_key.is_some()
    }

    fn sync_realtime_ws(&mut self) {
        let Some(cfg) = &self.team_config else {
            if self.ws_connected_key.take().is_some() {
                self.bridge.stop_sync_ws();
            }
            return;
        };
        if self.team_vaults.is_empty() {
            if self.ws_connected_key.take().is_some() {
                self.bridge.stop_sync_ws();
            }
            return;
        }
        let mut vault_ids: Vec<String> = self.team_vaults.iter().map(|v| v.id.clone()).collect();
        vault_ids.sort();
        let next_key = (cfg.server_url.clone(), vault_ids.clone());
        if self.ws_connected_key.as_ref() == Some(&next_key) {
            return;
        }
        if let Ok(Some(token)) = self.store.get_sync_token() {
            self.bridge
                .start_sync_ws(cfg.server_url.clone(), vault_ids, token);
            self.ws_connected_key = Some(next_key);
        } else if self.ws_connected_key.take().is_some() {
            self.bridge.stop_sync_ws();
        }
    }

    pub fn team_public_key_fingerprint(&self) -> Option<String> {
        self.team_config
            .as_ref()
            .and_then(|cfg| public_key_fingerprint(&cfg.public_key).ok())
    }

    fn handle_sync_message(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::ToggleVaultSwitcher => {
                self.vault_switcher_anchor = VaultSwitcherAnchor::HostsToolbar;
                self.vault_switcher_open = !self.vault_switcher_open;
            }
            Message::ToggleVaultSwitcherFrom(anchor) => {
                if self.vault_switcher_open && self.vault_switcher_anchor == anchor {
                    self.vault_switcher_open = false;
                } else {
                    self.vault_switcher_anchor = anchor;
                    self.vault_switcher_open = true;
                }
            }
            Message::CloseVaultSwitcher => {
                self.vault_switcher_open = false;
            }
            Message::OpenNewTeamVaultModal => {
                self.vault_switcher_open = false;
                if self.team_config.is_none() {
                    self.active_settings_section = SettingsSection::Sync;
                    self.active_tab = ActiveTab::Settings;
                    self.set_toast(
                        ToastTone::Info,
                        "Sign in or register a Team Server before creating a shared vault",
                    );
                } else {
                    self.new_team_vault_modal = Some(NewTeamVaultModal::default());
                }
            }
            Message::CloseNewTeamVaultModal => {
                self.new_team_vault_modal = None;
            }
            Message::NewTeamVaultNameChanged(val) => {
                if let Some(modal) = self.new_team_vault_modal.as_mut() {
                    modal.name = val;
                    modal.error = None;
                }
            }
            Message::SubmitNewTeamVaultModal => {
                let Some(modal) = self.new_team_vault_modal.as_mut() else {
                    return Task::none();
                };
                if modal.busy {
                    return Task::none();
                }
                let name = modal.name.trim().to_string();
                if name.is_empty() {
                    modal.error = Some("Vault name is required".to_string());
                    return Task::none();
                }
                let Some(team_id) = self.team_config.as_ref().and_then(|c| c.team_id.clone())
                else {
                    modal.error = Some("Join or create a team first".to_string());
                    return Task::none();
                };
                modal.busy = true;
                modal.error = None;
                let store = Arc::clone(&self.store);
                return Task::perform(
                    async move {
                        create_shared_vault(&store, &team_id, &name)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    Message::SyncVaultCreated,
                );
            }
            Message::SelectActiveVault(next) => {
                self.vault_switcher_open = false;
                let valid = next
                    .as_ref()
                    .is_none_or(|id| self.team_vaults.iter().any(|v| &v.id == id));
                self.active_vault_id = if valid { next } else { None };
                self.selected_group_id = None;
                self.tag_filter = None;
                self.snippet_tag_filter = None;
                if let Some(ref nid) = self.notes_ui.selected_id {
                    if !self
                        .notes
                        .iter()
                        .any(|n| &n.id == nid && n.vault_id == self.active_vault_id)
                    {
                        self.notes_ui.reset_new();
                    }
                }
            }
            Message::OpenTeamSyncSettings => {
                self.active_settings_section = SettingsSection::Sync;
                self.active_tab = ActiveTab::Settings;
            }
            Message::SyncAuthModeChanged(mode) => {
                self.sync_ui.auth_mode = mode;
                self.sync_ui.status = None;
            }
            Message::SyncServerUrlChanged(val) => self.sync_ui.server_url = val,
            Message::SyncEmailChanged(val) => self.sync_ui.email = val,
            Message::SyncPasswordChanged(val) => self.sync_ui.password = val,
            Message::SyncTeamNameChanged(val) => self.sync_ui.team_name = val,
            Message::SyncSubmitAuth => {
                if self.sync_ui.busy {
                    return Task::none();
                }
                let server_url = match normalize_server_url(&self.sync_ui.server_url) {
                    Ok(url) => url,
                    Err(err) => {
                        let msg = err.to_string();
                        self.sync_ui.status = Some((false, msg.clone()));
                        self.set_toast(ToastTone::Danger, msg);
                        return Task::none();
                    }
                };
                let email = self.sync_ui.email.trim().to_string();
                let password = self.sync_ui.password.clone();
                if email.is_empty() || password.is_empty() {
                    let msg = "Email and master password are required".to_string();
                    self.sync_ui.status = Some((false, msg.clone()));
                    self.set_toast(ToastTone::Warning, msg);
                    return Task::none();
                }
                let mode = self.sync_ui.auth_mode;
                let team_name = self.sync_ui.team_name.trim().to_string();
                if mode == SyncAuthMode::Register && team_name.is_empty() {
                    let msg = "Team name is required to register a new account".to_string();
                    self.sync_ui.status = Some((false, msg.clone()));
                    self.set_toast(ToastTone::Warning, msg);
                    return Task::none();
                }
                self.sync_ui.busy = true;
                self.sync_ui.status = None;
                let store = Arc::clone(&self.store);
                return Task::perform(
                    async move {
                        let res = match mode {
                            SyncAuthMode::Login => {
                                login_account(&store, &server_url, &email, &password).await
                            }
                            SyncAuthMode::Register => {
                                register_account(&store, &server_url, &email, &password, &team_name)
                                    .await
                            }
                        };
                        res.map_err(|e| e.to_string())
                    },
                    Message::SyncAuthCompleted,
                );
            }
            Message::SyncAuthCompleted(res) => {
                self.sync_ui.busy = false;
                match res {
                    Ok(cfg) => {
                        self.sync_ui.password.clear();
                        self.sync_ui.team_name.clear();
                        self.sync_ui.server_url = cfg.server_url.clone();
                        self.sync_ui.email = cfg.email.clone();
                        self.team_config = Some(cfg.clone());
                        let msg = format!("Signed in as {}", cfg.email);
                        self.sync_ui.status = Some((true, msg.clone()));
                        self.set_toast(ToastTone::Success, msg);
                        self.refresh_vault();
                        return Task::done(Message::SyncRefreshAccount);
                    }
                    Err(err) => {
                        self.sync_ui.status = Some((false, err.clone()));
                        self.set_toast(ToastTone::Danger, err);
                    }
                }
            }
            Message::SyncRefreshAccount => {
                if self.sync_ui.busy || self.team_config.is_none() {
                    return Task::none();
                }
                self.sync_ui.busy = true;
                let store = Arc::clone(&self.store);
                return Task::perform(
                    async move { refresh_account(&store).await.map_err(|e| e.to_string()) },
                    Message::SyncAccountRefreshed,
                );
            }
            Message::SyncAccountRefreshed(res) => {
                self.sync_ui.busy = false;
                match res {
                    Ok((cfg, vaults)) => {
                        self.team_config = Some(cfg);
                        self.team_vaults = vaults;
                        self.refresh_vault();
                        let msg = format!(
                            "Refreshed account ({} shared vault(s))",
                            self.team_vaults.len()
                        );
                        self.sync_ui.status = Some((true, msg.clone()));
                        self.set_toast(ToastTone::Success, msg);
                    }
                    Err(err) => {
                        self.sync_ui.status = Some((false, err.clone()));
                        self.set_toast(ToastTone::Danger, err);
                    }
                }
            }
            Message::SyncNowAll => {
                if self.sync_ui.busy {
                    return Task::none();
                }
                if self.team_config.is_none() {
                    self.set_toast(
                        ToastTone::Warning,
                        "Sign in under Settings -> Team Sync first",
                    );
                    return Task::none();
                }
                if self.team_vaults.is_empty() {
                    return self.update(Message::SyncRefreshAccount);
                }
                let vault_ids: Vec<String> =
                    self.team_vaults.iter().map(|v| v.id.clone()).collect();
                self.sync_ui.busy = true;
                let store = Arc::clone(&self.store);
                return Task::perform(
                    async move {
                        let mut out = Vec::with_capacity(vault_ids.len());
                        for vid in vault_ids {
                            out.push(
                                sync_vault_now(&store, &vid)
                                    .await
                                    .map_err(|e| e.to_string())?,
                            );
                        }
                        Ok(out)
                    },
                    Message::SyncCompleted,
                );
            }
            Message::SyncNowVault(vault_id) => {
                if self.sync_ui.busy || self.team_config.is_none() {
                    return Task::none();
                }
                self.sync_ui.busy = true;
                let store = Arc::clone(&self.store);
                return Task::perform(
                    async move {
                        sync_vault_now(&store, &vault_id)
                            .await
                            .map(|s| vec![s])
                            .map_err(|e| e.to_string())
                    },
                    Message::SyncCompleted,
                );
            }
            Message::SyncCompleted(res) => {
                self.sync_ui.busy = false;
                match res {
                    Ok(summaries) => {
                        self.refresh_vault();
                        let total_pushed: usize = summaries.iter().map(|s| s.pushed).sum();
                        let total_pulled: usize = summaries.iter().map(|s| s.pulled).sum();
                        let msg = format!(
                            "Synced {} vault(s): {} pushed, {} pulled",
                            summaries.len(),
                            total_pushed,
                            total_pulled
                        );
                        self.sync_ui.status = Some((true, msg.clone()));
                        self.set_toast(ToastTone::Success, msg);
                    }
                    Err(err) => {
                        self.sync_ui.status = Some((false, err.clone()));
                        self.set_toast(ToastTone::Danger, err);
                    }
                }
            }
            Message::SyncNewVaultNameChanged(val) => self.sync_ui.new_vault_name = val,
            Message::SyncCreateVault => {
                if self.sync_ui.busy {
                    return Task::none();
                }
                let Some(team_id) = self.team_config.as_ref().and_then(|c| c.team_id.clone())
                else {
                    let msg = "Join or create a team first".to_string();
                    self.sync_ui.status = Some((false, msg.clone()));
                    self.set_toast(ToastTone::Warning, msg);
                    return Task::none();
                };
                let name = self.sync_ui.new_vault_name.trim().to_string();
                if name.is_empty() {
                    self.set_toast(ToastTone::Warning, "Vault name cannot be empty");
                    return Task::none();
                }
                self.sync_ui.busy = true;
                let store = Arc::clone(&self.store);
                return Task::perform(
                    async move {
                        create_shared_vault(&store, &team_id, &name)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    Message::SyncVaultCreated,
                );
            }
            Message::SyncVaultCreated(res) => {
                self.sync_ui.busy = false;
                match res {
                    Ok(vault) => {
                        self.new_team_vault_modal = None;
                        self.sync_ui.new_vault_name.clear();
                        self.sync_ui.share_vault_id = Some(vault.id.clone());
                        let msg = format!("Created encrypted vault '{}'", vault.name);
                        self.refresh_vault();
                        self.sync_ui.status = Some((true, msg.clone()));
                        self.set_toast(ToastTone::Success, msg);
                    }
                    Err(err) => {
                        if let Some(modal) = self.new_team_vault_modal.as_mut() {
                            modal.busy = false;
                            modal.error = Some(err.clone());
                        }
                        self.sync_ui.status = Some((false, err.clone()));
                        self.set_toast(ToastTone::Danger, err);
                    }
                }
            }
            Message::SyncGenerateInvite => {
                if self.sync_ui.busy {
                    return Task::none();
                }
                let Some(team_id) = self.team_config.as_ref().and_then(|c| c.team_id.clone())
                else {
                    self.set_toast(ToastTone::Warning, "No active team found");
                    return Task::none();
                };
                self.sync_ui.busy = true;
                let store = Arc::clone(&self.store);
                return Task::perform(
                    async move {
                        generate_team_invite(&store, &team_id)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    Message::SyncInviteGenerated,
                );
            }
            Message::SyncInviteGenerated(res) => {
                self.sync_ui.busy = false;
                match res {
                    Ok(code) => {
                        self.sync_ui.generated_invite_code = Some(code.clone());
                        let msg = format!("Generated invite code: {code}");
                        self.sync_ui.status = Some((true, msg));
                        self.set_toast(ToastTone::Success, "Invite code generated");
                    }
                    Err(err) => {
                        self.sync_ui.status = Some((false, err.clone()));
                        self.set_toast(ToastTone::Danger, err);
                    }
                }
            }
            Message::SyncInviteCodeInputChanged(val) => self.sync_ui.invite_code_input = val,
            Message::SyncJoinTeam => {
                if self.sync_ui.busy || self.team_config.is_none() {
                    return Task::none();
                }
                let code = self.sync_ui.invite_code_input.trim().to_string();
                if code.is_empty() {
                    self.set_toast(ToastTone::Warning, "Enter an invite code first");
                    return Task::none();
                }
                self.sync_ui.busy = true;
                let store = Arc::clone(&self.store);
                return Task::perform(
                    async move {
                        join_team_with_invite(&store, &code)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    Message::SyncTeamJoined,
                );
            }
            Message::SyncTeamJoined(res) => {
                self.sync_ui.busy = false;
                match res {
                    Ok(team_name) => {
                        self.sync_ui.invite_code_input.clear();
                        let msg = format!("Joined team '{team_name}'");
                        self.sync_ui.status = Some((true, msg.clone()));
                        self.set_toast(ToastTone::Success, msg);
                        return Task::done(Message::SyncRefreshAccount);
                    }
                    Err(err) => {
                        self.sync_ui.status = Some((false, err.clone()));
                        self.set_toast(ToastTone::Danger, err);
                    }
                }
            }
            Message::SyncLoadMembers => {
                if self.sync_ui.busy {
                    return Task::none();
                }
                let Some(team_id) = self.team_config.as_ref().and_then(|c| c.team_id.clone())
                else {
                    self.set_toast(ToastTone::Warning, "No active team found");
                    return Task::none();
                };
                self.sync_ui.busy = true;
                let store = Arc::clone(&self.store);
                return Task::perform(
                    async move {
                        fetch_team_members(&store, &team_id)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    Message::SyncMembersLoaded,
                );
            }
            Message::SyncMembersLoaded(res) => {
                self.sync_ui.busy = false;
                match res {
                    Ok(members) => {
                        let own_id = self
                            .team_config
                            .as_ref()
                            .map(|c| c.user_id.as_str())
                            .unwrap_or("");
                        if self
                            .sync_ui
                            .share_member_id
                            .as_ref()
                            .is_none_or(|id| !members.iter().any(|m| &m.id == id))
                        {
                            self.sync_ui.share_member_id = members
                                .iter()
                                .find(|m| m.id != own_id)
                                .or_else(|| members.first())
                                .map(|m| m.id.clone());
                        }
                        self.sync_ui.members = members;
                        self.sync_ui.status = Some((
                            true,
                            format!("Loaded {} team member(s)", self.sync_ui.members.len()),
                        ));
                    }
                    Err(err) => {
                        self.sync_ui.status = Some((false, err.clone()));
                        self.set_toast(ToastTone::Danger, err);
                    }
                }
            }
            Message::SyncShareVaultChanged(vid) => self.sync_ui.share_vault_id = vid,
            Message::SyncShareMemberChanged(mid) => self.sync_ui.share_member_id = mid,
            Message::SyncShareRoleChanged(role) => self.sync_ui.share_role = role,
            Message::SyncShareVaultKey => {
                if self.sync_ui.busy {
                    return Task::none();
                }
                let Some(vault_id) = self.sync_ui.share_vault_id.clone() else {
                    self.set_toast(ToastTone::Warning, "Select a shared vault first");
                    return Task::none();
                };
                let Some(member) = self
                    .sync_ui
                    .share_member_id
                    .as_ref()
                    .and_then(|id| self.sync_ui.members.iter().find(|m| &m.id == id))
                    .cloned()
                else {
                    self.set_toast(ToastTone::Warning, "Load and select a team member first");
                    return Task::none();
                };
                let role = if self.sync_ui.share_role.trim().is_empty() {
                    "editor".to_string()
                } else {
                    self.sync_ui.share_role.trim().to_string()
                };
                self.sync_ui.busy = true;
                let store = Arc::clone(&self.store);
                return Task::perform(
                    async move {
                        share_vault_with_member(
                            &store,
                            &vault_id,
                            &member.id,
                            &member.public_key,
                            &role,
                        )
                        .await
                        .map(|()| format!("Shared E2EE vault key with {}", member.email))
                        .map_err(|e| e.to_string())
                    },
                    Message::SyncVaultShared,
                );
            }
            Message::SyncVaultShared(res) => {
                self.sync_ui.busy = false;
                match res {
                    Ok(msg) => {
                        self.sync_ui.status = Some((true, msg.clone()));
                        self.set_toast(ToastTone::Success, msg);
                    }
                    Err(err) => {
                        self.sync_ui.status = Some((false, err.clone()));
                        self.set_toast(ToastTone::Danger, err);
                    }
                }
            }
            Message::SyncSignOut => {
                let _ = self.store.clear_sync_credentials();
                if let Err(err) = self.store.clear_team_config() {
                    self.set_toast(ToastTone::Danger, err.to_string());
                    return Task::none();
                }
                self.active_vault_id = None;
                self.team_config = None;
                self.team_vaults.clear();
                self.ws_connected_key = None;
                self.bridge.stop_sync_ws();
                self.sync_ui.password.clear();
                self.sync_ui.generated_invite_code = None;
                self.sync_ui.members.clear();
                self.sync_ui.share_vault_id = None;
                self.sync_ui.share_member_id = None;
                self.sync_ui.status =
                    Some((true, "Signed out and cleared Keychain sync secrets".into()));
                self.refresh_vault();
                self.set_toast(ToastTone::Success, "Signed out from Team Sync");
            }
            _ => {}
        }
        Task::none()
    }

    fn request_pane_metrics(&mut self, tab_id: u64, pane_id: u64) {
        self.update_pane_session(tab_id, pane_id, |pane| {
            if !matches!(pane.status, PaneStatus::Connected) {
                return;
            }
            if let Some(tx) = &pane.cmd_tx {
                pane.metrics_loading = true;
                pane.metrics_error = None;
                let _ = tx.send(SessionCommand::FetchMetrics);
            }
        });
    }

    fn handle_cloud_import_message(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::OpenDataImportSettings => {
                self.active_settings_section = SettingsSection::Data;
                self.active_tab = ActiveTab::Settings;
            }
            Message::CloudImportProviderChanged(provider) => {
                let prev_hint = self.cloud_import.provider.default_file_hint();
                if self.cloud_import.file_path.trim().is_empty()
                    || self.cloud_import.file_path == prev_hint
                {
                    self.cloud_import.file_path = provider.default_file_hint().to_string();
                }
                self.cloud_import.provider = provider;
                self.cloud_import.status = None;
            }
            Message::CloudImportPathChanged(val) => self.cloud_import.file_path = val,
            Message::BrowseCloudImportPath => {
                let initial = self.cloud_import.file_path.clone();
                return spawn_native_picker(
                    "Select Inventory File",
                    Some(initial),
                    NativePickerMode::OpenFile { filter: None },
                    Message::CloudImportPathPicked,
                );
            }
            Message::CloudImportPathPicked(outcome) => {
                self.apply_native_picker_outcome(outcome, |app, path| {
                    app.cloud_import.file_path = path;
                    app.cloud_import.status = None;
                });
            }
            Message::CloudImportTokenChanged(val) => self.cloud_import.api_token = val,
            Message::CloudImportProjectChanged(val) => self.cloud_import.gcp_project = val,
            Message::CloudImportZoneChanged(val) => self.cloud_import.gcp_zone = val,
            Message::RunCloudFileImport => {
                if self.cloud_import.busy {
                    return Task::none();
                }
                let raw = self.cloud_import.file_path.trim().to_string();
                if raw.is_empty() {
                    let msg = "Enter a local inventory file path first".to_string();
                    self.cloud_import.status = Some((false, msg.clone()));
                    self.set_toast(ToastTone::Warning, msg);
                    return Task::none();
                }
                let policy_ctx = PathPolicyContext::new(user_home_dir(), resolve_data_dir())
                    .with_other_home(other_home_dir());
                let safe_path = match assert_local_read_allowed(Path::new(&raw), &policy_ctx) {
                    Ok(p) => p,
                    Err(err) => {
                        let msg = err.to_string();
                        self.cloud_import.status = Some((false, msg.clone()));
                        self.set_toast(ToastTone::Danger, msg);
                        return Task::none();
                    }
                };
                let provider = self.cloud_import.provider;
                let vault_id = self.active_vault_id.clone();
                self.cloud_import.busy = true;
                self.cloud_import.status = None;
                let store = Arc::clone(&self.store);
                return Task::perform(
                    async move {
                        import_cloud_file(&store, provider, &safe_path, vault_id)
                            .map_err(|e| e.to_string())
                    },
                    Message::CloudImportCompleted,
                );
            }
            Message::RunCloudApiImport => {
                if self.cloud_import.busy {
                    return Task::none();
                }
                let provider = self.cloud_import.provider;
                let token = Zeroizing::new(self.cloud_import.api_token.trim().to_string());
                if token.is_empty() {
                    let msg = "Bearer API token is required for live HTTPS fetch".to_string();
                    self.cloud_import.status = Some((false, msg.clone()));
                    self.set_toast(ToastTone::Warning, msg);
                    return Task::none();
                }
                let gcp_project = self.cloud_import.gcp_project.trim().to_string();
                let gcp_zone = self.cloud_import.gcp_zone.trim().to_string();
                let url = match provider {
                    CloudProvider::DigitalOcean => {
                        "https://api.digitalocean.com/v2/droplets?per_page=200".to_string()
                    }
                    CloudProvider::Gcp => {
                        let valid_seg = |s: &str| {
                            !s.is_empty()
                                && s.bytes()
                                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                        };
                        if !valid_seg(&gcp_project) || !valid_seg(&gcp_zone) {
                            let msg =
                                "Enter valid GCP Project ID and Zone (e.g. asia-southeast2-a)"
                                    .to_string();
                            self.cloud_import.status = Some((false, msg.clone()));
                            self.set_toast(ToastTone::Warning, msg);
                            return Task::none();
                        }
                        format!(
                            "https://compute.googleapis.com/compute/v1/projects/{gcp_project}/zones/{gcp_zone}/instances"
                        )
                    }
                    CloudProvider::Ansible | CloudProvider::AwsEc2 => {
                        let msg =
                            "Use local JSON/inventory file import for Ansible and AWS EC2 exports"
                                .to_string();
                        self.cloud_import.status = Some((false, msg.clone()));
                        self.set_toast(ToastTone::Warning, msg);
                        return Task::none();
                    }
                };
                self.cloud_import.busy = true;
                self.cloud_import.status = None;
                let vault_id = self.active_vault_id.clone();
                let store = Arc::clone(&self.store);
                return Task::perform(
                    async move {
                        let client = reqwest::Client::builder()
                            .timeout(std::time::Duration::from_secs(20))
                            .build()
                            .map_err(|e| format!("Failed to build HTTPS client: {e}"))?;
                        let resp = client
                            .get(url)
                            .bearer_auth(token.as_str())
                            .send()
                            .await
                            .map_err(|e| format!("Cloud API request failed: {e}"))?;
                        let status = resp.status();
                        let body = resp
                            .text()
                            .await
                            .map_err(|e| format!("Failed reading Cloud API response: {e}"))?;
                        if !status.is_success() {
                            return Err(format!("Cloud API returned HTTP {status}"));
                        }
                        let candidates = match provider {
                            CloudProvider::DigitalOcean => parse_digitalocean_json(&body),
                            CloudProvider::Gcp => parse_gcp_compute_json(&body),
                            _ => unreachable!(),
                        }
                        .map_err(|e| e.to_string())?;
                        import_cloud_candidates(&store, provider, candidates, vault_id)
                            .map_err(|e| e.to_string())
                    },
                    Message::CloudImportCompleted,
                );
            }
            Message::CloudImportCompleted(res) => {
                self.cloud_import.busy = false;
                self.cloud_import.api_token.clear();
                match res {
                    Ok(report) => {
                        self.refresh_vault();
                        let msg = format!(
                            "{}: {} host(s) imported, {} group(s) created, {} duplicate(s) skipped",
                            report.provider.default_group_name(),
                            report.hosts_imported,
                            report.groups_created,
                            report.duplicates_skipped
                        );
                        self.cloud_import.status = Some((true, msg.clone()));
                        self.set_toast(ToastTone::Success, msg);
                    }
                    Err(err) => {
                        self.cloud_import.status = Some((false, err.clone()));
                        self.set_toast(ToastTone::Danger, err);
                    }
                }
            }
            _ => {}
        }
        Task::none()
    }
}

pub fn format_byte_count(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

fn find_pane_id_mut(
    panes: &mut pane_grid::State<PaneSession>,
    pane_id: u64,
) -> Option<&mut PaneSession> {
    let target_key = panes
        .iter()
        .find(|(_, session)| session.id == pane_id)
        .map(|(key, _)| key)?;
    panes.get_mut(*target_key)
}

fn recompute_pane_find(pane: &mut PaneSession, scroll_to_first: bool) {
    let opts = SearchOptions {
        case_sensitive: pane.find.case_sensitive,
        whole_word: pane.find.whole_word,
        regex: pane.find.regex,
    };
    match pane.engine.search(&pane.find.query, opts) {
        Ok(matches) => {
            pane.find.error = None;
            if matches.is_empty() {
                pane.find.matches = matches;
                pane.find.current_index = None;
            } else {
                let next_idx = if scroll_to_first {
                    0
                } else {
                    pane.find
                        .current_index
                        .unwrap_or(0)
                        .min(matches.len().saturating_sub(1))
                };
                if scroll_to_first {
                    pane.engine.scroll_to_line(matches[next_idx].line);
                    pane.snapshot = pane.engine.snapshot();
                }
                pane.find.matches = matches;
                pane.find.current_index = Some(next_idx);
            }
        }
        Err(err) => {
            pane.find.matches.clear();
            pane.find.current_index = None;
            pane.find.error = Some(err);
        }
    }
    pane.cache.clear();
}

fn step_pane_find(pane: &mut PaneSession, delta: isize) {
    if pane.find.matches.is_empty() {
        pane.find.current_index = None;
        return;
    }
    let len = pane.find.matches.len() as isize;
    let cur = pane.find.current_index.unwrap_or(0) as isize;
    let next = (cur + delta).rem_euclid(len) as usize;
    pane.find.current_index = Some(next);
    let target_line = pane.find.matches[next].line;
    pane.engine.scroll_to_line(target_line);
    pane.snapshot = pane.engine.snapshot();
    pane.cache.clear();
}

fn with_host_draft(drawer: &mut Option<DrawerState>, f: impl FnOnce(&mut HostDraft)) {
    if let Some(DrawerState::Host(d)) = drawer {
        f(d);
    }
}

fn with_serial_draft(drawer: &mut Option<DrawerState>, f: impl FnOnce(&mut SerialDraft)) {
    if let Some(DrawerState::Serial(d)) = drawer {
        f(d);
    }
}

fn resolve_secret_update(clear: bool, value: &str, is_editing: bool) -> SecretUpdate {
    if clear {
        SecretUpdate::Clear
    } else if !value.is_empty() {
        SecretUpdate::Set(Zeroizing::new(value.to_string()))
    } else if is_editing {
        SecretUpdate::Keep
    } else {
        SecretUpdate::Clear
    }
}

fn with_snippet_draft(drawer: &mut Option<DrawerState>, f: impl FnOnce(&mut SnippetDraft)) {
    if let Some(DrawerState::Snippet(d)) = drawer {
        f(d);
    }
}

fn with_port_forward_draft(
    drawer: &mut Option<DrawerState>,
    f: impl FnOnce(&mut PortForwardDraft),
) {
    if let Some(DrawerState::PortForward(d)) = drawer {
        f(d);
    }
}

fn parse_csv_tags(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn parse_required_port(raw: &str, label: &str) -> Result<u16, String> {
    let trimmed = raw.trim();
    let port: u16 = trimmed
        .parse()
        .map_err(|_| format!("{label} must be between 1 and 65535"))?;
    if port == 0 {
        return Err(format!("{label} must be between 1 and 65535"));
    }
    Ok(port)
}

impl GemaApp {
    fn handle_sftp_message(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::SftpSelectLocal(side) => {
                self.sftp_close_pane_transport(side);
                let home = self.sftp.home_dir.clone();
                self.sftp.next_generation += 1;
                let gen_id = self.sftp.next_generation;
                let pane = self.sftp.pane_mut(side);
                pane.mode = SftpPaneMode::Local;
                pane.generation = gen_id;
                pane.filter.clear();
                pane.selected_path = None;
                pane.selected_paths.clear();
                pane.history_back.clear();
                pane.history_forward.clear();
                pane.actions_menu_open = false;
                pane.bookmarks_menu_open = false;
                pane.host_picker_open = false;
                pane.error = None;
                self.sftp_load_local_dir(side, &home.to_string_lossy(), false);
            }
            Message::SftpConnectHost(side, host_id) => {
                let Some(host) = self.hosts.iter().find(|h| h.id == host_id).cloned() else {
                    return Task::none();
                };
                match self.build_saved_host_ssh_plan(&host_id, TermSize::default()) {
                    Ok((jumps, config, key_id)) => {
                        self.sftp_close_pane_transport(side);
                        self.sftp.next_generation += 1;
                        let gen_id = self.sftp.next_generation;
                        let pane = self.sftp.pane_mut(side);
                        pane.mode = SftpPaneMode::Connecting {
                            host_id: host.id.clone(),
                            host_label: host.label.clone(),
                        };
                        pane.generation = gen_id;
                        pane.entries.clear();
                        pane.selected_path = None;
                        pane.selected_paths.clear();
                        pane.actions_menu_open = false;
                        pane.bookmarks_menu_open = false;
                        pane.host_picker_open = false;
                        pane.connect_step = 1;
                        pane.connection_logs = vec![
                            format!(
                                "Connecting to {}:{} as {}...",
                                host.address,
                                host.port.unwrap_or(22),
                                host.username.as_deref().unwrap_or("default")
                            ),
                            "Performing host key & SSH authentication handshake...".to_string(),
                        ];
                        pane.loading = true;
                        pane.error = None;
                        self.bridge.spawn_sftp_pane(
                            Arc::clone(&self.store),
                            side,
                            gen_id,
                            jumps,
                            config,
                            host.id,
                            key_id,
                        );
                    }
                    Err(err) => {
                        self.set_toast(ToastTone::Danger, err.to_string());
                    }
                }
            }
            Message::SftpDisconnect(side) | Message::SftpCancelConnect(side) => {
                self.sftp_close_pane_transport(side);
                self.sftp.next_generation += 1;
                let gen_id = self.sftp.next_generation;
                let mut reset = SftpPaneState::new_disconnected();
                reset.generation = gen_id;
                *self.sftp.pane_mut(side) = reset;
            }
            Message::SftpPathInputChanged(side, val) => {
                self.sftp.pane_mut(side).path_input = val;
            }
            Message::SftpNavigateSubmit(side) => {
                let path = self.sftp.pane(side).path_input.clone();
                self.sftp_navigate_to(side, &path);
            }
            Message::SftpNavigateTo(side, path) => {
                let pane = self.sftp.pane_mut(side);
                pane.actions_menu_open = false;
                pane.bookmarks_menu_open = false;
                self.sftp_navigate_to(side, &path);
            }
            Message::SftpNavigateUp(side) => {
                let pane = self.sftp.pane(side);
                let cur = pane.current_path.clone();
                let is_local = pane.mode == SftpPaneMode::Local;
                let parent = if is_local {
                    Path::new(&cur)
                        .parent()
                        .map(|p| p.to_string_lossy().to_string())
                        .unwrap_or(cur)
                } else {
                    posix_parent(&cur)
                };
                self.sftp_navigate_to(side, &parent);
            }
            Message::SftpNavigateBack(side) => {
                let target = {
                    let pane = self.sftp.pane_mut(side);
                    pane.actions_menu_open = false;
                    pane.bookmarks_menu_open = false;
                    if let Some(prev) = pane.history_back.pop() {
                        if !pane.current_path.is_empty() {
                            pane.history_forward.push(pane.current_path.clone());
                        }
                        Some(prev)
                    } else {
                        None
                    }
                };
                if let Some(path) = target {
                    self.sftp_navigate_raw(side, &path, false);
                }
            }
            Message::SftpNavigateForward(side) => {
                let target = {
                    let pane = self.sftp.pane_mut(side);
                    pane.actions_menu_open = false;
                    pane.bookmarks_menu_open = false;
                    if let Some(next) = pane.history_forward.pop() {
                        if !pane.current_path.is_empty() {
                            pane.history_back.push(pane.current_path.clone());
                        }
                        Some(next)
                    } else {
                        None
                    }
                };
                if let Some(path) = target {
                    self.sftp_navigate_raw(side, &path, false);
                }
            }
            Message::SftpToggleActionsMenu(side) => {
                let opp = opposite_sftp_side(side);
                let opp_pane = self.sftp.pane_mut(opp);
                opp_pane.actions_menu_open = false;
                opp_pane.bookmarks_menu_open = false;
                let pane = self.sftp.pane_mut(side);
                pane.bookmarks_menu_open = false;
                pane.actions_menu_open = !pane.actions_menu_open;
            }
            Message::SftpToggleBookmarksMenu(side) => {
                let opp = opposite_sftp_side(side);
                let opp_pane = self.sftp.pane_mut(opp);
                opp_pane.actions_menu_open = false;
                opp_pane.bookmarks_menu_open = false;
                let pane = self.sftp.pane_mut(side);
                pane.actions_menu_open = false;
                pane.bookmarks_menu_open = !pane.bookmarks_menu_open;
            }
            Message::SftpToggleBookmarkCurrent(side) => {
                let path = self.sftp.pane(side).current_path.clone();
                if let Some(key) = self.sftp.bookmark_key(side) {
                    if !path.is_empty() {
                        let list = self.sftp.bookmarks.entry(key).or_default();
                        if let Some(pos) = list.iter().position(|p| p == &path) {
                            list.remove(pos);
                            self.set_toast(ToastTone::Info, "Bookmark removed");
                        } else {
                            list.push(path);
                            self.set_toast(ToastTone::Success, "Directory bookmarked");
                        }
                    }
                }
            }
            Message::SftpCloseMenus => {
                self.sftp.left.actions_menu_open = false;
                self.sftp.left.bookmarks_menu_open = false;
                self.sftp.right.actions_menu_open = false;
                self.sftp.right.bookmarks_menu_open = false;
            }
            Message::SftpToggleHostPicker(side, open) => {
                let pane = self.sftp.pane_mut(side);
                pane.actions_menu_open = false;
                pane.bookmarks_menu_open = false;
                pane.host_picker_open = open;
                if open {
                    pane.host_picker_search.clear();
                    pane.host_picker_group_id = None;
                }
            }
            Message::SftpHostPickerSearch(side, q) => {
                self.sftp.pane_mut(side).host_picker_search = q;
            }
            Message::SftpHostPickerSelectGroup(side, gid) => {
                self.sftp.pane_mut(side).host_picker_group_id = gid;
            }
            Message::SftpSelectAll(side) => {
                let pane = self.sftp.pane_mut(side);
                pane.actions_menu_open = false;
                let paths: Vec<String> = pane
                    .visible_entries()
                    .into_iter()
                    .map(|e| e.path.clone())
                    .collect();
                pane.selected_path = paths.first().cloned();
                pane.selected_paths = paths.into_iter().collect();
            }
            Message::SftpRefresh(side) => {
                let pane = self.sftp.pane_mut(side);
                pane.actions_menu_open = false;
                pane.bookmarks_menu_open = false;
                self.sftp_refresh(side);
            }
            Message::SftpToggleHidden(side) => {
                let pane = self.sftp.pane_mut(side);
                pane.actions_menu_open = false;
                pane.show_hidden = !pane.show_hidden;
            }
            Message::SftpToggleHiddenAll => {
                let next = !(self.sftp.left.show_hidden || self.sftp.right.show_hidden);
                self.sftp.left.show_hidden = next;
                self.sftp.right.show_hidden = next;
                self.sftp.left.actions_menu_open = false;
                self.sftp.right.actions_menu_open = false;
            }
            Message::SftpToggleCompare => {
                self.sftp.compare_mode = !self.sftp.compare_mode;
            }
            Message::SftpToggleSort(side, col) => {
                let pane = self.sftp.pane_mut(side);
                if pane.sort_column == col {
                    pane.sort_asc = !pane.sort_asc;
                } else {
                    pane.sort_column = col;
                    pane.sort_asc = true;
                }
            }
            Message::SftpFilterChanged(side, val) => {
                self.sftp.pane_mut(side).filter = val;
            }
            Message::SftpSelectEntry(side, path) => {
                let pane = self.sftp.pane_mut(side);
                pane.selected_paths.clear();
                if let Some(p) = &path {
                    pane.selected_paths.insert(p.clone());
                }
                pane.selected_path = path;
            }
            Message::SftpRowClick(side, entry) => {
                let now = Instant::now();
                let is_double = self
                    .sftp
                    .pane(side)
                    .last_click
                    .as_ref()
                    .is_some_and(|(p, t)| {
                        p == &entry.path && now.duration_since(*t) <= Duration::from_millis(450)
                    });
                let pane = self.sftp.pane_mut(side);
                pane.actions_menu_open = false;
                pane.bookmarks_menu_open = false;
                pane.selected_path = Some(entry.path.clone());
                pane.selected_paths.clear();
                pane.selected_paths.insert(entry.path.clone());
                if is_double {
                    pane.last_click = None;
                    if entry.kind == EntryKind::Dir {
                        self.sftp_navigate_to(side, &entry.path);
                    } else if entry.kind == EntryKind::File {
                        return self.sftp_open_edit_file(side, entry);
                    }
                } else {
                    pane.last_click = Some((entry.path, now));
                }
            }
            Message::SftpActivateEntry(side, entry) => {
                let pane = self.sftp.pane_mut(side);
                pane.actions_menu_open = false;
                pane.bookmarks_menu_open = false;
                if entry.kind == EntryKind::Dir {
                    self.sftp_navigate_to(side, &entry.path);
                } else if entry.kind == EntryKind::File {
                    return self.sftp_open_edit_file(side, entry);
                }
            }
            Message::SftpStartTransfer(src_side) => {
                self.sftp_start_transfer(src_side);
            }
            Message::SftpCancelTransfer(transfer_id) => {
                if let Some(item) = self
                    .sftp
                    .transfers
                    .iter()
                    .find(|t| t.progress.id == transfer_id)
                {
                    item.cancel.store(true, Ordering::Relaxed);
                }
            }
            Message::SftpClearFinishedTransfers => {
                self.sftp.transfers.retain(|t| {
                    matches!(
                        t.progress.state,
                        TransferState::Queued | TransferState::Transferring
                    )
                });
            }
            Message::SftpOpenNewFolder(side) => {
                self.sftp.modal = Some(SftpModalState::NewFolder {
                    side,
                    name: String::new(),
                    error: None,
                });
            }
            Message::SftpOpenRename(side, entry) => {
                self.sftp.modal = Some(SftpModalState::Rename {
                    side,
                    old_path: entry.path,
                    new_name: entry.name,
                    error: None,
                });
            }
            Message::SftpOpenChmod(side, entry) => {
                let mode_str = entry
                    .mode
                    .map(|m| format!("{:03o}", m & 0o777))
                    .unwrap_or_else(|| "644".to_string());
                let (owner_label, group_label) = match &self.sftp.pane(side).mode {
                    SftpPaneMode::Local => (
                        std::env::var("USER").unwrap_or_else(|_| "local".to_string()),
                        "local".to_string(),
                    ),
                    SftpPaneMode::Remote { host_id, .. } => {
                        let user = self
                            .hosts
                            .iter()
                            .find(|h| &h.id == host_id)
                            .and_then(|h| h.username.clone())
                            .unwrap_or_else(|| "remote".to_string());
                        (user, "—".to_string())
                    }
                    _ => ("—".to_string(), "—".to_string()),
                };
                self.sftp.pane_mut(side).actions_menu_open = false;
                self.sftp.modal = Some(SftpModalState::Chmod {
                    side,
                    path: entry.path,
                    filename: entry.name,
                    mode_input: mode_str,
                    owner_label,
                    group_label,
                    error: None,
                });
            }
            Message::SftpOpenDelete(side, entry) => {
                self.sftp.modal = Some(SftpModalState::DeleteConfirm { side, entry });
            }
            Message::SftpOpenEditFile(side, entry) => {
                return self.sftp_open_edit_file(side, entry);
            }
            Message::SftpModalInputChanged(val) => match &mut self.sftp.modal {
                Some(SftpModalState::NewFolder { name, error, .. }) => {
                    *name = val;
                    *error = None;
                }
                Some(SftpModalState::Rename {
                    new_name, error, ..
                }) => {
                    *new_name = val;
                    *error = None;
                }
                Some(SftpModalState::Chmod {
                    mode_input, error, ..
                }) => {
                    *mode_input = val;
                    *error = None;
                }
                _ => {}
            },
            Message::SftpToggleChmodBit(bit) => {
                if let Some(SftpModalState::Chmod {
                    mode_input, error, ..
                }) = &mut self.sftp.modal
                {
                    let cur = u32::from_str_radix(mode_input.trim(), 8).unwrap_or(0o644) & 0o777;
                    *mode_input = format!("{:03o}", cur ^ bit);
                    *error = None;
                }
            }
            Message::SftpEditorAction(win_id, action) => {
                if let Some(ed) = self.sftp_editor_mut(win_id) {
                    ed.perform(action);
                }
            }
            Message::SftpEditorCommand(win_id, command) => {
                return self.run_editor_command(win_id, command);
            }
            Message::SftpEditorOpenMenu(win_id, position) => {
                if let Some(ed) = self.sftp_editor_mut(win_id) {
                    ed.menu = Some(position);
                }
            }
            Message::SftpEditorCloseMenu(win_id) => {
                if let Some(ed) = self.sftp_editor_mut(win_id) {
                    ed.menu = None;
                }
            }
            Message::SftpEditorPressTab(win_id) => {
                if let Some(ed) = self.sftp_editor_mut(win_id) {
                    ed.press_tab();
                }
            }
            Message::SftpEditorAutoIndentEnter(win_id) => {
                if let Some(ed) = self.sftp_editor_mut(win_id) {
                    ed.paste(compute_auto_indent_newline(&ed.filename, &ed.content));
                }
            }
            Message::SftpEditorScrollToLine(win_id, target_line) => {
                if let Some(ed) = self.sftp_editor_mut(win_id) {
                    ed.content.scroll_to_line(target_line);
                }
            }
            Message::SftpEditorToggleFind(win_id) => {
                if let Some(ed) = self.sftp_editor_mut(win_id) {
                    ed.show_find = !ed.show_find;
                    if !ed.show_find {
                        ed.find_query.clear();
                        ed.find_match_index = 0;
                    }
                    ed.refresh_find_matches();
                }
            }
            Message::SftpEditorFindQuery(win_id, q) => {
                if let Some(ed) = self.sftp_editor_mut(win_id) {
                    ed.find_query = q;
                    ed.find_match_index = 0;
                    ed.refresh_find_matches();
                }
            }
            Message::SftpEditorFindStep(win_id, delta) => {
                if let Some(ed) = self.sftp_editor_mut(win_id) {
                    if !ed.find_query.is_empty() && ed.cached_find_matches > 0 {
                        let total = ed.cached_find_matches;
                        let idx = (ed.find_match_index as isize + delta).rem_euclid(total as isize);
                        ed.find_match_index = idx as usize;
                    }
                }
            }
            Message::SftpEditorZoom(win_id, delta) => {
                if let Some(ed) = self.sftp_editor_mut(win_id) {
                    ed.font_size = (ed.font_size + delta).clamp(11.0, 20.0);
                }
            }
            Message::SftpEditorCancelClose(win_id) => {
                let main_window_closed = self.main_window_closed;
                if let Some(ed) = self.sftp_editor_mut(win_id) {
                    ed.confirms_close = false;
                    // Without the main window, Gema ends with the last editor.
                    self.quits_after_editors = main_window_closed;
                }
            }
            Message::SftpEditorSaveAndClose(win_id) => {
                if let Some(ed) = self.sftp_editor_mut(win_id) {
                    ed.confirms_close = false;
                    ed.closes_when_saved = true;
                }
                self.save_sftp_editor_window(win_id);
                return self.close_saved_editor(win_id);
            }
            Message::SftpEditorClose(win_id) => return self.close_sftp_editor(win_id),
            Message::SftpSubmitModal => self.sftp_submit_modal(),
            Message::SftpCancelModal => {
                self.sftp.modal = None;
            }
            _ => {}
        }
        Task::none()
    }

    fn sftp_close_pane_transport(&mut self, side: SftpPaneSide) {
        if let Some(tx) = self.sftp.pane_mut(side).cmd_tx.take() {
            let _ = tx.send(SftpCommand::Close);
        }
    }

    fn sftp_load_local_dir(&mut self, side: SftpPaneSide, raw_path: &str, push_history: bool) {
        let resolved = resolve_local_path(raw_path, &self.sftp.home_dir);
        match list_local_dir(&resolved, &self.sftp.home_dir) {
            Ok((canon, entries)) => {
                let pane = self.sftp.pane_mut(side);
                if push_history
                    && pane.loaded_once
                    && !pane.current_path.is_empty()
                    && pane.current_path != canon
                {
                    let prev = pane.current_path.clone();
                    pane.history_back.push(prev);
                    pane.history_forward.clear();
                }
                pane.current_path = canon.clone();
                pane.path_input = canon;
                pane.entries = entries;
                pane.selected_path = None;
                pane.selected_paths.clear();
                pane.loading = false;
                pane.loaded_once = true;
                pane.error = None;
            }
            Err(err) => {
                let msg = err.to_string();
                let pane = self.sftp.pane_mut(side);
                pane.loading = false;
                pane.error = Some(msg.clone());
                self.set_toast(ToastTone::Danger, msg);
            }
        }
    }

    fn sftp_navigate_to(&mut self, side: SftpPaneSide, path: &str) {
        self.sftp_navigate_raw(side, path, true);
    }

    fn sftp_navigate_raw(&mut self, side: SftpPaneSide, path: &str, push_history: bool) {
        let mode = self.sftp.pane(side).mode.clone();
        match mode {
            SftpPaneMode::Local => self.sftp_load_local_dir(side, path, push_history),
            SftpPaneMode::Remote { .. } => {
                let tx_opt = {
                    let pane = self.sftp.pane_mut(side);
                    if push_history
                        && pane.loaded_once
                        && !pane.current_path.is_empty()
                        && pane.current_path != path
                    {
                        let prev = pane.current_path.clone();
                        pane.history_back.push(prev);
                        pane.history_forward.clear();
                    }
                    pane.loading = true;
                    pane.cmd_tx.clone()
                };
                if let Some(tx) = tx_opt {
                    let _ = tx.send(SftpCommand::List(path.to_string()));
                }
            }
            _ => {}
        }
    }

    fn sftp_refresh(&mut self, side: SftpPaneSide) {
        let cur = self.sftp.pane(side).current_path.clone();
        self.sftp_navigate_raw(side, &cur, false);
    }

    fn open_sftp_editor_window(
        &mut self,
        side: SftpPaneSide,
        path: String,
        filename: String,
        text: String,
        is_local: bool,
    ) -> Task<Message> {
        if let Some(existing) = self
            .sftp_editors
            .iter()
            .find(|e| e.side == side && e.path == path && e.is_local == is_local)
        {
            return window::gain_focus(existing.window_id);
        }
        let (window_id, open_task) = window::open(window::Settings {
            size: EDITOR_WINDOW_SIZE,
            min_size: Some(Size::new(560.0, 380.0)),
            decorations: true,
            resizable: true,
            // The window may first have to ask about unsaved changes.
            exit_on_close_request: false,
            icon: crate::icons::app_window_icon(),
            platform_specific: gema_window_platform_specific(),
            ..window::Settings::default()
        });
        let doc = SftpEditorDoc::new(window_id, side, path, filename, text, is_local);
        self.sftp_editors.push(doc);
        open_task.discard()
    }

    fn sftp_editor_mut(&mut self, win_id: window::Id) -> Option<&mut SftpEditorDoc> {
        self.sftp_editors.iter_mut().find(|e| e.window_id == win_id)
    }

    fn run_editor_command(&mut self, win_id: window::Id, command: EditorCommand) -> Task<Message> {
        let Some(ed) = self.sftp_editor_mut(win_id) else {
            return Task::none();
        };
        ed.menu = None;
        match command {
            EditorCommand::Copy | EditorCommand::Cut => {
                let Some(text) = ed.content.selected_text() else {
                    return Task::none();
                };
                if command == EditorCommand::Cut {
                    ed.paste(String::new());
                }
                return iced::clipboard::write(text);
            }
            EditorCommand::Paste => {
                return iced::clipboard::read().map(move |text| match text {
                    Some(text) => Message::SftpEditorAction(
                        win_id,
                        text_editor::Action::Edit(text_editor::Edit::Paste(Arc::new(text))),
                    ),
                    None => Message::NoOp,
                });
            }
            EditorCommand::Find => return self.update(Message::SftpEditorToggleFind(win_id)),
            EditorCommand::Format => {
                let formatted = pretty_format_editor_content(&ed.filename, &ed.content.text());
                ed.replace_text(&formatted);
                ed.status_note = Some(format!(
                    "Formatted ({})",
                    crate::views::code_highlight::CodeLanguage::from_filename(&ed.filename)
                        .display_name()
                ));
            }
            EditorCommand::Revert => {
                let original = ed.original_text.clone();
                ed.replace_text(&original);
                ed.status_note = Some("Reverted".to_string());
            }
            EditorCommand::Save => self.save_sftp_editor_window(win_id),
            command => ed.run(command),
        }
        Task::none()
    }

    pub(crate) fn has_unsaved_editors(&self) -> bool {
        self.sftp_editors.iter().any(|e| e.dirty)
    }

    /// Asks in every editor with unsaved changes and closes the others.
    fn ask_editors_before_quitting(&mut self) -> Task<Message> {
        self.quits_after_editors = true;
        let mut tasks = Vec::new();
        self.sftp_editors.retain_mut(|ed| {
            if ed.dirty {
                ed.menu = None;
                ed.confirms_close = true;
                tasks.push(window::gain_focus(ed.window_id));
            } else {
                tasks.push(window::close(ed.window_id));
            }
            ed.dirty
        });
        Task::batch(tasks)
    }

    fn close_sftp_editor(&mut self, win_id: window::Id) -> Task<Message> {
        self.sftp_editors.retain(|e| e.window_id != win_id);
        let close = window::close(win_id);
        if self.quits_after_editors && self.sftp_editors.is_empty() {
            return close.chain(self.quit());
        }
        close
    }

    /// Closes an editor that was only waiting for its file to be saved.
    fn close_saved_editor(&mut self, win_id: window::Id) -> Task<Message> {
        match self.sftp_editor_mut(win_id) {
            Some(ed) if ed.error.is_some() => ed.closes_when_saved = false,
            Some(ed) if ed.closes_when_saved && ed.saving.is_empty() => {
                if !ed.dirty {
                    return self.close_sftp_editor(win_id);
                }
                // Something was typed while the file was on its way.
                ed.closes_when_saved = false;
                ed.confirms_close = true;
            }
            _ => {}
        }
        Task::none()
    }

    fn save_sftp_editor_window(&mut self, win_id: window::Id) {
        let policy = self.sftp.policy_ctx();
        let Some(ed) = self.sftp_editors.iter_mut().find(|e| e.window_id == win_id) else {
            return;
        };
        let text = ed.content.text();
        if ed.is_local {
            match local_write_text(Path::new(&ed.path), &text, &policy) {
                Ok(()) => {
                    ed.mark_saved(text, "Saved");
                    let (side, filename) = (ed.side, ed.filename.clone());
                    self.sftp_refresh(side);
                    self.set_toast(ToastTone::Success, format!("Saved '{filename}'"));
                }
                Err(err) => ed.error = Some(err.to_string()),
            }
            return;
        }
        let pane = self.sftp.pane(ed.side);
        let connection = match pane.mode {
            SftpPaneMode::Remote { .. } => pane.cmd_tx.as_ref(),
            _ => None,
        };
        let Some(connection) = connection else {
            ed.error = Some("Remote SFTP session is disconnected".to_string());
            return;
        };
        let command = SftpCommand::WriteText {
            path: ed.path.clone(),
            content: text.clone(),
        };
        if connection.send(command).is_ok() {
            // Answers of an earlier connection will not come any more.
            ed.saving.retain(|(sent, _)| *sent == pane.generation);
            ed.saving.push((pane.generation, text));
            ed.error = None;
        } else {
            ed.error = Some("Failed to send save request to SFTP session".to_string());
        }
    }

    fn sftp_file_saved(
        &mut self,
        side: SftpPaneSide,
        generation: u64,
        path: &str,
        result: Result<(), String>,
    ) -> Task<Message> {
        if self.sftp.pane(side).generation == generation {
            self.sftp.pane_mut(side).loading = false;
            if result.is_ok() {
                self.sftp_refresh(side);
            }
        }
        let Some(ed) = self.sftp_editors.iter_mut().find(|e| {
            e.side == side && e.path == path && e.saving.iter().any(|(sent, _)| *sent == generation)
        }) else {
            if let Err(err) = result {
                self.set_toast(ToastTone::Danger, err);
            }
            return Task::none();
        };
        ed.saving.retain(|(sent, _)| *sent == generation);
        let (_, text) = ed.saving.remove(0);
        let (win_id, filename) = (ed.window_id, ed.filename.clone());
        match result {
            Ok(()) => {
                ed.mark_saved(text, "Saved to remote");
                self.set_toast(ToastTone::Success, format!("Saved '{filename}'"));
            }
            Err(err) => {
                ed.error = Some(format!("Not saved: {err}"));
                self.set_toast(ToastTone::Danger, err);
            }
        }
        self.close_saved_editor(win_id)
    }

    fn sftp_open_edit_file(&mut self, side: SftpPaneSide, entry: FileEntry) -> Task<Message> {
        let mode = self.sftp.pane(side).mode.clone();
        match mode {
            SftpPaneMode::Local => {
                let ctx = self.sftp.policy_ctx();
                match local_read_text(Path::new(&entry.path), &ctx) {
                    Ok(text) => {
                        return self
                            .open_sftp_editor_window(side, entry.path, entry.name, text, true);
                    }
                    Err(err) => self.set_toast(ToastTone::Danger, err.to_string()),
                }
            }
            SftpPaneMode::Remote { .. } => {
                if let Some(existing) = self
                    .sftp_editors
                    .iter()
                    .find(|e| e.side == side && e.path == entry.path && !e.is_local)
                {
                    return window::gain_focus(existing.window_id);
                }
                let tx_opt = {
                    let pane = self.sftp.pane_mut(side);
                    pane.loading = true;
                    pane.cmd_tx.clone()
                };
                if let Some(tx) = tx_opt {
                    let _ = tx.send(SftpCommand::ReadText {
                        path: entry.path,
                        filename: entry.name,
                    });
                }
            }
            _ => {}
        }
        Task::none()
    }

    fn sftp_start_transfer(&mut self, src_side: SftpPaneSide) {
        let dst_side = opposite_sftp_side(src_side);
        let Some(entry) = self.sftp.pane(src_side).selected_entry().cloned() else {
            self.set_toast(ToastTone::Warning, "Select a file to transfer");
            return;
        };
        if entry.kind != EntryKind::File {
            self.set_toast(ToastTone::Warning, "Select a regular file to transfer");
            return;
        }

        let src_mode = self.sftp.pane(src_side).mode.clone();
        let dst_mode = self.sftp.pane(dst_side).mode.clone();
        let dst_dir = self.sftp.pane(dst_side).current_path.clone();

        let (direction, remote_side, local_path, remote_path) = match (src_mode, dst_mode) {
            (SftpPaneMode::Local, SftpPaneMode::Remote { .. }) => (
                TransferDirection::Upload,
                dst_side,
                PathBuf::from(&entry.path),
                join_posix_path(&dst_dir, &entry.name),
            ),
            (SftpPaneMode::Remote { .. }, SftpPaneMode::Local) => {
                let target = match download_target(Path::new(&dst_dir), &entry.name) {
                    Ok(target) => target,
                    Err(err) => {
                        self.set_toast(ToastTone::Danger, err.to_string());
                        return;
                    }
                };
                (
                    TransferDirection::Download,
                    src_side,
                    target,
                    entry.path.clone(),
                )
            }
            _ => {
                self.set_toast(
                    ToastTone::Warning,
                    "Connect one pane locally and the opposite pane to a remote SSH host",
                );
                return;
            }
        };

        let Some(cmd_tx) = self.sftp.pane(remote_side).cmd_tx.clone() else {
            self.set_toast(ToastTone::Warning, "Remote SFTP channel is not ready");
            return;
        };

        let transfer_id = uuid::Uuid::new_v4().to_string();
        let cancel = Arc::new(AtomicBool::new(false));
        let item = SftpTransferItem {
            progress: TransferProgress {
                id: transfer_id.clone(),
                filename: entry.name,
                direction,
                bytes_transferred: 0,
                total_bytes: entry.size,
                speed_bytes_per_sec: 0,
                state: TransferState::Queued,
                error: None,
            },
            cancel: Arc::clone(&cancel),
            dst_side,
        };
        self.sftp.transfers.insert(0, item);

        let _ = cmd_tx.send(SftpCommand::Transfer {
            transfer_id,
            direction,
            local_path,
            remote_path,
            cancel,
            policy_ctx: self.sftp.policy_ctx(),
        });
    }

    fn sftp_submit_modal(&mut self) {
        let Some(modal) = self.sftp.modal.take() else {
            return;
        };
        match modal {
            SftpModalState::NewFolder { side, name, .. } => {
                let clean = match validate_single_name(&name) {
                    Ok(c) => c.to_string(),
                    Err(err) => {
                        self.sftp.modal = Some(SftpModalState::NewFolder {
                            side,
                            name,
                            error: Some(err.to_string()),
                        });
                        return;
                    }
                };
                let cwd = self.sftp.pane(side).current_path.clone();
                match self.sftp.pane(side).mode {
                    SftpPaneMode::Local => {
                        let ctx = self.sftp.policy_ctx();
                        match local_mkdir(Path::new(&cwd), &clean, &ctx) {
                            Ok(()) => {
                                self.sftp_refresh(side);
                                self.set_toast(ToastTone::Success, format!("Created '{clean}'"));
                            }
                            Err(err) => {
                                self.sftp.modal = Some(SftpModalState::NewFolder {
                                    side,
                                    name,
                                    error: Some(err.to_string()),
                                });
                            }
                        }
                    }
                    SftpPaneMode::Remote { .. } => {
                        if let Some(tx) = &self.sftp.pane(side).cmd_tx {
                            let target = join_posix_path(&cwd, &clean);
                            let _ = tx.send(SftpCommand::Mkdir(target));
                        }
                    }
                    _ => {}
                }
            }
            SftpModalState::Rename {
                side,
                old_path,
                new_name,
                ..
            } => {
                let clean = match validate_single_name(&new_name) {
                    Ok(c) => c.to_string(),
                    Err(err) => {
                        self.sftp.modal = Some(SftpModalState::Rename {
                            side,
                            old_path,
                            new_name,
                            error: Some(err.to_string()),
                        });
                        return;
                    }
                };
                match self.sftp.pane(side).mode {
                    SftpPaneMode::Local => {
                        let ctx = self.sftp.policy_ctx();
                        match local_rename(Path::new(&old_path), &clean, &ctx) {
                            Ok(()) => {
                                self.sftp_refresh(side);
                                self.set_toast(ToastTone::Success, format!("Renamed to '{clean}'"));
                            }
                            Err(err) => {
                                self.sftp.modal = Some(SftpModalState::Rename {
                                    side,
                                    old_path,
                                    new_name,
                                    error: Some(err.to_string()),
                                });
                            }
                        }
                    }
                    SftpPaneMode::Remote { .. } => {
                        let parent = posix_parent(&old_path);
                        let new_path = join_posix_path(&parent, &clean);
                        if let Some(tx) = &self.sftp.pane(side).cmd_tx {
                            let _ = tx.send(SftpCommand::Rename {
                                old: old_path,
                                new: new_path,
                            });
                        }
                    }
                    _ => {}
                }
            }
            SftpModalState::Chmod {
                side,
                path,
                filename,
                mode_input,
                owner_label,
                group_label,
                ..
            } => {
                let parsed = u32::from_str_radix(mode_input.trim(), 8);
                let Some(mode) = parsed.ok().filter(|&m| m <= 0o7777) else {
                    self.sftp.modal = Some(SftpModalState::Chmod {
                        side,
                        path,
                        filename,
                        mode_input,
                        owner_label,
                        group_label,
                        error: Some("Enter a valid octal mode (e.g. 644 or 755)".to_string()),
                    });
                    return;
                };
                match self.sftp.pane(side).mode {
                    SftpPaneMode::Local => {
                        let ctx = self.sftp.policy_ctx();
                        match local_chmod(Path::new(&path), mode, &ctx) {
                            Ok(()) => {
                                self.sftp_refresh(side);
                                self.set_toast(
                                    ToastTone::Success,
                                    format!("Updated permissions for '{filename}'"),
                                );
                            }
                            Err(err) => {
                                self.sftp.modal = Some(SftpModalState::Chmod {
                                    side,
                                    path,
                                    filename,
                                    mode_input,
                                    owner_label,
                                    group_label,
                                    error: Some(err.to_string()),
                                });
                            }
                        }
                    }
                    SftpPaneMode::Remote { .. } => {
                        if let Some(tx) = &self.sftp.pane(side).cmd_tx {
                            let _ = tx.send(SftpCommand::Chmod { path, mode });
                        }
                    }
                    _ => {}
                }
            }
            SftpModalState::DeleteConfirm { side, entry } => match self.sftp.pane(side).mode {
                SftpPaneMode::Local => {
                    let ctx = self.sftp.policy_ctx();
                    match local_delete(Path::new(&entry.path), &ctx) {
                        Ok(()) => {
                            self.sftp_refresh(side);
                            self.set_toast(ToastTone::Success, format!("Deleted '{}'", entry.name));
                        }
                        Err(err) => self.set_toast(ToastTone::Danger, err.to_string()),
                    }
                }
                SftpPaneMode::Remote { .. } => {
                    if let Some(tx) = &self.sftp.pane(side).cmd_tx {
                        let _ = tx.send(SftpCommand::Delete {
                            path: entry.path,
                            is_dir: entry.kind == EntryKind::Dir,
                        });
                    }
                }
                _ => {}
            },
        }
    }
}

pub fn opposite_sftp_side(side: SftpPaneSide) -> SftpPaneSide {
    match side {
        SftpPaneSide::Left => SftpPaneSide::Right,
        SftpPaneSide::Right => SftpPaneSide::Left,
    }
}

fn posix_parent(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/".to_string();
    }
    match trimmed.rsplit_once('/') {
        Some(("", _)) | None => "/".to_string(),
        Some((parent, _)) => parent.to_string(),
    }
}

fn compute_auto_indent_newline(filename: &str, content: &EditorContent) -> String {
    use crate::views::code_highlight::CodeLanguage;
    let lang = CodeLanguage::from_filename(filename);
    let pos = content.cursor().position;
    let Some(line) = content.line(pos.line) else {
        return "\n".to_string();
    };
    let line_str = line.text.as_ref();
    let mut col = pos.column.min(line_str.len());
    while col > 0 && !line_str.is_char_boundary(col) {
        col -= 1;
    }
    let before_cursor = &line_str[..col];
    let base_indent: String = before_cursor
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect();
    let trimmed = before_cursor.trim_end();
    let opens_block = trimmed.ends_with('{')
        || trimmed.ends_with('[')
        || trimmed.ends_with('(')
        || (matches!(lang, CodeLanguage::Python | CodeLanguage::Yaml) && trimmed.ends_with(':'));
    if opens_block {
        format!("\n{base_indent}{}", lang.indent_unit(filename))
    } else {
        format!("\n{base_indent}")
    }
}

fn pretty_format_editor_content(filename: &str, raw: &str) -> String {
    use crate::views::code_highlight::CodeLanguage;

    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let lang = CodeLanguage::from_filename(filename);

    match lang {
        CodeLanguage::Json => {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&normalized) {
                if let Ok(mut pretty) = serde_json::to_string_pretty(&val) {
                    pretty.push('\n');
                    return pretty;
                }
            }
            format_json_fallback(&normalized)
        }
        CodeLanguage::Markup => format_markup_code(&normalized),
        CodeLanguage::Rust | CodeLanguage::Go | CodeLanguage::CStyle => {
            format_brace_code(&normalized, 4, false)
        }
        CodeLanguage::JavaScript | CodeLanguage::TypeScript | CodeLanguage::Css => {
            format_brace_code(&normalized, 2, false)
        }
        CodeLanguage::IniConfig if filename.to_ascii_lowercase().ends_with(".conf") => {
            format_brace_code(&normalized, 2, true)
        }
        CodeLanguage::Sql => format_sql_code(&normalized),
        _ => format_clean_whitespace(&normalized, raw.ends_with('\n')),
    }
}

fn format_json_fallback(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 32);
    let mut indent = 0usize;
    let mut in_str = false;
    let mut esc = false;
    let mut prev_non_ws = '\0';
    for ch in raw.chars() {
        if esc {
            out.push(ch);
            esc = false;
            continue;
        }
        if in_str {
            out.push(ch);
            if ch == '\\' {
                esc = true;
            } else if ch == '"' {
                in_str = false;
                prev_non_ws = '"';
            }
            continue;
        }
        match ch {
            '"' => {
                in_str = true;
                out.push(ch);
            }
            '{' | '[' => {
                out.push(ch);
                indent += 2;
                out.push('\n');
                for _ in 0..indent {
                    out.push(' ');
                }
                prev_non_ws = ch;
            }
            '}' | ']' => {
                indent = indent.saturating_sub(2);
                if (prev_non_ws == '{' && ch == '}') || (prev_non_ws == '[' && ch == ']') {
                    while out.ends_with(' ') || out.ends_with('\n') {
                        out.pop();
                    }
                    out.push(ch);
                } else {
                    while out.ends_with(' ') {
                        out.pop();
                    }
                    if !out.ends_with('\n') {
                        out.push('\n');
                    }
                    for _ in 0..indent {
                        out.push(' ');
                    }
                    out.push(ch);
                }
                prev_non_ws = ch;
            }
            ',' => {
                out.push(',');
                out.push('\n');
                for _ in 0..indent {
                    out.push(' ');
                }
                prev_non_ws = ',';
            }
            ':' => {
                out.push_str(": ");
                prev_non_ws = ':';
            }
            c if c.is_whitespace() => {}
            c => {
                out.push(c);
                prev_non_ws = c;
            }
        }
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

fn format_clean_whitespace(raw: &str, had_trailing_newline: bool) -> String {
    let mut lines = Vec::new();
    let mut blank_run = 0usize;
    for line in raw.lines() {
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            blank_run += 1;
            if blank_run <= 1 && !lines.is_empty() {
                lines.push("");
            }
        } else {
            blank_run = 0;
            lines.push(trimmed);
        }
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    let mut res = lines.join("\n");
    if !res.is_empty() && (had_trailing_newline || res.contains('\n')) {
        res.push('\n');
    }
    res
}

fn format_brace_code(raw: &str, indent_spaces: usize, hash_comments: bool) -> String {
    let mut out = Vec::new();
    let mut indent = 0usize;
    let mut in_block_comment = false;
    let mut blank_run = 0usize;

    for raw_line in raw.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            blank_run += 1;
            if blank_run <= 1 && !out.is_empty() {
                out.push(String::new());
            }
            continue;
        }
        blank_run = 0;

        let leading_closes = if in_block_comment {
            0
        } else {
            trimmed
                .chars()
                .take_while(|c| matches!(c, '}' | ']' | ')'))
                .count()
        };
        let line_indent = indent.saturating_sub(leading_closes);
        let pad = " ".repeat(line_indent * indent_spaces);
        out.push(format!("{pad}{trimmed}"));

        let (opens, closes, next_block) =
            count_code_delimiters(trimmed, in_block_comment, hash_comments);
        in_block_comment = next_block;
        indent = indent.saturating_add(opens).saturating_sub(closes);
    }

    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    let mut res = out.join("\n");
    if !res.is_empty() {
        res.push('\n');
    }
    res
}

fn count_code_delimiters(
    line: &str,
    mut in_block_comment: bool,
    hash_comments: bool,
) -> (usize, usize, bool) {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut opens = 0usize;
    let mut closes = 0usize;
    let mut in_quote: Option<u8> = None;
    let mut esc = false;

    while i < bytes.len() {
        if in_block_comment {
            if bytes[i..].starts_with(b"*/") {
                in_block_comment = false;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if let Some(q) = in_quote {
            if esc {
                esc = false;
            } else if bytes[i] == b'\\' {
                esc = true;
            } else if bytes[i] == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        if bytes[i..].starts_with(b"//") || (hash_comments && bytes[i] == b'#') {
            break;
        }
        if bytes[i..].starts_with(b"/*") {
            in_block_comment = true;
            i += 2;
            continue;
        }
        match bytes[i] {
            b'"' | b'\'' | b'`' => in_quote = Some(bytes[i]),
            b'{' | b'[' | b'(' => opens += 1,
            b'}' | b']' | b')' => closes += 1,
            _ => {}
        }
        i += 1;
    }

    (opens, closes, in_block_comment)
}

fn format_markup_code(raw: &str) -> String {
    let mut expanded = String::with_capacity(raw.len() + 16);
    let chars: Vec<char> = raw.chars().collect();
    let mut in_quote: Option<char> = None;
    for idx in 0..chars.len() {
        let ch = chars[idx];
        if let Some(q) = in_quote {
            if ch == q {
                in_quote = None;
            }
            expanded.push(ch);
            continue;
        }
        if ch == '"' || ch == '\'' {
            in_quote = Some(ch);
            expanded.push(ch);
            continue;
        }
        expanded.push(ch);
        if ch == '>' && chars.get(idx + 1) == Some(&'<') {
            expanded.push('\n');
        }
    }

    let mut out = Vec::new();
    let mut indent = 0usize;
    for raw_line in expanded.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with("</") {
            indent = indent.saturating_sub(1);
        }
        out.push(format!("{}{trimmed}", "  ".repeat(indent)));
        if opens_markup_block(trimmed) {
            indent += 1;
        }
    }
    let mut res = out.join("\n");
    if !res.is_empty() {
        res.push('\n');
    }
    res
}

fn opens_markup_block(trimmed: &str) -> bool {
    if !trimmed.starts_with('<')
        || trimmed.starts_with("</")
        || trimmed.starts_with("<!")
        || trimmed.starts_with("<?")
        || trimmed.ends_with("/>")
    {
        return false;
    }
    let tag_name: String = trimmed[1..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == ':')
        .collect::<String>()
        .to_ascii_lowercase();
    if matches!(
        tag_name.as_str(),
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    ) {
        return false;
    }
    let close_pattern = format!("</{tag_name}>");
    !tag_name.is_empty() && !trimmed.to_ascii_lowercase().contains(&close_pattern)
}

fn format_sql_code(raw: &str) -> String {
    const KEYWORDS: &[&str] = &[
        "SELECT", "FROM", "WHERE", "AND", "OR", "NOT", "IN", "IS", "LIKE", "EXISTS", "ORDER", "BY",
        "GROUP", "HAVING", "LIMIT", "OFFSET", "INSERT", "INTO", "VALUES", "UPDATE", "SET",
        "DELETE", "CREATE", "TABLE", "ALTER", "DROP", "INDEX", "JOIN", "LEFT", "RIGHT", "INNER",
        "OUTER", "ON", "AS", "DISTINCT", "UNION", "ALL", "CASE", "WHEN", "THEN", "ELSE", "END",
        "NULL", "TRUE", "FALSE", "PRIMARY", "KEY",
    ];
    let mut lines_out = Vec::new();
    let mut blank_run = 0usize;

    for raw_line in raw.lines() {
        let trimmed = raw_line.trim_end();
        if trimmed.is_empty() {
            blank_run += 1;
            if blank_run <= 1 && !lines_out.is_empty() {
                lines_out.push(String::new());
            }
            continue;
        }
        blank_run = 0;
        let mut line_out = String::with_capacity(trimmed.len());
        let mut i = 0usize;
        let mut in_quote: Option<char> = None;
        let mut esc = false;
        while i < trimmed.len() {
            let rest = &trimmed[i..];
            if in_quote.is_none() && rest.starts_with("--") {
                line_out.push_str(rest);
                break;
            }
            let Some(ch) = rest.chars().next() else {
                break;
            };
            let next = i + ch.len_utf8();
            if let Some(q) = in_quote {
                line_out.push(ch);
                if esc {
                    esc = false;
                } else if ch == '\\' {
                    esc = true;
                } else if ch == q {
                    in_quote = None;
                }
                i = next;
                continue;
            }
            if ch == '\'' || ch == '"' {
                in_quote = Some(ch);
                line_out.push(ch);
                i = next;
                continue;
            }
            if ch.is_ascii_alphabetic() || ch == '_' {
                let mut end = next;
                while end < trimmed.len() {
                    if let Some(c2) = trimmed[end..].chars().next() {
                        if c2.is_ascii_alphanumeric() || c2 == '_' {
                            end += c2.len_utf8();
                            continue;
                        }
                    }
                    break;
                }
                let word = &trimmed[i..end];
                let upper = word.to_ascii_uppercase();
                if KEYWORDS.contains(&upper.as_str()) {
                    line_out.push_str(&upper);
                } else {
                    line_out.push_str(word);
                }
                i = end;
                continue;
            }
            line_out.push(ch);
            i = next;
        }
        lines_out.push(line_out);
    }

    while lines_out.last().is_some_and(|l| l.is_empty()) {
        lines_out.pop();
    }
    let mut res = lines_out.join("\n");
    if !res.is_empty() {
        res.push('\n');
    }
    res
}

fn join_posix_path(dir: &str, name: &str) -> String {
    let clean_dir = dir.trim_end_matches('/');
    if clean_dir.is_empty() {
        format!("/{name}")
    } else {
        format!("{clean_dir}/{name}")
    }
}

fn with_group_draft(drawer: &mut Option<DrawerState>, f: impl FnOnce(&mut GroupDraft)) {
    if let Some(DrawerState::Group(d)) = drawer {
        f(d);
    }
}

fn with_identity_draft(drawer: &mut Option<DrawerState>, f: impl FnOnce(&mut IdentityDraft)) {
    if let Some(DrawerState::Identity(d)) = drawer {
        f(d);
    }
}

fn with_key_draft(drawer: &mut Option<DrawerState>, f: impl FnOnce(&mut KeyDraft)) {
    if let Some(DrawerState::Key(d)) = drawer {
        f(d);
    }
}

fn non_empty(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// True for `localhost` and loopback IP literals (traffic never leaves the machine).
fn is_loopback_host(host: &str) -> bool {
    let host = host.trim().trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

fn parse_optional_port(raw: &str) -> Result<Option<u16>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let port: u16 = trimmed.parse().map_err(|_| {
        GemaError::Validation("Port must be between 1 and 65535".to_string()).to_string()
    })?;
    if port == 0 {
        return Err("Port must be between 1 and 65535".to_string());
    }
    Ok(Some(port))
}

impl GemaApp {
    /// Puts a private key file into the open key form.
    fn load_key_file(&mut self, raw_path: String) {
        let expanded = expand_tilde_path(&raw_path);
        match assert_local_read_allowed(&expanded, &self.sftp.policy_ctx())
            .and_then(|safe| fs::read_to_string(safe).map_err(|e| GemaError::Io(e.to_string())))
        {
            Ok(content) => {
                let file_name = expanded
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("Imported key")
                    .to_string();
                self.key_pem_editor = text_editor::Content::with_text(&content);
                with_key_draft(&mut self.drawer, |d| {
                    d.pem_input = content;
                    if d.label.trim().is_empty() {
                        d.label = file_name;
                    }
                    d.error = None;
                });
            }
            Err(err) => {
                with_key_draft(&mut self.drawer, |d| d.error = Some(err.to_string()));
            }
        }
    }

    fn apply_native_picker_outcome(
        &mut self,
        outcome: NativePickerOutcome,
        on_selected: impl FnOnce(&mut Self, String),
    ) {
        match outcome {
            NativePickerOutcome::Selected(path) => on_selected(self, path),
            NativePickerOutcome::Cancelled => {}
            NativePickerOutcome::Unavailable => self.set_toast(
                ToastTone::Info,
                "Native file picker unavailable — enter path manually",
            ),
        }
    }
}

#[derive(Clone, Copy)]
enum NativePickerMode {
    OpenFile { filter: Option<&'static str> },
    SaveFile { filter: Option<&'static str> },
    Directory,
}

fn spawn_native_picker(
    title: &'static str,
    initial_path: Option<String>,
    mode: NativePickerMode,
    map_msg: fn(NativePickerOutcome) -> Message,
) -> Task<Message> {
    Task::perform(
        on_own_thread(move || run_native_picker(title, initial_path.as_deref(), mode)),
        move |res| map_msg(res.unwrap_or(NativePickerOutcome::Unavailable)),
    )
}

/// For work that waits for the user. Tokio's blocking threads would keep Gema
/// alive after quitting for as long as a dialog is open.
async fn on_own_thread<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (done, result) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let _ = done.send(work());
    });
    result.await.ok()
}

fn resolve_picker_initial_path(raw: Option<&str>, mode: NativePickerMode) -> Option<String> {
    let trimmed = raw.map(str::trim).filter(|s| !s.is_empty())?;
    let expanded = expand_tilde_path(trimmed);
    let with_trailing_sep = |p: &Path| {
        let mut s = p.to_string_lossy().into_owned();
        if !s.ends_with(std::path::MAIN_SEPARATOR) {
            s.push(std::path::MAIN_SEPARATOR);
        }
        s
    };

    match mode {
        NativePickerMode::Directory => {
            if expanded.is_dir() {
                Some(with_trailing_sep(&expanded))
            } else {
                Some(with_trailing_sep(&user_home_dir()))
            }
        }
        NativePickerMode::OpenFile { .. } => {
            if expanded.is_file() {
                Some(expanded.to_string_lossy().into_owned())
            } else if expanded.is_dir() {
                Some(with_trailing_sep(&expanded))
            } else if expanded.parent().is_some_and(Path::is_dir) {
                Some(with_trailing_sep(
                    expanded.parent().expect("checked parent"),
                ))
            } else {
                Some(with_trailing_sep(&user_home_dir()))
            }
        }
        NativePickerMode::SaveFile { .. } => {
            if expanded.parent().is_some_and(Path::is_dir) || expanded.is_dir() {
                Some(expanded.to_string_lossy().into_owned())
            } else if let Some(name) = expanded.file_name() {
                Some(user_home_dir().join(name).to_string_lossy().into_owned())
            } else {
                Some(with_trailing_sep(&user_home_dir()))
            }
        }
    }
}

/// Name and extensions of a filter such as `Backup | *.gema.json *.json`.
#[cfg(any(windows, target_os = "macos", test))]
fn filter_extensions(filter: &str) -> (&str, Vec<&str>) {
    let (name, patterns) = filter.split_once('|').unwrap_or((filter, ""));
    let extensions = patterns
        .split_whitespace()
        .filter_map(|pattern| pattern.strip_prefix("*."))
        .collect();
    (name.trim(), extensions)
}

#[cfg(any(windows, target_os = "macos"))]
fn run_native_picker(
    title: &str,
    initial_path: Option<&str>,
    mode: NativePickerMode,
) -> NativePickerOutcome {
    let start =
        resolve_picker_initial_path(initial_path, mode).map_or_else(user_home_dir, PathBuf::from);
    let mut dialog = rfd::FileDialog::new().set_title(title);
    if start.is_dir() {
        dialog = dialog.set_directory(&start);
    } else {
        if let Some(folder) = start.parent() {
            dialog = dialog.set_directory(folder);
        }
        if let Some(name) = start.file_name() {
            dialog = dialog.set_file_name(name.to_string_lossy());
        }
    }
    if let NativePickerMode::OpenFile { filter: Some(f) }
    | NativePickerMode::SaveFile { filter: Some(f) } = mode
    {
        let (name, extensions) = filter_extensions(f);
        // The macOS dialog cannot offer "All files", only grey out the others.
        if cfg!(windows) {
            dialog = dialog
                .add_filter(name, &extensions)
                .add_filter("All files", &["*"]);
        }
    }
    let chosen = match mode {
        NativePickerMode::OpenFile { .. } => dialog.pick_file(),
        NativePickerMode::SaveFile { .. } => dialog.save_file(),
        NativePickerMode::Directory => dialog.pick_folder(),
    };
    chosen.map_or(NativePickerOutcome::Cancelled, |path| {
        NativePickerOutcome::Selected(path.to_string_lossy().into_owned())
    })
}

#[cfg(not(any(windows, target_os = "macos")))]
fn run_native_picker(
    title: &str,
    initial_path: Option<&str>,
    mode: NativePickerMode,
) -> NativePickerOutcome {
    let resolved_init = resolve_picker_initial_path(initial_path, mode);

    let mut zenity_args = vec!["--file-selection".to_string(), format!("--title={title}")];
    match mode {
        NativePickerMode::SaveFile { filter } => {
            zenity_args.push("--save".to_string());
            if let Some(f) = filter {
                zenity_args.push(format!("--file-filter={f}"));
                zenity_args.push("--file-filter=All files | *".to_string());
            }
        }
        NativePickerMode::OpenFile { filter } => {
            if let Some(f) = filter {
                zenity_args.push(format!("--file-filter={f}"));
                zenity_args.push("--file-filter=All files | *".to_string());
            }
        }
        NativePickerMode::Directory => {
            zenity_args.push("--directory".to_string());
        }
    }
    if let Some(ref init) = resolved_init {
        zenity_args.push(format!("--filename={init}"));
    }

    if let Ok(out) = std::process::Command::new("zenity")
        .args(&zenity_args)
        .output()
    {
        if out.status.success() {
            let chosen = String::from_utf8_lossy(&out.stdout).trim().to_string();
            return if chosen.is_empty() {
                NativePickerOutcome::Cancelled
            } else {
                NativePickerOutcome::Selected(chosen)
            };
        }
        return NativePickerOutcome::Cancelled;
    }

    let kdialog_start =
        resolved_init.unwrap_or_else(|| user_home_dir().to_string_lossy().into_owned());
    let mut kdialog_args = match mode {
        NativePickerMode::OpenFile { .. } => {
            vec!["--getopenfilename".to_string(), kdialog_start]
        }
        NativePickerMode::SaveFile { .. } => {
            vec!["--getsavefilename".to_string(), kdialog_start]
        }
        NativePickerMode::Directory => {
            vec!["--getexistingdirectory".to_string(), kdialog_start]
        }
    };
    kdialog_args.push("--title".to_string());
    kdialog_args.push(title.to_string());

    match std::process::Command::new("kdialog")
        .args(&kdialog_args)
        .output()
    {
        Ok(out) => {
            if out.status.success() {
                let chosen = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if chosen.is_empty() {
                    NativePickerOutcome::Cancelled
                } else {
                    NativePickerOutcome::Selected(chosen)
                }
            } else {
                NativePickerOutcome::Cancelled
            }
        }
        Err(_) => NativePickerOutcome::Unavailable,
    }
}

fn expand_tilde_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" {
        return user_home_dir();
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        return user_home_dir().join(rest);
    }
    PathBuf::from(trimmed)
}

fn describe_report(report: &ImportReport) -> String {
    let mut parts = vec![
        format!("{} imported", report.imported),
        format!("{} updated", report.updated),
    ];
    if !report.duplicates.is_empty() {
        parts.push(format!("{} duplicates", report.duplicates.len()));
    }
    if !report.skipped.is_empty() {
        parts.push(format!("{} skipped", report.skipped.len()));
    }
    parts.join(", ")
}

fn preview_from_cloud(list: Vec<CloudHostCandidate>, default_tag: &str) -> Vec<ImportPreviewHost> {
    list.into_iter()
        .enumerate()
        .map(|(i, c)| {
            let mut tags = c.tags;
            if !tags.iter().any(|t| t == default_tag) {
                tags.push(default_tag.to_string());
            }
            ImportPreviewHost {
                id: i,
                label: c.label,
                address: c.address,
                port: c.port,
                username: c.username,
                password: None,
                has_password: false,
                identity_file: None,
                proxy_jump: None,
                os_hint: None,
                tags,
                selected: true,
            }
        })
        .collect()
}

fn parse_csv_hosts_preview(content: &str) -> Vec<ImportPreviewHost> {
    let mut out = Vec::new();
    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let cols: Vec<&str> = trimmed.split(',').map(str::trim).collect();
        if idx == 0
            && cols
                .first()
                .is_some_and(|c| c.eq_ignore_ascii_case("label") || c.eq_ignore_ascii_case("name"))
        {
            continue;
        }
        let address = cols.get(1).copied().unwrap_or_default();
        if address.is_empty() {
            continue;
        }
        let label = cols
            .first()
            .copied()
            .filter(|s| !s.is_empty())
            .unwrap_or(address);
        let port = cols
            .get(2)
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(22);
        let username = cols
            .get(3)
            .copied()
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let tags = cols
            .get(4)
            .map(|t| {
                t.split(';')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_else(|| vec!["csv".to_string()]);
        out.push(ImportPreviewHost {
            id: out.len(),
            label: label.to_string(),
            address: address.to_string(),
            port,
            username,
            password: None,
            has_password: false,
            identity_file: None,
            proxy_jump: None,
            os_hint: None,
            tags,
            selected: true,
        });
    }
    out
}

fn parse_putty_reg_preview(content: &str) -> Vec<ImportPreviewHost> {
    let mut out = Vec::new();
    let mut cur_label = String::new();
    let mut cur_host = String::new();
    let mut cur_port = 22u16;
    let mut cur_user = None;
    let flush = |out: &mut Vec<ImportPreviewHost>,
                 label: &mut String,
                 host: &mut String,
                 port: &mut u16,
                 user: &mut Option<String>| {
        if !host.is_empty() {
            out.push(ImportPreviewHost {
                id: out.len(),
                label: if label.is_empty() {
                    host.clone()
                } else {
                    label.clone()
                },
                address: host.clone(),
                port: *port,
                username: user.clone(),
                password: None,
                has_password: false,
                identity_file: None,
                proxy_jump: None,
                os_hint: None,
                tags: vec!["putty".to_string()],
                selected: true,
            });
        }
        label.clear();
        host.clear();
        *port = 22;
        *user = None;
    };

    for line in content.lines() {
        let t = line.trim();
        if t.starts_with('[') && t.ends_with(']') {
            flush(
                &mut out,
                &mut cur_label,
                &mut cur_host,
                &mut cur_port,
                &mut cur_user,
            );
            let inner = &t[1..t.len() - 1];
            if let Some(name) = inner.rsplit('\\').next() {
                cur_label = name.replace("%20", " ");
            }
        } else if let Some(val) = t.strip_prefix("\"HostName\"=") {
            cur_host = val.trim_matches('"').to_string();
        } else if let Some(val) = t.strip_prefix("\"UserName\"=") {
            let u = val.trim_matches('"');
            if !u.is_empty() {
                cur_user = Some(u.to_string());
            }
        } else if let Some(val) = t.strip_prefix("\"PortNumber\"=dword:") {
            if let Ok(p) = u16::from_str_radix(val.trim(), 16) {
                cur_port = p;
            }
        }
    }
    flush(
        &mut out,
        &mut cur_label,
        &mut cur_host,
        &mut cur_port,
        &mut cur_user,
    );
    out
}

fn parse_generic_ini_preview(content: &str, tag: String) -> Vec<ImportPreviewHost> {
    let mut out = Vec::new();
    for line in content.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') || t.starts_with('[') {
            continue;
        }
        if let Some((lhs, rhs)) = t.split_once('=') {
            let mut parts = rhs.split('%');
            let first = parts.next().unwrap_or_default();
            if first == "#109" || rhs.contains("#109%") {
                let fields: Vec<&str> = rhs.split('%').collect();
                if let Some(addr) = fields.get(1).copied().filter(|s| !s.is_empty()) {
                    let port = fields
                        .get(2)
                        .and_then(|s| s.parse::<u16>().ok())
                        .unwrap_or(22);
                    let user = fields
                        .get(3)
                        .copied()
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    out.push(ImportPreviewHost {
                        id: out.len(),
                        label: lhs.trim().to_string(),
                        address: addr.to_string(),
                        port,
                        username: user,
                        password: None,
                        has_password: false,
                        identity_file: None,
                        proxy_jump: None,
                        os_hint: None,
                        tags: vec![tag.clone()],
                        selected: true,
                    });
                    continue;
                }
            }
            if lhs.eq_ignore_ascii_case("hostname") || lhs.eq_ignore_ascii_case("host") {
                let addr = rhs.trim();
                if !addr.is_empty() {
                    out.push(ImportPreviewHost {
                        id: out.len(),
                        label: addr.to_string(),
                        address: addr.to_string(),
                        port: 22,
                        username: None,
                        password: None,
                        has_password: false,
                        identity_file: None,
                        proxy_jump: None,
                        os_hint: None,
                        tags: vec![tag.clone()],
                        selected: true,
                    });
                }
            }
        }
    }
    out
}

fn cells_to_log_spans(row: &[gema_term::RenderedCell]) -> Vec<RenderedLogSpan> {
    let mut last_non_blank = row.len();
    while last_non_blank > 0 {
        let cell = &row[last_non_blank - 1];
        if cell.ch == ' ' && cell.bg == CellColor::DefaultBg && !cell.wide_char_spacer {
            last_non_blank -= 1;
        } else {
            break;
        }
    }
    let mut spans: Vec<RenderedLogSpan> = Vec::new();
    for cell in &row[..last_non_blank] {
        if cell.wide_char_spacer {
            continue;
        }
        let fg = if cell.inverse {
            if cell.bg == CellColor::DefaultBg {
                CellColor::DefaultFg
            } else {
                cell.bg
            }
        } else {
            cell.fg
        };
        let bold = cell.bold;
        let ch = if cell.ch == '\0' { ' ' } else { cell.ch };
        if let Some(last) = spans.last_mut() {
            if last.fg == fg && last.bold == bold {
                last.text.push(ch);
                continue;
            }
        }
        let mut text = String::new();
        text.push(ch);
        spans.push(RenderedLogSpan { text, fg, bold });
    }
    spans
}

pub fn replay_ansi_log_lines(raw: &str) -> Vec<Vec<RenderedLogSpan>> {
    if raw.is_empty() {
        return Vec::new();
    }
    const ROWS: u16 = 80;
    const COLS: u16 = 160;
    let mut normalized = Vec::with_capacity(raw.len() + raw.len() / 32);
    let bytes = raw.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\n' && (i == 0 || bytes[i - 1] != b'\r') {
            normalized.push(b'\r');
        }
        normalized.push(b);
    }
    let mut engine = TerminalEngine::new(
        TermSize {
            cols: COLS,
            rows: ROWS,
        },
        10_000,
    );
    engine.feed(&normalized);

    let initial = engine.snapshot();
    let history = initial.history_size;
    let page_rows = usize::from(ROWS);
    let mut lines: Vec<Vec<RenderedLogSpan>> = Vec::new();

    if history > 0 {
        engine.scroll_display(history as i32);
    }
    let first = engine.snapshot();
    for row in &first.rows {
        lines.push(cells_to_log_spans(row));
    }
    let mut offset = first.display_offset;
    while offset > 0 {
        let step = offset.min(page_rows);
        engine.scroll_display(-(step as i32));
        let snap = engine.snapshot();
        let start = page_rows.saturating_sub(step);
        for row in &snap.rows[start..] {
            lines.push(cells_to_log_spans(row));
        }
        offset = snap.display_offset;
    }

    while lines.last().is_some_and(Vec::is_empty) {
        lines.pop();
    }
    lines
}

fn remote_dialect(
    os_hint: Option<&str>,
    label: &str,
    address: &str,
    tags: &[String],
) -> CommandDialect {
    match crate::os_badge::resolve_host_os(os_hint, label, address, tags) {
        Some(os) if os.key == "windows" => CommandDialect::Windows,
        _ => CommandDialect::Posix,
    }
}

/// Every local session on Windows is strict, whatever shell runs in it, because the
/// screen that would tell is not trustworthy.
fn local_dialect() -> CommandDialect {
    let windows = cfg!(windows)
        || ExecShellKind::for_local(&default_shell_program(), false, "")
            == ExecShellKind::PowerShell;
    if windows {
        CommandDialect::Windows
    } else {
        CommandDialect::Posix
    }
}

fn shell_single_quote_escape(raw: &str) -> String {
    raw.replace('\'', "'\\''")
}

#[allow(clippy::too_many_arguments)]
async fn read_existing_file_for_diff(
    is_local_pty: bool,
    shell_kind: ExecShellKind,
    pid: u64,
    path: String,
    tx_opt: Option<mpsc::UnboundedSender<SessionCommand>>,
    cancel: Arc<AtomicBool>,
    seq_ref: Arc<std::sync::atomic::AtomicU64>,
    policy: PathPolicyContext,
) -> String {
    if is_local_pty {
        return read_local(&path, &policy).unwrap_or_default();
    }
    if shell_kind == ExecShellKind::RouterOs {
        return String::new();
    }
    let Some(tx) = tx_opt else {
        return String::new();
    };
    let esc = shell_single_quote_escape(&path);
    let cmd = format!("cat -- '{esc}' 2>/dev/null | head -c 131072");
    let n = seq_ref.fetch_add(1, Ordering::Relaxed);
    let nonce = format!("{pid}_pre_{n}");
    let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
    if tx
        .send(SessionCommand::ExecCapture {
            command: cmd,
            nonce,
            timeout: Duration::from_secs(12),
            cancel,
            shell_kind: ExecShellKind::Posix,
            reply: reply_tx,
        })
        .is_err()
    {
        return String::new();
    }
    reply_rx.await.map(|r| r.output).unwrap_or_default()
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = chunk.get(1).copied().map(u32::from).unwrap_or(0);
        let b2 = chunk.get(2).copied().map(u32::from).unwrap_or(0);
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn is_secret_titled_doc(title: &str, tags: &[String]) -> bool {
    let matches_kw = |raw: &str| {
        let lower = raw.to_ascii_lowercase();
        lower.contains("key")
            || lower.contains("token")
            || lower.contains("password")
            || lower.contains("secret")
            || lower.contains("credential")
    };
    matches_kw(title) || tags.iter().any(|t| matches_kw(t))
}

#[derive(Clone)]
struct WorkspaceDocEntry {
    kind: &'static str,
    title: String,
    tags: Vec<String>,
    body: String,
}

fn search_workspace_docs(
    docs: &[WorkspaceDocEntry],
    skipped_secrets: usize,
    query: &str,
) -> String {
    let terms: Vec<String> = query
        .split_whitespace()
        .map(|s| s.to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if terms.is_empty() {
        return "Query is empty.".to_string();
    }

    let mut scored: Vec<(usize, &WorkspaceDocEntry)> = docs
        .iter()
        .filter_map(|doc| {
            let haystack = format!(
                "{} {} {}",
                doc.title.to_ascii_lowercase(),
                doc.tags.join(" ").to_ascii_lowercase(),
                doc.body.to_ascii_lowercase()
            );
            let hits = terms
                .iter()
                .filter(|t| haystack.contains(t.as_str()))
                .count();
            (hits > 0).then_some((hits, doc))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.title.cmp(&b.1.title)));

    let mut out = Vec::new();
    for (_, doc) in scored.into_iter().take(5) {
        let tag_str = if doc.tags.is_empty() {
            String::new()
        } else {
            format!(" [{}]", doc.tags.join(", "))
        };
        let preview: String = doc.body.chars().take(400).collect();
        let ellipsis = if doc.body.chars().count() > 400 {
            "..."
        } else {
            ""
        };
        out.push(format!(
            "[{}] {}{tag_str}\n{preview}{ellipsis}",
            doc.kind, doc.title
        ));
    }

    if out.is_empty() {
        let mut msg = format!("No matching notes or snippets found for '{query}'.");
        if skipped_secrets > 0 {
            msg.push_str(&format!(
                " ({skipped_secrets} secret-titled notes were skipped for safety.)"
            ));
        }
        return msg;
    }

    if skipped_secrets > 0 {
        out.push(format!(
            "(Skipped {skipped_secrets} secret-titled workspace notes for security.)"
        ));
    }
    out.join("\n\n---\n\n")
}

fn slice_scrollback_with_filter(raw: &str, lines: usize, filter: Option<&str>) -> String {
    let cap = lines.clamp(10, 300);
    let all: Vec<&str> = raw.lines().collect();
    if all.is_empty() {
        return "(scrollback is empty)".to_string();
    }

    if let Some(needle) = filter.map(str::trim).filter(|s| !s.is_empty()) {
        let needle_lower = needle.to_ascii_lowercase();
        let mut keep = vec![false; all.len()];
        for (idx, line) in all.iter().enumerate() {
            if line.to_ascii_lowercase().contains(&needle_lower) {
                let start = idx.saturating_sub(2);
                let end = (idx + 3).min(all.len());
                for slot in &mut keep[start..end] {
                    *slot = true;
                }
            }
        }
        let matched: Vec<&str> = all
            .iter()
            .enumerate()
            .filter_map(|(i, &l)| keep[i].then_some(l))
            .collect();
        if matched.is_empty() {
            return format!("No scrollback lines matched '{needle}'.");
        }
        let start = matched.len().saturating_sub(cap);
        return matched[start..].join("\n");
    }

    let start = all.len().saturating_sub(cap);
    all[start..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::oneshot;

    fn test_app() -> GemaApp {
        let store = Arc::new(
            VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("mem"),
        );
        GemaApp::new_with_store(store).0
    }

    #[test]
    fn the_terminal_uses_the_font_from_settings() {
        let _ = crate::terminal_font::tests::narrow_font(); // makes it installed
        let mut app = test_app();
        assert_eq!(app.terminal_font.name(), "Noto Sans Mono");

        let _ = app.update(Message::SetTerminalFontPreset("Gema Test Mono".into()));
        assert_eq!(app.terminal_font.name(), "Gema Test Mono");

        let _ = app.update(Message::SettingsFontFamilyInput("No Such Font".into()));
        let _ = app.update(Message::CommitTerminalSettings);
        assert_eq!(app.terminal_font.name(), "Noto Sans Mono");

        // Saved by another window, an import or an earlier run.
        let mut saved = app.settings.clone();
        saved.terminal_font_family = "Gema Test Mono".into();
        app.store.save_settings(&saved).unwrap();
        app.refresh_vault();
        assert_eq!(app.terminal_font.name(), "Gema Test Mono");
        let restarted = GemaApp::new_with_store(app.store.clone()).0;
        assert_eq!(restarted.terminal_font.name(), "Gema Test Mono");
    }

    #[test]
    fn creates_filters_edits_and_deletes_groups_and_hosts() {
        let mut app = test_app();

        let _ = app.update(Message::OpenNewGroupDrawer);
        let _ = app.update(Message::GroupDraftName("Production".to_string()));
        let _ = app.update(Message::GroupDraftDefaultUsername("ops".to_string()));
        let _ = app.update(Message::GroupDraftDefaultPort("2222".to_string()));
        let _ = app.update(Message::SaveGroupDraft);
        assert_eq!(app.groups.len(), 1);
        let group_id = app.groups[0].id.clone();

        let _ = app.update(Message::OpenNewHostDrawer);
        let _ = app.update(Message::HostDraftLabel("api-01".to_string()));
        let _ = app.update(Message::HostDraftAddress("10.0.1.10".to_string()));
        let _ = app.update(Message::HostDraftGroup(Some(group_id.clone())));
        let _ = app.update(Message::HostDraftPassword("pw-123".to_string()));
        let _ = app.update(Message::HostDraftTags("prod, api".to_string()));
        let _ = app.update(Message::SaveHostDraft);

        assert_eq!(app.hosts.len(), 1);
        assert_eq!(app.host_count_in_group(&group_id), 1);
        assert!(app.visible_hosts().is_empty()); // currently at root level

        let _ = app.update(Message::SelectGroup(Some(group_id.clone())));
        assert_eq!(app.visible_hosts().len(), 1);

        let host_id = app.hosts[0].id.clone();
        let _ = app.update(Message::DeleteHost(host_id));
        assert!(app.hosts.is_empty());

        let _ = app.update(Message::DeleteGroup(group_id));
        assert!(app.groups.is_empty());
        assert!(app.selected_group_id.is_none());
    }

    #[test]
    fn generates_ssh_key_and_links_identity() {
        let mut app = test_app();

        let _ = app.update(Message::OpenNewKeyDrawer(KeyDraftMode::Generate));
        let _ = app.update(Message::KeyDraftLabel("dev-ed25519".to_string()));
        let _ = app.update(Message::KeyDraftType(KeyType::Ed25519));
        let _ = app.update(Message::KeyDraftComment("dev@gema".to_string()));
        let _ = app.update(Message::KeyDraftPassphrase("passphrase-42".to_string()));
        let _ = app.update(Message::SaveKeyDraft);

        assert_eq!(app.keys.len(), 1);
        assert!(app.keys[0].encrypted);
        assert!(app.keys[0].has_passphrase);
        let key_id = app.keys[0].id.clone();

        let _ = app.update(Message::OpenNewIdentityDrawer);
        let _ = app.update(Message::IdentityDraftLabel("dev-ops".to_string()));
        let _ = app.update(Message::IdentityDraftUsername("deploy".to_string()));
        let _ = app.update(Message::IdentityDraftKey(Some(key_id.clone())));
        let _ = app.update(Message::SaveIdentityDraft);

        assert_eq!(app.identities.len(), 1);
        assert_eq!(app.identities[0].key_id.as_deref(), Some(key_id.as_str()));
    }

    #[test]
    fn persists_settings_and_lintas_json_export_import() {
        let mut app = test_app();
        let _ = app.update(Message::SetThemePreference(ThemePreference::Light));
        let _ = app.update(Message::AdjustFontSize(2));
        let _ = app.update(Message::SetCopyOnSelect(true));
        let _ = app.update(Message::SettingsKeepaliveInput("45".to_string()));
        let _ = app.update(Message::SettingsTimeoutInput("15".to_string()));
        let _ = app.update(Message::CommitTerminalSettings);

        assert_eq!(app.theme_mode, ThemeMode::Light);
        assert_eq!(app.settings.terminal_font_size, 16);
        assert!(app.settings.copy_on_select);
        assert_eq!(app.settings.keepalive_seconds, 45);

        let _ = app.update(Message::OpenNewHostDrawer);
        let _ = app.update(Message::HostDraftLabel("db-01".to_string()));
        let _ = app.update(Message::HostDraftAddress("10.0.2.5".to_string()));
        let _ = app.update(Message::HostDraftPassword("db-secret".to_string()));
        let _ = app.update(Message::SaveHostDraft);

        let dir = tempfile::tempdir().expect("tempdir");
        let export_path = dir.path().join("backup.lintas.json");
        let path_str = export_path.to_string_lossy().to_string();

        let _ = app.update(Message::DataExportIncludeSecrets(true));
        let _ = app.update(Message::DataExportPassword("archive-secret-pw".to_string()));
        let _ = app.update(Message::DataExportConfirm("archive-secret-pw".to_string()));
        let _ = app.update(Message::DataExportPath(path_str.clone()));
        let _ = app.update(Message::RunExportLintasJson);
        assert!(export_path.exists());

        let mut dest = test_app();
        let _ = dest.update(Message::DataImportPath(path_str));
        let _ = dest.update(Message::DataImportPassword("archive-secret-pw".to_string()));
        let _ = dest.update(Message::RunImportLintasJson);

        assert_eq!(dest.hosts.len(), 1);
        assert_eq!(dest.hosts[0].label, "db-01");
        assert_eq!(dest.settings.terminal_font_size, 16);
        let secrets = dest
            .store
            .get_host_secrets(&dest.hosts[0].id)
            .expect("secrets");
        assert_eq!(
            secrets.password.as_deref().map(String::as_str),
            Some("db-secret")
        );
    }

    #[test]
    fn cancelling_changed_host_key_prompt_fails_closed_with_reject() {
        let mut app = test_app();
        let (tx, rx) = oneshot::channel();
        let prompt = PendingPrompt {
            id: 1,
            tab_id: 1,
            pane_id: 1,
            kind: PromptKind::HostKeyChanged {
                host: "prod.example.com".to_string(),
                port: 22,
                key_type: "ssh-ed25519".to_string(),
                fingerprint: "SHA256:new-key".to_string(),
                old_fingerprint: "SHA256:old-trusted-key".to_string(),
            },
            reply_tx: Arc::new(std::sync::Mutex::new(Some(tx))),
        };

        let _ = app.update(Message::Bridge(BridgeEvent::Prompt(prompt)));
        assert!(app.active_prompt.is_some());

        let _ = app.update(Message::CancelPrompt);
        assert!(app.active_prompt.is_none());

        let reply = rx.blocking_recv().expect("reply received");
        assert!(matches!(
            reply,
            PromptReply::HostKey(HostKeyDecision::Reject)
        ));
    }

    #[test]
    fn snippets_crud_and_variable_interpolation_modal_workflow() {
        let mut app = test_app();

        let _ = app.update(Message::OpenNewSnippetDrawer);
        let _ = app.update(Message::SnippetDraftLabel("Tail Service".to_string()));
        let _ = app.update(Message::SnippetDraftText(
            "sudo journalctl -u {{service:nginx}} -n {{lines:50}}".to_string(),
        ));
        let _ = app.update(Message::SnippetDraftTags("ops, logs".to_string()));
        let _ = app.update(Message::SaveSnippetDraft);

        assert_eq!(app.snippets.len(), 1);
        let snippet_id = app.snippets[0].id.clone();
        assert_eq!(
            app.snippet_tags(),
            vec!["logs".to_string(), "ops".to_string()]
        );

        // Running without open session prompts user via warning toast.
        let _ = app.update(Message::RunSnippet(snippet_id.clone()));
        assert!(app.active_snippet_run.is_none());

        // Inject a connected pane so we can test the variable modal and submission.
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
        let mut pane = PaneSession::new(
            1,
            "shell".to_string(),
            SessionTarget::Local,
            PaneStatus::Connected,
        );
        pane.cmd_tx = Some(cmd_tx);
        let (panes, focused_pane) = pane_grid::State::new(pane);
        app.sessions.push(SessionTab {
            id: 1,
            title: "shell".to_string(),
            custom_title: None,
            owner_window: None,
            panes,
            focused_pane,
        });
        app.active_tab = ActiveTab::Session(1);

        let _ = app.update(Message::RunSnippet(snippet_id.clone()));
        let modal = app
            .active_snippet_run
            .as_ref()
            .expect("variable modal opened");
        assert_eq!(modal.vars.len(), 2);
        assert_eq!(modal.vars[0].name, "service");
        assert_eq!(modal.vars[0].value, "nginx");

        let _ = app.update(Message::SnippetVarChanged(0, "postgres".to_string()));
        let _ = app.update(Message::SubmitSnippetRun);
        assert!(app.active_snippet_run.is_none());

        let sent = cmd_rx.try_recv().expect("snippet command sent");
        match sent {
            SessionCommand::Write(bytes) => {
                assert_eq!(
                    String::from_utf8(bytes).expect("utf8"),
                    "sudo journalctl -u postgres -n 50\n"
                );
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let _ = app.update(Message::DeleteSnippet(snippet_id));
        assert!(app.snippets.is_empty());
    }

    #[test]
    fn port_forwards_crud_and_validation_workflow() {
        let mut app = test_app();

        let _ = app.update(Message::OpenNewHostDrawer);
        let _ = app.update(Message::HostDraftLabel("bastion".to_string()));
        let _ = app.update(Message::HostDraftAddress("10.0.0.2".to_string()));
        let _ = app.update(Message::SaveHostDraft);
        let host_id = app.hosts[0].id.clone();

        // Missing bind port fails validation inside drawer without clearing draft.
        let _ = app.update(Message::OpenNewPortForwardDrawer(Some(
            PortForwardType::Local,
        )));
        let _ = app.update(Message::PortForwardDraftLabel("PG Tunnel".to_string()));
        let _ = app.update(Message::PortForwardDraftHost(Some(host_id.clone())));
        let _ = app.update(Message::SavePortForwardDraft);
        assert!(matches!(&app.drawer, Some(DrawerState::PortForward(d)) if d.error.is_some()));

        let _ = app.update(Message::PortForwardDraftBindPort("15432".to_string()));
        let _ = app.update(Message::PortForwardDraftTargetHost("127.0.0.1".to_string()));
        let _ = app.update(Message::PortForwardDraftTargetPort("5432".to_string()));
        let _ = app.update(Message::SavePortForwardDraft);
        assert!(app.drawer.is_none());
        assert_eq!(app.port_forwards.len(), 1);
        assert_eq!(app.port_forwards[0].bind_port, 15432);

        let pf_id = app.port_forwards[0].id.clone();
        let _ = app.update(Message::DuplicatePortForward(pf_id.clone()));
        assert_eq!(app.port_forwards.len(), 2);

        let _ = app.update(Message::DeletePortForward(pf_id));
        assert_eq!(app.port_forwards.len(), 1);
    }

    #[test]
    fn terminal_find_searches_navigates_and_closes_cleanly() {
        let mut app = test_app();
        let mut pane = PaneSession::new(
            1,
            "shell".to_string(),
            SessionTarget::Local,
            PaneStatus::Connected,
        );
        pane.engine.feed(b"alpha beta alpha\r\n");
        pane.snapshot = pane.engine.snapshot();
        let (panes, focused_pane) = pane_grid::State::new(pane);
        app.sessions.push(SessionTab {
            id: 1,
            title: "shell".to_string(),
            custom_title: None,
            owner_window: None,
            panes,
            focused_pane,
        });

        let _ = app.update(Message::TogglePaneFind(1, focused_pane));
        let _ = app.update(Message::PaneFindQueryChanged(
            1,
            focused_pane,
            "alpha".to_string(),
        ));
        {
            let pane_ref = app.sessions[0].panes.get(focused_pane).unwrap();
            assert!(pane_ref.find.open);
            assert_eq!(pane_ref.find.matches.len(), 2);
            assert_eq!(pane_ref.find.current_index, Some(0));
        }

        let _ = app.update(Message::PaneFindNext(1, focused_pane));
        assert_eq!(
            app.sessions[0]
                .panes
                .get(focused_pane)
                .unwrap()
                .find
                .current_index,
            Some(1)
        );

        let _ = app.update(Message::PaneFindPrev(1, focused_pane));
        assert_eq!(
            app.sessions[0]
                .panes
                .get(focused_pane)
                .unwrap()
                .find
                .current_index,
            Some(0)
        );

        let _ = app.update(Message::ClosePaneFind(1, focused_pane));
        let closed = app.sessions[0].panes.get(focused_pane).unwrap();
        assert!(!closed.find.open);
        assert!(closed.find.matches.is_empty());
    }

    #[test]
    fn host_persists_theme_jump_host_and_startup_snippet() {
        let mut app = test_app();

        let _ = app.update(Message::OpenNewSnippetDrawer);
        let _ = app.update(Message::SnippetDraftLabel("Motd".to_string()));
        let _ = app.update(Message::SnippetDraftText("uname -a".to_string()));
        let _ = app.update(Message::SaveSnippetDraft);
        let snippet_id = app.snippets[0].id.clone();

        let _ = app.update(Message::OpenNewHostDrawer);
        let _ = app.update(Message::HostDraftLabel("bastion".to_string()));
        let _ = app.update(Message::HostDraftAddress("10.0.0.1".to_string()));
        let _ = app.update(Message::SaveHostDraft);
        let bastion_id = app.hosts[0].id.clone();

        let _ = app.update(Message::OpenNewHostDrawer);
        let _ = app.update(Message::HostDraftLabel("internal-app".to_string()));
        let _ = app.update(Message::HostDraftAddress("10.0.2.50".to_string()));
        let _ = app.update(Message::HostDraftJumpHost(Some(bastion_id.clone())));
        let _ = app.update(Message::HostDraftTheme(Some("dracula".to_string())));
        let _ = app.update(Message::HostDraftStartupSnippet(Some(snippet_id.clone())));
        let _ = app.update(Message::SaveHostDraft);

        let target = app
            .hosts
            .iter()
            .find(|h| h.label == "internal-app")
            .expect("target saved");
        assert_eq!(target.jump_host_id.as_deref(), Some(bastion_id.as_str()));
        assert_eq!(target.theme.as_deref(), Some("dracula"));
        assert_eq!(
            target.startup_snippet_id.as_deref(),
            Some(snippet_id.as_str())
        );

        let pane = PaneSession::new(
            9,
            target.label.clone(),
            SessionTarget::SavedHost(target.id.clone()),
            PaneStatus::Connected,
        );
        assert_eq!(app.resolve_pane_theme(&pane).id, "dracula");
    }

    #[test]
    fn default_app_starts_dark_and_resolves_display_name_and_inherited_host_themes() {
        let mut app = test_app();
        assert_eq!(app.settings.theme, ThemePreference::Dark);
        assert_eq!(app.theme_mode, ThemeMode::Dark);
        assert_eq!(app.settings.terminal_theme, "termius-dark");

        // Even when UI is switched to Light mode, hosts/groups must still honor Gema Dark or inherited themes.
        let _ = app.update(Message::SetThemePreference(ThemePreference::Light));
        assert_eq!(app.theme_mode, ThemeMode::Light);

        // 1. Host saved with display name "Gema Dark" must resolve to "termius-dark", not "termius-light".
        let _ = app.update(Message::OpenNewHostDrawer);
        let _ = app.update(Message::HostDraftLabel("display-name-host".to_string()));
        let _ = app.update(Message::HostDraftAddress("10.0.1.10".to_string()));
        let _ = app.update(Message::HostDraftTheme(Some("Gema Dark".to_string())));
        let _ = app.update(Message::SaveHostDraft);
        let host_display = app
            .hosts
            .iter()
            .find(|h| h.label == "display-name-host")
            .expect("host saved")
            .clone();
        let pane_display = PaneSession::new(
            1,
            host_display.label.clone(),
            SessionTarget::SavedHost(host_display.id),
            PaneStatus::Connected,
        );
        assert_eq!(app.resolve_pane_theme(&pane_display).id, "termius-dark");

        // 2. Host with whitespace-only theme inside a group with "dracula" inherits "dracula".
        let _ = app.update(Message::OpenNewGroupDrawer);
        let _ = app.update(Message::GroupDraftName("Dracula Group".to_string()));
        let _ = app.update(Message::GroupDraftTheme(Some("dracula".to_string())));
        let _ = app.update(Message::SaveGroupDraft);
        let group_id = app
            .groups
            .iter()
            .find(|g| g.name == "Dracula Group")
            .expect("group saved")
            .id
            .clone();

        let _ = app.update(Message::OpenNewHostDrawer);
        let _ = app.update(Message::HostDraftLabel("inherited-group-host".to_string()));
        let _ = app.update(Message::HostDraftAddress("10.0.1.11".to_string()));
        let _ = app.update(Message::HostDraftGroup(Some(group_id)));
        let _ = app.update(Message::HostDraftTheme(Some("   ".to_string())));
        let _ = app.update(Message::SaveHostDraft);
        let host_inherited = app
            .hosts
            .iter()
            .find(|h| h.label == "inherited-group-host")
            .expect("host saved")
            .clone();
        let pane_inherited = PaneSession::new(
            2,
            host_inherited.label.clone(),
            SessionTarget::SavedHost(host_inherited.id),
            PaneStatus::Connected,
        );
        assert_eq!(app.resolve_pane_theme(&pane_inherited).id, "dracula");

        // 3. Host with None and no group theme resolves to global settings.terminal_theme ("termius-dark"), not "termius-light".
        let _ = app.update(Message::OpenNewHostDrawer);
        let _ = app.update(Message::HostDraftLabel("default-host".to_string()));
        let _ = app.update(Message::HostDraftAddress("10.0.1.12".to_string()));
        let _ = app.update(Message::SaveHostDraft);
        let host_default = app
            .hosts
            .iter()
            .find(|h| h.label == "default-host")
            .expect("host saved")
            .clone();
        let pane_default = PaneSession::new(
            3,
            host_default.label.clone(),
            SessionTarget::SavedHost(host_default.id),
            PaneStatus::Connected,
        );
        assert_eq!(app.resolve_pane_theme(&pane_default).id, "termius-dark");
    }

    #[test]
    fn sftp_local_pane_navigation_mkdir_rename_edit_and_delete_workflow() {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = dir.path().join("home");
        let user_data = dir.path().join("appdata");
        let docs = home.join("docs");
        fs::create_dir_all(home.join(".ssh")).unwrap();
        fs::create_dir_all(&docs).unwrap();
        fs::create_dir_all(&user_data).unwrap();
        fs::write(home.join(".ssh/id_ed25519"), "SECRET-KEY").unwrap();
        fs::write(docs.join("hello.txt"), "hello world").unwrap();

        let mut app = test_app();
        app.sftp.home_dir = home.clone();
        app.sftp.user_data_dir = user_data;
        app.sftp.left.current_path = docs.to_string_lossy().to_string();
        app.sftp.left.path_input = app.sftp.left.current_path.clone();

        let _ = app.update(Message::ActivateTab(ActiveTab::Sftp));
        assert!(app.sftp.left.loaded_once);
        assert!(app
            .sftp
            .left
            .visible_entries()
            .iter()
            .any(|e| e.name == "hello.txt"));

        // Create a folder via NewFolder modal
        let _ = app.update(Message::SftpOpenNewFolder(SftpPaneSide::Left));
        let _ = app.update(Message::SftpModalInputChanged("releases".to_string()));
        let _ = app.update(Message::SftpSubmitModal);
        assert!(app.sftp.modal.is_none());
        assert!(docs.join("releases").is_dir());

        // Edit hello.txt via in-app editor modal and save changes
        let hello_entry = app
            .sftp
            .left
            .entries
            .iter()
            .find(|e| e.name == "hello.txt")
            .cloned()
            .expect("hello.txt entry");
        let _ = app.update(Message::SftpOpenEditFile(
            SftpPaneSide::Left,
            hello_entry.clone(),
        ));
        assert_eq!(app.sftp_editors.len(), 1);
        assert_eq!(app.sftp_editors[0].filename, "hello.txt");
        let editor_win = app.sftp_editors[0].window_id;
        let _ = app.update(Message::SftpEditorAction(
            editor_win,
            text_editor::Action::Edit(text_editor::Edit::Insert('!')),
        ));
        assert!(app.sftp_editors[0].dirty);
        let _ = app.update(Message::SftpEditorCommand(editor_win, EditorCommand::Save));
        assert!(!app.sftp_editors[0].dirty);
        let _ = app.update(Message::SftpEditorClose(editor_win));
        assert!(app.sftp_editors.is_empty());
        assert!(fs::read_to_string(docs.join("hello.txt"))
            .unwrap()
            .starts_with('!'));

        // Rename hello.txt -> renamed.txt
        let _ = app.update(Message::SftpOpenRename(SftpPaneSide::Left, hello_entry));
        let _ = app.update(Message::SftpModalInputChanged("renamed.txt".to_string()));
        let _ = app.update(Message::SftpSubmitModal);
        assert!(docs.join("renamed.txt").exists());
        assert!(!docs.join("hello.txt").exists());

        // Delete renamed.txt
        let renamed_entry = app
            .sftp
            .left
            .entries
            .iter()
            .find(|e| e.name == "renamed.txt")
            .cloned()
            .expect("renamed.txt entry");
        let _ = app.update(Message::SftpOpenDelete(SftpPaneSide::Left, renamed_entry));
        let _ = app.update(Message::SftpSubmitModal);
        assert!(!docs.join("renamed.txt").exists());

        // Path safety guardrail blocks opening ~/.ssh/id_ed25519 locally
        let _ = app.update(Message::SftpNavigateTo(
            SftpPaneSide::Left,
            home.join(".ssh").to_string_lossy().to_string(),
        ));
        let _ = app.update(Message::SftpToggleHidden(SftpPaneSide::Left));
        let key_entry = app
            .sftp
            .left
            .entries
            .iter()
            .find(|e| e.name == "id_ed25519")
            .cloned()
            .expect("key entry");
        let _ = app.update(Message::SftpOpenEditFile(SftpPaneSide::Left, key_entry));
        assert!(
            app.sftp.modal.is_none() && app.sftp_editors.is_empty(),
            "private key must never open in editor"
        );
    }

    fn remote(change: RemoteDraftChange) -> Message {
        Message::RemoteDraft(change)
    }

    /// Saves through the drawer, like a user would.
    fn save_remote(app: &mut GemaApp, label: &str, changes: Vec<RemoteDraftChange>) -> String {
        let _ = app.update(Message::OpenNewRemoteDesktopDrawer);
        let _ = app.update(remote(RemoteDraftChange::Label(label.to_string())));
        for change in changes {
            let _ = app.update(remote(change));
        }
        let _ = app.update(Message::SaveRemoteDesktopDraft);
        app.remote_desktops
            .iter()
            .find(|d| d.label == label)
            .expect("saved remote desktop")
            .id
            .clone()
    }

    fn save_vnc(app: &mut GemaApp, label: &str, address: &str) -> String {
        save_remote(
            app,
            label,
            vec![RemoteDraftChange::Address(address.to_string())],
        )
    }

    fn save_rdp(app: &mut GemaApp, label: &str, address: &str, username: &str) -> String {
        save_remote(
            app,
            label,
            vec![
                RemoteDraftChange::Protocol(RemoteProtocol::Rdp),
                RemoteDraftChange::Address(address.to_string()),
                RemoteDraftChange::Username(username.to_string()),
            ],
        )
    }

    fn save_ssh_host(app: &mut GemaApp, label: &str, address: &str) -> String {
        let _ = app.update(Message::OpenNewHostDrawer);
        let _ = app.update(Message::HostDraftLabel(label.to_string()));
        let _ = app.update(Message::HostDraftAddress(address.to_string()));
        let _ = app.update(Message::SaveHostDraft);
        app.hosts
            .iter()
            .find(|h| h.label == label)
            .expect("saved host")
            .id
            .clone()
    }

    fn remote_draft(app: &GemaApp) -> &RemoteDesktopDraft {
        match &app.drawer {
            Some(DrawerState::RemoteDesktop(draft)) => draft,
            other => panic!("expected the remote desktop drawer, got {other:?}"),
        }
    }

    #[test]
    fn remote_desktops_have_their_own_section_and_never_mix_with_hosts() {
        let mut app = test_app();
        assert!(VaultSection::ALL.contains(&VaultSection::RemoteDesktop));

        save_vnc(&mut app, "desk", "192.168.1.20");
        save_ssh_host(&mut app, "server", "192.168.1.1");

        assert_eq!(app.remote_desktops.len(), 1);
        assert_eq!(app.hosts.len(), 1);
        assert_eq!(app.hosts[0].label, "server");
        assert_eq!(app.remote_desktops[0].label, "desk");
    }

    #[test]
    fn remote_desktop_drawer_saves_and_keeps_everything_on_edit() {
        let mut app = test_app();
        let id = save_remote(
            &mut app,
            "win",
            vec![
                RemoteDraftChange::Protocol(RemoteProtocol::Rdp),
                RemoteDraftChange::Address("10.0.0.5".to_string()),
                RemoteDraftChange::Port("3390".to_string()),
                RemoteDraftChange::Username("administrator".to_string()),
                RemoteDraftChange::Domain("CORP".to_string()),
                RemoteDraftChange::Nla(false),
                RemoteDraftChange::Password("hunter2".to_string()),
            ],
        );

        // Reopen and change only the label.
        let _ = app.update(Message::OpenEditRemoteDesktopDrawer(id.clone()));
        assert!(remote_draft(&app).has_existing_password);
        assert!(remote_draft(&app).password.is_empty());
        let _ = app.update(remote(RemoteDraftChange::Label("win-2".to_string())));
        let _ = app.update(Message::SaveRemoteDesktopDraft);

        assert_eq!(app.remote_desktops.len(), 1);
        let saved = &app.remote_desktops[0];
        assert_eq!((saved.id.as_str(), saved.label.as_str()), (&*id, "win-2"));
        assert_eq!(saved.protocol, RemoteProtocol::Rdp);
        assert_eq!(saved.port, Some(3390));
        assert_eq!(saved.username.as_deref(), Some("administrator"));
        assert_eq!(saved.domain.as_deref(), Some("CORP"));
        assert!(!saved.nla);
        let password = app.store.get_remote_desktop_password(&id).unwrap();
        assert_eq!(password.as_ref().map(|p| p.as_str()), Some("hunter2"));

        // Removing the saved password.
        let _ = app.update(Message::OpenEditRemoteDesktopDrawer(id));
        let _ = app.update(remote(RemoteDraftChange::ClearPassword(true)));
        let _ = app.update(Message::SaveRemoteDesktopDraft);
        assert!(!app.remote_desktops[0].has_password);
    }

    #[test]
    fn remote_desktop_drawer_stays_open_and_explains_bad_input() {
        let mut app = test_app();
        let _ = app.update(Message::OpenNewRemoteDesktopDrawer);
        let _ = app.update(Message::SaveRemoteDesktopDraft);
        assert!(remote_draft(&app)
            .error
            .as_deref()
            .unwrap()
            .contains("Address"));

        let _ = app.update(remote(RemoteDraftChange::Address("10.0.0.5".to_string())));
        let _ = app.update(remote(RemoteDraftChange::Port("99999".to_string())));
        let _ = app.update(Message::SaveRemoteDesktopDraft);
        assert!(remote_draft(&app)
            .error
            .as_deref()
            .unwrap()
            .contains("Port"));

        // RDP needs a username; VNC has none.
        let _ = app.update(remote(RemoteDraftChange::Port(String::new())));
        let _ = app.update(remote(RemoteDraftChange::Protocol(RemoteProtocol::Rdp)));
        let _ = app.update(Message::SaveRemoteDesktopDraft);
        assert!(remote_draft(&app)
            .error
            .as_deref()
            .unwrap()
            .contains("Username"));
        assert!(app.remote_desktops.is_empty());

        let _ = app.update(remote(RemoteDraftChange::Protocol(RemoteProtocol::Vnc)));
        let _ = app.update(Message::SaveRemoteDesktopDraft);
        assert_eq!(app.remote_desktops.len(), 1);
        assert!(app.drawer.is_none());
    }

    #[test]
    fn remote_desktops_can_be_searched_duplicated_and_removed() {
        let mut app = test_app();
        let id = save_remote(
            &mut app,
            "desk",
            vec![
                RemoteDraftChange::Address("192.168.1.20".to_string()),
                RemoteDraftChange::Password("pw".to_string()),
            ],
        );
        save_rdp(&mut app, "win", "10.0.0.3", "admin");

        let _ = app.update(Message::RemoteDesktopSearchChanged("rdp".to_string()));
        let found: Vec<_> = app.visible_remote_desktops();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].label, "win");
        let _ = app.update(Message::RemoteDesktopSearchChanged(String::new()));

        // A copy never inherits the saved password.
        let _ = app.update(Message::DuplicateRemoteDesktop(id.clone()));
        let copy = app
            .remote_desktops
            .iter()
            .find(|d| d.label == "desk (copy)")
            .expect("copy");
        assert!(copy.id != id && !copy.has_password);
        assert_eq!(copy.address, "192.168.1.20");

        // Removal asks first.
        let _ = app.update(Message::PromptRemoveRemoteDesktop(id.clone()));
        assert_eq!(app.remote_desktops.len(), 3);
        let _ = app.update(Message::ConfirmRemoveModalDelete);
        assert_eq!(app.remote_desktops.len(), 2);
        assert!(app.remote_desktops.iter().all(|d| d.id != id));
    }

    #[test]
    fn typed_remote_desktop_passwords_never_reach_debug_output() {
        let mut app = test_app();
        let change = remote(RemoteDraftChange::Password("s3cret-pw".to_string()));
        assert!(!format!("{change:?}").contains("s3cret-pw"));
        let _ = app.update(Message::OpenNewRemoteDesktopDrawer);
        let _ = app.update(change);
        assert_eq!(remote_draft(&app).password, "s3cret-pw");
        assert!(!format!("{:?}", app.drawer).contains("s3cret-pw"));
    }

    #[test]
    fn opens_an_rdp_tab() {
        let mut app = test_app();
        let id = save_rdp(&mut app, "win", "10.0.0.3", "admin");
        let _ = app.update(Message::OpenRemoteDesktop(id));
        assert_eq!(app.remote_tabs.len(), 1);
        assert_eq!(app.remote_tabs[0].protocol, RemoteProtocol::Rdp);
        assert_eq!(app.remote_tabs[0].title, "win");
        assert!(matches!(
            app.remote_tabs[0].status,
            RemoteStatus::Connecting
        ));
        assert!(matches!(app.active_tab, ActiveTab::Remote(_)));
    }

    #[test]
    fn rdp_tab_reconnects_as_rdp_and_has_no_vnc_only_controls() {
        let mut app = test_app();
        let id = save_rdp(&mut app, "win", "10.0.0.3", "admin");
        let _ = app.update(Message::OpenRemoteDesktop(id));
        let tab_id = match app.active_tab {
            ActiveTab::Remote(tab_id) => tab_id,
            other => panic!("expected remote tab, got {other:?}"),
        };
        assert!(!app.remote_tabs[0].protocol.supports_clipboard_sync());
        assert!(!app.remote_tabs[0].protocol.supports_fit_to_window());
        assert!(RemoteProtocol::Vnc.supports_clipboard_sync());
        assert!(RemoteProtocol::Vnc.supports_fit_to_window());

        fail_remote_tab(&mut app, tab_id, "reset by peer");
        let _ = app.update(Message::ReconnectRemote(tab_id));
        assert_eq!(app.remote_tabs[0].protocol, RemoteProtocol::Rdp);
        assert!(matches!(
            app.remote_tabs[0].status,
            RemoteStatus::Connecting
        ));
    }

    #[test]
    fn opens_vnc_tab_applies_frames_and_closes() {
        let mut app = test_app();
        let id = save_vnc(&mut app, "desk", "192.168.1.20");

        let _ = app.update(Message::OpenRemoteDesktop(id));
        let tab_id = match app.active_tab {
            ActiveTab::Remote(tab_id) => tab_id,
            other => panic!("expected remote tab, got {other:?}"),
        };
        // Remote host without a tunnel warns that VNC is unencrypted.
        assert!(app.toasts.iter().any(|t| t.text.contains("not encrypted")));
        assert!(matches!(
            app.remote_tabs[0].status,
            RemoteStatus::Connecting
        ));

        let _ = app.handle_bridge_event(BridgeEvent::Remote {
            tab_id,
            event: RemoteEvent::Resize {
                width: 2,
                height: 1,
            },
        });
        let _ = app.handle_bridge_event(BridgeEvent::Remote {
            tab_id,
            event: RemoteEvent::Frame {
                rect: gema_remote::Rect {
                    x: 0,
                    y: 0,
                    width: 2,
                    height: 1,
                },
                rgba: vec![9, 8, 7, 0, 6, 5, 4, 0],
            },
        });
        assert!(matches!(app.remote_tabs[0].status, RemoteStatus::Connected));
        assert!(app.remote_tabs[0].dirty && app.remote_tabs[0].image.is_empty());
        let _ = app.update(Message::RemoteTick);
        assert!(!app.remote_tabs[0].dirty && !app.remote_tabs[0].image.is_empty());
        assert_eq!(&app.remote_tabs[0].framebuffer.rgba()[..4], &[9, 8, 7, 255]);

        // Input is forwarded to the session's channel.
        let (probe_tx, mut probe_rx) = tokio::sync::mpsc::unbounded_channel();
        // Clicking the picture gives it the keyboard.
        let click = RemoteInput::Pointer {
            x: 0,
            y: 0,
            buttons: 1,
        };
        let _ = app.update(Message::RemoteInput(tab_id, vec![click]));
        app.remote_tabs[0].input_tx = probe_tx;
        let _ = app.update(Message::RemoteInput(
            tab_id,
            vec![RemoteInput::Key {
                keysym: 0x61,
                down: true,
            }],
        ));
        assert_eq!(
            probe_rx.try_recv().ok(),
            Some(RemoteInput::Key {
                keysym: 0x61,
                down: true
            })
        );

        let _ = app.handle_bridge_event(BridgeEvent::Remote {
            tab_id,
            event: RemoteEvent::Disconnected(Some("reset by peer".to_string())),
        });
        assert!(
            matches!(&app.remote_tabs[0].status, RemoteStatus::Failed(e) if e == "reset by peer")
        );

        let _ = app.update(Message::CloseRemoteTab(tab_id));
        assert!(app.remote_tabs.is_empty());
        assert_eq!(app.active_tab, ActiveTab::Vaults);
    }

    /// Secret store whose availability can be flipped mid-test.
    struct SwitchableSecrets {
        inner: InMemorySecretStore,
        up: std::sync::atomic::AtomicBool,
    }

    impl gema_storage::SecretStore for SwitchableSecrets {
        fn set_secret(&self, key: &str, value: &str) -> Result<(), GemaError> {
            self.check()?;
            self.inner.set_secret(key, value)
        }
        fn get_secret(&self, key: &str) -> Result<Option<Zeroizing<String>>, GemaError> {
            self.check()?;
            self.inner.get_secret(key)
        }
        fn delete_secret(&self, key: &str) -> Result<(), GemaError> {
            self.check()?;
            self.inner.delete_secret(key)
        }
    }

    impl SwitchableSecrets {
        fn check(&self) -> Result<(), GemaError> {
            if self.up.load(std::sync::atomic::Ordering::SeqCst) {
                Ok(())
            } else {
                Err(GemaError::SecretsUnavailable("locked".to_string()))
            }
        }
    }

    #[test]
    fn vnc_opens_and_prompts_later_when_keychain_is_unavailable() {
        let secrets = Arc::new(SwitchableSecrets {
            inner: InMemorySecretStore::new(),
            up: std::sync::atomic::AtomicBool::new(true),
        });
        let store = Arc::new(VaultStore::open_in_memory(secrets.clone()).expect("mem"));
        let mut app = GemaApp::new_with_store(store).0;

        let _ = app.update(Message::OpenNewRemoteDesktopDrawer);
        let _ = app.update(remote(RemoteDraftChange::Address("127.0.0.1".to_string())));
        let _ = app.update(remote(RemoteDraftChange::Password("saved-pw".to_string())));
        let _ = app.update(Message::SaveRemoteDesktopDraft);
        let id = app.remote_desktops[0].id.clone();
        assert!(app.remote_desktops[0].has_password);

        // The keychain locks after the password was stored.
        secrets.up.store(false, std::sync::atomic::Ordering::SeqCst);
        app.toasts.clear();
        let _ = app.update(Message::OpenRemoteDesktop(id));

        // The tab still opens (the password is asked for if the server wants one),
        // and the user is told why.
        assert_eq!(app.remote_tabs.len(), 1);
        assert!(app.toasts.iter().any(|t| t.text.contains("keychain")));
    }

    fn fail_remote_tab(app: &mut GemaApp, tab_id: u64, reason: &str) {
        let _ = app.handle_bridge_event(BridgeEvent::Remote {
            tab_id,
            event: RemoteEvent::Disconnected(Some(reason.to_string())),
        });
    }

    #[test]
    fn typing_never_reaches_the_remote_while_something_else_has_the_keyboard() {
        let mut app = test_app();
        let id = save_vnc(&mut app, "desk", "127.0.0.1");
        let _ = app.update(Message::OpenRemoteDesktop(id));
        let tab_id = app.remote_tabs[0].id;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        app.remote_tabs[0].input_tx = tx;
        let key = |down| RemoteInput::Key { keysym: 0x61, down };
        let click = RemoteInput::Pointer {
            x: 0,
            y: 0,
            buttons: 1,
        };

        // Not connected yet: key presses go nowhere.
        let _ = app.update(Message::RemoteInput(tab_id, vec![key(true)]));
        assert!(rx.try_recv().is_err());

        app.remote_tabs[0].status = RemoteStatus::Connected;
        let _ = app.update(Message::RemoteInput(tab_id, vec![click.clone()]));
        assert_eq!(rx.try_recv().ok(), Some(click.clone()));
        assert!(app.remote_receives_keyboard());

        // A dialog opens while a key is held: only its release still passes.
        app.command_palette.open = true;
        assert!(!app.remote_receives_keyboard());
        let _ = app.update(Message::RemoteInput(tab_id, vec![key(true), key(false)]));
        assert_eq!(rx.try_recv().ok(), Some(key(false)));
        assert!(rx.try_recv().is_err());
        app.command_palette.open = false;

        // The AI composer took the keyboard; a click on the picture returns it.
        let _ = app.update(Message::FocusAiPanel);
        assert!(!app.remote_receives_keyboard());
        let _ = app.update(Message::RemoteInput(tab_id, vec![click]));
        assert!(app.remote_receives_keyboard());

        let (reply_tx, _reply_rx) = tokio::sync::oneshot::channel();
        app.active_prompt = Some(PromptModalState::from_prompt(PendingPrompt {
            id: 1,
            tab_id: 0,
            pane_id: 0,
            kind: PromptKind::Username {
                host: "h".to_string(),
            },
            reply_tx: Arc::new(Mutex::new(Some(reply_tx))),
        }));
        assert!(!app.remote_receives_keyboard());
    }

    #[test]
    fn reconnect_restarts_a_failed_tab_in_place() {
        let mut app = test_app();
        let id = save_vnc(&mut app, "desk", "127.0.0.1");
        let _ = app.update(Message::OpenRemoteDesktop(id));
        let tab_id = match app.active_tab {
            ActiveTab::Remote(tab_id) => tab_id,
            other => panic!("expected remote tab, got {other:?}"),
        };

        // Give the tab pixels and an image, then drop the connection.
        let _ = app.handle_bridge_event(BridgeEvent::Remote {
            tab_id,
            event: RemoteEvent::Resize {
                width: 2,
                height: 1,
            },
        });
        let _ = app.update(Message::RemoteTick);
        fail_remote_tab(&mut app, tab_id, "reset by peer");
        assert!(matches!(app.remote_tabs[0].status, RemoteStatus::Failed(_)));

        let _ = app.update(Message::ReconnectRemote(tab_id));

        // Same tab, fresh connection state.
        assert_eq!(app.remote_tabs.len(), 1);
        assert_eq!(app.remote_tabs[0].id, tab_id);
        assert_eq!(app.active_tab, ActiveTab::Remote(tab_id));
        assert!(matches!(
            app.remote_tabs[0].status,
            RemoteStatus::Connecting
        ));
        assert_eq!(app.remote_tabs[0].framebuffer.width(), 0);
        assert!(app.remote_tabs[0].image.is_empty() && !app.remote_tabs[0].dirty);

        // The new connection reports in on the same tab id.
        let _ = app.handle_bridge_event(BridgeEvent::Remote {
            tab_id,
            event: RemoteEvent::Resize {
                width: 4,
                height: 3,
            },
        });
        assert!(matches!(app.remote_tabs[0].status, RemoteStatus::Connected));
        assert_eq!(app.remote_tabs[0].framebuffer.width(), 4);
    }

    #[test]
    fn remote_pointer_shape_is_kept_until_hidden_or_reconnected() {
        let mut app = test_app();
        let tab_id = open_connected_vnc_tab(&mut app);
        let shape = gema_remote::CursorShape::new((1, 1), (0, 0), vec![255; 4]);
        let cursor = |app: &mut GemaApp, shape| {
            let event = RemoteEvent::Cursor(shape);
            let _ = app.handle_bridge_event(BridgeEvent::Remote { tab_id, event });
            app.remote_tabs[0].pointer.is_some()
        };
        assert!(cursor(&mut app, shape.clone()));
        assert!(
            !cursor(&mut app, None),
            "hidden: back to the normal pointer"
        );
        assert!(cursor(&mut app, shape));

        fail_remote_tab(&mut app, tab_id, "reset by peer");
        let _ = app.update(Message::ReconnectRemote(tab_id));
        assert!(app.remote_tabs[0].pointer.is_none());
    }

    #[test]
    fn an_idle_remote_desktop_does_not_tick() {
        let mut app = test_app();
        let tab_id = open_connected_vnc_tab(&mut app);
        let event = RemoteEvent::Resize {
            width: 2,
            height: 1,
        };
        let _ = app.handle_bridge_event(BridgeEvent::Remote { tab_id, event });
        let _ = app.update(Message::RemoteTick);
        assert!(!app.remote_tabs[0].needs_tick());

        // Pixels right after an upload wait for a tick, then it is quiet again.
        let rect = gema_remote::Rect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        };
        let events = vec![RemoteEvent::Frame {
            rect,
            rgba: vec![7; 4],
        }];
        app.remote_tabs[0].last_upload = Some(Instant::now());
        let more = events.clone();
        let _ = app.handle_bridge_event(BridgeEvent::RemotePixels { tab_id, events });
        assert!(app.remote_tabs[0].needs_tick());
        app.remote_tabs[0].last_upload = None;
        let _ = app.update(Message::RemoteTick);
        assert!(!app.remote_tabs[0].needs_tick());

        // On a quiet screen they are shown at once, without waiting for a tick.
        app.remote_tabs[0].last_upload = None;
        let events = more;
        let _ = app.handle_bridge_event(BridgeEvent::RemotePixels { tab_id, events });
        assert!(app.remote_tabs[0].last_upload.is_some());
        assert!(!app.remote_tabs[0].needs_tick());

        // Input held for the clipboard is released by a tick.
        app.remote_tabs[0].held_input = Some((Instant::now(), Vec::new()));
        assert!(app.remote_tabs[0].needs_tick());
        app.remote_tabs[0].held_input = None;

        // Fitting ticks until the server was asked, and no longer if it declines.
        let _ = app.update(Message::RemoteFitToWindow(tab_id, true));
        let _ = app.update(Message::RemoteViewport(tab_id, 900, 700));
        assert!(app.remote_tabs[0].needs_tick());
        let start = Instant::now();
        assert_eq!(app.remote_tabs[0].fit_request(start), None);
        assert!(app.remote_tabs[0].needs_tick());
        let asked = app.remote_tabs[0].fit_request(start + FIT_DEBOUNCE);
        assert_eq!(asked, Some((900, 700)));
        assert!(!app.remote_tabs[0].needs_tick());
    }

    #[test]
    fn reconnect_replaces_the_input_channel_so_the_old_session_ends() {
        let mut app = test_app();
        let id = save_vnc(&mut app, "desk", "127.0.0.1");
        let _ = app.update(Message::OpenRemoteDesktop(id));
        let tab_id = app.remote_tabs[0].id;

        let (probe_tx, mut probe_rx) = tokio::sync::mpsc::unbounded_channel();
        app.remote_tabs[0].input_tx = probe_tx;
        fail_remote_tab(&mut app, tab_id, "gone");
        let _ = app.update(Message::ReconnectRemote(tab_id));

        // The old sender was dropped: its receiving task would stop.
        assert!(matches!(
            probe_rx.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Disconnected)
        ));
    }

    fn open_connected_vnc_tab(app: &mut GemaApp) -> u64 {
        let id = save_vnc(app, "clip", "127.0.0.1");
        let _ = app.update(Message::OpenRemoteDesktop(id));
        let ActiveTab::Remote(tab_id) = app.active_tab else {
            panic!("expected remote tab, got {:?}", app.active_tab);
        };
        // Connected, and clicked so that it has the keyboard.
        app.remote_tabs[0].status = RemoteStatus::Connected;
        let click = RemoteInput::Pointer {
            x: 0,
            y: 0,
            buttons: 1,
        };
        let _ = app.update(Message::RemoteInput(tab_id, vec![click]));
        tab_id
    }

    #[test]
    fn remote_clipboard_is_ignored_until_sync_is_switched_on() {
        let mut app = test_app();
        let tab_id = open_connected_vnc_tab(&mut app);
        assert!(
            !app.remote_tabs[0].clipboard_sync,
            "sync must default to off"
        );
        assert_eq!(app.remote_tabs[0].accept_remote_clipboard("secret"), None);

        let _ = app.update(Message::RemoteClipboardSync(tab_id, true));
        assert!(app.remote_tabs[0].clipboard_sync);
        assert_eq!(
            app.remote_tabs[0].accept_remote_clipboard("a\x1b[0mb"),
            Some("a[0mb".to_string())
        );
        // The same text again is an echo, not a new copy.
        assert_eq!(
            app.remote_tabs[0].accept_remote_clipboard("a\x1b[0mb"),
            None
        );

        let _ = app.update(Message::RemoteClipboardSync(tab_id, false));
        assert_eq!(app.remote_tabs[0].accept_remote_clipboard("later"), None);
    }

    #[test]
    fn local_clipboard_goes_to_the_remote_only_when_sync_is_on_and_text_is_new() {
        let mut app = test_app();
        let tab_id = open_connected_vnc_tab(&mut app);
        let (probe_tx, mut probe_rx) = tokio::sync::mpsc::unbounded_channel();
        app.remote_tabs[0].input_tx = probe_tx;

        // Off: nothing is sent.
        let _ = app.update(Message::RemoteClipboardLocal(tab_id, Some("one".into())));
        assert!(probe_rx.try_recv().is_err());

        let _ = app.update(Message::RemoteClipboardSync(tab_id, true));
        let _ = app.update(Message::RemoteClipboardLocal(tab_id, Some("one".into())));
        assert!(matches!(
            probe_rx.try_recv(),
            Ok(RemoteInput::Clipboard(t)) if t == "one"
        ));
        // Unchanged text is not resent.
        let _ = app.update(Message::RemoteClipboardLocal(tab_id, Some("one".into())));
        assert!(probe_rx.try_recv().is_err());
        // Text that just came from the remote is not bounced back.
        assert_eq!(
            app.remote_tabs[0].accept_remote_clipboard("from remote"),
            Some("from remote".to_string())
        );
        let _ = app.update(Message::RemoteClipboardLocal(
            tab_id,
            Some("from remote".into()),
        ));
        assert!(probe_rx.try_recv().is_err());
        // An unreadable clipboard is ignored.
        let _ = app.update(Message::RemoteClipboardLocal(tab_id, None));
        assert!(probe_rx.try_recv().is_err());
    }

    #[test]
    fn paste_shortcut_waits_for_the_clipboard_and_keeps_its_order() {
        let mut app = test_app();
        let tab_id = open_connected_vnc_tab(&mut app);
        let (probe_tx, mut probe_rx) = tokio::sync::mpsc::unbounded_channel();
        app.remote_tabs[0].input_tx = probe_tx;
        let _ = app.update(Message::RemoteClipboardSync(tab_id, true));
        let key = |keysym| RemoteInput::Key { keysym, down: true };

        let _ = app.update(Message::RemoteInput(tab_id, vec![key(0xffe3)]));
        let _ = app.update(Message::RemoteInput(tab_id, vec![key(0x76)]));
        assert!(probe_rx.try_recv().is_err(), "keys wait for the clipboard");
        let _ = app.update(Message::RemoteClipboardLocal(tab_id, Some("one".into())));
        assert!(matches!(probe_rx.try_recv(), Ok(RemoteInput::Clipboard(t)) if t == "one"));
        for expected in [0xffe3, 0x76] {
            assert!(matches!(
                probe_rx.try_recv(),
                Ok(RemoteInput::Key { keysym, down: true }) if keysym == expected
            ));
        }

        // A clipboard that never answers cannot block the keyboard for long.
        let _ = app.update(Message::RemoteInput(tab_id, vec![key(0xffe3)]));
        let _ = app.update(Message::RemoteTick);
        assert!(probe_rx.try_recv().is_err());
        if let Some((since, _)) = &mut app.remote_tabs[0].held_input {
            *since -= CLIPBOARD_HOLD;
        }
        let _ = app.update(Message::RemoteTick);
        assert!(matches!(
            probe_rx.try_recv(),
            Ok(RemoteInput::Key { keysym: 0xffe3, .. })
        ));
    }

    #[test]
    fn local_clipboard_that_vnc_cannot_carry_is_skipped_with_a_toast() {
        let mut app = test_app();
        let tab_id = open_connected_vnc_tab(&mut app);
        let (probe_tx, mut probe_rx) = tokio::sync::mpsc::unbounded_channel();
        app.remote_tabs[0].input_tx = probe_tx;
        let _ = app.update(Message::RemoteClipboardSync(tab_id, true));

        let _ = app.update(Message::RemoteClipboardLocal(tab_id, Some("日本語".into())));
        assert!(probe_rx.try_recv().is_err());
        assert!(app.toasts.iter().any(|t| t.text.contains("Latin-1")));
    }

    #[test]
    fn large_desktops_upload_their_image_less_often() {
        assert_eq!(
            upload_interval(1280 * 720),
            std::time::Duration::from_millis(33)
        );
        assert!(upload_interval(1920 * 1080) <= upload_interval(3840 * 2160));
        assert!(upload_interval(3840 * 2160) > std::time::Duration::from_millis(33));
        assert!(upload_interval(8192 * 8192) <= std::time::Duration::from_millis(250));
    }

    #[test]
    fn image_refresh_is_throttled_but_never_lost() {
        use std::time::{Duration, Instant};
        let mut app = test_app();
        let tab_id = open_connected_vnc_tab(&mut app);
        let _ = app.handle_bridge_event(BridgeEvent::Remote {
            tab_id,
            event: RemoteEvent::Resize {
                width: 2,
                height: 1,
            },
        });
        let t0 = Instant::now();
        let tab = &mut app.remote_tabs[0];
        assert!(tab.refresh_image_at(t0), "first upload is immediate");
        tab.dirty = true;
        assert!(!tab.refresh_image_at(t0 + Duration::from_millis(1)));
        assert!(tab.dirty, "a skipped upload stays pending");
        assert!(tab.refresh_image_at(t0 + Duration::from_millis(500)));
        assert!(!tab.dirty);
    }

    #[test]
    fn fit_to_window_waits_for_a_steady_size_then_asks_once() {
        use std::time::{Duration, Instant};
        let mut app = test_app();
        let tab_id = open_connected_vnc_tab(&mut app);
        let _ = app.handle_bridge_event(BridgeEvent::Remote {
            tab_id,
            event: RemoteEvent::Resize {
                width: 80,
                height: 60,
            },
        });
        let t0 = Instant::now();
        let tab = &mut app.remote_tabs[0];

        // Off by default: the window size is recorded but never requested.
        tab.viewport = (400, 300);
        assert_eq!(tab.fit_request(t0), None);
        assert!(!tab.fit_to_window);

        tab.fit_to_window = true;
        assert_eq!(
            tab.fit_request(t0),
            None,
            "first sighting only starts the timer"
        );
        assert_eq!(tab.fit_request(t0 + FIT_DEBOUNCE / 2), None);
        // The window moved again: the wait starts over for the new size.
        tab.viewport = (500, 300);
        assert_eq!(tab.fit_request(t0 + FIT_DEBOUNCE), None);
        assert_eq!(
            tab.fit_request(t0 + FIT_DEBOUNCE * 2 + Duration::from_millis(1)),
            Some((500, 300))
        );
        // Asked once; a denied request is not retried in a loop.
        assert_eq!(tab.fit_request(t0 + FIT_DEBOUNCE * 10), None);
        // A new window size is asked for again.
        tab.viewport = (640, 480);
        assert_eq!(tab.fit_request(t0 + FIT_DEBOUNCE * 11), None);
        assert_eq!(tab.fit_request(t0 + FIT_DEBOUNCE * 13), Some((640, 480)));
    }

    #[test]
    fn fit_to_window_skips_a_window_that_already_matches_or_a_tab_that_is_not_connected() {
        use std::time::Instant;
        let mut app = test_app();
        let tab_id = open_connected_vnc_tab(&mut app);
        let t0 = Instant::now();
        app.remote_tabs[0].fit_to_window = true;
        app.remote_tabs[0].viewport = (80, 60);
        // Still connecting: nothing to resize yet.
        assert_eq!(app.remote_tabs[0].fit_request(t0 + FIT_DEBOUNCE * 5), None);

        let _ = app.handle_bridge_event(BridgeEvent::Remote {
            tab_id,
            event: RemoteEvent::Resize {
                width: 80,
                height: 60,
            },
        });
        // Same size as the remote desktop: no request.
        assert_eq!(app.remote_tabs[0].fit_request(t0), None);
        assert_eq!(app.remote_tabs[0].fit_request(t0 + FIT_DEBOUNCE * 5), None);
    }

    #[test]
    fn fit_to_window_messages_send_a_resize_to_the_session() {
        use std::time::{Duration, Instant};
        let mut app = test_app();
        let tab_id = open_connected_vnc_tab(&mut app);
        let _ = app.handle_bridge_event(BridgeEvent::Remote {
            tab_id,
            event: RemoteEvent::Resize {
                width: 80,
                height: 60,
            },
        });
        let (probe_tx, mut probe_rx) = tokio::sync::mpsc::unbounded_channel();
        app.remote_tabs[0].input_tx = probe_tx;

        let _ = app.update(Message::RemoteViewport(tab_id, 800, 600));
        assert_eq!(app.remote_tabs[0].viewport, (800, 600));
        let _ = app.update(Message::RemoteFitToWindow(tab_id, true));
        assert!(app.remote_tabs[0].fit_to_window);
        let _ = app.update(Message::RemoteTick);
        assert!(probe_rx.try_recv().is_err(), "must wait for a steady size");

        // Pretend the size has been steady for a while.
        app.remote_tabs[0].pending_fit = Some((
            (800, 600),
            Instant::now() - FIT_DEBOUNCE - Duration::from_millis(5),
        ));
        let _ = app.update(Message::RemoteTick);
        assert!(matches!(
            probe_rx.try_recv(),
            Ok(RemoteInput::Resize {
                width: 800,
                height: 600
            })
        ));
        assert!(probe_rx.try_recv().is_err());

        // Reconnecting forgets the old request, so the window is applied again.
        app.remote_tabs[0].status = RemoteStatus::Failed("x".into());
        let _ = app.update(Message::ReconnectRemote(tab_id));
        assert!(
            app.remote_tabs[0].fit_to_window,
            "the choice survives reconnect"
        );
        assert_eq!(app.remote_tabs[0].last_fit_request, None);
    }

    #[test]
    fn only_ended_sessions_offer_reconnect() {
        assert!(!RemoteStatus::Connecting.can_reconnect());
        assert!(!RemoteStatus::Connected.can_reconnect());
        assert!(RemoteStatus::Failed("x".into()).can_reconnect());
        assert!(RemoteStatus::Disconnected.can_reconnect());
    }

    #[test]
    fn reconnect_is_ignored_while_the_session_is_live() {
        let mut app = test_app();
        let id = save_vnc(&mut app, "desk", "127.0.0.1");
        let _ = app.update(Message::OpenRemoteDesktop(id));
        let tab_id = app.remote_tabs[0].id;
        let _ = app.handle_bridge_event(BridgeEvent::Remote {
            tab_id,
            event: RemoteEvent::Resize {
                width: 2,
                height: 2,
            },
        });
        let (probe_tx, mut probe_rx) = tokio::sync::mpsc::unbounded_channel();
        app.remote_tabs[0].input_tx = probe_tx;

        let _ = app.update(Message::ReconnectRemote(tab_id));

        assert!(matches!(app.remote_tabs[0].status, RemoteStatus::Connected));
        assert_eq!(app.remote_tabs[0].framebuffer.width(), 2);
        // The live channel was not swapped out.
        assert!(matches!(
            probe_rx.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ));
    }

    #[test]
    fn reconnect_keeps_the_failure_when_the_connection_was_removed() {
        let mut app = test_app();
        let id = save_vnc(&mut app, "desk", "127.0.0.1");
        let _ = app.update(Message::OpenRemoteDesktop(id.clone()));
        let tab_id = app.remote_tabs[0].id;
        fail_remote_tab(&mut app, tab_id, "reset");
        let _ = app.update(Message::DeleteRemoteDesktop(id));
        app.toasts.clear();

        let _ = app.update(Message::ReconnectRemote(tab_id));

        assert!(matches!(app.remote_tabs[0].status, RemoteStatus::Failed(_)));
        assert!(app
            .toasts
            .iter()
            .any(|t| t.text.contains("no longer exists")));
    }

    #[test]
    fn remote_desktop_through_an_ssh_host_defaults_to_that_machine_and_skips_the_warning() {
        let mut app = test_app();
        let host = save_ssh_host(&mut app, "gateway", "203.0.113.9");
        let id = save_remote(
            &mut app,
            "tunnelled",
            vec![RemoteDraftChange::ViaHost(Some(host.clone()))],
        );
        assert_eq!(app.remote_desktops[0].address, "127.0.0.1");
        assert_eq!(app.remote_desktops[0].via_host_id, Some(host));

        // Another machine behind the SSH host.
        let _ = app.update(Message::OpenEditRemoteDesktopDrawer(id.clone()));
        let _ = app.update(remote(RemoteDraftChange::Address("10.1.0.7".to_string())));
        let _ = app.update(Message::SaveRemoteDesktopDraft);

        app.toasts.clear();
        let _ = app.update(Message::OpenRemoteDesktop(id));
        assert_eq!(app.remote_tabs.len(), 1);
        assert!(!app.toasts.iter().any(|t| t.text.contains("not encrypted")));
    }

    #[test]
    fn a_deleted_ssh_host_stops_the_connection_instead_of_going_direct() {
        let mut app = test_app();
        let host = save_ssh_host(&mut app, "gateway", "203.0.113.9");
        let id = save_remote(
            &mut app,
            "tunnelled",
            vec![
                RemoteDraftChange::Address("10.1.0.7".to_string()),
                RemoteDraftChange::ViaHost(Some(host.clone())),
            ],
        );
        let _ = app.update(Message::DeleteHost(host));
        app.toasts.clear();

        let _ = app.update(Message::OpenRemoteDesktop(id));

        assert!(app.remote_tabs.is_empty());
        assert!(app.toasts.iter().any(|t| t.text.contains("SSH host")));
    }

    #[test]
    fn direct_vnc_warns_about_encryption_except_on_loopback() {
        let mut app = test_app();
        let local = save_vnc(&mut app, "local", "127.0.0.1");
        let _ = app.update(Message::OpenRemoteDesktop(local));
        assert_eq!(app.remote_tabs.len(), 1);
        assert!(!app.toasts.iter().any(|t| t.text.contains("not encrypted")));

        let lan = save_vnc(&mut app, "lan", "10.0.0.1");
        let _ = app.update(Message::OpenRemoteDesktop(lan));
        assert!(app.toasts.iter().any(|t| t.text.contains("not encrypted")));

        assert!(is_loopback_host("localhost"));
        assert!(is_loopback_host("::1"));
        assert!(is_loopback_host("[::1]"));
        assert!(!is_loopback_host("10.0.0.1"));
        assert!(!is_loopback_host("localhost.example.com"));
    }

    #[test]
    fn host_persists_telnet_and_backspace_settings() {
        let mut app = test_app();

        let _ = app.update(Message::OpenNewHostDrawer);
        let _ = app.update(Message::HostDraftLabel("core-switch".to_string()));
        let _ = app.update(Message::HostDraftAddress("10.10.0.1".to_string()));
        let _ = app.update(Message::HostDraftBackspace(BackspaceMode::CtrlH));
        let _ = app.update(Message::HostDraftTelnetEnabled(true));
        let _ = app.update(Message::HostDraftTelnetPort("2323".to_string()));
        let _ = app.update(Message::HostDraftTelnetUsername("netadmin".to_string()));
        let _ = app.update(Message::HostDraftTelnetPassword("switch-pass".to_string()));
        let _ = app.update(Message::SaveHostDraft);

        assert!(app.drawer.is_none());
        let saved = app
            .hosts
            .iter()
            .find(|h| h.label == "core-switch")
            .expect("saved telnet host");
        assert_eq!(saved.backspace, BackspaceMode::CtrlH);
        assert!(saved.telnet_enabled);
        assert_eq!(saved.telnet_port, Some(2323));
        assert_eq!(saved.telnet_username.as_deref(), Some("netadmin"));
        assert!(saved.has_telnet_password);

        let (_, secrets) = app
            .store
            .resolve_host_credentials(&saved.id)
            .expect("resolve credentials");
        assert_eq!(
            secrets.telnet_password.as_ref().map(|s| s.as_str()),
            Some("switch-pass")
        );

        let (cfg, proxy) = app
            .build_saved_host_telnet_config(&saved.id, TermSize::default())
            .expect("build telnet config");
        assert!(proxy.is_none());
        assert_eq!(cfg.port, 2323);
        assert_eq!(cfg.username.as_deref(), Some("netadmin"));
        assert_eq!(
            cfg.password.as_ref().map(|s| s.as_str()),
            Some("switch-pass")
        );

        let _ = app.update(Message::OpenEditHostDrawer(saved.id.clone()));
        assert!(matches!(
            &app.drawer,
            Some(DrawerState::Host(d))
                if d.backspace == BackspaceMode::CtrlH
                    && d.telnet_enabled
                    && d.telnet_port == "2323"
                    && d.has_existing_telnet_password
        ));
    }

    #[tokio::test]
    async fn serial_drawer_validates_config_and_opens_tab() {
        let mut app = test_app();

        let _ = app.update(Message::OpenSerialDrawer);
        let _ = app.update(Message::SerialDraftPath(String::new()));
        let _ = app.update(Message::ConnectSerialDraft);
        assert!(
            matches!(&app.drawer, Some(DrawerState::Serial(d)) if d.error.is_some()),
            "empty serial path must produce validation error"
        );
        assert!(app.sessions.is_empty());

        let _ = app.update(Message::SerialDraftPath("/dev/ttyUSB99".to_string()));
        let _ = app.update(Message::SerialDraftBaudRate("99".to_string()));
        let _ = app.update(Message::ConnectSerialDraft);
        assert!(
            matches!(&app.drawer, Some(DrawerState::Serial(d)) if d.error.is_some()),
            "invalid baud rate must produce validation error"
        );
        assert!(app.sessions.is_empty());

        let _ = app.update(Message::SerialDraftBaudRate("115200".to_string()));
        let _ = app.update(Message::SerialDraftDataBits(SerialDataBits::Seven));
        let _ = app.update(Message::SerialDraftParity(SerialParity::Even));
        let _ = app.update(Message::ConnectSerialDraft);
        assert!(app.drawer.is_none());
        assert_eq!(app.sessions.len(), 1);
        let tab = &app.sessions[0];
        let pane = tab.panes.get(tab.focused_pane).expect("focused pane");
        assert!(matches!(
            &pane.target,
            SessionTarget::Serial(cfg)
                if cfg.path == "/dev/ttyUSB99"
                    && cfg.baud_rate == 115_200
                    && cfg.data_bits == SerialDataBits::Seven
                    && cfg.parity == SerialParity::Even
        ));
    }

    #[tokio::test]
    async fn quick_connect_routes_telnet_to_session_tab() {
        let mut app = test_app();

        let _ = app.update(Message::SearchChanged(
            "telnet://127.0.0.1:2323".to_string(),
        ));
        let _ = app.update(Message::QuickConnectSubmit);

        assert_eq!(app.sessions.len(), 1);
        let tab = &app.sessions[0];
        assert_eq!(app.active_tab, ActiveTab::Session(tab.id));
        let pane = tab.panes.get(tab.focused_pane).expect("focused pane");
        assert!(matches!(
            &pane.target,
            SessionTarget::QuickTelnet {
                host,
                port: 2323,
                username: None
            } if host == "127.0.0.1"
        ));
    }

    #[test]
    fn host_persists_proxy_mosh_and_agent_forwarding_settings() {
        let mut app = test_app();

        // Enabling proxy without a host fails validation cleanly.
        let _ = app.update(Message::OpenNewHostDrawer);
        let _ = app.update(Message::HostDraftLabel("mosh-proxy-box".to_string()));
        let _ = app.update(Message::HostDraftAddress("10.20.30.40".to_string()));
        let _ = app.update(Message::HostDraftAgentForwarding(true));
        let _ = app.update(Message::HostDraftTelnetEnabled(true));
        let _ = app.update(Message::HostDraftMoshEnabled(true));
        let _ = app.update(Message::HostDraftProxyType(Some(ProxyType::Socks5)));
        let _ = app.update(Message::SaveHostDraft);
        assert!(matches!(
            &app.drawer,
            Some(DrawerState::Host(d)) if d.error.is_some() && d.mosh_enabled && !d.telnet_enabled
        ));

        let _ = app.update(Message::HostDraftProxyHost("127.0.0.1".to_string()));
        let _ = app.update(Message::HostDraftProxyPort("1080".to_string()));
        let _ = app.update(Message::HostDraftProxyUsername("socks".to_string()));
        let _ = app.update(Message::HostDraftProxyPassword("s3cr3t".to_string()));
        let _ = app.update(Message::SaveHostDraft);
        assert!(app.drawer.is_none());

        let saved = app
            .hosts
            .iter()
            .find(|h| h.label == "mosh-proxy-box")
            .expect("saved host");
        assert!(saved.agent_forwarding);
        assert!(saved.mosh_enabled);
        assert!(!saved.telnet_enabled);
        assert_eq!(saved.proxy_type, Some(ProxyType::Socks5));
        assert_eq!(saved.proxy_host.as_deref(), Some("127.0.0.1"));
        assert_eq!(saved.proxy_port, Some(1080));
        assert_eq!(saved.proxy_username.as_deref(), Some("socks"));
        assert!(saved.has_proxy_password);

        let (conn, secrets) = app
            .store
            .resolve_host_credentials(&saved.id)
            .expect("resolve host");
        let proxy_cfg = ProxyConfig::from_resolved(&conn, &secrets, 15).expect("proxy config");
        assert_eq!(proxy_cfg.proxy_type, ProxyType::Socks5);
        assert_eq!(proxy_cfg.port, 1080);
        assert_eq!(
            proxy_cfg.password.as_ref().map(|p| p.as_str()),
            Some("s3cr3t")
        );

        let _ = app.update(Message::OpenEditHostDrawer(saved.id.clone()));
        assert!(matches!(
            &app.drawer,
            Some(DrawerState::Host(d))
                if d.agent_forwarding
                    && d.mosh_enabled
                    && d.proxy_type == Some(ProxyType::Socks5)
                    && d.proxy_port == "1080"
                    && d.has_existing_proxy_password
        ));
    }

    #[tokio::test]
    async fn quick_connect_routes_mosh_to_session_tab() {
        let mut app = test_app();

        let _ = app.update(Message::SearchChanged("mosh ops@127.0.0.1".to_string()));
        let _ = app.update(Message::QuickConnectSubmit);

        assert_eq!(app.sessions.len(), 1);
        let tab = &app.sessions[0];
        assert_eq!(app.active_tab, ActiveTab::Session(tab.id));
        let pane = tab.panes.get(tab.focused_pane).expect("focused pane");
        assert!(matches!(
            &pane.target,
            SessionTarget::QuickMosh {
                host,
                port: 22,
                username: Some(u),
            } if host == "127.0.0.1" && u == "ops"
        ));
    }

    #[test]
    fn notes_master_detail_crud_filter_and_markdown_preview_workflow() {
        let mut app = test_app();

        let _ = app.update(Message::OpenNewHostDrawer);
        let _ = app.update(Message::HostDraftLabel("db-primary".to_string()));
        let _ = app.update(Message::HostDraftAddress("10.0.2.20".to_string()));
        let _ = app.update(Message::SaveHostDraft);
        let host_id = app.hosts[0].id.clone();

        let _ = app.update(Message::NotesNew);
        let _ = app.update(Message::NotesTitleChanged("Failover Runbook".to_string()));
        let _ = app.update(Message::NotesHostChanged(Some(host_id.clone())));
        let _ = app.update(Message::NotesTagsChanged("postgres, runbook".to_string()));
        let _ = app.update(Message::NotesEditorAction(text_editor::Action::Edit(
            text_editor::Edit::Paste(Arc::new(
                "# Failover Steps\n\nRun `pg_ctl promote` on primary.".to_string(),
            )),
        )));

        assert!(app.notes_ui.dirty);
        assert!(!app.notes_ui.preview_items.is_empty());

        let _ = app.update(Message::NotesSave);
        assert!(!app.notes_ui.dirty);
        assert_eq!(app.notes.len(), 1);
        let note_id = app.notes[0].id.clone();
        assert_eq!(app.notes[0].host_id.as_deref(), Some(host_id.as_str()));
        assert_eq!(app.notes[0].tags, vec!["postgres", "runbook"]);

        let _ = app.update(Message::NotesSearchChanged("pg_ctl".to_string()));
        assert_eq!(app.filtered_notes().len(), 1);
        let _ = app.update(Message::NotesSearchChanged("no-such-match".to_string()));
        assert!(app.filtered_notes().is_empty());
        let _ = app.update(Message::NotesSearchChanged(String::new()));

        let _ = app.update(Message::NotesNew);
        assert!(app.notes_ui.selected_id.is_none());
        let _ = app.update(Message::NotesSelect(note_id.clone()));
        assert_eq!(app.notes_ui.selected_id.as_deref(), Some(note_id.as_str()));
        assert_eq!(app.notes_ui.title, "Failover Runbook");

        let _ = app.update(Message::NotesDelete(note_id));
        assert!(app.notes.is_empty());
        assert!(app.notes_ui.selected_id.is_none());
    }

    #[test]
    fn session_logs_record_view_strip_ansi_pin_export_and_delete_workflow() {
        let dir = tempfile::tempdir().expect("tempdir");
        let logs_dir = dir.path().join("logs").join("sessions");
        let export_file = dir.path().join("clean-transcript.txt");

        let mut app = test_app();
        app.set_logs_dir(logs_dir.clone());

        let pane_id = 101;
        let tab_id = 55;
        let pane = PaneSession::new(
            pane_id,
            "prod-web".to_string(),
            SessionTarget::QuickSsh {
                host: "prod.example.com".to_string(),
                port: 22,
                username: Some("deploy".to_string()),
            },
            PaneStatus::Connected,
        );
        let (panes, focused_pane) = pane_grid::State::new(pane);
        app.sessions.push(SessionTab {
            id: tab_id,
            title: "prod-web".to_string(),
            custom_title: None,
            owner_window: None,
            panes,
            focused_pane,
        });

        let (cmd_tx, _cmd_rx) = mpsc::unbounded_channel();
        let _ = app.update(Message::Bridge(BridgeEvent::Connected {
            tab_id,
            pane_id,
            cmd_tx,
        }));
        let _ = app.update(Message::Bridge(BridgeEvent::Output {
            tab_id,
            pane_id,
            bytes: b"\x1b[32mdeploy@prod\x1b[0m:~$ uname -a\r\nLinux prod 6.8\r\n".to_vec(),
        }));
        let _ = app.update(Message::Bridge(BridgeEvent::Exited {
            tab_id,
            pane_id,
            code: Some(0),
        }));

        assert_eq!(app.session_logs.len(), 1);
        let log = app.session_logs[0].clone();
        assert!(log.ended_at.is_some());
        assert!(log.byte_count > 0);

        gema_fs::assert_private(&logs_dir);
        gema_fs::assert_private(Path::new(&log.file_path));

        let _ = app.update(Message::LogsSelect(log.id.clone()));
        assert!(app.logs_ui.raw_content.contains("\x1b[32m"));
        assert!(!app.logs_ui.clean_content.contains('\x1b'));
        assert!(app
            .logs_ui
            .clean_content
            .contains("deploy@prod:~$ uname -a"));

        let _ = app.update(Message::LogsToggleSaved(log.id.clone()));
        assert!(app.session_logs[0].saved);

        let _ = app.update(Message::LogsExportPathChanged(
            export_file.to_string_lossy().to_string(),
        ));
        let _ = app.update(Message::LogsExportSelected);
        let exported = fs::read_to_string(&export_file).expect("exported txt");
        assert!(!exported.contains('\x1b'));
        assert!(exported.contains("deploy@prod:~$ uname -a"));

        gema_fs::assert_private(&export_file);

        // Pinned log must survive ClearUnsaved.
        let _ = app.update(Message::LogsClearUnsaved);
        assert_eq!(app.session_logs.len(), 1);

        // Unpin then delete removes DB entry and disk file.
        let _ = app.update(Message::LogsToggleSaved(log.id.clone()));
        let _ = app.update(Message::LogsDelete(log.id));
        assert!(app.session_logs.is_empty());
        assert!(!Path::new(&log.file_path).exists());
    }

    #[test]
    fn broadcast_input_dispatches_to_current_tab_and_all_tabs() {
        let mut app = test_app();

        // Tab 1 with two panes
        let (tx1, mut rx1) = mpsc::unbounded_channel();
        let (tx2, mut rx2) = mpsc::unbounded_channel();
        let mut pane1 =
            PaneSession::new(1, "p1".into(), SessionTarget::Local, PaneStatus::Connected);
        pane1.cmd_tx = Some(tx1);
        let mut pane2 =
            PaneSession::new(2, "p2".into(), SessionTarget::Local, PaneStatus::Connected);
        pane2.cmd_tx = Some(tx2);
        let (mut panes1, p1_handle) = pane_grid::State::new(pane1);
        let (p2_handle, _) = panes1
            .split(Axis::Vertical, p1_handle, pane2)
            .expect("split");
        let _ = p2_handle;
        app.sessions.push(SessionTab {
            id: 1,
            title: "Tab 1".into(),
            custom_title: None,
            owner_window: None,
            panes: panes1,
            focused_pane: p1_handle,
        });

        // Tab 2 with one pane
        let (tx3, mut rx3) = mpsc::unbounded_channel();
        let mut pane3 =
            PaneSession::new(3, "p3".into(), SessionTarget::Local, PaneStatus::Connected);
        pane3.cmd_tx = Some(tx3);
        let (panes2, p3_handle) = pane_grid::State::new(pane3);
        app.sessions.push(SessionTab {
            id: 2,
            title: "Tab 2".into(),
            custom_title: None,
            owner_window: None,
            panes: panes2,
            focused_pane: p3_handle,
        });
        app.active_tab = ActiveTab::Session(1);

        // Disabled -> only source pane receives input
        let _ = app.update(Message::Terminal(
            1,
            TerminalMessage::Input(p1_handle, b"ls".to_vec()),
        ));
        assert!(matches!(rx1.try_recv(), Ok(SessionCommand::Write(b)) if b == b"ls"));
        assert!(rx2.try_recv().is_err());
        assert!(rx3.try_recv().is_err());

        // Enable Broadcast (CurrentTab) -> Tab 1 panes receive input, Tab 2 stays silent
        let _ = app.update(Message::SetBroadcastEnabled(true));
        let _ = app.update(Message::SetBroadcastScope(BroadcastScope::CurrentTab));
        assert_eq!(app.broadcast_target_count(1), 2);
        let _ = app.update(Message::Terminal(
            1,
            TerminalMessage::Input(p1_handle, b"pwd".to_vec()),
        ));
        assert!(matches!(rx1.try_recv(), Ok(SessionCommand::Write(b)) if b == b"pwd"));
        assert!(matches!(rx2.try_recv(), Ok(SessionCommand::Write(b)) if b == b"pwd"));
        assert!(rx3.try_recv().is_err());

        // Switch scope -> AllTabs -> all 3 panes receive input
        let _ = app.update(Message::SetBroadcastScope(BroadcastScope::AllTabs));
        assert_eq!(app.broadcast_target_count(1), 3);
        let _ = app.update(Message::Terminal(
            1,
            TerminalMessage::Input(p1_handle, b"uptime\r".to_vec()),
        ));
        assert!(matches!(rx1.try_recv(), Ok(SessionCommand::Write(b)) if b == b"uptime\r"));
        assert!(matches!(rx2.try_recv(), Ok(SessionCommand::Write(b)) if b == b"uptime\r"));
        assert!(matches!(rx3.try_recv(), Ok(SessionCommand::Write(b)) if b == b"uptime\r"));

        // Toggle off via the global Ctrl+Shift+B (macOS: Cmd+Shift+B) shortcut
        let primary = if cfg!(target_os = "macos") {
            keyboard::Modifiers::LOGO
        } else {
            keyboard::Modifiers::CTRL
        };
        let _ = app.update(Message::GlobalKeyPressed(
            keyboard::Key::Character("b".into()),
            primary | keyboard::Modifiers::SHIFT,
        ));
        assert!(!app.broadcast.enabled);
    }

    fn press_settings_shortcut(app: &mut GemaApp) {
        let primary = if cfg!(target_os = "macos") {
            keyboard::Modifiers::LOGO
        } else {
            keyboard::Modifiers::CTRL
        };
        let comma = keyboard::Key::Character(",".into());
        let _ = app.update(Message::GlobalKeyPressed(comma, primary));
    }

    #[test]
    fn settings_shortcut_opens_settings() {
        let mut app = test_app();
        assert_ne!(app.active_tab, ActiveTab::Settings);
        press_settings_shortcut(&mut app);
        assert_eq!(app.active_tab, ActiveTab::Settings);

        // The command palette would cover the page.
        let _ = app.update(Message::ActivateTab(ActiveTab::Vaults));
        app.command_palette.open = true;
        press_settings_shortcut(&mut app);
        assert_eq!(app.active_tab, ActiveTab::Settings);
        assert!(!app.command_palette.open);
    }

    #[test]
    fn settings_shortcut_belongs_to_the_remote_computer_while_it_has_the_keyboard() {
        let mut app = test_app();
        let id = save_vnc(&mut app, "desk", "127.0.0.1");
        let _ = app.update(Message::OpenRemoteDesktop(id));
        app.remote_tabs[0].status = RemoteStatus::Connected;
        let remote = app.active_tab;
        app.terminal_keyboard_focused = true; // As after a click on the picture.
        assert!(app.remote_receives_keyboard());
        press_settings_shortcut(&mut app);
        assert_eq!(app.active_tab, remote);

        app.vault_switcher_open = true;
        press_settings_shortcut(&mut app);
        assert_eq!(app.active_tab, ActiveTab::Settings);
    }

    /// Presses keys in the real interface of a window and handles what comes out.
    fn press_in_window(
        app: &mut GemaApp,
        win_id: window::Id,
        (key, code, modifiers): (&str, keyboard::key::Code, keyboard::Modifiers),
        repeat: bool,
    ) -> Vec<Message> {
        let key: keyboard::Key = match key {
            "Tab" => keyboard::Key::Named(keyboard::key::Named::Tab),
            ch => keyboard::Key::Character(ch.into()),
        };
        let text = match &key {
            keyboard::Key::Character(ch) => Some(ch.clone()),
            _ => None,
        };
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            [1200.0, 800.0],
            app.view_window(win_id),
        );
        ui.simulate([iced::Event::Keyboard(keyboard::Event::KeyPressed {
            modified_key: key.clone(),
            key,
            physical_key: keyboard::key::Physical::Code(code),
            location: keyboard::Location::Standard,
            modifiers,
            text,
            repeat,
        })]);
        let messages: Vec<Message> = ui.into_messages().collect();
        for message in messages.clone() {
            let _ = app.update(message);
        }
        messages
    }

    type Press = (&'static str, keyboard::key::Code, keyboard::Modifiers);

    fn tab_key(shift: bool) -> Press {
        let shift = if shift {
            keyboard::Modifiers::SHIFT
        } else {
            keyboard::Modifiers::NONE
        };
        (
            "Tab",
            keyboard::key::Code::Tab,
            keyboard::Modifiers::CTRL | shift,
        )
    }

    fn letter_key(ch: &'static str, code: keyboard::key::Code) -> Press {
        let modifiers = if cfg!(target_os = "macos") {
            keyboard::Modifiers::LOGO
        } else {
            keyboard::Modifiers::CTRL | keyboard::Modifiers::SHIFT
        };
        (ch, code, modifiers)
    }

    fn close_key() -> Press {
        letter_key("w", keyboard::key::Code::KeyW)
    }

    fn new_terminal_key() -> Press {
        letter_key("t", keyboard::key::Code::KeyT)
    }

    fn ai_key() -> Press {
        let primary = if cfg!(target_os = "macos") {
            keyboard::Modifiers::LOGO
        } else {
            keyboard::Modifiers::CTRL
        };
        (
            "a",
            keyboard::key::Code::KeyA,
            primary | keyboard::Modifiers::ALT,
        )
    }

    fn digit_key(digit: usize) -> Press {
        use keyboard::key::Code;
        let (ch, code) = [
            ("1", Code::Digit1),
            ("2", Code::Digit2),
            ("3", Code::Digit3),
            ("4", Code::Digit4),
            ("5", Code::Digit5),
            ("6", Code::Digit6),
        ][digit - 1];
        let modifiers = if cfg!(target_os = "macos") {
            keyboard::Modifiers::LOGO
        } else {
            keyboard::Modifiers::ALT
        };
        (ch, code, modifiers)
    }

    fn push_session(app: &mut GemaApp, id: u64, owner_window: Option<window::Id>) {
        let pane = PaneSession::new(
            id,
            format!("tab {id}"),
            SessionTarget::Local,
            PaneStatus::Connected,
        );
        let (panes, focused_pane) = pane_grid::State::new(pane);
        app.sessions.push(SessionTab {
            id,
            title: format!("tab {id}"),
            custom_title: None,
            owner_window,
            panes,
            focused_pane,
        });
    }

    /// Workspace, SFTP, two terminals (1 and 2) and a log (3), with terminal 1 shown.
    fn app_with_tabs() -> (GemaApp, window::Id) {
        let mut app = test_app();
        let win = window::Id::unique();
        app.main_window_id = Some(win);
        push_session(&mut app, 1, None);
        push_session(&mut app, 2, None);
        app.open_log_tabs.push(OpenLogTab {
            id: 3,
            log_id: "log".to_string(),
            title: "log".to_string(),
        });
        app.next_tab_id = 10;
        app.next_pane_id = 10;
        let _ = app.update(Message::ActivateTab(ActiveTab::Session(1)));
        (app, win)
    }

    #[test]
    fn tab_shortcuts_follow_the_tab_bar_and_stay_out_of_the_shell() {
        let (mut app, win) = app_with_tabs();
        let bar = [
            ActiveTab::Vaults,
            ActiveTab::Sftp,
            ActiveTab::Session(1),
            ActiveTab::Session(2),
            ActiveTab::Log(3),
        ];
        for (i, tab) in bar.into_iter().enumerate() {
            let messages = press_in_window(&mut app, win, digit_key(i + 1), false);
            assert_eq!(app.active_tab, tab);
            assert!(
                matches!(messages[..], [Message::WindowShortcut(..)]),
                "{messages:?}"
            );
        }
        // There is no sixth tab.
        press_in_window(&mut app, win, digit_key(6), false);
        assert_eq!(app.active_tab, ActiveTab::Log(3));

        // Holding the keys walks on, and the ends of the bar meet.
        for tab in bar {
            press_in_window(&mut app, win, tab_key(false), true);
            assert_eq!(app.active_tab, tab);
        }
        for tab in bar.into_iter().rev().skip(1).chain([ActiveTab::Log(3)]) {
            press_in_window(&mut app, win, tab_key(true), false);
            assert_eq!(app.active_tab, tab);
        }
        // Settings have no number, but sit between SFTP and the first open tab.
        for (shift, tab) in [(false, ActiveTab::Session(1)), (true, ActiveTab::Sftp)] {
            let _ = app.update(Message::ActivateTab(ActiveTab::Settings));
            press_in_window(&mut app, win, tab_key(shift), false);
            assert_eq!(app.active_tab, tab);
        }
    }

    #[tokio::test]
    async fn close_shortcut_closes_the_pane_first_and_then_any_kind_of_tab() {
        let (mut app, win) = app_with_tabs();
        let pane = app.sessions[0].focused_pane;
        app.split_tab_with_target(1, pane, Axis::Vertical, None);
        assert_eq!(app.sessions[0].panes.len(), 2);
        press_in_window(&mut app, win, close_key(), false);
        assert_eq!(app.sessions[0].panes.len(), 1);
        // Holding the keys must not close one tab after the other.
        press_in_window(&mut app, win, close_key(), true);
        assert_eq!(app.sessions.len(), 2);

        // Also while the AI composer has the keyboard.
        let _ = app.update(Message::FocusAiPanel);
        press_in_window(&mut app, win, close_key(), false);
        assert_eq!(app.sessions.len(), 1);
        assert_eq!(app.sessions[0].id, 2);

        let _ = app.update(Message::ActivateTab(ActiveTab::Log(3)));
        press_in_window(&mut app, win, close_key(), false);
        assert!(app.open_log_tabs.is_empty());

        let _ = app.update(Message::ActivateTab(ActiveTab::Settings));
        press_in_window(&mut app, win, close_key(), false);
        assert_eq!(app.active_tab, ActiveTab::Vaults);
        press_in_window(&mut app, win, close_key(), false);
        assert_eq!(app.active_tab, ActiveTab::Vaults);
        assert_eq!(app.sessions.len(), 1);
    }

    #[tokio::test]
    async fn new_terminal_and_ai_shortcuts_work_from_every_tab() {
        let (mut app, win) = app_with_tabs();
        for tab in [ActiveTab::Vaults, ActiveTab::Session(1), ActiveTab::Log(3)] {
            let _ = app.update(Message::ActivateTab(tab));
            let before = app.sessions.len();
            press_in_window(&mut app, win, new_terminal_key(), false);
            assert_eq!(app.sessions.len(), before + 1);
            let newest = app.sessions[before].id;
            assert_eq!(app.active_tab, ActiveTab::Session(newest));
            press_in_window(&mut app, win, new_terminal_key(), true);
            assert_eq!(app.sessions.len(), before + 1);

            let _ = app.update(Message::ActivateTab(tab));
            press_in_window(&mut app, win, ai_key(), false);
            assert!(app.ai_panel.open);
            press_in_window(&mut app, win, ai_key(), false);
            assert!(!app.ai_panel.open);
        }
    }

    #[tokio::test]
    async fn window_shortcuts_stay_in_their_own_window() {
        let (mut app, _main) = app_with_tabs();
        let other = window::Id::unique();
        push_session(&mut app, 7, Some(other));
        push_session(&mut app, 8, Some(other));
        app.detached_windows.push(DetachedTerminalWindow {
            window_id: other,
            active_session_id: 7,
            width: 1120.0,
            height: 720.0,
        });
        for (press, shown) in [
            (tab_key(false), 8),
            (tab_key(false), 7),
            (tab_key(true), 8),
            (digit_key(1), 7),
            (digit_key(2), 8),
            (digit_key(3), 8),
        ] {
            press_in_window(&mut app, other, press, false);
            assert_eq!(app.detached_windows[0].active_session_id, shown);
        }
        press_in_window(&mut app, other, new_terminal_key(), false);
        assert_eq!(app.sessions.last().unwrap().owner_window, Some(other));
        press_in_window(&mut app, other, close_key(), false);
        assert!(app.sessions.iter().all(|t| t.id < 10));
        assert_eq!(app.active_tab, ActiveTab::Session(1));
    }

    #[test]
    fn window_shortcuts_wait_while_a_dialog_is_open() {
        let (mut app, win) = app_with_tabs();
        app.command_palette.open = true;
        for press in [
            digit_key(2),
            tab_key(false),
            close_key(),
            new_terminal_key(),
            ai_key(),
        ] {
            press_in_window(&mut app, win, press, false);
        }
        assert_eq!(app.active_tab, ActiveTab::Session(1));
        assert_eq!(app.sessions.len(), 2);
        assert!(!app.ai_panel.open);
        assert!(app.command_palette.query.is_empty());
    }

    #[test]
    fn a_remote_desktop_with_the_keyboard_keeps_the_shortcuts() {
        let (mut app, win) = app_with_tabs();
        let id = save_vnc(&mut app, "desk", "127.0.0.1");
        let _ = app.update(Message::OpenRemoteDesktop(id));
        app.remote_tabs[0].status = RemoteStatus::Connected;
        let remote = app.active_tab;
        app.terminal_keyboard_focused = true; // As after a click on the picture.
        let presses = [
            digit_key(1),
            tab_key(false),
            close_key(),
            new_terminal_key(),
            ai_key(),
        ];
        for press in presses {
            press_in_window(&mut app, win, press, false);
        }
        press_settings_shortcut(&mut app);
        let _ = app.update(Message::GlobalKeyPressed(
            keyboard::Key::Character("b".into()),
            close_key().2 | keyboard::Modifiers::SHIFT,
        ));
        assert_eq!(app.active_tab, remote);
        assert_eq!((app.sessions.len(), app.remote_tabs.len()), (2, 1));
        assert!(!app.ai_panel.open && !app.broadcast.enabled);

        // Another window has its own keyboard.
        let other = window::Id::unique();
        push_session(&mut app, 7, Some(other));
        app.detached_windows.push(DetachedTerminalWindow {
            window_id: other,
            active_session_id: 7,
            width: 1120.0,
            height: 720.0,
        });
        assert!(!app.remote_keeps_shortcuts(other));

        // Walking past a remote desktop must not get stuck there: it takes the
        // keyboard when it is clicked.
        let _ = app.update(Message::ActivateTab(ActiveTab::Log(3)));
        press_in_window(&mut app, win, tab_key(false), false);
        assert_eq!(app.active_tab, remote);
        press_in_window(&mut app, win, tab_key(false), false);
        assert_eq!(app.active_tab, ActiveTab::Vaults);

        // A failed connection has nobody to send keys to.
        let _ = app.update(Message::ActivateTab(remote));
        app.terminal_keyboard_focused = true;
        app.remote_tabs[0].status = RemoteStatus::Failed("refused".to_string());
        press_in_window(&mut app, win, close_key(), false);
        assert!(app.remote_tabs.is_empty());
    }

    #[test]
    fn window_shortcuts_type_nothing_into_text_fields() {
        let (mut app, win) = app_with_tabs();
        let _ = app.update(Message::ToggleAiPanel);
        let (ch, code, modifiers) = digit_key(2);
        let press = |modifiers| {
            iced::Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Character(ch.into()),
                modified_key: keyboard::Key::Character(ch.into()),
                physical_key: keyboard::key::Physical::Code(code),
                location: keyboard::Location::Standard,
                modifiers,
                text: Some(ch.into()),
                repeat: false,
            })
        };
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            [1200.0, 800.0],
            app.view_window(win),
        );
        ui.click(WidgetId::new(crate::views::ai_panel::AI_COMPOSER_WIDGET_ID))
            .expect("the AI composer");
        ui.simulate([press(keyboard::Modifiers::NONE), press(modifiers)]);
        let typed: Vec<Message> = ui
            .into_messages()
            .filter(|m| matches!(m, Message::AiComposerAction(a) if a.is_edit()))
            .collect();
        assert_eq!(typed.len(), 1, "{typed:?}");
    }

    #[test]
    fn windows_with_gemas_bar_have_no_second_bar() {
        let settings = one_bar_window(Size::new(800.0, 600.0), Size::new(400.0, 300.0));
        // macOS needs its own frame for the window buttons and round corners.
        assert_eq!(settings.decorations, cfg!(target_os = "macos"));
        #[cfg(target_os = "macos")]
        {
            let macos = settings.platform_specific;
            assert!(macos.title_hidden && macos.titlebar_transparent);
            assert!(macos.fullsize_content_view);
        }
    }

    #[tokio::test]
    async fn command_palette_fuzzy_search_navigation_and_action_execution() {
        let mut app = test_app();

        let _ = app.update(Message::OpenNewHostDrawer);
        let _ = app.update(Message::HostDraftLabel("staging-api".to_string()));
        let _ = app.update(Message::HostDraftAddress("10.10.1.5".to_string()));
        let _ = app.update(Message::SaveHostDraft);

        let open_mod = if cfg!(target_os = "macos") {
            keyboard::Modifiers::LOGO
        } else {
            keyboard::Modifiers::CTRL
        };
        let _ = app.update(Message::GlobalKeyPressed(
            keyboard::Key::Character("k".into()),
            open_mod,
        ));
        assert!(app.command_palette.open);

        // Fuzzy filter finds saved host and executes connection on Enter
        let _ = app.update(Message::CommandPaletteQueryChanged("stag".to_string()));
        let entries = app.filtered_palette_entries();
        assert!(!entries.is_empty());
        assert_eq!(entries[0].title, "staging-api");

        let _ = app.update(Message::GlobalKeyPressed(
            keyboard::Key::Named(keyboard::key::Named::Enter),
            keyboard::Modifiers::NONE,
        ));
        assert!(!app.command_palette.open);
        assert_eq!(app.sessions.len(), 1);
        assert_eq!(app.sessions[0].title, "staging-api");

        // Reopen with Ctrl+Shift+P / Cmd+Shift+P and switch to Notes screen
        let _ = app.update(Message::GlobalKeyPressed(
            keyboard::Key::Character("p".into()),
            open_mod | keyboard::Modifiers::SHIFT,
        ));
        assert!(app.command_palette.open);
        let _ = app.update(Message::CommandPaletteQueryChanged(
            "Go to Notes".to_string(),
        ));
        let _ = app.update(Message::CommandPaletteConfirm);
        assert!(!app.command_palette.open);
        assert_eq!(app.active_tab, ActiveTab::Vaults);
        assert_eq!(app.active_section, VaultSection::Notes);
    }

    #[test]
    fn terminal_autocomplete_and_history_skip_alt_screen_and_persist_commands() {
        let mut app = test_app();

        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut pane = PaneSession::new(
            7,
            "local".into(),
            SessionTarget::Local,
            PaneStatus::Connected,
        );
        pane.cmd_tx = Some(tx);
        let (panes, pane_handle) = pane_grid::State::new(pane);
        app.sessions.push(SessionTab {
            id: 7,
            title: "local".into(),
            custom_title: None,
            owner_window: None,
            panes,
            focused_pane: pane_handle,
        });

        // Typing "doc" triggers autocomplete suggestions
        let _ = app.update(Message::Terminal(
            7,
            TerminalMessage::Input(pane_handle, b"doc".to_vec()),
        ));
        let _ = rx.try_recv();
        let suggestions_len = app.sessions[0]
            .panes
            .get(pane_handle)
            .expect("pane")
            .autocomplete
            .suggestions
            .len();
        assert!(suggestions_len > 0);

        // Accepting first suggestion ("docker ") emits completion suffix without duplicate prefix
        let _ = app.update(Message::Terminal(
            7,
            TerminalMessage::AutocompleteAccept(pane_handle),
        ));
        let accepted_bytes = match rx.try_recv().expect("accepted write") {
            SessionCommand::Write(b) => b,
            _ => panic!("expected write"),
        };
        assert_eq!(accepted_bytes, b"ker ");

        // Append "ps" and Enter -> command "docker ps" saved to Settings command_history
        let _ = app.update(Message::Terminal(
            7,
            TerminalMessage::Input(pane_handle, b"ps".to_vec()),
        ));
        let _ = app.update(Message::Terminal(
            7,
            TerminalMessage::Input(pane_handle, b"\r".to_vec()),
        ));
        assert_eq!(app.settings.command_history, vec!["docker ps"]);

        // Enter alternate screen (e.g. vim/htop) -> autocomplete clears and commands are NOT saved
        let _ = app.update(Message::Bridge(BridgeEvent::Output {
            tab_id: 7,
            pane_id: 7,
            bytes: b"\x1b[?1049h".to_vec(),
        }));
        let _ = app.update(Message::Terminal(
            7,
            TerminalMessage::Input(pane_handle, b"git status".to_vec()),
        ));
        let alt_pane = app.sessions[0].panes.get(pane_handle).expect("pane");
        assert!(alt_pane.snapshot.is_alt_screen);
        assert!(alt_pane.autocomplete.suggestions.is_empty());

        let _ = app.update(Message::Terminal(
            7,
            TerminalMessage::Input(pane_handle, b"\r".to_vec()),
        ));
        assert_eq!(app.settings.command_history, vec!["docker ps"]);
    }

    #[test]
    fn terminal_autocomplete_requires_shift_tab_and_plain_tab_dismisses_popup() {
        let mut app = test_app();

        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut pane = PaneSession::new(
            8,
            "local".into(),
            SessionTarget::Local,
            PaneStatus::Connected,
        );
        pane.cmd_tx = Some(tx);
        let (panes, pane_handle) = pane_grid::State::new(pane);
        app.sessions.push(SessionTab {
            id: 8,
            title: "local".into(),
            custom_title: None,
            owner_window: None,
            panes,
            focused_pane: pane_handle,
        });

        // Typing "doc" opens suggestions in passive mode (navigating == false)
        let _ = app.update(Message::Terminal(
            8,
            TerminalMessage::Input(pane_handle, b"doc".to_vec()),
        ));
        let _ = rx.try_recv();
        let count = {
            let ac = &app.sessions[0]
                .panes
                .get(pane_handle)
                .expect("pane")
                .autocomplete;
            assert!(!ac.suggestions.is_empty());
            assert!(!ac.navigating);
            assert_eq!(ac.selected_index, 0);
            ac.suggestions.len()
        };
        assert!(count >= 2);

        // Plain Tab forwards "\t" to shell and dismisses suggestions
        let _ = app.update(Message::Terminal(
            8,
            TerminalMessage::Input(pane_handle, b"\t".to_vec()),
        ));
        let tab_bytes = match rx.try_recv().expect("tab forwarded") {
            SessionCommand::Write(b) => b,
            _ => panic!("expected write"),
        };
        assert_eq!(tab_bytes, b"\t");
        {
            let ac = &app.sessions[0]
                .panes
                .get(pane_handle)
                .expect("pane")
                .autocomplete;
            assert!(ac.suggestions.is_empty());
            assert!(ac.dismissed);
            assert!(!ac.navigating);
        }

        // Continue typing re-opens suggestions in passive mode
        let _ = app.update(Message::Terminal(
            8,
            TerminalMessage::Input(pane_handle, b"k".to_vec()),
        ));
        let _ = rx.try_recv();
        let count = {
            let ac = &app.sessions[0]
                .panes
                .get(pane_handle)
                .expect("pane")
                .autocomplete;
            assert!(ac.suggestions.len() >= 2);
            assert!(!ac.dismissed);
            assert!(!ac.navigating);
            ac.suggestions.len()
        };

        // First Shift+Tab enters navigation mode at index 0
        let _ = app.update(Message::Terminal(
            8,
            TerminalMessage::AutocompleteShiftTab(pane_handle),
        ));
        {
            let ac = &app.sessions[0]
                .panes
                .get(pane_handle)
                .expect("pane")
                .autocomplete;
            assert!(ac.navigating);
            assert_eq!(ac.selected_index, 0);
        }

        // Second Shift+Tab cycles forward to index 1
        let _ = app.update(Message::Terminal(
            8,
            TerminalMessage::AutocompleteShiftTab(pane_handle),
        ));
        {
            let ac = &app.sessions[0]
                .panes
                .get(pane_handle)
                .expect("pane")
                .autocomplete;
            assert!(ac.navigating);
            assert_eq!(ac.selected_index, 1);
        }

        // Moving with arrows keeps navigation mode active and wraps around
        let _ = app.update(Message::Terminal(
            8,
            TerminalMessage::AutocompleteMove(pane_handle, -2),
        ));
        {
            let ac = &app.sessions[0]
                .panes
                .get(pane_handle)
                .expect("pane")
                .autocomplete;
            assert!(ac.navigating);
            assert_eq!(ac.selected_index, count - 1);
        }

        // Typing another character exits navigation mode back to passive suggestions
        let _ = app.update(Message::Terminal(
            8,
            TerminalMessage::Input(pane_handle, b"e".to_vec()),
        ));
        let _ = rx.try_recv();
        {
            let ac = &app.sessions[0]
                .panes
                .get(pane_handle)
                .expect("pane")
                .autocomplete;
            assert!(!ac.suggestions.is_empty());
            assert!(!ac.navigating);
            assert_eq!(ac.selected_index, 0);
        }

        // Re-enter navigation mode and accept with AutocompleteAccept (resets navigating)
        let _ = app.update(Message::Terminal(
            8,
            TerminalMessage::AutocompleteShiftTab(pane_handle),
        ));
        let _ = app.update(Message::Terminal(
            8,
            TerminalMessage::AutocompleteAccept(pane_handle),
        ));
        let _ = rx.try_recv();
        {
            let ac = &app.sessions[0]
                .panes
                .get(pane_handle)
                .expect("pane")
                .autocomplete;
            assert!(ac.suggestions.is_empty());
            assert!(!ac.navigating);
            assert_eq!(ac.selected_index, 0);
        }

        // Re-open, enter navigation mode, and dismiss (clears navigating & sets dismissed)
        let _ = app.update(Message::Terminal(
            8,
            TerminalMessage::Input(pane_handle, b"p".to_vec()),
        ));
        let _ = rx.try_recv();
        let _ = app.update(Message::Terminal(
            8,
            TerminalMessage::AutocompleteShiftTab(pane_handle),
        ));
        let _ = app.update(Message::Terminal(
            8,
            TerminalMessage::AutocompleteDismiss(pane_handle),
        ));
        {
            let ac = &app.sessions[0]
                .panes
                .get(pane_handle)
                .expect("pane")
                .autocomplete;
            assert!(ac.suggestions.is_empty());
            assert!(!ac.navigating);
            assert!(ac.dismissed);
        }
    }

    #[test]
    fn ai_settings_persists_provider_and_stores_api_key_in_keychain_only() {
        let mut app = test_app();

        let _ = app.update(Message::AiProviderChanged(AiProvider::Anthropic));
        assert_eq!(app.ai_draft.base_url, "https://api.anthropic.com/v1");
        assert_eq!(app.ai_draft.model, "claude-3-5-sonnet-latest");

        let _ = app.update(Message::AiApiKeyInputChanged("sk-ant-demo-777".to_string()));
        let _ = app.update(Message::AiAgentModeChanged(AiAgentMode::Assisted));
        let _ = app.update(Message::SaveAiSettings);

        assert!(app.ai_draft.has_saved_key);
        assert!(app.ai_draft.api_key_input.is_empty());
        assert_eq!(app.settings.ai_provider, AiProvider::Anthropic);
        assert_eq!(app.settings.ai_agent_mode, AiAgentMode::Assisted);
        assert_eq!(
            app.store
                .get_ai_api_key()
                .expect("read")
                .as_deref()
                .map(|s| s.as_str()),
            Some("sk-ant-demo-777")
        );

        let _ = app.update(Message::ClearAiApiKey);
        assert!(!app.ai_draft.has_saved_key);
        assert!(app.store.get_ai_api_key().expect("read").is_none());
    }

    #[cfg(windows)]
    #[test]
    fn a_local_windows_session_uses_windows_commands_and_rules() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut app = test_app();
        app.set_ai_logs_dir(dir.path().join("logs"));
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut pane = PaneSession::new(
            9,
            "local".into(),
            SessionTarget::Local,
            PaneStatus::Connected,
        );
        pane.cmd_tx = Some(tx);
        pane.engine.feed(b"MikroTik manual\r\nC:\\Users\\u>");
        let (panes, focused_pane) = pane_grid::State::new(pane);
        app.sessions.push(SessionTab {
            id: 9,
            title: "local".into(),
            custom_title: None,
            owner_window: None,
            panes,
            focused_pane,
        });
        app.active_tab = ActiveTab::Session(9);

        let (env, _, is_local, shell_kind) = app.build_ai_env_context();
        assert!(is_local);
        assert_eq!(shell_kind, ExecShellKind::Cmd);
        assert_eq!(env.dialect, CommandDialect::Windows);
        assert_eq!(env.shell_name.as_deref(), Some("cmd.exe"));

        let _ = app.update(Message::AiChatCompleted(Ok(
            "```bash\necho 'a & del x'\n```\n".to_string(),
        )));
        let proposal = &mut app.ai_panel.messages[0].commands[0];
        assert_eq!(proposal.classification.tier, CommandTier::Critical);
        // As if it had been judged for another session before the tab was switched.
        proposal.classification = CommandClassification {
            tier: CommandTier::Read,
            reason: None,
        };
        let _ = app.update(Message::AiRunProposedCommand(0, 0));
        assert!(rx.try_recv().is_err(), "it must be confirmed first");
    }

    #[test]
    fn a_remote_windows_computer_uses_windows_rules() {
        let app = test_app();
        let quick = || SessionTarget::QuickSsh {
            host: "10.0.0.5".into(),
            port: 22,
            username: None,
        };
        let mut pane = PaneSession::new(9, "box".into(), quick(), PaneStatus::Connected);
        pane.engine.feed(b"user@box:~$ ");
        assert_eq!(app.pane_command_dialect(&pane), CommandDialect::Posix);
        pane.engine.feed(b"\r\nPS C:\\Users\\u> ");
        assert_eq!(app.pane_command_dialect(&pane), CommandDialect::Windows);

        for (hint, expected) in [
            ("Windows Server 2022", CommandDialect::Windows),
            ("ubuntu", CommandDialect::Posix),
        ] {
            assert_eq!(remote_dialect(Some(hint), "box", "10.0.0.5", &[]), expected);
        }
    }

    #[test]
    fn ai_panel_classifies_commands_enforces_critical_confirm_and_writes_0600_audit_log() {
        let dir = tempfile::tempdir().expect("tempdir");
        let audit_dir = dir.path().join("logs");

        let mut app = test_app();
        app.set_ai_logs_dir(audit_dir.clone());

        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut pane = PaneSession::new(
            9,
            "prod-box".into(),
            SessionTarget::Local,
            PaneStatus::Connected,
        );
        pane.cmd_tx = Some(tx);
        let (panes, pane_handle) = pane_grid::State::new(pane);
        let _ = pane_handle;
        app.sessions.push(SessionTab {
            id: 9,
            title: "prod-box".into(),
            custom_title: None,
            owner_window: None,
            panes,
            focused_pane: pane_handle,
        });
        app.active_tab = ActiveTab::Session(9);

        // A local session follows the rules of the system's own shell.
        let safe = if cfg!(windows) { "ver" } else { "free -m" };
        let _ = app.update(Message::AiChatCompleted(Ok(format!(
            "Check memory and beware critical cleanup:\n\n```bash\n{safe}\nrm -rf /etc\n```\n"
        ))));

        assert_eq!(app.ai_panel.messages.len(), 1);
        let proposals = &app.ai_panel.messages[0].commands;
        assert_eq!(proposals.len(), 2);
        assert_eq!(proposals[0].classification.tier, CommandTier::Read);
        assert_eq!(proposals[1].classification.tier, CommandTier::Critical);

        // Safe READ command executes immediately
        let _ = app.update(Message::AiRunProposedCommand(0, 0));
        assert!(
            matches!(rx.try_recv(), Ok(SessionCommand::Write(b)) if b == format!("{safe}\r").as_bytes())
        );

        // CRITICAL command requires two steps: first click arms without sending bytes
        let _ = app.update(Message::AiRunProposedCommand(0, 1));
        assert!(app.ai_panel.messages[0].commands[1].confirmed_critical);
        assert!(rx.try_recv().is_err());

        // Second click confirms and executes
        let _ = app.update(Message::AiRunProposedCommand(0, 1));
        assert!(matches!(rx.try_recv(), Ok(SessionCommand::Write(b)) if b == b"rm -rf /etc\r"));

        // Verify 0700 dir + 0600 ai-agent.log audit trail
        let log_file = audit_dir.join("ai-agent.log");
        let content = fs::read_to_string(&log_file).expect("read audit log");
        assert!(content.contains("tier=read action=held"));
        assert!(content.contains("tier=critical action=held"));
        assert!(content.contains(&format!(
            "tier=read action=ran result=ok session=\"prod-box\" host=- cmd=\"{safe}\""
        )));
        assert!(content.contains(
            "tier=critical action=ran result=ok session=\"prod-box\" host=- cmd=\"rm -rf /etc\""
        ));

        gema_fs::assert_private(&audit_dir);
        gema_fs::assert_private(&log_file);
    }

    #[test]
    fn vault_switcher_isolates_personal_and_shared_vault_items() {
        let store =
            Arc::new(VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).unwrap());
        let team_vault = TeamVault {
            id: "vault-team-1".to_string(),
            team_id: "team-1".to_string(),
            name: "Ops Shared".to_string(),
            encrypted_key: "wrapped".to_string(),
            role: "editor".to_string(),
            key_epoch: 1,
            rotation_required: false,
            last_version: 0,
            last_sync_at: None,
        };
        store.upsert_team_vault(&team_vault).unwrap();

        let (mut app, _) = GemaApp::new_with_store(Arc::clone(&store));
        assert_eq!(app.active_vault_label(), "Personal vault");

        // Personal items
        let personal_group = store
            .save_group(GroupInput {
                id: None,
                name: "Personal Group".into(),
                parent_id: None,
                default_username: None,
                default_port: None,
                default_identity_id: None,
                theme: None,
                vault_id: None,
            })
            .unwrap();
        let personal_host = store
            .save_host(HostInput {
                id: None,
                label: "personal-box".into(),
                address: "10.0.0.1".into(),
                port: Some(22),
                username: None,
                tags: vec!["personal-tag".into()],
                os_hint: None,
                group_id: Some(personal_group.id.clone()),
                identity_id: None,
                key_id: None,
                password: SecretUpdate::Keep,
                jump_host_id: None,
                theme: None,
                agent_forwarding: false,
                startup_snippet_id: None,
                backspace: BackspaceMode::Default,
                mosh_enabled: false,
                telnet_enabled: false,
                telnet_port: None,
                telnet_username: None,
                telnet_password: SecretUpdate::Keep,
                proxy_type: None,
                proxy_host: None,
                proxy_port: None,
                proxy_username: None,
                proxy_password: SecretUpdate::Keep,
                favorite: false,
                vault_id: None,
            })
            .unwrap();
        let _ = store
            .save_snippet(SnippetInput {
                id: None,
                label: "personal-snip".into(),
                text: "uptime".into(),
                tags: vec!["ptag".into()],
                vault_id: None,
            })
            .unwrap();
        let _ = store
            .save_port_forward(PortForwardInput {
                id: None,
                label: "personal-pf".into(),
                forward_type: PortForwardType::Local,
                host_id: personal_host.id.clone(),
                bind_address: None,
                bind_port: 8001,
                target_host: Some("127.0.0.1".into()),
                target_port: Some(80),
                auto_start: false,
                vault_id: None,
            })
            .unwrap();
        let _ = store
            .save_note(NoteInput {
                id: None,
                title: "personal-note".into(),
                content: "local runbook".into(),
                tags: Vec::new(),
                vault_id: None,
                host_id: None,
            })
            .unwrap();

        // Team shared items
        let team_group = store
            .save_group(GroupInput {
                id: None,
                name: "Team Group".into(),
                parent_id: None,
                default_username: None,
                default_port: None,
                default_identity_id: None,
                theme: None,
                vault_id: Some("vault-team-1".into()),
            })
            .unwrap();
        let team_host = store
            .save_host(HostInput {
                id: None,
                label: "team-prod-box".into(),
                address: "10.1.0.5".into(),
                port: Some(22),
                username: None,
                tags: vec!["team-tag".into()],
                os_hint: None,
                group_id: Some(team_group.id.clone()),
                identity_id: None,
                key_id: None,
                password: SecretUpdate::Keep,
                jump_host_id: None,
                theme: None,
                agent_forwarding: false,
                startup_snippet_id: None,
                backspace: BackspaceMode::Default,
                mosh_enabled: false,
                telnet_enabled: false,
                telnet_port: None,
                telnet_username: None,
                telnet_password: SecretUpdate::Keep,
                proxy_type: None,
                proxy_host: None,
                proxy_port: None,
                proxy_username: None,
                proxy_password: SecretUpdate::Keep,
                favorite: false,
                vault_id: Some("vault-team-1".into()),
            })
            .unwrap();
        let _ = store
            .save_snippet(SnippetInput {
                id: None,
                label: "team-snip".into(),
                text: "df -h".into(),
                tags: vec!["ttag".into()],
                vault_id: Some("vault-team-1".into()),
            })
            .unwrap();
        let _ = store
            .save_port_forward(PortForwardInput {
                id: None,
                label: "team-pf".into(),
                forward_type: PortForwardType::Local,
                host_id: team_host.id.clone(),
                bind_address: None,
                bind_port: 8002,
                target_host: Some("127.0.0.1".into()),
                target_port: Some(8080),
                auto_start: false,
                vault_id: Some("vault-team-1".into()),
            })
            .unwrap();
        let _ = store
            .save_note(NoteInput {
                id: None,
                title: "team-note".into(),
                content: "team runbook".into(),
                tags: Vec::new(),
                vault_id: Some("vault-team-1".into()),
                host_id: None,
            })
            .unwrap();

        app.refresh_vault();

        // Personal view excludes all team items
        assert_eq!(app.visible_groups().len(), 1);
        assert_eq!(app.visible_groups()[0].name, "Personal Group");
        let _ = app.update(Message::SelectGroup(Some(personal_group.id.clone())));
        assert_eq!(app.visible_hosts().len(), 1);
        assert_eq!(app.visible_hosts()[0].label, "personal-box");
        assert_eq!(app.all_tags(), vec!["personal-tag".to_string()]);
        assert_eq!(app.visible_snippets().len(), 1);
        assert_eq!(app.visible_snippets()[0].label, "personal-snip");
        assert_eq!(app.visible_port_forwards().len(), 1);
        assert_eq!(app.visible_port_forwards()[0].label, "personal-pf");
        assert_eq!(app.filtered_notes().len(), 1);
        assert_eq!(app.filtered_notes()[0].title, "personal-note");

        // Switch to team vault
        let _ = app.update(Message::SelectActiveVault(Some("vault-team-1".into())));
        assert_eq!(app.active_vault_label(), "Ops Shared");
        assert!(app.selected_group_id.is_none());
        assert_eq!(app.visible_groups().len(), 1);
        assert_eq!(app.visible_groups()[0].name, "Team Group");
        let _ = app.update(Message::SelectGroup(Some(team_group.id.clone())));
        assert_eq!(app.visible_hosts().len(), 1);
        assert_eq!(app.visible_hosts()[0].label, "team-prod-box");
        assert_eq!(app.all_tags(), vec!["team-tag".to_string()]);
        assert_eq!(app.visible_snippets().len(), 1);
        assert_eq!(app.visible_snippets()[0].label, "team-snip");
        assert_eq!(app.visible_port_forwards().len(), 1);
        assert_eq!(app.visible_port_forwards()[0].label, "team-pf");
        assert_eq!(app.filtered_notes().len(), 1);
        assert_eq!(app.filtered_notes()[0].title, "team-note");
    }

    #[test]
    fn server_health_drawer_dispatches_metrics_fetch_and_updates_pane_state() {
        let store =
            Arc::new(VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).unwrap());
        let (mut app, _) = GemaApp::new_with_store(store);
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut pane = PaneSession::new(
            11,
            "prod-edge".into(),
            SessionTarget::Local,
            PaneStatus::Connected,
        );
        pane.cmd_tx = Some(tx);
        let (panes, pane_handle) = pane_grid::State::new(pane);
        app.sessions.push(SessionTab {
            id: 21,
            title: "prod-edge".into(),
            custom_title: None,
            owner_window: None,
            panes,
            focused_pane: pane_handle,
        });
        app.active_tab = ActiveTab::Session(21);

        // Opening inspector drawer automatically requests metrics
        let _ = app.update(Message::ToggleTerminalDrawer);
        assert!(app.terminal_drawer_open);
        assert!(matches!(rx.try_recv(), Ok(SessionCommand::FetchMetrics)));
        assert!(
            app.sessions[0]
                .panes
                .get(pane_handle)
                .unwrap()
                .metrics_loading
        );

        // BridgeEvent::Metrics updates the pane snapshot cleanly
        let sample = gema_core::metrics::parse_linux_metrics_output(
            "===HOST===\nprod-edge\n3600.0 0\n===LOAD===\n0.40 0.25 0.20\n2\n===MEM===\nMemTotal: 2048000 kB\nMemAvailable: 1024000 kB\n===DISK===\n/dev/vda1 10485760 5242880 5242880 50% /\n",
        );
        let _ = app.update(Message::Bridge(BridgeEvent::Metrics {
            tab_id: 21,
            pane_id: 11,
            result: Ok(sample),
        }));
        let updated = app.sessions[0].panes.get(pane_handle).unwrap();
        assert!(!updated.metrics_loading);
        assert!(updated.metrics_error.is_none());
        let m = updated.metrics.as_ref().expect("metrics populated");
        assert_eq!(m.hostname, "prod-edge");
        assert_eq!(m.cpu_percent, 20);
        assert_eq!(m.mem_percent, 50);
    }

    #[test]
    fn cloud_import_ansible_and_aws_files_populate_active_vault_hosts() {
        let dir = tempfile::tempdir().unwrap();
        let inv_file = dir.path().join("ansible.ini");
        fs::write(
            &inv_file,
            "[web]\nweb1 ansible_host=10.9.8.7 ansible_user=deploy\n",
        )
        .unwrap();

        let store =
            Arc::new(VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).unwrap());
        let (mut app, _) = GemaApp::new_with_store(store);

        let report = import_cloud_file(
            &app.store,
            CloudProvider::Ansible,
            &inv_file,
            app.active_vault_id.clone(),
        )
        .unwrap();
        let _ = app.update(Message::CloudImportCompleted(Ok(report)));

        assert_eq!(app.groups.len(), 2);
        assert_eq!(app.hosts.len(), 1);
        assert_eq!(app.hosts[0].label, "web1");
        assert_eq!(app.hosts[0].address, "10.9.8.7");
        assert!(app.cloud_import.status.as_ref().is_some_and(|(ok, _)| *ok));
    }

    #[tokio::test]
    async fn ws_vault_updated_event_triggers_sync_only_when_remote_version_is_newer() {
        let store =
            Arc::new(VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).unwrap());
        let now = "2026-12-06T00:00:00Z".to_string();
        store
            .save_team_config(&TeamConfig {
                id: "default".into(),
                server_url: "http://127.0.0.1:9".into(),
                user_id: "u1".into(),
                email: "alice@example.com".into(),
                public_key: "pub".into(),
                team_id: Some("t1".into()),
                team_name: Some("Ops".into()),
                team_role: Some("admin".into()),
                created_at: now.clone(),
                updated_at: now,
            })
            .unwrap();
        store
            .upsert_team_vault(&TeamVault {
                id: "vault-ws-sync".into(),
                team_id: "t1".into(),
                name: "Shared".into(),
                encrypted_key: "wrapped".into(),
                role: "editor".into(),
                key_epoch: 1,
                rotation_required: false,
                last_version: 5,
                last_sync_at: None,
            })
            .unwrap();
        store.set_sync_token("tok-123").unwrap();

        let (mut app, _) = GemaApp::new_with_store(store);
        assert!(app.sync_ws_active());

        // Stale or matching version is ignored cleanly without flipping busy
        let _ = app.update(Message::Bridge(BridgeEvent::SyncVaultUpdated {
            vault_id: "vault-ws-sync".into(),
            version: 5,
            key_epoch: Some(1),
        }));
        assert!(!app.sync_ui.busy);

        // Newer version triggers immediate vault sync task
        let _ = app.update(Message::Bridge(BridgeEvent::SyncVaultUpdated {
            vault_id: "vault-ws-sync".into(),
            version: 6,
            key_epoch: Some(1),
        }));
        assert!(app.sync_ui.busy);

        let _ = app.update(Message::SyncSignOut);
        assert!(!app.sync_ws_active());
    }

    #[test]
    fn autopilot_dialog_enforces_production_confirmation_and_disables_on_tab_close() {
        let mut app = test_app();

        // Save a production-tagged host
        let _ = app.update(Message::OpenNewHostDrawer);
        let _ = app.update(Message::HostDraftLabel("prod-api".into()));
        let _ = app.update(Message::HostDraftAddress("10.0.0.10".into()));
        let _ = app.update(Message::HostDraftTags("prod, api".into()));
        let _ = app.update(Message::SaveHostDraft);
        let host_id = app.hosts[0].id.clone();

        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut pane = PaneSession::new(
            77,
            "prod-api".into(),
            SessionTarget::SavedHost(host_id),
            PaneStatus::Connected,
        );
        pane.cmd_tx = Some(tx);
        let (panes, focused_pane) = pane_grid::State::new(pane);
        app.sessions.push(SessionTab {
            id: 55,
            title: "prod-api".into(),
            custom_title: None,
            owner_window: None,
            panes,
            focused_pane,
        });
        app.active_tab = ActiveTab::Session(55);

        let _ = app.update(Message::OpenAutopilotDialog);
        let dialog = app.autopilot_dialog.as_ref().expect("dialog open");
        assert!(dialog.is_production);
        assert_eq!(dialog.host_label, "prod-api");

        // Wrong confirmation fails closed and leaves dialog open with error
        let _ = app.update(Message::AutopilotDurationChanged(30));
        let _ = app.update(Message::AutopilotConfirmInputChanged("wrong".into()));
        let _ = app.update(Message::ConfirmEnableAutopilot);
        assert!(app.autopilot_dialog.is_some());
        assert!(app.autopilot_dialog.as_ref().unwrap().error.is_some());
        assert!(app.autopilot_remaining_for_focused().is_none());

        // Exact host label enables transient Autopilot for 30m
        let _ = app.update(Message::AutopilotConfirmInputChanged("prod-api".into()));
        let _ = app.update(Message::ConfirmEnableAutopilot);
        assert!(app.autopilot_dialog.is_none());
        let (pid, label, left) = app.autopilot_remaining_for_focused().expect("active");
        assert_eq!(pid, 77);
        assert_eq!(label, "prod-api");
        assert!((1790..=1800).contains(&left));

        // Closing the session tab clears transient Autopilot immediately
        let _ = app.update(Message::CloseSessionTab(55));
        assert!(!app.autopilot.lock().unwrap().has_any_active(Instant::now()));
    }

    #[test]
    fn ai_stop_agent_sets_cancel_flag_and_emits_ctrl_c() {
        let mut app = test_app();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut pane = PaneSession::new(
            12,
            "dev".into(),
            SessionTarget::Local,
            PaneStatus::Connected,
        );
        pane.cmd_tx = Some(tx);
        let (panes, focused_pane) = pane_grid::State::new(pane);
        app.sessions.push(SessionTab {
            id: 1,
            title: "dev".into(),
            custom_title: None,
            owner_window: None,
            panes,
            focused_pane,
        });
        app.active_tab = ActiveTab::Session(1);

        let cancel = Arc::new(AtomicBool::new(false));
        app.ai_agent_cancel = Some(Arc::clone(&cancel));
        app.ai_panel.busy = true;

        let _ = app.update(Message::AiStopAgent);
        assert!(cancel.load(Ordering::Relaxed));
        assert!(matches!(rx.try_recv(), Ok(SessionCommand::Write(b)) if b == vec![0x03]));
    }

    #[test]
    fn hermes_state_loads_filters_sessions_and_switches_tabs() {
        let mut app = test_app();
        assert!(!app.hermes.is_installed());

        let _ = app.update(Message::HermesLoaded {
            status: HermesStatus {
                installed: true,
                binary_path: Some(PathBuf::from("/usr/local/bin/hermes")),
                home_dir: Some(PathBuf::from("/tmp/.hermes")),
                version: Some("v0.9.4".into()),
                model: Some("claude-sonnet".into()),
                provider: Some("anthropic".into()),
                gateway_running: true,
                gateway_pid: Some(4242),
                active_sessions_count: 1,
                skills_count: 2,
            },
            sessions: vec![
                HermesSession {
                    id: "sess-nginx".into(),
                    title: "Nginx 502 Fix".into(),
                    model: Some("claude-sonnet".into()),
                    started_at: 200.0,
                    ended_at: None,
                    message_count: 6,
                    tool_call_count: 3,
                    cwd: Some("/etc/nginx".into()),
                },
                HermesSession {
                    id: "sess-pg".into(),
                    title: "Postgres Vacuum".into(),
                    model: Some("gpt-4o".into()),
                    started_at: 100.0,
                    ended_at: Some(150.0),
                    message_count: 4,
                    tool_call_count: 1,
                    cwd: None,
                },
            ],
            skills: vec!["docker-ops".into(), "nginx-audit".into()],
        });

        assert!(app.hermes.is_installed());
        let _ = app.update(Message::HermesTabChanged(HermesTab::Sessions));
        assert_eq!(app.hermes.active_tab, HermesTab::Sessions);

        let _ = app.update(Message::HermesSearchChanged("nginx".into()));
        let filtered = app.hermes.filtered_sessions();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].id, "sess-nginx");
    }

    #[test]
    fn wave1_vault_switcher_anchor_new_vault_modal_and_toast_stack() {
        let mut app = test_app();
        app.set_toast(ToastTone::Info, "Info notice");
        app.set_toast(ToastTone::Success, "Saved");
        assert_eq!(app.toasts.len(), 2);
        assert_eq!(app.toasts[0].tone, ToastTone::Info);
        let first_id = app.toasts[0].id;
        let _ = app.update(Message::DismissToastAt(first_id));
        assert_eq!(app.toasts.len(), 1);
        assert_eq!(app.toasts[0].tone, ToastTone::Success);

        let _ = app.update(Message::ToggleVaultSwitcherFrom(
            VaultSwitcherAnchor::DrawerHeader,
        ));
        assert!(app.vault_switcher_open);
        assert_eq!(app.vault_switcher_anchor, VaultSwitcherAnchor::DrawerHeader);

        // Without team_config, opening New Team Vault redirects to Sync settings cleanly.
        let _ = app.update(Message::OpenNewTeamVaultModal);
        assert!(!app.vault_switcher_open);
        assert_eq!(app.active_tab, ActiveTab::Settings);
        assert_eq!(app.active_settings_section, SettingsSection::Sync);
    }

    #[test]
    fn wave2_multi_select_tags_deep_counts_descendants_and_import_preview() {
        let mut app = test_app();
        // Create parent -> child -> grandchild groups to check recursive count & cycle exclusion
        let _ = app.update(Message::OpenNewGroupDrawer);
        let _ = app.update(Message::GroupDraftName("Prod".into()));
        let _ = app.update(Message::SaveGroupDraft);
        let prod_id = app.groups[0].id.clone();

        let _ = app.update(Message::OpenNewGroupDrawer);
        let _ = app.update(Message::GroupDraftName("Web".into()));
        let _ = app.update(Message::GroupDraftParent(Some(prod_id.clone())));
        let _ = app.update(Message::SaveGroupDraft);
        let web_id = app
            .groups
            .iter()
            .find(|g| g.name == "Web")
            .unwrap()
            .id
            .clone();

        let _ = app.update(Message::OpenNewHostDrawer);
        let _ = app.update(Message::HostDraftLabel("web-1".into()));
        let _ = app.update(Message::HostDraftAddress("10.0.1.1".into()));
        let _ = app.update(Message::HostDraftGroup(Some(web_id.clone())));
        let _ = app.update(Message::HostDraftTags("prod, nginx".into()));
        let _ = app.update(Message::SaveHostDraft);

        let _ = app.update(Message::OpenNewHostDrawer);
        let _ = app.update(Message::HostDraftLabel("db-1".into()));
        let _ = app.update(Message::HostDraftAddress("10.0.1.2".into()));
        let _ = app.update(Message::HostDraftTags("db, prod".into()));
        let _ = app.update(Message::SaveHostDraft);

        assert_eq!(app.host_count_in_group(&prod_id), 0);
        assert_eq!(app.host_count_deep(&prod_id), 1);
        let desc = app.group_descendant_ids(&prod_id);
        assert!(desc.contains(&prod_id));
        assert!(desc.contains(&web_id));
        assert_eq!(app.group_path_label(&web_id), "Prod / Web");

        // Multi-select tag filter
        let _ = app.update(Message::ToggleTagFilter("db".into()));
        assert_eq!(app.visible_hosts().len(), 1);
        assert_eq!(app.visible_hosts()[0].label, "db-1");
        let _ = app.update(Message::ClearTagFilters);
        assert_eq!(app.visible_hosts().len(), 1); // root level has db-1; web-1 is under Web

        // ImportModal CSV cherry-pick preview
        let dir = tempfile::tempdir().unwrap();
        let csv_path = dir.path().join("hosts.csv");
        fs::write(
            &csv_path,
            "label,address,port,username,tags\nedge-1,192.168.1.10,2222,ops,edge;prod\nedge-2,192.168.1.11,22,ops,edge\n",
        )
        .unwrap();

        let _ = app.update(Message::OpenImportModal);
        let _ = app.update(Message::ImportSelectFormat(ImportFormat::Csv));
        let _ = app.update(Message::ImportFilePathChanged(
            csv_path.to_string_lossy().into_owned(),
        ));
        let _ = app.update(Message::ImportParseFilePreview);
        let modal = app.import_modal.as_ref().expect("preview step");
        assert_eq!(modal.step, ImportStep::Preview);
        assert_eq!(modal.preview_hosts.len(), 2);

        // Uncheck second host and commit
        let _ = app.update(Message::ImportTogglePreviewItem(1));
        let _ = app.update(Message::ImportCommitSelected);
        assert!(app.import_modal.is_none());
        assert!(app
            .hosts
            .iter()
            .any(|h| h.label == "edge-1" && h.port == Some(2222)));
        assert!(!app.hosts.iter().any(|h| h.label == "edge-2"));
    }

    #[test]
    fn wave3_secondary_screens_fido2_pf_wizard_notes_tags_and_ansi_log_replay() {
        let mut app = test_app();

        // 1. Keychain: FIDO2 fails closed locally; Ed25519 generation & RemoveConfirmModal
        let _ = app.update(Message::OpenNewKeyDrawer(KeyDraftMode::Fido2));
        assert!(matches!(
            &app.drawer,
            Some(DrawerState::Key(d))
                if d.mode == KeyDraftMode::Fido2 && d.key_type == KeyType::EcdsaSk
        ));
        let _ = app.update(Message::KeyDraftLabel("yubikey-1".into()));
        let _ = app.update(Message::SaveKeyDraft);
        assert!(matches!(
            &app.drawer,
            Some(DrawerState::Key(d))
                if d.error.as_deref().is_some_and(|e| e.contains("FIDO2"))
        ));

        let _ = app.update(Message::KeyDraftModeChanged(KeyDraftMode::Generate));
        let _ = app.update(Message::KeyDraftType(KeyType::Ed25519));
        let _ = app.update(Message::SaveKeyDraft);
        assert_eq!(app.keys.len(), 1);
        let key_id = app.keys[0].id.clone();

        let _ = app.update(Message::OpenNewIdentityDrawer);
        let _ = app.update(Message::IdentityDraftLabel("ops".into()));
        let _ = app.update(Message::IdentityDraftUsername("ubuntu".into()));
        let _ = app.update(Message::IdentityDraftKey(Some(key_id.clone())));
        let _ = app.update(Message::SaveIdentityDraft);
        assert_eq!(app.identities.len(), 1);
        let ident_id = app.identities[0].id.clone();

        let _ = app.update(Message::PromptRemoveIdentity(ident_id));
        assert!(matches!(
            app.remove_confirm_modal,
            Some(RemoveConfirmModal::Identity(_))
        ));
        let _ = app.update(Message::ConfirmRemoveModalDelete);
        assert!(app.identities.is_empty());

        let _ = app.update(Message::PromptRemoveKey(key_id));
        let _ = app.update(Message::ConfirmRemoveModalDelete);
        assert!(app.keys.is_empty());

        // 2. Port Forwarding wizard & sort menu
        let _ = app.update(Message::OpenNewHostDrawer);
        let _ = app.update(Message::HostDraftLabel("bastion".into()));
        let _ = app.update(Message::HostDraftAddress("10.0.0.5".into()));
        let _ = app.update(Message::SaveHostDraft);

        let _ = app.update(Message::OpenNewPortForwardDrawer(None));
        assert!(matches!(
            &app.drawer,
            Some(DrawerState::PortForward(d)) if d.is_wizard && d.step == PfWizardStep::Type
        ));
        let _ = app.update(Message::PortForwardDraftType(PortForwardType::Remote));
        assert!(matches!(
            &app.drawer,
            Some(DrawerState::PortForward(d)) if d.bind_address == "0.0.0.0"
        ));
        let _ = app.update(Message::PortForwardDraftWizardStep(PfWizardStep::Label));
        let _ = app.update(Message::PortForwardDraftLabel("web-rev".into()));
        let _ = app.update(Message::PortForwardDraftBindPort("8080".into()));
        let _ = app.update(Message::PortForwardDraftTargetPort("3000".into()));
        let _ = app.update(Message::SavePortForwardDraft);
        assert_eq!(app.port_forwards.len(), 1);

        let _ = app.update(Message::SetPfSort(PfSortPref::Newest));
        assert_eq!(app.pf_sort, PfSortPref::Newest);
        assert!(!app.pf_sort_menu_open);

        // 3. Notes starts with empty right pane & filters by tag chip + 2-step confirm delete
        assert!(!app.notes_ui.is_editing);
        let _ = app.update(Message::NotesNew);
        assert!(app.notes_ui.is_editing);
        let _ = app.update(Message::NotesTitleChanged("DB Runbook".into()));
        let _ = app.update(Message::NotesTagsChanged("db, ops".into()));
        let _ = app.update(Message::NotesSave);
        let note_id = app.notes[0].id.clone();

        assert_eq!(app.note_tags(), vec!["db".to_string(), "ops".to_string()]);
        let _ = app.update(Message::NotesTagFilterChanged(Some("prod".into())));
        assert!(app.filtered_notes().is_empty());
        let _ = app.update(Message::NotesTagFilterChanged(Some("db".into())));
        assert_eq!(app.filtered_notes().len(), 1);

        let _ = app.update(Message::NotesArmDelete);
        assert!(app.notes_ui.confirm_delete);
        let _ = app.update(Message::NotesDelete(note_id));
        assert!(app.notes.is_empty());
        assert!(!app.notes_ui.is_editing);

        // 4. Logs: ANSI replay & 2-step Clear confirm & Saved filter
        let replayed = replay_ansi_log_lines("\x1b[32mgreen-ok\x1b[0m plain\nsecond line");
        assert_eq!(replayed.len(), 2);
        assert_eq!(replayed[0][0].text, "green-ok");
        assert_eq!(replayed[0][0].fg, CellColor::Indexed(2));
        assert_eq!(replayed[0][1].text, " plain");
        assert_eq!(replayed[1][0].text, "second line");

        let _ = app.update(Message::LogsToggleSortOrder);
        assert!(!app.logs_ui.sort_desc);
        let _ = app.update(Message::LogsToggleSavedOnly);
        assert!(app.logs_ui.saved_only);
        let _ = app.update(Message::LogsArmClear);
        assert!(app.logs_ui.confirm_clear);
        let _ = app.update(Message::LogsClearUnsaved);
        assert!(!app.logs_ui.confirm_clear);
    }

    #[test]
    fn wave4_settings_preferences_font_line_height_keychain_and_section_subtitles() {
        let mut app = test_app();
        assert_eq!(SettingsSection::ALL.len(), 10);
        for sec in SettingsSection::ALL {
            assert!(!sec.label().is_empty());
            assert!(!sec.subtitle().is_empty());
        }

        let _ = app.update(Message::SetCursorBlink(false));
        assert!(!app.settings.cursor_blink);

        let _ = app.update(Message::SetTerminalLineHeight(1.5));
        assert!((app.settings.terminal_line_height - 1.5).abs() < 0.01);

        let _ = app.update(Message::SetTerminalFontPreset(
            "Fira Code, Menlo, Consolas, monospace".into(),
        ));
        assert!(app.settings.terminal_font_family.starts_with("Fira Code"));

        let _ = app.update(Message::SettingsKeyImportDirInput("/tmp/keys".into()));
        let _ = app.update(Message::CommitTerminalSettings);
        assert_eq!(app.settings.key_import_dir, "/tmp/keys");

        let _ = app.update(Message::SetConfirmBeforeQuit(false));
        assert!(!app.data_draft.confirm_before_quit);

        let _ = app.update(Message::SettingsAutopilotMinutes(60));
        assert_eq!(app.data_draft.autopilot_minutes, 60);
    }

    #[test]
    fn wave5_sftp_history_bookmarks_menus_and_editor_controls() {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = dir.path().join("home");
        let sub = home.join("sub");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("data.json"), "{\"a\":1,\"b\":[2,3]}").unwrap();

        let mut app = test_app();
        app.sftp.home_dir = home.clone();
        app.sftp.user_data_dir = dir.path().join("data");
        fs::create_dir_all(&app.sftp.user_data_dir).unwrap();
        app.sftp.left.current_path = home.to_string_lossy().to_string();
        app.sftp.left.path_input = app.sftp.left.current_path.clone();

        let _ = app.update(Message::ActivateTab(ActiveTab::Sftp));
        let start = app.sftp.left.current_path.clone();
        let _ = app.update(Message::SftpNavigateTo(
            SftpPaneSide::Left,
            sub.to_string_lossy().to_string(),
        ));
        assert_eq!(app.sftp.left.history_back, vec![start.clone()]);

        let _ = app.update(Message::SftpNavigateBack(SftpPaneSide::Left));
        assert_eq!(app.sftp.left.current_path, start);
        assert_eq!(app.sftp.left.history_forward.len(), 1);

        let _ = app.update(Message::SftpNavigateForward(SftpPaneSide::Left));
        assert!(app.sftp.left.current_path.ends_with("sub"));

        let _ = app.update(Message::SftpToggleBookmarkCurrent(SftpPaneSide::Left));
        assert!(app.sftp.is_bookmarked(SftpPaneSide::Left));
        let _ = app.update(Message::SftpToggleActionsMenu(SftpPaneSide::Left));
        assert!(app.sftp.left.actions_menu_open);
        let _ = app.update(Message::SftpCloseMenus);
        assert!(!app.sftp.left.actions_menu_open);

        let json_entry = app
            .sftp
            .left
            .entries
            .iter()
            .find(|e| e.name == "data.json")
            .cloned()
            .expect("json entry");
        let _ = app.update(Message::SftpOpenEditFile(SftpPaneSide::Left, json_entry));
        let win_id = app
            .sftp_editors
            .first()
            .expect("expected SftpEditorDoc window")
            .window_id;
        let _ = app.update(Message::SftpEditorCommand(
            win_id,
            EditorCommand::ToggleWrap,
        ));
        let _ = app.update(Message::SftpEditorToggleFind(win_id));
        let _ = app.update(Message::SftpEditorFindQuery(win_id, "1".into()));
        let _ = app.update(Message::SftpEditorZoom(win_id, 2.0));
        let _ = app.update(Message::SftpEditorCommand(win_id, EditorCommand::Format));
        {
            let ed = app
                .sftp_editors
                .iter()
                .find(|e| e.window_id == win_id)
                .expect("editor doc");
            assert!(!ed.wrap_lines);
            assert!(ed.show_find);
            assert!((ed.font_size - 15.5).abs() < 0.01);
            assert!(ed.dirty);
            assert!(ed.content.text().contains('\n'));
        }
        let _ = app.update(Message::SftpEditorCommand(win_id, EditorCommand::Revert));
        let ed = app
            .sftp_editors
            .iter()
            .find(|e| e.window_id == win_id)
            .expect("editor doc");
        assert!(!ed.dirty);
    }

    #[test]
    fn wave6_terminal_split_menu_ai_composer_resize_and_hermes_click() {
        let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
        let _rt_guard = rt.enter();
        let mut app = test_app();
        app.open_local_tab();
        let tab_id = app.sessions[0].id;
        let pane_handle = app.sessions[0].focused_pane;

        // 1. Split target menu open/search/close + ClearTerminalPane + CursorBlinkTick
        let _ = app.update(Message::OpenSplitTargetMenu(
            tab_id,
            pane_handle,
            Axis::Vertical,
        ));
        assert!(app.split_menu.is_some());
        let _ = app.update(Message::SplitTargetSearchChanged("prod".into()));
        assert_eq!(app.split_menu_search, "prod");
        let _ = app.update(Message::SplitWithLocal);
        assert!(app.split_menu.is_none());
        assert_eq!(app.sessions[0].panes.len(), 2);

        let prev_blink = app.cursor_blink_on;
        let _ = app.update(Message::CursorBlinkTick);
        assert_ne!(app.cursor_blink_on, prev_blink);
        let _ = app.update(Message::ClearTerminalPane(tab_id, pane_handle));

        // 2. AI composer, mode menu, resize clamp, and settings shortcut
        let _ = app.update(Message::AiComposerAction(text_editor::Action::Edit(
            text_editor::Edit::Insert('h'),
        )));
        assert_eq!(app.ai_panel.input, "h");
        let _ = app.update(Message::AiToggleModeMenu);
        assert!(app.ai_mode_menu_open);
        let _ = app.update(Message::AiPanelResizeStart);
        assert!(app.ai_panel_resizing);
        app.window_width = 1280.0;
        let _ = app.update(Message::CursorMoved(Point::new(800.0, 200.0)));
        assert!((app.ai_panel_width - 480.0).abs() < 0.01);
        let _ = app.update(Message::GlobalMouseUp);
        assert!(!app.ai_panel_resizing);
        let _ = app.update(Message::OpenAiSettings);
        assert_eq!(app.active_tab, ActiveTab::Settings);
        assert_eq!(app.active_settings_section, SettingsSection::Ai);
        assert!(!app.ai_mode_menu_open);

        // 3. Hermes single vs double-click tracking
        let _ = app.update(Message::HermesSessionRowClick(
            "sess-1".into(),
            "Session 1".into(),
        ));
        assert!(app.hermes.last_session_click.is_some());

        drop(_rt_guard);
        rt.shutdown_background();
    }

    #[test]
    fn termius_and_tabby_import_wizard_previews_keys_passwords_and_commits() {
        let mut app = test_app();
        let dir = tempfile::tempdir().expect("tempdir");

        // 1. Termius JSON import with inline SSH key + identity password
        let generated = gema_crypto::generate_ssh_key(KeyType::Ed25519, "termius", None).unwrap();
        let pem_json = format!(
            "\"{}\"",
            generated
                .private_key_pem
                .as_str()
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('\n', "\\n")
        );
        let termius_path = dir.path().join("termius-export.json");
        fs::write(
            &termius_path,
            format!(
                r#"{{
                    "identities": [{{ "id": "id1", "username": "ops", "password": "termius-secret" }}],
                    "keys": [{{ "id": "k1", "label": "termius-ed25519", "private_key": {pem_json} }}],
                    "hosts": [
                        {{ "id": "h1", "label": "Termius Bastion", "address": "bastion.termius.local", "username": "jump", "key_id": "k1" }},
                        {{ "id": "h2", "label": "Termius App", "address": "10.8.8.1", "ssh_config": {{ "port": 2222, "identity_id": "id1" }}, "proxy_jump": "Termius Bastion" }}
                    ]
                }}"#
            ),
        )
        .unwrap();

        let _ = app.update(Message::OpenImportModal);
        let _ = app.update(Message::ImportSelectFormat(ImportFormat::Termius));
        let _ = app.update(Message::ImportFilePathChanged(
            termius_path.to_string_lossy().into_owned(),
        ));
        let _ = app.update(Message::ImportParseFilePreview);
        let modal = app.import_modal.as_ref().expect("termius preview");
        assert_eq!(modal.step, ImportStep::Preview);
        assert_eq!(modal.preview_hosts.len(), 2);
        assert_eq!(modal.preview_keys.len(), 1);
        assert!(modal.preview_hosts[1].has_password);

        let _ = app.update(Message::ImportCommitSelected);
        assert!(app.import_modal.is_none());
        assert_eq!(app.keys.len(), 1);
        assert_eq!(app.hosts.len(), 2);
        let app_host = app
            .hosts
            .iter()
            .find(|h| h.label == "Termius App")
            .expect("Termius App host");
        assert_eq!(app_host.port, Some(2222));
        assert!(app_host.jump_host_id.is_some());
        let secrets = app.store.get_host_secrets(&app_host.id).unwrap();
        assert_eq!(
            secrets.password.as_ref().map(|p| p.as_str()),
            Some("termius-secret")
        );

        // 2. Tabby config.yaml import with key/host toggling
        let tabby_path = dir.path().join("config.yaml");
        fs::write(
            &tabby_path,
            "version: 7\nprofiles:\n  - id: p1\n    type: ssh\n    name: Tabby Web\n    options:\n      host: 192.168.50.10\n      port: 2200\n      user: web\n      password: tabby-pw\n",
        )
        .unwrap();

        let _ = app.update(Message::OpenImportModal);
        let _ = app.update(Message::ImportSelectFormat(ImportFormat::Tabby));
        let _ = app.update(Message::ImportFilePathChanged(
            tabby_path.to_string_lossy().into_owned(),
        ));
        let _ = app.update(Message::ImportParseFilePreview);
        let modal = app.import_modal.as_ref().expect("tabby preview");
        assert_eq!(modal.step, ImportStep::Preview);
        assert_eq!(modal.preview_hosts.len(), 1);
        assert_eq!(modal.preview_hosts[0].label, "Tabby Web");
        assert!(modal.preview_hosts[0].has_password);

        let _ = app.update(Message::ImportCommitSelected);
        assert!(app
            .hosts
            .iter()
            .any(|h| h.label == "Tabby Web" && h.port == Some(2200)));
    }

    #[test]
    fn notes_editor_context_menu_actions_select_all_cut_and_paste() {
        let mut app = test_app();
        let _ = app.update(Message::NotesNew);
        let _ = app.update(Message::NotesEditorAction(text_editor::Action::Edit(
            text_editor::Edit::Paste(Arc::new("hello world".to_string())),
        )));
        assert_eq!(app.notes_ui.editor.text().trim(), "hello world");

        let _ = app.update(Message::NotesEditorSelectAll);
        let _ = app.update(Message::NotesEditorCut);
        assert!(app.notes_ui.editor.text().trim().is_empty());
        assert!(app.notes_ui.dirty);

        let _ = app.update(Message::NotesClipboardRead(Some("pasted text".to_string())));
        assert_eq!(app.notes_ui.editor.text().trim(), "pasted text");
        assert!(app.notes_ui.dirty);
    }

    #[test]
    fn host_card_hover_and_leave_track_hovered_host_safely() {
        let mut app = test_app();
        assert!(app.hovered_host_id.is_none());

        let _ = app.update(Message::HoverHostCard("h1".to_string()));
        assert_eq!(app.hovered_host_id.as_deref(), Some("h1"));

        let _ = app.update(Message::HoverHostCard("h2".to_string()));
        let _ = app.update(Message::LeaveHostCard("h1".to_string()));
        assert_eq!(app.hovered_host_id.as_deref(), Some("h2"));

        let _ = app.update(Message::LeaveHostCard("h2".to_string()));
        assert!(app.hovered_host_id.is_none());
    }

    #[test]
    fn ai_composer_and_panel_unfocus_terminal_keyboard_until_terminal_clicked() {
        let mut app = test_app();
        let pane = PaneSession::new(
            1,
            "local".into(),
            SessionTarget::Local,
            PaneStatus::Connected,
        );
        let (panes, pane_handle) = pane_grid::State::new(pane);
        app.sessions.push(SessionTab {
            id: 1,
            title: "local".into(),
            custom_title: None,
            owner_window: None,
            panes,
            focused_pane: pane_handle,
        });
        app.active_tab = ActiveTab::Session(1);

        assert!(app.terminal_receives_keyboard(true, false));

        let _ = app.update(Message::AiComposerAction(text_editor::Action::Click(
            Point::ORIGIN,
        )));
        assert!(!app.terminal_receives_keyboard(true, false));

        let _ = app.update(Message::FocusAiPanel);
        assert!(!app.terminal_receives_keyboard(true, false));

        let _ = app.update(Message::Terminal(
            1,
            TerminalMessage::StartSelection(pane_handle, 0, 0),
        ));
        assert!(app.terminal_receives_keyboard(true, false));

        let _ = app.update(Message::ToggleAiPanel);
        assert!(app.ai_panel.open);
        assert!(!app.terminal_receives_keyboard(true, false));

        let _ = app.update(Message::ToggleAiPanel);
        assert!(!app.ai_panel.open);
        assert!(app.terminal_receives_keyboard(true, false));
    }

    #[test]
    fn terminal_drawer_theme_overrides_host_and_group_themes_and_persists() {
        let mut app = test_app();

        // Create group with theme = "novel" and a child host inheriting it.
        let _ = app.update(Message::OpenNewGroupDrawer);
        let _ = app.update(Message::GroupDraftName("Novel Group".to_string()));
        let _ = app.update(Message::GroupDraftTheme(Some("novel".to_string())));
        let _ = app.update(Message::SaveGroupDraft);
        let group_id = app
            .groups
            .iter()
            .find(|g| g.name == "Novel Group")
            .expect("group saved")
            .id
            .clone();

        let _ = app.update(Message::OpenNewHostDrawer);
        let _ = app.update(Message::HostDraftLabel("group-host".to_string()));
        let _ = app.update(Message::HostDraftAddress("10.0.10.1".to_string()));
        let _ = app.update(Message::HostDraftGroup(Some(group_id)));
        let _ = app.update(Message::SaveHostDraft);
        let group_host_id = app
            .hosts
            .iter()
            .find(|h| h.label == "group-host")
            .expect("group host saved")
            .id
            .clone();

        // Create a standalone host with explicit per-host theme = "novel".
        let _ = app.update(Message::OpenNewHostDrawer);
        let _ = app.update(Message::HostDraftLabel("standalone-host".to_string()));
        let _ = app.update(Message::HostDraftAddress("10.0.10.2".to_string()));
        let _ = app.update(Message::HostDraftTheme(Some("novel".to_string())));
        let _ = app.update(Message::SaveHostDraft);
        let standalone_host_id = app
            .hosts
            .iter()
            .find(|h| h.label == "standalone-host")
            .expect("standalone host saved")
            .id
            .clone();

        // Tab 1: standalone host initially resolves to "novel".
        let pane1 = PaneSession::new(
            1,
            "standalone-host".into(),
            SessionTarget::SavedHost(standalone_host_id.clone()),
            PaneStatus::Connected,
        );
        let (panes1, focused1) = pane_grid::State::new(pane1);
        app.sessions.push(SessionTab {
            id: 101,
            title: "standalone-host".into(),
            custom_title: None,
            owner_window: None,
            panes: panes1,
            focused_pane: focused1,
        });
        assert_eq!(
            app.resolve_pane_theme(app.sessions[0].panes.get(focused1).unwrap())
                .id,
            "novel"
        );

        let _ = app.update(Message::SetActiveTerminalTheme(
            101,
            "tokyo-night".to_string(),
        ));
        assert_eq!(app.settings.terminal_theme, "tokyo-night");
        let standalone = app
            .hosts
            .iter()
            .find(|h| h.id == standalone_host_id)
            .unwrap();
        assert_eq!(standalone.theme, None);
        assert_eq!(
            app.resolve_pane_theme(app.sessions[0].panes.get(focused1).unwrap())
                .id,
            "tokyo-night"
        );

        // Tab 2: host inside "novel" group initially inherits "novel".
        let pane2 = PaneSession::new(
            2,
            "group-host".into(),
            SessionTarget::SavedHost(group_host_id.clone()),
            PaneStatus::Connected,
        );
        let (panes2, focused2) = pane_grid::State::new(pane2);
        app.sessions.push(SessionTab {
            id: 102,
            title: "group-host".into(),
            custom_title: None,
            owner_window: None,
            panes: panes2,
            focused_pane: focused2,
        });
        assert_eq!(
            app.resolve_pane_theme(app.sessions[1].panes.get(focused2).unwrap())
                .id,
            "novel"
        );

        let _ = app.update(Message::SetActiveTerminalTheme(
            102,
            "tokyo-night".to_string(),
        ));
        let group_host = app.hosts.iter().find(|h| h.id == group_host_id).unwrap();
        assert_eq!(group_host.theme.as_deref(), Some("tokyo-night"));
        assert_eq!(
            app.resolve_pane_theme(app.sessions[1].panes.get(focused2).unwrap())
                .id,
            "tokyo-night"
        );

        let _ = app.update(Message::SetActiveTerminalTheme(102, "auto".to_string()));
        let group_host = app.hosts.iter().find(|h| h.id == group_host_id).unwrap();
        assert_eq!(group_host.theme.as_deref(), Some("auto"));
        let pane2_ref = app.sessions[1].panes.get(focused2).unwrap();
        assert_eq!(app.resolve_pane_raw_theme(pane2_ref), Some("auto"));
        assert_eq!(app.resolve_pane_theme(pane2_ref).id, "termius-dark");
    }

    #[test]
    fn group_card_hover_and_leave_track_hovered_group_safely() {
        let mut app = test_app();
        assert!(app.hovered_group_id.is_none());

        let _ = app.update(Message::HoverGroupCard("g1".to_string()));
        assert_eq!(app.hovered_group_id.as_deref(), Some("g1"));

        let _ = app.update(Message::HoverGroupCard("g2".to_string()));
        let _ = app.update(Message::LeaveGroupCard("g1".to_string()));
        assert_eq!(app.hovered_group_id.as_deref(), Some("g2"));

        let _ = app.update(Message::SelectGroup(Some("g2".to_string())));
        assert!(app.hovered_group_id.is_none());

        let _ = app.update(Message::HoverGroupCard("g2".to_string()));
        let _ = app.update(Message::LeaveGroupCard("g2".to_string()));
        assert!(app.hovered_group_id.is_none());

        let _ = app.update(Message::HoverGroupCard("g1".to_string()));
        let _ = app.update(Message::SelectSection(VaultSection::Hosts));
        assert!(app.hovered_group_id.is_none());

        let _ = app.update(Message::HoverGroupCard("g1".to_string()));
        let _ = app.update(Message::ActivateTab(ActiveTab::Settings));
        assert!(app.hovered_group_id.is_none());
    }

    #[test]
    fn data_and_keychain_native_picker_results_update_paths_and_handle_cancel() {
        let mut app = test_app();

        assert!(app
            .data_draft
            .export_path
            .ends_with("gema-backup.gema.json"));
        assert!(app
            .data_draft
            .import_path
            .ends_with("gema-backup.gema.json"));
        assert!(!app.data_draft.export_path.to_lowercase().contains("lintas"));
        assert!(!app.data_draft.import_path.to_lowercase().contains("lintas"));
        assert!(!ImportFormat::LintasJson
            .label()
            .to_lowercase()
            .contains("lintas"));
        assert!(!ImportFormat::LintasJson
            .badge_hint()
            .to_lowercase()
            .contains("lintas"));

        let _ = app.update(Message::DataExportPathPicked(
            NativePickerOutcome::Selected("/tmp/my-vault.gema.json".to_string()),
        ));
        assert_eq!(app.data_draft.export_path, "/tmp/my-vault.gema.json");

        let toasts_before = app.toasts.len();
        let _ = app.update(Message::DataExportPathPicked(
            NativePickerOutcome::Cancelled,
        ));
        assert_eq!(app.data_draft.export_path, "/tmp/my-vault.gema.json");
        assert_eq!(app.toasts.len(), toasts_before);

        let _ = app.update(Message::DataImportPathPicked(
            NativePickerOutcome::Selected("/tmp/restore.gema.json".to_string()),
        ));
        assert_eq!(app.data_draft.import_path, "/tmp/restore.gema.json");

        let _ = app.update(Message::CloudImportPathPicked(
            NativePickerOutcome::Selected("/tmp/inventory.ini".to_string()),
        ));
        assert_eq!(app.cloud_import.file_path, "/tmp/inventory.ini");

        let _ = app.update(Message::KeyImportDirPicked(NativePickerOutcome::Selected(
            "/tmp/my-keys".to_string(),
        )));
        assert_eq!(app.data_draft.key_import_dir_input, "/tmp/my-keys");

        let _ = app.update(Message::DataImportPathPicked(
            NativePickerOutcome::Unavailable,
        ));
        assert!(app.toasts.len() > toasts_before);
    }

    #[test]
    fn an_open_dialog_does_not_keep_gema_running() {
        let (close_dialog, dialog) = std::sync::mpsc::channel::<()>();
        let (quit, has_quit) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Runtime::new().unwrap();
            let (opened, is_open) = std::sync::mpsc::channel();
            runtime.spawn(on_own_thread(move || {
                opened.send(()).unwrap();
                let _ = dialog.recv();
            }));
            is_open.recv().unwrap();
            drop(runtime);
            quit.send(()).unwrap();
        });
        let result = has_quit.recv_timeout(std::time::Duration::from_secs(3));
        drop(close_dialog);
        assert!(result.is_ok(), "quitting waited for the dialog");
    }

    #[test]
    fn dialog_filters_are_understood() {
        assert_eq!(
            filter_extensions("Vault Backup (*.gema.json *.json) | *.gema.json *.json"),
            (
                "Vault Backup (*.gema.json *.json)",
                vec!["gema.json", "json"]
            )
        );
        assert_eq!(filter_extensions("Anything"), ("Anything", vec![]));
    }

    #[test]
    fn browse_buttons_report_a_missing_dialog_but_not_a_cancelled_one() {
        for picked in [
            Message::ImportBrowseFilePicked as fn(NativePickerOutcome) -> Message,
            Message::BrowseKeyFilePicked,
        ] {
            let mut app = test_app();
            let before = app.toasts.len();
            let _ = app.update(picked(NativePickerOutcome::Cancelled));
            assert_eq!(app.toasts.len(), before);
            let _ = app.update(picked(NativePickerOutcome::Unavailable));
            assert_eq!(app.toasts.len(), before + 1);
        }
    }

    #[test]
    fn focus_ai_composer_unfocuses_terminal_keyboard() {
        let mut app = test_app();
        let pane = PaneSession::new(
            1,
            "local".into(),
            SessionTarget::Local,
            PaneStatus::Connected,
        );
        let (panes, pane_handle) = pane_grid::State::new(pane);
        app.sessions.push(SessionTab {
            id: 1,
            title: "local".into(),
            custom_title: None,
            owner_window: None,
            panes,
            focused_pane: pane_handle,
        });
        app.active_tab = ActiveTab::Session(1);
        assert!(app.terminal_receives_keyboard(true, false));

        let _ = app.update(Message::FocusAiComposer);
        assert!(!app.terminal_keyboard_focused);
        assert!(!app.terminal_receives_keyboard(true, false));
    }

    #[test]
    fn sftp_editor_supports_multiple_independent_windows_and_focuses_duplicate_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = dir.path().join("home");
        let user_data = dir.path().join("appdata");
        let docs = home.join("docs");
        fs::create_dir_all(&docs).unwrap();
        fs::write(docs.join("one.txt"), "hello world\nsecond line").unwrap();
        fs::write(docs.join("two.json"), "{\"ok\":true}").unwrap();

        let store =
            Arc::new(VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).unwrap());
        let mut app = GemaApp::new_with_store(store).0;
        app.sftp.home_dir = home.clone();
        app.sftp.user_data_dir = user_data;
        let _ = app.update(Message::SftpNavigateTo(
            SftpPaneSide::Left,
            docs.to_string_lossy().to_string(),
        ));

        let one = app
            .sftp
            .left
            .entries
            .iter()
            .find(|e| e.name == "one.txt")
            .cloned()
            .expect("one.txt");
        let two = app
            .sftp
            .left
            .entries
            .iter()
            .find(|e| e.name == "two.json")
            .cloned()
            .expect("two.json");

        let _ = app.update(Message::SftpOpenEditFile(SftpPaneSide::Left, one.clone()));
        let _ = app.update(Message::SftpOpenEditFile(SftpPaneSide::Left, two));
        assert_eq!(app.sftp_editors.len(), 2);

        let win1 = app.sftp_editors[0].window_id;
        let win2 = app.sftp_editors[1].window_id;
        assert_ne!(win1, win2);
        assert_eq!(
            app.sftp_editors[0].content.text(),
            "hello world\nsecond line"
        );
        assert_eq!(app.sftp_editors[1].content.text(), "{\"ok\":true}");

        // Re-opening the same file must focus existing window rather than spawning a duplicate.
        let _ = app.update(Message::SftpOpenEditFile(SftpPaneSide::Left, one));
        assert_eq!(app.sftp_editors.len(), 2);

        assert_eq!(app.title_for_window(win1), "one.txt — Gema Editor");
        assert_eq!(app.title_for_window(win2), "two.json — Gema Editor");

        let _ = app.update(Message::SftpEditorAction(
            win1,
            text_editor::Action::Edit(text_editor::Edit::Insert('#')),
        ));
        assert!(app.sftp_editors[0].dirty);
        assert!(!app.sftp_editors[1].dirty);
        assert_eq!(app.title_for_window(win1), "● one.txt — Gema Editor");

        let _ = app.update(Message::SftpEditorCommand(win1, EditorCommand::Save));
        assert!(!app.sftp_editors[0].dirty);
        assert_eq!(app.title_for_window(win1), "one.txt — Gema Editor");
        assert!(fs::read_to_string(docs.join("one.txt"))
            .unwrap()
            .starts_with('#'));
        assert_eq!(app.sftp_editors[1].content.text(), "{\"ok\":true}");

        // Closing one editor window removes only that window.
        let _ = app.update(Message::WindowClosed(win1));
        assert_eq!(app.sftp_editors.len(), 1);
        assert_eq!(app.sftp_editors[0].window_id, win2);
    }

    /// Opens `text` as `name` in a file editor and returns the app and its window.
    fn app_with_editor(name: &str, text: &str) -> (GemaApp, window::Id, tempfile::TempDir) {
        let temp = tempfile::tempdir().expect("tempdir");
        let path = temp.path().join(name);
        fs::write(&path, text).unwrap();
        let mut app = test_app();
        app.sftp.home_dir = temp.path().to_path_buf();
        app.sftp.user_data_dir = temp.path().join("appdata");
        let _ = app.update(Message::SftpNavigateTo(
            SftpPaneSide::Left,
            temp.path().to_string_lossy().to_string(),
        ));
        let entry = app.sftp.left.entries.iter().find(|e| e.name == name);
        let entry = entry.cloned().expect("the file is listed");
        let _ = app.update(Message::SftpOpenEditFile(SftpPaneSide::Left, entry));
        let window = app.sftp_editors[0].window_id;
        (app, window, temp)
    }

    /// Runs `steps` against the real view of the editor window. Each step is a
    /// mouse position and the events to send there; messages are applied after it.
    fn drive_editor(app: &mut GemaApp, window: window::Id, steps: &[(Point, iced::Event)]) {
        use iced::advanced::{clipboard, mouse::Cursor};
        use iced_test::runtime::{user_interface::Cache, UserInterface};

        let size = Size::new(920.0, 680.0);
        let mut renderer = iced::futures::executor::block_on(
            <iced::Renderer as iced::advanced::renderer::Headless>::new(
                iced::Font::MONOSPACE,
                iced::Pixels(14.0),
                Some("tiny-skia"),
            ),
        )
        .expect("headless renderer");
        let mut cache = Cache::default();
        for (position, event) in steps {
            let mut messages = Vec::new();
            {
                let view = app.view_window(window);
                let mut ui = UserInterface::build(view, size, cache, &mut renderer);
                let _ = ui.update(
                    std::slice::from_ref(event),
                    Cursor::Available(*position),
                    &mut renderer,
                    &mut clipboard::Null,
                    &mut messages,
                );
                cache = ui.into_cache();
            }
            for message in messages {
                let _ = app.update(message);
            }
        }
        // Lays the last changes out.
        let view = app.view_window(window);
        let _ = UserInterface::build(view, size, cache, &mut renderer);
    }

    #[test]
    fn selecting_past_the_edge_of_the_editor_scrolls_while_the_mouse_is_held() {
        let text: Vec<String> = (1..=300).map(|i| format!("line {i}")).collect();
        let (mut app, window, _temp) = app_with_editor("long.txt", &text.join("\n"));
        let inside = Point::new(200.0, 300.0);
        let below = Point::new(200.0, 675.0);
        let above = Point::new(200.0, 5.0);
        let moved = |position| {
            (
                position,
                iced::Event::Mouse(mouse::Event::CursorMoved { position }),
            )
        };
        let start = Instant::now();
        let redraw = |position, tick: u64| {
            let at = start + Duration::from_millis(tick * 60);
            (
                position,
                iced::Event::Window(window::Event::RedrawRequested(at)),
            )
        };
        let button = |event| (inside, iced::Event::Mouse(event));

        let mut steps = vec![
            moved(inside),
            button(mouse::Event::ButtonPressed(mouse::Button::Left)),
            moved(below),
        ];
        steps.extend((1..=40).map(|tick| redraw(below, tick)));
        drive_editor(&mut app, window, &steps);
        let cursor = app.sftp_editors[0].content.cursor();
        let anchor = cursor.selection.expect("text is selected").line;
        assert!(anchor < 30, "{cursor:?}");
        assert!(cursor.position.line > 60, "{cursor:?}");

        // Back up, over the start of the selection to the first line.
        let mut steps = vec![
            moved(inside),
            button(mouse::Event::ButtonPressed(mouse::Button::Left)),
            moved(above),
        ];
        steps.extend((41..=140).map(|tick| redraw(above, tick)));
        steps.push(button(mouse::Event::ButtonReleased(mouse::Button::Left)));
        steps.push(moved(below));
        steps.extend((141..=150).map(|tick| redraw(below, tick)));
        drive_editor(&mut app, window, &steps);
        let cursor = app.sftp_editors[0].content.cursor();
        assert_eq!(cursor.position.line, 0, "{cursor:?}");
        assert!(cursor.selection.expect("text is selected").line > 30);
    }

    fn run(app: &mut GemaApp, window: window::Id, command: EditorCommand) {
        let _ = app.update(Message::SftpEditorCommand(window, command));
    }

    fn type_text(app: &mut GemaApp, window: window::Id, text: &str) {
        for ch in text.chars() {
            let insert = text_editor::Action::Edit(text_editor::Edit::Insert(ch));
            let _ = app.update(Message::SftpEditorAction(window, insert));
        }
    }

    #[test]
    fn editor_commands_change_the_file_and_can_be_undone() {
        let text = "fn a() {}\nfn b() {}\n";
        let (mut app, window, _temp) = app_with_editor("main.rs", text);
        let shown = |app: &GemaApp| app.sftp_editors[0].content.text();

        run(&mut app, window, EditorCommand::ToggleComment);
        assert_eq!(shown(&app), "// fn a() {}\nfn b() {}\n");
        assert!(app.sftp_editors[0].dirty);
        run(&mut app, window, EditorCommand::MoveLineDown);
        assert_eq!(shown(&app), "fn b() {}\n// fn a() {}\n");
        run(&mut app, window, EditorCommand::Undo);
        run(&mut app, window, EditorCommand::Undo);
        assert_eq!(shown(&app), text);
        assert!(!app.sftp_editors[0].dirty, "undone back to the saved file");
        run(&mut app, window, EditorCommand::Redo);
        assert_eq!(shown(&app), "// fn a() {}\nfn b() {}\n");

        // Reverting and formatting can be undone too.
        type_text(&mut app, window, "xy");
        run(&mut app, window, EditorCommand::Revert);
        assert_eq!(shown(&app), text);
        assert!(!app.sftp_editors[0].dirty);
        run(&mut app, window, EditorCommand::Undo);
        assert!(shown(&app).contains("xy"));

        // Tab over several lines indents them instead of replacing them.
        run(&mut app, window, EditorCommand::Revert);
        run(&mut app, window, EditorCommand::SelectAll);
        let _ = app.update(Message::SftpEditorPressTab(window));
        assert_eq!(shown(&app), "    fn a() {}\n    fn b() {}\n");
        run(&mut app, window, EditorCommand::Outdent);
        assert_eq!(shown(&app), text);
        run(&mut app, window, EditorCommand::SelectAll);
        run(&mut app, window, EditorCommand::Cut);
        assert_eq!(shown(&app), "");
    }

    #[test]
    fn json_is_never_commented() {
        let (mut app, window, _temp) = app_with_editor("data.json", "{\"a\": 1}");
        run(&mut app, window, EditorCommand::ToggleComment);
        let ed = &app.sftp_editors[0];
        assert_eq!(ed.content.text(), "{\"a\": 1}");
        assert!(!ed.dirty && !ed.can_run(EditorCommand::ToggleComment));
        assert_eq!(ed.status_note.as_deref(), Some("JSON has no comments"));
    }

    #[test]
    fn the_right_click_menu_opens_at_the_mouse_and_runs_commands() {
        let (mut app, window, _temp) = app_with_editor("a.txt", "one\ntwo\nthree");
        let click = |position, button| {
            [
                iced::Event::Mouse(mouse::Event::CursorMoved { position }),
                iced::Event::Mouse(mouse::Event::ButtonPressed(button)),
                iced::Event::Mouse(mouse::Event::ButtonReleased(button)),
            ]
            .map(|event| (position, event))
        };
        let at = Point::new(300.0, 100.0);
        drive_editor(&mut app, window, &click(at, mouse::Button::Right));
        assert_eq!(app.sftp_editors[0].menu, Some(at));
        assert!(!app.sftp_editors[0].can_run(EditorCommand::Copy));
        // Select All is the sixth entry, below the first divider.
        let select_all = Point::new(at.x + 40.0, at.y + 6.0 + 5.5 * 27.0 + 9.0);
        drive_editor(&mut app, window, &click(select_all, mouse::Button::Left));
        let ed = &app.sftp_editors[0];
        assert_eq!(ed.menu, None);
        assert_eq!(
            ed.content.selected_text().as_deref(),
            Some("one\ntwo\nthree")
        );

        // A right click on the selection keeps it.
        let on_text = Point::new(70.0, 90.0);
        drive_editor(&mut app, window, &click(on_text, mouse::Button::Right));
        assert!(app.sftp_editors[0].can_run(EditorCommand::Copy));
        let escape = keyboard::Key::Named(keyboard::key::Named::Escape);
        let _ = app.update(Message::WindowKeyPressed(
            window,
            escape,
            keyboard::Modifiers::NONE,
        ));
        assert_eq!(app.sftp_editors[0].menu, None);
    }

    #[test]
    fn closing_an_editor_window_asks_about_unsaved_changes() {
        let (mut app, window, temp) = app_with_editor("a.txt", "one");
        type_text(&mut app, window, "x");
        let _ = app.update(Message::WindowCloseRequested(window));
        assert!(app.sftp_editors[0].confirms_close);
        let _ = app.update(Message::SftpEditorCancelClose(window));
        assert!(!app.sftp_editors[0].confirms_close);
        let _ = app.update(Message::WindowCloseRequested(window));
        let _ = app.update(Message::SftpEditorSaveAndClose(window));
        assert!(app.sftp_editors.is_empty());
        assert_eq!(
            fs::read_to_string(temp.path().join("a.txt")).unwrap(),
            "xone"
        );

        let (mut app, window, _temp) = app_with_editor("b.txt", "one");
        let _ = app.update(Message::WindowCloseRequested(window));
        assert!(app.sftp_editors.is_empty(), "nothing to ask about");
    }

    #[test]
    fn a_file_that_cannot_be_saved_keeps_its_window() {
        let (mut app, window, temp) = app_with_editor("a.txt", "one");
        type_text(&mut app, window, "x");
        fs::remove_file(temp.path().join("a.txt")).unwrap();
        fs::create_dir(temp.path().join("a.txt")).unwrap();
        let _ = app.update(Message::SftpEditorSaveAndClose(window));
        let ed = &app.sftp_editors[0];
        assert!(ed.dirty && ed.error.is_some() && !ed.closes_when_saved);
    }

    #[test]
    fn quitting_waits_for_unsaved_editors() {
        let (mut app, window, _temp) = app_with_editor("a.txt", "one");
        type_text(&mut app, window, "x");
        let main = window::Id::unique();
        app.main_window_id = Some(main);
        let _ = app.update(Message::WindowClosed(main));
        assert!(app.sftp_editors[0].confirms_close && app.quits_after_editors);
        // The main window is gone, so Gema still ends with this editor.
        let _ = app.update(Message::SftpEditorCancelClose(window));
        assert!(app.quits_after_editors);
        let _ = app.update(Message::SftpEditorClose(window));
        assert!(app.sftp_editors.is_empty());
    }

    #[test]
    fn a_remote_file_is_saved_when_the_server_says_so() {
        let (mut app, _, _temp) = app_with_editor("a.txt", "local");
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let side = SftpPaneSide::Right;
        let pane = app.sftp.pane_mut(side);
        pane.mode = SftpPaneMode::Remote {
            host_id: "h".into(),
            host_label: "h".into(),
        };
        pane.cmd_tx = Some(tx);
        pane.generation = 7;
        let _ =
            app.open_sftp_editor_window(side, "/r.txt".into(), "r.txt".into(), "r".into(), false);
        let window = app.sftp_editors[1].window_id;
        let saved = |result| {
            Message::Bridge(BridgeEvent::SftpFileSaved {
                side,
                generation: 7,
                path: "/r.txt".into(),
                result,
            })
        };

        type_text(&mut app, window, "x");
        let _ = app.update(Message::SftpEditorSaveAndClose(window));
        assert!(
            matches!(rx.try_recv(), Ok(SftpCommand::WriteText { content, .. }) if content == "xr")
        );
        assert!(app.sftp_editors[1].dirty, "not saved before the answer");
        let _ = app.update(saved(Err("disk full".into())));
        let ed = &app.sftp_editors[1];
        assert!(ed.dirty && ed.error.as_deref() == Some("Not saved: disk full"));

        let _ = app.update(Message::SftpEditorSaveAndClose(window));
        let _ = app.update(saved(Ok(())));
        assert_eq!(app.sftp_editors.len(), 1, "saved and closed");
    }

    #[test]
    fn multi_language_auto_formatter_handles_json_brace_markup_sql_and_python() {
        let json = pretty_format_editor_content("config.json", r#"{"b":[1,2],"a":{"x":true}}"#);
        assert_eq!(
            json,
            "{\n  \"a\": {\n    \"x\": true\n  },\n  \"b\": [\n    1,\n    2\n  ]\n}\n"
        );

        let jsonc = pretty_format_editor_content("settings.jsonc", r#"{"empty":{},"arr":[1,2]}"#);
        assert!(jsonc.contains("\"empty\": {}"));
        assert!(jsonc.ends_with('\n'));

        let nginx = pretty_format_editor_content(
            "nginx.conf",
            "server {\nlisten 80;\nlocation / {\nproxy_pass http://127.0.0.1:8080; # {ignored}\n}\n}",
        );
        assert_eq!(
            nginx,
            "server {\n  listen 80;\n  location / {\n    proxy_pass http://127.0.0.1:8080; # {ignored}\n  }\n}\n"
        );

        let rust = pretty_format_editor_content(
            "main.rs",
            "fn main() {\nlet s = \"}\";\nprintln!(\"{s}\");\n}",
        );
        assert_eq!(
            rust,
            "fn main() {\n    let s = \"}\";\n    println!(\"{s}\");\n}\n"
        );

        let html = pretty_format_editor_content(
            "index.html",
            "<html><head><meta charset=\"utf-8\"><title>Gema</title></head><body><p>Hi</p><br></body></html>",
        );
        assert!(html.contains("<html>\n  <head>\n    <meta"));
        assert!(html.contains("  <body>\n    <p>Hi</p>\n    <br>\n  </body>\n</html>\n"));

        let sql = pretty_format_editor_content(
            "query.sql",
            "select id, 'from user' from users where active = true;",
        );
        assert_eq!(
            sql,
            "SELECT id, 'from user' FROM users WHERE active = TRUE;\n"
        );

        let py =
            pretty_format_editor_content("app.py", "def hi():  \r\n    return 1  \r\n\r\n\r\n");
        assert_eq!(py, "def hi():\n    return 1\n");
    }

    #[test]
    fn sftp_editor_tab_auto_indent_and_window_resize_work() {
        let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
        let _rt_guard = rt.enter();
        let temp = tempfile::tempdir().expect("tempdir");
        let docs = temp.path().join("docs");
        fs::create_dir_all(&docs).unwrap();
        fs::write(docs.join("main.rs"), "fn main() {").unwrap();

        let mut app = test_app();
        app.sftp.home_dir = temp.path().to_path_buf();
        let _ = app.update(Message::SftpNavigateTo(
            SftpPaneSide::Left,
            docs.to_string_lossy().to_string(),
        ));
        let entry = app
            .sftp
            .left
            .entries
            .iter()
            .find(|e| e.name == "main.rs")
            .cloned()
            .expect("main.rs entry");
        let _ = app.update(Message::SftpOpenEditFile(SftpPaneSide::Left, entry));
        let win_id = app.sftp_editors[0].window_id;

        let _ = app.update(Message::WindowResizedFor(win_id, 1280.0, 720.0));
        assert!((app.sftp_editors[0].window_width - 1280.0).abs() < 0.01);
        assert!((app.sftp_editors[0].window_height - 720.0).abs() < 0.01);

        let _ = app.update(Message::SftpEditorAction(
            win_id,
            text_editor::Action::Move(text_editor::Motion::End),
        ));
        let _ = app.update(Message::SftpEditorAutoIndentEnter(win_id));
        assert_eq!(app.sftp_editors[0].content.text(), "fn main() {\n    ");

        let _ = app.update(Message::SftpEditorPressTab(win_id));
        assert_eq!(app.sftp_editors[0].content.text(), "fn main() {\n        ");
        assert_eq!(app.sftp_editors[0].line_count, 2);
        assert_eq!(app.sftp_editors[0].longest_line_cols, 11);

        // Large file cached metrics and vertical scroll tracking
        let big_body = (1..=300)
            .map(|i| format!("line_{i:03} = \"val\""))
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(docs.join("big.toml"), &big_body).unwrap();
        let _ = app.update(Message::SftpRefresh(SftpPaneSide::Left));
        let big_entry = app
            .sftp
            .left
            .entries
            .iter()
            .find(|e| e.name == "big.toml")
            .cloned()
            .expect("big.toml entry");
        let _ = app.update(Message::SftpOpenEditFile(SftpPaneSide::Left, big_entry));
        let big_win = app.sftp_editors[1].window_id;
        assert_eq!(app.sftp_editors[1].line_count, 300);
        let top_line = |app: &GemaApp| app.sftp_editors[1].content.line_tops()[0].0;

        drive_editor(&mut app, big_win, &[]);
        let _ = app.update(Message::SftpEditorScrollToLine(big_win, 120));
        drive_editor(&mut app, big_win, &[]);
        assert_eq!(top_line(&app), 120);
        let _ = app.update(Message::SftpEditorAction(
            big_win,
            text_editor::Action::Scroll { lines: -10 },
        ));
        drive_editor(&mut app, big_win, &[]);
        assert_eq!(top_line(&app), 110);
    }

    #[test]
    fn sftp_hidden_files_toggle_and_dot_env_edit_workflow() {
        let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
        let _rt_guard = rt.enter();
        let temp = tempfile::tempdir().expect("tempdir");
        let proj = temp.path().join("project");
        fs::create_dir_all(&proj).unwrap();
        fs::write(proj.join("README.md"), "# Project\n").unwrap();
        fs::write(proj.join(".env"), "APP_PORT=8080\nDB_HOST=127.0.0.1\n").unwrap();

        let mut app = test_app();
        app.sftp.home_dir = temp.path().to_path_buf();
        let _ = app.update(Message::SftpNavigateTo(
            SftpPaneSide::Left,
            proj.to_string_lossy().to_string(),
        ));

        // Hidden by default
        assert!(!app.sftp.left.show_hidden);
        assert!(app
            .sftp
            .left
            .visible_entries()
            .iter()
            .all(|e| e.name != ".env"));

        // Toolbar / menu toggle reveals .env
        let _ = app.update(Message::SftpToggleHidden(SftpPaneSide::Left));
        assert!(app.sftp.left.show_hidden);
        let dot_env = app
            .sftp
            .left
            .visible_entries()
            .into_iter()
            .find(|e| e.name == ".env")
            .cloned()
            .expect(".env visible after toggle");

        // Opening .env works cleanly and resolves Config language
        let _ = app.update(Message::SftpOpenEditFile(SftpPaneSide::Left, dot_env));
        assert_eq!(app.sftp_editors.len(), 1);
        assert!(app.sftp_editors[0].content.text().contains("APP_PORT=8080"));
        assert_eq!(
            crate::views::code_highlight::CodeLanguage::from_filename(
                &app.sftp_editors[0].filename
            ),
            crate::views::code_highlight::CodeLanguage::IniConfig
        );

        // Shortcut toggles hidden files ONLY on ActiveTab::Sftp, never inside Terminal
        app.active_tab = ActiveTab::Sftp;
        let _ = app.update(Message::SftpToggleHiddenAll);
        assert!(!app.sftp.left.show_hidden);
        assert!(!app.sftp.right.show_hidden);
        let _ = app.update(Message::SftpToggleHiddenAll);
        assert!(app.sftp.left.show_hidden);
        assert!(app.sftp.right.show_hidden);
    }

    #[test]
    fn ai_approval_card_supports_edit_critical_double_confirm_and_reject() {
        use gema_ai::tools::{ApprovalDecision, PendingToolApproval};

        let mut app = test_app();

        // 1) Non-critical command approval allows editing and sends Approve on single click
        let (tx1, rx1) = oneshot::channel();
        let _ = app.handle_bridge_event(BridgeEvent::AiApprovalRequested(PendingAiApproval {
            info: PendingToolApproval {
                id: "s1".into(),
                round: 1,
                tool_name: "run_command".into(),
                target: "systemctl restart nginx".into(),
                reason: "Apply config".into(),
                tier: CommandTier::Change,
                critical_reason: None,
                diff_preview: None,
                editable_command: true,
            },
            reply_tx: Arc::new(Mutex::new(Some(tx1))),
        }));
        assert!(app.ai_pending_approval.is_some());

        let _ = app.update(Message::AiApprovalEditCommand(
            "systemctl reload nginx".into(),
        ));
        let _ = app.update(Message::AiApprovePending);
        assert!(app.ai_pending_approval.is_none());
        assert_eq!(
            rx1.blocking_recv().expect("decision"),
            ApprovalDecision::Approve {
                edited_command: Some("systemctl reload nginx".into()),
            }
        );

        // 2) Critical action requires arming first, then confirms on second click
        let (tx2, rx2) = oneshot::channel();
        let _ = app.handle_bridge_event(BridgeEvent::AiApprovalRequested(PendingAiApproval {
            info: PendingToolApproval {
                id: "s2".into(),
                round: 2,
                tool_name: "run_command".into(),
                target: "systemctl disable sshd".into(),
                reason: "test".into(),
                tier: CommandTier::Critical,
                critical_reason: Some(gema_ai::classifier::CriticalReason::Dangerous),
                diff_preview: None,
                editable_command: true,
            },
            reply_tx: Arc::new(Mutex::new(Some(tx2))),
        }));

        let _ = app.update(Message::AiApprovePending);
        assert!(app
            .ai_pending_approval
            .as_ref()
            .is_some_and(|p| p.armed_critical));

        let _ = app.update(Message::AiApprovePending);
        assert!(app.ai_pending_approval.is_none());
        assert_eq!(
            rx2.blocking_recv().expect("critical decision"),
            ApprovalDecision::Approve {
                edited_command: None,
            }
        );

        // 3) Reject clears card and resumes paused loop with Reject
        let (tx3, rx3) = oneshot::channel();
        let _ = app.handle_bridge_event(BridgeEvent::AiApprovalRequested(PendingAiApproval {
            info: PendingToolApproval {
                id: "s3".into(),
                round: 2,
                tool_name: "write_file".into(),
                target: "/etc/nginx/nginx.conf".into(),
                reason: "edit".into(),
                tier: CommandTier::Destructive,
                critical_reason: None,
                diff_preview: Some("--- a/x\n+++ b/x".into()),
                editable_command: false,
            },
            reply_tx: Arc::new(Mutex::new(Some(tx3))),
        }));
        let _ = app.update(Message::AiRejectPending);
        assert!(app.ai_pending_approval.is_none());
        assert!(matches!(
            rx3.blocking_recv().expect("reject decision"),
            ApprovalDecision::Reject { .. }
        ));
    }

    #[test]
    fn ai_chat_context_persists_separate_threads_per_host() {
        let mut app = test_app();

        let p1 = PaneSession::new(
            10,
            "ubuntu-web".into(),
            SessionTarget::SavedHost("host-ubuntu".into()),
            PaneStatus::Connected,
        );
        let (panes1, focus1) = pane_grid::State::new(p1);
        app.sessions.push(SessionTab {
            id: 1,
            title: "ubuntu-web".into(),
            custom_title: None,
            owner_window: None,
            panes: panes1,
            focused_pane: focus1,
        });

        let p2 = PaneSession::new(
            20,
            "mikrotik-core".into(),
            SessionTarget::SavedHost("host-mikrotik".into()),
            PaneStatus::Connected,
        );
        let (panes2, focus2) = pane_grid::State::new(p2);
        app.sessions.push(SessionTab {
            id: 2,
            title: "mikrotik-core".into(),
            custom_title: None,
            owner_window: None,
            panes: panes2,
            focused_pane: focus2,
        });

        let _ = app.update(Message::ActivateTab(ActiveTab::Session(1)));
        assert_eq!(app.ai_current_context_key, "host:host-ubuntu");
        app.ai_panel.messages.push(AiChatEntry {
            role: AiRole::User,
            raw_content: "Check nginx on ubuntu".into(),
            markdown_items: Vec::new(),
            commands: Vec::new(),
            steps: Vec::new(),
            expanded_steps: HashSet::new(),
        });

        let _ = app.update(Message::ActivateTab(ActiveTab::Session(2)));
        assert_eq!(app.ai_current_context_key, "host:host-mikrotik");
        assert!(app.ai_panel.messages.is_empty());
        app.ai_panel.messages.push(AiChatEntry {
            role: AiRole::User,
            raw_content: "Check BGP on mikrotik".into(),
            markdown_items: Vec::new(),
            commands: Vec::new(),
            steps: Vec::new(),
            expanded_steps: HashSet::new(),
        });

        let _ = app.update(Message::ActivateTab(ActiveTab::Session(1)));
        assert_eq!(app.ai_panel.messages.len(), 1);
        assert_eq!(
            app.ai_panel.messages[0].raw_content,
            "Check nginx on ubuntu"
        );
    }

    #[test]
    fn base64_and_workspace_search_helpers_work_safely() {
        assert_eq!(encode_base64(b"hello\n"), "aGVsbG8K");
        assert_eq!(shell_single_quote_escape("/tmp/a'b"), "/tmp/a'\\''b");

        let docs = vec![WorkspaceDocEntry {
            kind: "Note",
            title: "Nginx Troubleshooting".to_string(),
            tags: vec!["web".to_string()],
            body: "Run nginx -t before reload".to_string(),
        }];
        let res = search_workspace_docs(&docs, 1, "nginx");
        assert!(res.contains("Nginx Troubleshooting"));
        assert!(res.contains("Skipped 1 secret-titled"));
        assert!(is_secret_titled_doc("Key + Token", &[]));
    }

    #[test]
    fn share_viewer_input_is_blocked_in_view_only_and_allowed_in_interactive() {
        let rt = tokio::runtime::Runtime::new().expect("tokio");
        let _guard = rt.enter();
        let mut app = test_app();

        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
        let (out_tx, _out_rx) = mpsc::unbounded_channel();
        let mut pane = PaneSession::new(
            77,
            "prod-web".into(),
            SessionTarget::Local,
            PaneStatus::Connected,
        );
        pane.cmd_tx = Some(cmd_tx);
        let (panes, focus) = pane_grid::State::new(pane);
        app.sessions.push(SessionTab {
            id: 5,
            title: "prod-web".into(),
            custom_title: None,
            owner_window: None,
            panes,
            focused_pane: focus,
        });
        app.active_shares.insert(
            77,
            ActiveShareState {
                share_id: "share123".into(),
                public_url: "https://sync.example.com/s/share123".into(),
                server_url: "https://sync.example.com".into(),
                mode: ShareAccessMode::ViewOnly,
                viewer_count: 1,
                expires_at: "2026-12-18 16:30 UTC".into(),
                out_tx,
            },
        );

        let _ = app.handle_bridge_event(BridgeEvent::ShareViewerInput {
            tab_id: 5,
            pane_id: 77,
            bytes: b"rm -rf /tmp/x\r".to_vec(),
        });
        assert!(
            cmd_rx.try_recv().is_err(),
            "ViewOnly share must reject viewer input at host"
        );

        let _ = app.handle_bridge_event(BridgeEvent::ShareModeUpdated {
            pane_id: 77,
            mode: ShareAccessMode::Interactive,
        });
        let _ = app.handle_bridge_event(BridgeEvent::ShareViewerInput {
            tab_id: 5,
            pane_id: 77,
            bytes: b"uname -a\r".to_vec(),
        });
        assert!(matches!(
            cmd_rx.try_recv(),
            Ok(SessionCommand::Write(b)) if b == b"uname -a\r"
        ));
    }

    #[test]
    fn closing_session_tab_stops_and_clears_active_share() {
        let rt = tokio::runtime::Runtime::new().expect("tokio");
        let _guard = rt.enter();
        let mut app = test_app();

        let (out_tx, mut out_rx) = mpsc::unbounded_channel();
        let pane = PaneSession::new(
            88,
            "local".into(),
            SessionTarget::Local,
            PaneStatus::Connected,
        );
        let (panes, focus) = pane_grid::State::new(pane);
        app.sessions.push(SessionTab {
            id: 9,
            title: "local".into(),
            custom_title: None,
            owner_window: None,
            panes,
            focused_pane: focus,
        });
        app.active_tab = ActiveTab::Session(9);
        app.active_shares.insert(
            88,
            ActiveShareState {
                share_id: "share999".into(),
                public_url: "https://sync.example.com/s/share999".into(),
                server_url: "https://sync.example.com".into(),
                mode: ShareAccessMode::ViewOnly,
                viewer_count: 2,
                expires_at: "2026-12-18 17:00 UTC".into(),
                out_tx,
            },
        );

        let _ = app.update(Message::CloseSessionTab(9));
        assert!(!app.active_shares.contains_key(&88));
        assert!(matches!(out_rx.try_recv(), Ok(ShareHostOutbound::Stop)));
    }

    #[test]
    fn browser_url_policy_rejects_dangerous_schemes_without_launching() {
        let mut app = test_app();
        for bad in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,<h1>x</h1>",
            "chrome://settings",
        ] {
            let _ = app.update(Message::BrowserOpenUrl(bad.to_string()));
            assert!(app.is_browser_active());
            let tab = app.active_browser_tab().expect("active browser tab");
            assert!(
                tab.current_url.is_empty(),
                "blocked URL {bad} must not become current_url"
            );
            assert!(
                tab.error.is_some(),
                "blocked URL {bad} must set validation error"
            );

            let _ = app.update(Message::BrowserUrlChanged(bad.to_string()));
            let _ = app.update(Message::BrowserNavigateSubmit);
            assert!(app
                .active_browser_tab()
                .expect("active tab")
                .current_url
                .is_empty());
        }
    }

    #[test]
    fn browser_debug_errors_opens_ai_drawer_in_browser_context() {
        let mut app = test_app();
        let _ = app.update(Message::BrowserOpenIncognito);
        let tab_id = app.active_browser_tab_id().expect("browser tab opened");
        let tab = app.browser.tab_mut(tab_id).expect("active tab");
        tab.current_url = "http://127.0.0.1:8080/dashboard".to_string();
        tab.console_logs.push(BrowserConsoleEntry {
            level: "error".into(),
            text: "Uncaught ReferenceError: initChart is not defined".into(),
        });
        tab.network_errors.push(BrowserNetworkError {
            method: "GET".into(),
            url: "http://127.0.0.1:8080/api/stats".into(),
            status: Some(502),
            reason: "HTTP 502".into(),
        });

        let _ = app.update(Message::BrowserDebugErrorsWithAi);
        assert!(app.ai_panel.open);
        assert!(app.browser.include_in_ai);
        assert_eq!(app.ai_current_context_key, format!("browser:tab:{tab_id}"));
        let last_msg = app
            .ai_panel
            .messages
            .last()
            .expect("debug prompt appended to AI chat");
        assert!(last_msg
            .raw_content
            .contains("http://127.0.0.1:8080/dashboard"));
        assert!(last_msg.raw_content.contains("1 console entries"));
        assert!(last_msg.raw_content.contains("1 network failures"));

        let (env, _, _, _) = app.build_ai_env_context();
        let bctx = env.browser_context.expect("browser context present");
        assert_eq!(bctx.url, "http://127.0.0.1:8080/dashboard");
        assert_eq!(bctx.console_errors.len(), 1);
        assert_eq!(bctx.network_errors.len(), 1);
    }

    #[test]
    fn browser_inspector_caps_logs_and_clears_cleanly() {
        let mut app = test_app();
        let _ = app.update(Message::BrowserOpenIncognito);
        let tab_id = app.active_browser_tab_id().expect("tab opened");
        for i in 0..100 {
            let _ = app.handle_bridge_event(BridgeEvent::Browser {
                tab_id,
                event: BrowserEvent::Console(BrowserConsoleEntry {
                    level: "log".into(),
                    text: format!("entry-{i}"),
                }),
            });
        }
        let tab = app.browser.tab(tab_id).expect("tab exists");
        assert_eq!(tab.console_logs.len(), MAX_BROWSER_CONSOLE_ENTRIES);
        assert_eq!(
            tab.console_logs.first().map(|e| e.text.as_str()),
            Some("entry-20")
        );

        for i in 0..75 {
            let _ = app.handle_bridge_event(BridgeEvent::Browser {
                tab_id,
                event: BrowserEvent::NetworkError(BrowserNetworkError {
                    method: "GET".into(),
                    url: format!("http://127.0.0.1:3000/item/{i}"),
                    status: Some(500),
                    reason: "HTTP 500".into(),
                }),
            });
        }
        let tab = app.browser.tab(tab_id).expect("tab exists");
        assert_eq!(tab.network_errors.len(), MAX_BROWSER_NETWORK_ERRORS);
        assert_eq!(
            tab.network_errors.first().map(|e| e.url.as_str()),
            Some("http://127.0.0.1:3000/item/25")
        );

        let _ = app.update(Message::BrowserClearInspector);
        let tab = app.browser.tab(tab_id).expect("tab exists");
        assert!(tab.console_logs.is_empty());
        assert!(tab.network_errors.is_empty());
    }

    #[test]
    fn persistent_browser_profile_reuses_data_dir_avoids_duplicates_and_clears() {
        let mut app = test_app();
        let _ = app.update(Message::OpenNewBrowserProfileDrawer);
        let _ = app.update(Message::BrowserProfileLabelChanged(
            "Facebook — Akun A".into(),
        ));
        let _ = app.update(Message::BrowserProfileUrlChanged("facebook.com".into()));
        let _ = app.update(Message::SaveBrowserProfile { open_after: false });
        assert_eq!(app.browser_profiles.len(), 1);
        let profile = app.browser_profiles[0].clone();
        assert_eq!(profile.url, "https://facebook.com/");

        // Open saved profile -> opens top-level ActiveTab::Browser with persistent profile dir
        let _ = app.update(Message::OpenBrowserProfile(profile.id.clone()));
        let t1 = match app.active_tab {
            ActiveTab::Browser(id) => id,
            other => panic!("expected ActiveTab::Browser, got {other:?}"),
        };
        let dir1 = app.browser.tab(t1).expect("tab 1").profile_dir.clone();
        assert_eq!(dir1, persistent_browser_profile_dir(&profile.id));
        assert_eq!(
            app.ai_current_context_key,
            format!("browser:profile:{}", profile.id)
        );

        // Opening the same profile again focuses the existing tab instead of colliding
        let _ = app.update(Message::BrowserOpenIncognito);
        assert!(app.browser.tabs.len() == 2);
        let _ = app.update(Message::OpenBrowserProfile(profile.id.clone()));
        assert_eq!(app.browser.tabs.len(), 2);
        assert_eq!(app.active_tab, ActiveTab::Browser(t1));

        // Closing the tab returns gracefully and keeps profile in VaultStore
        let _ = app.update(Message::BrowserCloseTab(t1));
        assert_eq!(app.browser_profiles.len(), 1);
        let _ = app.update(Message::OpenBrowserProfile(profile.id.clone()));
        let t3 = match app.active_tab {
            ActiveTab::Browser(id) => id,
            other => panic!("expected reopened Browser tab, got {other:?}"),
        };
        assert_eq!(app.browser.tab(t3).expect("reopened tab").profile_dir, dir1);

        // ClearBrowserProfileData closes open tab for that profile cleanly
        let _ = app.update(Message::ClearBrowserProfileData(profile.id.clone()));
        assert!(app.browser.tab_for_profile(&profile.id).is_none());

        // DeleteBrowserProfile removes profile completely
        let _ = app.update(Message::DeleteBrowserProfile(profile.id));
        assert!(app.browser_profiles.is_empty());
    }

    #[test]
    fn browser_tab_switch_toggles_screencast_active_and_acks_received_frames() {
        let mut app = test_app();
        let _ = app.update(Message::BrowserOpenIncognito);
        let t1 = app.active_browser_tab_id().expect("browser tab");

        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
        app.browser.tab_mut(t1).expect("tab 1").cmd_tx = Some(cmd_tx);

        // Receiving a decoded frame stores it with incrementing seq and sends ACK for backpressure
        let _ = app.handle_bridge_event(BridgeEvent::Browser {
            tab_id: t1,
            event: BrowserEvent::Frame(gema_browser::BrowserDecodedFrame {
                session_id: 7,
                width: 800,
                height: 600,
                rgba: Arc::new(vec![255u8; 800 * 600 * 4]),
            }),
        });
        assert_eq!(
            app.browser
                .tab(t1)
                .unwrap()
                .latest_frame
                .as_ref()
                .unwrap()
                .seq,
            1
        );
        assert!(matches!(
            cmd_rx.try_recv(),
            Ok(BrowserCommand::AckScreencastFrame(7))
        ));

        // CursorChanged updates tab cursor state
        let _ = app.handle_bridge_event(BridgeEvent::Browser {
            tab_id: t1,
            event: BrowserEvent::CursorChanged(BrowserCursor::Pointer),
        });
        assert_eq!(app.browser.tab(t1).unwrap().cursor, BrowserCursor::Pointer);

        // Switching away pauses background screencast
        let _ = app.update(Message::ActivateTab(ActiveTab::Vaults));
        assert!(!app.browser.tab(t1).unwrap().screencast_active);
        assert!(matches!(
            cmd_rx.try_recv(),
            Ok(BrowserCommand::SetScreencastActive(false))
        ));

        // Switching back resumes screencast
        let _ = app.update(Message::ActivateTab(ActiveTab::Browser(t1)));
        assert!(app.browser.tab(t1).unwrap().screencast_active);
        assert!(matches!(
            cmd_rx.try_recv(),
            Ok(BrowserCommand::SetScreencastActive(true))
        ));
    }

    #[test]
    fn ai_drawer_auto_scroll_tracks_user_scroll_and_resets_on_send_and_open() {
        let mut app = test_app();
        assert!(app.ai_panel.auto_scroll);

        let _ = app.update(Message::AiTimelineScrolled(0.45));
        assert!(!app.ai_panel.auto_scroll);

        let _ = app.update(Message::AiTimelineScrolled(0.97));
        assert!(app.ai_panel.auto_scroll);

        let _ = app.update(Message::AiTimelineScrolled(0.20));
        assert!(!app.ai_panel.auto_scroll);

        app.ai_panel.open = false;
        let _ = app.update(Message::ToggleAiPanel);
        assert!(app.ai_panel.open);
        assert!(app.ai_panel.auto_scroll);

        let _ = app.update(Message::AiTimelineScrolled(0.10));
        assert!(!app.ai_panel.auto_scroll);
        app.ai_panel.input = "check disk space".into();
        let _ = app.update(Message::AiSendPrompt);
        assert!(app.ai_panel.auto_scroll);
    }

    #[test]
    fn browser_context_menu_builds_contextual_items_and_focus_hygiene() {
        let mut app = test_app();
        let _ = app.update(Message::BrowserOpenIncognito);
        let tab_id = app.active_browser_tab_id().expect("browser tab");
        if let Some(tab) = app.browser.tab_mut(tab_id) {
            tab.current_url = "https://example.com/page".to_string();
            tab.focused = true;
        }

        // URL bar input and AI composer must blur active browser keyboard capture
        let _ = app.update(Message::BrowserUrlChanged(
            "https://example.com/next".into(),
        ));
        assert!(!app.browser.tab(tab_id).expect("tab").focused);

        let _ = app.update(Message::BrowserSurface(BrowserSurfaceMsg::Press {
            x: 100.0,
            y: 120.0,
            button: BrowserMouseButton::Left,
            buttons: 1,
            click_count: 1,
            modifiers: 0,
        }));
        assert!(app.browser.tab(tab_id).expect("tab").focused);

        let _ = app.update(Message::AiComposerAction(text_editor::Action::Edit(
            text_editor::Edit::Insert('a'),
        )));
        assert!(!app.browser.tab(tab_id).expect("tab").focused);

        // BrowserEvent::ContextMenu populates contextual actions
        let _ = app.handle_bridge_event(BridgeEvent::Browser {
            tab_id,
            event: BrowserEvent::ContextMenu(BrowserContextHit {
                x: 200,
                y: 300,
                selected_text: "selected snippet".to_string(),
                link_url: Some("https://example.com/target".to_string()),
                image_url: Some("https://cdn.example.com/pic.png".to_string()),
                is_editable: true,
                page_url: "https://example.com/page".to_string(),
            }),
        });
        let menu = app.context_menu.as_ref().expect("context menu open");
        let labels: Vec<&str> = menu.items.iter().map(|i| i.label.as_str()).collect();
        for expected in [
            "Copy",
            "Cut",
            "Paste",
            "Select All",
            "Ask AI about Selection",
            "Open Link in New Tab",
            "Copy Link Address",
            "Open Image in New Tab",
            "Copy Image Address",
            "Reload",
            "Copy Page URL",
            "Toggle Inspector",
        ] {
            assert!(
                labels.contains(&expected),
                "missing '{expected}' in {labels:?}"
            );
        }
    }

    #[test]
    fn toast_auto_dismisses_after_tone_duration_and_deduplicates_identical_messages() {
        let mut app = test_app();
        app.set_toast(ToastTone::Success, "Saved");
        let t0 = app.toasts[0].created_at;
        assert_eq!(app.toasts.len(), 1);

        // Deduplicating identical consecutive toast refreshes instead of stacking
        app.set_toast(ToastTone::Success, "Saved");
        assert_eq!(app.toasts.len(), 1);

        // Success toast stays alive at 2.9s and expires at 3.1s
        app.prune_expired_toasts(t0 + Duration::from_millis(2900));
        assert_eq!(app.toasts.len(), 1);
        app.prune_expired_toasts(t0 + Duration::from_millis(3100));
        assert!(app.toasts.is_empty());

        // Danger toast lasts 5s
        app.set_toast(ToastTone::Danger, "Failed");
        let td = app.toasts[0].created_at;
        app.prune_expired_toasts(td + Duration::from_millis(4000));
        assert_eq!(app.toasts.len(), 1);
        app.prune_expired_toasts(td + Duration::from_millis(5100));
        assert!(app.toasts.is_empty());

        // Cap active toasts at 3
        app.set_toast(ToastTone::Info, "1");
        app.set_toast(ToastTone::Info, "2");
        app.set_toast(ToastTone::Info, "3");
        app.set_toast(ToastTone::Info, "4");
        assert_eq!(app.toasts.len(), 3);
        assert_eq!(app.toasts[0].text, "2");
    }

    #[test]
    fn notes_drag_autoscroll_message_scrolls_and_extends_selection_upward() {
        let mut app = test_app();
        let long_text: String = (1..=60)
            .map(|i| format!("Line {i:02} sample note content"))
            .collect::<Vec<_>>()
            .join("\n");
        app.notes_ui.editor = text_editor::Content::with_text(&long_text);
        app.notes_ui.is_editing = true;

        // Place cursor near bottom of the document via DocumentEnd and drag upward with scroll
        let _ = app.update(Message::NotesEditorAction(text_editor::Action::Move(
            text_editor::Motion::DocumentEnd,
        )));
        let _ = app.update(Message::NotesEditorDragAutoScroll {
            lines: -3,
            drag_point: Point::new(0.0, 2.0),
        });
        let selection = app.notes_ui.editor.selection().unwrap_or_default();
        assert!(
            !selection.is_empty(),
            "expected drag auto-scroll to select text across lines"
        );
    }

    #[test]
    fn session_tab_rename_duplicate_and_close_others_or_right() {
        let mut app = test_app();
        for (id, title) in [(1, "alpha"), (2, "beta"), (3, "gamma")] {
            let pane = PaneSession::new(
                id,
                title.into(),
                SessionTarget::Local,
                PaneStatus::Connected,
            );
            let (panes, focused_pane) = pane_grid::State::new(pane);
            app.sessions.push(SessionTab {
                id,
                title: title.into(),
                custom_title: None,
                owner_window: None,
                panes,
                focused_pane,
            });
        }
        app.active_tab = ActiveTab::Session(1);

        // Rename & clear custom title
        app.rename_session_tab(1, "  Prod API  ");
        assert_eq!(app.sessions[0].custom_title.as_deref(), Some("Prod API"));
        assert_eq!(app.sessions[0].title, "Prod API");
        app.rename_session_tab(1, "   ");
        assert_eq!(app.sessions[0].custom_title, None);
        assert_eq!(app.sessions[0].title, "alpha");

        // Close tabs to the right of tab 2 closes only tab 3
        let _ = app.update(Message::CloseTabsToRight(ActiveTab::Session(2), None));
        let ids: Vec<u64> = app.sessions.iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![1, 2]);

        // Close other tabs keeping tab 2 closes tab 1
        let _ = app.update(Message::CloseOtherTabs(ActiveTab::Session(2), None));
        let ids: Vec<u64> = app.sessions.iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![2]);
    }

    #[test]
    fn session_tab_reorder_and_merge_into_split_preserves_live_panes() {
        let mut app = test_app();
        for (id, title) in [(10, "web"), (20, "db"), (30, "cache")] {
            let pane = PaneSession::new(
                id,
                title.into(),
                SessionTarget::Local,
                PaneStatus::Connected,
            );
            let (panes, focused_pane) = pane_grid::State::new(pane);
            app.sessions.push(SessionTab {
                id,
                title: title.into(),
                custom_title: None,
                owner_window: None,
                panes,
                focused_pane,
            });
        }

        app.reorder_session_tab(30, 10);
        let ids: Vec<u64> = app.sessions.iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![30, 10, 20]);

        let target_pane = app.sessions[1].focused_pane;
        let _ = app.merge_session_tab_into_split(30, 10, target_pane, SplitDropZone::Left);
        assert_eq!(app.sessions.len(), 2);
        assert_eq!(app.sessions[0].id, 10);
        assert_eq!(app.sessions[0].panes.len(), 2);
        assert!(app.sessions[0].title.contains("web") && app.sessions[0].title.contains("cache"));
    }

    #[test]
    fn detach_pane_to_new_tab_preserves_live_pane() {
        let mut app = test_app();
        let p1 = PaneSession::new(
            1,
            "left".into(),
            SessionTarget::Local,
            PaneStatus::Connected,
        );
        let p2 = PaneSession::new(
            2,
            "right".into(),
            SessionTarget::Local,
            PaneStatus::Connected,
        );
        let (mut panes, h1) = pane_grid::State::new(p1);
        let (h2, _) = panes.split(Axis::Vertical, h1, p2).expect("split");
        app.sessions.push(SessionTab {
            id: 50,
            title: "left | right".into(),
            custom_title: None,
            owner_window: None,
            panes,
            focused_pane: h1,
        });
        app.active_tab = ActiveTab::Session(50);

        app.detach_pane_to_new_tab(50, h2);
        assert_eq!(app.sessions.len(), 2);
        assert_eq!(app.sessions[0].panes.len(), 1);
        assert_eq!(app.sessions[1].panes.len(), 1);
        assert_eq!(app.sessions[1].title, "right");
    }

    #[test]
    fn session_tab_detach_move_and_closing_detached_window_keeps_main_alive() {
        let mut app = test_app();
        let main_win = window::Id::unique();
        let ext_win = window::Id::unique();
        app.main_window_id = Some(main_win);

        for (id, title, owner) in [(1, "main-tab", None), (2, "ext-tab", Some(ext_win))] {
            let pane = PaneSession::new(
                id,
                title.into(),
                SessionTarget::Local,
                PaneStatus::Connected,
            );
            let (panes, focused_pane) = pane_grid::State::new(pane);
            app.sessions.push(SessionTab {
                id,
                title: title.into(),
                custom_title: None,
                owner_window: owner,
                panes,
                focused_pane,
            });
        }
        app.detached_windows.push(DetachedTerminalWindow {
            window_id: ext_win,
            active_session_id: 2,
            width: 1120.0,
            height: 720.0,
        });
        app.active_tab = ActiveTab::Session(1);

        // Move tab 2 back to main window closes detached window entry cleanly
        let _ = app.move_session_tab_to_window(2, None);
        assert!(app.detached_windows.is_empty());
        assert!(app.sessions.iter().all(|t| t.owner_window.is_none()));
        assert_eq!(app.active_tab, ActiveTab::Session(2));

        // Closing a detached window removes only its tabs and leaves main tab untouched
        app.sessions[1].owner_window = Some(ext_win);
        app.detached_windows.push(DetachedTerminalWindow {
            window_id: ext_win,
            active_session_id: 2,
            width: 1120.0,
            height: 720.0,
        });
        app.active_tab = ActiveTab::Session(1);
        let _ = app.update(Message::WindowClosed(ext_win));
        assert!(app.detached_windows.is_empty());
        assert_eq!(app.sessions.len(), 1);
        assert_eq!(app.sessions[0].id, 1);
    }

    #[test]
    fn bridge_events_route_by_pane_id_after_merge_and_detach() {
        let mut app = test_app();
        for (id, pane_id, title) in [(1, 101, "alpha"), (2, 102, "beta")] {
            let pane = PaneSession::new(
                pane_id,
                title.into(),
                SessionTarget::Local,
                PaneStatus::Connected,
            );
            let (panes, focused_pane) = pane_grid::State::new(pane);
            app.sessions.push(SessionTab {
                id,
                title: title.into(),
                custom_title: None,
                owner_window: None,
                panes,
                focused_pane,
            });
        }
        app.active_tab = ActiveTab::Session(1);

        let target_pane = app.sessions[0].focused_pane;
        let _ = app.merge_session_tab_into_split(2, 1, target_pane, SplitDropZone::Right);
        assert_eq!(app.sessions.len(), 1);
        assert_eq!(app.sessions[0].panes.len(), 2);

        // Output arriving with the old pre-merge tab_id (2) must still reach pane 102.
        let _ = app.update(Message::Bridge(BridgeEvent::Output {
            tab_id: 2,
            pane_id: 102,
            bytes: b"hello-moved\r\n".to_vec(),
        }));
        let moved_text = app.sessions[0]
            .panes
            .iter()
            .find(|(_, p)| p.id == 102)
            .expect("pane 102 in tab 1")
            .1
            .engine
            .visible_text();
        assert!(moved_text.contains("hello-moved"));

        // TitleChanged with old tab_id (2) updates pane title and syncs multi-pane tab title.
        let _ = app.update(Message::Bridge(BridgeEvent::TitleChanged {
            tab_id: 2,
            pane_id: 102,
            title: "db-prod".into(),
        }));
        assert!(app.sessions[0].title.contains("alpha"));
        assert!(app.sessions[0].title.contains("db-prod"));

        // Detach pane 102 into its own new tab; events with original tab_id (2) still route.
        let moved_handle = *app.sessions[0]
            .panes
            .iter()
            .find(|(_, p)| p.id == 102)
            .expect("pane 102 handle")
            .0;
        app.detach_pane_to_new_tab(1, moved_handle);
        assert_eq!(app.sessions.len(), 2);

        let _ = app.update(Message::Bridge(BridgeEvent::Output {
            tab_id: 2,
            pane_id: 102,
            bytes: b"after-detach\r\n".to_vec(),
        }));
        let detached_text = app.sessions[1]
            .panes
            .iter()
            .find(|(_, p)| p.id == 102)
            .expect("pane 102 in detached tab")
            .1
            .engine
            .visible_text();
        assert!(detached_text.contains("after-detach"));
    }

    #[tokio::test]
    async fn split_shortcuts_and_pane_actions_work_in_main_and_detached_windows() {
        let mut app = test_app();
        let main_win = window::Id::unique();
        let ext_win = window::Id::unique();
        app.main_window_id = Some(main_win);
        app.terminal_keyboard_focused = true;

        for (id, title, owner) in [(1, "main", None), (2, "ext", Some(ext_win))] {
            let pane = PaneSession::new(
                id,
                title.into(),
                SessionTarget::Local,
                PaneStatus::Connected,
            );
            let (panes, focused_pane) = pane_grid::State::new(pane);
            app.sessions.push(SessionTab {
                id,
                title: title.into(),
                custom_title: None,
                owner_window: owner,
                panes,
                focused_pane,
            });
        }
        app.detached_windows.push(DetachedTerminalWindow {
            window_id: ext_win,
            active_session_id: 2,
            width: 1120.0,
            height: 720.0,
        });
        app.active_tab = ActiveTab::Session(1);

        let mods = if cfg!(target_os = "macos") {
            keyboard::Modifiers::LOGO
        } else {
            keyboard::Modifiers::CTRL | keyboard::Modifiers::SHIFT
        };
        let _ = app.update(Message::WindowKeyPressed(
            ext_win,
            keyboard::Key::Character("d".into()),
            mods,
        ));
        assert_eq!(app.sessions[1].panes.len(), 2);
        assert!(app.sessions[1].title.contains('|'));
        assert_eq!(app.active_tab, ActiveTab::Session(1));

        // Closing one pane in detached window must not steal focus from main window.
        let closing = app.sessions[1].focused_pane;
        let _ = app.update(Message::PaneCloseTarget(2, closing));
        assert_eq!(app.sessions[1].panes.len(), 1);
        assert_eq!(app.active_tab, ActiveTab::Session(1));
    }

    #[test]
    fn tab_drag_spring_load_and_drop_on_tab_merges_into_split_or_reorders() {
        let mut app = test_app();
        for (id, title) in [(1, "one"), (2, "two"), (3, "three")] {
            let pane = PaneSession::new(
                id,
                title.into(),
                SessionTarget::Local,
                PaneStatus::Connected,
            );
            let (panes, focused_pane) = pane_grid::State::new(pane);
            app.sessions.push(SessionTab {
                id,
                title: title.into(),
                custom_title: None,
                owner_window: None,
                panes,
                focused_pane,
            });
        }
        app.active_tab = ActiveTab::Session(1);

        let _ = app.update(Message::TabDragStart {
            tab_id: 1,
            window_id: None,
        });
        if let Some(drag) = &mut app.tab_drag {
            drag.active = true;
        }
        let _ = app.update(Message::TabDragHoverTab(2, TabDropKind::MergeSplit));
        if let Some(drag) = &mut app.tab_drag {
            drag.hover_started_at = Some((2, Instant::now() - Duration::from_millis(200)));
        }
        let _ = app.update(Message::TabDragSpringLoadTick);
        assert_eq!(app.active_tab, ActiveTab::Session(2));

        let _ = app.update(Message::GlobalMouseUp);
        assert_eq!(app.sessions.len(), 2);
        assert_eq!(app.sessions[0].id, 2);
        assert_eq!(app.sessions[0].panes.len(), 2);
        assert!(app.suppress_next_tab_activate);

        // Trailing on_release(ActivateTabInWindow) is suppressed once.
        let _ = app.update(Message::ActivateTabInWindow(None, 3));
        assert!(!app.suppress_next_tab_activate);
        assert_eq!(app.active_tab, ActiveTab::Session(2));

        // Edge reorder moves tab 3 before tab 2.
        let _ = app.update(Message::TabDragStart {
            tab_id: 3,
            window_id: None,
        });
        if let Some(drag) = &mut app.tab_drag {
            drag.active = true;
        }
        let _ = app.update(Message::TabDragHoverTab(2, TabDropKind::ReorderBefore));
        let _ = app.update(Message::GlobalMouseUp);
        let ids: Vec<u64> = app.sessions.iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![3, 2]);
    }
}
