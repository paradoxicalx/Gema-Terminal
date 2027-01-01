//! End to end: a VNC session carried inside an SSH `direct-tcpip` channel.

use std::sync::Arc;
use std::time::Duration;

use gema_core::credentials::{ResolvedConnection, ResolvedSecrets};
use gema_core::domain::{BackspaceMode, KnownHostEntry};
use gema_core::{HostKeyDecision, TermSize};
use gema_remote::{Framebuffer, RemoteEvent, VncSession};
use gema_ssh::test_server::{TestSshServer, TestSshServerConfig};
use gema_ssh::{
    open_tcp_stream, BoxFuture, HostKeyPrompt, KbdPrompt, SavedSecretKind, SecretPromptAnswer,
    SshInteractiveConfig, SshPrompter,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use zeroize::Zeroizing;

struct AcceptPrompter;

impl SshPrompter for AcceptPrompter {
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
    fn on_secret_saved(
        &self,
        _kind: SavedSecretKind,
        _value: Zeroizing<String>,
    ) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
}

fn ssh_target(port: u16) -> SshInteractiveConfig {
    SshInteractiveConfig {
        connection: ResolvedConnection {
            host: "127.0.0.1".to_string(),
            port,
            username: Some("tester".to_string()),
            identity_id: None,
            key_id: None,
            theme: None,
            host_id: "srv".to_string(),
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
            password: Some(Zeroizing::new("secret".to_string())),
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

/// RFB 3.8 server, security "None", serving one 2x1 Raw frame to the first update request.
async fn serve_rfb(listener: TcpListener) {
    let (mut s, _) = listener.accept().await.expect("accept");
    s.write_all(b"RFB 003.008\n").await.unwrap();
    let mut ver = [0u8; 12];
    s.read_exact(&mut ver).await.unwrap();
    s.write_all(&[1, 1]).await.unwrap();
    assert_eq!(s.read_u8().await.unwrap(), 1);
    s.write_u32(0).await.unwrap();
    let _shared = s.read_u8().await.unwrap();
    s.write_u16(2).await.unwrap();
    s.write_u16(1).await.unwrap();
    s.write_all(&[32, 24, 0, 1]).await.unwrap();
    s.write_all(&[0, 255, 0, 255, 0, 255, 0, 8, 16, 0, 0, 0])
        .await
        .unwrap();
    s.write_u32(4).await.unwrap();
    s.write_all(b"test").await.unwrap();

    let mut sent = false;
    while let Ok(kind) = s.read_u8().await {
        let skip = match kind {
            0 => 19,
            2 => {
                let mut pad = [0u8; 1];
                s.read_exact(&mut pad).await.unwrap();
                usize::from(s.read_u16().await.unwrap()) * 4
            }
            3 => 9,
            4 => 7,
            5 => 5,
            _ => return,
        };
        let mut skipped = vec![0u8; skip];
        s.read_exact(&mut skipped).await.unwrap();
        if kind == 3 && !sent {
            sent = true;
            s.write_all(&[0, 0]).await.unwrap();
            s.write_u16(1).await.unwrap();
            for v in [0u16, 0, 2, 1] {
                s.write_u16(v).await.unwrap();
            }
            s.write_i32(0).await.unwrap();
            s.write_all(&[70, 80, 90, 0, 71, 81, 91, 0]).await.unwrap();
        }
    }
}

#[tokio::test]
async fn vnc_frames_arrive_through_an_ssh_tunnel() {
    let rfb = TcpListener::bind("127.0.0.1:0").await.expect("bind rfb");
    let rfb_port = rfb.local_addr().unwrap().port();
    let rfb_task = tokio::spawn(serve_rfb(rfb));

    let ssh = TestSshServer::start(TestSshServerConfig {
        username: "tester".into(),
        password: Some("secret".into()),
        ..Default::default()
    })
    .await
    .expect("start ssh server");

    let prompter: Arc<dyn SshPrompter> = Arc::new(AcceptPrompter);
    let (stream, guard) = open_tcp_stream(
        &[],
        &ssh_target(ssh.addr().port()),
        &prompter,
        "127.0.0.1",
        rfb_port,
    )
    .await
    .expect("open tunnel");
    let mut session = VncSession::connect_stream(stream, None)
        .await
        .expect("vnc handshake over ssh");

    let mut fb = Framebuffer::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while fb.rgba().iter().all(|b| *b == 0 || *b == 255) {
        let event = tokio::time::timeout_at(deadline, session.recv())
            .await
            .expect("timed out")
            .expect("session ended");
        assert!(!matches!(event, RemoteEvent::Disconnected(_)), "{event:?}");
        fb.apply(&event);
    }
    assert_eq!((fb.width(), fb.height()), (2, 1));
    assert_eq!(&fb.rgba()[..8], &[70, 80, 90, 255, 71, 81, 91, 255]);

    drop(session);
    guard.close().await.expect("close tunnel");
    ssh.shutdown().await;
    rfb_task.abort();
}
