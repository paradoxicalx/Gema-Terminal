use std::sync::{Arc, Mutex};

use gema_core::credentials::{ResolvedConnection, ResolvedSecrets};
use gema_core::domain::{
    BackspaceMode, HostInput, KeyType, KnownHostEntry, SecretUpdate, SshKeyInput,
};
use gema_core::host_key::HostKeyCheck;
use gema_core::{GemaError, HostKeyDecision, SessionEvent};
use gema_crypto::generate_ssh_key;
use gema_ssh::test_server::{TestSshServer, TestSshServerConfig};
use gema_ssh::{
    BoxFuture, ConnectionProgress, ConnectionStep, HostKeyPrompt, KbdPrompt, SavedSecretKind,
    SecretPromptAnswer, SshInteractiveConfig, SshPrompter, SshSession,
};
use gema_storage::{InMemorySecretStore, VaultStore};
use tokio::sync::mpsc;
use tokio::time::{timeout, Duration};
use zeroize::Zeroizing;

struct MockPrompter {
    store: Arc<VaultStore>,
    host_decision: HostKeyDecision,
    observed_host_checks: Mutex<Vec<HostKeyCheck>>,
    passphrases: Mutex<Vec<Option<SecretPromptAnswer>>>,
    passphrase_retries: Mutex<Vec<bool>>,
    passwords: Mutex<Vec<Option<SecretPromptAnswer>>>,
    kbd_answers: Mutex<Vec<Option<Vec<Zeroizing<String>>>>>,
    kbd_servers: Mutex<Vec<String>>,
    saved_secrets: Mutex<Vec<(SavedSecretKind, String)>>,
}

impl MockPrompter {
    fn new(store: Arc<VaultStore>, host_decision: HostKeyDecision) -> Arc<Self> {
        Arc::new(Self {
            store,
            host_decision,
            observed_host_checks: Mutex::new(Vec::new()),
            passphrases: Mutex::new(Vec::new()),
            passphrase_retries: Mutex::new(Vec::new()),
            passwords: Mutex::new(Vec::new()),
            kbd_answers: Mutex::new(Vec::new()),
            kbd_servers: Mutex::new(Vec::new()),
            saved_secrets: Mutex::new(Vec::new()),
        })
    }

    fn checks(&self) -> Vec<HostKeyCheck> {
        self.observed_host_checks
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    fn saved(&self) -> Vec<(SavedSecretKind, String)> {
        self.saved_secrets
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }
}

impl SshPrompter for MockPrompter {
    fn verify_host_key(&self, req: HostKeyPrompt) -> BoxFuture<'_, HostKeyDecision> {
        if let Ok(mut guard) = self.observed_host_checks.lock() {
            guard.push(req.check);
        }
        let decision = self.host_decision;
        Box::pin(async move { decision })
    }

    fn prompt_username(&self, _host: &str) -> BoxFuture<'_, Option<String>> {
        Box::pin(async move { None })
    }

    fn prompt_password(
        &self,
        _host: &str,
        _username: &str,
        _retry: bool,
    ) -> BoxFuture<'_, Option<SecretPromptAnswer>> {
        let next = self
            .passwords
            .lock()
            .ok()
            .and_then(|mut g| (!g.is_empty()).then(|| g.remove(0)))
            .flatten();
        Box::pin(async move { next })
    }

    fn prompt_passphrase(
        &self,
        _key_label: &str,
        retry: bool,
    ) -> BoxFuture<'_, Option<SecretPromptAnswer>> {
        if let Ok(mut g) = self.passphrase_retries.lock() {
            g.push(retry);
        }
        let next = self
            .passphrases
            .lock()
            .ok()
            .and_then(|mut g| (!g.is_empty()).then(|| g.remove(0)))
            .flatten();
        Box::pin(async move { next })
    }

    fn prompt_keyboard_interactive(
        &self,
        server: &str,
        _name: &str,
        _instructions: &str,
        _prompts: Vec<KbdPrompt>,
    ) -> BoxFuture<'_, Option<Vec<Zeroizing<String>>>> {
        self.kbd_servers
            .lock()
            .expect("lock")
            .push(server.to_string());
        let next = self
            .kbd_answers
            .lock()
            .ok()
            .and_then(|mut g| (!g.is_empty()).then(|| g.remove(0)))
            .flatten();
        Box::pin(async move { next })
    }

    fn on_host_key_accepted(&self, entry: KnownHostEntry) -> BoxFuture<'_, ()> {
        let store = Arc::clone(&self.store);
        Box::pin(async move {
            let _ = store.upsert_known_host(&entry);
        })
    }

    fn on_secret_saved(
        &self,
        kind: SavedSecretKind,
        value: Zeroizing<String>,
    ) -> BoxFuture<'_, ()> {
        if let Ok(mut guard) = self.saved_secrets.lock() {
            guard.push((kind, value.to_string()));
        }
        Box::pin(async {})
    }
}

fn base_connection(host: &str, port: u16, username: Option<&str>) -> ResolvedConnection {
    ResolvedConnection {
        host: host.to_string(),
        port,
        username: username.map(str::to_owned),
        identity_id: None,
        key_id: None,
        theme: None,
        host_id: "host-1".to_string(),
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

#[tokio::test]
async fn new_host_key_persists_to_vault_and_reuses_trust_without_prompting() {
    let server = TestSshServer::start(TestSshServerConfig {
        username: "alice".to_string(),
        password: Some("hunter2".to_string()),
        ..TestSshServerConfig::default()
    })
    .await
    .expect("server");

    let store =
        Arc::new(VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("store"));
    let prompter = MockPrompter::new(Arc::clone(&store), HostKeyDecision::Accept);

    let host = store
        .save_host(HostInput {
            label: "srv".to_string(),
            address: "127.0.0.1".to_string(),
            port: Some(server.addr().port()),
            username: Some("alice".to_string()),
            password: SecretUpdate::set("hunter2"),
            ..HostInput::default()
        })
        .expect("save host");
    let (conn, secrets) = store.resolve_host_credentials(&host.id).expect("resolve");

    let mut session1 = SshSession::connect_interactive(
        SshInteractiveConfig {
            connection: conn.clone(),
            secrets: secrets.clone(),
            known_hosts: store
                .find_known_hosts(&conn.host, conn.port)
                .expect("known"),
            keepalive_seconds: 30,
            timeout_seconds: 10,
            term_size: Default::default(),
            channel_capacity: 64,
            progress_tx: None,
            agent: None,
        },
        prompter.clone(),
    )
    .await
    .expect("first connect");

    let checks1 = prompter.checks();
    assert_eq!(checks1.len(), 1);
    assert!(matches!(checks1[0], HostKeyCheck::New { .. }));

    let persisted = store
        .find_known_hosts("127.0.0.1", server.addr().port())
        .expect("persisted");
    assert_eq!(persisted.len(), 1);
    assert_eq!(
        persisted[0].fingerprint,
        server.host_key_fingerprint().sha256
    );
    session1.close().await.expect("close 1");

    // Second connection uses persisted known_hosts with zero prompts.
    let prompter2 = MockPrompter::new(Arc::clone(&store), HostKeyDecision::Reject);
    let mut session2 = SshSession::connect_interactive(
        SshInteractiveConfig {
            connection: conn.clone(),
            secrets,
            known_hosts: persisted,
            keepalive_seconds: 30,
            timeout_seconds: 10,
            term_size: Default::default(),
            channel_capacity: 64,
            progress_tx: None,
            agent: None,
        },
        prompter2.clone(),
    )
    .await
    .expect("second connect without prompt");
    assert!(prompter2.checks().is_empty());

    session2.close().await.expect("close 2");
    server.shutdown().await;
}

#[tokio::test]
async fn changed_host_key_is_flagged_and_rejected_fail_closed() {
    let server = TestSshServer::start(TestSshServerConfig {
        username: "alice".to_string(),
        password: Some("hunter2".to_string()),
        ..TestSshServerConfig::default()
    })
    .await
    .expect("server");

    let store =
        Arc::new(VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("store"));
    store
        .upsert_known_host(&KnownHostEntry {
            host: "127.0.0.1".to_string(),
            port: server.addr().port(),
            key_type: "ssh-ed25519".to_string(),
            fingerprint: "SHA256:DIFFERENT-OLD-FINGERPRINT".to_string(),
            public_key: "AAAA".to_string(),
        })
        .expect("seed old");

    let prompter = MockPrompter::new(Arc::clone(&store), HostKeyDecision::Reject);
    let err = match SshSession::connect_interactive(
        SshInteractiveConfig {
            connection: base_connection("127.0.0.1", server.addr().port(), Some("alice")),
            secrets: ResolvedSecrets {
                password: Some(Zeroizing::new("hunter2".to_string())),
                ..ResolvedSecrets::default()
            },
            known_hosts: store
                .find_known_hosts("127.0.0.1", server.addr().port())
                .expect("known"),
            keepalive_seconds: 30,
            timeout_seconds: 10,
            term_size: Default::default(),
            channel_capacity: 64,
            progress_tx: None,
            agent: None,
        },
        prompter.clone(),
    )
    .await
    {
        Ok(_) => panic!("changed key must reject fail-closed"),
        Err(err) => err,
    };

    assert!(matches!(err, GemaError::HostKeyRejected { .. }));
    let checks = prompter.checks();
    assert_eq!(checks.len(), 1);
    assert!(matches!(
        checks[0],
        HostKeyCheck::Changed {
            ref old_fingerprint,
            ..
        } if old_fingerprint == "SHA256:DIFFERENT-OLD-FINGERPRINT"
    ));

    server.shutdown().await;
}

#[tokio::test]
async fn encrypted_key_retries_wrong_passphrase_then_saves_on_success() {
    let pair = generate_ssh_key(KeyType::Ed25519, "enc@test", Some("right-pass"))
        .expect("encrypted keygen");
    let pub_key =
        russh::keys::PublicKey::from_openssh(&pair.public_key_openssh).expect("parse pub");

    let server = TestSshServer::start(TestSshServerConfig {
        username: "bob".to_string(),
        authorized_public_key: Some(pub_key),
        ..Default::default()
    })
    .await
    .expect("server");

    let store =
        Arc::new(VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("store"));
    let saved_key = store
        .save_key(SshKeyInput {
            id: None,
            label: "bob-key".to_string(),
            key_type: KeyType::Ed25519,
            public_key: pair.public_key_openssh,
            private_key: pair.private_key_pem,
            encrypted: true,
            passphrase: SecretUpdate::Clear,
        })
        .expect("save key");
    let host = store
        .save_host(HostInput {
            label: "bob-srv".to_string(),
            address: "127.0.0.1".to_string(),
            port: Some(server.addr().port()),
            username: Some("bob".to_string()),
            key_id: Some(saved_key.id),
            ..HostInput::default()
        })
        .expect("save host");
    let (conn, secrets) = store.resolve_host_credentials(&host.id).expect("resolve");

    let prompter = MockPrompter::new(Arc::clone(&store), HostKeyDecision::Accept);
    {
        let mut pw_q = prompter.passphrases.lock().expect("lock");
        pw_q.push(Some(SecretPromptAnswer {
            value: Zeroizing::new("wrong-pass".to_string()),
            save: false,
        }));
        pw_q.push(Some(SecretPromptAnswer {
            value: Zeroizing::new("right-pass".to_string()),
            save: true,
        }));
    }

    let mut session = SshSession::connect_interactive(
        SshInteractiveConfig {
            connection: conn,
            secrets,
            known_hosts: Vec::new(),
            keepalive_seconds: 30,
            timeout_seconds: 10,
            term_size: Default::default(),
            channel_capacity: 64,
            progress_tx: None,
            agent: None,
        },
        prompter.clone(),
    )
    .await
    .expect("connect with retry passphrase");

    let retries = prompter.passphrase_retries.lock().expect("lock").clone();
    assert_eq!(retries, vec![false, true]);
    assert_eq!(
        prompter.saved(),
        vec![(SavedSecretKind::Passphrase, "right-pass".to_string())]
    );

    session.write(b"key-echo\nexit\n").await.expect("write");
    let mut output = Vec::new();
    while let Some(ev) = timeout(Duration::from_secs(5), session.recv_event())
        .await
        .expect("timeout")
    {
        match ev {
            SessionEvent::Output(bytes) => output.extend_from_slice(&bytes),
            SessionEvent::Exited(_) => break,
            SessionEvent::Error(e) => panic!("unexpected err: {e}"),
            SessionEvent::TitleChanged(_) => {}
        }
    }
    assert!(String::from_utf8_lossy(&output).contains("echo:key-echo"));

    session.close().await.expect("close");
    server.shutdown().await;
}

#[tokio::test]
async fn keyboard_interactive_challenge_authenticates_and_echoes() {
    let server = TestSshServer::start(TestSshServerConfig {
        username: "otpuser".to_string(),
        keyboard_interactive: Some(("Verification code:".to_string(), "123456".to_string())),
        ..Default::default()
    })
    .await
    .expect("server");

    let store =
        Arc::new(VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("store"));
    let prompter = MockPrompter::new(Arc::clone(&store), HostKeyDecision::Accept);
    prompter
        .kbd_answers
        .lock()
        .expect("lock")
        .push(Some(vec![Zeroizing::new("123456".to_string())]));

    let mut session = SshSession::connect_interactive(
        SshInteractiveConfig {
            connection: base_connection("127.0.0.1", server.addr().port(), Some("otpuser")),
            secrets: ResolvedSecrets::default(),
            known_hosts: Vec::new(),
            keepalive_seconds: 30,
            timeout_seconds: 10,
            term_size: Default::default(),
            channel_capacity: 64,
            progress_tx: None,
            agent: None,
        },
        Arc::clone(&prompter) as Arc<dyn SshPrompter>,
    )
    .await
    .expect("kbd-interactive connect");
    assert_eq!(
        *prompter.kbd_servers.lock().expect("lock"),
        [format!("otpuser@127.0.0.1:{}", server.addr().port())]
    );

    session.write(b"otp-ok\nexit\n").await.expect("write");
    let mut output = Vec::new();
    while let Some(ev) = timeout(Duration::from_secs(5), session.recv_event())
        .await
        .expect("timeout")
    {
        match ev {
            SessionEvent::Output(bytes) => output.extend_from_slice(&bytes),
            SessionEvent::Exited(_) => break,
            SessionEvent::Error(e) => panic!("unexpected err: {e}"),
            SessionEvent::TitleChanged(_) => {}
        }
    }
    assert!(String::from_utf8_lossy(&output).contains("echo:otp-ok"));

    session.close().await.expect("close");
    server.shutdown().await;
}

#[tokio::test]
async fn interactive_password_fallback_emits_full_progress_sequence() {
    let server = TestSshServer::start(TestSshServerConfig {
        username: "carol".to_string(),
        password: Some("prompted-pw".to_string()),
        ..TestSshServerConfig::default()
    })
    .await
    .expect("server");

    let store =
        Arc::new(VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("store"));
    let prompter = MockPrompter::new(Arc::clone(&store), HostKeyDecision::Accept);
    prompter
        .passwords
        .lock()
        .expect("lock")
        .push(Some(SecretPromptAnswer {
            value: Zeroizing::new("prompted-pw".to_string()),
            save: true,
        }));

    let (tx, mut rx) = mpsc::unbounded_channel::<ConnectionProgress>();
    let mut session = SshSession::connect_interactive(
        SshInteractiveConfig {
            connection: base_connection("127.0.0.1", server.addr().port(), Some("carol")),
            secrets: ResolvedSecrets::default(),
            known_hosts: Vec::new(),
            keepalive_seconds: 30,
            timeout_seconds: 10,
            term_size: Default::default(),
            channel_capacity: 64,
            progress_tx: Some(tx),
            agent: None,
        },
        prompter.clone(),
    )
    .await
    .expect("interactive password connect");

    let mut steps = Vec::new();
    while let Ok(progress) = rx.try_recv() {
        steps.push(progress.step);
    }
    assert_eq!(
        steps,
        vec![
            ConnectionStep::Connecting,
            ConnectionStep::Handshake,
            ConnectionStep::Authenticating,
            ConnectionStep::OpeningShell,
            ConnectionStep::Ready,
        ]
    );
    assert_eq!(
        prompter.saved(),
        vec![(SavedSecretKind::Password, "prompted-pw".to_string())]
    );

    session.close().await.expect("close");
    server.shutdown().await;
}

#[tokio::test]
async fn a_saved_certificate_logs_in_where_only_its_authority_is_known() {
    let pair = generate_ssh_key(KeyType::Ed25519, "cert@test", None).expect("keygen");
    let (certificate, authority) = gema_crypto::test_utils::user_certificate(
        &pair.public_key_openssh,
        "deploy",
        i64::MAX as u64,
    );
    let server = TestSshServer::start(TestSshServerConfig {
        username: "deploy".to_string(),
        certificate_authority: Some(
            russh::keys::PublicKey::from_openssh(&authority).expect("authority"),
        ),
        ..Default::default()
    })
    .await
    .expect("server");

    let store =
        Arc::new(VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("store"));
    let key = store
        .save_key(SshKeyInput {
            id: None,
            label: "signed".to_string(),
            key_type: KeyType::Ed25519,
            public_key: pair.public_key_openssh,
            private_key: pair.private_key_pem,
            encrypted: false,
            passphrase: SecretUpdate::Clear,
        })
        .expect("save key");
    let host = store
        .save_host(HostInput {
            label: "srv".to_string(),
            address: "127.0.0.1".to_string(),
            port: Some(server.addr().port()),
            username: Some("deploy".to_string()),
            key_id: Some(key.id.clone()),
            ..HostInput::default()
        })
        .expect("save host");

    let connect = || async {
        let (connection, secrets) = store.resolve_host_credentials(&host.id).expect("resolve");
        SshSession::connect_interactive(
            SshInteractiveConfig {
                connection,
                secrets,
                known_hosts: Vec::new(),
                keepalive_seconds: 30,
                timeout_seconds: 10,
                term_size: Default::default(),
                channel_capacity: 64,
                progress_tx: None,
                agent: None,
            },
            MockPrompter::new(Arc::clone(&store), HostKeyDecision::Accept),
        )
        .await
    };

    assert!(connect().await.is_err(), "the key alone is not known there");
    store
        .set_key_certificate(&key.id, &certificate)
        .expect("save certificate");
    let mut session = connect().await.expect("log in with the certificate");
    session.close().await.expect("close");
    server.shutdown().await;
}

#[tokio::test]
async fn a_lost_connection_is_not_reported_as_the_end_of_the_shell() {
    // Forwards to the server until it is told to cut the line.
    let server = TestSshServer::start(TestSshServerConfig {
        username: "ops".to_string(),
        password: Some("pw".to_string()),
        ..Default::default()
    })
    .await
    .expect("server");
    let target = server.addr();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("listen");
    let port = listener.local_addr().expect("address").port();
    let line = tokio::spawn(async move {
        let (mut client, _) = listener.accept().await.expect("accept");
        let mut server = tokio::net::TcpStream::connect(target)
            .await
            .expect("server");
        let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
    });
    let store =
        Arc::new(VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("store"));
    let mut session = SshSession::connect_interactive(
        SshInteractiveConfig {
            connection: base_connection("127.0.0.1", port, Some("ops")),
            secrets: ResolvedSecrets {
                password: Some(Zeroizing::new("pw".to_string())),
                ..ResolvedSecrets::default()
            },
            known_hosts: Vec::new(),
            keepalive_seconds: 30,
            timeout_seconds: 10,
            term_size: Default::default(),
            channel_capacity: 64,
            progress_tx: None,
            agent: None,
        },
        MockPrompter::new(store, HostKeyDecision::Accept),
    )
    .await
    .expect("connect");

    line.abort();
    let end = loop {
        match timeout(Duration::from_secs(5), session.recv_event())
            .await
            .expect("in time")
        {
            Some(SessionEvent::Output(_) | SessionEvent::TitleChanged(_)) => {}
            end => break end,
        }
    };
    assert!(matches!(end, Some(SessionEvent::Error(_))), "{end:?}");
    server.shutdown().await;
}
