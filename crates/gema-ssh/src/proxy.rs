//! HTTP CONNECT and SOCKS5 (RFC 1928 / RFC 1929) outbound proxy tunneling.

use std::fmt;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use gema_core::credentials::{ResolvedConnection, ResolvedSecrets};
use gema_core::domain::ProxyType;
use gema_core::GemaError;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;
use zeroize::Zeroizing;

const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;
const DEFAULT_HTTP_PROXY_PORT: u16 = 8080;
const DEFAULT_SOCKS5_PROXY_PORT: u16 = 1080;

/// Outbound HTTP CONNECT or SOCKS5 proxy settings for establishing a target TCP stream.
#[derive(Clone)]
pub struct ProxyConfig {
    pub proxy_type: ProxyType,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<Zeroizing<String>>,
    pub timeout_seconds: u32,
}

impl fmt::Debug for ProxyConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProxyConfig")
            .field("proxy_type", &self.proxy_type)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "[REDACTED]"))
            .field("timeout_seconds", &self.timeout_seconds)
            .finish()
    }
}

impl ProxyConfig {
    /// Extracts a validated [`ProxyConfig`] from resolved Vault connection settings, if configured.
    pub fn from_resolved(
        conn: &ResolvedConnection,
        secrets: &ResolvedSecrets,
        timeout_seconds: u32,
    ) -> Option<Self> {
        let proxy_type = conn.proxy_type?;
        let host = conn.proxy_host.as_deref()?.trim();
        if host.is_empty() {
            return None;
        }
        let default_port = match proxy_type {
            ProxyType::Http => DEFAULT_HTTP_PROXY_PORT,
            ProxyType::Socks5 => DEFAULT_SOCKS5_PROXY_PORT,
        };
        Some(Self {
            proxy_type,
            host: host.to_string(),
            port: conn.proxy_port.unwrap_or(default_port),
            username: conn
                .proxy_username
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            password: secrets.proxy_password.clone(),
            timeout_seconds,
        })
    }
}

/// Connected stream tunneled through an HTTP CONNECT or SOCKS5 proxy, preserving any
/// target banner bytes read alongside the proxy handshake response.
pub struct ProxyStream {
    prefix: Vec<u8>,
    pos: usize,
    inner: TcpStream,
}

impl ProxyStream {
    fn new(inner: TcpStream, prefix: Vec<u8>) -> Self {
        Self {
            prefix,
            pos: 0,
            inner,
        }
    }
}

impl AsyncRead for ProxyStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.pos < self.prefix.len() {
            let remaining = &self.prefix[self.pos..];
            let to_copy = remaining.len().min(buf.remaining());
            buf.put_slice(&remaining[..to_copy]);
            self.pos += to_copy;
            if self.pos >= self.prefix.len() {
                self.prefix.clear();
                self.pos = 0;
            }
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for ProxyStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// Connects to `target_host:target_port` via an HTTP CONNECT or SOCKS5 proxy.
pub async fn connect_proxy_stream(
    proxy: &ProxyConfig,
    target_host: &str,
    target_port: u16,
) -> Result<ProxyStream, GemaError> {
    let proxy_host = proxy.host.trim();
    if proxy_host.is_empty() {
        return Err(GemaError::Validation(
            "Proxy host cannot be empty".to_string(),
        ));
    }
    let target_host = target_host.trim();
    if target_host.is_empty() {
        return Err(GemaError::Validation(
            "Target host cannot be empty".to_string(),
        ));
    }

    let fut = connect_proxy_inner(proxy, proxy_host, target_host, target_port);
    if proxy.timeout_seconds > 0 {
        let dur = Duration::from_secs(u64::from(proxy.timeout_seconds));
        tokio::time::timeout(dur, fut)
            .await
            .map_err(|_| GemaError::Ssh("Proxy connection timed out".to_string()))?
    } else {
        fut.await
    }
}

async fn connect_proxy_inner(
    proxy: &ProxyConfig,
    proxy_host: &str,
    target_host: &str,
    target_port: u16,
) -> Result<ProxyStream, GemaError> {
    let mut stream = TcpStream::connect((proxy_host, proxy.port))
        .await
        .map_err(|err| {
            GemaError::Ssh(format!(
                "Failed to connect to proxy {proxy_host}:{}: {err}",
                proxy.port
            ))
        })?;
    let _ = stream.set_nodelay(true);

    match proxy.proxy_type {
        ProxyType::Http => connect_http_proxy(&mut stream, proxy, target_host, target_port).await,
        ProxyType::Socks5 => {
            connect_socks5_proxy(&mut stream, proxy, target_host, target_port).await
        }
    }
    .map(|prefix| ProxyStream::new(stream, prefix))
}

async fn connect_http_proxy(
    stream: &mut TcpStream,
    proxy: &ProxyConfig,
    target_host: &str,
    target_port: u16,
) -> Result<Vec<u8>, GemaError> {
    let authority = if target_host.contains(':') {
        format!("[{target_host}]:{target_port}")
    } else {
        format!("{target_host}:{target_port}")
    };

    let mut request = Zeroizing::new(format!(
        "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n"
    ));
    if let Some(user) = proxy
        .username
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let pass = proxy
            .password
            .as_ref()
            .map(|p| p.as_str())
            .unwrap_or_default();
        let raw_creds = Zeroizing::new(format!("{user}:{pass}"));
        let encoded = Zeroizing::new(BASE64_STANDARD.encode(raw_creds.as_bytes()));
        request.push_str(&format!(
            "Proxy-Authorization: Basic {}\r\n",
            encoded.as_str()
        ));
    }
    request.push_str("\r\n");

    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|err| GemaError::Ssh(format!("HTTP proxy write failed: {err}")))?;
    stream
        .flush()
        .await
        .map_err(|err| GemaError::Ssh(format!("HTTP proxy flush failed: {err}")))?;

    let mut buf = Vec::with_capacity(512);
    let mut chunk = [0u8; 1024];
    let header_end = loop {
        if let Some(idx) = find_double_crlf(&buf) {
            break idx;
        }
        if buf.len() > MAX_HTTP_HEADER_BYTES {
            return Err(GemaError::Ssh(
                "HTTP proxy response headers too large".to_string(),
            ));
        }
        let n = stream
            .read(&mut chunk)
            .await
            .map_err(|err| GemaError::Ssh(format!("HTTP proxy read failed: {err}")))?;
        if n == 0 {
            return Err(GemaError::Ssh(
                "HTTP proxy closed connection before response headers".to_string(),
            ));
        }
        buf.extend_from_slice(&chunk[..n]);
    };

    let header_text = String::from_utf8_lossy(&buf[..header_end]);
    let status_line = header_text.split("\r\n").next().unwrap_or_default();
    if !is_http_200_status(status_line) {
        return Err(GemaError::Ssh(format!(
            "HTTP proxy rejected connection ({})",
            if status_line.is_empty() {
                "invalid response"
            } else {
                status_line
            }
        )));
    }

    Ok(buf[header_end + 4..].to_vec())
}

fn find_double_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn is_http_200_status(status_line: &str) -> bool {
    let mut parts = status_line.split_whitespace();
    let Some(version) = parts.next() else {
        return false;
    };
    let Some(code) = parts.next() else {
        return false;
    };
    (version.eq_ignore_ascii_case("HTTP/1.1") || version.eq_ignore_ascii_case("HTTP/1.0"))
        && code == "200"
}

async fn connect_socks5_proxy(
    stream: &mut TcpStream,
    proxy: &ProxyConfig,
    target_host: &str,
    target_port: u16,
) -> Result<Vec<u8>, GemaError> {
    let user = proxy
        .username
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let greeting: &[u8] = if user.is_some() {
        &[0x05, 0x02, 0x00, 0x02]
    } else {
        &[0x05, 0x01, 0x00]
    };
    stream
        .write_all(greeting)
        .await
        .map_err(|err| GemaError::Ssh(format!("SOCKS5 proxy greeting write failed: {err}")))?;

    let mut method_reply = [0u8; 2];
    stream
        .read_exact(&mut method_reply)
        .await
        .map_err(|err| GemaError::Ssh(format!("SOCKS5 proxy greeting read failed: {err}")))?;

    if method_reply[0] != 0x05 {
        return Err(GemaError::Ssh("Invalid SOCKS5 proxy version".to_string()));
    }

    match method_reply[1] {
        0x00 => {}
        0x02 => {
            let username = user.ok_or_else(|| {
                GemaError::AuthFailed(
                    "SOCKS5 proxy requires username/password authentication".to_string(),
                )
            })?;
            let password = proxy
                .password
                .as_ref()
                .map(|p| p.as_str())
                .unwrap_or_default();
            let u_bytes = username.as_bytes();
            let p_bytes = password.as_bytes();
            if u_bytes.len() > 255 || p_bytes.len() > 255 {
                return Err(GemaError::Validation(
                    "SOCKS5 proxy credentials exceed 255 bytes".to_string(),
                ));
            }
            let mut auth_req =
                Zeroizing::new(Vec::with_capacity(3 + u_bytes.len() + p_bytes.len()));
            auth_req.push(0x01);
            auth_req.push(u_bytes.len() as u8);
            auth_req.extend_from_slice(u_bytes);
            auth_req.push(p_bytes.len() as u8);
            auth_req.extend_from_slice(p_bytes);
            stream
                .write_all(&auth_req)
                .await
                .map_err(|err| GemaError::Ssh(format!("SOCKS5 auth write failed: {err}")))?;

            let mut auth_reply = [0u8; 2];
            stream
                .read_exact(&mut auth_reply)
                .await
                .map_err(|err| GemaError::Ssh(format!("SOCKS5 auth read failed: {err}")))?;
            if auth_reply[1] != 0x00 {
                return Err(GemaError::AuthFailed(
                    "SOCKS5 proxy authentication failed".to_string(),
                ));
            }
        }
        other => {
            return Err(GemaError::Ssh(format!(
                "SOCKS5 proxy offered unsupported authentication method 0x{other:02x}"
            )));
        }
    }

    let host_bytes = target_host.as_bytes();
    if host_bytes.len() > 255 {
        return Err(GemaError::Validation(
            "Target hostname exceeds SOCKS5 255-byte limit".to_string(),
        ));
    }
    let mut req = Vec::with_capacity(7 + host_bytes.len());
    req.extend_from_slice(&[0x05, 0x01, 0x00, 0x03, host_bytes.len() as u8]);
    req.extend_from_slice(host_bytes);
    req.extend_from_slice(&target_port.to_be_bytes());
    stream
        .write_all(&req)
        .await
        .map_err(|err| GemaError::Ssh(format!("SOCKS5 connect write failed: {err}")))?;
    stream
        .flush()
        .await
        .map_err(|err| GemaError::Ssh(format!("SOCKS5 connect flush failed: {err}")))?;

    let mut head = [0u8; 4];
    stream
        .read_exact(&mut head)
        .await
        .map_err(|err| GemaError::Ssh(format!("SOCKS5 connect read failed: {err}")))?;
    if head[0] != 0x05 || head[1] != 0x00 {
        return Err(GemaError::Ssh(format!(
            "SOCKS5 proxy connect failed (reply code {})",
            head[1]
        )));
    }

    match head[3] {
        0x01 => {
            let mut rest = [0u8; 6];
            stream
                .read_exact(&mut rest)
                .await
                .map_err(|err| GemaError::Ssh(format!("SOCKS5 IPv4 bind read failed: {err}")))?;
        }
        0x03 => {
            let mut len = [0u8; 1];
            stream.read_exact(&mut len).await.map_err(|err| {
                GemaError::Ssh(format!("SOCKS5 domain bind len read failed: {err}"))
            })?;
            let mut rest = vec![0u8; usize::from(len[0]) + 2];
            stream
                .read_exact(&mut rest)
                .await
                .map_err(|err| GemaError::Ssh(format!("SOCKS5 domain bind read failed: {err}")))?;
        }
        0x04 => {
            let mut rest = [0u8; 18];
            stream
                .read_exact(&mut rest)
                .await
                .map_err(|err| GemaError::Ssh(format!("SOCKS5 IPv6 bind read failed: {err}")))?;
        }
        atyp => {
            return Err(GemaError::Ssh(format!(
                "Unsupported SOCKS5 address type {atyp}"
            )));
        }
    }

    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn proxy_config_debug_redacts_password() {
        let cfg = ProxyConfig {
            proxy_type: ProxyType::Http,
            host: "proxy.internal".to_string(),
            port: 8080,
            username: Some("alice".to_string()),
            password: Some(Zeroizing::new("secret-proxy-pw".to_string())),
            timeout_seconds: 10,
        };
        let dbg = format!("{cfg:?}");
        assert!(!dbg.contains("secret-proxy-pw"));
        assert!(dbg.contains("[REDACTED]"));
    }

    #[tokio::test]
    async fn http_connect_preserves_early_target_bytes() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 512];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.starts_with("CONNECT db.internal:22 HTTP/1.1\r\n"));
            assert!(req.contains("Proxy-Authorization: Basic "));
            sock.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\nSSH-2.0-EARLY\r\n")
                .await
                .unwrap();
        });

        let cfg = ProxyConfig {
            proxy_type: ProxyType::Http,
            host: addr.ip().to_string(),
            port: addr.port(),
            username: Some("proxyuser".to_string()),
            password: Some(Zeroizing::new("proxypass".to_string())),
            timeout_seconds: 5,
        };

        let mut stream = connect_proxy_stream(&cfg, "db.internal", 22)
            .await
            .expect("HTTP CONNECT should succeed");
        let mut early = [0u8; 15];
        stream.read_exact(&mut early).await.unwrap();
        assert_eq!(&early, b"SSH-2.0-EARLY\r\n");
    }
}
