//! Client REST + WebSocket relay helpers for Live Terminal Session Sharing.

use std::fmt;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use gema_core::GemaError;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use zeroize::Zeroizing;

use crate::client::normalize_server_url;
use crate::ws::percent_encode_query_component;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShareAccessMode {
    ViewOnly,
    Interactive,
}

impl ShareAccessMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ViewOnly => "view_only",
            Self::Interactive => "interactive",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::ViewOnly => "View-Only",
            Self::Interactive => "Interactive",
        }
    }

    pub fn toggled(self) -> Self {
        match self {
            Self::ViewOnly => Self::Interactive,
            Self::Interactive => Self::ViewOnly,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateShareRequest {
    pub title: String,
    pub cols: u16,
    pub rows: u16,
    pub mode: ShareAccessMode,
    pub ttl_minutes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub passcode: Option<String>,
}

#[derive(Clone)]
pub struct CreatedShare {
    pub share_id: String,
    pub public_url: String,
    pub host_token: Zeroizing<String>,
    pub mode: ShareAccessMode,
    pub expires_at: String,
}

impl fmt::Debug for CreatedShare {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CreatedShare")
            .field("share_id", &self.share_id)
            .field("public_url", &self.public_url)
            .field("host_token", &"[REDACTED]")
            .field("mode", &self.mode)
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

#[derive(Debug, Clone)]
pub enum ShareHostOutbound {
    Output(Vec<u8>),
    Resize { cols: u16, rows: u16 },
    SetMode(ShareAccessMode),
    Stop,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShareHostInbound {
    ViewerInput(Vec<u8>),
    ViewerCount(usize),
    ModeChanged(ShareAccessMode),
    Ended(String),
    Error(String),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateShareApiResp {
    share_id: String,
    public_path: String,
    host_token: String,
    mode: ShareAccessMode,
    expires_at: String,
}

#[derive(Deserialize)]
struct UpdateShareApiResp {
    mode: ShareAccessMode,
}

fn build_http_client() -> Result<reqwest::Client, GemaError> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| GemaError::Protocol(format!("Failed to build HTTP client: {e}")))
}

fn extract_api_error(status: reqwest::StatusCode, raw: &str) -> GemaError {
    #[derive(Deserialize)]
    struct ErrBody {
        error: Option<String>,
    }
    if let Ok(parsed) = serde_json::from_str::<ErrBody>(raw) {
        if let Some(msg) = parsed.error {
            return GemaError::Protocol(format!("{status}: {msg}"));
        }
    }
    GemaError::Protocol(format!("Server returned {status}"))
}

fn validate_share_id(share_id: &str) -> Result<&str, GemaError> {
    let sid = share_id.trim();
    if sid.is_empty()
        || !sid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(GemaError::Validation("Invalid terminal share ID".into()));
    }
    Ok(sid)
}

/// Registers a new live terminal share room on `gema-server`.
pub async fn create_terminal_share(
    server_url: &str,
    bearer_token: &str,
    req: &CreateShareRequest,
) -> Result<CreatedShare, GemaError> {
    let base = normalize_server_url(server_url)?;
    let token = bearer_token.trim();
    if token.is_empty() {
        return Err(GemaError::Validation(
            "Sign in to your Gema Team Server first".into(),
        ));
    }

    let http = build_http_client()?;
    let url = format!("{base}/api/v1/shares");
    let resp = http
        .post(&url)
        .bearer_auth(token)
        .json(req)
        .send()
        .await
        .map_err(|e| GemaError::Protocol(format!("Share request failed: {e}")))?;

    let status = resp.status();
    let raw = resp
        .text()
        .await
        .map_err(|e| GemaError::Protocol(format!("Failed reading share response: {e}")))?;
    if !status.is_success() {
        return Err(extract_api_error(status, &raw));
    }

    let parsed: CreateShareApiResp = serde_json::from_str(&raw)
        .map_err(|e| GemaError::Protocol(format!("Invalid share JSON: {e}")))?;
    let public_url = format!("{base}/{}", parsed.public_path.trim_start_matches('/'));
    Ok(CreatedShare {
        share_id: parsed.share_id,
        public_url,
        host_token: Zeroizing::new(parsed.host_token),
        mode: parsed.mode,
        expires_at: parsed.expires_at,
    })
}

/// Toggles or updates access permissions (`view_only` vs `interactive`) live.
pub async fn update_terminal_share_mode(
    server_url: &str,
    bearer_token: &str,
    share_id: &str,
    mode: ShareAccessMode,
) -> Result<ShareAccessMode, GemaError> {
    let base = normalize_server_url(server_url)?;
    let sid = validate_share_id(share_id)?;
    let http = build_http_client()?;
    let url = format!("{base}/api/v1/shares/{sid}");
    let resp = http
        .patch(&url)
        .bearer_auth(bearer_token.trim())
        .json(&serde_json::json!({ "mode": mode.as_str() }))
        .send()
        .await
        .map_err(|e| GemaError::Protocol(format!("Share mode update failed: {e}")))?;

    let status = resp.status();
    let raw = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(extract_api_error(status, &raw));
    }
    let parsed: UpdateShareApiResp = serde_json::from_str(&raw)
        .map_err(|e| GemaError::Protocol(format!("Invalid mode JSON: {e}")))?;
    Ok(parsed.mode)
}

/// Immediately revokes an active live terminal share room.
pub async fn stop_terminal_share(
    server_url: &str,
    bearer_token: &str,
    share_id: &str,
) -> Result<(), GemaError> {
    let base = normalize_server_url(server_url)?;
    let sid = validate_share_id(share_id)?;
    let http = build_http_client()?;
    let url = format!("{base}/api/v1/shares/{sid}");
    let resp = http
        .delete(&url)
        .bearer_auth(bearer_token.trim())
        .send()
        .await
        .map_err(|e| GemaError::Protocol(format!("Stop share failed: {e}")))?;
    let status = resp.status();
    if status.is_success() || status == reqwest::StatusCode::NOT_FOUND {
        return Ok(());
    }
    let raw = resp.text().await.unwrap_or_default();
    Err(extract_api_error(status, &raw))
}

/// Runs the bidirectional WebSocket relay on the host desktop app for one active share.
pub async fn run_share_host_session(
    server_url: String,
    share_id: String,
    host_token: Zeroizing<String>,
    mut out_rx: mpsc::UnboundedReceiver<ShareHostOutbound>,
    in_tx: mpsc::UnboundedSender<ShareHostInbound>,
) {
    let Ok(base) = normalize_server_url(&server_url) else {
        let _ = in_tx.send(ShareHostInbound::Error("Invalid share server URL".into()));
        return;
    };
    let Ok(sid) = validate_share_id(&share_id) else {
        let _ = in_tx.send(ShareHostInbound::Error("Invalid share ID".into()));
        return;
    };
    let ws_base = if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        let _ = in_tx.send(ShareHostInbound::Error(
            "Unsupported server URL scheme".into(),
        ));
        return;
    };

    let encoded_tok = percent_encode_query_component(host_token.trim());
    let ws_url = Zeroizing::new(format!(
        "{ws_base}/api/v1/shares/{sid}/ws/host?token={}",
        encoded_tok.as_str()
    ));

    let connect_res = connect_async(ws_url.as_str()).await;
    drop(ws_url);
    let mut ws_stream = match connect_res {
        Ok((stream, _)) => stream,
        Err(err) => {
            let _ = in_tx.send(ShareHostInbound::Ended(format!(
                "Share relay connection failed: {err}"
            )));
            return;
        }
    };

    #[derive(Deserialize)]
    struct ServerHostMsg {
        #[serde(rename = "type")]
        kind: String,
        data: Option<String>,
        count: Option<usize>,
        mode: Option<ShareAccessMode>,
        reason: Option<String>,
    }

    loop {
        tokio::select! {
            out_opt = out_rx.recv() => {
                match out_opt {
                    Some(ShareHostOutbound::Output(bytes)) => {
                        if !bytes.is_empty() {
                            let msg = serde_json::json!({
                                "type": "output",
                                "data": STANDARD.encode(&bytes),
                            });
                            if ws_stream.send(WsMessage::Text(msg.to_string().into())).await.is_err() {
                                break;
                            }
                        }
                    }
                    Some(ShareHostOutbound::Resize { cols, rows }) => {
                        let msg = serde_json::json!({
                            "type": "resize",
                            "cols": cols,
                            "rows": rows,
                        });
                        if ws_stream.send(WsMessage::Text(msg.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                    Some(ShareHostOutbound::SetMode(mode)) => {
                        let msg = serde_json::json!({
                            "type": "mode",
                            "mode": mode.as_str(),
                        });
                        if ws_stream.send(WsMessage::Text(msg.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                    Some(ShareHostOutbound::Stop) | None => {
                        let _ = ws_stream.close(None).await;
                        break;
                    }
                }
            }
            frame_opt = ws_stream.next() => {
                match frame_opt {
                    Some(Ok(WsMessage::Text(txt))) => {
                        let Ok(parsed) = serde_json::from_str::<ServerHostMsg>(&txt) else {
                            continue;
                        };
                        match parsed.kind.as_str() {
                            "input" => {
                                if let Some(b64) = parsed.data {
                                    if let Ok(bytes) = STANDARD.decode(b64.as_bytes()) {
                                        if in_tx.send(ShareHostInbound::ViewerInput(bytes)).is_err() {
                                            break;
                                        }
                                    }
                                }
                            }
                            "viewers" => {
                                if let Some(c) = parsed.count {
                                    let _ = in_tx.send(ShareHostInbound::ViewerCount(c));
                                }
                            }
                            "mode" => {
                                if let Some(m) = parsed.mode {
                                    let _ = in_tx.send(ShareHostInbound::ModeChanged(m));
                                }
                            }
                            "ended" => {
                                let _ = in_tx.send(ShareHostInbound::Ended(
                                    parsed.reason.unwrap_or_else(|| "Share ended".to_string()),
                                ));
                                break;
                            }
                            _ => {}
                        }
                    }
                    Some(Ok(WsMessage::Ping(payload))) => {
                        let _ = ws_stream.send(WsMessage::Pong(payload)).await;
                    }
                    Some(Ok(WsMessage::Close(_))) | None => {
                        let _ = in_tx.send(ShareHostInbound::Ended("Disconnected".into()));
                        break;
                    }
                    Some(Ok(_)) => {}
                    Some(Err(err)) => {
                        let _ = in_tx.send(ShareHostInbound::Ended(err.to_string()));
                        break;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn created_share_debug_redacts_host_token() {
        let share = CreatedShare {
            share_id: "abc123def456".into(),
            public_url: "https://sync.example.com/s/abc123def456".into(),
            host_token: Zeroizing::new("secret-host-token".into()),
            mode: ShareAccessMode::ViewOnly,
            expires_at: "2026-12-18 16:00 UTC".into(),
        };
        let rendered = format!("{share:?}");
        assert!(!rendered.contains("secret-host-token"));
        assert!(rendered.contains("REDACTED"));
        assert_eq!(share.mode.toggled(), ShareAccessMode::Interactive);
    }
}
