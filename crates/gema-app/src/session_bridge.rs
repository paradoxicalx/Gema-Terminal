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
use gema_core::domain::{
    HostInput, KnownHostEntry, PortForward, RemoteDesktopInput, SecretUpdate, SshKeyInput,
};
use gema_core::host_key::HostKeyCheck;
use gema_core::metrics::{parse_linux_metrics_output, ServerMetrics, METRICS_COMMAND};
use gema_core::{HostKeyDecision, SessionEvent, TermSize};
use gema_protocols::{
    LocalPtyConfig, LocalPtySession, SerialConfig, SerialSession, TelnetConfig, TelnetSession,
};
use gema_remote::{
    CertificateCheck, PasswordPrompt, RdpConfig, RdpConnectError, RdpSession, RemoteEvent,
    RemoteInput, VncAuth, VncConfig, VncConnectError, VncSession,
};
use gema_sftp::{
    run_transfer, FileEntry, OnExisting, PathPolicyContext, RemoteSftpClient, SftpSession,
    TransferDirection, TransferJob, TransferProgress, TransferSide, TransferState,
    MAX_EDITOR_FILE_BYTES,
};
use gema_ssh::{
    bootstrap_mosh_via_jumps, connect_proxy_stream, connect_transport, start_port_forward,
    BoxFuture, ConnectionProgress, HostKeyPrompt, KbdPrompt, PortForwardRequest, ProxyConfig,
    SavedSecretKind, SecretPromptAnswer, SshHopConfig, SshInteractiveConfig, SshPrompter,
    SshSession, SshTransportGuard,
};
use gema_storage::VaultStore;
use gema_sync::share::{
    run_share_host_session, ShareAccessMode, ShareHostInbound, ShareHostOutbound,
};
use gema_sync::ws::run_vault_ws_listener;
use gema_term::TerminalEngine;
use iced::futures::sink::SinkExt;
use iced::futures::Stream;
use iced::{stream, Subscription};
use tokio::sync::{mpsc, oneshot, Semaphore};
use zeroize::Zeroizing;

use crate::reconnect::may_recover;
use crate::state::summarize_errors;

/// Transfers that a server gets at the same time. The others wait, because servers
/// allow only so many open files.
const MAX_ACTIVE_TRANSFERS: usize = 3;

/// Tells the interface how a change of several remote files went.
async fn report_changes(
    event_tx: &mpsc::UnboundedSender<BridgeEvent>,
    client: &RemoteSftpClient,
    (side, generation): (SftpPaneSide, u64),
    cwd: &str,
    result: Result<String, String>,
) {
    let event = match result {
        Ok(message) => BridgeEvent::SftpActionDone {
            side,
            generation,
            message,
            refresh_cwd: true,
        },
        Err(message) => {
            // Some of the files may have changed all the same.
            if let Ok((cwd, entries)) = client.list_dir(cwd).await {
                let _ = event_tx.send(BridgeEvent::SftpDirListed {
                    side,
                    generation,
                    cwd,
                    entries,
                });
            }
            BridgeEvent::SftpError {
                side,
                generation,
                message,
            }
        }
    };
    let _ = event_tx.send(event);
}

/// Target hop parameters for multi-hop `ProxyJump` authentication and host-key trust.
#[derive(Clone)]
pub struct HopLaunchSpec {
    pub config: SshInteractiveConfig,
    pub host_id: String,
    pub key_id: Option<String>,
}

/// Everything needed to reach the SSH host a remote desktop is tunnelled through.
pub struct VncTunnelPlan {
    pub jumps: Vec<HopLaunchSpec>,
    pub target: SshInteractiveConfig,
    pub host_id: String,
    pub key_id: Option<String>,
}

/// Wrong-password attempts allowed before giving up.
const VNC_PASSWORD_ATTEMPTS: usize = 3;
const RDP_PASSWORD_ATTEMPTS: usize = 3;

/// How a presented RDP certificate relates to the one pinned for the connection.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CertificateTrust {
    /// Same as the pinned one: continue silently.
    Pinned,
    /// Never seen for this connection: ask, then pin.
    New,
    /// Differs from the pinned one: warn loudly, default to refusing.
    Changed { previous: String },
    /// The stored pin could not be read. Refuse: treating this as "new" would
    /// hide a changed certificate behind the harmless-looking first-use prompt.
    Unknown,
}

pub(crate) fn certificate_trust(
    pinned: Result<Option<String>, gema_core::GemaError>,
    presented: &str,
) -> CertificateTrust {
    match pinned {
        Err(_) => CertificateTrust::Unknown,
        Ok(None) => CertificateTrust::New,
        Ok(Some(p)) if p == presented => CertificateTrust::Pinned,
        Ok(Some(previous)) => CertificateTrust::Changed { previous },
    }
}

/// What the RDP connection needs, resolved from the saved entry before connecting.
pub struct RdpLaunch {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub domain: Option<String>,
    pub nla: bool,
    /// Saved password, if the keychain gave one.
    pub password: Option<Zeroizing<String>>,
    pub width: u16,
    pub height: u16,
}

/// Opens an RDP session, through an SSH tunnel when a plan is given.
///
/// The server certificate is checked against the pin for this connection *before*
/// any credential is sent: unknown ones are shown for approval and then pinned,
/// changed ones get the red "changed" warning (Cancel is the default). The
/// saved password is tried first; otherwise, or after a refusal, the user is
/// asked (up to [`RDP_PASSWORD_ATTEMPTS`] times). A password the user chose to
/// save is written to the OS keychain only after the login succeeded.
async fn connect_rdp(
    store: &Arc<VaultStore>,
    event_tx: &mpsc::UnboundedSender<BridgeEvent>,
    next_prompt_id: Arc<AtomicU64>,
    remote_id: &str,
    launch: &RdpLaunch,
    tunnel: Option<VncTunnelPlan>,
) -> Result<(RdpSession, Option<SshTransportGuard>), gema_core::GemaError> {
    use gema_core::GemaError;

    let make_prompter = |host_id: String, key_id: Option<String>| UiSshPrompter {
        store: Arc::clone(store),
        tab_id: 0,
        pane_id: 0,
        host_id: Some(host_id),
        key_id,
        event_tx: event_tx.clone(),
        next_prompt_id: Arc::clone(&next_prompt_id),
    };

    let transport = match tunnel {
        None => None,
        Some(plan) => {
            let hops: Vec<SshHopConfig> = plan
                .jumps
                .into_iter()
                .map(|hop| SshHopConfig {
                    interactive: hop.config,
                    prompter: Arc::new(make_prompter(hop.host_id, hop.key_id)),
                })
                .collect();
            let target_prompter: Arc<dyn SshPrompter> =
                Arc::new(make_prompter(plan.host_id, plan.key_id));
            Some(connect_transport(&hops, &plan.target, &target_prompter).await?)
        }
    };

    let to_save: Arc<Mutex<Option<Zeroizing<String>>>> = Arc::new(Mutex::new(None));
    let mut saved = launch.password.clone();
    let mut outcome: Result<RdpSession, GemaError> =
        Err(GemaError::Protocol("RDP connection failed".to_string()));

    for attempt in 0..RDP_PASSWORD_ATTEMPTS {
        let password = match saved.take() {
            Some(password) => password,
            None => {
                let prompter = make_prompter(remote_id.to_string(), None);
                let answer = prompter
                    .ask(PromptKind::RdpPassword {
                        host: launch.host.clone(),
                        username: launch.username.clone(),
                        retry: attempt > 0,
                    })
                    .await;
                match answer {
                    Some(PromptReply::Secret(Some(answer))) if !answer.value.is_empty() => {
                        if answer.save {
                            if let Ok(mut slot) = to_save.lock() {
                                *slot = Some(answer.value.clone());
                            }
                        }
                        answer.value
                    }
                    _ => {
                        outcome = Err(GemaError::Protocol("RDP password required".to_string()));
                        break;
                    }
                }
            }
        };
        let config = RdpConfig {
            host: launch.host.clone(),
            port: launch.port,
            username: launch.username.clone(),
            domain: launch.domain.clone(),
            password,
            width: launch.width,
            height: launch.height,
            nla: launch.nla,
        };

        let check = rdp_certificate_check(
            Arc::clone(store),
            make_prompter(remote_id.to_string(), None),
            remote_id.to_string(),
            launch.host.clone(),
            launch.port,
        );
        let attempt_result = match &transport {
            Some(transport) => match transport.open_tcp_channel(&launch.host, launch.port).await {
                Ok(stream) => RdpSession::connect_stream(stream, &config, check).await,
                Err(err) => Err(RdpConnectError::Other(err)),
            },
            None => RdpSession::connect_tcp(&config, check).await,
        };
        match attempt_result {
            Ok(session) => {
                outcome = Ok(session);
                break;
            }
            Err(RdpConnectError::AuthFailed) => {
                outcome = Err(RdpConnectError::AuthFailed.into());
                if let Ok(mut slot) = to_save.lock() {
                    *slot = None;
                }
            }
            Err(other) => {
                outcome = Err(other.into());
                break;
            }
        }
    }

    match outcome {
        Ok(session) => {
            let password = to_save.lock().ok().and_then(|mut slot| slot.take());
            if let Some(password) = password {
                save_remote_password(store, event_tx, remote_id, password);
            }
            Ok((session, transport))
        }
        Err(err) => {
            if let Some(transport) = transport {
                let _ = transport.close().await;
            }
            Err(err)
        }
    }
}

/// Builds the certificate check for one RDP connection attempt.
fn rdp_certificate_check(
    store: Arc<VaultStore>,
    prompter: UiSshPrompter,
    remote_id: String,
    host: String,
    port: u16,
) -> CertificateCheck {
    Box::new(move |cert| {
        Box::pin(async move {
            let pinned = store.rdp_certificate(&remote_id);
            let kind = match certificate_trust(pinned, &cert.fingerprint) {
                CertificateTrust::Unknown => return false,
                CertificateTrust::Pinned => return true,
                CertificateTrust::New => PromptKind::HostKeyNew {
                    host,
                    port,
                    key_type: "RDP certificate (SHA-256)".to_string(),
                    fingerprint: cert.fingerprint.clone(),
                },
                CertificateTrust::Changed { previous } => PromptKind::HostKeyChanged {
                    host,
                    port,
                    key_type: "RDP certificate (SHA-256)".to_string(),
                    fingerprint: cert.fingerprint.clone(),
                    old_fingerprint: previous,
                },
            };
            match prompter.ask(kind).await {
                Some(PromptReply::HostKey(HostKeyDecision::Accept)) => store
                    .pin_rdp_certificate(&remote_id, &cert.fingerprint)
                    .is_ok(),
                _ => false,
            }
        })
    })
}

/// Opens the VNC session, through an SSH tunnel when a plan is given.
///
/// The saved password is tried first. If there is none, or the server rejects
/// it, the user is asked (up to [`VNC_PASSWORD_ATTEMPTS`] times) — only if the
/// server actually requires a password. A password the user chose to save is
/// written to the OS keychain after the connection succeeds. The returned guard
/// (if any) must stay alive as long as the session.
async fn connect_vnc(
    store: &Arc<VaultStore>,
    event_tx: &mpsc::UnboundedSender<BridgeEvent>,
    next_prompt_id: Arc<AtomicU64>,
    remote_id: &str,
    config: &VncConfig,
    tunnel: Option<VncTunnelPlan>,
) -> Result<(VncSession, Option<SshTransportGuard>), gema_core::GemaError> {
    use gema_core::GemaError;

    let make_prompter = |host_id: String, key_id: Option<String>| UiSshPrompter {
        store: Arc::clone(store),
        tab_id: 0,
        pane_id: 0,
        host_id: Some(host_id),
        key_id,
        event_tx: event_tx.clone(),
        next_prompt_id: Arc::clone(&next_prompt_id),
    };

    // One SSH login serves every password attempt.
    let transport = match tunnel {
        None => None,
        Some(plan) => {
            let hops: Vec<SshHopConfig> = plan
                .jumps
                .into_iter()
                .map(|hop| SshHopConfig {
                    interactive: hop.config,
                    prompter: Arc::new(make_prompter(hop.host_id, hop.key_id)),
                })
                .collect();
            let target_prompter: Arc<dyn SshPrompter> =
                Arc::new(make_prompter(plan.host_id, plan.key_id));
            Some(connect_transport(&hops, &plan.target, &target_prompter).await?)
        }
    };

    let to_save: Arc<Mutex<Option<Zeroizing<String>>>> = Arc::new(Mutex::new(None));
    let mut saved = config.password.clone();
    let mut outcome: Result<VncSession, GemaError> =
        Err(GemaError::Protocol("VNC connection failed".to_string()));

    for attempt in 0..VNC_PASSWORD_ATTEMPTS {
        let retry = attempt > 0;
        let prompter = make_prompter(remote_id.to_string(), None);
        let display_host = config.host.clone();
        let slot = Arc::clone(&to_save);
        let prompt: PasswordPrompt = Box::new(move || {
            Box::pin(async move {
                let answer = prompter
                    .ask(PromptKind::VncPassword {
                        host: display_host,
                        retry,
                    })
                    .await;
                match answer {
                    Some(PromptReply::Secret(Some(answer))) if !answer.value.is_empty() => {
                        if answer.save {
                            if let Ok(mut slot) = slot.lock() {
                                *slot = Some(answer.value.clone());
                            }
                        }
                        Some(answer.value)
                    }
                    _ => None,
                }
            })
        });
        let auth = VncAuth {
            password: saved.take(),
            prompt: Some(prompt),
        };

        let attempt_result = match &transport {
            Some(transport) => match transport.open_tcp_channel(&config.host, config.port).await {
                Ok(stream) => VncSession::connect_stream_with(stream, auth).await,
                Err(err) => Err(VncConnectError::Other(err)),
            },
            None => VncSession::connect_tcp_with(config, auth).await,
        };
        match attempt_result {
            Ok(session) => {
                outcome = Ok(session);
                break;
            }
            // Ask again, this time marking the previous answer as rejected.
            Err(VncConnectError::WrongPassword) => {
                outcome = Err(GemaError::Protocol("VNC password rejected".to_string()));
                if let Ok(mut slot) = to_save.lock() {
                    *slot = None;
                }
            }
            Err(other) => {
                outcome = Err(other.into());
                break;
            }
        }
    }

    match outcome {
        Ok(session) => {
            let password = to_save.lock().ok().and_then(|mut slot| slot.take());
            if let Some(password) = password {
                save_remote_password(store, event_tx, remote_id, password);
            }
            Ok((session, transport))
        }
        Err(err) => {
            if let Some(transport) = transport {
                let _ = transport.close().await;
            }
            Err(err)
        }
    }
}

/// Most screen updates handed to the UI in one message.
const MAX_PIXEL_BATCH: usize = 1024;
/// Pause between batches: short enough not to be felt, long enough to group
/// the tiles of one picture.
const PIXEL_BATCH_PAUSE: Duration = Duration::from_millis(5);

fn is_pixels(event: &RemoteEvent) -> bool {
    matches!(event, RemoteEvent::Frame { .. } | RemoteEvent::Copy { .. })
}

/// A live remote desktop connection, whatever its protocol.
enum RemoteSession {
    Vnc(VncSession),
    Rdp(RdpSession),
}

impl RemoteSession {
    async fn recv(&mut self) -> Option<RemoteEvent> {
        match self {
            Self::Vnc(s) => s.recv().await,
            Self::Rdp(s) => s.recv().await,
        }
    }

    fn try_recv(&mut self) -> Option<RemoteEvent> {
        match self {
            Self::Vnc(s) => s.try_recv(),
            Self::Rdp(s) => s.try_recv(),
        }
    }

    async fn send(&self, input: RemoteInput) -> Result<(), gema_core::GemaError> {
        match self {
            Self::Vnc(s) => s.send(input).await,
            Self::Rdp(s) => s.send(input).await,
        }
    }
}

/// Collects screen updates that already arrived after `first`. Every message
/// redraws the window, so one per update would make a busy desktop crawl. Also
/// returns the event that ended the batch, which must be handled after it.
fn gather_pixels(
    first: RemoteEvent,
    mut try_recv: impl FnMut() -> Option<RemoteEvent>,
) -> (Vec<RemoteEvent>, Option<RemoteEvent>) {
    let mut events = vec![first];
    while events.len() < MAX_PIXEL_BATCH {
        match try_recv() {
            Some(next) if is_pixels(&next) => events.push(next),
            next => return (events, next),
        }
    }
    (events, None)
}

/// Passes events to the UI and input to the server until either side ends.
async fn relay_remote(
    tab_id: u64,
    mut session: RemoteSession,
    guard: Option<SshTransportGuard>,
    bridge_tx: &mpsc::UnboundedSender<BridgeEvent>,
    mut input_rx: mpsc::UnboundedReceiver<RemoteInput>,
) {
    loop {
        tokio::select! {
            event = session.recv() => {
                let mut event = event.unwrap_or(RemoteEvent::Disconnected(None));
                if is_pixels(&event) {
                    let (events, other) = gather_pixels(event, || session.try_recv());
                    let _ = bridge_tx.send(BridgeEvent::RemotePixels { tab_id, events });
                    let Some(other) = other else {
                        // Let the rest of this picture gather meanwhile.
                        tokio::time::sleep(PIXEL_BATCH_PAUSE).await;
                        continue;
                    };
                    event = other;
                }
                let done = matches!(event, RemoteEvent::Disconnected(_));
                let _ = bridge_tx.send(BridgeEvent::Remote { tab_id, event });
                if done {
                    break;
                }
            },
            input = input_rx.recv() => match input {
                Some(input) => {
                    let _ = session.send(input).await;
                }
                // The tab was closed: dropping the session ends the connection.
                None => break,
            },
        }
    }
    drop(session);
    if let Some(guard) = guard {
        let _ = guard.close().await;
    }
}

/// Stores a remote desktop password the user asked to remember. Fails closed:
/// if the keychain is unavailable nothing is saved.
fn save_remote_password(
    store: &Arc<VaultStore>,
    event_tx: &mpsc::UnboundedSender<BridgeEvent>,
    remote_id: &str,
    password: Zeroizing<String>,
) {
    let Ok(Some(desktop)) = store.get_remote_desktop(remote_id) else {
        return;
    };
    let mut input = RemoteDesktopInput::keep_from(desktop);
    input.password = SecretUpdate::Set(password);
    if store.save_remote_desktop(input).is_ok() {
        let _ = event_tx.send(BridgeEvent::VaultChanged);
    } else {
        tracing::warn!("could not save the remote desktop password to the OS keychain");
    }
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
        /// Each path with whether it is a folder.
        targets: Vec<(String, bool)>,
    },
    Chmod {
        paths: Vec<String>,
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
        existing: OnExisting,
        cancel: Arc<AtomicBool>,
        policy_ctx: PathPolicyContext,
    },
    /// Copies from this server to the one behind `target`.
    CopyTo {
        transfer_id: String,
        from: String,
        to: String,
        existing: OnExisting,
        cancel: Arc<AtomicBool>,
        target: mpsc::UnboundedSender<SftpCommand>,
    },
    /// The second half of [`Self::CopyTo`], sent by the server that has the files.
    CopyFrom {
        transfer_id: String,
        source: SharedSftp,
        from: String,
        to: String,
        existing: OnExisting,
        cancel: Arc<AtomicBool>,
    },
    Close,
}

impl SftpCommand {
    /// Says what to do with existing files, if this copies any.
    pub fn answer_existing(&mut self, answer: OnExisting) {
        if let Self::Transfer { existing, .. } | Self::CopyTo { existing, .. } = self {
            *existing = answer;
        }
    }
}

/// The connection to a server, for a copy to another one.
#[derive(Clone)]
pub struct SharedSftp(Arc<SftpSession>);

impl std::fmt::Debug for SharedSftp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SharedSftp")
    }
}

/// Copies as soon as fewer than [`MAX_ACTIVE_TRANSFERS`] others are running.
fn spawn_transfer(
    job: TransferJob,
    cancel: Arc<AtomicBool>,
    slots: &Arc<Semaphore>,
    event_tx: &mpsc::UnboundedSender<BridgeEvent>,
) {
    let (slots, tx) = (Arc::clone(slots), event_tx.clone());
    tokio::spawn(async move {
        let _slot = slots.acquire_owned().await;
        let report = move |progress| {
            let _ = tx.send(BridgeEvent::SftpTransferProgress(progress));
        };
        run_transfer(job, cancel, report).await;
    });
}

/// Shell syntax dialect used when wrapping [`SessionCommand::ExecCapture`] commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExecShellKind {
    #[default]
    Posix,
    RouterOs,
    Cmd,
    PowerShell,
}

impl ExecShellKind {
    /// Shell of a local session, from the program that was started. On Windows the
    /// prompt decides first, because the user can start one shell from the other.
    pub fn for_local(program: &str, windows: bool, prompt: &str) -> Self {
        if let Some(kind) = Self::from_windows_prompt(prompt).filter(|_| windows) {
            return kind;
        }
        let name = program
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(program)
            .to_ascii_lowercase();
        match name.strip_suffix(".exe").unwrap_or(&name) {
            "cmd" => Self::Cmd,
            "powershell" | "pwsh" => Self::PowerShell,
            _ => Self::Posix,
        }
    }

    /// Recognizes the standard prompts `C:\folder>` and `PS C:\folder>`, and the
    /// `user@computer C:\folder>` of the SSH server of Windows.
    pub fn from_windows_prompt(line: &str) -> Option<Self> {
        let line = line.trim();
        let (kind, path) = match line.strip_prefix("PS ") {
            Some(path) => (Self::PowerShell, path),
            None => match line.split_once(' ') {
                Some((user, path)) if user.contains('@') => (Self::Cmd, path),
                _ => (Self::Cmd, line),
            },
        };
        let bytes = path.as_bytes();
        (bytes.first().is_some_and(u8::is_ascii_alphabetic)
            && path.get(1..3) == Some(":\\")
            && path.ends_with('>'))
        .then_some(kind)
    }

    /// `true` for shells whose console redraws the screen instead of printing lines.
    fn redraws_screen(self) -> bool {
        matches!(self, Self::Cmd | Self::PowerShell)
    }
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
    VncPassword {
        host: String,
        retry: bool,
    },
    RdpPassword {
        host: String,
        username: String,
        retry: bool,
    },
    KeyboardInteractive {
        /// Who gets the answers. The rest is written by that server.
        server: String,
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
            PromptKind::Password { .. }
            | PromptKind::Passphrase { .. }
            | PromptKind::VncPassword { .. }
            | PromptKind::RdpPassword { .. } => PromptReply::Secret(None),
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
        /// Whether trying again later may work.
        may_recover: bool,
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
    /// A file of the editor was written, or not.
    SftpFileSaved {
        side: SftpPaneSide,
        generation: u64,
        path: String,
        result: Result<(), String>,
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
    /// How far a snippet is on one of several hosts.
    SnippetHost {
        batch_id: u64,
        host_id: String,
        run: crate::snippet_batch::HostRun,
    },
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
    Remote {
        tab_id: u64,
        event: RemoteEvent,
    },
    /// Screen updates that arrived together. One message per tile would make
    /// the whole window update hundreds of times for a single picture.
    RemotePixels {
        tab_id: u64,
        events: Vec<RemoteEvent>,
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

    pub(crate) fn prompt_ids(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.next_prompt_id)
    }

    #[cfg(test)]
    pub(crate) async fn take_events(&self) -> mpsc::UnboundedReceiver<BridgeEvent> {
        self.event_rx.lock().await.take().expect("the events")
    }

    #[cfg(test)]
    pub(crate) async fn give_back_events(&self, events: mpsc::UnboundedReceiver<BridgeEvent>) {
        *self.event_rx.lock().await = Some(events);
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
                        may_recover: may_recover(&err),
                        message: err.to_string(),
                    });
                    return;
                }
            };
            run_pty_event_loop(pty, event_tx, tab_id, pane_id, "PTY", size).await;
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
                        may_recover: may_recover(&err),
                        message: err.to_string(),
                    });
                    return;
                }
            };
            run_pty_event_loop(pty, event_tx, tab_id, pane_id, "PTY", size).await;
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
                        may_recover: may_recover(&err),
                        message: err.to_string(),
                    });
                    return;
                }
            };

            let Some(mut rx) = session.take_receiver() else {
                let _ = event_tx.send(BridgeEvent::Failed {
                    tab_id,
                    pane_id,
                    may_recover: false,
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
                                                        may_recover: may_recover(&err),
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
                        may_recover: may_recover(&err),
                        message: err.to_string(),
                    });
                    return;
                }
                Err(err) => {
                    let _ = event_tx.send(BridgeEvent::Failed {
                        tab_id,
                        pane_id,
                        may_recover: false,
                        message: format!("serial open task failed: {err}"),
                    });
                    return;
                }
            };

            let Some(mut rx) = session.take_receiver() else {
                let _ = event_tx.send(BridgeEvent::Failed {
                    tab_id,
                    pane_id,
                    may_recover: false,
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
                                                        may_recover: may_recover(&err),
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
                        may_recover: may_recover(&err),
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
may_recover: false,
                        message: format!(
                            "Could not launch local mosh-client (ensure mosh is installed locally): {err}"
                        ),
                    });
                    return;
                }
            };
            run_pty_event_loop(pty, event_tx, tab_id, pane_id, "Mosh", config.term_size).await;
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
                        may_recover: may_recover(&err),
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
                                                let _ = event_tx.send(BridgeEvent::Failed { tab_id, pane_id,
                may_recover: false, message });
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
                                                    // The shell may have ended just before this key.
                                                    let end = tokio::time::timeout(Duration::from_secs(1), async {
                                                        while let Some(event) = ssh.recv_event().await {
                                                            if let SessionEvent::Exited(code) = event {
                                                                return Some(code);
                                                            }
                                                        }
                                                        None
                                                    });
                                                    if let Ok(Some(code)) = end.await {
                                                        let _ = event_tx.send(BridgeEvent::Exited { tab_id, pane_id, code });
                                                        break;
                                                    }
                                                    let _ = event_tx.send(BridgeEvent::Failed {
                                                        tab_id,
                                                        pane_id,
                                                        may_recover: may_recover(&err),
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
            let transfer_slots = Arc::new(Semaphore::new(MAX_ACTIVE_TRANSFERS));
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
                    SftpCommand::Delete { targets } => {
                        let total = targets.len();
                        let mut errors = Vec::new();
                        for (path, is_dir) in targets {
                            if let Err(err) = client.remove(&path, is_dir).await {
                                errors.push(err.to_string());
                            }
                        }
                        let done = match total {
                            1 => "Deleted".to_string(),
                            _ => format!("Deleted {total} items"),
                        };
                        let cwd = &current_cwd;
                        let result = summarize_errors(total, &errors).map_or(Ok(done), Err);
                        report_changes(&event_tx, &client, (side, generation), cwd, result).await;
                    }
                    SftpCommand::Chmod { paths, mode } => {
                        let mut errors = Vec::new();
                        for path in &paths {
                            if let Err(err) = client.chmod(path, mode).await {
                                errors.push(err.to_string());
                            }
                        }
                        let done = format!("Updated permissions to {:o}", mode & 0o7777);
                        let cwd = &current_cwd;
                        let result = summarize_errors(paths.len(), &errors).map_or(Ok(done), Err);
                        report_changes(&event_tx, &client, (side, generation), cwd, result).await;
                    }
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
                        let result = client.write_text(&path, &content).await;
                        let _ = event_tx.send(BridgeEvent::SftpFileSaved {
                            side,
                            generation,
                            path,
                            result: result.map_err(|err| err.to_string()),
                        });
                    }
                    SftpCommand::Transfer {
                        transfer_id,
                        direction,
                        local_path,
                        remote_path,
                        existing,
                        cancel,
                        policy_ctx,
                    } => {
                        let local = TransferSide::Local(local_path, policy_ctx);
                        let remote = TransferSide::Remote(remote_path, client.sftp_session());
                        let (from, to) = match direction {
                            TransferDirection::Upload => (local, remote),
                            _ => (remote, local),
                        };
                        let job = TransferJob {
                            id: transfer_id,
                            from,
                            to,
                            existing,
                        };
                        spawn_transfer(job, cancel, &transfer_slots, &event_tx);
                    }
                    SftpCommand::CopyTo {
                        transfer_id,
                        from,
                        to,
                        existing,
                        cancel,
                        target,
                    } => {
                        let handed_over = target.send(SftpCommand::CopyFrom {
                            transfer_id: transfer_id.clone(),
                            source: SharedSftp(client.sftp_session()),
                            from: from.clone(),
                            to,
                            existing,
                            cancel,
                        });
                        if handed_over.is_err() {
                            let mut progress = TransferProgress::queued(
                                transfer_id,
                                from.rsplit('/').next().unwrap_or(&from).to_string(),
                                TransferDirection::Between,
                                0,
                            );
                            progress.state = TransferState::Failed;
                            progress.error = Some("The target server is disconnected".to_string());
                            let _ = event_tx.send(BridgeEvent::SftpTransferProgress(progress));
                        }
                    }
                    SftpCommand::CopyFrom {
                        transfer_id,
                        source,
                        from,
                        to,
                        existing,
                        cancel,
                    } => {
                        let job = TransferJob {
                            id: transfer_id,
                            from: TransferSide::Remote(from, source.0),
                            to: TransferSide::Remote(to, client.sftp_session()),
                            existing,
                        };
                        spawn_transfer(job, cancel, &transfer_slots, &event_tx);
                    }
                }
            }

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

    /// Connects a VNC session for one Remote Desktop tab. Events arrive as
    /// [`BridgeEvent::Remote`]; the returned sender carries keyboard/pointer input.
    ///
    /// With a `tunnel`, VNC runs inside an SSH `direct-tcpip` channel to
    /// `config.host:config.port` as seen from the SSH host (honouring jump hosts, host-key
    /// verification and the usual auth prompts). Without one, it connects
    /// directly to `config.host`, unencrypted.
    pub fn start_vnc(
        &self,
        tab_id: u64,
        store: Arc<VaultStore>,
        remote_id: String,
        config: VncConfig,
        tunnel: Option<VncTunnelPlan>,
    ) -> mpsc::UnboundedSender<RemoteInput> {
        let (input_tx, input_rx) = mpsc::unbounded_channel::<RemoteInput>();
        let bridge_tx = self.event_tx.clone();
        let next_prompt_id = Arc::clone(&self.next_prompt_id);
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let emit = |event| {
                    let _ = bridge_tx.send(BridgeEvent::Remote { tab_id, event });
                };
                let connected = connect_vnc(
                    &store,
                    &bridge_tx,
                    next_prompt_id,
                    &remote_id,
                    &config,
                    tunnel,
                )
                .await;
                let (session, guard) = match connected {
                    Ok(pair) => pair,
                    Err(err) => {
                        emit(RemoteEvent::Disconnected(Some(err.to_string())));
                        return;
                    }
                };
                relay_remote(
                    tab_id,
                    RemoteSession::Vnc(session),
                    guard,
                    &bridge_tx,
                    input_rx,
                )
                .await;
            });
        }
        input_tx
    }

    /// Connects an RDP session for one Remote Desktop tab; events and input work
    /// like [`Self::start_vnc`].
    pub fn start_rdp(
        &self,
        tab_id: u64,
        store: Arc<VaultStore>,
        remote_id: String,
        launch: RdpLaunch,
        tunnel: Option<VncTunnelPlan>,
    ) -> mpsc::UnboundedSender<RemoteInput> {
        let (input_tx, input_rx) = mpsc::unbounded_channel::<RemoteInput>();
        let bridge_tx = self.event_tx.clone();
        let next_prompt_id = Arc::clone(&self.next_prompt_id);
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let emit = |event| {
                    let _ = bridge_tx.send(BridgeEvent::Remote { tab_id, event });
                };
                let connected = connect_rdp(
                    &store,
                    &bridge_tx,
                    next_prompt_id,
                    &remote_id,
                    &launch,
                    tunnel,
                )
                .await;
                let (session, guard) = match connected {
                    Ok(pair) => pair,
                    Err(err) => {
                        emit(RemoteEvent::Disconnected(Some(err.to_string())));
                        return;
                    }
                };
                relay_remote(
                    tab_id,
                    RemoteSession::Rdp(session),
                    guard,
                    &bridge_tx,
                    input_rx,
                )
                .await;
            });
        }
        input_tx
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
        server: &str,
        name: &str,
        instructions: &str,
        prompts: Vec<KbdPrompt>,
    ) -> BoxFuture<'_, Option<Vec<Zeroizing<String>>>> {
        let server = server.to_string();
        let name = name.to_string();
        let instructions = instructions.to_string();
        Box::pin(async move {
            match self
                .ask(PromptKind::KeyboardInteractive {
                    server,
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
pub(crate) fn build_prompters(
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
    mut size: TermSize,
) {
    let Some(mut pty_rx) = pty.take_receiver() else {
        let _ = event_tx.send(BridgeEvent::Failed {
            tab_id,
            pane_id,
            may_recover: false,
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
    // Follows the cursor for captures in shells that redraw their screen.
    let mut window = (cfg!(windows) && label == "PTY").then(|| TerminalEngine::new(size, 0));

    loop {
        tokio::select! {
                    maybe_ev = pty_rx.recv() => {
                        if let Some(SessionEvent::Output(ref bytes)) = maybe_ev {
                            if let Some(window) = window.as_mut() {
                                window.feed(bytes);
                            }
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
                                        may_recover: may_recover(&err),
        message: err.to_string(),
                                    });
                                    break;
                                }
                            }
                            Some(SessionCommand::Resize(new_size)) => {
                                size = new_size;
                                if let Some(window) = window.as_mut() {
                                    window.resize(new_size);
                                }
                                if let Some(cap) = active_capture.as_mut() {
                                    cap.resize(new_size);
                                }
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
                                        let tracker = CaptureTracker::new(nonce, timeout, cancel, reply);
                                        active_capture = Some(if shell_kind.redraws_screen() {
                                            let cursor = window.as_ref().map_or((0, 0), |window| {
                                                let cursor = window.snapshot().cursor;
                                                (cursor.row, cursor.col)
                                            });
                                            tracker.on_screen(size, cursor)
                                        } else {
                                            tracker
                                        });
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

    // Closing waits for the reader, which may be waiting for room in this channel.
    drop(pty_rx);
    let _ = tokio::task::spawn_blocking(move || pty.close()).await;
}

async fn collect_local_host_metrics() -> Result<ServerMetrics, String> {
    // The probe reads Linux files, and a shell from Git would open a console.
    if cfg!(windows) {
        return Err("Health metrics of this computer are not available on Windows".to_string());
    }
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
                may_recover: false,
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

/// Lines kept of a command in a shell that redraws its screen.
const MAX_SCREEN_LINES: usize = 500;

struct CaptureTracker {
    marker_prefix: String,
    deadline: tokio::time::Instant,
    cancel: Arc<AtomicBool>,
    buffer: String,
    screen: Option<TerminalEngine>,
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
            // The closing line is separate, because `if`, `for`, `rem` and an open quote
            // would take the rest of the first line with them. `(call )` clears the exit
            // code of an earlier command. The variable keeps programs of the current folder
            // from taking the place of system programs.
            ExecShellKind::Cmd => format!(
                "echo __GEMA_CAP_{nonce}_BEGIN__& \
                 (if not defined NoDefaultCurrentDirectoryInExePath \
                 set \"NoDefaultCurrentDirectoryInExePath=gema\")& \
                 (call ) & {}\r\
                 echo __GEMA_CAP_{nonce}_%errorlevel%__& \
                 (if \"%NoDefaultCurrentDirectoryInExePath%\"==\"gema\" \
                 set \"NoDefaultCurrentDirectoryInExePath=\")\r",
                typed_text(command)
            ),
            // A line with a syntax error does not run at all and can leave `$?` true, so
            // the first line also notes that it ran.
            ExecShellKind::PowerShell => format!(
                "'__GEMA_CAP_{nonce}_BEGIN__'; $global:GemaRan = '{nonce}'; $global:LASTEXITCODE = 0; {}\r\
                 \"__GEMA_CAP_{nonce}_$(if ($?) {{[int]($GemaRan -ne '{nonce}')}} elseif ($LASTEXITCODE) {{$LASTEXITCODE}} else {{1}})__\"\r",
                typed_text(command)
            ),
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
            screen: None,
            parsed_result: None,
            reply: Some(reply),
        }
    }

    /// Reads the output from an emulated screen of `size`, for shells that redraw it.
    /// It starts at the row and column of the real `cursor`, because these shells mix
    /// relative and absolute positions.
    fn on_screen(mut self, size: TermSize, (row, col): (usize, usize)) -> Self {
        let mut screen = TerminalEngine::new(size, MAX_SCREEN_LINES);
        screen.feed(format!("\x1b[{};{}H", row + 1, col + 1).as_bytes());
        self.screen = Some(screen);
        self
    }

    fn resize(&mut self, size: TermSize) {
        if let Some(screen) = self.screen.as_mut() {
            screen.resize(size);
        }
    }

    fn on_output_bytes(&mut self, bytes: &[u8]) -> bool {
        if let Some(screen) = self.screen.as_mut() {
            screen.feed(bytes);
            self.buffer = screen.scrollback_text(MAX_SCREEN_LINES);
            self.parsed_result = extract_screen_capture(&self.buffer, &self.marker_prefix);
            return self.parsed_result.is_some();
        }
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

/// `command` as keyboard input: Enter between lines, and no other control character,
/// because Tab completes names and Escape clears the line.
fn typed_text(command: &str) -> String {
    command
        .replace("\r\n", "\r")
        .chars()
        .filter_map(|c| match c {
            '\n' | '\r' => Some('\r'),
            '\t' => Some(' '),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect()
}

/// Finds the output between the opening and closing marker on an emulated screen.
fn extract_screen_capture(text: &str, marker_prefix: &str) -> Option<(String, i32)> {
    let rows: Vec<&str> = text.lines().collect();
    let (end, code) = rows.iter().enumerate().find_map(|(idx, row)| {
        let code = row.trim().strip_prefix(marker_prefix)?.strip_suffix("__")?;
        Some((idx, code.parse::<i32>().ok()?))
    })?;
    // The opening marker is missing when it scrolled away or the shell refused the line.
    let opening = format!("{marker_prefix}BEGIN__");
    let begin = rows[..end].iter().rposition(|row| row.trim() == opening);
    let mut output = &rows[begin.map_or(0, |idx| idx + 1)..end];
    // The echo of the closing line can be cut anywhere by the edge of the window.
    let echo = (0..output.len())
        .rev()
        .find(|&idx| output[idx..].concat().contains(marker_prefix));
    if let Some(idx) = echo {
        output = &output[..idx];
    }
    let kept: Vec<&str> = output
        .iter()
        .copied()
        .filter(|row| !row.contains(marker_prefix))
        .collect();
    Some((kept.join("\n").trim().to_string(), code))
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
    /// The reader waits for room in the channel while closing waits for the reader.
    #[tokio::test(flavor = "multi_thread")]
    async fn closing_a_local_session_during_heavy_output_does_not_hang() {
        let (program, args): (_, &[&str]) = if cfg!(windows) {
            (
                "cmd.exe",
                &["/D", "/C", "for /L %i in (1,1,900000) do @echo %i"],
            )
        } else {
            ("/bin/sh", &["-c", "seq 1 90000000"])
        };
        let pty = LocalPtySession::spawn(LocalPtyConfig {
            program: Some(program.to_string()),
            args: args.iter().map(ToString::to_string).collect(),
            channel_capacity: 1,
            ..LocalPtyConfig::default()
        })
        .expect("spawn");
        let (event_tx, mut events) = mpsc::unbounded_channel();
        let session = tokio::spawn(run_pty_event_loop(
            pty,
            event_tx,
            1,
            1,
            "PTY",
            TermSize::default(),
        ));
        let Some(BridgeEvent::Connected { cmd_tx, .. }) = events.recv().await else {
            panic!("the session should connect first");
        };
        // Wait for output, so that the program is busy.
        events.recv().await.expect("output");
        cmd_tx.send(SessionCommand::Close).expect("close");
        tokio::time::timeout(Duration::from_secs(10), session)
            .await
            .expect("closing should not hang")
            .expect("session task");
    }

    #[test]
    fn screen_updates_are_gathered_in_order_up_to_the_next_other_event() {
        let frame = |shade: u8| RemoteEvent::Frame {
            rect: gema_remote::Rect {
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            },
            rgba: vec![shade; 4],
        };
        let mut queue = vec![frame(2), frame(3), RemoteEvent::Bell, frame(4)].into_iter();
        let (events, other) = gather_pixels(frame(1), || queue.next());
        assert_eq!(events, [frame(1), frame(2), frame(3)]);
        assert_eq!(other, Some(RemoteEvent::Bell));
        assert_eq!(
            queue.next(),
            Some(frame(4)),
            "stays queued for the next batch"
        );

        // A server that never pauses cannot hold the picture back forever.
        let (events, other) = gather_pixels(frame(1), || Some(frame(2)));
        assert_eq!((events.len(), other), (MAX_PIXEL_BATCH, None));
    }

    #[test]
    fn rdp_certificate_trust_distinguishes_new_pinned_and_changed() {
        use super::{certificate_trust, CertificateTrust};
        assert_eq!(certificate_trust(Ok(None), "aa"), CertificateTrust::New);
        assert_eq!(
            certificate_trust(Ok(Some("aa".into())), "aa"),
            CertificateTrust::Pinned
        );
        assert_eq!(
            certificate_trust(Ok(Some("aa".into())), "bb"),
            CertificateTrust::Changed {
                previous: "aa".to_string()
            }
        );
        // An unreadable pin must never look like a first connection.
        assert_eq!(
            certificate_trust(Err(gema_core::GemaError::Storage("locked".into())), "aa"),
            CertificateTrust::Unknown
        );
    }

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
    fn the_local_shell_is_known_from_its_program_and_prompt() {
        use ExecShellKind::{Cmd, Posix, PowerShell};
        let kind = ExecShellKind::for_local;
        assert_eq!(kind(r"C:\Windows\System32\cmd.exe", true, ""), Cmd);
        assert_eq!(
            kind(r"C:\Program Files\PowerShell\7\pwsh.exe", true, ""),
            PowerShell
        );
        assert_eq!(kind("CMD.EXE", true, r"PS C:\Users\u>"), PowerShell);
        assert_eq!(kind("powershell.exe", true, r"C:\Users\u>"), Cmd);
        assert_eq!(kind("cmd.exe", true, "text > more"), Cmd);
        // The SSH server of Windows puts the user and the computer first.
        let prompt = ExecShellKind::from_windows_prompt;
        assert_eq!(prompt(r"corp\u@PC C:\Users\u>"), Some(Cmd));
        assert_eq!(prompt(r"u@PC C:\Program Files>"), Some(Cmd));
        assert_eq!(prompt(r"see C:\Users\u>"), None);
        assert_eq!(kind(r"C:\Program Files\Git\bin\bash.exe", true, ""), Posix);
        // Elsewhere the prompt proves nothing: any program can print it.
        assert_eq!(kind("/bin/bash", false, r"PS C:\Users\u>"), Posix);
        assert_eq!(kind("/usr/bin/pwsh", false, "PS /home/u>"), PowerShell);
    }

    /// Runs `commands` one after another in an interactive shell, as the assistant does.
    #[cfg(windows)]
    async fn capture_in(
        program: &str,
        args: &[&str],
        size: TermSize,
        kind: ExecShellKind,
        commands: &[&str],
    ) -> Vec<ExecCaptureResult> {
        let pty = LocalPtySession::spawn(LocalPtyConfig {
            program: Some(program.to_string()),
            args: args.iter().map(ToString::to_string).collect(),
            size,
            ..LocalPtyConfig::default()
        })
        .expect("spawn");
        let (event_tx, mut events) = mpsc::unbounded_channel();
        let session = tokio::spawn(run_pty_event_loop(pty, event_tx, 1, 1, "PTY", size));
        let Some(BridgeEvent::Connected { cmd_tx, .. }) = events.recv().await else {
            panic!("the session should connect first");
        };
        let mut results = Vec::new();
        for (idx, command) in commands.iter().enumerate() {
            let (reply, result) = oneshot::channel();
            cmd_tx
                .send(SessionCommand::ExecCapture {
                    command: command.to_string(),
                    nonce: format!("1_{idx}"),
                    timeout: Duration::from_secs(60),
                    cancel: Arc::new(AtomicBool::new(false)),
                    shell_kind: kind,
                    reply,
                })
                .expect("send");
            results.push(result.await.expect("capture result"));
        }
        cmd_tx.send(SessionCommand::Close).expect("close");
        session.await.expect("session task");
        results
    }

    #[cfg(windows)]
    fn done(output: &str, code: i32) -> ExecCaptureResult {
        ExecCaptureResult {
            output: output.to_string(),
            exit_code: Some(code),
            timed_out: false,
            stopped: false,
        }
    }

    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread")]
    async fn cmd_returns_output_and_exit_code() {
        let results = capture_in(
            "cmd.exe",
            &["/D"],
            TermSize::default(),
            ExecShellKind::Cmd,
            &[
                "echo hello",
                "cmd /d /c exit 3",
                // An earlier failure must not stick to a command that worked.
                "echo one & echo two",
                "gema-no-such-program",
                "rem nothing",
                "if exist gema-no-such-file echo yes",
                "echo a     b& echo.& echo c",
                "echo \"open",
                // Scrolls the first lines out of the window.
                "for /L %i in (1,1,60) do @echo line %i",
                "cd /d C:\\",
                "cd",
            ],
        )
        .await;
        assert_eq!(results[0], done("hello", 0));
        assert_eq!(results[1], done("", 3));
        assert_eq!(results[2], done("one\ntwo", 0));
        assert_eq!(results[3].exit_code, Some(9009));
        assert!(results[3].output.contains("gema-no-such-program"));
        assert_eq!(results[4], done("", 0));
        assert_eq!(results[5], done("", 0));
        assert_eq!(results[6], done("a     b\n\nc", 0));
        assert_eq!(results[7], done("\"open", 0));
        let lines: Vec<String> = (1..=60).map(|i| format!("line {i}")).collect();
        assert_eq!(results[8], done(&lines.join("\n"), 0));
        assert_eq!(results[10], done("C:\\", 0));
    }

    /// `cmd.exe` prefers programs in the current folder, which can come from anybody.
    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread")]
    async fn cmd_does_not_run_programs_of_the_current_folder() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("whoami.bat"), "@echo planted\r\n").expect("write");
        let results = capture_in(
            "cmd.exe",
            &["/D"],
            TermSize::default(),
            ExecShellKind::Cmd,
            &[
                &format!("cd /d \"{}\"", dir.path().display()),
                "whoami",
                r".\whoami",
                // Afterwards the user's own setting is back.
                "set \"NoDefaultCurrentDirectoryInExePath=mine\"",
                "ver",
                "set NoDefaultCurrentDirectoryInExePath",
            ],
        )
        .await;
        assert_eq!(
            results[5].output, "NoDefaultCurrentDirectoryInExePath=mine",
            "{results:?}"
        );
        assert_eq!(results[1].exit_code, Some(0), "{results:?}");
        assert!(!results[1].output.contains("planted"), "{results:?}");
        assert_eq!(results[2], done("planted", 0));
    }

    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread")]
    async fn cmd_works_in_a_narrow_window() {
        let results = capture_in(
            "cmd.exe",
            &["/D"],
            TermSize::new(40, 10).expect("size"),
            ExecShellKind::Cmd,
            &["echo hello", "cmd /d /c exit 5"],
        )
        .await;
        assert!(results[0].output.contains("hello"), "{results:?}");
        assert_eq!(results[0].exit_code, Some(0));
        assert_eq!(results[1].exit_code, Some(5));
    }

    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread")]
    async fn powershell_returns_output_and_exit_code() {
        for program in ["powershell.exe", "pwsh.exe"] {
            let results = capture_in(
                program,
                &["-NoLogo", "-NoProfile"],
                TermSize::default(),
                ExecShellKind::PowerShell,
                &[
                    "echo hello",
                    "cmd /d /c exit 3",
                    "Get-Item gema-no-such-file",
                    "echo again",
                    "echo )",
                ],
            )
            .await;
            assert_eq!(results[0], done("hello", 0), "{program}");
            assert_eq!(results[1], done("", 3), "{program}");
            assert_eq!(results[2].exit_code, Some(1), "{program}");
            assert!(results[2].output.contains("gema-no-such-file"));
            assert_eq!(results[3], done("again", 0), "{program}");
            assert_eq!(results[4].exit_code, Some(1), "{program}: {results:?}");
        }
    }

    #[test]
    fn windows_commands_are_typed_as_two_lines_without_control_characters() {
        let wrap = CaptureTracker::wrap_command_for_shell;
        assert_eq!(
            wrap("dir\t/b\u{1b}\r\nver", "7_1", ExecShellKind::Cmd),
            "echo __GEMA_CAP_7_1_BEGIN__& \
             (if not defined NoDefaultCurrentDirectoryInExePath \
             set \"NoDefaultCurrentDirectoryInExePath=gema\")& \
             (call ) & dir /b\rver\r\
             echo __GEMA_CAP_7_1_%errorlevel%__& \
             (if \"%NoDefaultCurrentDirectoryInExePath%\"==\"gema\" \
             set \"NoDefaultCurrentDirectoryInExePath=\")\r"
        );
        let typed = wrap("Get-Date", "7_1", ExecShellKind::PowerShell);
        assert_eq!(typed.matches('\r').count(), 2);
        assert!(typed.contains("; Get-Date\r"));
        assert!(!typed.contains('\n'));
        assert_eq!(typed.matches("$global:GemaRan = '7_1'").count(), 1);
        assert_eq!(typed.matches("$GemaRan -ne '7_1'").count(), 1);
    }

    /// Bytes as a Windows console sends them: cursor moves instead of blank lines and
    /// spaces, and an echo that wraps at the edge.
    #[test]
    fn a_redrawn_windows_screen_is_read_as_lines() {
        let (tx, rx) = oneshot::channel();
        let size = TermSize::new(40, 10).expect("size");
        let mut tracker = CaptureTracker::new(
            "7_1".to_string(),
            Duration::from_secs(10),
            Arc::new(AtomicBool::new(false)),
            tx,
        )
        .on_screen(size, (0, 0));
        assert!(!tracker.on_output_bytes(b"echo __GEMA_CAP_7_1_BEGIN__& (call ) & dir\r\n"));
        assert!(!tracker.on_output_bytes(b"__GEMA_CAP_7_1_BEGIN__\r\na\x1b[5Cb"));
        assert!(!tracker.on_output_bytes(b"\x1b[7;1Hc\r\n\r\n"));
        assert!(
            !tracker.on_output_bytes(b"C:\\some\\folder>echo __GEMA_CAP_7_1_%errorlevel%__\r\n")
        );
        assert!(tracker.on_output_bytes(b"__GEMA_CAP_7_1_-5__\r\n"));
        tracker.finish_parsed();
        let res = rx.blocking_recv().expect("capture result");
        assert_eq!(res.exit_code, Some(-5));
        let lines: Vec<&str> = res.output.lines().filter(|l| !l.is_empty()).collect();
        assert_eq!(lines, ["a     b", "c"]);
    }

    /// PowerShell 7 prints its prompt where the cursor is, and then what is typed at an
    /// absolute position.
    #[test]
    fn a_capture_starts_at_the_cursor_of_the_window() {
        let (tx, rx) = oneshot::channel();
        let mut tracker = CaptureTracker::new(
            "7_1".to_string(),
            Duration::from_secs(10),
            Arc::new(AtomicBool::new(false)),
            tx,
        )
        .on_screen(TermSize::new(40, 10).expect("size"), (4, 0));
        assert!(!tracker.on_output_bytes(b"__GEMA_CAP_7_1_BEGIN__\r\nPS C:\\> "));
        assert!(!tracker.on_output_bytes(b"\x1b[6;9H\"__GEMA_CAP_7_1_$(if\r\n"));
        assert!(tracker.on_output_bytes(b"__GEMA_CAP_7_1_3__\r\n"));
        tracker.finish_parsed();
        let res = rx.blocking_recv().expect("capture result");
        assert_eq!((res.output.as_str(), res.exit_code), ("", Some(3)));
    }

    #[test]
    fn a_capture_follows_a_resized_window() {
        let (tx, rx) = oneshot::channel();
        let mut tracker = CaptureTracker::new(
            "7_1".to_string(),
            Duration::from_secs(10),
            Arc::new(AtomicBool::new(false)),
            tx,
        )
        .on_screen(TermSize::new(40, 10).expect("size"), (0, 0));
        tracker.resize(TermSize::new(100, 10).expect("size"));
        let line = "x".repeat(90);
        let printed = format!("__GEMA_CAP_7_1_BEGIN__\r\n{line}\r\n__GEMA_CAP_7_1_0__\r\n");
        assert!(tracker.on_output_bytes(printed.as_bytes()));
        tracker.finish_parsed();
        assert_eq!(rx.blocking_recv().expect("capture result").output, line);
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
    /// RFB 3.8 server that demands VNC auth. It rejects the first connection and
    /// accepts the second (it cannot check the DES response; the verdict is fixed).
    async fn serve_auth_twice(listener: tokio::net::TcpListener) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        for accept in [false, true] {
            let (mut s, _) = listener.accept().await.expect("accept");
            s.write_all(b"RFB 003.008\n").await.unwrap();
            let mut ver = [0u8; 12];
            s.read_exact(&mut ver).await.unwrap();
            s.write_all(&[1, 2]).await.unwrap();
            assert_eq!(s.read_u8().await.unwrap(), 2);
            s.write_all(&[3u8; 16]).await.unwrap();
            let mut response = [0u8; 16];
            s.read_exact(&mut response).await.unwrap();
            if !accept {
                s.write_u32(1).await.unwrap();
                s.write_u32(3).await.unwrap();
                s.write_all(b"bad").await.unwrap();
                continue;
            }
            s.write_u32(0).await.unwrap();
            let _shared = s.read_u8().await.unwrap();
            s.write_u16(1).await.unwrap();
            s.write_u16(1).await.unwrap();
            s.write_all(&[32, 24, 0, 1]).await.unwrap();
            s.write_all(&[0, 255, 0, 255, 0, 255, 0, 8, 16, 0, 0, 0])
                .await
                .unwrap();
            s.write_u32(2).await.unwrap();
            s.write_all(b"ok").await.unwrap();
            let mut sink = [0u8; 64];
            while s.read(&mut sink).await.is_ok_and(|n| n > 0) {}
        }
    }

    fn saved_vnc(store: &VaultStore, port: u16) -> gema_core::domain::RemoteDesktop {
        store
            .save_remote_desktop(RemoteDesktopInput {
                id: None,
                label: "desk".to_string(),
                protocol: gema_core::domain::RemoteProtocol::Vnc,
                address: "127.0.0.1".to_string(),
                port: Some(port),
                username: None,
                domain: None,
                nla: true,
                via_host_id: None,
                password: SecretUpdate::Keep,
            })
            .expect("remote desktop")
    }

    #[tokio::test]
    async fn vnc_asks_again_after_wrong_password_and_saves_the_accepted_one() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(serve_auth_twice(listener));

        let store = Arc::new(
            VaultStore::open_in_memory(Arc::new(gema_storage::InMemorySecretStore::new()))
                .expect("store"),
        );
        let desktop = saved_vnc(&store, port);
        assert!(!desktop.has_password);

        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let config = VncConfig {
            host: "127.0.0.1".to_string(),
            port,
            password: None,
        };
        let task = {
            let store = Arc::clone(&store);
            let remote_id = desktop.id.clone();
            tokio::spawn(async move {
                connect_vnc(
                    &store,
                    &event_tx,
                    Arc::new(AtomicU64::new(1)),
                    &remote_id,
                    &config,
                    None,
                )
                .await
                .map(|(session, _)| session)
            })
        };

        let mut seen = Vec::new();
        for (typed, save) in [("wrong-one", true), ("right-one", true)] {
            let prompt = loop {
                match tokio::time::timeout(Duration::from_secs(5), event_rx.recv())
                    .await
                    .expect("prompt timed out")
                    .expect("bridge closed")
                {
                    BridgeEvent::Prompt(prompt) => break prompt,
                    _ => continue,
                }
            };
            let PromptKind::VncPassword { retry, .. } = prompt.kind.clone() else {
                panic!("expected a VNC password prompt, got {:?}", prompt.kind);
            };
            seen.push(retry);
            prompt.respond(PromptReply::Secret(Some(SecretPromptAnswer {
                value: Zeroizing::new(typed.to_string()),
                save,
            })));
        }
        assert_eq!(
            seen,
            vec![false, true],
            "second prompt must be marked as a retry"
        );

        let session = tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("connect timed out")
            .expect("task")
            .expect("connected");
        drop(session);

        // Only the accepted password is stored.
        let saved = store.get_remote_desktop(&desktop.id).unwrap().unwrap();
        assert!(saved.has_password);
        let password = store.get_remote_desktop_password(&desktop.id).unwrap();
        assert_eq!(password.as_ref().map(|p| p.as_str()), Some("right-one"));
    }

    #[tokio::test]
    async fn cancelling_the_vnc_prompt_fails_without_saving_anything() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(serve_auth_twice(listener));
        let store = Arc::new(
            VaultStore::open_in_memory(Arc::new(gema_storage::InMemorySecretStore::new()))
                .expect("store"),
        );
        let desktop = saved_vnc(&store, port);
        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let config = VncConfig {
            host: "127.0.0.1".to_string(),
            port,
            password: None,
        };
        let task = {
            let store = Arc::clone(&store);
            let remote_id = desktop.id.clone();
            tokio::spawn(async move {
                connect_vnc(
                    &store,
                    &event_tx,
                    Arc::new(AtomicU64::new(1)),
                    &remote_id,
                    &config,
                    None,
                )
                .await
                .map(|_| ())
            })
        };
        let BridgeEvent::Prompt(prompt) =
            tokio::time::timeout(Duration::from_secs(5), event_rx.recv())
                .await
                .expect("prompt timed out")
                .expect("bridge closed")
        else {
            panic!("expected a prompt");
        };
        prompt.cancel();
        let result = tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("timed out")
            .expect("task");
        assert!(result.is_err());
        assert!(
            !store
                .get_remote_desktop(&desktop.id)
                .unwrap()
                .unwrap()
                .has_password
        );
    }
}
