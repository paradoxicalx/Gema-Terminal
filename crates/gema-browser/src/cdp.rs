//! Isolated local Chromium / Chrome CDP session runner providing live screencast
//! frames, keyboard/mouse input forwarding, console/network diagnostics, and DOM snapshots.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;
use zune_jpeg::JpegDecoder;

use crate::url_policy::normalize_browser_url;

const MAX_BROWSER_WIDTH: u32 = 1920;
const MAX_BROWSER_HEIGHT: u32 = 1200;
const SCREENCAST_QUALITY: u32 = 68;
const SCREENCAST_ACK_MIN_INTERVAL: Duration = Duration::from_millis(33);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BrowserCursor {
    #[default]
    Default,
    Pointer,
    Text,
    Crosshair,
    Move,
    Grab,
    Grabbing,
    NotAllowed,
    Progress,
    ResizeHorizontal,
    ResizeVertical,
    ResizeNesw,
    ResizeNwse,
    ZoomIn,
    ZoomOut,
}

impl BrowserCursor {
    pub fn from_css(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "pointer" => Self::Pointer,
            "text" | "vertical-text" => Self::Text,
            "crosshair" => Self::Crosshair,
            "move" | "all-scroll" => Self::Move,
            "grab" | "-webkit-grab" => Self::Grab,
            "grabbing" | "-webkit-grabbing" => Self::Grabbing,
            "not-allowed" | "no-drop" => Self::NotAllowed,
            "wait" | "progress" => Self::Progress,
            "ew-resize" | "col-resize" | "e-resize" | "w-resize" => Self::ResizeHorizontal,
            "ns-resize" | "row-resize" | "n-resize" | "s-resize" => Self::ResizeVertical,
            "nesw-resize" | "ne-resize" | "sw-resize" => Self::ResizeNesw,
            "nwse-resize" | "nw-resize" | "se-resize" => Self::ResizeNwse,
            "zoom-in" | "-webkit-zoom-in" => Self::ZoomIn,
            "zoom-out" | "-webkit-zoom-out" => Self::ZoomOut,
            _ => Self::Default,
        }
    }
}

#[derive(Debug, Clone)]
pub struct BrowserDecodedFrame {
    pub session_id: u64,
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<Vec<u8>>,
}

#[derive(Debug, Deserialize)]
struct ScreencastEnvelope {
    params: ScreencastParams,
}

#[derive(Debug, Deserialize)]
struct ScreencastParams {
    data: String,
    #[serde(rename = "sessionId")]
    session_id: u64,
    #[serde(default)]
    metadata: Option<ScreencastMetadata>,
}

#[derive(Debug, Deserialize)]
struct ScreencastMetadata {
    #[serde(rename = "deviceWidth")]
    device_width: Option<f64>,
    #[serde(rename = "deviceHeight")]
    device_height: Option<f64>,
}

pub fn is_ignorable_cdp_event(raw: &str) -> bool {
    raw.contains("\"method\":\"Network.dataReceived\"")
        || raw.contains("\"method\":\"Network.loadingFinished\"")
        || raw.contains("\"method\":\"Network.requestServedFromCache\"")
        || raw.contains("\"method\":\"Network.responseReceivedExtraInfo\"")
        || raw.contains("\"method\":\"Network.requestWillBeSentExtraInfo\"")
}

pub fn decode_jpeg_to_rgba(jpeg_bytes: &[u8]) -> Result<(Vec<u8>, u32, u32), String> {
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(jpeg_bytes), options);
    let rgba = decoder
        .decode()
        .map_err(|e| format!("JPEG decode failed: {e}"))?;
    let info = decoder
        .info()
        .ok_or_else(|| "JPEG header info missing".to_string())?;
    Ok((rgba, u32::from(info.width), u32::from(info.height)))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserConsoleEntry {
    pub level: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserNetworkError {
    pub method: String,
    pub url: String,
    pub status: Option<u16>,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserPageSnapshot {
    pub url: String,
    pub title: String,
    pub visible_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BrowserContextHit {
    pub x: i32,
    pub y: i32,
    pub selected_text: String,
    pub link_url: Option<String>,
    pub image_url: Option<String>,
    pub is_editable: bool,
    pub page_url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserMouseButton {
    Left,
    Middle,
    Right,
}

impl BrowserMouseButton {
    fn as_cdp(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Middle => "middle",
            Self::Right => "right",
        }
    }

    pub fn as_cdp_bit(self) -> u32 {
        match self {
            Self::Left => 1,
            Self::Right => 2,
            Self::Middle => 4,
        }
    }
}

#[derive(Debug)]
pub enum BrowserCommand {
    Navigate(String),
    Back,
    Forward,
    Reload,
    Resize {
        width: u32,
        height: u32,
    },
    MouseMove {
        x: f32,
        y: f32,
        buttons: u32,
        modifiers: u32,
    },
    MouseDown {
        x: f32,
        y: f32,
        button: BrowserMouseButton,
        buttons: u32,
        click_count: u32,
        modifiers: u32,
    },
    MouseUp {
        x: f32,
        y: f32,
        button: BrowserMouseButton,
        buttons: u32,
        click_count: u32,
        modifiers: u32,
    },
    Wheel {
        x: f32,
        y: f32,
        delta_x: f32,
        delta_y: f32,
        modifiers: u32,
    },
    KeyPress {
        key: String,
        code: String,
        text: Option<String>,
        windows_vk: u32,
        modifiers: u32,
        commands: Vec<String>,
    },
    InsertText(String),
    CopySelection,
    CutSelection,
    SelectAll,
    ContextHitTest {
        x: f32,
        y: f32,
    },
    AckScreencastFrame(u64),
    SetScreencastActive(bool),
    CaptureSnapshot {
        reply: oneshot::Sender<Result<BrowserPageSnapshot, String>>,
    },
    Interact {
        action: String,
        selector: String,
        text: Option<String>,
        reply: oneshot::Sender<Result<String, String>>,
    },
    Close,
}

#[derive(Debug, Clone)]
pub enum BrowserEvent {
    Ready { engine: String },
    Frame(BrowserDecodedFrame),
    CursorChanged(BrowserCursor),
    Navigated { url: String, title: Option<String> },
    TitleChanged(String),
    LoadState(bool),
    Console(BrowserConsoleEntry),
    NetworkError(BrowserNetworkError),
    ClipboardWrite(String),
    ContextMenu(BrowserContextHit),
    Error(String),
    NavigateRequested(String),
}

enum PendingRpc {
    Snapshot(oneshot::Sender<Result<BrowserPageSnapshot, String>>),
    Interact(oneshot::Sender<Result<String, String>>),
    Title,
    Clipboard,
    ContextHit { x: i32, y: i32 },
}

#[allow(clippy::too_many_arguments)]
pub async fn run_cdp_browser_session(
    binary: PathBuf,
    profile_dir: PathBuf,
    initial_url: String,
    initial_width: u32,
    initial_height: u32,
    ignore_tls_errors: bool,
    mut cmd_rx: mpsc::UnboundedReceiver<BrowserCommand>,
    ev_tx: mpsc::UnboundedSender<BrowserEvent>,
) {
    if let Err(err) = ensure_private_profile_dir(&profile_dir) {
        let _ = ev_tx.send(BrowserEvent::Error(format!(
            "Failed to create isolated browser profile: {err}"
        )));
        return;
    }

    let safe_initial = match normalize_browser_url(&initial_url) {
        Ok(u) => u,
        Err(_) => "about:blank".to_string(),
    };

    let width = initial_width.clamp(360, MAX_BROWSER_WIDTH);
    let height = initial_height.clamp(240, MAX_BROWSER_HEIGHT);

    let mut args = vec![
        "--headless=new".to_string(),
        "--remote-debugging-address=127.0.0.1".to_string(),
        "--remote-debugging-port=0".to_string(),
        format!("--user-data-dir={}", profile_dir.display()),
        "--no-first-run".to_string(),
        "--no-default-browser-check".to_string(),
        "--disable-background-networking".to_string(),
        "--disable-sync".to_string(),
        "--disable-extensions".to_string(),
        "--disable-component-update".to_string(),
        "--disable-domain-reliability".to_string(),
        "--disable-blink-features=AutomationControlled".to_string(),
        "--disable-background-timer-throttling".to_string(),
        "--disable-renderer-backgrounding".to_string(),
        "--disable-backgrounding-occluded-windows".to_string(),
        format!("--window-size={width},{height}"),
    ];
    if ignore_tls_errors {
        args.push("--ignore-certificate-errors".to_string());
    }
    args.push(safe_initial.clone());

    let mut child = match Command::new(&binary)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
    {
        Ok(c) => c,
        Err(err) => {
            let _ = ev_tx.send(BrowserEvent::Error(format!(
                "Failed to launch Chromium ({}): {err}",
                binary.display()
            )));
            return;
        }
    };

    let Some(stderr) = child.stderr.take() else {
        let _ = child.kill().await;
        let _ = ev_tx.send(BrowserEvent::Error(
            "Chromium stderr unavailable for CDP discovery".into(),
        ));
        return;
    };

    let ws_port = match discover_devtools_port(stderr).await {
        Ok(port) => port,
        Err(err) => {
            let _ = child.kill().await;
            let _ = ev_tx.send(BrowserEvent::Error(err));
            return;
        }
    };

    let page_ws_url = match resolve_page_websocket_url(ws_port).await {
        Ok(url) => url,
        Err(err) => {
            let _ = child.kill().await;
            let _ = ev_tx.send(BrowserEvent::Error(err));
            return;
        }
    };

    let mut ws = match connect_async(&page_ws_url).await {
        Ok((stream, _)) => stream,
        Err(err) => {
            let _ = child.kill().await;
            let _ = ev_tx.send(BrowserEvent::Error(format!(
                "Failed to connect to CDP WebSocket: {err}"
            )));
            return;
        }
    };

    let _ = ev_tx.send(BrowserEvent::Ready {
        engine: "Chromium CDP".to_string(),
    });

    let mut next_rpc_id: u64 = 1;
    let mut send_cdp = |method: &str, params: Value| -> Result<u64, String> {
        let id = next_rpc_id;
        next_rpc_id += 1;
        let _ = (method, params);
        Ok(id)
    };
    let _ = send_cdp("noop", json!({}));

    // Initialize CDP domains + cursor tracker + screencast
    let init_calls = [
        ("Page.enable", json!({})),
        ("Runtime.enable", json!({})),
        ("Network.enable", json!({})),
        ("Log.enable", json!({})),
        ("Runtime.addBinding", json!({ "name": "__gemaCursor" })),
        (
            "Page.addScriptToEvaluateOnNewDocument",
            json!({ "source": CURSOR_TRACKER_JS }),
        ),
        (
            "Runtime.evaluate",
            json!({ "expression": CURSOR_TRACKER_JS }),
        ),
        (
            "Emulation.setDeviceMetricsOverride",
            json!({
                "width": width,
                "height": height,
                "deviceScaleFactor": 1,
                "mobile": false,
            }),
        ),
        (
            "Page.startScreencast",
            json!({
                "format": "jpeg",
                "quality": SCREENCAST_QUALITY,
                "maxWidth": width,
                "maxHeight": height,
                "everyNthFrame": 1,
            }),
        ),
    ];
    for (method, params) in init_calls {
        let msg = json!({
            "id": next_rpc_id,
            "method": method,
            "params": params,
        });
        next_rpc_id += 1;
        if ws
            .send(WsMessage::Text(msg.to_string().into()))
            .await
            .is_err()
        {
            let _ = child.kill().await;
            return;
        }
    }

    let mut cur_width = width;
    let mut cur_height = height;
    let mut screencast_active = true;
    let mut queued_ack_sid: Option<u64> = None;
    let mut next_ack_deadline: Option<Instant> = None;
    let mut last_ack_at: Option<Instant> = None;
    let mut carryover_cmd: Option<BrowserCommand> = None;
    let mut pending_rpcs: HashMap<u64, PendingRpc> = HashMap::new();
    let mut pending_req_urls: HashMap<String, (String, String)> = HashMap::new();

    loop {
        let cmd_opt = if let Some(c) = carryover_cmd.take() {
            Some(c)
        } else {
            let ack_sleep = async {
                if let Some(deadline) = next_ack_deadline {
                    tokio::time::sleep_until(deadline).await;
                } else {
                    std::future::pending::<()>().await;
                }
            };
            tokio::select! {
                _ = ack_sleep, if next_ack_deadline.is_some() => {
                    next_ack_deadline = None;
                    if let Some(sid) = queued_ack_sid.take() {
                        if screencast_active {
                            let ack = json!({
                                "id": next_rpc_id,
                                "method": "Page.screencastFrameAck",
                                "params": { "sessionId": sid },
                            });
                            next_rpc_id += 1;
                            last_ack_at = Some(Instant::now());
                            let _ = ws.send(WsMessage::Text(ack.to_string().into())).await;
                        }
                    }
                    continue;
                }
                c = cmd_rx.recv() => c,
                frame_opt = ws.next() => {
                    match frame_opt {
                        Some(Ok(WsMessage::Text(txt))) => {
                            let raw = txt.as_str();
                            if is_ignorable_cdp_event(raw) {
                                continue;
                            }
                            if raw.contains("\"method\":\"Page.screencastFrame\"") {
                                if let Ok(env) = serde_json::from_str::<ScreencastEnvelope>(raw) {
                                    let sid = env.params.session_id;
                                    if !screencast_active {
                                        let ack = json!({
                                            "id": next_rpc_id,
                                            "method": "Page.screencastFrameAck",
                                            "params": { "sessionId": sid },
                                        });
                                        next_rpc_id += 1;
                                        let _ = ws.send(WsMessage::Text(ack.to_string().into())).await;
                                        continue;
                                    }
                                    let meta_w = env
                                        .params
                                        .metadata
                                        .as_ref()
                                        .and_then(|m| m.device_width)
                                        .map(|v| v.round() as u32)
                                        .unwrap_or(cur_width);
                                    let meta_h = env
                                        .params
                                        .metadata
                                        .as_ref()
                                        .and_then(|m| m.device_height)
                                        .map(|v| v.round() as u32)
                                        .unwrap_or(cur_height);
                                    let b64 = env.params.data;
                                    let decode_res = tokio::task::spawn_blocking(move || {
                                        let jpeg_bytes = STANDARD
                                            .decode(b64.as_bytes())
                                            .map_err(|e| format!("base64 decode failed: {e}"))?;
                                        decode_jpeg_to_rgba(&jpeg_bytes)
                                    })
                                    .await;
                                    match decode_res {
                                        Ok(Ok((rgba, dw, dh))) => {
                                            let w = if dw > 0 { dw } else { meta_w };
                                            let h = if dh > 0 { dh } else { meta_h };
                                            let _ = ev_tx.send(BrowserEvent::Frame(BrowserDecodedFrame {
                                                session_id: sid,
                                                width: w,
                                                height: h,
                                                rgba: Arc::new(rgba),
                                            }));
                                        }
                                        _ => {
                                            let ack = json!({
                                                "id": next_rpc_id,
                                                "method": "Page.screencastFrameAck",
                                                "params": { "sessionId": sid },
                                            });
                                            next_rpc_id += 1;
                                            last_ack_at = Some(Instant::now());
                                            let _ = ws.send(WsMessage::Text(ack.to_string().into())).await;
                                        }
                                    }
                                }
                                continue;
                            }
                            let Ok(val) = serde_json::from_str::<Value>(raw) else {
                                continue;
                            };
                            if let Some(id) = val.get("id").and_then(|v| v.as_u64()) {
                                if let Some(pending) = pending_rpcs.remove(&id) {
                                    resolve_pending_rpc(pending, &val, &ev_tx);
                                }
                                continue;
                            }
                            if let Some(method) = val.get("method").and_then(|v| v.as_str()) {
                                let params = val.get("params").unwrap_or(&Value::Null);
                                match method {
                                    "Runtime.bindingCalled" => {
                                        if params.get("name").and_then(|v| v.as_str()) == Some("__gemaCursor") {
                                            if let Some(payload) = params.get("payload").and_then(|v| v.as_str()) {
                                                let _ = ev_tx.send(BrowserEvent::CursorChanged(
                                                    BrowserCursor::from_css(payload),
                                                ));
                                            }
                                        }
                                    }
                                    "Page.frameNavigated" => {
                                        if let Some(frame) = params.get("frame") {
                                            if frame.get("parentId").is_none() {
                                                if let Some(url) = frame.get("url").and_then(|v| v.as_str()) {
                                                    let title = frame
                                                        .get("name")
                                                        .and_then(|v| v.as_str())
                                                        .filter(|s| !s.is_empty())
                                                        .map(str::to_string);
                                                    let _ = ev_tx.send(BrowserEvent::Navigated {
                                                        url: url.to_string(),
                                                        title,
                                                    });
                                                    let tid = next_rpc_id;
                                                    next_rpc_id += 1;
                                                    pending_rpcs.insert(tid, PendingRpc::Title);
                                                    let tmsg = json!({
                                                        "id": tid,
                                                        "method": "Runtime.evaluate",
                                                        "params": {
                                                            "expression": "String(document.title || '')",
                                                            "returnByValue": true,
                                                        },
                                                    });
                                                    let _ = ws.send(WsMessage::Text(tmsg.to_string().into())).await;
                                                }
                                            }
                                        }
                                    }
                                    "Page.navigatedWithinDocument" => {
                                        if let Some(url) = params.get("url").and_then(|v| v.as_str()) {
                                            let _ = ev_tx.send(BrowserEvent::Navigated {
                                                url: url.to_string(),
                                                title: None,
                                            });
                                            let tid = next_rpc_id;
                                            next_rpc_id += 1;
                                            pending_rpcs.insert(tid, PendingRpc::Title);
                                            let tmsg = json!({
                                                "id": tid,
                                                "method": "Runtime.evaluate",
                                                "params": {
                                                    "expression": "String(document.title || '')",
                                                    "returnByValue": true,
                                                },
                                            });
                                            let _ = ws.send(WsMessage::Text(tmsg.to_string().into())).await;
                                        }
                                    }
                                    "Page.loadEventFired" => {
                                        let _ = ev_tx.send(BrowserEvent::LoadState(false));
                                        let tid = next_rpc_id;
                                        next_rpc_id += 1;
                                        pending_rpcs.insert(tid, PendingRpc::Title);
                                        let tmsg = json!({
                                            "id": tid,
                                            "method": "Runtime.evaluate",
                                            "params": {
                                                "expression": "String(document.title || '')",
                                                "returnByValue": true,
                                            },
                                        });
                                        let _ = ws.send(WsMessage::Text(tmsg.to_string().into())).await;
                                    }
                                    "Page.windowOpen" => {
                                        if params.get("userGesture").and_then(|v| v.as_bool()) == Some(true) {
                                            if let Some(raw_url) = params.get("url").and_then(|v| v.as_str()) {
                                                if let Ok(safe_url) = normalize_browser_url(raw_url) {
                                                    let _ = ev_tx.send(BrowserEvent::NavigateRequested(safe_url));
                                                }
                                            }
                                        }
                                    }
                                    "Runtime.consoleAPICalled" => {
                                        let level = params
                                            .get("type")
                                            .and_then(|v| v.as_str())
                                            .unwrap_or("log")
                                            .to_string();
                                        let text = params
                                            .get("args")
                                            .and_then(|v| v.as_array())
                                            .map(|arr| {
                                                arr.iter()
                                                    .filter_map(|a| {
                                                        a.get("value")
                                                            .map(|v| match v {
                                                                Value::String(s) => s.clone(),
                                                                other => other.to_string(),
                                                            })
                                                            .or_else(|| {
                                                                a.get("description")
                                                                    .and_then(|v| v.as_str())
                                                                    .map(str::to_string)
                                                            })
                                                    })
                                                    .collect::<Vec<_>>()
                                                    .join(" ")
                                            })
                                            .unwrap_or_default();
                                        if !text.trim().is_empty() {
                                            let _ = ev_tx.send(BrowserEvent::Console(
                                                BrowserConsoleEntry { level, text },
                                            ));
                                        }
                                    }
                                    "Runtime.exceptionThrown" => {
                                        let text = params
                                            .get("exceptionDetails")
                                            .and_then(|d| {
                                                d.get("exception")
                                                    .and_then(|e| e.get("description"))
                                                    .and_then(|v| v.as_str())
                                                    .or_else(|| d.get("text").and_then(|v| v.as_str()))
                                            })
                                            .unwrap_or("Uncaught exception")
                                            .to_string();
                                        let _ = ev_tx.send(BrowserEvent::Console(BrowserConsoleEntry {
                                            level: "error".into(),
                                            text,
                                        }));
                                    }
                                    "Network.requestWillBeSent" => {
                                        if let Some(req_id) = params.get("requestId").and_then(|v| v.as_str()) {
                                            let method = params
                                                .get("request")
                                                .and_then(|r| r.get("method"))
                                                .and_then(|v| v.as_str())
                                                .unwrap_or("GET")
                                                .to_string();
                                            let url = params
                                                .get("request")
                                                .and_then(|r| r.get("url"))
                                                .and_then(|v| v.as_str())
                                                .unwrap_or_default()
                                                .to_string();
                                            if pending_req_urls.len() > 256 {
                                                pending_req_urls.clear();
                                            }
                                            pending_req_urls.insert(req_id.to_string(), (method, url));
                                        }
                                    }
                                    "Network.responseReceived" => {
                                        let req_id = params.get("requestId").and_then(|v| v.as_str()).unwrap_or_default();
                                        if let Some(resp) = params.get("response") {
                                            let status = resp.get("status").and_then(|v| v.as_u64()).unwrap_or(200) as u16;
                                            if status >= 400 {
                                                let url = resp
                                                    .get("url")
                                                    .and_then(|v| v.as_str())
                                                    .map(str::to_string)
                                                    .unwrap_or_else(|| {
                                                        pending_req_urls.get(req_id).map(|p| p.1.clone()).unwrap_or_default()
                                                    });
                                                let method = pending_req_urls
                                                    .get(req_id)
                                                    .map(|p| p.0.clone())
                                                    .unwrap_or_else(|| "GET".to_string());
                                                let reason = resp
                                                    .get("statusText")
                                                    .and_then(|v| v.as_str())
                                                    .unwrap_or("HTTP Error")
                                                    .to_string();
                                                let _ = ev_tx.send(BrowserEvent::NetworkError(
                                                    BrowserNetworkError {
                                                        method,
                                                        url,
                                                        status: Some(status),
                                                        reason,
                                                    },
                                                ));
                                            }
                                        }
                                    }
                                    "Network.loadingFailed" => {
                                        let req_id = params.get("requestId").and_then(|v| v.as_str()).unwrap_or_default();
                                        let (method, url) = pending_req_urls
                                            .remove(req_id)
                                            .unwrap_or_else(|| ("GET".into(), "".into()));
                                        let reason = params
                                            .get("errorText")
                                            .and_then(|v| v.as_str())
                                            .unwrap_or("Failed")
                                            .to_string();
                                        let _ = ev_tx.send(BrowserEvent::NetworkError(
                                            BrowserNetworkError {
                                                method,
                                                url,
                                                status: None,
                                                reason,
                                            },
                                        ));
                                    }
                                    _ => {}
                                }
                            }
                        }
                        Some(Ok(WsMessage::Ping(p))) => {
                            let _ = ws.send(WsMessage::Pong(p)).await;
                        }
                        Some(Ok(WsMessage::Close(_))) | Some(Err(_)) | None => break,
                        Some(Ok(_)) => {}
                    }
                    continue;
                }
            }
        };

        let Some(first_cmd) = cmd_opt else { break };
        let (cmd, next_carry) = coalesce_browser_command(first_cmd, &mut cmd_rx);
        carryover_cmd = next_carry;

        match cmd {
            BrowserCommand::Close => break,
            BrowserCommand::AckScreencastFrame(sid) => {
                if !screencast_active {
                    continue;
                }
                let now = Instant::now();
                let wait_until = last_ack_at
                    .map(|t| t + SCREENCAST_ACK_MIN_INTERVAL)
                    .filter(|&dl| dl > now);
                if let Some(dl) = wait_until {
                    queued_ack_sid = Some(sid);
                    next_ack_deadline = Some(dl);
                } else {
                    queued_ack_sid = None;
                    next_ack_deadline = None;
                    last_ack_at = Some(now);
                    let ack = json!({
                        "id": next_rpc_id,
                        "method": "Page.screencastFrameAck",
                        "params": { "sessionId": sid },
                    });
                    next_rpc_id += 1;
                    let _ = ws.send(WsMessage::Text(ack.to_string().into())).await;
                }
            }
            BrowserCommand::SetScreencastActive(active) => {
                if active == screencast_active {
                    continue;
                }
                screencast_active = active;
                queued_ack_sid = None;
                next_ack_deadline = None;
                let msg = if active {
                    json!({
                        "id": next_rpc_id,
                        "method": "Page.startScreencast",
                        "params": {
                            "format": "jpeg",
                            "quality": SCREENCAST_QUALITY,
                            "maxWidth": cur_width,
                            "maxHeight": cur_height,
                            "everyNthFrame": 1,
                        },
                    })
                } else {
                    json!({
                        "id": next_rpc_id,
                        "method": "Page.stopScreencast",
                        "params": {},
                    })
                };
                next_rpc_id += 1;
                let _ = ws.send(WsMessage::Text(msg.to_string().into())).await;
            }
            BrowserCommand::Navigate(raw) => match normalize_browser_url(&raw) {
                Ok(url) => {
                    let _ = ev_tx.send(BrowserEvent::LoadState(true));
                    let msg = json!({
                        "id": next_rpc_id,
                        "method": "Page.navigate",
                        "params": { "url": url },
                    });
                    next_rpc_id += 1;
                    if ws
                        .send(WsMessage::Text(msg.to_string().into()))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
                Err(err) => {
                    let _ = ev_tx.send(BrowserEvent::Error(err.to_string()));
                }
            },
            BrowserCommand::Back => {
                let msg = json!({
                    "id": next_rpc_id,
                    "method": "Runtime.evaluate",
                    "params": { "expression": "window.history.back()" },
                });
                next_rpc_id += 1;
                let _ = ws.send(WsMessage::Text(msg.to_string().into())).await;
            }
            BrowserCommand::Forward => {
                let msg = json!({
                    "id": next_rpc_id,
                    "method": "Runtime.evaluate",
                    "params": { "expression": "window.history.forward()" },
                });
                next_rpc_id += 1;
                let _ = ws.send(WsMessage::Text(msg.to_string().into())).await;
            }
            BrowserCommand::Reload => {
                let _ = ev_tx.send(BrowserEvent::LoadState(true));
                let msg = json!({
                    "id": next_rpc_id,
                    "method": "Page.reload",
                    "params": { "ignoreCache": false },
                });
                next_rpc_id += 1;
                let _ = ws.send(WsMessage::Text(msg.to_string().into())).await;
            }
            BrowserCommand::Resize {
                width: w,
                height: h,
            } => {
                let nw = w.clamp(360, MAX_BROWSER_WIDTH);
                let nh = h.clamp(240, MAX_BROWSER_HEIGHT);
                if nw.abs_diff(cur_width) >= 8 || nh.abs_diff(cur_height) >= 8 {
                    cur_width = nw;
                    cur_height = nh;
                    queued_ack_sid = None;
                    next_ack_deadline = None;
                    let msg = json!({
                        "id": next_rpc_id,
                        "method": "Emulation.setDeviceMetricsOverride",
                        "params": {
                            "width": nw, "height": nh, "deviceScaleFactor": 1, "mobile": false
                        }
                    });
                    next_rpc_id += 1;
                    let _ = ws.send(WsMessage::Text(msg.to_string().into())).await;
                    if screencast_active {
                        for (method, params) in [
                            ("Page.stopScreencast", json!({})),
                            (
                                "Page.startScreencast",
                                json!({
                                    "format": "jpeg",
                                    "quality": SCREENCAST_QUALITY,
                                    "maxWidth": nw,
                                    "maxHeight": nh,
                                    "everyNthFrame": 1
                                }),
                            ),
                        ] {
                            let m =
                                json!({ "id": next_rpc_id, "method": method, "params": params });
                            next_rpc_id += 1;
                            let _ = ws.send(WsMessage::Text(m.to_string().into())).await;
                        }
                    }
                }
            }
            BrowserCommand::MouseMove {
                x,
                y,
                buttons,
                modifiers,
            } => {
                let msg = json!({
                    "id": next_rpc_id,
                    "method": "Input.dispatchMouseEvent",
                    "params": build_mouse_move_params(x, y, buttons, modifiers),
                });
                next_rpc_id += 1;
                let _ = ws.send(WsMessage::Text(msg.to_string().into())).await;
            }
            BrowserCommand::MouseDown {
                x,
                y,
                button,
                buttons,
                click_count,
                modifiers,
            } => {
                let msg = json!({
                    "id": next_rpc_id,
                    "method": "Input.dispatchMouseEvent",
                    "params": build_mouse_button_params(
                        "mousePressed",
                        x,
                        y,
                        button,
                        buttons,
                        click_count,
                        modifiers,
                    ),
                });
                next_rpc_id += 1;
                let _ = ws.send(WsMessage::Text(msg.to_string().into())).await;
            }
            BrowserCommand::MouseUp {
                x,
                y,
                button,
                buttons,
                click_count,
                modifiers,
            } => {
                let msg = json!({
                    "id": next_rpc_id,
                    "method": "Input.dispatchMouseEvent",
                    "params": build_mouse_button_params(
                        "mouseReleased",
                        x,
                        y,
                        button,
                        buttons,
                        click_count,
                        modifiers,
                    ),
                });
                next_rpc_id += 1;
                let _ = ws.send(WsMessage::Text(msg.to_string().into())).await;
            }
            BrowserCommand::Wheel {
                x,
                y,
                delta_x,
                delta_y,
                modifiers,
            } => {
                let msg = json!({
                    "id": next_rpc_id,
                    "method": "Input.dispatchMouseEvent",
                    "params": build_wheel_params(x, y, delta_x, delta_y, modifiers),
                });
                next_rpc_id += 1;
                let _ = ws.send(WsMessage::Text(msg.to_string().into())).await;
            }
            BrowserCommand::KeyPress {
                key,
                code,
                text,
                windows_vk,
                modifiers,
                commands,
            } => {
                let mut down_params = json!({
                    "type": if text.is_some() { "keyDown" } else { "rawKeyDown" },
                    "key": key,
                    "code": code,
                    "windowsVirtualKeyCode": windows_vk,
                    "nativeVirtualKeyCode": windows_vk,
                    "modifiers": modifiers,
                });
                if let Some(ref txt) = text {
                    down_params["text"] = json!(txt);
                    down_params["unmodifiedText"] = json!(txt);
                }
                if !commands.is_empty() {
                    down_params["commands"] = json!(commands);
                }
                let down = json!({ "id": next_rpc_id, "method": "Input.dispatchKeyEvent", "params": down_params });
                next_rpc_id += 1;
                let _ = ws.send(WsMessage::Text(down.to_string().into())).await;

                let up = json!({
                    "id": next_rpc_id,
                    "method": "Input.dispatchKeyEvent",
                    "params": {
                        "type": "keyUp",
                        "key": key,
                        "code": code,
                        "windowsVirtualKeyCode": windows_vk,
                        "nativeVirtualKeyCode": windows_vk,
                        "modifiers": modifiers,
                    },
                });
                next_rpc_id += 1;
                let _ = ws.send(WsMessage::Text(up.to_string().into())).await;
            }
            BrowserCommand::InsertText(txt) => {
                let msg = json!({
                    "id": next_rpc_id,
                    "method": "Input.insertText",
                    "params": { "text": txt },
                });
                next_rpc_id += 1;
                let _ = ws.send(WsMessage::Text(msg.to_string().into())).await;
            }
            BrowserCommand::CopySelection => {
                let id = next_rpc_id;
                next_rpc_id += 1;
                pending_rpcs.insert(id, PendingRpc::Clipboard);
                let msg = json!({
                    "id": id,
                    "method": "Runtime.evaluate",
                    "params": {
                        "expression": COPY_SELECTION_JS,
                        "returnByValue": true,
                    },
                });
                let _ = ws.send(WsMessage::Text(msg.to_string().into())).await;
            }
            BrowserCommand::CutSelection => {
                let id = next_rpc_id;
                next_rpc_id += 1;
                pending_rpcs.insert(id, PendingRpc::Clipboard);
                let msg = json!({
                    "id": id,
                    "method": "Runtime.evaluate",
                    "params": {
                        "expression": CUT_SELECTION_JS,
                        "returnByValue": true,
                    },
                });
                let _ = ws.send(WsMessage::Text(msg.to_string().into())).await;
            }
            BrowserCommand::SelectAll => {
                let msg = json!({
                    "id": next_rpc_id,
                    "method": "Runtime.evaluate",
                    "params": {
                        "expression": SELECT_ALL_JS,
                        "returnByValue": false,
                    },
                });
                next_rpc_id += 1;
                let _ = ws.send(WsMessage::Text(msg.to_string().into())).await;
            }
            BrowserCommand::ContextHitTest { x, y } => {
                let id = next_rpc_id;
                next_rpc_id += 1;
                let ix = x.round() as i32;
                let iy = y.round() as i32;
                pending_rpcs.insert(id, PendingRpc::ContextHit { x: ix, y: iy });
                let expr = build_context_hit_js(x, y);
                let msg = json!({
                    "id": id,
                    "method": "Runtime.evaluate",
                    "params": {
                        "expression": expr,
                        "returnByValue": true,
                    },
                });
                let _ = ws.send(WsMessage::Text(msg.to_string().into())).await;
            }
            BrowserCommand::CaptureSnapshot { reply } => {
                let id = next_rpc_id;
                next_rpc_id += 1;
                pending_rpcs.insert(id, PendingRpc::Snapshot(reply));
                let expr = "JSON.stringify({url:String(location.href||''),title:String(document.title||''),text:String((document.body&&document.body.innerText)||'').slice(0,12000)})";
                let msg = json!({
                    "id": id,
                    "method": "Runtime.evaluate",
                    "params": { "expression": expr, "returnByValue": true },
                });
                if ws
                    .send(WsMessage::Text(msg.to_string().into()))
                    .await
                    .is_err()
                {
                    if let Some(PendingRpc::Snapshot(tx)) = pending_rpcs.remove(&id) {
                        let _ = tx.send(Err("Browser socket closed".into()));
                    }
                    break;
                }
            }
            BrowserCommand::Interact {
                action,
                selector,
                text,
                reply,
            } => {
                let id = next_rpc_id;
                next_rpc_id += 1;
                pending_rpcs.insert(id, PendingRpc::Interact(reply));
                let expr = build_interact_js(&action, &selector, text.as_deref());
                let msg = json!({
                    "id": id,
                    "method": "Runtime.evaluate",
                    "params": { "expression": expr, "returnByValue": true },
                });
                if ws
                    .send(WsMessage::Text(msg.to_string().into()))
                    .await
                    .is_err()
                {
                    if let Some(PendingRpc::Interact(tx)) = pending_rpcs.remove(&id) {
                        let _ = tx.send(Err("Browser socket closed".into()));
                    }
                    break;
                }
            }
        }
    }

    let close_msg = json!({
        "id": next_rpc_id,
        "method": "Browser.close",
        "params": {},
    });
    let _ = ws.send(WsMessage::Text(close_msg.to_string().into())).await;
    let _ = ws.close(None).await;
    if tokio::time::timeout(Duration::from_secs(2), child.wait())
        .await
        .is_err()
    {
        let _ = child.kill().await;
        let _ = child.wait().await;
    }
}

fn ensure_private_profile_dir(dir: &PathBuf) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

async fn discover_devtools_port(stderr: tokio::process::ChildStderr) -> Result<u16, String> {
    let mut lines = BufReader::new(stderr).lines();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let line_res = tokio::time::timeout(remaining, lines.next_line())
            .await
            .map_err(|_| "Timed out waiting for Chromium DevTools endpoint".to_string())?;
        let Ok(Some(line)) = line_res else {
            break;
        };
        if let Some(port) = parse_devtools_port_from_line(&line) {
            return Ok(port);
        }
    }
    Err("Chromium exited before opening a DevTools debugging port".to_string())
}

pub fn parse_devtools_port_from_line(line: &str) -> Option<u16> {
    let idx = line.find("ws://127.0.0.1:")?;
    let after = &line[idx + "ws://127.0.0.1:".len()..];
    let port_str: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
    port_str.parse::<u16>().ok()
}

async fn resolve_page_websocket_url(port: u16) -> Result<String, String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(4))
        .build()
        .map_err(|e| e.to_string())?;
    let list_url = format!("http://127.0.0.1:{port}/json/list");
    for _ in 0..10 {
        if let Ok(resp) = client.get(&list_url).send().await {
            if let Ok(val) = resp.json::<Value>().await {
                if let Some(arr) = val.as_array() {
                    if let Some(ws_url) = arr
                        .iter()
                        .find(|t| t.get("type").and_then(|v| v.as_str()) == Some("page"))
                        .and_then(|t| t.get("webSocketDebuggerUrl").and_then(|v| v.as_str()))
                    {
                        return Ok(ws_url.to_string());
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    Err("No CDP page target found".to_string())
}

const CURSOR_TRACKER_JS: &str = r#"(() => {
    if (window.__gemaCursorInstalled) return;
    window.__gemaCursorInstalled = true;
    let lastCursor = '';
    let rafPending = false;
    let lastEvent = null;
    const nonTextInputs = new Set(['button', 'submit', 'reset', 'checkbox', 'radio', 'file', 'image', 'range', 'color']);
    const pointerInputs = new Set(['button', 'submit', 'reset', 'checkbox', 'radio', 'file', 'image', 'range', 'color']);
    const pointerRoles = new Set(['button', 'link', 'combobox', 'option', 'tab', 'menuitem', 'checkbox', 'radio', 'switch']);
    function resolveCursor(e) {
        const path = typeof e.composedPath === 'function' ? e.composedPath() : null;
        let el = (path && path[0] && path[0].nodeType === 1) ? path[0] : document.elementFromPoint(e.clientX, e.clientY);
        if (!el || el.nodeType !== 1) return 'default';
        const style = window.getComputedStyle(el);
        const css = style && style.cursor ? style.cursor.toLowerCase() : 'auto';
        if (css && css !== 'auto') return css;
        if (el.disabled || el.getAttribute && el.getAttribute('aria-disabled') === 'true') return 'not-allowed';
        const tag = (el.tagName || '').toUpperCase();
        if (el.isContentEditable || tag === 'TEXTAREA') return 'text';
        if (tag === 'INPUT') {
            const type = (el.type || 'text').toLowerCase();
            if (pointerInputs.has(type)) return 'pointer';
            if (!nonTextInputs.has(type)) return 'text';
        }
        if (tag === 'SELECT' || tag === 'OPTION' || tag === 'BUTTON' || tag === 'LABEL' || tag === 'SUMMARY') return 'pointer';
        if (typeof el.closest === 'function') {
            if (el.closest('a[href], button, select, summary, [role="button"], [role="link"], [role="combobox"], [role="option"]')) return 'pointer';
        }
        const role = el.getAttribute ? (el.getAttribute('role') || '').toLowerCase() : '';
        if (pointerRoles.has(role)) return 'pointer';
        if (style && style.userSelect !== 'none' && typeof document.caretRangeFromPoint === 'function') {
            try {
                const range = document.caretRangeFromPoint(e.clientX, e.clientY);
                if (range && range.startContainer && range.startContainer.nodeType === 3) {
                    const txt = range.startContainer.textContent || '';
                    if (txt.trim().length > 0) {
                        const rect = range.getBoundingClientRect();
                        if (rect && rect.width >= 0 && Math.abs(e.clientY - (rect.top + rect.height / 2)) <= Math.max(12, rect.height)) {
                            if (e.clientX >= rect.left - 4 && e.clientX <= rect.right + 4) return 'text';
                        }
                    }
                }
            } catch (_) {}
        }
        return 'default';
    }
    function flush() {
        rafPending = false;
        if (!lastEvent || typeof window.__gemaCursor !== 'function') return;
        const c = resolveCursor(lastEvent);
        if (c !== lastCursor) {
            lastCursor = c;
            try { window.__gemaCursor(c); } catch (_) {}
        }
    }
    function onMove(e) {
        lastEvent = e;
        if (!rafPending) {
            rafPending = true;
            window.requestAnimationFrame(flush);
        }
    }
    window.addEventListener('pointermove', onMove, { capture: true, passive: true });
    window.addEventListener('mousemove', onMove, { capture: true, passive: true });
})();"#;

fn coalesce_browser_command(
    first: BrowserCommand,
    cmd_rx: &mut mpsc::UnboundedReceiver<BrowserCommand>,
) -> (BrowserCommand, Option<BrowserCommand>) {
    let mut current = first;
    let mut carryover = None;
    loop {
        let Ok(next) = cmd_rx.try_recv() else {
            break;
        };
        match (&mut current, next) {
            (
                BrowserCommand::MouseMove {
                    x,
                    y,
                    buttons,
                    modifiers,
                },
                BrowserCommand::MouseMove {
                    x: nx,
                    y: ny,
                    buttons: nb,
                    modifiers: nm,
                },
            ) => {
                *x = nx;
                *y = ny;
                *buttons = nb;
                *modifiers = nm;
            }
            (
                BrowserCommand::Resize { width, height },
                BrowserCommand::Resize {
                    width: nw,
                    height: nh,
                },
            ) => {
                *width = nw;
                *height = nh;
            }
            (
                BrowserCommand::Wheel {
                    x,
                    y,
                    delta_x,
                    delta_y,
                    modifiers,
                },
                BrowserCommand::Wheel {
                    x: nx,
                    y: ny,
                    delta_x: ndx,
                    delta_y: ndy,
                    modifiers: nm,
                },
            ) => {
                *x = nx;
                *y = ny;
                *delta_x = (*delta_x + ndx).clamp(-960.0, 960.0);
                *delta_y = (*delta_y + ndy).clamp(-960.0, 960.0);
                *modifiers = nm;
            }
            (_, other) => {
                carryover = Some(other);
                break;
            }
        }
    }
    (current, carryover)
}

const COPY_SELECTION_JS: &str = r#"(() => {
    const el = document.activeElement;
    if (el && (el.tagName === 'TEXTAREA' || (el.tagName === 'INPUT' && typeof el.selectionStart === 'number'))) {
        const s = el.selectionStart ?? 0;
        const e = el.selectionEnd ?? 0;
        if (e > s && typeof el.value === 'string') return el.value.slice(s, e);
    }
    return String(window.getSelection ? window.getSelection().toString() : '');
})()"#;

const CUT_SELECTION_JS: &str = r#"(() => {
    const el = document.activeElement;
    if (el && (el.tagName === 'TEXTAREA' || (el.tagName === 'INPUT' && typeof el.selectionStart === 'number'))) {
        const s = el.selectionStart ?? 0;
        const e = el.selectionEnd ?? 0;
        if (e > s && typeof el.value === 'string') {
            const cut = el.value.slice(s, e);
            try { document.execCommand('cut'); } catch (_) {}
            if (!el.readOnly && !el.disabled && el.value.slice(s, e) === cut) {
                el.value = el.value.slice(0, s) + el.value.slice(e);
                el.setSelectionRange(s, s);
                el.dispatchEvent(new Event('input', { bubbles: true }));
            }
            return cut;
        }
    }
    const sel = String(window.getSelection ? window.getSelection().toString() : '');
    if (sel) { try { document.execCommand('cut'); } catch (_) {} }
    return sel;
})()"#;

const SELECT_ALL_JS: &str = r#"(() => {
    const el = document.activeElement;
    if (el && (el.tagName === 'TEXTAREA' || (el.tagName === 'INPUT' && typeof el.select === 'function'))) {
        el.select();
        return;
    }
    if (!document.execCommand || !document.execCommand('selectAll')) {
        const sel = window.getSelection && window.getSelection();
        if (sel && document.body) sel.selectAllChildren(document.body);
    }
})()"#;

pub fn build_mouse_move_params(x: f32, y: f32, buttons: u32, modifiers: u32) -> Value {
    let button = if (buttons & 1) != 0 {
        "left"
    } else if (buttons & 2) != 0 {
        "right"
    } else if (buttons & 4) != 0 {
        "middle"
    } else {
        "none"
    };
    json!({
        "type": "mouseMoved",
        "x": x,
        "y": y,
        "button": button,
        "buttons": buttons,
        "modifiers": modifiers,
    })
}

pub fn build_mouse_button_params(
    event_type: &str,
    x: f32,
    y: f32,
    button: BrowserMouseButton,
    buttons: u32,
    click_count: u32,
    modifiers: u32,
) -> Value {
    json!({
        "type": event_type,
        "x": x,
        "y": y,
        "button": button.as_cdp(),
        "buttons": buttons,
        "clickCount": click_count.max(1),
        "modifiers": modifiers,
    })
}

pub fn build_wheel_params(x: f32, y: f32, delta_x: f32, delta_y: f32, modifiers: u32) -> Value {
    json!({
        "type": "mouseWheel",
        "x": x,
        "y": y,
        "deltaX": delta_x,
        "deltaY": delta_y,
        "modifiers": modifiers,
        "pointerType": "mouse",
    })
}

fn build_context_hit_js(x: f32, y: f32) -> String {
    format!(
        r#"(() => {{
    const el = document.elementFromPoint({x}, {y});
    const active = document.activeElement;
    let selectedText = '';
    if (active && (active.tagName === 'TEXTAREA' || (active.tagName === 'INPUT' && typeof active.selectionStart === 'number'))) {{
        const s = active.selectionStart ?? 0;
        const e = active.selectionEnd ?? 0;
        if (e > s && typeof active.value === 'string') selectedText = active.value.slice(s, e);
    }}
    if (!selectedText && window.getSelection) {{
        selectedText = String(window.getSelection().toString() || '');
    }}
    const linkEl = el && typeof el.closest === 'function' ? el.closest('a[href]') : null;
    const linkUrl = linkEl ? String(linkEl.href || '') : '';
    const imageUrl = el && el.tagName === 'IMG' ? String(el.currentSrc || el.src || '') : '';
    const nonTextTypes = ['button', 'submit', 'reset', 'checkbox', 'radio', 'file', 'image'];
    const isEditable = Boolean(el && (el.isContentEditable || el.tagName === 'TEXTAREA' || (el.tagName === 'INPUT' && !nonTextTypes.includes((el.type || '').toLowerCase()))));
    const pageUrl = String(location.href || '');
    return JSON.stringify({{ selectedText, linkUrl, imageUrl, isEditable, pageUrl }});
}})()"#
    )
}

fn build_interact_js(action: &str, selector: &str, text: Option<&str>) -> String {
    let sel_json = serde_json::to_string(selector).unwrap_or_else(|_| "\"\"".into());
    let text_json = serde_json::to_string(text.unwrap_or("")).unwrap_or_else(|_| "\"\"".into());
    if action == "type" {
        format!(
            "(() => {{ const el = document.querySelector({sel_json}); if (!el) return 'Element not found'; el.focus(); el.value = {text_json}; el.dispatchEvent(new Event('input', {{bubbles:true}})); el.dispatchEvent(new Event('change', {{bubbles:true}})); return 'Typed into ' + {sel_json}; }})()"
        )
    } else {
        format!(
            "(() => {{ const el = document.querySelector({sel_json}); if (!el) return 'Element not found'; el.click(); return 'Clicked ' + {sel_json}; }})()"
        )
    }
}

fn resolve_pending_rpc(
    pending: PendingRpc,
    msg: &Value,
    ev_tx: &mpsc::UnboundedSender<BrowserEvent>,
) {
    if let Some(err) = msg.get("error") {
        let err_msg = err
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("CDP command failed")
            .to_string();
        match pending {
            PendingRpc::Snapshot(tx) => {
                let _ = tx.send(Err(err_msg));
            }
            PendingRpc::Interact(tx) => {
                let _ = tx.send(Err(err_msg));
            }
            PendingRpc::Title | PendingRpc::Clipboard | PendingRpc::ContextHit { .. } => {}
        }
        return;
    }
    let val_str = msg
        .get("result")
        .and_then(|r| r.get("result"))
        .and_then(|r| r.get("value"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    match pending {
        PendingRpc::Snapshot(tx) => {
            if let Ok(parsed) = serde_json::from_str::<Value>(val_str) {
                let _ = tx.send(Ok(BrowserPageSnapshot {
                    url: parsed
                        .get("url")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_string(),
                    title: parsed
                        .get("title")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_string(),
                    visible_text: parsed
                        .get("text")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_string(),
                }));
            } else {
                let _ = tx.send(Err("Failed to parse page snapshot".into()));
            }
        }
        PendingRpc::Interact(tx) => {
            let msg = if val_str.is_empty() {
                "Done".to_string()
            } else {
                val_str.to_string()
            };
            if msg == "Element not found" {
                let _ = tx.send(Err(msg));
            } else {
                let _ = tx.send(Ok(msg));
            }
        }
        PendingRpc::Title => {
            let trimmed = val_str.trim();
            if !trimmed.is_empty() {
                let _ = ev_tx.send(BrowserEvent::TitleChanged(trimmed.to_string()));
            }
        }
        PendingRpc::Clipboard => {
            if !val_str.is_empty() {
                let _ = ev_tx.send(BrowserEvent::ClipboardWrite(val_str.to_string()));
            }
        }
        PendingRpc::ContextHit { x, y } => {
            let parsed = serde_json::from_str::<Value>(val_str).unwrap_or(Value::Null);
            let selected_text = parsed
                .get("selectedText")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let link_url = parsed
                .get("linkUrl")
                .and_then(|v| v.as_str())
                .and_then(|u| normalize_browser_url(u).ok());
            let image_url = parsed
                .get("imageUrl")
                .and_then(|v| v.as_str())
                .and_then(|u| normalize_browser_url(u).ok());
            let is_editable = parsed
                .get("isEditable")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let page_url = parsed
                .get("pageUrl")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let _ = ev_tx.send(BrowserEvent::ContextMenu(BrowserContextHit {
                x,
                y,
                selected_text,
                link_url,
                image_url,
                is_editable,
                page_url,
            }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_devtools_port_and_resolves_snapshot_rpc() {
        assert_eq!(
            parse_devtools_port_from_line(
                "DevTools listening on ws://127.0.0.1:43921/devtools/browser/abc"
            ),
            Some(43921)
        );
        assert_eq!(parse_devtools_port_from_line("unrelated log"), None);

        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
        let (tx, rx) = oneshot::channel();
        resolve_pending_rpc(
            PendingRpc::Snapshot(tx),
            &json!({
                "id": 1,
                "result": {
                    "result": {
                        "value": "{\"url\":\"http://127.0.0.1:8000\",\"title\":\"Coolify\",\"text\":\"Healthy\"}"
                    }
                }
            }),
            &ev_tx,
        );
        let snap = rx.blocking_recv().unwrap().expect("snapshot");
        assert_eq!(snap.title, "Coolify");
        assert_eq!(snap.visible_text, "Healthy");

        resolve_pending_rpc(
            PendingRpc::Title,
            &json!({
                "id": 2,
                "result": { "result": { "value": "Facebook – log in or sign up" } }
            }),
            &ev_tx,
        );
        assert!(matches!(
            ev_rx.try_recv(),
            Ok(BrowserEvent::TitleChanged(t)) if t == "Facebook – log in or sign up"
        ));
    }

    #[test]
    fn builds_cdp_mouse_wheel_payloads_with_buttons_and_click_counts() {
        assert_eq!(BrowserMouseButton::Left.as_cdp_bit(), 1);
        assert_eq!(BrowserMouseButton::Right.as_cdp_bit(), 2);
        assert_eq!(BrowserMouseButton::Middle.as_cdp_bit(), 4);

        let drag_move = build_mouse_move_params(120.5, 84.0, 1, 8);
        assert_eq!(drag_move["type"], "mouseMoved");
        assert_eq!(drag_move["button"], "left");
        assert_eq!(drag_move["buttons"], 1);
        assert_eq!(drag_move["modifiers"], 8);

        let idle_move = build_mouse_move_params(10.0, 20.0, 0, 0);
        assert_eq!(idle_move["button"], "none");
        assert_eq!(idle_move["buttons"], 0);

        let dbl_click = build_mouse_button_params(
            "mousePressed",
            50.0,
            60.0,
            BrowserMouseButton::Left,
            1,
            2,
            2,
        );
        assert_eq!(dbl_click["type"], "mousePressed");
        assert_eq!(dbl_click["clickCount"], 2);
        assert_eq!(dbl_click["buttons"], 1);
        assert_eq!(dbl_click["modifiers"], 2);

        let wheel = build_wheel_params(400.0, 300.0, 0.0, 120.0, 0);
        assert_eq!(wheel["type"], "mouseWheel");
        assert_eq!(wheel["deltaY"], 120.0);
        assert_eq!(wheel["pointerType"], "mouse");
    }

    #[test]
    fn resolves_clipboard_and_sanitizes_context_hit_urls() {
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();

        resolve_pending_rpc(
            PendingRpc::Clipboard,
            &json!({ "id": 10, "result": { "result": { "value": "" } } }),
            &ev_tx,
        );
        assert!(ev_rx.try_recv().is_err());

        resolve_pending_rpc(
            PendingRpc::Clipboard,
            &json!({ "id": 11, "result": { "result": { "value": "copied text" } } }),
            &ev_tx,
        );
        assert!(matches!(
            ev_rx.try_recv(),
            Ok(BrowserEvent::ClipboardWrite(s)) if s == "copied text"
        ));

        resolve_pending_rpc(
            PendingRpc::ContextHit { x: 200, y: 150 },
            &json!({
                "id": 12,
                "result": {
                    "result": {
                        "value": "{\"selectedText\":\"hello\",\"linkUrl\":\"javascript:alert(1)\",\"imageUrl\":\"https://cdn.example.com/a.png\",\"isEditable\":true,\"pageUrl\":\"https://example.com\"}"
                    }
                }
            }),
            &ev_tx,
        );
        match ev_rx.try_recv() {
            Ok(BrowserEvent::ContextMenu(hit)) => {
                assert_eq!((hit.x, hit.y), (200, 150));
                assert_eq!(hit.selected_text, "hello");
                assert_eq!(hit.link_url, None);
                assert_eq!(
                    hit.image_url.as_deref(),
                    Some("https://cdn.example.com/a.png")
                );
                assert!(hit.is_editable);
                assert_eq!(hit.page_url, "https://example.com");
            }
            other => panic!("expected ContextMenu, got {other:?}"),
        }
    }

    #[test]
    fn parses_css_cursors_and_skips_noisy_network_events() {
        assert_eq!(BrowserCursor::from_css("pointer"), BrowserCursor::Pointer);
        assert_eq!(BrowserCursor::from_css("text"), BrowserCursor::Text);
        assert_eq!(
            BrowserCursor::from_css("vertical-text"),
            BrowserCursor::Text
        );
        assert_eq!(BrowserCursor::from_css("grab"), BrowserCursor::Grab);
        assert_eq!(BrowserCursor::from_css("grabbing"), BrowserCursor::Grabbing);
        assert_eq!(
            BrowserCursor::from_css("col-resize"),
            BrowserCursor::ResizeHorizontal
        );
        assert_eq!(
            BrowserCursor::from_css("row-resize"),
            BrowserCursor::ResizeVertical
        );
        assert_eq!(
            BrowserCursor::from_css("not-allowed"),
            BrowserCursor::NotAllowed
        );
        assert_eq!(BrowserCursor::from_css("wait"), BrowserCursor::Progress);
        assert_eq!(BrowserCursor::from_css("auto"), BrowserCursor::Default);
        assert_eq!(BrowserCursor::from_css("unknown"), BrowserCursor::Default);

        assert!(is_ignorable_cdp_event(
            r#"{"method":"Network.dataReceived","params":{}}"#
        ));
        assert!(is_ignorable_cdp_event(
            r#"{"method":"Network.loadingFinished","params":{}}"#
        ));
        assert!(!is_ignorable_cdp_event(
            r#"{"method":"Page.screencastFrame","params":{}}"#
        ));
        assert!(!is_ignorable_cdp_event(
            r#"{"method":"Runtime.bindingCalled","params":{"name":"__gemaCursor"}}"#
        ));
    }

    #[test]
    fn coalesces_queued_mouse_move_and_wheel_commands() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        tx.send(BrowserCommand::MouseMove {
            x: 10.0,
            y: 10.0,
            buttons: 0,
            modifiers: 0,
        })
        .unwrap();
        tx.send(BrowserCommand::MouseMove {
            x: 42.0,
            y: 99.0,
            buttons: 1,
            modifiers: 2,
        })
        .unwrap();
        tx.send(BrowserCommand::Reload).unwrap();

        let (coalesced, carry) = coalesce_browser_command(
            BrowserCommand::MouseMove {
                x: 1.0,
                y: 2.0,
                buttons: 0,
                modifiers: 0,
            },
            &mut rx,
        );
        match coalesced {
            BrowserCommand::MouseMove {
                x,
                y,
                buttons,
                modifiers,
            } => {
                assert_eq!((x, y, buttons, modifiers), (42.0, 99.0, 1, 2));
            }
            other => panic!("expected MouseMove, got {other:?}"),
        }
        assert!(matches!(carry, Some(BrowserCommand::Reload)));

        let (wtx, mut wrx) = mpsc::unbounded_channel();
        wtx.send(BrowserCommand::Wheel {
            x: 50.0,
            y: 60.0,
            delta_x: 0.0,
            delta_y: 120.0,
            modifiers: 0,
        })
        .unwrap();
        let (wcmd, wcarry) = coalesce_browser_command(
            BrowserCommand::Wheel {
                x: 40.0,
                y: 50.0,
                delta_x: 10.0,
                delta_y: 120.0,
                modifiers: 0,
            },
            &mut wrx,
        );
        assert!(wcarry.is_none());
        match wcmd {
            BrowserCommand::Wheel {
                delta_x, delta_y, ..
            } => {
                assert_eq!((delta_x, delta_y), (10.0, 240.0));
            }
            other => panic!("expected Wheel, got {other:?}"),
        }
    }

    #[test]
    fn decode_jpeg_to_rgba_rejects_invalid_bytes_safely() {
        assert!(decode_jpeg_to_rgba(b"not-a-jpeg").is_err());
    }
}
