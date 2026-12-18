//! Unified async bridge connecting `LocalPtySession` and interactive `SshSession`
//! lifecycles, progress updates, and user security/credential prompts to Iced.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gema_ai::agent::{AgentProgressEvent, ExecCaptureResult};
use gema_ai::tools::{AgentStepRecord, ApprovalDecision, PendingToolApproval};
use gema_browser::{run_cdp_browser_session, BrowserCommand, BrowserEvent};
use gema_core::ansi::strip_ansi_sequences;
use gema_core::domain::{HostInput, KnownHostEntry, PortForward, SecretUpdate, SshKeyInput};
use gema_core::host_key::HostKeyCheck;
use gema_core::metrics::{parse_linux_metrics_output, ServerMetrics, METRICS_COMMAND};
use gema_core::{HostKeyDecision, SessionEvent, TermSize};
use gema_protocols::{
    LocalPtyConfig, LocalPtySession, SerialConfig, SerialSession, TelnetConfig, TelnetSession,
};
use gema_sftp::{
    run_transfer, FileEntry, PathPolicyContext, RemoteSftpClient, TransferDirection,
    TransferProgress, MAX_EDITOR_FILE_BYTES,
};
use gema_ssh::{
    bootstrap_mosh_via_jumps, connect_proxy_stream, start_port_forward, BoxFuture,
    ConnectionProgress, HostKeyPrompt, KbdPrompt, PortForwardRequest, ProxyConfig, SavedSecretKind,
    SecretPromptAnswer, SshHopConfig, SshInteractiveConfig, SshPrompter, SshSession,
};
use gema_storage::VaultStore;
use gema_sync::share::{
    run_share_host_session, ShareAccessMode, ShareHostInbound, ShareHostOutbound,
};
use gema_sync::ws::run_vault_ws_listener;
use iced::futures::sink::SinkExt;
use iced::futures::Stream;
use iced::{stream, Subscription};
use tokio::sync::{mpsc, oneshot};
use zeroize::Zeroizing;

/// Target hop parameters for multi-hop `ProxyJump` authentication and host-key trust.
#[derive(Clone)]
pub struct HopLaunchSpec {
    pub config: SshInteractiveConfig,
    pub host_id: String,
    pub key_id: Option<String>,
}

/// Which half of the dual-pane SFTP browser an operation targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SftpPaneSide {
    Left,
    Right,
}

/// Commands dispatched to a connected remote SFTP pane worker task.
#[derive(Debug, Clone)]
pub enum SftpCommand {
    List(String),
    Mkdir(String),
    Rename {
        old: String,
        new: String,
    },
    Delete {
        path: String,
        is_dir: bool,
    },
    Chmod {
        path: String,
        mode: u32,
    },
    ReadText {
        path: String,
        filename: String,
    },
    WriteText {
        path: String,
        content: String,
    },
    Transfer {
        transfer_id: String,
        direction: TransferDirection,
        local_path: PathBuf,
        remote_path: String,
        cancel: Arc<AtomicBool>,
        policy_ctx: PathPolicyContext,
    },
    Close,
}

/// Shell syntax dialect used when wrapping [`SessionCommand::ExecCapture`] commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExecShellKind {
    #[default]
    Posix,
    RouterOs,
}

/// Commands sent from the UI terminal pane to its active session task.
#[derive(Debug)]
pub enum SessionCommand {
    Write(Vec<u8>),
    Resize(TermSize),
    FetchMetrics,
    ExecCapture {
        command: String,
        nonce: String,
        timeout: Duration,
        cancel: Arc<AtomicBool>,
        shell_kind: ExecShellKind,
        reply: oneshot::Sender<ExecCaptureResult>,
    },
    Close,
}

/// Interactive prompt type surfaced by [`SshPrompter`] to the Iced UI modal.
#[derive(Debug, Clone)]
pub enum PromptKind {
    HostKeyNew {
        host: String,
        port: u16,
        key_type: String,
        fingerprint: String,
    },
    HostKeyChanged {
        host: String,
        port: u16,
        key_type: String,
        fingerprint: String,
        old_fingerprint: String,
    },
    Username {
        host: String,
    },
    Password {
        host: String,
        username: String,
        retry: bool,
    },
    Passphrase {
        key_label: String,
        retry: bool,
    },
    KeyboardInteractive {
        name: String,
        instructions: String,
        prompts: Vec<KbdPrompt>,
    },
}

/// User response sent back over the prompt's `oneshot` channel.
#[derive(Clone)]
pub enum PromptReply {
    HostKey(HostKeyDecision),
    Username(Option<String>),
    Secret(Option<SecretPromptAnswer>),
    KeyboardInteractive(Option<Vec<Zeroizing<String>>>),
}

/// Prompt request queued for user interaction; clones safely in Iced `Message`.
#[derive(Clone)]
pub struct PendingPrompt {
    pub id: u64,
    pub tab_id: u64,
    pub pane_id: u64,
    pub kind: PromptKind,
    pub reply_tx: Arc<Mutex<Option<oneshot::Sender<PromptReply>>>>,
}

impl PendingPrompt {
    pub fn respond(&self, reply: PromptReply) {
        if let Ok(mut guard) = self.reply_tx.lock() {
            if let Some(tx) = guard.take() {
                let _ = tx.send(reply);
            }
        }
    }

    pub fn cancel(&self) {
        let cancel_reply = match self.kind {
            PromptKind::HostKeyNew { .. } | PromptKind::HostKeyChanged { .. } => {
                PromptReply::HostKey(HostKeyDecision::Reject)
            }
            PromptKind::Username { .. } => PromptReply::Username(None),
            PromptKind::Password { .. } | PromptKind::Passphrase { .. } => {
                PromptReply::Secret(None)
            }
            PromptKind::KeyboardInteractive { .. } => PromptReply::KeyboardInteractive(None),
        };
        self.respond(cancel_reply);
    }
}

impl fmt::Debug for PendingPrompt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PendingPrompt")
            .field("id", &self.id)
            .field("tab_id", &self.tab_id)
            .field("pane_id", &self.pane_id)
            .field("kind", &self.kind)
            .finish()
    }
}

/// Interactive AI tool approval request sent to the UI over [`BridgeEvent`].
#[derive(Clone)]
pub struct PendingAiApproval {
    pub info: PendingToolApproval,
    pub reply_tx: Arc<Mutex<Option<oneshot::Sender<ApprovalDecision>>>>,
}

impl PendingAiApproval {
    pub fn respond(&self, decision: ApprovalDecision) {
        if let Ok(mut guard) = self.reply_tx.lock() {
            if let Some(tx) = guard.take() {
                let _ = tx.send(decision);
            }
        }
    }
}

impl fmt::Debug for PendingAiApproval {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PendingAiApproval")
            .field("info", &self.info)
            .finish()
    }
}

/// Events emitted by background PTY/SSH tasks to the main Iced application loop.
#[derive(Debug, Clone)]
pub enum BridgeEvent {
    Progress {
        tab_id: u64,
        pane_id: u64,
        progress: ConnectionProgress,
    },
    Prompt(PendingPrompt),
    Connected {
        tab_id: u64,
        pane_id: u64,
        cmd_tx: mpsc::UnboundedSender<SessionCommand>,
    },
    Output {
        tab_id: u64,
        pane_id: u64,
        bytes: Vec<u8>,
    },
    TitleChanged {
        tab_id: u64,
        pane_id: u64,
        title: String,
    },
    Exited {
        tab_id: u64,
        pane_id: u64,
        code: Option<i32>,
    },
    Failed {
        tab_id: u64,
        pane_id: u64,
        message: String,
    },
    PortForwardState {
        id: String,
        active: bool,
        bound_port: Option<u16>,
        error: Option<String>,
    },
    SftpConnected {
        side: SftpPaneSide,
        generation: u64,
        cmd_tx: mpsc::UnboundedSender<SftpCommand>,
        cwd: String,
        entries: Vec<FileEntry>,
    },
    SftpDirListed {
        side: SftpPaneSide,
        generation: u64,
        cwd: String,
        entries: Vec<FileEntry>,
    },
    SftpActionDone {
        side: SftpPaneSide,
        generation: u64,
        message: String,
        refresh_cwd: bool,
    },
    SftpFileLoaded {
        side: SftpPaneSide,
        generation: u64,
        path: String,
        filename: String,
        content: String,
    },
    SftpError {
        side: SftpPaneSide,
        generation: u64,
        message: String,
    },
    SftpTransferProgress(TransferProgress),
    Metrics {
        tab_id: u64,
        pane_id: u64,
        result: Result<ServerMetrics, String>,
    },
    #[allow(dead_code)]
    AiAgentProgress(AgentProgressEvent),
    AiStreamReset,
    AiStreamDelta(String),
    AiStepUpdate(AgentStepRecord),
    AiApprovalRequested(PendingAiApproval),
    SyncVaultUpdated {
        vault_id: String,
        version: i64,
        key_epoch: Option<u32>,
    },
    VaultChanged,
    ShareViewerInput {
        tab_id: u64,
        pane_id: u64,
        bytes: Vec<u8>,
    },
    ShareViewerCount {
        pane_id: u64,
        count: usize,
    },
    ShareModeUpdated {
        pane_id: u64,
        mode: ShareAccessMode,
    },
    ShareEnded {
        pane_id: u64,
        reason: String,
    },
    Browser {
        tab_id: u64,
        event: BrowserEvent,
    },
}

#[derive(Clone)]
struct BridgeStreamKey {
    bridge_id: u64,
    receiver: Arc<tokio::sync::Mutex<Option<mpsc::UnboundedReceiver<BridgeEvent>>>>,
}

impl Hash for BridgeStreamKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.bridge_id.hash(state);
    }
}

static NEXT_BRIDGE_ID: AtomicU64 = AtomicU64::new(1);

enum ForwardControl {
    Starting(Arc<AtomicBool>),
    Running(oneshot::Sender<()>),
}

/// Coordinates async PTY/SSH sessions and funnels all events through one Iced stream.
pub struct SessionBridge {
    bridge_id: u64,
    event_tx: mpsc::UnboundedSender<BridgeEvent>,
    event_rx: Arc<tokio::sync::Mutex<Option<mpsc::UnboundedReceiver<BridgeEvent>>>>,
    next_prompt_id: Arc<AtomicU64>,
    forward_controls: Arc<tokio::sync::Mutex<HashMap<String, ForwardControl>>>,
    ws_cancel: Arc<Mutex<Option<tokio::sync::watch::Sender<bool>>>>,
}

impl SessionBridge {
    pub fn new() -> Self {
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        Self {
            bridge_id: NEXT_BRIDGE_ID.fetch_add(1, Ordering::Relaxed),
            event_tx,
            event_rx: Arc::new(tokio::sync::Mutex::new(Some(event_rx))),
            next_prompt_id: Arc::new(AtomicU64::new(1)),
            forward_controls: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
            ws_cancel: Arc::new(Mutex::new(None)),
        }
    }

    pub fn stop_sync_ws(&self) {
        if let Ok(mut guard) = self.ws_cancel.lock() {
            if let Some(prev) = guard.take() {
                let _ = prev.send(true);
            }
        }
    }

    pub fn start_sync_ws(
        &self,
        server_url: String,
        vault_ids: Vec<String>,
        token: Zeroizing<String>,
    ) {
        self.stop_sync_ws();
        if vault_ids.is_empty() || tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let (cancel_tx, _) = tokio::sync::watch::channel(false);
        if let Ok(mut guard) = self.ws_cancel.lock() {
            *guard = Some(cancel_tx.clone());
        }
        let (ws_tx, mut ws_rx) = mpsc::unbounded_channel();
        for vault_id in vault_ids {
            tokio::spawn(run_vault_ws_listener(
                server_url.clone(),
                vault_id,
                token.clone(),
                ws_tx.clone(),
                cancel_tx.subscribe(),
            ));
        }
        let event_tx = self.event_tx.clone();
        tokio::spawn(async move {
            while let Some(ev) = ws_rx.recv().await {
                let _ = event_tx.send(BridgeEvent::SyncVaultUpdated {
                    vault_id: ev.vault_id,
                    version: ev.version,
                    key_epoch: ev.key_epoch,
                });
            }
        });
    }

    pub fn subscription(&self) -> Subscription<BridgeEvent> {
        let key = BridgeStreamKey {
            bridge_id: self.bridge_id,
            receiver: Arc::clone(&self.event_rx),
        };
        Subscription::run_with(key, bridge_event_stream)
    }

    /// Returns a clonable sender for emitting bridge events from detached async tasks.
    pub fn event_sender(&self) -> mpsc::UnboundedSender<BridgeEvent> {
        self.event_tx.clone()
    }

    /// Spawns a local shell PTY session in the background.
    pub fn spawn_local_pty(&self, tab_id: u64, pane_id: u64, size: TermSize) {
        let event_tx = self.event_tx.clone();
        tokio::spawn(async move {
            let cfg = LocalPtyConfig {
                size,
                ..LocalPtyConfig::default()
            };
            let pty = match LocalPtySession::spawn(cfg) {
                Ok(session) => session,
                Err(err) => {
                    let _ = event_tx.send(BridgeEvent::Failed {
                        tab_id,
                        pane_id,
                        message: err.to_string(),
                    });
                    return;
                }
            };
            run_pty_event_loop(pty, event_tx, tab_id, pane_id, "PTY").await;
        });
    }

    /// Spawns a specific program inside a local PTY session (used for Hermes TUI/CLI tabs).
    pub fn spawn_local_pty_command(
        &self,
        tab_id: u64,
        pane_id: u64,
        size: TermSize,
        program: String,
        args: Vec<String>,
    ) {
        let event_tx = self.event_tx.clone();
        tokio::spawn(async move {
            let cfg = LocalPtyConfig {
                program: Some(program),
                args,
                size,
                ..LocalPtyConfig::default()
            };
            let pty = match LocalPtySession::spawn(cfg) {
                Ok(session) => session,
                Err(err) => {
                    let _ = event_tx.send(BridgeEvent::Failed {
                        tab_id,
                        pane_id,
                        message: err.to_string(),
                    });
                    return;
                }
            };
            run_pty_event_loop(pty, event_tx, tab_id, pane_id, "PTY").await;
        });
    }

    /// Connects a Telnet session (optionally via an HTTP CONNECT or SOCKS5 proxy)
    /// and streams RFC 854 I/O events to the pane.
    pub fn spawn_telnet(
        &self,
        tab_id: u64,
        pane_id: u64,
        config: TelnetConfig,
        proxy: Option<ProxyConfig>,
    ) {
        let event_tx = self.event_tx.clone();
        tokio::spawn(async move {
            let connect_msg = match &proxy {
                Some(p) => format!(
                    "Connecting to Telnet {}:{} via {} proxy {}:{}…",
                    config.host,
                    config.port,
                    p.proxy_type.as_str(),
                    p.host,
                    p.port
                ),
                None => format!("Connecting to Telnet {}:{}…", config.host, config.port),
            };
            let _ = event_tx.send(BridgeEvent::Progress {
                tab_id,
                pane_id,
                progress: ConnectionProgress {
                    step: gema_ssh::ConnectionStep::Connecting,
                    message: connect_msg,
                },
            });

            let session_res = match proxy {
                Some(p) => connect_proxy_stream(&p, &config.host, config.port)
                    .await
                    .map(|stream| TelnetSession::from_stream(stream, config)),
                None => TelnetSession::connect(config).await,
            };
            let mut session = match session_res {
                Ok(session) => session,
                Err(err) => {
                    let _ = event_tx.send(BridgeEvent::Failed {
                        tab_id,
                        pane_id,
                        message: err.to_string(),
                    });
                    return;
                }
            };

            let Some(mut rx) = session.take_receiver() else {
                let _ = event_tx.send(BridgeEvent::Failed {
                    tab_id,
                    pane_id,
                    message: "failed to acquire Telnet event receiver".to_string(),
                });
                return;
            };

            let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
            let _ = event_tx.send(BridgeEvent::Connected {
                tab_id,
                pane_id,
                cmd_tx,
            });

            loop {
                tokio::select! {
                    ev = rx.recv() => {
                        if !forward_session_event(&event_tx, tab_id, pane_id, ev) {
                            break;
                        }
                    }
                    cmd = cmd_rx.recv() => {
                        match cmd {
                            Some(SessionCommand::Write(bytes)) => {
                                if let Err(err) = session.write(&bytes) {
                                    let _ = event_tx.send(BridgeEvent::Failed {
                                        tab_id,
                                        pane_id,
                                        message: err.to_string(),
                                    });
                                    break;
                                }
                            }
                            Some(SessionCommand::Resize(size)) => {
                                let _ = session.resize(size);
                            }
                            Some(SessionCommand::FetchMetrics) => {
                                let _ = event_tx.send(BridgeEvent::Metrics {
                                    tab_id,
                                    pane_id,
                                    result: Err(
                                        "Server Health Dashboard is supported for SSH and Local sessions"
                                            .to_string(),
                                    ),
                                });
                            }
                            Some(SessionCommand::ExecCapture { reply, .. }) => {
                                let _ = reply.send(ExecCaptureResult {
                                    output: "Autonomous capture is supported for SSH and Local sessions".to_string(),
                                    exit_code: Some(1),
                                    timed_out: false,
                                    stopped: false,
                                });
                            }
                            Some(SessionCommand::Close) | None => break,
                        }
                    }
                }
            }

            session.close();
        });
    }

    /// Opens a local hardware/virtual serial port and streams byte events to the pane.
    pub fn spawn_serial(&self, tab_id: u64, pane_id: u64, config: SerialConfig) {
        let event_tx = self.event_tx.clone();
        tokio::spawn(async move {
            let _ = event_tx.send(BridgeEvent::Progress {
                tab_id,
                pane_id,
                progress: ConnectionProgress {
                    step: gema_ssh::ConnectionStep::Connecting,
                    message: format!(
                        "Opening serial port {} @ {} baud…",
                        config.path, config.baud_rate
                    ),
                },
            });

            let open_res = tokio::task::spawn_blocking(move || SerialSession::open(config)).await;
            let mut session = match open_res {
                Ok(Ok(session)) => session,
                Ok(Err(err)) => {
                    let _ = event_tx.send(BridgeEvent::Failed {
                        tab_id,
                        pane_id,
                        message: err.to_string(),
                    });
                    return;
                }
                Err(err) => {
                    let _ = event_tx.send(BridgeEvent::Failed {
                        tab_id,
                        pane_id,
                        message: format!("serial open task failed: {err}"),
                    });
                    return;
                }
            };

            let Some(mut rx) = session.take_receiver() else {
                let _ = event_tx.send(BridgeEvent::Failed {
                    tab_id,
                    pane_id,
                    message: "failed to acquire Serial event receiver".to_string(),
                });
                return;
            };

            let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
            let _ = event_tx.send(BridgeEvent::Connected {
                tab_id,
                pane_id,
                cmd_tx,
            });

            loop {
                tokio::select! {
                    ev = rx.recv() => {
                        if !forward_session_event(&event_tx, tab_id, pane_id, ev) {
                            break;
                        }
                    }
                    cmd = cmd_rx.recv() => {
                        match cmd {
                            Some(SessionCommand::Write(bytes)) => {
                                if let Err(err) = session.write(&bytes) {
                                    let _ = event_tx.send(BridgeEvent::Failed {
                                        tab_id,
                                        pane_id,
                                        message: err.to_string(),
                                    });
                                    break;
                                }
                            }
                            Some(SessionCommand::Resize(_)) => {}
                            Some(SessionCommand::FetchMetrics) => {
                                let _ = event_tx.send(BridgeEvent::Metrics {
                                    tab_id,
                                    pane_id,
                                    result: Err(
                                        "Server Health Dashboard is supported for SSH and Local sessions"
                                            .to_string(),
                                    ),
                                });
                            }
                            Some(SessionCommand::ExecCapture { reply, .. }) => {
                                let _ = reply.send(ExecCaptureResult {
                                    output: "Autonomous capture is supported for SSH and Local sessions".to_string(),
                                    exit_code: Some(1),
                                    timed_out: false,
                                    stopped: false,
                                });
                            }
                            Some(SessionCommand::Close) | None => break,
                        }
                    }
                }
            }

            let _ = tokio::task::spawn_blocking(move || session.close()).await;
        });
    }

    /// Bootstraps remote `mosh-server` over SSH (and optional jump hosts / proxy),
    /// then spawns local `mosh-client` inside a PTY attached to the terminal pane.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_mosh(
        &self,
        store: Arc<VaultStore>,
        tab_id: u64,
        pane_id: u64,
        jumps: Vec<HopLaunchSpec>,
        mut config: SshInteractiveConfig,
        host_id: Option<String>,
        key_id: Option<String>,
    ) {
        let event_tx = self.event_tx.clone();
        let next_prompt_id = Arc::clone(&self.next_prompt_id);

        tokio::spawn(async move {
            let (progress_tx, mut progress_rx) = mpsc::unbounded_channel();
            config.progress_tx = Some(progress_tx);

            let progress_event_tx = event_tx.clone();
            let progress_task = tokio::spawn(async move {
                while let Some(progress) = progress_rx.recv().await {
                    let _ = progress_event_tx.send(BridgeEvent::Progress {
                        tab_id,
                        pane_id,
                        progress,
                    });
                }
            });

            let (hop_configs, prompter) = build_prompters(
                &store,
                &event_tx,
                &next_prompt_id,
                tab_id,
                pane_id,
                jumps,
                host_id,
                key_id,
            );

            let bootstrap_res = bootstrap_mosh_via_jumps(&hop_configs, &config, &prompter).await;
            progress_task.abort();

            let info = match bootstrap_res {
                Ok(info) => info,
                Err(err) => {
                    let _ = event_tx.send(BridgeEvent::Failed {
                        tab_id,
                        pane_id,
                        message: err.to_string(),
                    });
                    return;
                }
            };

            let mut env = BTreeMap::new();
            env.insert("MOSH_KEY".to_string(), info.key.as_str().to_string());
            env.insert("TERM".to_string(), "xterm-256color".to_string());

            let cfg = LocalPtyConfig {
                program: Some("mosh-client".to_string()),
                args: vec![info.host, info.udp_port.to_string()],
                env,
                size: config.term_size,
                ..LocalPtyConfig::default()
            };

            let pty = match LocalPtySession::spawn(cfg) {
                Ok(session) => session,
                Err(err) => {
                    let _ = event_tx.send(BridgeEvent::Failed {
                        tab_id,
                        pane_id,
                        message: format!(
                            "Could not launch local mosh-client (ensure mosh is installed locally): {err}"
                        ),
                    });
                    return;
                }
            };
            run_pty_event_loop(pty, event_tx, tab_id, pane_id, "Mosh").await;
        });
    }

    /// Spawns an interactive SSH session using Vault-backed host-key verification and prompts,
    /// tunneling through an ordered `jumps` chain when configured.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_ssh(
        &self,
        store: Arc<VaultStore>,
        tab_id: u64,
        pane_id: u64,
        jumps: Vec<HopLaunchSpec>,
        mut config: SshInteractiveConfig,
        host_id: Option<String>,
        key_id: Option<String>,
    ) {
        let event_tx = self.event_tx.clone();
        let next_prompt_id = Arc::clone(&self.next_prompt_id);

        tokio::spawn(async move {
            let (progress_tx, mut progress_rx) = mpsc::unbounded_channel();
            config.progress_tx = Some(progress_tx);

            let progress_event_tx = event_tx.clone();
            let progress_task = tokio::spawn(async move {
                while let Some(progress) = progress_rx.recv().await {
                    let _ = progress_event_tx.send(BridgeEvent::Progress {
                        tab_id,
                        pane_id,
                        progress,
                    });
                }
            });

            let (hop_configs, prompter) = build_prompters(
                &store,
                &event_tx,
                &next_prompt_id,
                tab_id,
                pane_id,
                jumps,
                host_id.clone(),
                key_id,
            );

            let detect_host_id = host_id.filter(|hid| {
                store
                    .get_host(hid)
                    .ok()
                    .flatten()
                    .is_some_and(|h| h.os_hint.as_deref().is_none_or(|s| s.trim().is_empty()))
            });

            let connect_res =
                SshSession::connect_interactive_via_jumps(hop_configs, config, prompter).await;
            progress_task.abort();

            let mut ssh = match connect_res {
                Ok(session) => session,
                Err(err) => {
                    let _ = event_tx.send(BridgeEvent::Failed {
                        tab_id,
                        pane_id,
                        message: err.to_string(),
                    });
                    return;
                }
            };

            let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
            let _ = event_tx.send(BridgeEvent::Connected {
                tab_id,
                pane_id,
                cmd_tx,
            });

            let mut active_capture: Option<CaptureTracker> = None;
            let mut os_detect_buf = String::new();
            let mut os_detected = detect_host_id.is_none();
            let mut os_probe_pending = detect_host_id.is_some();
            let os_probe_deadline = tokio::time::Instant::now() + Duration::from_millis(800);

            loop {
                tokio::select! {
                    maybe_ev = ssh.recv_event() => {
                        match maybe_ev {
                            Some(SessionEvent::Output(bytes)) => {
                                if !os_detected {
                                    if os_detect_buf.len() < 4096 {
                                        let remaining = 4096 - os_detect_buf.len();
                                        let chunk = &bytes[..bytes.len().min(remaining)];
                                        os_detect_buf.push_str(&String::from_utf8_lossy(chunk));
                                    }
                                    if let Some(os_key) = crate::os_badge::detect_os_from_banner(&os_detect_buf) {
                                        os_detected = true;
                                        os_probe_pending = false;
                                        if let Some(ref hid) = detect_host_id {
                                            if persist_detected_host_os(&store, hid, os_key) {
                                                let _ = event_tx.send(BridgeEvent::VaultChanged);
                                            }
                                        }
                                    }
                                }
                                if let Some(cap) = active_capture.as_mut() {
                                    if cap.on_output_bytes(&bytes) {
                                        if let Some(done) = active_capture.take() {
                                            done.finish_parsed();
                                        }
                                    }
                                }
                                let _ = event_tx.send(BridgeEvent::Output { tab_id, pane_id, bytes });
                            }
                            Some(SessionEvent::TitleChanged(title)) => {
                                let _ = event_tx.send(BridgeEvent::TitleChanged { tab_id, pane_id, title });
                            }
                            Some(SessionEvent::Exited(code)) => {
                                if let Some(cap) = active_capture.take() {
                                    cap.finish_interrupted(true, false);
                                }
                                let _ = event_tx.send(BridgeEvent::Exited { tab_id, pane_id, code });
                                break;
                            }
                            Some(SessionEvent::Error(message)) => {
                                if let Some(cap) = active_capture.take() {
                                    cap.finish_interrupted(true, false);
                                }
                                let _ = event_tx.send(BridgeEvent::Failed { tab_id, pane_id, message });
                                break;
                            }
                            None => {
                                if let Some(cap) = active_capture.take() {
                                    cap.finish_interrupted(true, false);
                                }
                                let _ = event_tx.send(BridgeEvent::Exited { tab_id, pane_id, code: None });
                                break;
                            }
                        }
                    }
                    _ = async {
                        if os_probe_pending && !os_detected {
                            tokio::time::sleep_until(os_probe_deadline).await;
                        } else {
                            std::future::pending::<()>().await;
                        }
                    } => {
                        os_probe_pending = false;
                        if let Some(ref hid) = detect_host_id {
                            if let Ok(raw) = ssh
                                .exec_command(
                                    "cat /etc/os-release 2>/dev/null || uname -s 2>/dev/null",
                                    Duration::from_secs(3),
                                )
                                .await
                            {
                                if let Some(os_key) = crate::os_badge::detect_os_from_os_release(&raw) {
                                    os_detected = true;
                                    if persist_detected_host_os(&store, hid, os_key) {
                                        let _ = event_tx.send(BridgeEvent::VaultChanged);
                                    }
                                }
                            }
                        }
                    }
                    _ = async {
                        if active_capture.is_some() {
                            tokio::time::sleep(Duration::from_millis(100)).await;
                        } else {
                            std::future::pending::<()>().await;
                        }
                    } => {
                        if let Some(cap) = active_capture.as_ref() {
                            let stopped = cap.cancel.load(Ordering::Relaxed);
                            let timed_out = tokio::time::Instant::now() >= cap.deadline;
                            if stopped || timed_out {
                                let _ = ssh.write(b"\x03").await;
                                if let Some(done) = active_capture.take() {
                                    done.finish_interrupted(stopped, timed_out);
                                }
                            }
                        }
                    }
                    maybe_cmd = cmd_rx.recv() => {
                        match maybe_cmd {
                            Some(SessionCommand::Write(bytes)) => {
                                if let Err(err) = ssh.write(&bytes).await {
                                    let _ = event_tx.send(BridgeEvent::Failed {
                                        tab_id,
                                        pane_id,
                                        message: err.to_string(),
                                    });
                                    break;
                                }
                            }
                            Some(SessionCommand::Resize(new_size)) => {
                                let _ = ssh.resize(new_size).await;
                            }
                            Some(SessionCommand::FetchMetrics) => {
                                let result = match ssh
                                    .exec_command(
                                        METRICS_COMMAND,
                                        std::time::Duration::from_secs(4),
                                    )
                                    .await
                                {
                                    Ok(raw) => Ok(parse_linux_metrics_output(&raw)),
                                    Err(err) => Err(err.to_string()),
                                };
                                let _ = event_tx.send(BridgeEvent::Metrics {
                                    tab_id,
                                    pane_id,
                                    result,
                                });
                            }
                            Some(SessionCommand::ExecCapture {
                                command,
                                nonce,
                                timeout,
                                cancel,
                                shell_kind,
                                reply,
                            }) => {
                                if let Some(prev) = active_capture.take() {
                                    prev.finish_interrupted(true, false);
                                }
                                let wrapped = CaptureTracker::wrap_command_for_shell(
                                    &command,
                                    &nonce,
                                    shell_kind,
                                );
                                if let Err(err) = ssh.write(wrapped.as_bytes()).await {
                                    let _ = reply.send(ExecCaptureResult {
                                        output: err.to_string(),
                                        exit_code: Some(1),
                                        timed_out: false,
                                        stopped: false,
                                    });
                                } else {
                                    active_capture =
                                        Some(CaptureTracker::new(nonce, timeout, cancel, reply));
                                }
                            }
                            Some(SessionCommand::Close) | None => {
                                if let Some(cap) = active_capture.take() {
                                    cap.finish_interrupted(true, false);
                                }
                                let _ = ssh.close().await;
                                break;
                            }
                        }
                    }
                }
            }
        });
    }

    /// Starts an SSH port-forwarding tunnel (`-L`, `-R`, or `-D`), optionally via jump hosts.
    #[allow(clippy::too_many_arguments)]
    pub fn start_port_forward(
        &self,
        store: Arc<VaultStore>,
        forward: PortForward,
        jumps: Vec<HopLaunchSpec>,
        target: SshInteractiveConfig,
        host_id: String,
        key_id: Option<String>,
    ) {
        let event_tx = self.event_tx.clone();
        let next_prompt_id = Arc::clone(&self.next_prompt_id);
        let controls = Arc::clone(&self.forward_controls);

        tokio::spawn(async move {
            let id = forward.id.clone();
            let cancel_flag = Arc::new(AtomicBool::new(false));
            {
                let mut guard = controls.lock().await;
                if let Some(prev) = guard.insert(
                    id.clone(),
                    ForwardControl::Starting(Arc::clone(&cancel_flag)),
                ) {
                    match prev {
                        ForwardControl::Starting(flag) => flag.store(true, Ordering::Relaxed),
                        ForwardControl::Running(tx) => {
                            let _ = tx.send(());
                        }
                    }
                }
            }

            let hop_configs: Vec<SshHopConfig> = jumps
                .into_iter()
                .map(|hop| SshHopConfig {
                    interactive: hop.config,
                    prompter: Arc::new(UiSshPrompter {
                        store: Arc::clone(&store),
                        tab_id: 0,
                        pane_id: 0,
                        host_id: Some(hop.host_id),
                        key_id: hop.key_id,
                        event_tx: event_tx.clone(),
                        next_prompt_id: Arc::clone(&next_prompt_id),
                    }),
                })
                .collect();

            let target_prompter = Arc::new(UiSshPrompter {
                store: Arc::clone(&store),
                tab_id: 0,
                pane_id: 0,
                host_id: Some(host_id),
                key_id,
                event_tx: event_tx.clone(),
                next_prompt_id,
            });

            let req = PortForwardRequest {
                id: id.clone(),
                forward_type: forward.forward_type,
                local_host: forward.bind_address,
                local_port: forward.bind_port,
                remote_host: forward.target_host,
                remote_port: forward.target_port,
                target,
                target_prompter,
                jump_chain: hop_configs,
            };

            let active = match start_port_forward(req).await {
                Ok(active) => active,
                Err(err) => {
                    let mut guard = controls.lock().await;
                    if let Some(ForwardControl::Starting(flag)) = guard.get(&id) {
                        if Arc::ptr_eq(flag, &cancel_flag) {
                            guard.remove(&id);
                        }
                    }
                    let _ = event_tx.send(BridgeEvent::PortForwardState {
                        id,
                        active: false,
                        bound_port: None,
                        error: Some(err.to_string()),
                    });
                    return;
                }
            };

            if cancel_flag.load(Ordering::Relaxed) {
                let _ = active.stop().await;
                let _ = event_tx.send(BridgeEvent::PortForwardState {
                    id,
                    active: false,
                    bound_port: None,
                    error: None,
                });
                return;
            }

            let bound_port = active.bound_port();
            let (stop_tx, stop_rx) = oneshot::channel();
            {
                let mut guard = controls.lock().await;
                guard.insert(id.clone(), ForwardControl::Running(stop_tx));
            }

            let _ = event_tx.send(BridgeEvent::PortForwardState {
                id: id.clone(),
                active: true,
                bound_port: Some(bound_port),
                error: None,
            });

            let _ = stop_rx.await;
            let stop_res = active.stop().await;

            {
                let mut guard = controls.lock().await;
                guard.remove(&id);
            }

            let _ = event_tx.send(BridgeEvent::PortForwardState {
                id,
                active: false,
                bound_port: None,
                error: stop_res.err().map(|e| e.to_string()),
            });
        });
    }

    /// Requests an active (or connecting) SSH port forward to stop cleanly.
    pub fn stop_port_forward(&self, id: &str) {
        let controls = Arc::clone(&self.forward_controls);
        let id = id.to_string();
        tokio::spawn(async move {
            let mut guard = controls.lock().await;
            if let Some(ctrl) = guard.remove(&id) {
                match ctrl {
                    ForwardControl::Starting(flag) => flag.store(true, Ordering::Relaxed),
                    ForwardControl::Running(tx) => {
                        let _ = tx.send(());
                    }
                }
            }
        });
    }

    /// Connects a dedicated SFTP session (optionally over multi-hop jump hosts)
    /// for `side` and serves remote browse/edit/transfer commands asynchronously.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_sftp_pane(
        &self,
        store: Arc<VaultStore>,
        side: SftpPaneSide,
        generation: u64,
        jumps: Vec<HopLaunchSpec>,
        config: SshInteractiveConfig,
        host_id: String,
        key_id: Option<String>,
    ) {
        let event_tx = self.event_tx.clone();
        let next_prompt_id = Arc::clone(&self.next_prompt_id);

        tokio::spawn(async move {
            let hop_configs: Vec<SshHopConfig> = jumps
                .into_iter()
                .map(|hop| SshHopConfig {
                    interactive: hop.config,
                    prompter: Arc::new(UiSshPrompter {
                        store: Arc::clone(&store),
                        tab_id: 0,
                        pane_id: 0,
                        host_id: Some(hop.host_id),
                        key_id: hop.key_id,
                        event_tx: event_tx.clone(),
                        next_prompt_id: Arc::clone(&next_prompt_id),
                    }),
                })
                .collect();

            let target_prompter: Arc<dyn SshPrompter> = Arc::new(UiSshPrompter {
                store: Arc::clone(&store),
                tab_id: 0,
                pane_id: 0,
                host_id: Some(host_id),
                key_id,
                event_tx: event_tx.clone(),
                next_prompt_id,
            });

            let client =
                match RemoteSftpClient::connect_via_jumps(&hop_configs, &config, &target_prompter)
                    .await
                {
                    Ok(client) => client,
                    Err(err) => {
                        let _ = event_tx.send(BridgeEvent::SftpError {
                            side,
                            generation,
                            message: err.to_string(),
                        });
                        return;
                    }
                };

            let home_dir = client.home_dir().to_string();
            let (cwd, entries) = match client.list_dir(&home_dir).await {
                Ok(res) => res,
                Err(err) => {
                    let _ = client.close().await;
                    let _ = event_tx.send(BridgeEvent::SftpError {
                        side,
                        generation,
                        message: err.to_string(),
                    });
                    return;
                }
            };

            let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
            let _ = event_tx.send(BridgeEvent::SftpConnected {
                side,
                generation,
                cmd_tx,
                cwd: cwd.clone(),
                entries,
            });

            let mut current_cwd = cwd;
            while let Some(cmd) = cmd_rx.recv().await {
                match cmd {
                    SftpCommand::Close => break,
                    SftpCommand::List(path) => match client.list_dir(&path).await {
                        Ok((next_cwd, next_entries)) => {
                            current_cwd = next_cwd.clone();
                            let _ = event_tx.send(BridgeEvent::SftpDirListed {
                                side,
                                generation,
                                cwd: next_cwd,
                                entries: next_entries,
                            });
                        }
                        Err(err) => {
                            let _ = event_tx.send(BridgeEvent::SftpError {
                                side,
                                generation,
                                message: err.to_string(),
                            });
                        }
                    },
                    SftpCommand::Mkdir(path) => match client.mkdir(&path).await {
                        Ok(()) => {
                            let _ = event_tx.send(BridgeEvent::SftpActionDone {
                                side,
                                generation,
                                message: "Folder created".to_string(),
                                refresh_cwd: true,
                            });
                        }
                        Err(err) => {
                            let _ = event_tx.send(BridgeEvent::SftpError {
                                side,
                                generation,
                                message: err.to_string(),
                            });
                        }
                    },
                    SftpCommand::Rename { old, new } => match client.rename(&old, &new).await {
                        Ok(()) => {
                            let _ = event_tx.send(BridgeEvent::SftpActionDone {
                                side,
                                generation,
                                message: "Renamed successfully".to_string(),
                                refresh_cwd: true,
                            });
                        }
                        Err(err) => {
                            let _ = event_tx.send(BridgeEvent::SftpError {
                                side,
                                generation,
                                message: err.to_string(),
                            });
                        }
                    },
                    SftpCommand::Delete { path, is_dir } => {
                        match client.remove(&path, is_dir).await {
                            Ok(()) => {
                                let _ = event_tx.send(BridgeEvent::SftpActionDone {
                                    side,
                                    generation,
                                    message: "Deleted".to_string(),
                                    refresh_cwd: true,
                                });
                            }
                            Err(err) => {
                                let _ = event_tx.send(BridgeEvent::SftpError {
                                    side,
                                    generation,
                                    message: err.to_string(),
                                });
                            }
                        }
                    }
                    SftpCommand::Chmod { path, mode } => match client.chmod(&path, mode).await {
                        Ok(()) => {
                            let _ = event_tx.send(BridgeEvent::SftpActionDone {
                                side,
                                generation,
                                message: format!("Updated permissions to {:o}", mode & 0o7777),
                                refresh_cwd: true,
                            });
                        }
                        Err(err) => {
                            let _ = event_tx.send(BridgeEvent::SftpError {
                                side,
                                generation,
                                message: err.to_string(),
                            });
                        }
                    },
                    SftpCommand::ReadText { path, filename } => {
                        match client.read_text(&path, MAX_EDITOR_FILE_BYTES).await {
                            Ok(content) => {
                                let _ = event_tx.send(BridgeEvent::SftpFileLoaded {
                                    side,
                                    generation,
                                    path,
                                    filename,
                                    content,
                                });
                            }
                            Err(err) => {
                                let _ = event_tx.send(BridgeEvent::SftpError {
                                    side,
                                    generation,
                                    message: err.to_string(),
                                });
                            }
                        }
                    }
                    SftpCommand::WriteText { path, content } => {
                        match client.write_text(&path, &content).await {
                            Ok(()) => {
                                let _ = event_tx.send(BridgeEvent::SftpActionDone {
                                    side,
                                    generation,
                                    message: "Saved remote file".to_string(),
                                    refresh_cwd: true,
                                });
                            }
                            Err(err) => {
                                let _ = event_tx.send(BridgeEvent::SftpError {
                                    side,
                                    generation,
                                    message: err.to_string(),
                                });
                            }
                        }
                    }
                    SftpCommand::Transfer {
                        transfer_id,
                        direction,
                        local_path,
                        remote_path,
                        cancel,
                        policy_ctx,
                    } => {
                        let sftp = client.sftp_session();
                        let tx = event_tx.clone();
                        tokio::spawn(async move {
                            let _ = run_transfer(
                                sftp,
                                transfer_id,
                                direction,
                                local_path,
                                remote_path,
                                policy_ctx,
                                cancel,
                                move |progress| {
                                    let _ = tx.send(BridgeEvent::SftpTransferProgress(progress));
                                },
                            )
                            .await;
                        });
                    }
                }
            }

            let _ = current_cwd;
            let _ = client.close().await;
        });
    }

    /// Starts a live terminal share relay forwarding PTY/SSH output and receiving viewer events.
    pub fn start_share_relay(
        &self,
        tab_id: u64,
        pane_id: u64,
        server_url: String,
        share_id: String,
        host_token: Zeroizing<String>,
    ) -> mpsc::UnboundedSender<ShareHostOutbound> {
        let (out_tx, out_rx) = mpsc::unbounded_channel();
        let (in_tx, mut in_rx) = mpsc::unbounded_channel();
        let event_tx = self.event_tx.clone();

        tokio::spawn(async move {
            let relay_fut = run_share_host_session(server_url, share_id, host_token, out_rx, in_tx);
            let fwd_fut = async move {
                while let Some(ev) = in_rx.recv().await {
                    let mapped = match ev {
                        ShareHostInbound::ViewerInput(bytes) => BridgeEvent::ShareViewerInput {
                            tab_id,
                            pane_id,
                            bytes,
                        },
                        ShareHostInbound::ViewerCount(count) => {
                            BridgeEvent::ShareViewerCount { pane_id, count }
                        }
                        ShareHostInbound::ModeChanged(mode) => {
                            BridgeEvent::ShareModeUpdated { pane_id, mode }
                        }
                        ShareHostInbound::Ended(reason) | ShareHostInbound::Error(reason) => {
                            BridgeEvent::ShareEnded { pane_id, reason }
                        }
                    };
                    if event_tx.send(mapped).is_err() {
                        break;
                    }
                }
            };
            tokio::join!(relay_fut, fwd_fut);
        });

        out_tx
    }

    /// Launches an isolated headless Chrome/Chromium CDP browser controller for one Browser tab.
    #[allow(clippy::too_many_arguments)]
    pub fn start_browser_cdp(
        &self,
        tab_id: u64,
        binary: PathBuf,
        profile_dir: PathBuf,
        cleanup_profile_on_exit: bool,
        initial_url: String,
        initial_width: u32,
        initial_height: u32,
        ignore_tls_errors: bool,
    ) -> mpsc::UnboundedSender<BrowserCommand> {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
        let bridge_tx = self.event_tx.clone();
        let profile_cleanup = cleanup_profile_on_exit.then(|| profile_dir.clone());

        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let runner = run_cdp_browser_session(
                    binary,
                    profile_dir,
                    initial_url,
                    initial_width,
                    initial_height,
                    ignore_tls_errors,
                    cmd_rx,
                    ev_tx,
                );
                let fwd = async move {
                    while let Some(event) = ev_rx.recv().await {
                        if bridge_tx
                            .send(BridgeEvent::Browser { tab_id, event })
                            .is_err()
                        {
                            break;
                        }
                    }
                };
                tokio::join!(runner, fwd);
                if let Some(dir) = profile_cleanup {
                    let _ = std::fs::remove_dir_all(&dir);
                }
            });
        } else if let Some(dir) = profile_cleanup {
            let _ = std::fs::remove_dir_all(&dir);
        }

        cmd_tx
    }
}

impl Default for SessionBridge {
    fn default() -> Self {
        Self::new()
    }
}

struct UiSshPrompter {
    store: Arc<VaultStore>,
    tab_id: u64,
    pane_id: u64,
    host_id: Option<String>,
    key_id: Option<String>,
    event_tx: mpsc::UnboundedSender<BridgeEvent>,
    next_prompt_id: Arc<AtomicU64>,
}

impl UiSshPrompter {
    async fn ask(&self, kind: PromptKind) -> Option<PromptReply> {
        let (reply_tx, reply_rx) = oneshot::channel();
        let prompt = PendingPrompt {
            id: self.next_prompt_id.fetch_add(1, Ordering::Relaxed),
            tab_id: self.tab_id,
            pane_id: self.pane_id,
            kind,
            reply_tx: Arc::new(Mutex::new(Some(reply_tx))),
        };
        self.event_tx.send(BridgeEvent::Prompt(prompt)).ok()?;
        reply_rx.await.ok()
    }
}

impl SshPrompter for UiSshPrompter {
    fn verify_host_key(&self, req: HostKeyPrompt) -> BoxFuture<'_, HostKeyDecision> {
        Box::pin(async move {
            let kind = match req.check {
                HostKeyCheck::Changed {
                    key_type,
                    fingerprint,
                    old_fingerprint,
                } => PromptKind::HostKeyChanged {
                    host: req.host,
                    port: req.port,
                    key_type,
                    fingerprint,
                    old_fingerprint,
                },
                HostKeyCheck::New {
                    key_type,
                    fingerprint,
                } => PromptKind::HostKeyNew {
                    host: req.host,
                    port: req.port,
                    key_type,
                    fingerprint,
                },
                HostKeyCheck::Match => return HostKeyDecision::Accept,
            };

            match self.ask(kind).await {
                Some(PromptReply::HostKey(decision)) => decision,
                _ => HostKeyDecision::Reject,
            }
        })
    }

    fn prompt_username(&self, host: &str) -> BoxFuture<'_, Option<String>> {
        let host = host.to_string();
        Box::pin(async move {
            match self.ask(PromptKind::Username { host }).await {
                Some(PromptReply::Username(user)) => user,
                _ => None,
            }
        })
    }

    fn prompt_password(
        &self,
        host: &str,
        username: &str,
        retry: bool,
    ) -> BoxFuture<'_, Option<SecretPromptAnswer>> {
        let host = host.to_string();
        let username = username.to_string();
        Box::pin(async move {
            match self
                .ask(PromptKind::Password {
                    host,
                    username,
                    retry,
                })
                .await
            {
                Some(PromptReply::Secret(ans)) => ans,
                _ => None,
            }
        })
    }

    fn prompt_passphrase(
        &self,
        key_label: &str,
        retry: bool,
    ) -> BoxFuture<'_, Option<SecretPromptAnswer>> {
        let key_label = key_label.to_string();
        Box::pin(async move {
            match self.ask(PromptKind::Passphrase { key_label, retry }).await {
                Some(PromptReply::Secret(ans)) => ans,
                _ => None,
            }
        })
    }

    fn prompt_keyboard_interactive(
        &self,
        name: &str,
        instructions: &str,
        prompts: Vec<KbdPrompt>,
    ) -> BoxFuture<'_, Option<Vec<Zeroizing<String>>>> {
        let name = name.to_string();
        let instructions = instructions.to_string();
        Box::pin(async move {
            match self
                .ask(PromptKind::KeyboardInteractive {
                    name,
                    instructions,
                    prompts,
                })
                .await
            {
                Some(PromptReply::KeyboardInteractive(ans)) => ans,
                _ => None,
            }
        })
    }

    fn on_host_key_accepted(&self, entry: KnownHostEntry) -> BoxFuture<'_, ()> {
        let store = Arc::clone(&self.store);
        let event_tx = self.event_tx.clone();
        Box::pin(async move {
            match store.upsert_known_host(&entry) {
                Ok(_) => {
                    let _ = event_tx.send(BridgeEvent::VaultChanged);
                }
                Err(err) => {
                    tracing::warn!(error = %err, "failed to persist accepted host key");
                }
            }
        })
    }

    fn on_secret_saved(
        &self,
        kind: SavedSecretKind,
        value: Zeroizing<String>,
    ) -> BoxFuture<'_, ()> {
        let store = Arc::clone(&self.store);
        let host_id = self.host_id.clone();
        let key_id = self.key_id.clone();
        let event_tx = self.event_tx.clone();

        Box::pin(async move {
            match kind {
                SavedSecretKind::Password => {
                    if let Some(id) = host_id {
                        if let Ok(Some(host)) = store.get_host(&id) {
                            let input = HostInput {
                                id: Some(host.id),
                                label: host.label,
                                address: host.address,
                                port: host.port,
                                group_id: host.group_id,
                                tags: host.tags,
                                os_hint: host.os_hint,
                                username: host.username,
                                password: SecretUpdate::Set(value),
                                identity_id: host.identity_id,
                                key_id: host.key_id,
                                jump_host_id: host.jump_host_id,
                                theme: host.theme,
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
                            if store.save_host(input).is_ok() {
                                let _ = event_tx.send(BridgeEvent::VaultChanged);
                            }
                        }
                    }
                }
                SavedSecretKind::Passphrase => {
                    if let Some(id) = key_id {
                        if let (Ok(Some(key)), Ok(secrets)) =
                            (store.get_key(&id), store.get_key_secrets(&id))
                        {
                            let input = SshKeyInput {
                                id: Some(key.id),
                                label: key.label,
                                key_type: key.key_type,
                                public_key: key.public_key,
                                private_key: secrets.private_key,
                                encrypted: key.encrypted,
                                passphrase: SecretUpdate::Set(value),
                            };
                            if store.save_key(input).is_ok() {
                                let _ = event_tx.send(BridgeEvent::VaultChanged);
                            }
                        }
                    }
                }
            }
        })
    }
}

pub(crate) fn persist_detected_host_os(store: &VaultStore, host_id: &str, os_key: &str) -> bool {
    let Ok(Some(host)) = store.get_host(host_id) else {
        return false;
    };
    if host
        .os_hint
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
    {
        return false;
    }
    let input = HostInput {
        id: Some(host.id),
        label: host.label,
        address: host.address,
        port: host.port,
        group_id: host.group_id,
        tags: host.tags,
        os_hint: Some(os_key.to_string()),
        username: host.username,
        password: SecretUpdate::Keep,
        identity_id: host.identity_id,
        key_id: host.key_id,
        jump_host_id: host.jump_host_id,
        theme: host.theme,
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
    store.save_host(input).is_ok()
}

#[allow(clippy::too_many_arguments)]
fn build_prompters(
    store: &Arc<VaultStore>,
    event_tx: &mpsc::UnboundedSender<BridgeEvent>,
    next_prompt_id: &Arc<AtomicU64>,
    tab_id: u64,
    pane_id: u64,
    jumps: Vec<HopLaunchSpec>,
    host_id: Option<String>,
    key_id: Option<String>,
) -> (Vec<SshHopConfig>, Arc<dyn SshPrompter>) {
    let hop_configs: Vec<SshHopConfig> = jumps
        .into_iter()
        .map(|hop| SshHopConfig {
            interactive: hop.config,
            prompter: Arc::new(UiSshPrompter {
                store: Arc::clone(store),
                tab_id,
                pane_id,
                host_id: Some(hop.host_id),
                key_id: hop.key_id,
                event_tx: event_tx.clone(),
                next_prompt_id: Arc::clone(next_prompt_id),
            }),
        })
        .collect();

    let prompter: Arc<dyn SshPrompter> = Arc::new(UiSshPrompter {
        store: Arc::clone(store),
        tab_id,
        pane_id,
        host_id,
        key_id,
        event_tx: event_tx.clone(),
        next_prompt_id: Arc::clone(next_prompt_id),
    });

    (hop_configs, prompter)
}

async fn run_pty_event_loop(
    mut pty: LocalPtySession,
    event_tx: mpsc::UnboundedSender<BridgeEvent>,
    tab_id: u64,
    pane_id: u64,
    label: &str,
) {
    let Some(mut pty_rx) = pty.take_receiver() else {
        let _ = event_tx.send(BridgeEvent::Failed {
            tab_id,
            pane_id,
            message: format!("failed to acquire {label} event receiver"),
        });
        return;
    };

    let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel();
    let _ = event_tx.send(BridgeEvent::Connected {
        tab_id,
        pane_id,
        cmd_tx,
    });

    let mut active_capture: Option<CaptureTracker> = None;

    loop {
        tokio::select! {
            maybe_ev = pty_rx.recv() => {
                if let Some(SessionEvent::Output(ref bytes)) = maybe_ev {
                    if let Some(cap) = active_capture.as_mut() {
                        if cap.on_output_bytes(bytes) {
                            if let Some(done) = active_capture.take() {
                                done.finish_parsed();
                            }
                        }
                    }
                }
                if !forward_session_event(&event_tx, tab_id, pane_id, maybe_ev) {
                    if let Some(cap) = active_capture.take() {
                        cap.finish_interrupted(true, false);
                    }
                    break;
                }
            }
            _ = async {
                if active_capture.is_some() {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {
                if let Some(cap) = active_capture.as_ref() {
                    let stopped = cap.cancel.load(Ordering::Relaxed);
                    let timed_out = tokio::time::Instant::now() >= cap.deadline;
                    if stopped || timed_out {
                        let _ = pty.write(b"\x03");
                        if let Some(done) = active_capture.take() {
                            done.finish_interrupted(stopped, timed_out);
                        }
                    }
                }
            }
            maybe_cmd = cmd_rx.recv() => {
                match maybe_cmd {
                    Some(SessionCommand::Write(bytes)) => {
                        if let Err(err) = pty.write(&bytes) {
                            let _ = event_tx.send(BridgeEvent::Failed {
                                tab_id,
                                pane_id,
                                message: err.to_string(),
                            });
                            break;
                        }
                    }
                    Some(SessionCommand::Resize(new_size)) => {
                        let _ = pty.resize(new_size);
                    }
                    Some(SessionCommand::FetchMetrics) => {
                        if label == "PTY" {
                            let tx = event_tx.clone();
                            tokio::spawn(async move {
                                let res = collect_local_host_metrics().await;
                                let _ = tx.send(BridgeEvent::Metrics {
                                    tab_id,
                                    pane_id,
                                    result: res,
                                });
                            });
                        } else {
                            let _ = event_tx.send(BridgeEvent::Metrics {
                                tab_id,
                                pane_id,
                                result: Err(
                                    "Server Health Dashboard is supported for SSH and Local sessions"
                                        .to_string(),
                                ),
                            });
                        }
                    }
                    Some(SessionCommand::ExecCapture {
                        command,
                        nonce,
                        timeout,
                        cancel,
                        shell_kind,
                        reply,
                    }) => {
                        if label == "PTY" {
                            if let Some(prev) = active_capture.take() {
                                prev.finish_interrupted(true, false);
                            }
                            let wrapped = CaptureTracker::wrap_command_for_shell(
                                &command,
                                &nonce,
                                shell_kind,
                            );
                            if let Err(err) = pty.write(wrapped.as_bytes()) {
                                let _ = reply.send(ExecCaptureResult {
                                    output: err.to_string(),
                                    exit_code: Some(1),
                                    timed_out: false,
                                    stopped: false,
                                });
                            } else {
                                active_capture =
                                    Some(CaptureTracker::new(nonce, timeout, cancel, reply));
                            }
                        } else {
                            let _ = reply.send(ExecCaptureResult {
                                output: "Autonomous capture is supported for SSH and Local sessions"
                                    .to_string(),
                                exit_code: Some(1),
                                timed_out: false,
                                stopped: false,
                            });
                        }
                    }
                    Some(SessionCommand::Close) | None => {
                        if let Some(cap) = active_capture.take() {
                            cap.finish_interrupted(true, false);
                        }
                        break;
                    }
                }
            }
        }
    }

    let _ = tokio::task::spawn_blocking(move || pty.close()).await;
}

async fn collect_local_host_metrics() -> Result<ServerMetrics, String> {
    let future = tokio::task::spawn_blocking(|| {
        std::process::Command::new("sh")
            .arg("-c")
            .arg(METRICS_COMMAND)
            .output()
    });
    let out = tokio::time::timeout(std::time::Duration::from_secs(3), future)
        .await
        .map_err(|_| "Local metrics probe timed out".to_string())?
        .map_err(|err| format!("Failed to join local metrics task: {err}"))?
        .map_err(|err| format!("Failed to run local metrics probe: {err}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    if stdout.trim().is_empty() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(if stderr.trim().is_empty() {
            "Local metrics probe produced no output".to_string()
        } else {
            stderr.trim().to_string()
        });
    }
    Ok(parse_linux_metrics_output(&stdout))
}

fn forward_session_event(
    event_tx: &mpsc::UnboundedSender<BridgeEvent>,
    tab_id: u64,
    pane_id: u64,
    ev: Option<SessionEvent>,
) -> bool {
    match ev {
        Some(SessionEvent::Output(bytes)) => {
            let _ = event_tx.send(BridgeEvent::Output {
                tab_id,
                pane_id,
                bytes,
            });
            true
        }
        Some(SessionEvent::TitleChanged(title)) => {
            let _ = event_tx.send(BridgeEvent::TitleChanged {
                tab_id,
                pane_id,
                title,
            });
            true
        }
        Some(SessionEvent::Exited(code)) => {
            let _ = event_tx.send(BridgeEvent::Exited {
                tab_id,
                pane_id,
                code,
            });
            false
        }
        Some(SessionEvent::Error(message)) => {
            let _ = event_tx.send(BridgeEvent::Failed {
                tab_id,
                pane_id,
                message,
            });
            false
        }
        None => {
            let _ = event_tx.send(BridgeEvent::Exited {
                tab_id,
                pane_id,
                code: None,
            });
            false
        }
    }
}

struct CaptureTracker {
    marker_prefix: String,
    deadline: tokio::time::Instant,
    cancel: Arc<AtomicBool>,
    buffer: String,
    parsed_result: Option<(String, i32)>,
    reply: Option<oneshot::Sender<ExecCaptureResult>>,
}

impl CaptureTracker {
    #[cfg(test)]
    fn wrap_command(command: &str, nonce: &str) -> String {
        Self::wrap_command_for_shell(command, nonce, ExecShellKind::Posix)
    }

    fn wrap_command_for_shell(command: &str, nonce: &str, shell_kind: ExecShellKind) -> String {
        match shell_kind {
            ExecShellKind::Posix => {
                format!(" {command}; printf '\\n__GEMA_CAP_{nonce}_%d__\\n' $?\n")
            }
            ExecShellKind::RouterOs => {
                format!("{command}\r\n:put \"__GEMA_CAP_{nonce}_0__\"\r\n")
            }
        }
    }

    fn new(
        nonce: String,
        timeout: Duration,
        cancel: Arc<AtomicBool>,
        reply: oneshot::Sender<ExecCaptureResult>,
    ) -> Self {
        Self {
            marker_prefix: format!("__GEMA_CAP_{nonce}_"),
            deadline: tokio::time::Instant::now() + timeout,
            cancel,
            buffer: String::new(),
            parsed_result: None,
            reply: Some(reply),
        }
    }

    fn on_output_bytes(&mut self, bytes: &[u8]) -> bool {
        let stripped = strip_ansi_sequences(&String::from_utf8_lossy(bytes));
        self.buffer.push_str(&stripped);
        const MAX_CAP_BYTES: usize = 24 * 1024;
        if self.buffer.len() > MAX_CAP_BYTES {
            let cut = self.buffer.len() - MAX_CAP_BYTES;
            let aligned = (cut..self.buffer.len())
                .find(|&i| self.buffer.is_char_boundary(i))
                .unwrap_or(self.buffer.len());
            self.buffer.drain(..aligned);
        }

        if let Some(res) = extract_capture_output(&self.buffer, &self.marker_prefix) {
            self.parsed_result = Some(res);
            return true;
        }
        false
    }

    fn finish_parsed(mut self) {
        if let Some(reply) = self.reply.take() {
            let (output, code) = self.parsed_result.unwrap_or_default();
            let _ = reply.send(ExecCaptureResult {
                output,
                exit_code: Some(code),
                timed_out: false,
                stopped: false,
            });
        }
    }

    fn finish_interrupted(mut self, stopped: bool, timed_out: bool) {
        if let Some(reply) = self.reply.take() {
            let _ = reply.send(ExecCaptureResult {
                output: self.buffer.trim().to_string(),
                exit_code: None,
                timed_out,
                stopped,
            });
        }
    }
}

fn extract_capture_output(buffer: &str, marker_prefix: &str) -> Option<(String, i32)> {
    let mut kept_lines = Vec::new();
    let mut found_code = None;

    for raw_line in buffer.lines() {
        let trimmed = raw_line.trim();
        if let Some(after) = trimmed.strip_prefix(marker_prefix) {
            if let Some(code_str) = after.strip_suffix("__") {
                if let Ok(code) = code_str.parse::<i32>() {
                    found_code = Some(code);
                    break;
                }
            }
        }
        // Drop echoed command wrapper lines containing the literal template token.
        if raw_line.contains(marker_prefix) {
            continue;
        }
        kept_lines.push(raw_line);
    }

    let code = found_code?;
    let cleaned = kept_lines.join("\n").trim().to_string();
    Some((cleaned, code))
}

fn bridge_event_stream(key: &BridgeStreamKey) -> impl Stream<Item = BridgeEvent> {
    let receiver_slot = Arc::clone(&key.receiver);
    stream::channel(
        128,
        move |mut output: iced::futures::channel::mpsc::Sender<BridgeEvent>| async move {
            let maybe_rx = receiver_slot.lock().await.take();
            if let Some(mut rx) = maybe_rx {
                while let Some(event) = rx.recv().await {
                    if output.send(event).await.is_err() {
                        break;
                    }
                }
            }
        },
    )
}

impl CaptureTracker {
    #[cfg(test)]
    fn wrap_matches(&self, s: &str) -> bool {
        s.contains(&self.marker_prefix)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_tracker_parses_exit_code_strips_ansi_and_ignores_echo() {
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = oneshot::channel();
        let mut tracker =
            CaptureTracker::new("abc123".to_string(), Duration::from_secs(10), cancel, tx);

        let wrapped = CaptureTracker::wrap_command("uname -a", "abc123");
        assert!(tracker.wrap_matches(&wrapped));
        assert!(!tracker.on_output_bytes(wrapped.as_bytes()));
        assert!(!tracker.on_output_bytes(b"\x1b[32mLinux host 6.8\x1b[0m\r\n"));
        assert!(tracker.on_output_bytes(b"__GEMA_CAP_abc123_0__\r\n"));

        tracker.finish_parsed();
        let res = rx.blocking_recv().expect("capture result");
        assert_eq!(res.exit_code, Some(0));
        assert_eq!(res.output, "Linux host 6.8");
        assert!(!res.timed_out);
        assert!(!res.stopped);
    }

    #[test]
    fn capture_tracker_wraps_and_parses_routeros_put_marker() {
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = oneshot::channel();
        let mut tracker =
            CaptureTracker::new("ros42".to_string(), Duration::from_secs(10), cancel, tx);

        let wrapped = CaptureTracker::wrap_command_for_shell(
            "/system resource print",
            "ros42",
            ExecShellKind::RouterOs,
        );
        assert!(wrapped.contains(":put \"__GEMA_CAP_ros42_0__\""));
        assert!(!tracker.on_output_bytes(b"[admin@CORE] > /system resource print\r\n"));
        assert!(!tracker.on_output_bytes(b"uptime: 3d12h\r\nfree-memory: 210MiB\r\n"));
        assert!(!tracker.on_output_bytes(b"[admin@CORE] > :put \"__GEMA_CAP_ros42_0__\"\r\n"));
        assert!(tracker.on_output_bytes(b"__GEMA_CAP_ros42_0__\r\n"));

        tracker.finish_parsed();
        let res = rx.blocking_recv().expect("capture result");
        assert_eq!(res.exit_code, Some(0));
        assert!(res.output.contains("uptime: 3d12h"));
        assert!(!res.output.contains("__GEMA_CAP_ros42_0__"));
    }

    #[test]
    fn persist_detected_host_os_sets_empty_hint_and_preserves_existing_hint_and_secrets() {
        use gema_core::domain::{BackspaceMode, HostInput};
        use gema_storage::InMemorySecretStore;
        use zeroize::Zeroizing;

        let store =
            VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("in-memory");
        let saved = store
            .save_host(HostInput {
                id: None,
                label: "Speedtest".to_string(),
                address: "10.0.0.50".to_string(),
                port: Some(22),
                group_id: None,
                tags: Vec::new(),
                os_hint: None,
                username: Some("root".to_string()),
                password: SecretUpdate::Set(Zeroizing::new("s3cr3t!".to_string())),
                identity_id: None,
                key_id: None,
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
            .expect("save host");

        assert!(persist_detected_host_os(&store, &saved.id, "ubuntu"));
        let updated = store.get_host(&saved.id).expect("get").expect("exists");
        assert_eq!(updated.os_hint.as_deref(), Some("ubuntu"));
        let secrets = store.get_host_secrets(&saved.id).expect("secrets");
        assert_eq!(
            secrets.password.as_deref().map(String::as_str),
            Some("s3cr3t!")
        );

        assert!(!persist_detected_host_os(&store, &saved.id, "debian"));
        let still_ubuntu = store.get_host(&saved.id).expect("get").expect("exists");
        assert_eq!(still_ubuntu.os_hint.as_deref(), Some("ubuntu"));
    }
}
