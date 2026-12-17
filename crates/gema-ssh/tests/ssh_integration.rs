use std::sync::{Arc, Mutex};

use gema_core::{GemaError, HostKeyDecision, HostKeyFingerprint, SessionEvent, TermSize};
use gema_ssh::test_server::{TestSshServer, TestSshServerConfig};
use gema_ssh::{HostKeyVerifier, SshAuth, SshConnectConfig, SshSession};
use gema_term::TerminalEngine;
use russh::keys::key::safe_rng;
use russh::keys::{ssh_key::LineEnding, Algorithm, PrivateKey};
use tokio::time::{sleep, timeout, Duration};
use zeroize::Zeroizing;

struct StaticVerifier {
    decision: HostKeyDecision,
    observed: Mutex<Option<HostKeyFingerprint>>,
}

impl StaticVerifier {
    fn accept() -> Arc<Self> {
        Arc::new(Self {
            decision: HostKeyDecision::Accept,
            observed: Mutex::new(None),
        })
    }

    fn reject() -> Arc<Self> {
        Arc::new(Self {
            decision: HostKeyDecision::Reject,
            observed: Mutex::new(None),
        })
    }

    fn observed_fingerprint(&self) -> Option<HostKeyFingerprint> {
        self.observed.lock().ok().and_then(|guard| guard.clone())
    }
}

impl HostKeyVerifier for StaticVerifier {
    fn verify(&self, _host: &str, _port: u16, fingerprint: &HostKeyFingerprint) -> HostKeyDecision {
        if let Ok(mut guard) = self.observed.lock() {
            *guard = Some(fingerprint.clone());
        }
        self.decision
    }
}

#[tokio::test]
async fn rejects_untrusted_host_key_fail_closed() {
    let server = TestSshServer::start(TestSshServerConfig {
        username: "alice".to_string(),
        password: Some("secret".to_string()),
        ..TestSshServerConfig::default()
    })
    .await
    .expect("test server should start");

    let verifier = StaticVerifier::reject();
    let config = SshConnectConfig::new(
        "127.0.0.1",
        server.addr().port(),
        "alice",
        SshAuth::Password(Zeroizing::new("secret".to_string())),
    );

    let err = match SshSession::connect(config, verifier).await {
        Ok(_) => panic!("untrusted host key must be rejected"),
        Err(err) => err,
    };
    match err {
        GemaError::HostKeyRejected {
            host,
            port,
            fingerprint,
        } => {
            assert_eq!(host, "127.0.0.1");
            assert_eq!(port, server.addr().port());
            assert_eq!(fingerprint, server.host_key_fingerprint().sha256);
        }
        other => panic!("expected HostKeyRejected, got {other:?}"),
    }

    server.shutdown().await;
}

#[tokio::test]
async fn password_auth_interactive_echo_and_resize() {
    let server = TestSshServer::start(TestSshServerConfig {
        username: "alice".to_string(),
        password: Some("hunter2".to_string()),
        ..TestSshServerConfig::default()
    })
    .await
    .expect("test server should start");

    let verifier = StaticVerifier::accept();
    let config = SshConnectConfig::new(
        "127.0.0.1",
        server.addr().port(),
        "alice",
        SshAuth::Password(Zeroizing::new("hunter2".to_string())),
    );

    let mut session = SshSession::connect(config, verifier.clone())
        .await
        .expect("SSH session should connect");

    assert_eq!(
        verifier.observed_fingerprint().as_ref(),
        Some(server.host_key_fingerprint())
    );

    let new_size = TermSize::new(132, 42).expect("valid terminal size");
    session
        .resize(new_size)
        .await
        .expect("window resize should succeed");
    session
        .write(b"hello-ssh\nexit\n")
        .await
        .expect("writing to SSH channel should succeed");

    let mut output = Vec::new();
    let mut exit_code = None;
    while let Some(event) = timeout(Duration::from_secs(5), session.recv_event())
        .await
        .expect("SSH events should arrive before timeout")
    {
        match event {
            SessionEvent::Output(bytes) => output.extend_from_slice(&bytes),
            SessionEvent::Exited(code) => {
                exit_code = code;
                break;
            }
            SessionEvent::Error(err) => panic!("unexpected SSH session error: {err}"),
            SessionEvent::TitleChanged(_) => {}
        }
    }

    let text = String::from_utf8_lossy(&output);
    assert!(text.contains("ready"), "missing banner: {text:?}");
    assert!(text.contains("echo:hello-ssh"), "missing echo: {text:?}");
    assert_eq!(exit_code, Some(0));

    // Give the server handler a brief moment to record the resize if needed.
    for _ in 0..10 {
        if server.recorded_resizes().contains(&new_size) {
            break;
        }
        sleep(Duration::from_millis(10)).await;
    }
    assert!(
        server.recorded_resizes().contains(&new_size),
        "expected server to observe resize {new_size:?}, observed: {:?}",
        server.recorded_resizes()
    );

    session.close().await.expect("close should succeed");
    server.shutdown().await;
}

#[tokio::test]
async fn public_key_auth_succeeds_and_wrong_password_fails() {
    let client_key = PrivateKey::random(&mut safe_rng(), Algorithm::Ed25519)
        .expect("ephemeral client key should generate");
    let client_pem = client_key
        .to_openssh(LineEnding::LF)
        .expect("key should encode as OpenSSH PEM")
        .to_string();

    let server = TestSshServer::start(TestSshServerConfig {
        username: "bob".to_string(),
        password: Some("correct-pass".to_string()),
        authorized_public_key: Some(client_key.public_key().clone()),
        ..TestSshServerConfig::default()
    })
    .await
    .expect("test server should start");

    let wrong_pw_cfg = SshConnectConfig::new(
        "127.0.0.1",
        server.addr().port(),
        "bob",
        SshAuth::Password(Zeroizing::new("wrong-pass".to_string())),
    );
    let err = match SshSession::connect(wrong_pw_cfg, StaticVerifier::accept()).await {
        Ok(_) => panic!("wrong password must fail authentication"),
        Err(err) => err,
    };
    assert!(
        matches!(err, GemaError::AuthFailed(_)),
        "expected AuthFailed, got {err:?}"
    );

    let key_cfg = SshConnectConfig::new(
        "127.0.0.1",
        server.addr().port(),
        "bob",
        SshAuth::PrivateKey {
            pem: Zeroizing::new(client_pem),
            passphrase: None,
        },
    );
    let mut session = SshSession::connect(key_cfg, StaticVerifier::accept())
        .await
        .expect("public-key auth should succeed");

    session
        .write(b"pk-ok\nexit\n")
        .await
        .expect("write should succeed");

    let mut output = Vec::new();
    while let Some(event) = timeout(Duration::from_secs(5), session.recv_event())
        .await
        .expect("SSH events should arrive before timeout")
    {
        match event {
            SessionEvent::Output(bytes) => output.extend_from_slice(&bytes),
            SessionEvent::Exited(code) => {
                assert_eq!(code, Some(0));
                break;
            }
            SessionEvent::Error(err) => panic!("unexpected SSH session error: {err}"),
            SessionEvent::TitleChanged(_) => {}
        }
    }

    let text = String::from_utf8_lossy(&output);
    assert!(text.contains("echo:pk-ok"), "missing echo: {text:?}");

    session.close().await.expect("close should succeed");
    server.shutdown().await;
}

#[tokio::test]
async fn ssh_flood_feeds_terminal_engine_without_hanging() {
    let server = TestSshServer::start(TestSshServerConfig {
        username: "flood".to_string(),
        password: Some("pass".to_string()),
        ..TestSshServerConfig::default()
    })
    .await
    .expect("test server should start");

    let mut config = SshConnectConfig::new(
        "127.0.0.1",
        server.addr().port(),
        "flood",
        SshAuth::Password(Zeroizing::new("pass".to_string())),
    );
    config.channel_capacity = 16;

    let mut session = SshSession::connect(config, StaticVerifier::accept())
        .await
        .expect("SSH session should connect");

    session
        .write(b"flood\nexit\n")
        .await
        .expect("flood command should write");

    let mut engine = TerminalEngine::new(TermSize::new(80, 24).expect("valid size"), 1000);
    let mut exit_code = None;
    while let Some(event) = timeout(Duration::from_secs(10), session.recv_event())
        .await
        .expect("flood session should finish before timeout")
    {
        match event {
            SessionEvent::Output(bytes) => engine.feed(&bytes),
            SessionEvent::Exited(code) => {
                exit_code = code;
                break;
            }
            SessionEvent::Error(err) => panic!("unexpected SSH session error: {err}"),
            SessionEvent::TitleChanged(_) => {}
        }
    }

    let visible = engine.visible_text();
    assert!(
        visible.contains("flood-line-5000"),
        "expected final flood line in terminal:\n{visible}"
    );
    assert_eq!(exit_code, Some(0));

    session.close().await.expect("close should succeed");
    server.shutdown().await;
}

#[tokio::test]
async fn exec_command_runs_on_separate_channel_without_disrupting_pty() {
    let sample_probe = Arc::new(
        "\
===HOST===
edge-node-01
9000.0 1000.0
===LOAD===
0.50 0.40 0.30
2
===MEM===
MemTotal:        4096000 kB
MemAvailable:    2048000 kB
===DISK===
Filesystem     1024-blocks Used Available Capacity Mounted on
/dev/sda1        20971520 5242880 15728640 25% /
===PROC===
PID USER %CPU %MEM COMMAND
101 root 2.0 1.0 sshd
"
        .to_string(),
    );
    let probe_hook = Arc::clone(&sample_probe);
    let server = TestSshServer::start(TestSshServerConfig {
        username: "ops".to_string(),
        password: Some("pass".to_string()),
        on_exec: Some(Arc::new(move |_cmd| (*probe_hook).clone())),
        ..TestSshServerConfig::default()
    })
    .await
    .expect("test server should start");

    let config = SshConnectConfig::new(
        "127.0.0.1",
        server.addr().port(),
        "ops",
        SshAuth::Password(Zeroizing::new("pass".to_string())),
    );
    let mut session = SshSession::connect(config, StaticVerifier::accept())
        .await
        .expect("SSH session should connect");

    // Probe metrics on a separate session channel while interactive PTY remains live
    let out = session
        .exec_command("echo probe", Duration::from_secs(3))
        .await
        .expect("exec_command should succeed");
    let metrics = gema_core::metrics::parse_linux_metrics_output(&out);
    assert_eq!(metrics.hostname, "edge-node-01");
    assert_eq!(metrics.cpu_percent, 25);
    assert_eq!(metrics.mem_percent, 50);
    assert_eq!(metrics.disk_percent, 25);

    // Interactive PTY still echoes commands cleanly
    session
        .write(b"pty-still-alive\nexit\n")
        .await
        .expect("PTY write should succeed");
    let mut engine = TerminalEngine::new(TermSize::new(80, 24).expect("valid size"), 200);
    while let Some(event) = timeout(Duration::from_secs(5), session.recv_event())
        .await
        .expect("interactive session should finish")
    {
        match event {
            SessionEvent::Output(bytes) => engine.feed(&bytes),
            SessionEvent::Exited(_) => break,
            SessionEvent::Error(err) => panic!("unexpected SSH session error: {err}"),
            SessionEvent::TitleChanged(_) => {}
        }
    }
    assert!(engine.visible_text().contains("pty-still-alive"));

    session.close().await.expect("close should succeed");
    server.shutdown().await;
}
