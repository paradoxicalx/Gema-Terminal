//! Async Telnet client session implementing RFC 854 IAC negotiation (NAWS, TTYPE, SGA, ECHO)
//! and optional login/startup automation.

use std::fmt;
use std::time::Duration;

use gema_core::{GemaError, SessionEvent, TermSize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use zeroize::Zeroizing;

const DEFAULT_CHANNEL_CAPACITY: usize = 256;
const DEFAULT_TIMEOUT_SECONDS: u32 = 15;
const READ_CHUNK_SIZE: usize = 16 * 1024;
const STARTUP_DELAY: Duration = Duration::from_millis(150);

const IAC: u8 = 255;
const DONT: u8 = 254;
const DO: u8 = 253;
const WONT: u8 = 252;
const WILL: u8 = 251;
const SB: u8 = 250;
const SE: u8 = 240;

const OPT_ECHO: u8 = 1;
const OPT_SGA: u8 = 3;
const OPT_TTYPE: u8 = 24;
const OPT_NAWS: u8 = 31;

/// Configuration for opening an interactive [`TelnetSession`].
#[derive(Clone)]
pub struct TelnetConfig {
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<Zeroizing<String>>,
    pub timeout_seconds: u32,
    pub startup_command: Option<String>,
    pub size: TermSize,
    pub channel_capacity: usize,
}

impl Default for TelnetConfig {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: 23,
            username: None,
            password: None,
            timeout_seconds: DEFAULT_TIMEOUT_SECONDS,
            startup_command: None,
            size: TermSize::default(),
            channel_capacity: DEFAULT_CHANNEL_CAPACITY,
        }
    }
}

impl fmt::Debug for TelnetConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TelnetConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "[REDACTED]"))
            .field("timeout_seconds", &self.timeout_seconds)
            .field("startup_command", &self.startup_command)
            .field("size", &self.size)
            .field("channel_capacity", &self.channel_capacity)
            .finish()
    }
}

/// Stateful RFC 854 IAC stream parser and negotiation responder.
#[derive(Debug)]
pub struct TelnetProtocol {
    size: TermSize,
    naws_enabled: bool,
    iac_buf: Vec<u8>,
}

impl TelnetProtocol {
    /// Creates a new protocol parser initialized with the current terminal dimensions.
    pub fn new(size: TermSize) -> Self {
        Self {
            size,
            naws_enabled: false,
            iac_buf: Vec::new(),
        }
    }

    /// Processes an incoming TCP payload, stripping Telnet IAC sequences and returning
    /// `(clean_terminal_output, negotiation_reply_bytes)`.
    pub fn process_chunk(&mut self, chunk: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let mut owned;
        let buf: &[u8] = if self.iac_buf.is_empty() {
            chunk
        } else {
            owned = Vec::with_capacity(self.iac_buf.len() + chunk.len());
            owned.extend_from_slice(&self.iac_buf);
            owned.extend_from_slice(chunk);
            self.iac_buf.clear();
            &owned
        };

        let mut clean = Vec::with_capacity(buf.len());
        let mut replies = Vec::new();
        let mut i = 0;

        while i < buf.len() {
            let b = buf[i];
            if b != IAC {
                clean.push(b);
                i += 1;
                continue;
            }

            if i + 1 >= buf.len() {
                self.iac_buf.extend_from_slice(&buf[i..]);
                break;
            }

            let cmd = buf[i + 1];
            if cmd == IAC {
                // Escaped 0xFF data literal.
                clean.push(IAC);
                i += 2;
                continue;
            }

            if matches!(cmd, DO | DONT | WILL | WONT) {
                if i + 2 >= buf.len() {
                    self.iac_buf.extend_from_slice(&buf[i..]);
                    break;
                }
                let opt = buf[i + 2];
                self.handle_negotiation(cmd, opt, &mut replies);
                i += 3;
                continue;
            }

            if cmd == SB {
                let mut se_index = None;
                let mut j = i + 2;
                while j + 1 < buf.len() {
                    if buf[j] == IAC && buf[j + 1] == SE {
                        se_index = Some(j);
                        break;
                    }
                    j += 1;
                }
                let Some(end) = se_index else {
                    self.iac_buf.extend_from_slice(&buf[i..]);
                    break;
                };
                self.handle_subnegotiation(&buf[i + 2..end], &mut replies);
                i = end + 2;
                continue;
            }

            // Other 2-byte Telnet command (NOP, GA, etc.).
            i += 2;
        }

        (clean, replies)
    }

    /// Updates terminal size and returns an IAC SB NAWS frame if NAWS was negotiated.
    pub fn set_size(&mut self, size: TermSize) -> Option<Vec<u8>> {
        self.size = size;
        if self.naws_enabled {
            Some(build_naws_payload(size))
        } else {
            None
        }
    }

    fn handle_negotiation(&mut self, cmd: u8, opt: u8, replies: &mut Vec<u8>) {
        match cmd {
            DO => {
                if opt == OPT_NAWS {
                    self.naws_enabled = true;
                    replies.extend_from_slice(&[IAC, WILL, OPT_NAWS]);
                    replies.extend_from_slice(&build_naws_payload(self.size));
                } else if opt == OPT_TTYPE || opt == OPT_SGA {
                    replies.extend_from_slice(&[IAC, WILL, opt]);
                } else {
                    replies.extend_from_slice(&[IAC, WONT, opt]);
                }
            }
            WILL => {
                if opt == OPT_ECHO || opt == OPT_SGA {
                    replies.extend_from_slice(&[IAC, DO, opt]);
                } else {
                    replies.extend_from_slice(&[IAC, DONT, opt]);
                }
            }
            DONT => {
                if opt == OPT_NAWS {
                    self.naws_enabled = false;
                }
                replies.extend_from_slice(&[IAC, WONT, opt]);
            }
            WONT => {
                replies.extend_from_slice(&[IAC, DONT, opt]);
            }
            _ => {}
        }
    }

    fn handle_subnegotiation(&self, sub: &[u8], replies: &mut Vec<u8>) {
        if sub.len() < 2 {
            return;
        }
        let opt = sub[0];
        let sub_cmd = sub[1];
        // TTYPE SEND (1) -> reply TTYPE IS (0) "xterm-256color"
        if opt == OPT_TTYPE && sub_cmd == 1 {
            replies.extend_from_slice(&[IAC, SB, OPT_TTYPE, 0]);
            replies.extend_from_slice(b"xterm-256color");
            replies.extend_from_slice(&[IAC, SE]);
        }
    }
}

fn build_naws_payload(size: TermSize) -> Vec<u8> {
    let mut payload = Vec::with_capacity(11);
    payload.extend_from_slice(&[IAC, SB, OPT_NAWS]);
    let mut push_byte = |b: u8| {
        payload.push(b);
        if b == IAC {
            payload.push(IAC);
        }
    };
    push_byte((size.cols >> 8) as u8);
    push_byte((size.cols & 0xff) as u8);
    push_byte((size.rows >> 8) as u8);
    push_byte((size.rows & 0xff) as u8);
    payload.extend_from_slice(&[IAC, SE]);
    payload
}

struct AutoLoginState {
    username: Option<String>,
    password: Option<Zeroizing<String>>,
    startup_command: Option<String>,
    username_sent: bool,
    password_sent: bool,
    startup_sent: bool,
    tail_text: String,
}

impl AutoLoginState {
    fn from_config(config: &TelnetConfig) -> Self {
        Self {
            username: config
                .username
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            password: config.password.as_ref().filter(|p| !p.is_empty()).cloned(),
            startup_command: config
                .startup_command
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned),
            username_sent: false,
            password_sent: false,
            startup_sent: false,
            tail_text: String::new(),
        }
    }

    fn initial_startup(&mut self) -> Option<Vec<u8>> {
        if self.username.is_none() && self.password.is_none() && !self.startup_sent {
            if let Some(cmd) = self.startup_command.as_deref() {
                self.startup_sent = true;
                return Some(format_startup_command(cmd));
            }
        }
        None
    }

    fn on_output(&mut self, clean: &[u8]) -> (Option<Zeroizing<Vec<u8>>>, bool) {
        let text = String::from_utf8_lossy(clean);
        self.tail_text.push_str(&text);
        let len = self.tail_text.len();
        if len > 256 {
            let mut cut = len - 256;
            while !self.tail_text.is_char_boundary(cut) {
                cut += 1;
            }
            self.tail_text.drain(..cut);
        }

        if !self.username_sent {
            if let Some(user) = self.username.as_deref() {
                if ends_with_prompt(&self.tail_text, &["login", "username"]) {
                    self.username_sent = true;
                    self.tail_text.clear();
                    return (
                        Some(Zeroizing::new(format!("{user}\r\n").into_bytes())),
                        false,
                    );
                }
            }
        }

        if !self.password_sent {
            if let Some(pass) = self.password.as_ref() {
                if ends_with_prompt(&self.tail_text, &["password"]) {
                    self.password_sent = true;
                    self.tail_text.clear();
                    let schedule_startup = if self.startup_command.is_some() && !self.startup_sent {
                        self.startup_sent = true;
                        true
                    } else {
                        false
                    };
                    return (
                        Some(Zeroizing::new(
                            format!("{}\r\n", pass.as_str()).into_bytes(),
                        )),
                        schedule_startup,
                    );
                }
            }
        }

        (None, false)
    }

    fn delayed_startup_bytes(&self) -> Option<Vec<u8>> {
        self.startup_command.as_deref().map(format_startup_command)
    }
}

fn ends_with_prompt(tail: &str, labels: &[&str]) -> bool {
    let trimmed = tail.trim_end();
    let Some(before_colon) = trimmed.strip_suffix(':') else {
        return false;
    };
    let head = before_colon.trim_end();
    let lower = head.to_ascii_lowercase();
    labels.iter().any(|label| {
        if let Some(prefix) = lower.strip_suffix(label) {
            prefix
                .chars()
                .next_back()
                .is_none_or(|ch| !ch.is_ascii_alphanumeric())
        } else {
            false
        }
    })
}

fn format_startup_command(cmd: &str) -> Vec<u8> {
    if cmd.ends_with('\n') {
        cmd.as_bytes().to_vec()
    } else {
        format!("{cmd}\r\n").into_bytes()
    }
}

enum TelnetControl {
    Write(Vec<u8>),
    Resize(TermSize),
    Close,
}

/// Active async Telnet session backed by a background Tokio stream task.
pub struct TelnetSession {
    ctrl_tx: mpsc::UnboundedSender<TelnetControl>,
    events_rx: Option<mpsc::Receiver<SessionEvent>>,
    task: Option<JoinHandle<()>>,
}

impl TelnetSession {
    /// Connects over TCP to the configured Telnet endpoint and starts the RFC 854 I/O loop.
    pub async fn connect(config: TelnetConfig) -> Result<Self, GemaError> {
        let host = config.host.trim();
        if host.is_empty() {
            return Err(GemaError::Validation("Telnet host is required".to_string()));
        }

        let addr = (host, config.port);
        let stream = if config.timeout_seconds > 0 {
            let dur = Duration::from_secs(u64::from(config.timeout_seconds));
            tokio::time::timeout(dur, TcpStream::connect(addr))
                .await
                .map_err(|_| {
                    GemaError::Protocol(format!("Connection to {host}:{} timed out", config.port))
                })?
                .map_err(|err| GemaError::Protocol(format!("Telnet connection failed: {err}")))?
        } else {
            TcpStream::connect(addr)
                .await
                .map_err(|err| GemaError::Protocol(format!("Telnet connection failed: {err}")))?
        };
        let _ = stream.set_nodelay(true);

        Ok(Self::from_stream(stream, config))
    }

    /// Attaches a [`TelnetSession`] over an already-connected async byte stream.
    pub fn from_stream<S>(stream: S, config: TelnetConfig) -> Self
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let capacity = config.channel_capacity.max(1);
        let (events_tx, events_rx) = mpsc::channel(capacity);
        let (ctrl_tx, ctrl_rx) = mpsc::unbounded_channel();

        let task = tokio::spawn(run_telnet_loop(stream, config, events_tx, ctrl_rx));

        Self {
            ctrl_tx,
            events_rx: Some(events_rx),
            task: Some(task),
        }
    }

    /// Writes terminal input bytes to the remote Telnet stream.
    pub fn write(&self, data: &[u8]) -> Result<(), GemaError> {
        self.ctrl_tx
            .send(TelnetControl::Write(data.to_vec()))
            .map_err(|_| GemaError::ChannelClosed)
    }

    /// Updates terminal size and transmits an updated NAWS frame if negotiated.
    pub fn resize(&self, size: TermSize) -> Result<(), GemaError> {
        self.ctrl_tx
            .send(TelnetControl::Resize(size))
            .map_err(|_| GemaError::ChannelClosed)
    }

    /// Receives the next session event asynchronously.
    pub async fn recv_event(&mut self) -> Option<SessionEvent> {
        match self.events_rx.as_mut() {
            Some(rx) => rx.recv().await,
            None => None,
        }
    }

    /// Takes ownership of the bounded event receiver for integration with UI event loops.
    pub fn take_receiver(&mut self) -> Option<mpsc::Receiver<SessionEvent>> {
        self.events_rx.take()
    }

    /// Closes the Telnet session and aborts the background I/O task.
    pub fn close(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        let _ = self.ctrl_tx.send(TelnetControl::Close);
        drop(self.events_rx.take());
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl Drop for TelnetSession {
    fn drop(&mut self) {
        self.shutdown();
    }
}

async fn run_telnet_loop<S>(
    stream: S,
    config: TelnetConfig,
    events_tx: mpsc::Sender<SessionEvent>,
    mut ctrl_rx: mpsc::UnboundedReceiver<TelnetControl>,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut reader, mut writer) = tokio::io::split(stream);
    let mut protocol = TelnetProtocol::new(config.size);
    let mut autologin = AutoLoginState::from_config(&config);
    let mut startup_deadline: Option<Instant> = None;

    if let Some(initial_cmd) = autologin.initial_startup() {
        if let Err(err) = write_and_flush(&mut writer, &initial_cmd).await {
            let _ = events_tx.send(SessionEvent::Error(err.to_string())).await;
            let _ = events_tx.send(SessionEvent::Exited(None)).await;
            return;
        }
    }

    let mut buf = vec![0u8; READ_CHUNK_SIZE];
    loop {
        tokio::select! {
            read_res = reader.read(&mut buf) => {
                match read_res {
                    Ok(0) => {
                        let _ = events_tx.send(SessionEvent::Exited(Some(0))).await;
                        break;
                    }
                    Ok(n) => {
                        let (clean, replies) = protocol.process_chunk(&buf[..n]);
                        if !replies.is_empty() {
                            if let Err(err) = write_and_flush(&mut writer, &replies).await {
                                let _ = events_tx.send(SessionEvent::Error(err.to_string())).await;
                                let _ = events_tx.send(SessionEvent::Exited(None)).await;
                                break;
                            }
                        }
                        if !clean.is_empty() {
                            let (login_reply, schedule_startup) = autologin.on_output(&clean);
                            if events_tx.send(SessionEvent::Output(clean)).await.is_err() {
                                break;
                            }
                            if let Some(bytes) = login_reply {
                                if let Err(err) = write_and_flush(&mut writer, &bytes).await {
                                    let _ = events_tx.send(SessionEvent::Error(err.to_string())).await;
                                    let _ = events_tx.send(SessionEvent::Exited(None)).await;
                                    break;
                                }
                            }
                            if schedule_startup {
                                startup_deadline = Some(Instant::now() + STARTUP_DELAY);
                            }
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(err) => {
                        tracing::debug!(error = %err, "Telnet stream read failed");
                        let _ = events_tx.send(SessionEvent::Error(err.to_string())).await;
                        let _ = events_tx.send(SessionEvent::Exited(None)).await;
                        break;
                    }
                }
            }
            ctrl = ctrl_rx.recv() => {
                match ctrl {
                    Some(TelnetControl::Write(bytes)) => {
                        if let Err(err) = write_and_flush(&mut writer, &bytes).await {
                            let _ = events_tx.send(SessionEvent::Error(err.to_string())).await;
                            let _ = events_tx.send(SessionEvent::Exited(None)).await;
                            break;
                        }
                    }
                    Some(TelnetControl::Resize(size)) => {
                        if let Some(naws) = protocol.set_size(size) {
                            if let Err(err) = write_and_flush(&mut writer, &naws).await {
                                let _ = events_tx.send(SessionEvent::Error(err.to_string())).await;
                                let _ = events_tx.send(SessionEvent::Exited(None)).await;
                                break;
                            }
                        }
                    }
                    Some(TelnetControl::Close) | None => break,
                }
            }
            () = async {
                match startup_deadline {
                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                    None => std::future::pending::<()>().await,
                }
            } => {
                startup_deadline = None;
                if let Some(cmd_bytes) = autologin.delayed_startup_bytes() {
                    if let Err(err) = write_and_flush(&mut writer, &cmd_bytes).await {
                        let _ = events_tx.send(SessionEvent::Error(err.to_string())).await;
                        let _ = events_tx.send(SessionEvent::Exited(None)).await;
                        break;
                    }
                }
            }
        }
    }

    let _ = writer.shutdown().await;
}

async fn write_and_flush<W: AsyncWrite + Unpin>(
    writer: &mut W,
    data: &[u8],
) -> std::io::Result<()> {
    writer.write_all(data).await?;
    writer.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;
    use tokio::time::timeout;

    #[test]
    fn iac_negotiation_handles_split_chunks_escaped_ff_ttype_and_naws_escaping() {
        let size = TermSize::new(255, 255).expect("valid terminal size");
        let mut proto = TelnetProtocol::new(size);

        // First packet splits IAC DO NAWS + IAC SB TTYPE SEND across chunks.
        let chunk1 = [b'h', b'i', IAC, DO];
        let (clean1, reply1) = proto.process_chunk(&chunk1);
        assert_eq!(clean1, b"hi");
        assert!(reply1.is_empty());

        let chunk2 = [
            OPT_NAWS, IAC, DO, OPT_TTYPE, IAC, WILL, OPT_ECHO, IAC, WILL, 99, IAC, IAC, IAC, SB,
            OPT_TTYPE, 1, IAC, SE, b'!',
        ];
        let (clean2, reply2) = proto.process_chunk(&chunk2);
        assert_eq!(clean2, [IAC, b'!']);

        let mut expected_reply = vec![
            IAC, WILL, OPT_NAWS, IAC, SB, OPT_NAWS, 0, 255, 255, 0, 255, 255, IAC, SE,
        ];
        expected_reply.extend_from_slice(&[IAC, WILL, OPT_TTYPE]);
        expected_reply.extend_from_slice(&[IAC, DO, OPT_ECHO]);
        expected_reply.extend_from_slice(&[IAC, DONT, 99]);
        expected_reply.extend_from_slice(&[IAC, SB, OPT_TTYPE, 0]);
        expected_reply.extend_from_slice(b"xterm-256color");
        expected_reply.extend_from_slice(&[IAC, SE]);
        assert_eq!(reply2, expected_reply);

        let resize = proto
            .set_size(TermSize::new(120, 40).expect("valid resize"))
            .expect("NAWS should be active");
        assert_eq!(resize, vec![IAC, SB, OPT_NAWS, 0, 120, 0, 40, IAC, SE]);
    }

    #[tokio::test]
    async fn telnet_session_roundtrips_iac_resize_autologin_and_startup_over_tcp() {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock telnet server");
        let addr = listener.local_addr().expect("local addr");

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept telnet client");
            socket
                .write_all(&[
                    IAC, DO, OPT_NAWS, IAC, DO, OPT_TTYPE, IAC, SB, OPT_TTYPE, 1, IAC, SE, IAC,
                    WILL, OPT_ECHO,
                ])
                .await
                .expect("send initial IAC");

            let mut received = Vec::new();
            let mut buf = [0u8; 256];
            // Read negotiation replies until TTYPE payload has arrived.
            while !received.windows(14).any(|w| w == b"xterm-256color") {
                let n = socket.read(&mut buf).await.expect("read IAC reply");
                assert!(n > 0);
                received.extend_from_slice(&buf[..n]);
            }

            // Drive auto-login prompt sequence.
            socket.write_all(b"router login: ").await.unwrap();
            let mut line_buf = Vec::new();
            while !line_buf.ends_with(b"\r\n") {
                let n = socket.read(&mut buf).await.unwrap();
                assert!(n > 0);
                line_buf.extend_from_slice(&buf[..n]);
            }
            assert_eq!(line_buf, b"admin\r\n");

            socket.write_all(b"Password: ").await.unwrap();
            line_buf.clear();
            while !line_buf.ends_with(b"\r\n") {
                let n = socket.read(&mut buf).await.unwrap();
                assert!(n > 0);
                line_buf.extend_from_slice(&buf[..n]);
            }
            assert_eq!(line_buf, b"s3cr3t!\r\n");

            // Receive delayed startup command and echo confirmation back.
            line_buf.clear();
            while !line_buf.ends_with(b"\r\n") {
                let n = socket.read(&mut buf).await.unwrap();
                assert!(n > 0);
                line_buf.extend_from_slice(&buf[..n]);
            }
            assert_eq!(line_buf, b"show version\r\n");
            socket.write_all(b"GemaOS 1.0\r\n").await.unwrap();

            // Expect updated NAWS frame after client resize.
            let mut naws_buf = Vec::new();
            let expected_naws = [IAC, SB, OPT_NAWS, 0, 100, 0, 35, IAC, SE];
            while !naws_buf
                .windows(expected_naws.len())
                .any(|w| w == expected_naws)
            {
                let n = socket.read(&mut buf).await.unwrap();
                if n == 0 {
                    break;
                }
                naws_buf.extend_from_slice(&buf[..n]);
            }
            assert!(naws_buf
                .windows(expected_naws.len())
                .any(|w| w == expected_naws));
            socket.shutdown().await.unwrap();
        });

        let mut session = TelnetSession::connect(TelnetConfig {
            host: addr.ip().to_string(),
            port: addr.port(),
            username: Some("admin".to_string()),
            password: Some(Zeroizing::new("s3cr3t!".to_string())),
            timeout_seconds: 5,
            startup_command: Some("show version".to_string()),
            size: TermSize::new(80, 24).expect("valid size"),
            channel_capacity: 64,
        })
        .await
        .expect("connect mock telnet");

        let mut out = Vec::new();
        let mut resized = false;
        let mut exit_seen = false;
        while let Some(event) = timeout(Duration::from_secs(5), session.recv_event())
            .await
            .expect("telnet event before timeout")
        {
            match event {
                SessionEvent::Output(bytes) => {
                    out.extend_from_slice(&bytes);
                    if !resized && String::from_utf8_lossy(&out).contains("GemaOS 1.0") {
                        resized = true;
                        session
                            .resize(TermSize::new(100, 35).expect("valid resize"))
                            .expect("send resize");
                    }
                }
                SessionEvent::Exited(_) => {
                    exit_seen = true;
                    break;
                }
                SessionEvent::Error(err) => panic!("unexpected telnet error: {err}"),
                SessionEvent::TitleChanged(_) => {}
            }
        }

        assert!(
            resized,
            "missing echoed output: {}",
            String::from_utf8_lossy(&out)
        );
        assert!(exit_seen);
        server.await.expect("mock telnet server finished");
    }

    #[test]
    fn telnet_config_debug_redacts_password() {
        let cfg = TelnetConfig {
            host: "10.0.0.1".to_string(),
            port: 23,
            username: Some("admin".to_string()),
            password: Some(Zeroizing::new("top-secret-password".to_string())),
            ..TelnetConfig::default()
        };
        let rendered = format!("{cfg:?}");
        assert!(!rendered.contains("top-secret-password"));
        assert!(rendered.contains("[REDACTED]"));
    }
}
