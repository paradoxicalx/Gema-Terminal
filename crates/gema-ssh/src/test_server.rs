//! In-process `russh::server` test harness for integration tests.

use std::borrow::Cow;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gema_core::{GemaError, HostKeyFingerprint, TermSize};
use russh::keys::key::safe_rng;
use russh::keys::{Algorithm, PrivateKey, PublicKey};
use russh::server::{self, Auth, ChannelOpenHandle, Msg, Server as _, Session, VerifiedPublicKey};
use russh::{Channel, ChannelId, ChannelOpenFailure, ChannelStream, Pty};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::fingerprint_from_public_key;

/// Hook invoked when an authenticated client starts the `"sftp"` subsystem.
pub type SftpSubsystemHook = Arc<dyn Fn(ChannelStream<Msg>) + Send + Sync>;

/// Hook invoked when an authenticated client runs an SSH `exec` command.
pub type ExecHook = Arc<dyn Fn(&str) -> String + Send + Sync>;

/// Hook invoked when a client requests SSH agent forwarding (`auth-agent-req@openssh.com`).
pub type AgentForwardHook = Arc<dyn Fn(russh::server::Handle) + Send + Sync>;

/// Configuration for the in-process SSH test server.
#[derive(Clone, Default)]
pub struct TestSshServerConfig {
    pub username: String,
    pub password: Option<String>,
    pub authorized_public_key: Option<PublicKey>,
    /// Accepts certificates for `username` that this authority signed.
    pub certificate_authority: Option<PublicKey>,
    pub keyboard_interactive: Option<(String, String)>,
    pub on_sftp_subsystem: Option<SftpSubsystemHook>,
    pub on_exec: Option<ExecHook>,
    /// What a command writes to its error output, and how it ends.
    pub exec_stderr: String,
    pub exec_status: u32,
    pub on_agent_forward: Option<AgentForwardHook>,
}

/// Running in-process SSH server listening on `127.0.0.1:<ephemeral_port>`.
pub struct TestSshServer {
    addr: SocketAddr,
    fingerprint: HostKeyFingerprint,
    resizes: Arc<Mutex<Vec<TermSize>>>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
}

impl TestSshServer {
    /// Starts an ephemeral in-process SSH server on localhost.
    pub async fn start(config: TestSshServerConfig) -> Result<Self, GemaError> {
        let host_key = PrivateKey::random(&mut safe_rng(), Algorithm::Ed25519)
            .map_err(|err| GemaError::Ssh(format!("failed to generate test host key: {err}")))?;
        let fingerprint = fingerprint_from_public_key(host_key.public_key());

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|err| GemaError::Ssh(format!("failed to bind test SSH listener: {err}")))?;
        let addr = listener
            .local_addr()
            .map_err(|err| GemaError::Ssh(format!("failed to read test SSH addr: {err}")))?;

        let russh_config = Arc::new(server::Config {
            auth_rejection_time: Duration::from_millis(10),
            auth_rejection_time_initial: Some(Duration::from_millis(0)),
            inactivity_timeout: Some(Duration::from_secs(60)),
            keys: vec![host_key],
            ..server::Config::default()
        });

        let resizes = Arc::new(Mutex::new(Vec::new()));
        let mut server = HarnessServer {
            config: Arc::new(config),
            resizes: Arc::clone(&resizes),
        };

        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let task = tokio::spawn(async move {
            tokio::select! {
                _ = shutdown_rx => {}
                res = server.run_on_socket(russh_config, &listener) => {
                    if let Err(err) = res {
                        tracing::debug!(error = %err, "test SSH server exited with error");
                    }
                }
            }
        });

        Ok(Self {
            addr,
            fingerprint,
            resizes,
            shutdown_tx: Some(shutdown_tx),
            task: Some(task),
        })
    }

    /// Socket address of the running test server.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// SHA-256 host-key fingerprint of the test server.
    pub fn host_key_fingerprint(&self) -> &HostKeyFingerprint {
        &self.fingerprint
    }

    /// Snapshot of all `window_change_request` events observed by the server.
    pub fn recorded_resizes(&self) -> Vec<TermSize> {
        self.resizes
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    /// Shuts down the server task.
    pub async fn shutdown(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for TestSshServer {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

#[derive(Clone)]
struct HarnessServer {
    config: Arc<TestSshServerConfig>,
    resizes: Arc<Mutex<Vec<TermSize>>>,
}

impl server::Server for HarnessServer {
    type Handler = HarnessHandler;

    fn new_client(&mut self, _peer_addr: Option<SocketAddr>) -> Self::Handler {
        HarnessHandler {
            config: Arc::clone(&self.config),
            resizes: Arc::clone(&self.resizes),
            line_buffers: HashMap::new(),
            session_channels: HashMap::new(),
            forward_tasks: HashMap::new(),
        }
    }
}

struct HarnessHandler {
    config: Arc<TestSshServerConfig>,
    resizes: Arc<Mutex<Vec<TermSize>>>,
    line_buffers: HashMap<ChannelId, Vec<u8>>,
    session_channels: HashMap<ChannelId, Channel<Msg>>,
    forward_tasks: HashMap<(String, u32), JoinHandle<()>>,
}

impl Drop for HarnessHandler {
    fn drop(&mut self) {
        for (_, task) in self.forward_tasks.drain() {
            task.abort();
        }
    }
}

impl server::Handler for HarnessHandler {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        let valid = user == self.config.username
            && self
                .config
                .password
                .as_deref()
                .is_some_and(|expected| expected == password);
        if valid {
            Ok(Auth::Accept)
        } else {
            Ok(Auth::reject())
        }
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        let valid = user == self.config.username
            && self
                .config
                .authorized_public_key
                .as_ref()
                .is_some_and(|expected| expected.key_data() == key.public_key.key_data());
        if valid {
            Ok(Auth::Accept)
        } else {
            Ok(Auth::reject())
        }
    }

    async fn auth_openssh_certificate(
        &mut self,
        user: &str,
        certificate: &russh::keys::Certificate,
    ) -> Result<Auth, Self::Error> {
        let authority = self.config.certificate_authority.as_ref();
        let trusted = authority.is_some_and(|ca| certificate.signature_key() == ca.key_data());
        let for_user = certificate.valid_principals().iter().any(|p| p == user);
        if trusted && for_user && user == self.config.username {
            Ok(Auth::Accept)
        } else {
            Ok(Auth::reject())
        }
    }

    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        user: &str,
        _submethods: &str,
        response: Option<server::Response<'a>>,
    ) -> Result<Auth, Self::Error> {
        let Some((ref prompt, ref expected)) = self.config.keyboard_interactive else {
            return Ok(Auth::reject());
        };
        if user != self.config.username {
            return Ok(Auth::reject());
        }
        match response {
            None => Ok(Auth::Partial {
                name: Cow::Borrowed("Gema Test Challenge"),
                instructions: Cow::Borrowed("Enter OTP"),
                prompts: Cow::Owned(vec![(Cow::Owned(prompt.clone()), false)]),
            }),
            Some(mut resp) => {
                if resp
                    .next()
                    .is_some_and(|bytes| bytes.as_ref() == expected.as_bytes())
                {
                    Ok(Auth::Accept)
                } else {
                    Ok(Auth::reject())
                }
            }
        }
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        let id = channel.id();
        self.line_buffers.insert(id, Vec::new());
        self.session_channels.insert(id, channel);
        reply.accept().await;
        Ok(())
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        _term: &str,
        _col_width: u32,
        _row_height: u32,
        _pix_width: u32,
        _pix_height: u32,
        _modes: &[(Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_success(channel)?;
        Ok(())
    }

    async fn window_change_request(
        &mut self,
        channel: ChannelId,
        col_width: u32,
        row_height: u32,
        _pix_width: u32,
        _pix_height: u32,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if let (Ok(cols), Ok(rows)) = (u16::try_from(col_width), u16::try_from(row_height)) {
            if let Ok(size) = TermSize::new(cols, rows) {
                if let Ok(mut guard) = self.resizes.lock() {
                    guard.push(size);
                }
            }
        }
        session.channel_success(channel)?;
        Ok(())
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.session_channels.remove(&channel);
        session.channel_success(channel)?;
        session.data(channel, "ready\r\n")?;
        Ok(())
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.session_channels.remove(&channel);
        session.channel_success(channel)?;
        let cmd = String::from_utf8_lossy(data);
        let reply = if let Some(hook) = &self.config.on_exec {
            hook(&cmd)
        } else {
            format!("exec:{cmd}\n")
        };
        session.data(channel, reply)?;
        if !self.config.exec_stderr.is_empty() {
            session.extended_data(channel, 1, self.config.exec_stderr.clone())?;
        }
        session.eof(channel)?;
        session.exit_status_request(channel, self.config.exec_status)?;
        session.close(channel)?;
        Ok(())
    }

    async fn agent_request(
        &mut self,
        _channel: ChannelId,
        session: &mut Session,
    ) -> Result<bool, Self::Error> {
        if let Some(hook) = &self.config.on_agent_forward {
            hook(session.handle());
            Ok(true)
        } else {
            Ok(false)
        }
    }

    async fn subsystem_request(
        &mut self,
        channel: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if name == "sftp" {
            if let (Some(hook), Some(ch)) = (
                self.config.on_sftp_subsystem.as_ref(),
                self.session_channels.remove(&channel),
            ) {
                self.line_buffers.remove(&channel);
                session.channel_success(channel)?;
                hook(ch.into_stream());
                return Ok(());
            }
        }
        session.channel_failure(channel)?;
        Ok(())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let Some(buf) = self.line_buffers.get_mut(&channel) else {
            return Ok(());
        };
        buf.extend_from_slice(data);

        while let Some(pos) = buf.iter().position(|b| *b == b'\n' || *b == b'\r') {
            let line_bytes: Vec<u8> = buf.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line_bytes)
                .trim_end_matches(['\r', '\n'])
                .to_string();
            if line.is_empty() {
                continue;
            }

            if line == "flood" {
                let mut chunk = String::new();
                for i in 1..=5000 {
                    chunk.push_str(&format!("flood-line-{i:04}\r\n"));
                    if i % 100 == 0 {
                        session.data(channel, std::mem::take(&mut chunk))?;
                    }
                }
                if !chunk.is_empty() {
                    session.data(channel, chunk)?;
                }
            } else if line == "exit" {
                session.exit_status_request(channel, 0)?;
                session.eof(channel)?;
                session.close(channel)?;
                break;
            } else {
                session.data(channel, format!("echo:{line}\r\n"))?;
            }
        }

        Ok(())
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host_to_connect: &str,
        port_to_connect: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        let Ok(port) = u16::try_from(port_to_connect) else {
            reply.reject(ChannelOpenFailure::ConnectFailed).await;
            return Ok(());
        };
        match TcpStream::connect((host_to_connect, port)).await {
            Ok(mut tcp) => {
                reply.accept().await;
                tokio::spawn(async move {
                    let mut stream = channel.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut stream, &mut tcp).await;
                });
            }
            Err(_) => {
                reply.reject(ChannelOpenFailure::ConnectFailed).await;
            }
        }
        Ok(())
    }

    async fn tcpip_forward(
        &mut self,
        address: &str,
        port: &mut u32,
        session: &mut Session,
    ) -> Result<bool, Self::Error> {
        let requested_port = match u16::try_from(*port) {
            Ok(p) => p,
            Err(_) => return Ok(false),
        };
        let bind_host = if address.is_empty() {
            "127.0.0.1"
        } else {
            address
        };
        let Ok(listener) = TcpListener::bind((bind_host, requested_port)).await else {
            return Ok(false);
        };
        let Ok(local_addr) = listener.local_addr() else {
            return Ok(false);
        };
        let actual_port = local_addr.port();
        *port = u32::from(actual_port);

        let key = (address.to_string(), *port);
        if let Some(prev) = self.forward_tasks.remove(&key) {
            prev.abort();
        }

        let session_handle = session.handle();
        let connected_address = address.to_string();
        let connected_port = *port;
        let task = tokio::spawn(async move {
            while let Ok((mut tcp, peer_addr)) = listener.accept().await {
                let handle = session_handle.clone();
                let addr_clone = connected_address.clone();
                tokio::spawn(async move {
                    if let Ok(channel) = handle
                        .channel_open_forwarded_tcpip(
                            addr_clone,
                            connected_port,
                            peer_addr.ip().to_string(),
                            u32::from(peer_addr.port()),
                        )
                        .await
                    {
                        let mut stream = channel.into_stream();
                        let _ = tokio::io::copy_bidirectional(&mut stream, &mut tcp).await;
                    }
                });
            }
        });

        self.forward_tasks.insert(key, task);
        Ok(true)
    }

    async fn cancel_tcpip_forward(
        &mut self,
        address: &str,
        port: u32,
        _session: &mut Session,
    ) -> Result<bool, Self::Error> {
        if let Some(task) = self.forward_tasks.remove(&(address.to_string(), port)) {
            task.abort();
            Ok(true)
        } else {
            Ok(false)
        }
    }
}
