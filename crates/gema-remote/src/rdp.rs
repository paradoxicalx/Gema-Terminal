//! RDP client session built on IronRDP.
//!
//! Security stance: TLS is always required (no legacy "standard RDP
//! security"), NLA (CredSSP) is on by default, and Kerberos network access is
//! disabled so the session never makes background network calls. The server
//! certificate is never trusted blindly: its SHA-256 fingerprint is handed to a
//! caller-supplied check *before* any credential leaves the machine, so the UI
//! can pin it trust-on-first-use and warn when it changes.

use std::fmt;
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use gema_core::GemaError;
use ironrdp::connector::connection_activation::{
    ConnectionActivationFactory, ConnectionActivationState,
};
use ironrdp::connector::{
    self, ClientConnector, ConnectionResult, Credentials, DesktopSize, ServerName,
};
use ironrdp::core::WriteBuf;
use ironrdp::input::{Database, MouseButton, MousePosition, Operation, Scancode, WheelRotations};
use ironrdp::pdu::gcc::{ConnectionType, KeyboardType};
use ironrdp::pdu::rdp::capability_sets::MajorPlatformType;
use ironrdp::pdu::rdp::client_info::{PerformanceFlags, TimezoneInfo};
use ironrdp::session::image::DecodedImage;
use ironrdp::session::{ActiveStage, ActiveStageBuilder, ActiveStageOutput};
use ironrdp_tokio::{MovableTokioFramed, NetworkClient};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_rustls::rustls;
use zeroize::Zeroizing;

use crate::{framebuffer::Rect, RemoteEvent, RemoteInput};

const STEP_TIMEOUT: Duration = Duration::from_secs(20);
const CHANNEL_CAPACITY: usize = 256;
const WHEEL_UNITS: i16 = 120;

/// Where and how to connect. The password is zeroized on drop and never printed.
#[derive(Clone)]
pub struct RdpConfig {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub domain: Option<String>,
    pub password: Zeroizing<String>,
    /// Initial desktop size to request.
    pub width: u16,
    pub height: u16,
    /// Network Level Authentication (CredSSP). On unless a server cannot do it.
    pub nla: bool,
}

impl fmt::Debug for RdpConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RdpConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("domain", &self.domain)
            .field("password", &"<redacted>")
            .field("size", &(self.width, self.height))
            .field("nla", &self.nla)
            .finish()
    }
}

/// The server's certificate as presented during the TLS handshake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RdpCertificate {
    /// Lowercase hex SHA-256 of the DER certificate, `aa:bb:...` separated.
    pub fingerprint: String,
}

/// Decides whether to continue with this certificate. Called once, after the
/// TLS handshake and before credentials are sent.
pub type CertificateCheck =
    Box<dyn FnOnce(RdpCertificate) -> Pin<Box<dyn Future<Output = bool> + Send>> + Send>;

/// Why an RDP connection could not be established.
#[derive(Debug)]
pub enum RdpConnectError {
    /// The certificate check said no (or the user cancelled).
    CertificateRejected,
    /// The server refused the credentials (NLA/CredSSP failed).
    AuthFailed,
    Other(GemaError),
}

impl fmt::Display for RdpConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CertificateRejected => f.write_str("RDP server certificate was not trusted"),
            Self::AuthFailed => {
                f.write_str("RDP login was refused (check the username and password)")
            }
            Self::Other(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for RdpConnectError {}

impl From<RdpConnectError> for GemaError {
    fn from(err: RdpConnectError) -> Self {
        match err {
            RdpConnectError::Other(err) => err,
            other => GemaError::Protocol(other.to_string()),
        }
    }
}

fn other(msg: impl fmt::Display) -> RdpConnectError {
    RdpConnectError::Other(GemaError::Protocol(format!("RDP error: {msg}")))
}

/// Formats a SHA-256 digest as `aa:bb:cc:...`.
pub fn fingerprint_of(der: &[u8]) -> String {
    let digest = Sha256::digest(der);
    let mut out = String::with_capacity(digest.len() * 3);
    for (i, byte) in digest.iter().enumerate() {
        if i > 0 {
            out.push(':');
        }
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// A running RDP connection: events out, input in.
pub struct RdpSession {
    events: mpsc::Receiver<RemoteEvent>,
    input: mpsc::Sender<RemoteInput>,
    task: JoinHandle<()>,
}

impl RdpSession {
    /// Connects over TCP.
    pub async fn connect_tcp(
        config: &RdpConfig,
        check: CertificateCheck,
    ) -> Result<Self, RdpConnectError> {
        if config.host.trim().is_empty() || config.username.trim().is_empty() {
            return Err(RdpConnectError::Other(GemaError::Validation(
                "RDP host and username are required".to_string(),
            )));
        }
        let stream = tokio::time::timeout(
            STEP_TIMEOUT,
            TcpStream::connect((config.host.as_str(), config.port)),
        )
        .await
        .map_err(|_| {
            other(format!(
                "connection to {}:{} timed out",
                config.host, config.port
            ))
        })?
        .map_err(|e| other(format!("could not connect: {e}")))?;
        let _ = stream.set_nodelay(true);
        Self::connect_stream(stream, config, check).await
    }

    /// Connects over an already-open stream (a TCP socket or an SSH channel).
    pub async fn connect_stream<S>(
        stream: S,
        config: &RdpConfig,
        check: CertificateCheck,
    ) -> Result<Self, RdpConnectError>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        // IronRDP's connect futures are not provably `Send` once they are
        // generic over the stream, which would stop callers from spawning
        // them. Driving them with `block_on` on a blocking thread sidesteps
        // that without changing behaviour.
        let handle = tokio::runtime::Handle::current();
        let config = config.clone();
        let (result, framed) =
            tokio::task::spawn_blocking(move || handle.block_on(establish(stream, &config, check)))
                .await
                .map_err(|err| other(format!("connection task failed: {err}")))??;
        let (events_tx, events) = mpsc::channel(CHANNEL_CAPACITY);
        let (input, input_rx) = mpsc::channel(CHANNEL_CAPACITY);
        let task = tokio::spawn(run(result, framed, events_tx, input_rx));
        Ok(Self {
            events,
            input,
            task,
        })
    }

    /// Next event from the server; `None` once the session task has ended.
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
            .map_err(|_| GemaError::Protocol("RDP session closed".to_string()))
    }

    pub fn close(&self) {
        self.task.abort();
    }
}

impl Drop for RdpSession {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Kerberos would need to reach a KDC over the network; that is never done.
struct NoNetwork;

impl NetworkClient for NoNetwork {
    async fn send(
        &mut self,
        _request: &ironrdp::connector::sspi::generator::NetworkRequest,
    ) -> connector::ConnectorResult<Vec<u8>> {
        Err(connector::general_err!(
            "network authentication (Kerberos) is disabled"
        ))
    }
}

async fn step<T, E: fmt::Display>(
    what: &str,
    fut: impl Future<Output = Result<T, E>>,
) -> Result<T, RdpConnectError> {
    match tokio::time::timeout(STEP_TIMEOUT, fut).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(err)) => Err(other(format!("{what}: {err}"))),
        Err(_) => Err(other(format!("{what} timed out"))),
    }
}

type Tls<S> = tokio_rustls::client::TlsStream<S>;

/// Accepts any certificate chain, because RDP servers are normally self-signed
/// and trust is pinned by fingerprint instead, but still verifies the handshake
/// signature. Without that, anyone could replay a server's public certificate
/// and pass the pin check.
#[derive(Debug)]
struct PinnedByCaller(rustls::crypto::WebPkiSupportedAlgorithms);

impl rustls::client::danger::ServerCertVerifier for PinnedByCaller {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.supported_schemes()
    }
}

async fn tls_handshake<S>(stream: S, host: &str) -> std::io::Result<Tls<S>>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    #[allow(deprecated)] // `ring` matches the rest of the workspace.
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = PinnedByCaller(provider.signature_verification_algorithms);
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(std::io::Error::other)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    // CredSSP binds to this exact handshake, so sessions are never resumed.
    config.resumption = rustls::client::Resumption::disabled();
    let name =
        rustls::pki_types::ServerName::try_from(host.to_owned()).map_err(std::io::Error::other)?;
    tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect(name, stream)
        .await
}

async fn establish<S>(
    stream: S,
    config: &RdpConfig,
    check: CertificateCheck,
) -> Result<(ConnectionResult, MovableTokioFramed<Tls<S>>), RdpConnectError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let mut framed = MovableTokioFramed::new(stream);
    let mut connector =
        ClientConnector::new(build_config(config), SocketAddr::from(([0, 0, 0, 0], 0)));
    let negotiation = async {
        ironrdp_tokio::connect_begin(&mut framed, &mut connector)
            .await
            .map_err(|err| match err.kind() {
                connector::ConnectorErrorKind::Negotiation(_)
                | connector::ConnectorErrorKind::Reason(_)
                    if config.nla =>
                {
                    NO_NLA.to_string()
                }
                _ => err.to_string(),
            })
    };
    let should_upgrade = step("negotiation", negotiation).await?;
    let stream = framed.into_inner_no_leftover();

    // Trust in the certificate is decided by the caller's pin just below, but
    // the handshake already proves the server holds the matching private key.
    let tls = step("TLS handshake", tls_handshake(stream, &config.host)).await?;
    let der = tls
        .get_ref()
        .1
        .peer_certificates()
        .and_then(|certs| certs.first())
        .map(|c| c.as_ref().to_vec())
        .ok_or_else(|| other("the server presented no certificate"))?;
    let certificate = RdpCertificate {
        fingerprint: fingerprint_of(&der),
    };
    if !check(certificate).await {
        return Err(RdpConnectError::CertificateRejected);
    }
    let cert = <x509_cert::Certificate as x509_cert::der::Decode>::from_der(&der)
        .map_err(|e| other(format!("invalid server certificate: {e}")))?;
    let server_public_key = ironrdp_tls::extract_tls_server_public_key(&cert)
        .ok_or_else(|| other("the server certificate has no public key"))?
        .to_owned();

    let upgraded = ironrdp_tokio::mark_as_upgraded(should_upgrade, &mut connector);
    let mut framed = MovableTokioFramed::new(tls);
    let finalize = tokio::time::timeout(
        STEP_TIMEOUT,
        ironrdp_tokio::connect_finalize(
            upgraded,
            connector,
            &mut framed,
            &mut NoNetwork,
            ServerName::new(config.host.clone()),
            server_public_key,
            None,
        ),
    )
    .await
    .map_err(|_| other("authentication timed out"))?;
    let outcome = match finalize {
        Ok(outcome) => outcome,
        Err(err) if matches!(err.kind(), connector::ConnectorErrorKind::Credssp(_)) => {
            return Err(RdpConnectError::AuthFailed);
        }
        Err(err) => return Err(other(format!("authentication: {err}"))),
    };
    let result = outcome
        .into_connected()
        .map_err(|e| other(format!("{e}")))?;
    Ok((result, framed))
}

#[expect(
    deprecated,
    reason = "a `Config` literal must name every field, including the deprecated one"
)]
fn build_config(config: &RdpConfig) -> connector::Config {
    connector::Config {
        credentials: Credentials::UsernamePassword {
            username: config.username.clone(),
            password: config.password.to_string(),
        },
        domain: config.domain.clone(),
        // With NLA on, plain TLS is not even offered: a server could otherwise pick
        // it and receive the password itself. NLA always runs inside TLS as well.
        enable_tls: !config.nla,
        enable_credssp: config.nla,
        enable_standard_rdp_security: false,
        keyboard_type: KeyboardType::IBM_ENHANCED,
        keyboard_subtype: 0,
        keyboard_layout: 0,
        keyboard_functional_keys_count: 12,
        connection_type: ConnectionType::Lan,
        ime_file_name: String::new(),
        dig_product_id: String::new(),
        desktop_size: DesktopSize {
            width: config.width.max(200),
            height: config.height.max(200),
        },
        monitor_layout: None,
        bitmap: None,
        client_build: 0,
        client_name: "gema".to_owned(),
        client_dir: "C:\\Windows\\System32\\mstscax.dll".to_owned(),
        platform: MajorPlatformType::UNIX,
        // The cursor is composited into the framebuffer so it is visible.
        enable_server_pointer: true,
        request_data: None,
        autologon: false,
        enable_audio_playback: false,
        enable_audio_capture: false,
        redirect_multiple_audio_devices: false,
        audio_playback_mode: None,
        // FreeRDP-based servers mix compressed and plain fragments in one update,
        // which IronRDP rejects by ending the session. Bitmaps are compressed anyway.
        compression_type: None,
        pointer_software_rendering: true,
        multitransport_flags: None,
        support_dyn_vc_gfx_protocol: false,
        rdp_version: ironrdp::pdu::gcc::RdpVersion::V5_PLUS,
        performance_flags: PerformanceFlags::default(),
        desktop_scale_factor: 0,
        desktop_physical_size: None,
        desktop_orientation: None,
        device_scale_factor: None,
        monitor_extended_layout: None,
        relative_mouse_input: false,
        hardware_id: None,
        license_cache: None,
        timezone_info: TimezoneInfo::default(),
        dynamic_time_zone: None,
        alternate_shell: String::new(),
        work_dir: String::new(),
        remote_application_mode: false,
        rail_support_level: ironrdp::pdu::rdp::capability_sets::RailSupportLevel::empty(),
    }
}

/// Copies `rect` out of the decoded image as tightly packed RGBA.
fn extract_rect(
    image: &DecodedImage,
    rect: &ironrdp::pdu::geometry::InclusiveRectangle,
) -> Option<(Rect, Vec<u8>)> {
    let (iw, ih) = (image.width(), image.height());
    let left = rect.left.min(iw.saturating_sub(1));
    let top = rect.top.min(ih.saturating_sub(1));
    let right = rect.right.min(iw.saturating_sub(1));
    let bottom = rect.bottom.min(ih.saturating_sub(1));
    if right < left || bottom < top {
        return None;
    }
    let (w, h) = (right - left + 1, bottom - top + 1);
    let bpp = image.bytes_per_pixel();
    let stride = image.stride();
    let data = image.data();
    let row_len = usize::from(w) * bpp;
    let mut rgba = Vec::with_capacity(row_len * usize::from(h));
    for row in 0..usize::from(h) {
        let start = (usize::from(top) + row) * stride + usize::from(left) * bpp;
        rgba.extend_from_slice(data.get(start..start + row_len)?);
    }
    Some((
        Rect {
            x: left,
            y: top,
            width: w,
            height: h,
        },
        rgba,
    ))
}

async fn run<S>(
    result: ConnectionResult,
    mut framed: MovableTokioFramed<Tls<S>>,
    events: mpsc::Sender<RemoteEvent>,
    mut input: mpsc::Receiver<RemoteInput>,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (width, height) = (result.desktop_size.width, result.desktop_size.height);
    let mut image = match new_image(result.desktop_size) {
        Ok(image) => image,
        Err(reason) => {
            let _ = events.send(RemoteEvent::Disconnected(Some(reason))).await;
            return;
        }
    };
    let activation = result.activation_factory;
    let mut stage: ActiveStage = ActiveStageBuilder {
        static_channels: result.static_channels,
        user_channel_id: result.user_channel_id,
        io_channel_id: result.io_channel_id,
        message_channel_id: result.message_channel_id,
        share_id: result.share_id,
        compression_type: result.compression_type,
        enable_server_pointer: result.enable_server_pointer,
        pointer_software_rendering: result.pointer_software_rendering,
    }
    .build();
    let mut keys = Database::new();
    let mut pointer = PointerState::default();

    if events
        .send(RemoteEvent::Resize { width, height })
        .await
        .is_err()
    {
        return;
    }

    let reason = loop {
        tokio::select! {
            read = framed.read_pdu() => {
                let (action, payload) = match read {
                    Ok(frame) => frame,
                    Err(err) => break Some(lost_reason(&err)),
                };
                let outputs = match stage.process(&mut image, action, &payload, framed.last_read_at()) {
                    Ok(outputs) => outputs,
                    Err(err) => break Some(format!("protocol error: {err}")),
                };
                match handle_outputs(outputs, &mut framed, &image, &events).await {
                    Flow::Continue => {}
                    Flow::Reactivate => {
                        match reactivate(&activation, &mut framed, &mut stage).await {
                            Ok(size) => {
                                image = match new_image(size) {
                                    Ok(image) => image,
                                    Err(reason) => break Some(reason),
                                };
                                let resize = RemoteEvent::Resize {
                                    width: size.width,
                                    height: size.height,
                                };
                                if events.send(resize).await.is_err() {
                                    return;
                                }
                            }
                            Err(reason) => break Some(reason),
                        }
                    }
                    Flow::End(reason) => break reason,
                }
            }
            maybe = input.recv() => {
                let Some(msg) = maybe else { break None };
                let operations = match msg {
                    RemoteInput::Key { keysym, down } => key_operations(keysym, down),
                    RemoteInput::Pointer { x, y, buttons } => pointer.operations(x, y, buttons),
                    // Not supported over RDP yet.
                    RemoteInput::Clipboard(_) | RemoteInput::Resize { .. } | RemoteInput::Refresh => Vec::new(),
                };
                if operations.is_empty() {
                    continue;
                }
                let fast_path = keys.apply(operations);
                match stage.process_fastpath_input(&mut image, &fast_path) {
                    Ok(outputs) => match handle_outputs(outputs, &mut framed, &image, &events).await {
                        // Only the server's own PDUs can start a reactivation.
                        Flow::Continue | Flow::Reactivate => {}
                        Flow::End(reason) => break reason,
                    },
                    Err(err) => break Some(format!("input error: {err}")),
                }
            }
        }
    };
    let _ = events.send(RemoteEvent::Disconnected(reason)).await;
}

/// What to tell the user when the connection breaks. A server that just goes
/// away skips the TLS goodbye, which the library reports in developer terms.
fn lost_reason(err: &std::io::Error) -> String {
    match err.kind() {
        std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset => {
            "the server closed the connection".to_string()
        }
        _ => format!("connection lost: {err}"),
    }
}

enum Flow {
    Continue,
    /// The server deactivated the session and expects the client to run the
    /// capability exchange again (at logon, or when the desktop is resized).
    Reactivate,
    End(Option<String>),
}

/// Runs the Deactivation-Reactivation Sequence and returns the desktop size the
/// server settled on.
async fn reactivate<S>(
    activation: &ConnectionActivationFactory,
    framed: &mut MovableTokioFramed<Tls<S>>,
    stage: &mut ActiveStage,
) -> Result<DesktopSize, String>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let mut sequence = activation.create();
    let mut buf = WriteBuf::new();
    let deadline = tokio::time::Instant::now() + STEP_TIMEOUT;
    loop {
        let step = ironrdp_tokio::single_sequence_step(framed, &mut sequence, &mut buf);
        tokio::time::timeout_at(deadline, step)
            .await
            .map_err(|_| "the server did not finish restarting the session".to_string())?
            .map_err(|err| format!("session restart failed: {err}"))?;
        match sequence.connection_activation_state() {
            ConnectionActivationState::Finalized {
                desktop_size,
                share_id,
                enable_server_pointer,
                pointer_software_rendering,
                static_channel_chunk_size,
                ..
            } => {
                return if stage.reactivate(
                    sequence.io_channel_id(),
                    sequence.user_channel_id(),
                    share_id,
                    enable_server_pointer,
                    pointer_software_rendering,
                    static_channel_chunk_size,
                ) {
                    Ok(desktop_size)
                } else {
                    Err("the server sent an invalid channel size".to_string())
                };
            }
            ConnectionActivationState::Redirected { .. } => return Err(REDIRECTED.to_string()),
            _ => {}
        }
    }
}

const NO_NLA: &str = "the server did not accept Network Level Authentication. If you trust \
    this server, turn it off in the settings of this connection";

/// Allocates the picture for a size chosen by the server.
fn new_image(size: DesktopSize) -> Result<DecodedImage, String> {
    let DesktopSize { width, height } = size;
    if !crate::framebuffer::size_allowed(width, height) {
        return Err(format!(
            "the server asked for an unsupported screen size ({width}x{height})"
        ));
    }
    Ok(DecodedImage::new(
        ironrdp::graphics::image_processing::PixelFormat::RgbA32,
        width,
        height,
    ))
}

const REDIRECTED: &str =
    "the server redirected this session to another machine, which is not supported";

async fn handle_outputs<S>(
    outputs: Vec<ActiveStageOutput>,
    framed: &mut MovableTokioFramed<Tls<S>>,
    image: &DecodedImage,
    events: &mpsc::Sender<RemoteEvent>,
) -> Flow
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    use ironrdp_tokio::FramedWrite as _;
    for output in outputs {
        match output {
            ActiveStageOutput::ResponseFrame(frame) => {
                if let Err(err) = framed.write_all(&frame).await {
                    return Flow::End(Some(format!("write failed: {err}")));
                }
            }
            ActiveStageOutput::GraphicsUpdate(rect) => {
                if let Some((rect, rgba)) = extract_rect(image, &rect) {
                    if events
                        .send(RemoteEvent::Frame { rect, rgba })
                        .await
                        .is_err()
                    {
                        return Flow::End(None);
                    }
                }
            }
            ActiveStageOutput::Terminate(_) => return Flow::End(None),
            ActiveStageOutput::DeactivateAll => return Flow::Reactivate,
            ActiveStageOutput::ServerRedirection(_) => {
                return Flow::End(Some(REDIRECTED.to_string()));
            }
            _ => {}
        }
    }
    Flow::Continue
}

/// Turns RFB-style pointer state (position + button mask) into RDP operations.
#[derive(Default)]
struct PointerState {
    buttons: u8,
    pos: Option<(u16, u16)>,
}

impl PointerState {
    fn operations(&mut self, x: u16, y: u16, buttons: u8) -> Vec<Operation> {
        let mut ops = Vec::new();
        if self.pos != Some((x, y)) {
            self.pos = Some((x, y));
            ops.push(Operation::MouseMove(MousePosition { x, y }));
        }
        for (bit, button) in [
            (0x01, MouseButton::Left),
            (0x02, MouseButton::Middle),
            (0x04, MouseButton::Right),
        ] {
            match (self.buttons & bit != 0, buttons & bit != 0) {
                (false, true) => ops.push(Operation::MouseButtonPressed(button)),
                (true, false) => ops.push(Operation::MouseButtonReleased(button)),
                _ => {}
            }
        }
        // Wheel "buttons" only count when they go down.
        for (bit, units) in [(0x08, WHEEL_UNITS), (0x10, -WHEEL_UNITS)] {
            if self.buttons & bit == 0 && buttons & bit != 0 {
                ops.push(Operation::WheelRotations(WheelRotations {
                    is_vertical: true,
                    rotation_units: units,
                }));
            }
        }
        self.buttons = buttons;
        ops
    }
}

/// Key press/release as RDP operations: a scancode for keys that have one on a
/// US layout (so shortcuts like Ctrl+C work), a Unicode event for the rest.
fn key_operations(keysym: u32, down: bool) -> Vec<Operation> {
    if let Some(code) = scancode_for_keysym(keysym) {
        return vec![if down {
            Operation::KeyPressed(code)
        } else {
            Operation::KeyReleased(code)
        }];
    }
    let ch = if keysym >= 0x0100_0000 {
        char::from_u32(keysym - 0x0100_0000)
    } else if (0x20..=0x7e).contains(&keysym) || (0xa0..=0xff).contains(&keysym) {
        char::from_u32(keysym)
    } else {
        None
    };
    match ch {
        Some(c) => vec![if down {
            Operation::UnicodeKeyPressed(c)
        } else {
            Operation::UnicodeKeyReleased(c)
        }],
        None => Vec::new(),
    }
}

/// US-layout scancode (set 1) for an X11 keysym.
pub fn scancode_for_keysym(keysym: u32) -> Option<Scancode> {
    let plain = |code: u8| Some(Scancode::from_u8(false, code));
    let ext = |code: u8| Some(Scancode::from_u8(true, code));
    match keysym {
        // Letters (either case: Shift arrives as its own key event).
        0x61..=0x7a => plain(
            [
                0x1e, 0x30, 0x2e, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31,
                0x18, 0x19, 0x10, 0x13, 0x1f, 0x14, 0x16, 0x2f, 0x11, 0x2d, 0x15, 0x2c,
            ][(keysym - 0x61) as usize],
        ),
        0x41..=0x5a => scancode_for_keysym(keysym + 0x20),
        0x31..=0x39 => plain(0x02 + (keysym - 0x31) as u8),
        0x30 => plain(0x0b),
        // Shifted digits.
        0x21 => plain(0x02),
        0x40 => plain(0x03),
        0x23 => plain(0x04),
        0x24 => plain(0x05),
        0x25 => plain(0x06),
        0x5e => plain(0x07),
        0x26 => plain(0x08),
        0x2a => plain(0x09),
        0x28 => plain(0x0a),
        0x29 => plain(0x0b),
        // Punctuation, unshifted then shifted.
        0x2d | 0x5f => plain(0x0c),
        0x3d | 0x2b => plain(0x0d),
        0x5b | 0x7b => plain(0x1a),
        0x5d | 0x7d => plain(0x1b),
        0x5c | 0x7c => plain(0x2b),
        0x3b | 0x3a => plain(0x27),
        0x27 | 0x22 => plain(0x28),
        0x60 | 0x7e => plain(0x29),
        0x2c | 0x3c => plain(0x33),
        0x2e | 0x3e => plain(0x34),
        0x2f | 0x3f => plain(0x35),
        0x20 => plain(0x39),
        // Editing and navigation.
        0xff0d => plain(0x1c),
        0xff1b => plain(0x01),
        0xff08 => plain(0x0e),
        0xff09 => plain(0x0f),
        0xffff => ext(0x53),
        0xff63 => ext(0x52),
        0xff50 => ext(0x47),
        0xff57 => ext(0x4f),
        0xff55 => ext(0x49),
        0xff56 => ext(0x51),
        0xff51 => ext(0x4b),
        0xff52 => ext(0x48),
        0xff53 => ext(0x4d),
        0xff54 => ext(0x50),
        // Function keys.
        0xffbe..=0xffc7 => plain(0x3b + (keysym - 0xffbe) as u8),
        0xffc8 => plain(0x57),
        0xffc9 => plain(0x58),
        // Modifiers and locks.
        0xffe1 => plain(0x2a),
        0xffe2 => plain(0x36),
        0xffe3 => plain(0x1d),
        0xffe4 => ext(0x1d),
        0xffe9 => plain(0x38),
        0xffea => ext(0x38),
        0xffeb => ext(0x5b),
        0xffec => ext(0x5c),
        0xffe5 => plain(0x3a),
        0xff7f => plain(0x45),
        0xff14 => plain(0x46),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(ks: u32) -> Option<(bool, u8)> {
        scancode_for_keysym(ks).map(|s| s.as_u8())
    }

    #[test]
    fn bulk_compression_stays_off_because_freerdp_servers_break_it() {
        let config = RdpConfig {
            host: "h".into(),
            port: 3389,
            username: "u".into(),
            domain: None,
            password: Zeroizing::new(String::new()),
            width: 800,
            height: 600,
            nla: true,
        };
        assert!(build_config(&config).compression_type.is_none());
    }

    #[test]
    fn a_vanished_server_is_reported_in_plain_words() {
        use std::io::{Error, ErrorKind};
        let eof = Error::new(ErrorKind::UnexpectedEof, "peer sent no close_notify");
        assert_eq!(lost_reason(&eof), "the server closed the connection");
        let other = Error::new(ErrorKind::TimedOut, "timed out");
        assert_eq!(lost_reason(&other), "connection lost: timed out");
    }

    #[test]
    fn letters_digits_and_navigation_map_to_us_scancodes() {
        assert_eq!(code(0x61), Some((false, 0x1e))); // a
        assert_eq!(code(0x41), Some((false, 0x1e))); // A (shift is its own key)
        assert_eq!(code(0x7a), Some((false, 0x2c))); // z
        assert_eq!(code(0x31), Some((false, 0x02))); // 1
        assert_eq!(code(0x30), Some((false, 0x0b))); // 0
        assert_eq!(code(0xff0d), Some((false, 0x1c))); // Return
        assert_eq!(code(0xff51), Some((true, 0x4b))); // Left
        assert_eq!(code(0xffbe), Some((false, 0x3b))); // F1
        assert_eq!(code(0xffc9), Some((false, 0x58))); // F12
        assert_eq!(code(0xffe3), Some((false, 0x1d))); // Control_L
        assert_eq!(code(0xffe4), Some((true, 0x1d))); // Control_R
        assert_eq!(code(0xffeb), Some((true, 0x5b))); // Super_L
        assert_eq!(code(0xe9), None); // é has no US scancode
    }

    #[test]
    fn keys_without_a_scancode_fall_back_to_unicode() {
        assert!(matches!(
            key_operations(0xe9, true).as_slice(),
            [Operation::UnicodeKeyPressed('é')]
        ));
        assert!(matches!(
            key_operations(0x0100_20ac, false).as_slice(),
            [Operation::UnicodeKeyReleased('€')]
        ));
        assert!(key_operations(0xfe03, true).is_empty()); // ISO_Level3_Shift: nothing to send
        assert!(matches!(
            key_operations(0x61, true).as_slice(),
            [Operation::KeyPressed(_)]
        ));
    }

    #[test]
    fn pointer_state_turns_masks_into_moves_buttons_and_wheel() {
        let mut p = PointerState::default();
        let ops = p.operations(10, 20, 0);
        assert!(matches!(ops.as_slice(), [Operation::MouseMove(m)] if (m.x, m.y) == (10, 20)));
        // Same spot, nothing changed: nothing to send.
        assert!(p.operations(10, 20, 0).is_empty());
        let ops = p.operations(10, 20, 0x01);
        assert!(matches!(
            ops.as_slice(),
            [Operation::MouseButtonPressed(MouseButton::Left)]
        ));
        let ops = p.operations(11, 20, 0x05);
        assert_eq!(ops.len(), 2); // move + right pressed (left still down)
        assert!(matches!(
            ops[1],
            Operation::MouseButtonPressed(MouseButton::Right)
        ));
        let ops = p.operations(11, 20, 0);
        assert_eq!(ops.len(), 2); // both released
                                  // A wheel tick fires on press only.
        let ops = p.operations(11, 20, 0x08);
        assert!(matches!(
            ops.as_slice(),
            [Operation::WheelRotations(w)] if w.is_vertical && w.rotation_units == 120
        ));
        assert!(p.operations(11, 20, 0x08).is_empty());
        let ops = p.operations(11, 20, 0x10);
        assert!(matches!(
            ops.as_slice(),
            [Operation::WheelRotations(w)] if w.rotation_units == -120
        ));
    }

    #[test]
    fn fingerprint_is_colon_separated_lowercase_sha256() {
        let fp = fingerprint_of(b"abc");
        assert_eq!(
            fp,
            "ba:78:16:bf:8f:01:cf:ea:41:41:40:de:5d:ae:22:23:b0:03:61:a3:96:17:7a:9c:b4:10:ff:61:f2:00:15:ad"
        );
    }

    #[test]
    fn desktop_sizes_beyond_the_limits_are_refused_before_allocating() {
        let ok = |width, height| new_image(DesktopSize { width, height }).is_ok();
        assert!(ok(1920, 1080));
        assert!(ok(3840, 2160));
        for (w, h) in [
            (0, 600),
            (800, 0),
            (65535, 65535),
            (8193, 100),
            (8192, 8192),
        ] {
            assert!(!ok(w, h), "{w}x{h}");
        }
    }

    #[test]
    fn config_debug_never_shows_the_password() {
        let cfg = RdpConfig {
            host: "h".into(),
            port: 3389,
            username: "u".into(),
            domain: None,
            password: Zeroizing::new("hunter2".into()),
            width: 800,
            height: 600,
            nla: true,
        };
        assert!(!format!("{cfg:?}").contains("hunter2"));
    }
}
