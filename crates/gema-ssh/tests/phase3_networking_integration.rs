//! Phase 3 integration tests: HTTP CONNECT proxy, SOCKS5 proxy, SSH Agent
//! forwarding + UDS agent auth, and Mosh SSH `exec` bootstrap.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use gema_core::credentials::{ResolvedConnection, ResolvedSecrets};
use gema_core::domain::{BackspaceMode, KnownHostEntry, ProxyType};
use gema_core::{HostKeyDecision, SessionEvent, TermSize};
use gema_ssh::test_server::{TestSshServer, TestSshServerConfig};
use gema_ssh::{
    bootstrap_mosh_via_jumps, AgentKeyEntry, BoxFuture, GemaSshAgent, HostKeyPrompt, KbdPrompt,
    SecretPromptAnswer, SshInteractiveConfig, SshPrompter, SshSession,
};
use russh::keys::agent::client::AgentClient;
use russh::keys::agent::AgentIdentity;
use russh::keys::key::safe_rng;
use russh::keys::{Algorithm, PrivateKey};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use zeroize::Zeroizing;

struct AutoAcceptPrompter;

impl SshPrompter for AutoAcceptPrompter {
    fn verify_host_key(&self, _req: HostKeyPrompt) -> BoxFuture<'_, HostKeyDecision> {
        Box::pin(async { HostKeyDecision::Accept })
    }

    fn prompt_username(&self, _host: &str) -> BoxFuture<'_, Option<String>> {
        Box::pin(async { None })
    }

    fn prompt_password(
        &self,
        _host: &str,
        _username: &str,
        _retry: bool,
    ) -> BoxFuture<'_, Option<SecretPromptAnswer>> {
        Box::pin(async { None })
    }

    fn prompt_passphrase(
        &self,
        _key_label: &str,
        _retry: bool,
    ) -> BoxFuture<'_, Option<SecretPromptAnswer>> {
        Box::pin(async { None })
    }

    fn prompt_keyboard_interactive(
        &self,
        _server: &str,
        _name: &str,
        _instructions: &str,
        _prompts: Vec<KbdPrompt>,
    ) -> BoxFuture<'_, Option<Vec<Zeroizing<String>>>> {
        Box::pin(async { None })
    }

    fn on_host_key_accepted(&self, _entry: KnownHostEntry) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
}

fn base_conn(host: &str, port: u16, username: &str) -> ResolvedConnection {
    ResolvedConnection {
        host: host.to_string(),
        port,
        username: Some(username.to_string()),
        identity_id: None,
        key_id: None,
        theme: None,
        host_id: "h-test".to_string(),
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
    }
}

async fn spawn_http_connect_proxy(
    expected_user: &str,
    expected_pass: &str,
    target: SocketAddr,
) -> (u16, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let expected_header = format!(
        "Proxy-Authorization: Basic {}",
        BASE64_STANDARD.encode(format!("{expected_user}:{expected_pass}"))
    );

    let task = tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            let expected_header = expected_header.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 512];
                loop {
                    let Ok(n) = client.read(&mut tmp).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let req = String::from_utf8_lossy(&buf[..pos]);
                        if !req.contains(&expected_header) {
                            let _ = client
                                .write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\n\r\n")
                                .await;
                            return;
                        }
                        let Ok(mut upstream) = TcpStream::connect(target).await else {
                            let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n").await;
                            return;
                        };
                        let _ = client
                            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                            .await;
                        let trailing = &buf[pos + 4..];
                        if !trailing.is_empty() && upstream.write_all(trailing).await.is_err() {
                            return;
                        }
                        let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
                        return;
                    }
                }
            });
        }
    });

    (port, task)
}

async fn spawn_socks5_proxy(
    expected_user: &str,
    expected_pass: &str,
    target: SocketAddr,
) -> (u16, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let u_exp = expected_user.to_string();
    let p_exp = expected_pass.to_string();

    let task = tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            let u_exp = u_exp.clone();
            let p_exp = p_exp.clone();
            tokio::spawn(async move {
                let mut head = [0u8; 2];
                if client.read_exact(&mut head).await.is_err() || head[0] != 0x05 {
                    return;
                }
                let mut methods = vec![0u8; usize::from(head[1])];
                if client.read_exact(&mut methods).await.is_err() {
                    return;
                }
                if !methods.contains(&0x02) {
                    let _ = client.write_all(&[0x05, 0xff]).await;
                    return;
                }
                if client.write_all(&[0x05, 0x02]).await.is_err() {
                    return;
                }

                // RFC 1929 auth subnegotiation
                let mut auth_ver = [0u8; 2];
                if client.read_exact(&mut auth_ver).await.is_err() {
                    return;
                }
                let mut user = vec![0u8; usize::from(auth_ver[1])];
                if client.read_exact(&mut user).await.is_err() {
                    return;
                }
                let mut plen = [0u8; 1];
                if client.read_exact(&mut plen).await.is_err() {
                    return;
                }
                let mut pass = vec![0u8; usize::from(plen[0])];
                if client.read_exact(&mut pass).await.is_err() {
                    return;
                }
                if user != u_exp.as_bytes() || pass != p_exp.as_bytes() {
                    let _ = client.write_all(&[0x01, 0x01]).await;
                    return;
                }
                if client.write_all(&[0x01, 0x00]).await.is_err() {
                    return;
                }

                // CONNECT request
                let mut req_head = [0u8; 4];
                if client.read_exact(&mut req_head).await.is_err() || req_head[1] != 0x01 {
                    return;
                }
                match req_head[3] {
                    0x01 => {
                        let mut skip = [0u8; 6];
                        let _ = client.read_exact(&mut skip).await;
                    }
                    0x03 => {
                        let mut dlen = [0u8; 1];
                        if client.read_exact(&mut dlen).await.is_err() {
                            return;
                        }
                        let mut skip = vec![0u8; usize::from(dlen[0]) + 2];
                        let _ = client.read_exact(&mut skip).await;
                    }
                    0x04 => {
                        let mut skip = [0u8; 18];
                        let _ = client.read_exact(&mut skip).await;
                    }
                    _ => return,
                }

                let Ok(mut upstream) = TcpStream::connect(target).await else {
                    let _ = client
                        .write_all(&[0x05, 0x05, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
                        .await;
                    return;
                };
                if client
                    .write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
                    .await
                    .is_err()
                {
                    return;
                }
                let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
            });
        }
    });

    (port, task)
}

#[tokio::test]
async fn http_connect_proxy_tunnels_ssh_with_basic_auth_and_rejects_bad_auth() {
    let server = TestSshServer::start(TestSshServerConfig {
        username: "alice".to_string(),
        password: Some("pw".to_string()),
        ..Default::default()
    })
    .await
    .unwrap();
    let (proxy_port, proxy_task) = spawn_http_connect_proxy("puser", "ppass", server.addr()).await;

    let mut conn = base_conn("target.internal", server.addr().port(), "alice");
    conn.proxy_type = Some(ProxyType::Http);
    conn.proxy_host = Some("127.0.0.1".to_string());
    conn.proxy_port = Some(proxy_port);
    conn.proxy_username = Some("puser".to_string());

    let cfg = SshInteractiveConfig {
        connection: conn,
        secrets: ResolvedSecrets {
            password: Some(Zeroizing::new("pw".to_string())),
            proxy_password: Some(Zeroizing::new("ppass".to_string())),
            ..Default::default()
        },
        known_hosts: Vec::new(),
        keepalive_seconds: 0,
        timeout_seconds: 10,
        term_size: TermSize::default(),
        channel_capacity: 64,
        progress_tx: None,
        agent: None,
    };

    let prompter = Arc::new(AutoAcceptPrompter);
    let mut session = SshSession::connect_interactive(cfg.clone(), prompter.clone())
        .await
        .expect("SSH via HTTP CONNECT should succeed");

    session.write(b"via-http\nexit\n").await.unwrap();
    let mut out = Vec::new();
    while let Some(ev) = timeout(Duration::from_secs(5), session.recv_event())
        .await
        .unwrap()
    {
        match ev {
            SessionEvent::Output(b) => out.extend_from_slice(&b),
            SessionEvent::Exited(_) => break,
            SessionEvent::Error(e) => panic!("unexpected err: {e}"),
            SessionEvent::TitleChanged(_) => {}
        }
    }
    assert!(String::from_utf8_lossy(&out).contains("echo:via-http"));
    session.close().await.unwrap();

    // Bad proxy credentials must fail closed.
    let mut bad_cfg = cfg;
    bad_cfg.secrets.proxy_password = Some(Zeroizing::new("wrong-proxy-pw".to_string()));
    let err = match SshSession::connect_interactive(bad_cfg, prompter).await {
        Ok(_) => panic!("wrong proxy auth must fail"),
        Err(e) => e,
    };
    assert!(err.to_string().contains("407") || err.to_string().contains("HTTP proxy rejected"));

    proxy_task.abort();
    server.shutdown().await;
}

#[tokio::test]
async fn socks5_proxy_tunnels_ssh_with_rfc1929_auth() {
    let server = TestSshServer::start(TestSshServerConfig {
        username: "bob".to_string(),
        password: Some("bobpw".to_string()),
        ..Default::default()
    })
    .await
    .unwrap();
    let (proxy_port, proxy_task) =
        spawn_socks5_proxy("socksuser", "sockspass", server.addr()).await;

    let mut conn = base_conn("socks.target.local", server.addr().port(), "bob");
    conn.proxy_type = Some(ProxyType::Socks5);
    conn.proxy_host = Some("127.0.0.1".to_string());
    conn.proxy_port = Some(proxy_port);
    conn.proxy_username = Some("socksuser".to_string());

    let cfg = SshInteractiveConfig {
        connection: conn,
        secrets: ResolvedSecrets {
            password: Some(Zeroizing::new("bobpw".to_string())),
            proxy_password: Some(Zeroizing::new("sockspass".to_string())),
            ..Default::default()
        },
        known_hosts: Vec::new(),
        keepalive_seconds: 0,
        timeout_seconds: 10,
        term_size: TermSize::default(),
        channel_capacity: 64,
        progress_tx: None,
        agent: None,
    };

    let mut session = SshSession::connect_interactive(cfg, Arc::new(AutoAcceptPrompter))
        .await
        .expect("SSH via SOCKS5 should succeed");

    session.write(b"via-socks5\nexit\n").await.unwrap();
    let mut out = Vec::new();
    while let Some(ev) = timeout(Duration::from_secs(5), session.recv_event())
        .await
        .unwrap()
    {
        match ev {
            SessionEvent::Output(b) => out.extend_from_slice(&b),
            SessionEvent::Exited(_) => break,
            SessionEvent::Error(e) => panic!("unexpected err: {e}"),
            SessionEvent::TitleChanged(_) => {}
        }
    }
    assert!(String::from_utf8_lossy(&out).contains("echo:via-socks5"));
    session.close().await.unwrap();

    proxy_task.abort();
    server.shutdown().await;
}

#[tokio::test]
async fn agent_forwarding_serves_vault_keys_and_signs_over_forwarded_channel() {
    let vault_key = PrivateKey::random(&mut safe_rng(), Algorithm::Ed25519).unwrap();
    let expected_pub = vault_key.public_key().clone();
    let (done_tx, done_rx) = oneshot::channel::<(String, usize)>();
    let done_slot = Arc::new(Mutex::new(Some(done_tx)));

    let server = TestSshServer::start(TestSshServerConfig {
        username: "dev".to_string(),
        password: Some("devpw".to_string()),
        on_agent_forward: Some(Arc::new(move |handle| {
            let slot = Arc::clone(&done_slot);
            tokio::spawn(async move {
                let ch = handle
                    .channel_open_agent()
                    .await
                    .expect("server open forwarded agent channel");
                let mut client = AgentClient::connect(ch.into_stream());
                let ids = client
                    .request_identities()
                    .await
                    .expect("forwarded request_identities");
                let first_comment = match &ids[0] {
                    AgentIdentity::PublicKey { key, comment } => {
                        let sig = client
                            .sign_request_signature(key, None, b"forward-payload")
                            .await
                            .expect("forwarded sign");
                        assert_eq!(sig.algorithm(), key.algorithm());
                        comment.clone()
                    }
                    _ => panic!("expected PublicKey identity"),
                };
                if let Some(tx) = slot.lock().unwrap().take() {
                    let _ = tx.send((first_comment, ids.len()));
                }
            });
        })),
        ..Default::default()
    })
    .await
    .unwrap();

    let agent = GemaSshAgent::local_only(vec![AgentKeyEntry {
        key: Arc::new(vault_key),
        comment: "vault-forwarded".to_string(),
    }]);

    let mut conn = base_conn("127.0.0.1", server.addr().port(), "dev");
    conn.agent_forwarding = true;

    let mut session = SshSession::connect_interactive(
        SshInteractiveConfig {
            connection: conn,
            secrets: ResolvedSecrets {
                password: Some(Zeroizing::new("devpw".to_string())),
                ..Default::default()
            },
            known_hosts: Vec::new(),
            keepalive_seconds: 0,
            timeout_seconds: 10,
            term_size: TermSize::default(),
            channel_capacity: 64,
            progress_tx: None,
            agent: Some(agent),
        },
        Arc::new(AutoAcceptPrompter),
    )
    .await
    .expect("connect with agent forwarding");

    let (comment, count) = timeout(Duration::from_secs(5), done_rx)
        .await
        .expect("forwarded agent probe before timeout")
        .expect("probe result");
    assert_eq!(comment, "vault-forwarded");
    assert_eq!(count, 1);

    let _ = expected_pub;
    session.write(b"exit\n").await.unwrap();
    session.close().await.unwrap();
    server.shutdown().await;

    // When agent_forwarding == false, client never requests agent forwarding and any
    // unsolicited server-initiated agent channel must be rejected fail-closed.
    let (rejected_tx, rejected_rx) = oneshot::channel::<bool>();
    let rejected_slot = Arc::new(Mutex::new(Some(rejected_tx)));
    let server2 = TestSshServer::start(TestSshServerConfig {
        username: "dev".to_string(),
        password: Some("devpw".to_string()),
        on_exec: Some(Arc::new(|_| "unreachable\n".to_string())),
        on_agent_forward: Some(Arc::new(move |_| {
            if let Some(tx) = rejected_slot.lock().unwrap().take() {
                let _ = tx.send(true);
            }
        })),
        ..Default::default()
    })
    .await
    .unwrap();
    let mut conn2 = base_conn("127.0.0.1", server2.addr().port(), "dev");
    conn2.agent_forwarding = false;
    let vault_key2 = PrivateKey::random(&mut safe_rng(), Algorithm::Ed25519).unwrap();
    let mut session2 = SshSession::connect_interactive(
        SshInteractiveConfig {
            connection: conn2,
            secrets: ResolvedSecrets {
                password: Some(Zeroizing::new("devpw".to_string())),
                ..Default::default()
            },
            known_hosts: Vec::new(),
            keepalive_seconds: 0,
            timeout_seconds: 10,
            term_size: TermSize::default(),
            channel_capacity: 64,
            progress_tx: None,
            agent: Some(GemaSshAgent::local_only(vec![AgentKeyEntry {
                key: Arc::new(vault_key2),
                comment: "should-not-forward".to_string(),
            }])),
        },
        Arc::new(AutoAcceptPrompter),
    )
    .await
    .expect("connect without agent forwarding");
    assert!(timeout(Duration::from_millis(200), rejected_rx)
        .await
        .is_err());
    session2.write(b"exit\n").await.unwrap();
    session2.close().await.unwrap();
    server2.shutdown().await;
}

#[tokio::test]
async fn mosh_bootstrap_executes_mosh_server_and_parses_connect_banner() {
    let server = TestSshServer::start(TestSshServerConfig {
        username: "moshuser".to_string(),
        password: Some("moshpw".to_string()),
        on_exec: Some(Arc::new(|cmd| {
            assert!(cmd.contains("mosh-server new"));
            "MOSH CONNECT 60012 AbCdEfGhIjKlMnOpQrSt12\n".to_string()
        })),
        ..Default::default()
    })
    .await
    .unwrap();

    let cfg = SshInteractiveConfig {
        connection: base_conn("127.0.0.1", server.addr().port(), "moshuser"),
        secrets: ResolvedSecrets {
            password: Some(Zeroizing::new("moshpw".to_string())),
            ..Default::default()
        },
        known_hosts: Vec::new(),
        keepalive_seconds: 0,
        timeout_seconds: 10,
        term_size: TermSize::default(),
        channel_capacity: 64,
        progress_tx: None,
        agent: None,
    };

    let info = bootstrap_mosh_via_jumps(
        &[],
        &cfg,
        &(Arc::new(AutoAcceptPrompter) as Arc<dyn SshPrompter>),
    )
    .await
    .expect("mosh bootstrap should succeed");
    assert_eq!(info.host, "127.0.0.1");
    assert_eq!(info.udp_port, 60012);
    assert_eq!(info.key.as_str(), "AbCdEfGhIjKlMnOpQrSt12");
    assert!(!format!("{info:?}").contains("AbCdEfGhIjKlMnOpQrSt12"));

    server.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn ssh_authenticates_via_unix_socket_agent_without_local_key() {
    use tokio::net::UnixListener;

    let key = PrivateKey::random(&mut safe_rng(), Algorithm::Ed25519).unwrap();
    let pub_key = key.public_key().clone();

    let sock_path = std::env::temp_dir().join(format!(
        "gema-test-agent-{}-{}.sock",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_file(&sock_path);

    let listener = UnixListener::bind(&sock_path).expect("bind test unix agent socket");
    let backing_agent = GemaSshAgent::local_only(vec![AgentKeyEntry {
        key: Arc::new(key),
        comment: "uds-agent-key".to_string(),
    }]);
    let agent_task = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            backing_agent.serve_stream(stream);
        }
    });

    let server = TestSshServer::start(TestSshServerConfig {
        username: "agentuser".to_string(),
        authorized_public_key: Some(pub_key),
        ..Default::default()
    })
    .await
    .unwrap();

    let cfg = SshInteractiveConfig {
        connection: base_conn("127.0.0.1", server.addr().port(), "agentuser"),
        secrets: ResolvedSecrets::default(),
        known_hosts: Vec::new(),
        keepalive_seconds: 0,
        timeout_seconds: 10,
        term_size: TermSize::default(),
        channel_capacity: 64,
        progress_tx: None,
        agent: Some(GemaSshAgent::with_unix_socket(
            Vec::new(),
            sock_path.clone(),
        )),
    };

    let mut session = SshSession::connect_interactive(cfg, Arc::new(AutoAcceptPrompter))
        .await
        .expect("SSH auth via external UDS agent should succeed");

    session.write(b"agent-auth-ok\nexit\n").await.unwrap();
    let mut out = Vec::new();
    while let Some(ev) = timeout(Duration::from_secs(5), session.recv_event())
        .await
        .unwrap()
    {
        match ev {
            SessionEvent::Output(b) => out.extend_from_slice(&b),
            SessionEvent::Exited(_) => break,
            SessionEvent::Error(e) => panic!("unexpected err: {e}"),
            SessionEvent::TitleChanged(_) => {}
        }
    }
    assert!(String::from_utf8_lossy(&out).contains("echo:agent-auth-ok"));
    session.close().await.unwrap();

    agent_task.abort();
    let _ = std::fs::remove_file(&sock_path);
    server.shutdown().await;
}
