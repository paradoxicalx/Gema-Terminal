//! End-to-end RDP tests against an in-process IronRDP server over real TLS.

use std::net::SocketAddr;
use std::num::{NonZeroU16, NonZeroUsize};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use gema_remote::rdp::fingerprint_of;
use gema_remote::{Framebuffer, RdpConfig, RdpConnectError, RdpSession, RemoteEvent, RemoteInput};
use ironrdp_server::{
    BitmapUpdate, Credentials, DesktopSize, DisplayContext, DisplayUpdate, KeyboardEvent,
    MouseEvent, PixelFormat, RdpServer, RdpServerDisplay, RdpServerDisplayUpdates,
    RdpServerInputHandler, TlsIdentityCtx,
};
use tokio::sync::mpsc;
use zeroize::Zeroizing;

const W: u16 = 128;
const H: u16 = 64;

struct Seen {
    keys: mpsc::UnboundedSender<String>,
}

impl RdpServerInputHandler for Seen {
    fn keyboard(&mut self, event: KeyboardEvent) {
        let _ = self.keys.send(format!("{event:?}"));
    }
    fn mouse(&mut self, event: MouseEvent) {
        let _ = self.keys.send(format!("{event:?}"));
    }
}

/// Desktop size after the server resizes itself mid-session.
const RESIZED: (u16, u16) = (256, 100);

/// Draws one frame and, when `resizes`, switches to [`RESIZED`] (which makes
/// the server run a Deactivation-Reactivation Sequence) and draws again.
#[derive(Clone)]
struct Screen {
    step: Arc<AtomicUsize>,
    resizes: bool,
}

impl Screen {
    fn current_size(&self) -> (u16, u16) {
        if self.step.load(Ordering::SeqCst) >= 2 {
            RESIZED
        } else {
            (W, H)
        }
    }
}

/// Solid colour in BGRA.
fn solid((w, h): (u16, u16), bgra: [u8; 4]) -> DisplayUpdate {
    DisplayUpdate::Bitmap(BitmapUpdate {
        x: 0,
        y: 0,
        width: NonZeroU16::new(w).unwrap(),
        height: NonZeroU16::new(h).unwrap(),
        format: PixelFormat::BgrA32,
        data: bgra.repeat(usize::from(w) * usize::from(h)).into(),
        stride: NonZeroUsize::new(usize::from(w) * 4).unwrap(),
    })
}

#[async_trait::async_trait]
impl RdpServerDisplayUpdates for Screen {
    async fn next_update(&mut self) -> ironrdp_server::ServerResult<Option<DisplayUpdate>> {
        let step = self.step.load(Ordering::SeqCst);
        if step >= 3 || (step >= 1 && !self.resizes) {
            // Nothing more to draw; park until the client leaves.
            std::future::pending::<()>().await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        self.step.store(step + 1, Ordering::SeqCst);
        Ok(Some(match step {
            0 => solid((W, H), [30, 20, 10, 255]),
            1 => DisplayUpdate::Resize(DesktopSize {
                width: RESIZED.0,
                height: RESIZED.1,
            }),
            _ => solid(RESIZED, [60, 50, 40, 255]),
        }))
    }
}

#[async_trait::async_trait]
impl RdpServerDisplay for Screen {
    async fn size(&mut self) -> DesktopSize {
        let (width, height) = self.current_size();
        DesktopSize { width, height }
    }
    async fn updates(
        &mut self,
        _: DisplayContext,
    ) -> ironrdp_server::ServerResult<Box<dyn RdpServerDisplayUpdates>> {
        Ok(Box::new(self.clone()))
    }
}

struct TestServer {
    addr: SocketAddr,
    cert_der: Vec<u8>,
    keys: mpsc::UnboundedReceiver<String>,
}

fn start_server(hybrid: bool) -> TestServer {
    start_server_with(hybrid, false)
}

fn start_server_with(hybrid: bool, resizes: bool) -> TestServer {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "gema-rdp-test-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_string()]).unwrap();
    let cert_path = dir.join("cert.pem");
    let key_path = dir.join("key.pem");
    std::fs::write(&cert_path, cert.cert.pem()).unwrap();
    std::fs::write(&key_path, cert.signing_key.serialize_pem()).unwrap();
    let addr = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap()
    };
    let (keys_tx, keys) = mpsc::unbounded_channel();
    // The server is not `Send`, so it lives on its own single-threaded runtime.
    std::thread::spawn(move || {
        let identity = TlsIdentityCtx::init_from_paths(&cert_path, &key_path).unwrap();
        let acceptor = identity.make_acceptor().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let builder = RdpServer::builder().with_addr(addr);
        let builder = if hybrid {
            builder.with_hybrid(acceptor, identity.pub_key)
        } else {
            builder.with_tls(acceptor)
        };
        let mut server = builder
            .with_input_handler(Seen { keys: keys_tx })
            .with_display_handler(Screen {
                step: Arc::new(AtomicUsize::new(0)),
                resizes,
            })
            .build();
        server.set_credentials(Some(Credentials {
            username: "gema".into(),
            password: "s3cret".into(),
            domain: None,
        }));
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async move {
                let _ = server.run().await;
            });
    });
    TestServer {
        addr,
        cert_der: cert.cert.der().to_vec(),
        keys,
    }
}

fn config(addr: SocketAddr, password: &str, nla: bool) -> RdpConfig {
    RdpConfig {
        host: addr.ip().to_string(),
        port: addr.port(),
        username: "gema".into(),
        domain: None,
        password: Zeroizing::new(password.into()),
        width: W,
        height: H,
        nla,
    }
}

async fn connect(
    server: &TestServer,
    password: &str,
    nla: bool,
    trust: bool,
) -> (Result<RdpSession, RdpConnectError>, Option<String>) {
    // Wait for the server to listen.
    for _ in 0..50 {
        if tokio::net::TcpStream::connect(server.addr).await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let (fp_tx, mut fp_rx) = mpsc::unbounded_channel();
    let check: gema_remote::CertificateCheck = Box::new(move |cert| {
        Box::pin(async move {
            let _ = fp_tx.send(cert.fingerprint);
            trust
        })
    });
    let result = RdpSession::connect_tcp(&config(server.addr, password, nla), check).await;
    (result, fp_rx.try_recv().ok())
}

async fn next(session: &mut RdpSession) -> RemoteEvent {
    tokio::time::timeout(Duration::from_secs(10), session.recv())
        .await
        .expect("timed out waiting for an RDP event")
        .expect("session ended")
}

#[tokio::test]
async fn tls_session_shows_the_server_screen_and_forwards_input() {
    let mut server = start_server(false);
    let (session, fingerprint) = connect(&server, "s3cret", false, true).await;
    let mut session = session.expect("connect");

    // The certificate was shown for approval, with the right fingerprint.
    assert_eq!(fingerprint, Some(fingerprint_of(&server.cert_der)));

    let mut fb = Framebuffer::new();
    let mut got_pixels = false;
    while !got_pixels {
        let event = next(&mut session).await;
        assert!(!matches!(event, RemoteEvent::Disconnected(_)), "{event:?}");
        fb.apply(&event);
        got_pixels = fb.width() == W && fb.rgba().chunks(4).any(|p| p[..3] == [10, 20, 30]);
    }
    assert_eq!((fb.width(), fb.height()), (W, H));

    session
        .send(RemoteInput::Key {
            keysym: 0x61,
            down: true,
        })
        .await
        .unwrap();
    session
        .send(RemoteInput::Pointer {
            x: 5,
            y: 6,
            buttons: 0,
        })
        .await
        .unwrap();
    let mut seen = Vec::new();
    while seen.len() < 2 {
        let line = tokio::time::timeout(Duration::from_secs(10), server.keys.recv())
            .await
            .expect("server saw no input")
            .unwrap();
        if !line.contains("Synchronize") {
            seen.push(line);
        }
    }
    assert!(seen
        .iter()
        .any(|l| l.contains("Pressed") && l.contains("code: 30")));
    assert!(seen
        .iter()
        .any(|l| l.contains("Move") && l.contains("x: 5")));
}

#[tokio::test]
async fn untrusted_certificate_stops_before_any_login() {
    let server = start_server(false);
    let (session, fingerprint) = connect(&server, "s3cret", false, false).await;
    assert!(matches!(session, Err(RdpConnectError::CertificateRejected)));
    assert!(fingerprint.is_some(), "the certificate must be shown first");
}

#[tokio::test]
async fn nla_session_connects_and_wrong_password_is_refused() {
    let server = start_server(true);
    let (session, _) = connect(&server, "s3cret", true, true).await;
    let mut session = session.expect("NLA connect");
    loop {
        match next(&mut session).await {
            RemoteEvent::Resize {
                width: W,
                height: H,
            } => break,
            RemoteEvent::Disconnected(why) => panic!("disconnected: {why:?}"),
            _ => {}
        }
    }
    drop(session);

    let (bad, _) = connect(&server, "wrong", true, true).await;
    assert!(
        matches!(bad, Err(RdpConnectError::AuthFailed)),
        "a wrong password must be reported as a refused login"
    );
}

/// With NLA on, a server (or someone in between) must not talk us down to a
/// login that hands over the password itself.
#[tokio::test]
async fn a_server_without_nla_is_refused_while_nla_is_on() {
    let server = start_server(false);
    let (session, fingerprint) = connect(&server, "s3cret", true, true).await;
    let err = match session {
        Ok(_) => panic!("connected without NLA"),
        Err(err) => err.to_string(),
    };
    assert!(err.contains("Network Level Authentication"), "{err}");
    assert_eq!(fingerprint, None, "refused before anything else happens");
}

#[tokio::test]
async fn server_side_resize_reactivates_the_session_at_the_new_size() {
    let mut server = start_server_with(false, true);
    let (session, _) = connect(&server, "s3cret", false, true).await;
    let mut session = session.expect("connect");
    let mut fb = Framebuffer::new();
    loop {
        let event = next(&mut session).await;
        assert!(!matches!(event, RemoteEvent::Disconnected(_)), "{event:?}");
        fb.apply(&event);
        if (fb.width(), fb.height()) == RESIZED
            && fb.rgba().chunks(4).all(|p| p[..3] == [40, 50, 60])
        {
            break;
        }
    }

    // Input still works after the reactivation.
    session
        .send(RemoteInput::Pointer {
            x: 200,
            y: 90,
            buttons: 0,
        })
        .await
        .unwrap();
    loop {
        let line = tokio::time::timeout(Duration::from_secs(10), server.keys.recv())
            .await
            .expect("server saw no input after the resize")
            .unwrap();
        if line.contains("Move") && line.contains("x: 200") {
            break;
        }
    }
}

/// An attacker can copy a server's (public) certificate but not its key. The
/// fingerprint would match the pin, so the handshake signature must catch it.
#[tokio::test]
async fn copied_certificate_without_its_key_is_refused_before_the_pin_check() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_rustls::rustls;

    #[derive(Debug)]
    struct Fixed(Arc<rustls::sign::CertifiedKey>);
    impl rustls::server::ResolvesServerCert for Fixed {
        fn resolve(
            &self,
            _: rustls::server::ClientHello<'_>,
        ) -> Option<Arc<rustls::sign::CertifiedKey>> {
            Some(self.0.clone())
        }
    }

    for version in [&rustls::version::TLS12, &rustls::version::TLS13] {
        let real = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_string()]).unwrap();
        let attacker = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_string()]).unwrap();
        let key = rustls::pki_types::PrivateKeyDer::try_from(attacker.signing_key.serialize_der())
            .unwrap();
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let signer = provider.key_provider.load_private_key(key).unwrap();
        let stolen = rustls::sign::CertifiedKey::new(vec![real.cert.der().clone()], signer);
        let tls = rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[version])
            .unwrap()
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(Fixed(Arc::new(stolen))));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            // X.224 Connection Request, then a Confirm selecting plain TLS.
            let mut header = [0u8; 4];
            socket.read_exact(&mut header).await.unwrap();
            let len = usize::from(u16::from_be_bytes([header[2], header[3]]));
            socket.read_exact(&mut vec![0u8; len - 4]).await.unwrap();
            let confirm = [
                3, 0, 0, 0x13, 0x0e, 0xd0, 0, 0, 0x12, 0x34, 0, 2, 0, 8, 0, 1, 0, 0, 0,
            ];
            socket.write_all(&confirm).await.unwrap();
            let _ = tokio_rustls::TlsAcceptor::from(Arc::new(tls))
                .accept(socket)
                .await;
        });

        let asked = Arc::new(AtomicUsize::new(0));
        let counter = asked.clone();
        let check: gema_remote::CertificateCheck = Box::new(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { false })
        });
        let result = RdpSession::connect_tcp(&config(addr, "s3cret", false), check).await;
        let Err(RdpConnectError::Other(err)) = result else {
            panic!("{version:?}: a stolen certificate must fail the handshake");
        };
        assert!(err.to_string().contains("TLS handshake"), "{err}");
        assert_eq!(asked.load(Ordering::SeqCst), 0, "{version:?}");
    }
}
