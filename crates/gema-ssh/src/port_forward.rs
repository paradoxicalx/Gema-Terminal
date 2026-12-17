//! SSH port forwarding engine supporting Local (`-L`), Remote (`-R`), and
//! Dynamic SOCKS5 (`-D`, RFC 1928) tunnels over direct or multi-hop jump connections.

use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::Arc;

use gema_core::domain::{Id, PortForwardType};
use gema_core::GemaError;
use russh::client::Handle;
use russh::Disconnect;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::{
    connect_handle_via_jumps, disconnect_jump_handles, ClientHandler, RemoteForwardsMap,
    SshHopConfig, SshInteractiveConfig, SshPrompter,
};

/// Parameters to start an active SSH port-forwarding tunnel.
pub struct PortForwardRequest {
    pub id: Id,
    pub forward_type: PortForwardType,
    pub local_host: String,
    pub local_port: u16,
    pub remote_host: Option<String>,
    pub remote_port: Option<u16>,
    pub target: SshInteractiveConfig,
    pub target_prompter: Arc<dyn SshPrompter>,
    pub jump_chain: Vec<SshHopConfig>,
}

/// Running SSH port-forwarding handle that cleans up listeners, SSH channels,
/// and jump-host connections on [`ActivePortForward::stop`].
pub struct ActivePortForward {
    id: Id,
    forward_type: PortForwardType,
    bound_port: u16,
    remote_forwards: RemoteForwardsMap,
    remote_cancel: Option<(String, u32)>,
    handle: Option<Arc<Handle<ClientHandler>>>,
    jump_handles: Vec<Handle<ClientHandler>>,
    shutdown_tx: Option<watch::Sender<bool>>,
    task: Option<JoinHandle<()>>,
}

impl ActivePortForward {
    /// Identifier of the Vault port-forward configuration.
    pub fn id(&self) -> &Id {
        &self.id
    }

    /// Tunnel direction (`Local`, `Remote`, or `Dynamic`).
    pub fn forward_type(&self) -> PortForwardType {
        self.forward_type
    }

    /// Concrete TCP port bound by this tunnel (local port for `-L`/`-D`, remote
    /// server-allocated port for `-R`).
    pub fn bound_port(&self) -> u16 {
        self.bound_port
    }

    /// Stops forwarding, cancels any active remote `tcpip-forward` registration,
    /// aborts the accept loop, and closes the underlying SSH sessions.
    pub async fn stop(mut self) -> Result<(), GemaError> {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(true);
        }
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
        if let Some((addr, port)) = self.remote_cancel.take() {
            if let Ok(mut map) = self.remote_forwards.lock() {
                map.remove(&(addr.clone(), port));
            }
            if let Some(handle) = self.handle.as_ref() {
                let _ = handle.cancel_tcpip_forward(addr, port).await;
            }
        }
        let mut disconnect_err = None;
        if let Some(handle) = self.handle.take() {
            if let Err(err) = handle
                .disconnect(Disconnect::ByApplication, "port forward stopped", "")
                .await
            {
                disconnect_err = Some(err);
            }
        }
        disconnect_jump_handles(&mut self.jump_handles).await;
        if let Some(err) = disconnect_err {
            return Err(GemaError::Ssh(format!(
                "failed to disconnect port-forward SSH session: {err}"
            )));
        }
        Ok(())
    }
}

impl Drop for ActivePortForward {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(true);
        }
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

/// Establishes the SSH tunnel (optionally multi-hop) and starts forwarding traffic
/// according to `req.forward_type`.
pub async fn start_port_forward(req: PortForwardRequest) -> Result<ActivePortForward, GemaError> {
    let local_host = if req.local_host.trim().is_empty() {
        "127.0.0.1".to_string()
    } else {
        req.local_host.trim().to_string()
    };

    let (handle, mut jump_handles, remote_forwards) =
        connect_handle_via_jumps(&req.jump_chain, &req.target, &req.target_prompter).await?;
    let handle = Arc::new(handle);

    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    match req.forward_type {
        PortForwardType::Local => {
            let remote_host = req
                .remote_host
                .as_deref()
                .map(str::trim)
                .filter(|h| !h.is_empty())
                .ok_or_else(|| {
                    GemaError::Validation("Local port forward requires remote_host".to_string())
                })?
                .to_string();
            let remote_port = req.remote_port.filter(|&p| p > 0).ok_or_else(|| {
                GemaError::Validation("Local port forward requires remote_port > 0".to_string())
            })?;

            let listener = match TcpListener::bind((local_host.as_str(), req.local_port)).await {
                Ok(listener) => listener,
                Err(err) => {
                    cleanup_connect_handles(&handle, &mut jump_handles).await;
                    return Err(GemaError::Ssh(format!(
                        "failed to bind local forward {local_host}:{}: {err}",
                        req.local_port
                    )));
                }
            };
            let bound_port = listener
                .local_addr()
                .map_err(|err| {
                    GemaError::Ssh(format!("failed to read local forward socket addr: {err}"))
                })?
                .port();

            let ssh_handle = Arc::clone(&handle);
            let task = tokio::spawn(run_local_accept_loop(
                listener,
                ssh_handle,
                remote_host,
                remote_port,
                shutdown_rx,
            ));

            Ok(ActivePortForward {
                id: req.id,
                forward_type: PortForwardType::Local,
                bound_port,
                remote_forwards,
                remote_cancel: None,
                handle: Some(handle),
                jump_handles,
                shutdown_tx: Some(shutdown_tx),
                task: Some(task),
            })
        }
        PortForwardType::Dynamic => {
            let listener = match TcpListener::bind((local_host.as_str(), req.local_port)).await {
                Ok(listener) => listener,
                Err(err) => {
                    cleanup_connect_handles(&handle, &mut jump_handles).await;
                    return Err(GemaError::Ssh(format!(
                        "failed to bind SOCKS5 listener {local_host}:{}: {err}",
                        req.local_port
                    )));
                }
            };
            let bound_port = listener
                .local_addr()
                .map_err(|err| GemaError::Ssh(format!("failed to read SOCKS5 socket addr: {err}")))?
                .port();

            let ssh_handle = Arc::clone(&handle);
            let task = tokio::spawn(run_socks5_accept_loop(listener, ssh_handle, shutdown_rx));

            Ok(ActivePortForward {
                id: req.id,
                forward_type: PortForwardType::Dynamic,
                bound_port,
                remote_forwards,
                remote_cancel: None,
                handle: Some(handle),
                jump_handles,
                shutdown_tx: Some(shutdown_tx),
                task: Some(task),
            })
        }
        PortForwardType::Remote => {
            if req.local_port == 0 {
                cleanup_connect_handles(&handle, &mut jump_handles).await;
                return Err(GemaError::Validation(
                    "Remote port forward requires local_port > 0".to_string(),
                ));
            }
            let bind_addr = req
                .remote_host
                .as_deref()
                .map(str::trim)
                .filter(|h| !h.is_empty())
                .unwrap_or("127.0.0.1")
                .to_string();
            let requested_port = u32::from(req.remote_port.unwrap_or(0));

            if requested_port > 0 {
                if let Ok(mut map) = remote_forwards.lock() {
                    map.insert(
                        (bind_addr.clone(), requested_port),
                        (local_host.clone(), req.local_port),
                    );
                }
            }

            let returned_port = match handle
                .tcpip_forward(bind_addr.clone(), requested_port)
                .await
            {
                Ok(port) => port,
                Err(err) => {
                    if let Ok(mut map) = remote_forwards.lock() {
                        map.remove(&(bind_addr.clone(), requested_port));
                    }
                    cleanup_connect_handles(&handle, &mut jump_handles).await;
                    return Err(GemaError::Ssh(format!(
                        "remote tcpip_forward rejected: {err}"
                    )));
                }
            };

            let actual_remote_port = if returned_port == 0 {
                requested_port
            } else {
                returned_port
            };
            let bound_port = u16::try_from(actual_remote_port).map_err(|_| {
                GemaError::Ssh(format!(
                    "remote forward returned invalid port {actual_remote_port}"
                ))
            })?;

            if let Ok(mut map) = remote_forwards.lock() {
                if requested_port != actual_remote_port {
                    map.remove(&(bind_addr.clone(), requested_port));
                }
                map.insert(
                    (bind_addr.clone(), actual_remote_port),
                    (local_host, req.local_port),
                );
            }

            Ok(ActivePortForward {
                id: req.id,
                forward_type: PortForwardType::Remote,
                bound_port,
                remote_forwards,
                remote_cancel: Some((bind_addr, actual_remote_port)),
                handle: Some(handle),
                jump_handles,
                shutdown_tx: Some(shutdown_tx),
                task: None,
            })
        }
    }
}

async fn cleanup_connect_handles(
    handle: &Handle<ClientHandler>,
    jump_handles: &mut Vec<Handle<ClientHandler>>,
) {
    let _ = handle
        .disconnect(Disconnect::ByApplication, "port forward setup failed", "")
        .await;
    disconnect_jump_handles(jump_handles).await;
}

async fn run_local_accept_loop(
    listener: TcpListener,
    ssh_handle: Arc<Handle<ClientHandler>>,
    remote_host: String,
    remote_port: u16,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => break,
            accept_res = listener.accept() => {
                let Ok((mut tcp, peer_addr)) = accept_res else {
                    break;
                };
                let handle = Arc::clone(&ssh_handle);
                let host = remote_host.clone();
                tokio::spawn(async move {
                    let channel = match handle
                        .channel_open_direct_tcpip(
                            host,
                            u32::from(remote_port),
                            peer_addr.ip().to_string(),
                            u32::from(peer_addr.port()),
                        )
                        .await
                    {
                        Ok(ch) => ch,
                        Err(err) => {
                            tracing::debug!(error = %err, "local port forward direct-tcpip failed");
                            return;
                        }
                    };
                    let mut stream = channel.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut stream, &mut tcp).await;
                });
            }
        }
    }
}

async fn run_socks5_accept_loop(
    listener: TcpListener,
    ssh_handle: Arc<Handle<ClientHandler>>,
    mut shutdown_rx: watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            _ = shutdown_rx.changed() => break,
            accept_res = listener.accept() => {
                let Ok((tcp, _peer_addr)) = accept_res else {
                    break;
                };
                let handle = Arc::clone(&ssh_handle);
                tokio::spawn(async move {
                    if let Err(err) = handle_socks5_client(tcp, handle).await {
                        tracing::debug!(error = %err, "SOCKS5 tunnel connection terminated");
                    }
                });
            }
        }
    }
}

async fn handle_socks5_client(
    mut tcp: TcpStream,
    ssh_handle: Arc<Handle<ClientHandler>>,
) -> std::io::Result<()> {
    let peer_addr = tcp.peer_addr().ok();

    // RFC 1928 method negotiation: VER (0x05), NMETHODS, METHODS...
    let mut greeting = [0u8; 2];
    tcp.read_exact(&mut greeting).await?;
    if greeting[0] != 0x05 {
        return Ok(());
    }
    let mut methods = vec![0u8; usize::from(greeting[1])];
    tcp.read_exact(&mut methods).await?;

    if !methods.contains(&0x00) {
        tcp.write_all(&[0x05, 0xFF]).await?;
        let _ = tcp.flush().await;
        return Ok(());
    }
    tcp.write_all(&[0x05, 0x00]).await?;
    tcp.flush().await?;

    // RFC 1928 request: VER, CMD, RSV, ATYP
    let mut header = [0u8; 4];
    tcp.read_exact(&mut header).await?;
    if header[0] != 0x05 {
        return Ok(());
    }
    if header[1] != 0x01 {
        send_socks5_reply(&mut tcp, 0x07).await?;
        return Ok(());
    }

    let dest_host = match header[3] {
        0x01 => {
            let mut octets = [0u8; 4];
            tcp.read_exact(&mut octets).await?;
            Ipv4Addr::from(octets).to_string()
        }
        0x03 => {
            let mut len = [0u8; 1];
            tcp.read_exact(&mut len).await?;
            let mut domain = vec![0u8; usize::from(len[0])];
            tcp.read_exact(&mut domain).await?;
            match String::from_utf8(domain) {
                Ok(host) if !host.is_empty() => host,
                _ => {
                    send_socks5_reply(&mut tcp, 0x01).await?;
                    return Ok(());
                }
            }
        }
        0x04 => {
            let mut octets = [0u8; 16];
            tcp.read_exact(&mut octets).await?;
            Ipv6Addr::from(octets).to_string()
        }
        _ => {
            send_socks5_reply(&mut tcp, 0x08).await?;
            return Ok(());
        }
    };

    let mut port_bytes = [0u8; 2];
    tcp.read_exact(&mut port_bytes).await?;
    let dest_port = u16::from_be_bytes(port_bytes);
    if dest_port == 0 {
        send_socks5_reply(&mut tcp, 0x05).await?;
        return Ok(());
    }

    let orig_ip = peer_addr
        .map(|addr| addr.ip().to_string())
        .unwrap_or_else(|| "127.0.0.1".to_string());
    let orig_port = peer_addr.map(|addr| u32::from(addr.port())).unwrap_or(0);

    let channel = match ssh_handle
        .channel_open_direct_tcpip(dest_host, u32::from(dest_port), orig_ip, orig_port)
        .await
    {
        Ok(channel) => channel,
        Err(_) => {
            send_socks5_reply(&mut tcp, 0x05).await?;
            return Ok(());
        }
    };

    send_socks5_reply(&mut tcp, 0x00).await?;
    let mut stream = channel.into_stream();
    let _ = tokio::io::copy_bidirectional(&mut stream, &mut tcp).await;
    Ok(())
}

async fn send_socks5_reply(tcp: &mut TcpStream, rep: u8) -> std::io::Result<()> {
    tcp.write_all(&[0x05, rep, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
        .await?;
    tcp.flush().await
}
