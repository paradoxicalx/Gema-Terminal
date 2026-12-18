use std::sync::Arc;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use gema_server::auth::AuthRateLimiter;
use gema_server::config::ServerConfig;
use gema_server::db::ServerDb;
use gema_server::routes::AppState;
use gema_server::serve;
use gema_server::share_hub::ShareHub;
use gema_server::ws_hub::WsHub;
use gema_storage::{InMemorySecretStore, VaultStore};
use gema_sync::engine::register_account;
use gema_sync::share::{
    create_terminal_share, run_share_host_session, stop_terminal_share, update_terminal_share_mode,
    CreateShareRequest, ShareAccessMode, ShareHostInbound, ShareHostOutbound,
};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message as WsMessage;

async fn spawn_share_server() -> (String, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("gema-share-e2e.db");
    let cfg = ServerConfig::for_test(db_path.clone());
    let db = ServerDb::open_file(&db_path).expect("open db");
    let state = AppState {
        rate_limiter: AuthRateLimiter::new(50),
        config: cfg,
        db,
        ws_hub: WsHub::new(),
        share_hub: ShareHub::new(),
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = serve(listener, state).await;
    });
    (format!("http://{addr}"), dir)
}

#[tokio::test]
async fn public_share_view_only_blocks_input_passcode_and_live_toggle_to_interactive() {
    let (base_url, _dir) = spawn_share_server().await;

    let store = VaultStore::open_in_memory(Arc::new(InMemorySecretStore::new())).expect("store");
    let _cfg = register_account(
        &store,
        &base_url,
        "owner@example.com",
        "StrongPass!2026",
        "Ops",
    )
    .await
    .expect("register");
    let token = store
        .get_sync_token()
        .expect("token lookup")
        .expect("bearer token");

    let created = create_terminal_share(
        &base_url,
        token.as_str(),
        &CreateShareRequest {
            title: "prod-web-01".into(),
            cols: 100,
            rows: 32,
            mode: ShareAccessMode::ViewOnly,
            ttl_minutes: 30,
            passcode: Some("pin99".into()),
        },
    )
    .await
    .expect("create share");
    assert_eq!(created.mode, ShareAccessMode::ViewOnly);

    // Public viewer HTML is served directly with zero external CDN dependencies
    let http = reqwest::Client::new();
    let html = http
        .get(&created.public_url)
        .send()
        .await
        .expect("fetch viewer html")
        .text()
        .await
        .expect("html text");
    assert!(html.contains("Gema Live"));
    assert!(!html.contains("http://"));
    assert!(!html.contains("https://"));

    // Start host relay and push initial output
    let (out_tx, out_rx) = mpsc::unbounded_channel::<ShareHostOutbound>();
    let (in_tx, mut in_rx) = mpsc::unbounded_channel::<ShareHostInbound>();
    let host_task = tokio::spawn(run_share_host_session(
        base_url.clone(),
        created.share_id.clone(),
        created.host_token.clone(),
        out_rx,
        in_tx,
    ));
    tokio::time::sleep(Duration::from_millis(80)).await;
    out_tx
        .send(ShareHostOutbound::Output(
            b"Welcome to prod-01\r\n".to_vec(),
        ))
        .expect("send initial output");
    tokio::time::sleep(Duration::from_millis(60)).await;

    let ws_base = base_url.replacen("http://", "ws://", 1);

    // Wrong passcode is rejected fail-closed
    let bad_ws = connect_async(format!(
        "{ws_base}/api/v1/shares/{}/ws/viewer?passcode=wrong",
        created.share_id
    ))
    .await;
    assert!(bad_ws.is_err());

    // Correct passcode connects and receives history in `init`
    let (mut viewer_ws, _) = connect_async(format!(
        "{ws_base}/api/v1/shares/{}/ws/viewer?passcode=pin99",
        created.share_id
    ))
    .await
    .expect("viewer ws connects");

    let init_txt = match viewer_ws.next().await.expect("init msg").expect("ok") {
        WsMessage::Text(t) => t.to_string(),
        other => panic!("expected text init frame, got {other:?}"),
    };
    assert!(init_txt.contains("\"type\":\"init\""));
    assert!(init_txt.contains(&STANDARD.encode(b"Welcome to prod-01\r\n")));

    // Host sees viewer count update
    let host_ev = tokio::time::timeout(Duration::from_secs(2), in_rx.recv())
        .await
        .expect("host timeout")
        .expect("host ev");
    assert_eq!(host_ev, ShareHostInbound::ViewerCount(1));

    // Viewer attempts to type while View-Only -> blocked by server!
    let blocked_payload = serde_json::json!({
        "type": "input",
        "data": STANDARD.encode(b"ls\r"),
    });
    viewer_ws
        .send(WsMessage::Text(blocked_payload.to_string().into()))
        .await
        .expect("send blocked input");

    let mut saw_error = false;
    for _ in 0..3 {
        if let Some(Ok(WsMessage::Text(msg))) =
            tokio::time::timeout(Duration::from_secs(1), viewer_ws.next())
                .await
                .ok()
                .flatten()
        {
            if msg.contains("\"type\":\"error\"") && msg.contains("View-Only") {
                saw_error = true;
                break;
            }
        }
    }
    assert!(saw_error, "viewer must receive View-Only rejection");
    assert!(
        in_rx.try_recv().is_err(),
        "host must never receive input in View-Only"
    );

    // Host switches to Interactive live
    let next_mode = update_terminal_share_mode(
        &base_url,
        token.as_str(),
        &created.share_id,
        ShareAccessMode::Interactive,
    )
    .await
    .expect("toggle interactive");
    assert_eq!(next_mode, ShareAccessMode::Interactive);

    // Wait for mode change frame on viewer + host
    let mut viewer_saw_interactive = false;
    for _ in 0..3 {
        if let Some(Ok(WsMessage::Text(msg))) =
            tokio::time::timeout(Duration::from_secs(2), viewer_ws.next())
                .await
                .ok()
                .flatten()
        {
            if msg.contains("\"type\":\"mode\"") && msg.contains("\"interactive\"") {
                viewer_saw_interactive = true;
                break;
            }
        }
    }
    assert!(viewer_saw_interactive);

    let mut host_saw_mode = false;
    for _ in 0..3 {
        if let Ok(Some(ev)) = tokio::time::timeout(Duration::from_secs(2), in_rx.recv()).await {
            if ev == ShareHostInbound::ModeChanged(ShareAccessMode::Interactive) {
                host_saw_mode = true;
                break;
            }
        }
    }
    assert!(host_saw_mode);

    // Viewer sends keystrokes in Interactive mode -> reaches host intact
    let ok_payload = serde_json::json!({
        "type": "input",
        "data": STANDARD.encode(b"ls\r"),
    });
    viewer_ws
        .send(WsMessage::Text(ok_payload.to_string().into()))
        .await
        .expect("send interactive input");

    let forwarded = tokio::time::timeout(Duration::from_secs(2), in_rx.recv())
        .await
        .expect("forwarded timeout")
        .expect("forwarded ev");
    assert_eq!(forwarded, ShareHostInbound::ViewerInput(b"ls\r".to_vec()));

    // Host revokes share -> viewer receives `ended` and info returns 404
    stop_terminal_share(&base_url, token.as_str(), &created.share_id)
        .await
        .expect("stop share");

    let mut viewer_saw_ended = false;
    for _ in 0..4 {
        if let Some(Ok(WsMessage::Text(msg))) =
            tokio::time::timeout(Duration::from_secs(2), viewer_ws.next())
                .await
                .ok()
                .flatten()
        {
            if msg.contains("\"type\":\"ended\"") {
                viewer_saw_ended = true;
                break;
            }
        }
    }
    assert!(viewer_saw_ended);

    let info_resp = http
        .get(format!(
            "{base_url}/api/v1/shares/{}/info",
            created.share_id
        ))
        .send()
        .await
        .expect("info after stop");
    assert_eq!(info_resp.status().as_u16(), 404);

    let _ = out_tx.send(ShareHostOutbound::Stop);
    let _ = host_task.await;
}
