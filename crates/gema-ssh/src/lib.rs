//! Async SSH client and fail-closed host-key verification powered by `russh`.

pub mod agent;
pub mod interactive;
pub mod mosh;
pub mod port_forward;
pub mod proxy;
#[cfg(any(test, feature = "test-utils"))]
pub mod test_server;

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use gema_core::domain::{KnownHost, KnownHostEntry};
use gema_core::host_key::{check_host_key, HostKeyCheck};
use gema_core::{GemaError, HostKeyDecision, HostKeyFingerprint, SessionEvent, TermSize};
use russh::client::{self, ChannelOpenHandle, Handle, Msg, Session};
use russh::keys::{
    decode_secret_key, Certificate, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey,
    PublicKeyOrCertificate,
};
use russh::{Channel, ChannelMsg, ChannelOpenFailure, ChannelStream, ChannelWriteHalf, Disconnect};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use zeroize::Zeroizing;

pub use agent::{AgentKeyEntry, GemaSshAgent, SystemAgentTarget};
use interactive::{authenticate_interactive, build_preferred_host_key_algorithms, emit_progress};
pub use interactive::{
    BoxFuture, ConnectionProgress, ConnectionStep, HostKeyPrompt, KbdPrompt, SavedSecretKind,
    SecretPromptAnswer, SshInteractiveConfig, SshPrompter,
};
pub use mosh::{bootstrap_mosh_via_jumps, parse_mosh_connect, MoshBootstrapInfo};
pub use port_forward::{start_port_forward, ActivePortForward, PortForwardRequest};
pub use proxy::{connect_proxy_stream, ProxyConfig, ProxyStream};

const DEFAULT_CHANNEL_CAPACITY: usize = 256;

/// Fail-closed host-key verification policy evaluated during the SSH handshake.
pub trait HostKeyVerifier: Send + Sync {
    fn verify(&self, host: &str, port: u16, fingerprint: &HostKeyFingerprint) -> HostKeyDecision;
}

/// Authentication credentials for an SSH connection.
///
/// Secrets are kept in [`Zeroizing`] containers and redacted from `Debug` output.
#[derive(Clone)]
pub enum SshAuth {
    Password(Zeroizing<String>),
    PrivateKey {
        pem: Zeroizing<String>,
        passphrase: Option<Zeroizing<String>>,
    },
}

impl fmt::Debug for SshAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Password(_) => f.debug_tuple("Password").field(&"[REDACTED]").finish(),
            Self::PrivateKey { passphrase, .. } => f
                .debug_struct("PrivateKey")
                .field("pem", &"[REDACTED]")
                .field("passphrase", &passphrase.as_ref().map(|_| "[REDACTED]"))
                .finish(),
        }
    }
}

/// Parameters required to establish an interactive SSH PTY session.
#[derive(Clone)]
pub struct SshConnectConfig {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth: SshAuth,
    pub term_size: TermSize,
    pub channel_capacity: usize,
}

impl SshConnectConfig {
    /// Creates a configuration with default terminal size (`80x24`) and bounded channel capacity.
    pub fn new(
        host: impl Into<String>,
        port: u16,
        username: impl Into<String>,
        auth: SshAuth,
    ) -> Self {
        Self {
            host: host.into(),
            port,
            username: username.into(),
            auth,
            term_size: TermSize::default(),
            channel_capacity: DEFAULT_CHANNEL_CAPACITY,
        }
    }
}

impl fmt::Debug for SshConnectConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SshConnectConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("auth", &self.auth)
            .field("term_size", &self.term_size)
            .field("channel_capacity", &self.channel_capacity)
            .finish()
    }
}

/// Computes an OpenSSH-compatible SHA-256 fingerprint record from a public key.
pub fn fingerprint_from_public_key(key: &PublicKey) -> HostKeyFingerprint {
    let algorithm = key.algorithm().as_str().to_string();
    let sha256 = key.fingerprint(HashAlg::Sha256).to_string();
    let key_base64 = key
        .to_openssh()
        .ok()
        .and_then(|line| line.split_whitespace().nth(1).map(str::to_owned))
        .unwrap_or_default();

    HostKeyFingerprint {
        algorithm,
        sha256,
        key_base64,
    }
}

enum VerificationMode {
    Static(Arc<dyn HostKeyVerifier>),
    Interactive {
        known_hosts: Vec<KnownHost>,
        prompter: Arc<dyn SshPrompter>,
        progress_tx: Option<mpsc::UnboundedSender<ConnectionProgress>>,
    },
}

pub(crate) type RemoteForwardsMap = Arc<Mutex<HashMap<(String, u32), (String, u16)>>>;

/// Single intermediate bastion hop used by [`SshSession::connect_interactive_via_jumps`]
/// and [`start_port_forward`].
#[derive(Clone)]
pub struct SshHopConfig {
    pub interactive: SshInteractiveConfig,
    pub prompter: Arc<dyn SshPrompter>,
}

impl fmt::Debug for SshHopConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SshHopConfig")
            .field("interactive", &self.interactive)
            .finish()
    }
}

pub(crate) struct ClientHandler {
    host: String,
    port: u16,
    mode: VerificationMode,
    rejected_fingerprint: Arc<Mutex<Option<String>>>,
    remote_forwards: RemoteForwardsMap,
    agent: Option<GemaSshAgent>,
    agent_forwarding_enabled: bool,
}

impl client::Handler for ClientHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let pub_key = server_public_key.public_key();
        let fp = fingerprint_from_public_key(&pub_key);

        let decision = match &self.mode {
            VerificationMode::Static(verifier) => verifier.verify(&self.host, self.port, &fp),
            VerificationMode::Interactive {
                known_hosts,
                prompter,
                progress_tx,
            } => {
                emit_progress(
                    progress_tx.as_ref(),
                    ConnectionStep::Handshake,
                    "Verifying host key…",
                );
                let check = check_host_key(known_hosts, &fp.algorithm, &fp.sha256);
                match check {
                    HostKeyCheck::Match => HostKeyDecision::Accept,
                    HostKeyCheck::New { .. } | HostKeyCheck::Changed { .. } => {
                        let req = HostKeyPrompt {
                            host: self.host.clone(),
                            port: self.port,
                            check,
                            fingerprint: fp.clone(),
                        };
                        let decision = prompter.verify_host_key(req).await;
                        if decision == HostKeyDecision::Accept {
                            prompter
                                .on_host_key_accepted(KnownHostEntry {
                                    host: self.host.clone(),
                                    port: self.port,
                                    key_type: fp.algorithm.clone(),
                                    fingerprint: fp.sha256.clone(),
                                    public_key: fp.key_base64.clone(),
                                })
                                .await;
                        }
                        decision
                    }
                }
            }
        };

        match decision {
            HostKeyDecision::Accept => Ok(true),
            HostKeyDecision::Reject => {
                if let Ok(mut guard) = self.rejected_fingerprint.lock() {
                    *guard = Some(fp.sha256);
                }
                Ok(false)
            }
        }
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<Msg>,
        connected_address: &str,
        connected_port: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        let target = {
            let guard = self.remote_forwards.lock().ok();
            guard.and_then(|map| {
                map.get(&(connected_address.to_string(), connected_port))
                    .cloned()
                    .or_else(|| {
                        map.iter()
                            .find(|((_, port), _)| *port == connected_port)
                            .map(|(_, local)| local.clone())
                    })
            })
        };

        let Some((local_host, local_port)) = target else {
            reply
                .reject(ChannelOpenFailure::AdministrativelyProhibited)
                .await;
            return Ok(());
        };

        match TcpStream::connect((local_host.as_str(), local_port)).await {
            Ok(mut tcp) => {
                reply.accept().await;
                tokio::spawn(async move {
                    let mut stream = channel.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut stream, &mut tcp).await;
                });
            }
            Err(err) => {
                tracing::debug!(
                    error = %err,
                    local_host = %local_host,
                    local_port,
                    "remote port forward local dial failed"
                );
                reply.reject(ChannelOpenFailure::ConnectFailed).await;
            }
        }

        Ok(())
    }

    async fn server_channel_open_agent_forward(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        if self.agent_forwarding_enabled {
            if let Some(agent) = &self.agent {
                reply.accept().await;
                agent.serve_channel(channel);
                return Ok(());
            }
        }
        reply
            .reject(ChannelOpenFailure::AdministrativelyProhibited)
            .await;
        Ok(())
    }
}

/// Active interactive SSH shell session with bounded output backpressure.
pub struct SshSession {
    handle: Handle<ClientHandler>,
    jump_handles: Vec<Handle<ClientHandler>>,
    write_half: ChannelWriteHalf<Msg>,
    events_rx: Option<mpsc::Receiver<SessionEvent>>,
    reader_task: Option<JoinHandle<()>>,
}

impl SshSession {
    /// Connects to an SSH server, verifies its host key fail-closed, authenticates,
    /// opens a PTY shell channel, and begins streaming output into a bounded channel.
    pub async fn connect(
        config: SshConnectConfig,
        verifier: Arc<dyn HostKeyVerifier>,
    ) -> Result<Self, GemaError> {
        let capacity = config.channel_capacity.max(1);
        let rejected_fingerprint = Arc::new(Mutex::new(None));

        let handler = ClientHandler {
            host: config.host.clone(),
            port: config.port,
            mode: VerificationMode::Static(verifier),
            rejected_fingerprint: Arc::clone(&rejected_fingerprint),
            remote_forwards: Arc::new(Mutex::new(HashMap::new())),
            agent: None,
            agent_forwarding_enabled: false,
        };

        let russh_config = Arc::new(client::Config::default());
        let addr = (config.host.as_str(), config.port);

        let mut handle = match client::connect(russh_config, addr, handler).await {
            Ok(handle) => handle,
            Err(err) => {
                return Err(map_connect_error(
                    &config.host,
                    config.port,
                    &rejected_fingerprint,
                    format!("SSH connection failed: {err}"),
                ));
            }
        };

        authenticate(&mut handle, &config.username, &config.auth).await?;
        open_pty_shell_session(handle, Vec::new(), config.term_size, capacity, false).await
    }

    /// Connects interactively using Vault-resolved settings, known-host trust policy,
    /// keepalive/timeouts, preferred trusted algorithms, and user prompts.
    pub async fn connect_interactive(
        config: SshInteractiveConfig,
        prompter: Arc<dyn SshPrompter>,
    ) -> Result<Self, GemaError> {
        Self::connect_interactive_via_jumps(Vec::new(), config, prompter).await
    }

    /// Connects interactively through an ordered chain of intermediate jump hosts
    /// (outermost hop first) before opening the PTY shell on `target`.
    pub async fn connect_interactive_via_jumps(
        jumps: Vec<SshHopConfig>,
        target: SshInteractiveConfig,
        prompter: Arc<dyn SshPrompter>,
    ) -> Result<Self, GemaError> {
        let progress_tx = target.progress_tx.clone();
        let (handle, jump_handles, _remote_forwards) =
            connect_handle_via_jumps(&jumps, &target, &prompter).await?;

        emit_progress(
            progress_tx.as_ref(),
            ConnectionStep::OpeningShell,
            "Authentication successful. Opening shell…",
        );
        let session = open_pty_shell_session(
            handle,
            jump_handles,
            target.term_size,
            target.channel_capacity.max(1),
            target.connection.agent_forwarding,
        )
        .await?;
        emit_progress(progress_tx.as_ref(), ConnectionStep::Ready, "Ready");
        Ok(session)
    }

    /// Sends raw terminal input bytes to the remote SSH shell.
    pub async fn write(&self, data: &[u8]) -> Result<(), GemaError> {
        self.write_half
            .data_bytes(Bytes::copy_from_slice(data))
            .await
            .map_err(|err| GemaError::Ssh(format!("failed to write SSH data: {err}")))
    }

    /// Notifies the remote SSH PTY of updated terminal dimensions.
    pub async fn resize(&self, size: TermSize) -> Result<(), GemaError> {
        self.write_half
            .window_change(u32::from(size.cols), u32::from(size.rows), 0, 0)
            .await
            .map_err(|err| GemaError::Ssh(format!("failed to resize SSH PTY: {err}")))
    }

    /// Executes a non-interactive command on an auxiliary SSH session channel without disrupting
    /// the active interactive PTY stream, capping captured output at 256 KiB.
    pub async fn exec_command(
        &self,
        command: &str,
        exec_timeout: Duration,
    ) -> Result<String, GemaError> {
        const MAX_EXEC_OUTPUT_BYTES: usize = 256 * 1024;
        let cmd = command.to_string();

        tokio::time::timeout(exec_timeout, async move {
            let mut channel = self
                .handle
                .channel_open_session()
                .await
                .map_err(|err| GemaError::Ssh(format!("failed to open exec channel: {err}")))?;
            channel.exec(true, cmd).await.map_err(|err| {
                GemaError::Ssh(format!("failed to execute remote command: {err}"))
            })?;

            let mut out = Vec::new();
            while let Some(msg) = channel.wait().await {
                match msg {
                    ChannelMsg::Data { data } => {
                        let remaining = MAX_EXEC_OUTPUT_BYTES.saturating_sub(out.len());
                        if remaining > 0 {
                            let take = remaining.min(data.len());
                            out.extend_from_slice(&data[..take]);
                        }
                    }
                    ChannelMsg::Close | ChannelMsg::Eof => break,
                    _ => {}
                }
            }
            let _ = channel.close().await;
            Ok(String::from_utf8_lossy(&out).into_owned())
        })
        .await
        .map_err(|_| GemaError::Ssh("SSH exec command timed out".to_string()))?
    }

    /// Receives the next session event asynchronously.
    pub async fn recv_event(&mut self) -> Option<SessionEvent> {
        match self.events_rx.as_mut() {
            Some(rx) => rx.recv().await,
            None => None,
        }
    }

    /// Takes ownership of the bounded event receiver.
    pub fn take_receiver(&mut self) -> Option<mpsc::Receiver<SessionEvent>> {
        self.events_rx.take()
    }

    /// Gracefully closes the SSH channel and disconnects the transport session
    /// as well as any underlying jump-host sessions in reverse hop order.
    pub async fn close(&mut self) -> Result<(), GemaError> {
        let _ = self.write_half.eof().await;
        let _ = self.write_half.close().await;
        let disconnect_res = self
            .handle
            .disconnect(Disconnect::ByApplication, "closed by user", "")
            .await;
        if let Some(task) = self.reader_task.take() {
            let _ = task.await;
        }
        disconnect_jump_handles(&mut self.jump_handles).await;
        disconnect_res
            .map_err(|err| GemaError::Ssh(format!("failed to disconnect SSH session: {err}")))
    }
}

pub struct SshTransportGuard {
    handle: Handle<ClientHandler>,
    jump_handles: Vec<Handle<ClientHandler>>,
}

/// What a command of [`SshTransportGuard::run_command`] left behind.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommandOutcome {
    pub output: String,
    /// Missing when a signal ended the command or the connection was lost.
    pub exit_status: Option<u32>,
    pub truncated: bool,
}

impl SshTransportGuard {
    /// Opens a `direct-tcpip` channel to `remote_host:remote_port` over this transport.
    pub async fn open_tcp_channel(
        &self,
        remote_host: &str,
        remote_port: u16,
    ) -> Result<ChannelStream<Msg>, GemaError> {
        self.handle
            .channel_open_direct_tcpip(
                remote_host.to_string(),
                u32::from(remote_port),
                "127.0.0.1".to_string(),
                0,
            )
            .await
            .map(|channel| channel.into_stream())
            .map_err(|err| {
                GemaError::Ssh(format!(
                    "failed to open SSH tunnel to {remote_host}:{remote_port}: {err}"
                ))
            })
    }

    /// Runs one command without a terminal and waits until it ends.
    ///
    /// The output is what the command wrote to both of its outputs, in the order in which
    /// it arrived, up to `max_output` bytes. The rest is read and dropped.
    pub async fn run_command(
        &self,
        command: &str,
        time_limit: Duration,
        max_output: usize,
    ) -> Result<CommandOutcome, GemaError> {
        let run = async {
            let mut channel = self
                .handle
                .channel_open_session()
                .await
                .map_err(|err| GemaError::Ssh(format!("failed to open a channel: {err}")))?;
            channel
                .exec(true, command)
                .await
                .map_err(|err| GemaError::Ssh(format!("failed to start the command: {err}")))?;

            let mut output = Vec::new();
            let mut outcome = CommandOutcome::default();
            // The exit status may come after the end of the output.
            while let Some(message) = channel.wait().await {
                match message {
                    ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. } => {
                        let take = data.len().min(max_output - output.len());
                        output.extend_from_slice(&data[..take]);
                        outcome.truncated |= take < data.len();
                    }
                    ChannelMsg::ExitStatus { exit_status } => {
                        outcome.exit_status = Some(exit_status);
                    }
                    ChannelMsg::Failure => {
                        return Err(GemaError::Ssh(
                            "The server refused to run the command".to_string(),
                        ));
                    }
                    ChannelMsg::Close => break,
                    _ => {}
                }
            }
            outcome.output = String::from_utf8_lossy(&output).into_owned();
            Ok(outcome)
        };
        tokio::time::timeout(time_limit, run).await.map_err(|_| {
            GemaError::Ssh(format!(
                "The command did not end within {} minutes",
                time_limit.as_secs().div_ceil(60)
            ))
        })?
    }

    /// Closes the SSH transport session and any intermediate jump-host connections.
    pub async fn close(mut self) -> Result<(), GemaError> {
        let res = self
            .handle
            .disconnect(Disconnect::ByApplication, "SFTP closed", "")
            .await;
        disconnect_jump_handles(&mut self.jump_handles).await;
        res.map_err(|err| GemaError::Ssh(format!("failed to disconnect SFTP SSH session: {err}")))
    }
}

/// Opens a dedicated SSH connection (optionally via multi-hop jump hosts)
/// and starts the `"sftp"` subsystem, returning its stream and transport guard.
pub async fn open_sftp_stream(
    jumps: &[SshHopConfig],
    target: &SshInteractiveConfig,
    target_prompter: &Arc<dyn SshPrompter>,
) -> Result<(ChannelStream<Msg>, SshTransportGuard), GemaError> {
    let (handle, mut jump_handles, _remote_forwards) =
        connect_handle_via_jumps(jumps, target, target_prompter).await?;

    let channel = match handle.channel_open_session().await {
        Ok(channel) => channel,
        Err(err) => {
            let _ = handle
                .disconnect(Disconnect::ByApplication, "SFTP open channel failed", "")
                .await;
            disconnect_jump_handles(&mut jump_handles).await;
            return Err(GemaError::Ssh(format!(
                "failed to open SSH channel for SFTP: {err}"
            )));
        }
    };

    if let Err(err) = channel.request_subsystem(true, "sftp").await {
        let _ = channel.close().await;
        let _ = handle
            .disconnect(Disconnect::ByApplication, "SFTP subsystem failed", "")
            .await;
        disconnect_jump_handles(&mut jump_handles).await;
        return Err(GemaError::Ssh(format!(
            "failed to start SFTP subsystem: {err}"
        )));
    }

    Ok((
        channel.into_stream(),
        SshTransportGuard {
            handle,
            jump_handles,
        },
    ))
}

/// Opens a dedicated SSH connection (optionally via multi-hop jump hosts) that
/// can carry any number of `direct-tcpip` channels (see
/// [`SshTransportGuard::open_tcp_channel`]). Host keys and authentication follow
/// the same fail-closed path as interactive sessions.
pub async fn connect_transport(
    jumps: &[SshHopConfig],
    target: &SshInteractiveConfig,
    target_prompter: &Arc<dyn SshPrompter>,
) -> Result<SshTransportGuard, GemaError> {
    let (handle, jump_handles, _remote_forwards) =
        connect_handle_via_jumps(jumps, target, target_prompter).await?;
    Ok(SshTransportGuard {
        handle,
        jump_handles,
    })
}

/// Opens a transport (see [`connect_transport`]) plus one `direct-tcpip` channel to
/// `remote_host:remote_port`, as seen from the SSH server. Keep the returned
/// guard alive for the stream's lifetime.
pub async fn open_tcp_stream(
    jumps: &[SshHopConfig],
    target: &SshInteractiveConfig,
    target_prompter: &Arc<dyn SshPrompter>,
    remote_host: &str,
    remote_port: u16,
) -> Result<(ChannelStream<Msg>, SshTransportGuard), GemaError> {
    let guard = connect_transport(jumps, target, target_prompter).await?;
    match guard.open_tcp_channel(remote_host, remote_port).await {
        Ok(stream) => Ok((stream, guard)),
        Err(err) => {
            let _ = guard.close().await;
            Err(err)
        }
    }
}

pub(crate) async fn disconnect_jump_handles(jump_handles: &mut Vec<Handle<ClientHandler>>) {
    for jump in jump_handles.drain(..).rev() {
        let _ = jump
            .disconnect(Disconnect::ByApplication, "closed by user", "")
            .await;
    }
}

pub(crate) async fn connect_handle_via_jumps(
    jumps: &[SshHopConfig],
    target: &SshInteractiveConfig,
    target_prompter: &Arc<dyn SshPrompter>,
) -> Result<
    (
        Handle<ClientHandler>,
        Vec<Handle<ClientHandler>>,
        RemoteForwardsMap,
    ),
    GemaError,
> {
    let mut jump_handles: Vec<Handle<ClientHandler>> = Vec::with_capacity(jumps.len());

    for (idx, hop) in jumps.iter().enumerate() {
        emit_progress(
            target.progress_tx.as_ref(),
            ConnectionStep::Connecting,
            format!(
                "Connecting via jump host {}/{} ({}:{})…",
                idx + 1,
                jumps.len(),
                hop.interactive.connection.host,
                hop.interactive.connection.port
            ),
        );

        let res =
            connect_interactive_handle(&hop.interactive, &hop.prompter, jump_handles.last()).await;
        match res {
            Ok((hop_handle, _)) => jump_handles.push(hop_handle),
            Err(err) => {
                disconnect_jump_handles(&mut jump_handles).await;
                return Err(err);
            }
        }
    }

    if let Some(last_hop) = jumps.last() {
        emit_progress(
            target.progress_tx.as_ref(),
            ConnectionStep::Connecting,
            format!(
                "Tunneling through {} to {}:{}…",
                last_hop.interactive.connection.host,
                target.connection.host,
                target.connection.port
            ),
        );
    }

    match connect_interactive_handle(target, target_prompter, jump_handles.last()).await {
        Ok((target_handle, remote_forwards)) => Ok((target_handle, jump_handles, remote_forwards)),
        Err(err) => {
            disconnect_jump_handles(&mut jump_handles).await;
            Err(err)
        }
    }
}

async fn connect_interactive_handle(
    config: &SshInteractiveConfig,
    prompter: &Arc<dyn SshPrompter>,
    via: Option<&Handle<ClientHandler>>,
) -> Result<(Handle<ClientHandler>, RemoteForwardsMap), GemaError> {
    let username = match config
        .connection
        .username
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
    {
        Some(existing) => existing.to_string(),
        None => prompter
            .prompt_username(&config.connection.host)
            .await
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty())
            .ok_or_else(|| GemaError::AuthFailed("A username is required".to_string()))?,
    };

    let progress_tx = config.progress_tx.clone();
    emit_progress(
        progress_tx.as_ref(),
        ConnectionStep::Connecting,
        format!(
            "Connecting to {}:{}",
            config.connection.host, config.connection.port
        ),
    );

    let mut russh_config = client::Config {
        keepalive_interval: if config.keepalive_seconds > 0 {
            Some(Duration::from_secs(u64::from(config.keepalive_seconds)))
        } else {
            None
        },
        ..client::Config::default()
    };
    russh_config.preferred.key = build_preferred_host_key_algorithms(&config.known_hosts);
    let russh_config = Arc::new(russh_config);

    let rejected_fingerprint = Arc::new(Mutex::new(None));
    let remote_forwards = Arc::new(Mutex::new(HashMap::new()));
    let handler = ClientHandler {
        host: config.connection.host.clone(),
        port: config.connection.port,
        mode: VerificationMode::Interactive {
            known_hosts: config.known_hosts.clone(),
            prompter: Arc::clone(prompter),
            progress_tx: progress_tx.clone(),
        },
        rejected_fingerprint: Arc::clone(&rejected_fingerprint),
        remote_forwards: Arc::clone(&remote_forwards),
        agent: config.agent.clone(),
        agent_forwarding_enabled: config.connection.agent_forwarding,
    };

    let timeout_dur = Duration::from_secs(u64::from(config.timeout_seconds.max(1)));
    let connect_res = match via {
        None => {
            if let Some(proxy) = ProxyConfig::from_resolved(
                &config.connection,
                &config.secrets,
                config.timeout_seconds,
            ) {
                emit_progress(
                    progress_tx.as_ref(),
                    ConnectionStep::Connecting,
                    format!(
                        "Connecting via {} proxy {}:{}…",
                        proxy.proxy_type.as_str(),
                        proxy.host,
                        proxy.port
                    ),
                );
                let proxy_stream =
                    connect_proxy_stream(&proxy, &config.connection.host, config.connection.port)
                        .await?;
                tokio::time::timeout(
                    timeout_dur,
                    client::connect_stream(russh_config, proxy_stream, handler),
                )
                .await
                .map_err(|_| GemaError::Ssh("SSH proxy connection timed out".to_string()))?
            } else {
                let addr = (config.connection.host.as_str(), config.connection.port);
                tokio::time::timeout(timeout_dur, client::connect(russh_config, addr, handler))
                    .await
                    .map_err(|_| GemaError::Ssh("SSH connection timed out".to_string()))?
            }
        }
        Some(jump_handle) => {
            let host = config.connection.host.as_str();
            let port = u32::from(config.connection.port);
            tokio::time::timeout(timeout_dur, async {
                let channel = jump_handle
                    .channel_open_direct_tcpip(host, port, "127.0.0.1", 0)
                    .await?;
                client::connect_stream(russh_config, channel.into_stream(), handler).await
            })
            .await
            .map_err(|_| GemaError::Ssh("SSH jump-host tunnel timed out".to_string()))?
        }
    };

    let mut handle = match connect_res {
        Ok(handle) => handle,
        Err(err) => {
            return Err(map_connect_error(
                &config.connection.host,
                config.connection.port,
                &rejected_fingerprint,
                format!("SSH connection failed: {err}"),
            ));
        }
    };

    emit_progress(
        progress_tx.as_ref(),
        ConnectionStep::Authenticating,
        format!("Authenticating as '{username}'…"),
    );
    if let Err(err) = authenticate_interactive(&mut handle, config, &username, prompter).await {
        let _ = handle
            .disconnect(Disconnect::ByApplication, "authentication failed", "")
            .await;
        return Err(err);
    }

    Ok((handle, remote_forwards))
}

fn map_connect_error(
    host: &str,
    port: u16,
    rejected_fingerprint: &Arc<Mutex<Option<String>>>,
    fallback_msg: String,
) -> GemaError {
    if let Ok(guard) = rejected_fingerprint.lock() {
        if let Some(fingerprint) = guard.as_ref() {
            return GemaError::HostKeyRejected {
                host: host.to_string(),
                port,
                fingerprint: fingerprint.clone(),
            };
        }
    }
    GemaError::Ssh(fallback_msg)
}

async fn open_pty_shell_session(
    handle: Handle<ClientHandler>,
    jump_handles: Vec<Handle<ClientHandler>>,
    term_size: TermSize,
    capacity: usize,
    agent_forwarding: bool,
) -> Result<SshSession, GemaError> {
    let channel = handle
        .channel_open_session()
        .await
        .map_err(|err| GemaError::Ssh(format!("failed to open SSH session channel: {err}")))?;

    channel
        .request_pty(
            true,
            "xterm-256color",
            u32::from(term_size.cols),
            u32::from(term_size.rows),
            0,
            0,
            &[],
        )
        .await
        .map_err(|err| GemaError::Ssh(format!("PTY request failed: {err}")))?;

    agent::request_agent_forwarding_if_enabled(&channel, agent_forwarding).await;

    channel
        .request_shell(true)
        .await
        .map_err(|err| GemaError::Ssh(format!("shell request failed: {err}")))?;

    let (mut read_half, write_half) = channel.split();
    let (tx, rx) = mpsc::channel(capacity);

    let reader_task = tokio::spawn(async move {
        let mut exit_code: Option<i32> = None;
        let mut closed = false;
        while let Some(msg) = read_half.wait().await {
            match msg {
                ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. } => {
                    if tx.send(SessionEvent::Output(data.to_vec())).await.is_err() {
                        break;
                    }
                }
                ChannelMsg::ExitStatus { exit_status } => {
                    exit_code = i32::try_from(exit_status).ok();
                }
                ChannelMsg::Close => {
                    closed = true;
                    break;
                }
                ChannelMsg::Eof => {}
                _ => {}
            }
        }
        // A server closes the channel when the shell ends. Without that, the network or
        // the server is gone.
        let end = if closed || exit_code.is_some() {
            SessionEvent::Exited(exit_code)
        } else {
            SessionEvent::Error("The connection was lost".to_string())
        };
        let _ = tx.send(end).await;
    });

    Ok(SshSession {
        handle,
        jump_handles,
        write_half,
        events_rx: Some(rx),
        reader_task: Some(reader_task),
    })
}

async fn with_best_hash(
    handle: &mut Handle<ClientHandler>,
    key: PrivateKey,
) -> PrivateKeyWithHashAlg {
    let hash_alg = if key.algorithm().is_rsa() {
        handle
            .best_supported_rsa_hash()
            .await
            .ok()
            .flatten()
            .flatten()
    } else {
        None
    };
    PrivateKeyWithHashAlg::new(Arc::new(key), hash_alg)
}

pub(crate) async fn authenticate_certificate(
    handle: &mut Handle<ClientHandler>,
    username: &str,
    key: &PrivateKey,
    certificate: &str,
) -> Result<bool, GemaError> {
    let failed = |err: String| GemaError::AuthFailed(format!("certificate: {err}"));
    let certificate =
        Certificate::from_openssh(certificate).map_err(|err| failed(err.to_string()))?;
    let key = with_best_hash(handle, key.clone()).await;
    let result = handle
        .authenticate_openssh_cert(username, key, certificate)
        .await
        .map_err(|err| failed(err.to_string()))?;
    Ok(result.success())
}

pub(crate) async fn authenticate_decoded_key(
    handle: &mut Handle<ClientHandler>,
    username: &str,
    key: PrivateKey,
) -> Result<bool, GemaError> {
    let key_with_hash = with_best_hash(handle, key).await;
    let res = handle
        .authenticate_publickey(username, key_with_hash)
        .await
        .map_err(|err| GemaError::AuthFailed(format!("public key authentication error: {err}")))?;
    Ok(res.success())
}

async fn authenticate(
    handle: &mut Handle<ClientHandler>,
    username: &str,
    auth: &SshAuth,
) -> Result<(), GemaError> {
    let success = match auth {
        SshAuth::Password(password) => handle
            .authenticate_password(username, password.as_str())
            .await
            .map_err(|err| GemaError::AuthFailed(format!("password authentication error: {err}")))?
            .success(),
        SshAuth::PrivateKey { pem, passphrase } => {
            let key = decode_secret_key(pem.as_str(), passphrase.as_deref().map(String::as_str))
                .map_err(|err| {
                    GemaError::AuthFailed(format!("failed to decode private key: {err}"))
                })?;
            authenticate_decoded_key(handle, username, key).await?
        }
    };

    if success {
        Ok(())
    } else {
        Err(GemaError::AuthFailed(format!(
            "credentials rejected for user '{username}'"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_auth_debug_redacts_secrets() {
        let pw = SshAuth::Password(Zeroizing::new("super-secret-password".to_string()));
        let pw_debug = format!("{pw:?}");
        assert!(!pw_debug.contains("super-secret-password"));
        assert!(pw_debug.contains("REDACTED"));

        let key = SshAuth::PrivateKey {
            pem: Zeroizing::new("-----BEGIN OPENSSH PRIVATE KEY-----SECRET".to_string()),
            passphrase: Some(Zeroizing::new("key-passphrase".to_string())),
        };
        let key_debug = format!("{key:?}");
        assert!(!key_debug.contains("BEGIN OPENSSH PRIVATE KEY"));
        assert!(!key_debug.contains("key-passphrase"));
        assert!(key_debug.contains("REDACTED"));
    }
}
