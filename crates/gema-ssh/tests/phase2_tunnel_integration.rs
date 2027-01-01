use std::sync::Arc;

use gema_core::credentials::{ResolvedConnection, ResolvedSecrets};
use gema_core::domain::{BackspaceMode, KnownHostEntry, PortForwardType};
use gema_core::{HostKeyDecision, SessionEvent, TermSize};
use gema_ssh::test_server::{TestSshServer, TestSshServerConfig};
use gema_ssh::{
    connect_transport, open_tcp_stream, start_port_forward, BoxFuture, HostKeyPrompt, KbdPrompt,
    PortForwardRequest, SavedSecretKind, SecretPromptAnswer, SshHopConfig, SshInteractiveConfig,
    SshPrompter, SshSession,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tokio::time::{timeout, Duration};
use zeroize::Zeroizing;

type SeenHostsLog = Arc<Mutex<Vec<(String, u16)>>>;

struct StaticAcceptPrompter {
    decision: HostKeyDecision,
    seen_hosts: SeenHostsLog,
}

impl StaticAcceptPrompter {
    fn new(decision: HostKeyDecision) -> (Arc<Self>, SeenHostsLog) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let prompter = Arc::new(Self {
            decision,
            seen_hosts: Arc::clone(&seen),
        });
        (prompter, seen)
    }
}

impl SshPrompter for StaticAcceptPrompter {
    fn verify_host_key(&self, req: HostKeyPrompt) -> BoxFuture<'_, HostKeyDecision> {
        let seen = Arc::clone(&self.seen_hosts);
        let decision = self.decision;
        Box::pin(async move {
            seen.lock().await.push((req.host, req.port));
            decision
        })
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

    fn on_secret_saved(
        &self,
        _kind: SavedSecretKind,
        _value: Zeroizing<String>,
    ) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
}

fn interactive_config(
    host_id: &str,
    host: &str,
    port: u16,
    username: &str,
    password: &str,
) -> SshInteractiveConfig {
    SshInteractiveConfig {
        connection: ResolvedConnection {
            host: host.to_string(),
            port,
            username: Some(username.to_string()),
            identity_id: None,
            key_id: None,
            theme: None,
            host_id: host_id.to_string(),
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
        secrets: ResolvedSecrets {
            password: Some(Zeroizing::new(password.to_string())),
            ..Default::default()
        },
        known_hosts: Vec::new(),
        keepalive_seconds: 0,
        timeout_seconds: 10,
        term_size: TermSize::default(),
        channel_capacity: 64,
        progress_tx: None,
        agent: None,
    }
}

async fn spawn_echo_server() -> (u16, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind echo server");
    let port = listener.local_addr().expect("echo addr").port();
    let task = tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                while let Ok(n) = socket.read(&mut buf).await {
                    if n == 0 {
                        break;
                    }
                    if socket.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                }
            });
        }
    });
    (port, task)
}

#[tokio::test]
async fn proxy_jump_two_hops_opens_interactive_shell_and_verifies_every_hop() {
    let bastion1 = TestSshServer::start(TestSshServerConfig {
        username: "jump1".into(),
        password: Some("p1".into()),
        ..Default::default()
    })
    .await
    .expect("start bastion1");
    let bastion2 = TestSshServer::start(TestSshServerConfig {
        username: "jump2".into(),
        password: Some("p2".into()),
        ..Default::default()
    })
    .await
    .expect("start bastion2");
    let target = TestSshServer::start(TestSshServerConfig {
        username: "target".into(),
        password: Some("ptarget".into()),
        ..Default::default()
    })
    .await
    .expect("start target");

    // Fail-closed check: rejecting host key on an intermediate hop aborts the chain.
    let (reject_prompter, _) = StaticAcceptPrompter::new(HostKeyDecision::Reject);
    let (accept_prompter, seen_accepts) = StaticAcceptPrompter::new(HostKeyDecision::Accept);

    let rejected = SshSession::connect_interactive_via_jumps(
        vec![
            SshHopConfig {
                interactive: interactive_config(
                    "j1",
                    "127.0.0.1",
                    bastion1.addr().port(),
                    "jump1",
                    "p1",
                ),
                prompter: accept_prompter.clone(),
            },
            SshHopConfig {
                interactive: interactive_config(
                    "j2",
                    "127.0.0.1",
                    bastion2.addr().port(),
                    "jump2",
                    "p2",
                ),
                prompter: reject_prompter,
            },
        ],
        interactive_config(
            "tgt",
            "127.0.0.1",
            target.addr().port(),
            "target",
            "ptarget",
        ),
        accept_prompter.clone(),
    )
    .await;
    assert!(
        rejected.is_err(),
        "intermediate host-key reject must fail closed"
    );

    seen_accepts.lock().await.clear();

    // Full 2-hop connection succeeds and streams shell I/O cleanly.
    let mut session = SshSession::connect_interactive_via_jumps(
        vec![
            SshHopConfig {
                interactive: interactive_config(
                    "j1",
                    "127.0.0.1",
                    bastion1.addr().port(),
                    "jump1",
                    "p1",
                ),
                prompter: accept_prompter.clone(),
            },
            SshHopConfig {
                interactive: interactive_config(
                    "j2",
                    "127.0.0.1",
                    bastion2.addr().port(),
                    "jump2",
                    "p2",
                ),
                prompter: accept_prompter.clone(),
            },
        ],
        interactive_config(
            "tgt",
            "127.0.0.1",
            target.addr().port(),
            "target",
            "ptarget",
        ),
        accept_prompter,
    )
    .await
    .expect("2-hop SSH connection must succeed");

    let seen = seen_accepts.lock().await.clone();
    assert_eq!(
        seen.len(),
        3,
        "every hop and target must undergo host-key check"
    );
    assert_eq!(seen[0].1, bastion1.addr().port());
    assert_eq!(seen[1].1, bastion2.addr().port());
    assert_eq!(seen[2].1, target.addr().port());

    session.write(b"hello-jump\n").await.expect("write shell");

    let mut received = String::new();
    let deadline = timeout(Duration::from_secs(5), async {
        while let Some(ev) = session.recv_event().await {
            if let SessionEvent::Output(bytes) = ev {
                received.push_str(&String::from_utf8_lossy(&bytes));
                if received.contains("echo:hello-jump") {
                    break;
                }
            }
        }
    })
    .await;
    assert!(
        deadline.is_ok(),
        "timed out waiting for shell output: {received}"
    );
    assert!(received.contains("echo:hello-jump"));

    session.close().await.expect("close 2-hop session");
    target.shutdown().await;
    bastion2.shutdown().await;
    bastion1.shutdown().await;
}

#[tokio::test]
async fn local_port_forward_tunnels_tcp_echo_traffic() {
    let (echo_port, echo_task) = spawn_echo_server().await;
    let server = TestSshServer::start(TestSshServerConfig {
        username: "tester".into(),
        password: Some("secret".into()),
        ..Default::default()
    })
    .await
    .expect("start SSH server");

    let (prompter, _) = StaticAcceptPrompter::new(HostKeyDecision::Accept);
    let forward = start_port_forward(PortForwardRequest {
        id: "pf-local".into(),
        forward_type: PortForwardType::Local,
        local_host: "127.0.0.1".into(),
        local_port: 0,
        remote_host: Some("127.0.0.1".into()),
        remote_port: Some(echo_port),
        target: interactive_config("srv", "127.0.0.1", server.addr().port(), "tester", "secret"),
        target_prompter: prompter,
        jump_chain: Vec::new(),
    })
    .await
    .expect("start local port forward");

    let bound_port = forward.bound_port();
    assert_ne!(bound_port, 0);

    let mut client = tokio::net::TcpStream::connect(("127.0.0.1", bound_port))
        .await
        .expect("connect to local forward");
    client
        .write_all(b"ping-local-forward\r\n")
        .await
        .expect("write local forward");
    let mut buf = [0u8; 64];
    let n = timeout(Duration::from_secs(3), client.read(&mut buf))
        .await
        .expect("read timeout")
        .expect("read local forward");
    assert_eq!(&buf[..n], b"ping-local-forward\r\n");

    drop(client);
    forward.stop().await.expect("stop local forward");
    server.shutdown().await;
    echo_task.abort();
}

#[tokio::test]
async fn dynamic_socks5_forward_tunnels_ipv4_and_domain_targets() {
    let (echo_port, echo_task) = spawn_echo_server().await;
    let server = TestSshServer::start(TestSshServerConfig {
        username: "tester".into(),
        password: Some("secret".into()),
        ..Default::default()
    })
    .await
    .expect("start SSH server");

    let (prompter, _) = StaticAcceptPrompter::new(HostKeyDecision::Accept);
    let forward = start_port_forward(PortForwardRequest {
        id: "pf-socks5".into(),
        forward_type: PortForwardType::Dynamic,
        local_host: "127.0.0.1".into(),
        local_port: 0,
        remote_host: None,
        remote_port: None,
        target: interactive_config("srv", "127.0.0.1", server.addr().port(), "tester", "secret"),
        target_prompter: prompter,
        jump_chain: Vec::new(),
    })
    .await
    .expect("start SOCKS5 forward");

    let socks_port = forward.bound_port();

    // Case 1: IPv4 ATYP (0x01) -> 127.0.0.1:echo_port
    {
        let mut client = tokio::net::TcpStream::connect(("127.0.0.1", socks_port))
            .await
            .expect("connect SOCKS5 IPv4");
        client.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
        let mut method_resp = [0u8; 2];
        client.read_exact(&mut method_resp).await.unwrap();
        assert_eq!(method_resp, [0x05, 0x00]);

        let port_be = echo_port.to_be_bytes();
        client
            .write_all(&[0x05, 0x01, 0x00, 0x01, 127, 0, 0, 1, port_be[0], port_be[1]])
            .await
            .unwrap();
        let mut conn_resp = [0u8; 10];
        client.read_exact(&mut conn_resp).await.unwrap();
        assert_eq!(conn_resp[0], 0x05);
        assert_eq!(conn_resp[1], 0x00);

        client.write_all(b"socks5-ipv4").await.unwrap();
        let mut buf = [0u8; 32];
        let n = client.read(&mut buf).await.unwrap();
        assert_eq!(&buf[..n], b"socks5-ipv4");
    }

    // Case 2: Domain ATYP (0x03) -> localhost:echo_port
    {
        let mut client = tokio::net::TcpStream::connect(("127.0.0.1", socks_port))
            .await
            .expect("connect SOCKS5 domain");
        client.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
        let mut method_resp = [0u8; 2];
        client.read_exact(&mut method_resp).await.unwrap();
        assert_eq!(method_resp, [0x05, 0x00]);

        let domain = b"localhost";
        let port_be = echo_port.to_be_bytes();
        let mut req = vec![0x05, 0x01, 0x00, 0x03, domain.len() as u8];
        req.extend_from_slice(domain);
        req.extend_from_slice(&port_be);
        client.write_all(&req).await.unwrap();

        let mut conn_resp = [0u8; 10];
        client.read_exact(&mut conn_resp).await.unwrap();
        assert_eq!(conn_resp[1], 0x00);

        client.write_all(b"socks5-domain").await.unwrap();
        let mut buf = [0u8; 32];
        let n = client.read(&mut buf).await.unwrap();
        assert_eq!(&buf[..n], b"socks5-domain");
    }

    forward.stop().await.expect("stop SOCKS5 forward");
    server.shutdown().await;
    echo_task.abort();
}

#[tokio::test]
async fn remote_port_forward_tunnels_connections_back_to_local_service() {
    let (local_echo_port, echo_task) = spawn_echo_server().await;
    let server = TestSshServer::start(TestSshServerConfig {
        username: "tester".into(),
        password: Some("secret".into()),
        ..Default::default()
    })
    .await
    .expect("start SSH server");

    let (prompter, _) = StaticAcceptPrompter::new(HostKeyDecision::Accept);
    let forward = start_port_forward(PortForwardRequest {
        id: "pf-remote".into(),
        forward_type: PortForwardType::Remote,
        local_host: "127.0.0.1".into(),
        local_port: local_echo_port,
        remote_host: Some("127.0.0.1".into()),
        remote_port: Some(0),
        target: interactive_config("srv", "127.0.0.1", server.addr().port(), "tester", "secret"),
        target_prompter: prompter,
        jump_chain: Vec::new(),
    })
    .await
    .expect("start remote port forward");

    let remote_bound_port = forward.bound_port();
    assert_ne!(remote_bound_port, 0);

    let mut client = tokio::net::TcpStream::connect(("127.0.0.1", remote_bound_port))
        .await
        .expect("connect to remote bound port");
    client
        .write_all(b"ping-remote-forward")
        .await
        .expect("write remote forward");
    let mut buf = [0u8; 64];
    let n = timeout(Duration::from_secs(3), client.read(&mut buf))
        .await
        .expect("read timeout")
        .expect("read remote forward");
    assert_eq!(&buf[..n], b"ping-remote-forward");

    drop(client);
    forward.stop().await.expect("stop remote forward");

    // Once cancelled and stopped, connecting to remote port should fail.
    let closed_connect = tokio::net::TcpStream::connect(("127.0.0.1", remote_bound_port)).await;
    assert!(
        closed_connect.is_err(),
        "remote listener must close on stop"
    );

    server.shutdown().await;
    echo_task.abort();
}

#[tokio::test]
async fn open_tcp_stream_tunnels_raw_bytes_to_a_remote_port() {
    let (echo_port, echo_task) = spawn_echo_server().await;
    let server = TestSshServer::start(TestSshServerConfig {
        username: "tester".into(),
        password: Some("secret".into()),
        ..Default::default()
    })
    .await
    .expect("start SSH server");

    let (prompter, seen) = StaticAcceptPrompter::new(HostKeyDecision::Accept);
    let target = interactive_config("srv", "127.0.0.1", server.addr().port(), "tester", "secret");
    let (mut stream, guard) =
        open_tcp_stream(&[], &target, &(prompter as _), "127.0.0.1", echo_port)
            .await
            .expect("open tunnel stream");

    // The host key of the SSH server was verified before any data flowed.
    assert_eq!(seen.lock().await.len(), 1);

    stream.write_all(b"RFB 003.008\n").await.expect("write");
    let mut buf = [0u8; 32];
    let n = timeout(Duration::from_secs(3), stream.read(&mut buf))
        .await
        .expect("read timeout")
        .expect("read");
    assert_eq!(&buf[..n], b"RFB 003.008\n");

    drop(stream);
    guard.close().await.expect("close transport");
    server.shutdown().await;
    echo_task.abort();
}

#[tokio::test]
async fn open_tcp_stream_refuses_when_host_key_is_rejected() {
    let (echo_port, echo_task) = spawn_echo_server().await;
    let server = TestSshServer::start(TestSshServerConfig {
        username: "tester".into(),
        password: Some("secret".into()),
        ..Default::default()
    })
    .await
    .expect("start SSH server");

    let (prompter, _) = StaticAcceptPrompter::new(HostKeyDecision::Reject);
    let target = interactive_config("srv", "127.0.0.1", server.addr().port(), "tester", "secret");
    let result = open_tcp_stream(&[], &target, &(prompter as _), "127.0.0.1", echo_port).await;
    assert!(result.is_err(), "rejected host key must not open a tunnel");

    server.shutdown().await;
    echo_task.abort();
}

#[tokio::test]
async fn one_transport_serves_several_tcp_channels() {
    let (echo_port, echo_task) = spawn_echo_server().await;
    let server = TestSshServer::start(TestSshServerConfig {
        username: "tester".into(),
        password: Some("secret".into()),
        ..Default::default()
    })
    .await
    .expect("start SSH server");

    let (prompter, seen) = StaticAcceptPrompter::new(HostKeyDecision::Accept);
    let target = interactive_config("srv", "127.0.0.1", server.addr().port(), "tester", "secret");
    let guard = connect_transport(&[], &target, &(prompter as _))
        .await
        .expect("connect transport");

    for round in 0..3u8 {
        let mut stream = guard
            .open_tcp_channel("127.0.0.1", echo_port)
            .await
            .expect("open channel");
        stream.write_all(&[round; 4]).await.expect("write");
        let mut buf = [0u8; 4];
        timeout(Duration::from_secs(3), stream.read_exact(&mut buf))
            .await
            .expect("read timeout")
            .expect("read");
        assert_eq!(buf, [round; 4]);
    }
    // Three channels, still one SSH login and one host-key check.
    assert_eq!(seen.lock().await.len(), 1);

    guard.close().await.expect("close");
    server.shutdown().await;
    echo_task.abort();
}

#[tokio::test]
async fn a_command_reports_its_output_and_how_it_ended() {
    let server = TestSshServer::start(TestSshServerConfig {
        username: "ops".into(),
        password: Some("p".into()),
        exec_stderr: "no such unit\n".into(),
        exec_status: 5,
        ..Default::default()
    })
    .await
    .expect("start server");
    let (prompter, _) = StaticAcceptPrompter::new(HostKeyDecision::Accept);
    let prompter: Arc<dyn SshPrompter> = prompter;
    let target = interactive_config("h", "127.0.0.1", server.addr().port(), "ops", "p");
    let transport = connect_transport(&[], &target, &prompter)
        .await
        .expect("connect");

    let limit = Duration::from_secs(5);
    let done = transport
        .run_command("systemctl status x", limit, 1024)
        .await
        .expect("run");
    assert_eq!(done.output, "exec:systemctl status x\nno such unit\n");
    assert_eq!(done.exit_status, Some(5));
    assert!(!done.truncated);

    let done = transport.run_command("x", limit, 4).await.expect("run");
    assert_eq!(done.output, "exec");
    assert_eq!(done.exit_status, Some(5));
    assert!(done.truncated);

    transport.close().await.expect("close");
    server.shutdown().await;
}
