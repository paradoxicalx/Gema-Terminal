//! VNC (RFB) client session built on `vnc-rs`.
//!
//! Only Raw, CopyRect and ZRLE are negotiated. Tight is deliberately not
//! offered: it can carry JPEG rects, which would need an image decoder
//! processing untrusted data. Plain VNC is unencrypted, so callers should
//! reach non-loopback hosts through an SSH tunnel.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gema_core::GemaError;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use vnc::{
    ClientKeyEvent, ClientMouseEvent, PixelFormat, VncClient, VncConnector, VncEncoding, VncEvent,
    X11Event,
};
use zeroize::Zeroizing;

use crate::pacer::{Pacer, Request};
use crate::{framebuffer::Rect, CursorShape, RemoteEvent, RemoteInput};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const WATCHDOG_TICK: Duration = Duration::from_millis(50);
const PACE_TICK: Duration = Duration::from_millis(10);
const CHANNEL_CAPACITY: usize = 1024;

/// Where and how to connect. The password is zeroized on drop and never printed.
#[derive(Clone)]
pub struct VncConfig {
    pub host: String,
    pub port: u16,
    pub password: Option<Zeroizing<String>>,
}

impl fmt::Debug for VncConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VncConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

/// Future yielding a password typed by the user, or `None` when they cancel.
pub type PasswordFuture = Pin<Box<dyn Future<Output = Option<Zeroizing<String>>> + Send + 'static>>;

/// Called at most once, and only if the server actually asks for a password.
pub type PasswordPrompt = Box<dyn FnOnce() -> PasswordFuture + Send + Sync>;

/// How to answer a VNC password challenge: a known password first, then an
/// optional interactive prompt. Neither is used if the server needs no password.
#[derive(Default)]
pub struct VncAuth {
    pub password: Option<Zeroizing<String>>,
    pub prompt: Option<PasswordPrompt>,
}

impl fmt::Debug for VncAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VncAuth")
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field("prompt", &self.prompt.as_ref().map(|_| "<prompt>"))
            .finish()
    }
}

/// Why a VNC handshake failed, keeping auth failures distinguishable so the
/// UI can ask again instead of just showing an error.
#[derive(Debug)]
pub enum VncConnectError {
    /// The server wants a password and none was given (or the prompt was cancelled).
    PasswordRequired,
    /// The server rejected the password.
    WrongPassword,
    Other(GemaError),
}

impl fmt::Display for VncConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PasswordRequired => f.write_str("VNC password required"),
            Self::WrongPassword => f.write_str("VNC password rejected"),
            Self::Other(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for VncConnectError {}

impl From<VncConnectError> for GemaError {
    fn from(err: VncConnectError) -> Self {
        match err {
            VncConnectError::Other(err) => err,
            other => GemaError::Protocol(other.to_string()),
        }
    }
}

/// A running VNC connection: events out, input in.
pub struct VncSession {
    events: mpsc::Receiver<RemoteEvent>,
    input: mpsc::Sender<RemoteInput>,
    task: JoinHandle<()>,
}

impl VncSession {
    pub async fn connect(config: &VncConfig) -> Result<Self, GemaError> {
        let auth = VncAuth {
            password: config.password.clone(),
            prompt: None,
        };
        Ok(Self::connect_tcp_with(config, auth).await?)
    }

    /// Connects over TCP. `config.password` is ignored; `auth` decides how to answer.
    pub async fn connect_tcp_with(
        config: &VncConfig,
        auth: VncAuth,
    ) -> Result<Self, VncConnectError> {
        if config.host.trim().is_empty() {
            return Err(VncConnectError::Other(GemaError::Validation(
                "VNC host is required".to_string(),
            )));
        }
        let addr = (config.host.as_str(), config.port);
        let stream = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(addr))
            .await
            .map_err(|_| {
                VncConnectError::Other(GemaError::Protocol(format!(
                    "Connection to {}:{} timed out",
                    config.host, config.port
                )))
            })?
            .map_err(|err| {
                VncConnectError::Other(GemaError::Protocol(format!("VNC connection failed: {err}")))
            })?;
        Self::connect_stream_with(stream, auth).await
    }

    /// Handshake over an existing stream (an SSH tunnel, or a test pipe).
    pub async fn connect_stream<S>(
        stream: S,
        password: Option<Zeroizing<String>>,
    ) -> Result<Self, GemaError>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static,
    {
        Ok(Self::connect_stream_with(
            stream,
            VncAuth {
                password,
                prompt: None,
            },
        )
        .await?)
    }

    /// Like [`Self::connect_stream`], with typed auth failures and an optional
    /// interactive password prompt.
    ///
    /// The handshake timeout does not run while the prompt is waiting on the user.
    pub async fn connect_stream_with<S>(stream: S, auth: VncAuth) -> Result<Self, VncConnectError>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static,
    {
        Self::connect_stream_timeout(stream, auth, CONNECT_TIMEOUT).await
    }

    async fn connect_stream_timeout<S>(
        stream: S,
        auth: VncAuth,
        timeout: Duration,
    ) -> Result<Self, VncConnectError>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static,
    {
        let prompting = Arc::new(AtomicBool::new(false));
        let mut handshake = Box::pin(handshake(stream, auth, Arc::clone(&prompting)));

        // The clock only runs while we wait on the peer, not on the user.
        let mut waited = Duration::ZERO;
        let client = loop {
            tokio::select! {
                result = &mut handshake => break result?,
                _ = tokio::time::sleep(WATCHDOG_TICK) => {
                    if !prompting.load(Ordering::Relaxed) {
                        waited += WATCHDOG_TICK;
                        if waited >= timeout {
                            return Err(VncConnectError::Other(GemaError::Protocol(
                                "VNC handshake timed out".to_string(),
                            )));
                        }
                    }
                }
            }
        };

        let (event_tx, events) = mpsc::channel(CHANNEL_CAPACITY);
        let (input, input_rx) = mpsc::channel(CHANNEL_CAPACITY);
        let task = tokio::spawn(pump(client, event_tx, input_rx));
        Ok(Self {
            events,
            input,
            task,
        })
    }

    /// Next event, or `None` once the session task has finished.
    pub async fn recv(&mut self) -> Option<RemoteEvent> {
        self.events.recv().await
    }

    /// An event that already arrived, without waiting.
    pub fn try_recv(&mut self) -> Option<RemoteEvent> {
        self.events.try_recv().ok()
    }

    pub async fn send(&self, input: RemoteInput) -> Result<(), GemaError> {
        self.input
            .send(input)
            .await
            .map_err(|_| GemaError::ChannelClosed)
    }

    pub fn close(&self) {
        self.task.abort();
    }
}

impl Drop for VncSession {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn handshake<S>(
    stream: S,
    auth: VncAuth,
    prompting: Arc<AtomicBool>,
) -> Result<VncClient, VncConnectError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static,
{
    let VncAuth { password, prompt } = auth;
    let password_sent = Arc::new(AtomicBool::new(false));
    let sent_flag = Arc::clone(&password_sent);
    let connector = VncConnector::new(stream)
        .set_auth_method(async move {
            // Only polled when the server demands a password.
            sent_flag.store(true, Ordering::Relaxed);
            if let Some(password) = password {
                return Ok(password.to_string());
            }
            let Some(prompt) = prompt else {
                return Err(vnc::VncError::NoPassword);
            };
            // Run the prompt on its own task so the connector future stays `Sync`.
            prompting.store(true, Ordering::Relaxed);
            let answer = tokio::spawn(prompt()).await;
            prompting.store(false, Ordering::Relaxed);
            match answer {
                Ok(Some(password)) => Ok(password.to_string()),
                _ => Err(vnc::VncError::NoPassword),
            }
        })
        .add_encoding(VncEncoding::Zrle)
        .add_encoding(VncEncoding::CopyRect)
        .add_encoding(VncEncoding::Raw)
        .add_encoding(VncEncoding::CursorPseudo)
        .add_encoding(VncEncoding::DesktopSizePseudo)
        .add_encoding(VncEncoding::ExtendedDesktopSizePseudo)
        .allow_shared(true)
        .set_pixel_format(PixelFormat::rgba())
        .build()
        .map_err(|e| vnc_error(e, false))?;
    let sent = || password_sent.load(Ordering::Relaxed);
    let state = connector
        .try_start()
        .await
        .map_err(|e| vnc_error(e, sent()))?;
    state.finish().map_err(|e| vnc_error(e, sent()))
}

/// Maps a library error. `password_sent` says the server had already been
/// given a password: RFB 3.8 reports a rejected password as a free-text reason
/// (`General`) rather than a dedicated error, so that case means "wrong password".
fn vnc_error(err: vnc::VncError, password_sent: bool) -> VncConnectError {
    match err {
        vnc::VncError::WrongPassword => VncConnectError::WrongPassword,
        vnc::VncError::NoPassword => VncConnectError::PasswordRequired,
        vnc::VncError::General(_) if password_sent => VncConnectError::WrongPassword,
        other => VncConnectError::Other(GemaError::Protocol(format!("VNC error: {other}"))),
    }
}

/// What to tell the user when a running session breaks. `vnc-rs` reports a
/// closed connection as "the client isn't started", which reads like our bug.
fn session_error(err: &vnc::VncError) -> String {
    match err {
        vnc::VncError::ClientNotRunning => "the server closed the connection".to_string(),
        other => other.to_string(),
    }
}

async fn pump(
    client: VncClient,
    events: mpsc::Sender<RemoteEvent>,
    mut input: mpsc::Receiver<RemoteInput>,
) {
    let mut pacer = Pacer::new(Instant::now());
    let mut pace = tokio::time::interval(PACE_TICK);
    pace.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let reason = loop {
        tokio::select! {
            maybe = input.recv() => match maybe {
                Some(RemoteInput::Resize { width, height }) => {
                    // The library waits for the server's confirmation, which only
                    // arrives while events are drained, so ask from its own task.
                    // A server that cannot resize just keeps its current size.
                    let client = client.clone();
                    tokio::spawn(async move {
                        if let Err(err) = client.resize_desktop(width, height).await {
                            tracing::debug!(%err, "VNC desktop resize not applied");
                        }
                    });
                }
                Some(msg) => {
                    if let Err(err) = client.input(to_x11(msg)).await {
                        break Some(session_error(&err));
                    }
                }
                // The owning session was dropped.
                None => break None,
            },
            event = client.recv_event() => match event {
                Ok(event) => {
                    if let Some(event) = convert(event) {
                        pacer.on_event(&event, Instant::now());
                        if events.send(event).await.is_err() {
                            break None;
                        }
                    }
                }
                Err(err) => break Some(session_error(&err)),
            },
            _ = pace.tick() => {
                let request = match pacer.due(Instant::now()) {
                    Some(Request::Full) => X11Event::FullRefresh,
                    Some(Request::Changes) => X11Event::Refresh,
                    None => continue,
                };
                if let Err(err) = client.input(request).await {
                    break Some(session_error(&err));
                }
            }
        }
    };
    let _ = client.close().await;
    let _ = events.send(RemoteEvent::Disconnected(reason)).await;
}

fn to_x11(input: RemoteInput) -> X11Event {
    match input {
        RemoteInput::Key { keysym, down } => X11Event::KeyEvent(ClientKeyEvent {
            keycode: keysym,
            down,
        }),
        RemoteInput::Pointer { x, y, buttons } => X11Event::PointerEvent(ClientMouseEvent {
            position_x: x,
            position_y: y,
            bottons: buttons,
        }),
        RemoteInput::Clipboard(text) => X11Event::CopyText(text),
        RemoteInput::Refresh => X11Event::FullRefresh,
        // Handled by the pump: resizing is a request/confirm exchange, not an event.
        RemoteInput::Resize { .. } => X11Event::Refresh,
    }
}

fn rect(r: vnc::Rect) -> Rect {
    Rect {
        x: r.x,
        y: r.y,
        width: r.width,
        height: r.height,
    }
}

fn convert(event: VncEvent) -> Option<RemoteEvent> {
    match event {
        VncEvent::SetResolution(screen) => Some(RemoteEvent::Resize {
            width: screen.width,
            height: screen.height,
        }),
        VncEvent::DesktopUpdate(update) => update.layout.map(|layout| RemoteEvent::Resize {
            width: layout.width,
            height: layout.height,
        }),
        VncEvent::RawImage(r, rgba) => Some(RemoteEvent::Frame {
            rect: rect(r),
            rgba,
        }),
        VncEvent::Copy(dst, src) => Some(RemoteEvent::Copy {
            dst: rect(dst),
            src: rect(src),
        }),
        VncEvent::Text(text) => Some(RemoteEvent::Clipboard(text)),
        // For a cursor, the rect's position is the hotspot.
        VncEvent::SetCursor(r, rgba) => Some(RemoteEvent::Cursor(CursorShape::new(
            (r.width, r.height),
            (r.x, r.y),
            rgba,
        ))),
        VncEvent::Bell => Some(RemoteEvent::Bell),
        VncEvent::Error(msg) => Some(RemoteEvent::Disconnected(Some(msg))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Framebuffer;
    use std::sync::atomic::AtomicUsize;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Client messages the fake server saw.
    #[derive(Debug, PartialEq, Eq)]
    enum Seen {
        Key(u32, bool),
        Pointer(u16, u16, u8),
        CutText(String),
    }

    /// Minimal RFB 3.8 server (security "None") serving a 2x2 Raw framebuffer.
    async fn fake_server<S>(mut s: S, seen: mpsc::UnboundedSender<Seen>)
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        s.write_all(b"RFB 003.008\n").await.unwrap();
        let mut ver = [0u8; 12];
        s.read_exact(&mut ver).await.unwrap();
        s.write_all(&[1, 1]).await.unwrap(); // one security type: None
        assert_eq!(s.read_u8().await.unwrap(), 1);
        s.write_u32(0).await.unwrap(); // SecurityResult OK
        let _shared = s.read_u8().await.unwrap();

        s.write_u16(2).await.unwrap();
        s.write_u16(2).await.unwrap();
        // 32bpp, depth 24, little endian, true colour, max 255, shifts r0 g8 b16
        s.write_all(&[32, 24, 0, 1]).await.unwrap();
        s.write_all(&[0, 255, 0, 255, 0, 255, 0, 8, 16, 0, 0, 0])
            .await
            .unwrap();
        s.write_u32(4).await.unwrap();
        s.write_all(b"test").await.unwrap();

        let mut sent_frame = false;
        loop {
            let Ok(kind) = s.read_u8().await else { return };
            match kind {
                0 => {
                    let mut b = [0u8; 19];
                    s.read_exact(&mut b).await.unwrap();
                }
                2 => {
                    let mut pad = [0u8; 1];
                    s.read_exact(&mut pad).await.unwrap();
                    let n = s.read_u16().await.unwrap();
                    let mut b = vec![0u8; usize::from(n) * 4];
                    s.read_exact(&mut b).await.unwrap();
                }
                3 => {
                    let mut b = [0u8; 9];
                    s.read_exact(&mut b).await.unwrap();
                    if !sent_frame {
                        sent_frame = true;
                        s.write_all(&[0, 0]).await.unwrap();
                        s.write_u16(1).await.unwrap();
                        for v in [0u16, 0, 2, 2] {
                            s.write_u16(v).await.unwrap();
                        }
                        s.write_i32(0).await.unwrap(); // Raw
                        for i in 0..4u8 {
                            s.write_all(&[10 + i, 20, 30, 0]).await.unwrap();
                        }
                    }
                }
                4 => {
                    let down = s.read_u8().await.unwrap() == 1;
                    let mut pad = [0u8; 2];
                    s.read_exact(&mut pad).await.unwrap();
                    let key = s.read_u32().await.unwrap();
                    let _ = seen.send(Seen::Key(key, down));
                }
                5 => {
                    let buttons = s.read_u8().await.unwrap();
                    let x = s.read_u16().await.unwrap();
                    let y = s.read_u16().await.unwrap();
                    let _ = seen.send(Seen::Pointer(x, y, buttons));
                }
                6 => {
                    let mut pad = [0u8; 3];
                    s.read_exact(&mut pad).await.unwrap();
                    let len = s.read_u32().await.unwrap();
                    let mut b = vec![0u8; len as usize];
                    s.read_exact(&mut b).await.unwrap();
                    let _ = seen.send(Seen::CutText(String::from_utf8_lossy(&b).into_owned()));
                }
                other => panic!("unexpected client message {other}"),
            }
        }
    }

    /// Server that advertises ExtendedDesktopSize and honours a client resize
    /// request, reporting what it was asked for.
    async fn fake_resizable_server<S>(mut s: S, asked: mpsc::UnboundedSender<(u16, u16)>)
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        fn layout(reason: u16, w: u16, h: u16) -> Vec<u8> {
            let mut b = Vec::new();
            for v in [reason, 0, w, h] {
                b.extend(v.to_be_bytes());
            }
            b.extend((-308i32).to_be_bytes());
            b.extend([1, 0, 0, 0]);
            b.extend(42u32.to_be_bytes());
            for v in [0u16, 0, w, h] {
                b.extend(v.to_be_bytes());
            }
            b.extend(0u32.to_be_bytes());
            b
        }
        s.write_all(b"RFB 003.008\n").await.unwrap();
        let mut ver = [0u8; 12];
        s.read_exact(&mut ver).await.unwrap();
        s.write_all(&[1, 1]).await.unwrap();
        assert_eq!(s.read_u8().await.unwrap(), 1);
        s.write_u32(0).await.unwrap();
        let _shared = s.read_u8().await.unwrap();
        s.write_u16(80).await.unwrap();
        s.write_u16(60).await.unwrap();
        s.write_all(&[32, 24, 0, 1]).await.unwrap();
        s.write_all(&[0, 255, 0, 255, 0, 255, 0, 8, 16, 0, 0, 0])
            .await
            .unwrap();
        s.write_u32(4).await.unwrap();
        s.write_all(b"test").await.unwrap();
        // Advertise the desktop layout, as a resizable server does.
        s.write_all(&[0, 0, 0, 1]).await.unwrap();
        s.write_all(&layout(0, 80, 60)).await.unwrap();

        loop {
            let Ok(kind) = s.read_u8().await else { return };
            match kind {
                0 => {
                    let mut b = [0u8; 19];
                    s.read_exact(&mut b).await.unwrap();
                }
                2 => {
                    let mut pad = [0u8; 1];
                    s.read_exact(&mut pad).await.unwrap();
                    let n = s.read_u16().await.unwrap();
                    let mut b = vec![0u8; usize::from(n) * 4];
                    s.read_exact(&mut b).await.unwrap();
                    // The client must offer the encoding, or servers never resize.
                    assert!(
                        b.chunks(4).any(|c| c == (-308i32).to_be_bytes()),
                        "ExtendedDesktopSize was not offered"
                    );
                }
                3 => {
                    let mut b = [0u8; 9];
                    s.read_exact(&mut b).await.unwrap();
                }
                251 => {
                    let mut head = [0u8; 7];
                    s.read_exact(&mut head).await.unwrap();
                    let w = u16::from_be_bytes([head[1], head[2]]);
                    let h = u16::from_be_bytes([head[3], head[4]]);
                    let mut screens = vec![0u8; usize::from(head[5]) * 16];
                    s.read_exact(&mut screens).await.unwrap();
                    let _ = asked.send((w, h));
                    s.write_all(&[0, 0, 0, 1]).await.unwrap();
                    s.write_all(&layout(1, w, h)).await.unwrap();
                }
                4 => {
                    let mut b = [0u8; 7];
                    s.read_exact(&mut b).await.unwrap();
                }
                5 => {
                    let mut b = [0u8; 5];
                    s.read_exact(&mut b).await.unwrap();
                }
                other => panic!("unexpected client message {other}"),
            }
        }
    }

    #[tokio::test]
    async fn resize_input_asks_the_server_and_reports_the_new_size() {
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let (asked_tx, mut asked_rx) = mpsc::unbounded_channel();
        tokio::spawn(fake_resizable_server(server_io, asked_tx));
        let mut session = VncSession::connect_stream(client_io, None).await.unwrap();

        // Let the announced layout arrive first.
        loop {
            if let RemoteEvent::Resize {
                width: 80,
                height: 60,
            } = next(&mut session).await
            {
                break;
            }
        }
        session
            .send(RemoteInput::Resize {
                width: 160,
                height: 100,
            })
            .await
            .unwrap();

        let got = tokio::time::timeout(Duration::from_secs(5), asked_rx.recv())
            .await
            .expect("server was never asked to resize")
            .unwrap();
        assert_eq!(got, (160, 100));
        loop {
            match next(&mut session).await {
                RemoteEvent::Resize {
                    width: 160,
                    height: 100,
                } => break,
                RemoteEvent::Disconnected(why) => panic!("disconnected: {why:?}"),
                _ => {}
            }
        }
    }

    async fn next(session: &mut VncSession) -> RemoteEvent {
        tokio::time::timeout(Duration::from_secs(5), session.recv())
            .await
            .expect("timed out waiting for event")
            .expect("session ended")
    }

    #[tokio::test]
    async fn renders_server_framebuffer_and_forwards_input() {
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let (seen_tx, mut seen_rx) = mpsc::unbounded_channel();
        tokio::spawn(fake_server(server_io, seen_tx));

        let mut session = VncSession::connect_stream(client_io, None).await.unwrap();

        let mut fb = Framebuffer::new();
        while fb.rgba().iter().all(|b| *b == 0 || *b == 255) {
            let event = next(&mut session).await;
            assert!(!matches!(event, RemoteEvent::Disconnected(_)), "{event:?}");
            fb.apply(&event);
        }
        assert_eq!((fb.width(), fb.height()), (2, 2));
        assert_eq!(&fb.rgba()[..4], &[10, 20, 30, 255]);
        assert_eq!(&fb.rgba()[12..16], &[13, 20, 30, 255]);

        session
            .send(RemoteInput::Key {
                keysym: 0x61,
                down: true,
            })
            .await
            .unwrap();
        session
            .send(RemoteInput::Pointer {
                x: 1,
                y: 1,
                buttons: 1,
            })
            .await
            .unwrap();
        session
            .send(RemoteInput::Clipboard("hello".into()))
            .await
            .unwrap();

        let mut got = Vec::new();
        while got.len() < 3 {
            let msg = tokio::time::timeout(Duration::from_secs(5), seen_rx.recv())
                .await
                .expect("server saw no input")
                .unwrap();
            got.push(msg);
        }
        assert!(got.contains(&Seen::Key(0x61, true)));
        assert!(got.contains(&Seen::Pointer(1, 1, 1)));
        assert!(got.contains(&Seen::CutText("hello".into())));
    }

    /// RFB 3.8 server demanding VNC authentication. It does not verify the DES
    /// response (that is the library's job); it answers with a fixed verdict.
    async fn fake_auth_server<S>(mut s: S, accept: bool)
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        s.write_all(b"RFB 003.008\n").await.unwrap();
        let mut ver = [0u8; 12];
        s.read_exact(&mut ver).await.unwrap();
        s.write_all(&[1, 2]).await.unwrap(); // one security type: VNC authentication
        assert_eq!(s.read_u8().await.unwrap(), 2);
        s.write_all(&[7u8; 16]).await.unwrap(); // challenge
        let mut response = [0u8; 16];
        s.read_exact(&mut response).await.unwrap();
        if !accept {
            s.write_u32(1).await.unwrap();
            s.write_u32(3).await.unwrap();
            s.write_all(b"bad").await.unwrap();
            return;
        }
        s.write_u32(0).await.unwrap();
        let _shared = s.read_u8().await.unwrap();
        s.write_u16(2).await.unwrap();
        s.write_u16(2).await.unwrap();
        s.write_all(&[32, 24, 0, 1]).await.unwrap();
        s.write_all(&[0, 255, 0, 255, 0, 255, 0, 8, 16, 0, 0, 0])
            .await
            .unwrap();
        s.write_u32(4).await.unwrap();
        s.write_all(b"test").await.unwrap();
        let mut sink = [0u8; 256];
        while s.read(&mut sink).await.is_ok_and(|n| n > 0) {}
    }

    fn counting_prompt(
        answer: Option<&'static str>,
        delay: Duration,
        calls: Arc<AtomicUsize>,
    ) -> PasswordPrompt {
        Box::new(move || {
            Box::pin(async move {
                calls.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(delay).await;
                answer.map(|a| Zeroizing::new(a.to_string()))
            })
        })
    }

    async fn auth_connect(
        accept: bool,
        auth: VncAuth,
        timeout: Duration,
    ) -> Result<VncSession, VncConnectError> {
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        tokio::spawn(fake_auth_server(server_io, accept));
        VncSession::connect_stream_timeout(client_io, auth, timeout).await
    }

    const LONG: Duration = Duration::from_secs(10);

    #[tokio::test]
    async fn prompt_is_not_used_when_server_needs_no_password() {
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let (seen_tx, _seen_rx) = mpsc::unbounded_channel();
        tokio::spawn(fake_server(server_io, seen_tx));
        let calls = Arc::new(AtomicUsize::new(0));
        let auth = VncAuth {
            password: None,
            prompt: Some(counting_prompt(Some("x"), Duration::ZERO, calls.clone())),
        };
        VncSession::connect_stream_with(client_io, auth)
            .await
            .expect("connect without auth");
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn saved_password_is_used_without_prompting() {
        let calls = Arc::new(AtomicUsize::new(0));
        let auth = VncAuth {
            password: Some(Zeroizing::new("saved".into())),
            prompt: Some(counting_prompt(Some("x"), Duration::ZERO, calls.clone())),
        };
        auth_connect(true, auth, LONG).await.expect("connect");
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn prompt_supplies_password_and_does_not_count_against_timeout() {
        let calls = Arc::new(AtomicUsize::new(0));
        let auth = VncAuth {
            password: None,
            // The user takes 600ms; the handshake budget is only 200ms.
            prompt: Some(counting_prompt(
                Some("typed"),
                Duration::from_millis(600),
                calls.clone(),
            )),
        };
        auth_connect(true, auth, Duration::from_millis(200))
            .await
            .expect("slow prompt must not time out");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn cancelled_or_missing_password_reports_password_required() {
        let calls = Arc::new(AtomicUsize::new(0));
        let cancelled = VncAuth {
            password: None,
            prompt: Some(counting_prompt(None, Duration::ZERO, calls.clone())),
        };
        assert!(matches!(
            auth_connect(true, cancelled, LONG).await,
            Err(VncConnectError::PasswordRequired)
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        assert!(matches!(
            auth_connect(true, VncAuth::default(), LONG).await,
            Err(VncConnectError::PasswordRequired)
        ));
    }

    #[tokio::test]
    async fn rejected_password_reports_wrong_password() {
        let auth = VncAuth {
            password: Some(Zeroizing::new("nope".into())),
            prompt: None,
        };
        assert!(matches!(
            auth_connect(false, auth, LONG).await,
            Err(VncConnectError::WrongPassword)
        ));
    }

    #[tokio::test]
    async fn silent_server_times_out() {
        let (client_io, _server_io) = tokio::io::duplex(1024);
        let result = VncSession::connect_stream_timeout(
            client_io,
            VncAuth::default(),
            Duration::from_millis(200),
        )
        .await;
        assert!(matches!(
            result,
            Err(VncConnectError::Other(GemaError::Protocol(m))) if m.contains("timed out")
        ));
    }

    #[test]
    fn auth_debug_redacts_password() {
        let auth = VncAuth {
            password: Some(Zeroizing::new("hunter2".into())),
            prompt: None,
        };
        assert!(!format!("{auth:?}").contains("hunter2"));
    }

    #[test]
    fn a_closed_connection_is_explained_in_plain_words() {
        let text = session_error(&vnc::VncError::ClientNotRunning);
        assert_eq!(text, "the server closed the connection");
    }

    #[tokio::test]
    async fn reports_disconnect_when_server_closes() {
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let (seen_tx, _seen_rx) = mpsc::unbounded_channel();
        let server = tokio::spawn(fake_server(server_io, seen_tx));
        let mut session = VncSession::connect_stream(client_io, None).await.unwrap();
        server.abort();
        loop {
            if let RemoteEvent::Disconnected(_) = next(&mut session).await {
                break;
            }
        }
    }

    #[tokio::test]
    async fn handshake_fails_on_non_vnc_peer() {
        let (client_io, mut server_io) = tokio::io::duplex(1024);
        tokio::spawn(async move {
            let _ = server_io.write_all(b"SSH-2.0-OpenSSH\r\n").await;
        });
        assert!(VncSession::connect_stream(client_io, None).await.is_err());
    }

    #[tokio::test]
    async fn empty_host_is_rejected() {
        let cfg = VncConfig {
            host: "  ".into(),
            port: 5900,
            password: None,
        };
        assert!(matches!(
            VncSession::connect(&cfg).await,
            Err(GemaError::Validation(_))
        ));
    }

    #[test]
    fn config_debug_redacts_password() {
        let cfg = VncConfig {
            host: "h".into(),
            port: 5900,
            password: Some(Zeroizing::new("hunter2".into())),
        };
        let shown = format!("{cfg:?}");
        assert!(!shown.contains("hunter2"));
        assert!(shown.contains("redacted"));
    }
}
