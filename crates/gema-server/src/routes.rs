use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use base64::engine::general_purpose::STANDARD as BASE64_STD;
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast::error::RecvError;

use crate::auth::AuthRateLimiter;
use crate::config::ServerConfig;
use crate::db::{
    ApiAuthResponse, ApiInviteResponse, ApiJoinResponse, ApiSyncRequest, ApiSyncResponse,
    ApiTeamMember, ApiVault, AuthUser, DbError, ServerDb,
};
use crate::share_hub::{CreateShareParams, ShareHub, ShareHubError, ShareMode, ShareRoom};
use crate::ws_hub::WsHub;

const SHARE_VIEWER_HTML: &str = include_str!("share_viewer.html");

#[derive(Clone)]
pub struct AppState {
    pub config: ServerConfig,
    pub db: ServerDb,
    pub ws_hub: WsHub,
    pub share_hub: ShareHub,
    pub rate_limiter: AuthRateLimiter,
}

#[derive(Serialize)]
struct ErrorBody {
    error: String,
}

#[derive(Serialize)]
struct HealthBody {
    status: &'static str,
    service: &'static str,
}

struct ApiErr(StatusCode, String);

impl From<DbError> for ApiErr {
    fn from(err: DbError) -> Self {
        let status = match err {
            DbError::Validation(_) => StatusCode::BAD_REQUEST,
            DbError::Unauthorized(_) => StatusCode::UNAUTHORIZED,
            DbError::Forbidden(_) => StatusCode::FORBIDDEN,
            DbError::NotFound(_) => StatusCode::NOT_FOUND,
            DbError::Conflict(_) => StatusCode::CONFLICT,
            DbError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        let msg = match status {
            StatusCode::INTERNAL_SERVER_ERROR => "Internal server error".to_string(),
            _ => err.to_string(),
        };
        Self(status, msg)
    }
}

impl From<ShareHubError> for ApiErr {
    fn from(err: ShareHubError) -> Self {
        match err {
            ShareHubError::NotFound(m) => Self(StatusCode::NOT_FOUND, m.to_string()),
            ShareHubError::Forbidden(m) => Self(StatusCode::FORBIDDEN, m.to_string()),
            ShareHubError::Validation(m) => Self(StatusCode::BAD_REQUEST, m.to_string()),
        }
    }
}

impl IntoResponse for ApiErr {
    fn into_response(self) -> Response {
        (self.0, Json(ErrorBody { error: self.1 })).into_response()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RegisterBody {
    email: String,
    password: String,
    public_key: String,
    team_name: Option<String>,
    encrypted_default_key: Option<String>,
    encrypted_private_key: Option<String>,
    device_name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginBody {
    email: String,
    password: String,
    device_name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct KeyBackupBody {
    encrypted_private_key: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateVaultBody {
    team_id: String,
    name: String,
    encrypted_key: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct JoinBody {
    invite_code: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShareKeyBody {
    user_id: String,
    encrypted_key: String,
    role: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TeamQuery {
    team_id: String,
}

#[derive(Deserialize)]
struct WsQuery {
    token: Option<String>,
}

#[derive(Deserialize)]
struct ShareViewerQuery {
    passcode: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateShareBody {
    title: String,
    cols: u16,
    rows: u16,
    mode: ShareMode,
    ttl_minutes: u64,
    #[serde(default)]
    passcode: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CreateShareResponse {
    share_id: String,
    public_path: String,
    host_token: String,
    mode: ShareMode,
    expires_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateShareBody {
    mode: ShareMode,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UpdateShareResponse {
    mode: ShareMode,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ShareInfoResponse {
    share_id: String,
    title: String,
    mode: ShareMode,
    cols: u16,
    rows: u16,
    requires_passcode: bool,
    viewer_count: usize,
    expires_at: String,
}

pub fn build_router(state: AppState) -> Router {
    let max_body = state.config.max_body_bytes;
    Router::new()
        .route("/health", get(health))
        .route("/healthz", get(health))
        .route("/s/{share_id}", get(share_viewer_page))
        .route("/api/v1/auth/register", post(register))
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/me", get(get_me))
        .route("/api/v1/auth/key-backup", put(put_key_backup))
        .route("/api/v1/vaults", post(create_vault))
        .route("/api/v1/vaults/{vault_id}/sync", post(sync_vault))
        .route("/api/v1/vaults/{vault_id}/share-key", post(share_key))
        .route("/api/v1/vaults/{vault_id}/ws", get(vault_ws))
        .route("/api/v1/team/invite", post(create_invite))
        .route("/api/v1/team/join", post(join_team))
        .route("/api/v1/team/members", get(list_members))
        .route("/api/v1/shares", post(create_share))
        .route("/api/v1/shares/{share_id}", patch(update_share))
        .route("/api/v1/shares/{share_id}", delete(delete_share))
        .route("/api/v1/shares/{share_id}/info", get(get_share_info))
        .route("/api/v1/shares/{share_id}/ws/host", get(share_host_ws))
        .route("/api/v1/shares/{share_id}/ws/viewer", get(share_viewer_ws))
        .layer(DefaultBodyLimit::max(max_body))
        .with_state(state)
}

async fn health() -> Json<HealthBody> {
    Json(HealthBody {
        status: "ok",
        service: "gema-server",
    })
}

fn extract_bearer_token(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let mut parts = raw.splitn(2, ' ');
    let scheme = parts.next()?.trim();
    let tok = parts.next()?.trim();
    if scheme.eq_ignore_ascii_case("bearer") && !tok.is_empty() {
        Some(tok.to_string())
    } else {
        None
    }
}

async fn authenticate_headers(
    db: &ServerDb,
    headers: &HeaderMap,
) -> Result<(AuthUser, String), ApiErr> {
    let token = extract_bearer_token(headers)
        .ok_or_else(|| ApiErr(StatusCode::UNAUTHORIZED, "Missing bearer token".into()))?;
    let db = db.clone();
    let tok_clone = token.clone();
    let user = tokio::task::spawn_blocking(move || db.authenticate_token(&tok_clone))
        .await
        .map_err(|e| ApiErr(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    Ok((user, token))
}

async fn register(
    State(state): State<AppState>,
    Json(body): Json<RegisterBody>,
) -> Result<Json<ApiAuthResponse>, ApiErr> {
    if !state.config.allow_registration {
        return Err(ApiErr(
            StatusCode::FORBIDDEN,
            "Registration is disabled on this server".into(),
        ));
    }
    let rate_key = format!("reg:{}", body.email.trim().to_ascii_lowercase());
    if !state.rate_limiter.allow(&rate_key) {
        return Err(ApiErr(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many registration attempts; please retry shortly".into(),
        ));
    }

    let db = state.db.clone();
    let ttl_days = state.config.session_ttl_days;
    let resp = tokio::task::spawn_blocking(move || {
        db.register_user(
            &body.email,
            &body.password,
            &body.public_key,
            body.team_name.as_deref(),
            body.encrypted_default_key.as_deref(),
            body.encrypted_private_key.as_deref(),
            body.device_name.as_deref(),
            ttl_days,
        )
    })
    .await
    .map_err(|e| ApiErr(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;

    tracing::info!(user_id = %resp.user.id, "registered sync user");
    Ok(Json(resp))
}

async fn login(
    State(state): State<AppState>,
    Json(body): Json<LoginBody>,
) -> Result<Json<ApiAuthResponse>, ApiErr> {
    let rate_key = format!("login:{}", body.email.trim().to_ascii_lowercase());
    if !state.rate_limiter.allow(&rate_key) {
        return Err(ApiErr(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many login attempts; please retry shortly".into(),
        ));
    }

    let db = state.db.clone();
    let ttl_days = state.config.session_ttl_days;
    let resp = tokio::task::spawn_blocking(move || {
        db.login_user(
            &body.email,
            &body.password,
            body.device_name.as_deref(),
            ttl_days,
        )
    })
    .await
    .map_err(|e| ApiErr(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;

    tracing::info!(user_id = %resp.user.id, "sync user signed in");
    Ok(Json(resp))
}

async fn get_me(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<ApiAuthResponse>, ApiErr> {
    let (user, token) = authenticate_headers(&state.db, &headers).await?;
    let db = state.db.clone();
    let resp = tokio::task::spawn_blocking(move || db.get_account_bundle(&user.id, &token))
        .await
        .map_err(|e| ApiErr(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    Ok(Json(resp))
}

async fn put_key_backup(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<KeyBackupBody>,
) -> Result<StatusCode, ApiErr> {
    let (user, _) = authenticate_headers(&state.db, &headers).await?;
    let db = state.db.clone();
    tokio::task::spawn_blocking(move || db.set_key_backup(&user.id, &body.encrypted_private_key))
        .await
        .map_err(|e| ApiErr(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    Ok(StatusCode::NO_CONTENT)
}

async fn create_vault(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CreateVaultBody>,
) -> Result<Json<ApiVault>, ApiErr> {
    let (user, _) = authenticate_headers(&state.db, &headers).await?;
    let db = state.db.clone();
    let vault = tokio::task::spawn_blocking(move || {
        db.create_vault(&user.id, &body.team_id, &body.name, &body.encrypted_key)
    })
    .await
    .map_err(|e| ApiErr(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    Ok(Json(vault))
}

async fn sync_vault(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(vault_id): Path<String>,
    Json(req): Json<ApiSyncRequest>,
) -> Result<Json<ApiSyncResponse>, ApiErr> {
    let (user, _) = authenticate_headers(&state.db, &headers).await?;
    let db = state.db.clone();
    let vid = vault_id.clone();
    let outcome = tokio::task::spawn_blocking(move || db.sync_vault(&user.id, &vid, &req))
        .await
        .map_err(|e| ApiErr(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;

    if outcome.did_push {
        state.ws_hub.notify_vault_updated(
            &vault_id,
            outcome.response.current_version,
            outcome.key_epoch,
        );
    }

    Ok(Json(outcome.response))
}

async fn share_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(vault_id): Path<String>,
    Json(body): Json<ShareKeyBody>,
) -> Result<StatusCode, ApiErr> {
    let (user, _) = authenticate_headers(&state.db, &headers).await?;
    let db = state.db.clone();
    let vid = vault_id.clone();
    tokio::task::spawn_blocking(move || {
        db.share_vault_key(
            &user.id,
            &vid,
            &body.user_id,
            &body.encrypted_key,
            &body.role,
        )
    })
    .await
    .map_err(|e| ApiErr(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    Ok(StatusCode::NO_CONTENT)
}

async fn create_invite(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TeamQuery>,
) -> Result<Json<ApiInviteResponse>, ApiErr> {
    let (user, _) = authenticate_headers(&state.db, &headers).await?;
    let db = state.db.clone();
    let ttl_hours = state.config.invite_ttl_hours;
    let invite =
        tokio::task::spawn_blocking(move || db.create_invite(&user.id, &query.team_id, ttl_hours))
            .await
            .map_err(|e| ApiErr(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    Ok(Json(invite))
}

async fn join_team(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<JoinBody>,
) -> Result<Json<ApiJoinResponse>, ApiErr> {
    let (user, _) = authenticate_headers(&state.db, &headers).await?;
    let db = state.db.clone();
    let joined = tokio::task::spawn_blocking(move || db.join_team(&user.id, &body.invite_code))
        .await
        .map_err(|e| ApiErr(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    Ok(Json(joined))
}

async fn list_members(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TeamQuery>,
) -> Result<Json<Vec<ApiTeamMember>>, ApiErr> {
    let (user, _) = authenticate_headers(&state.db, &headers).await?;
    let db = state.db.clone();
    let members =
        tokio::task::spawn_blocking(move || db.list_team_members(&user.id, &query.team_id))
            .await
            .map_err(|e| ApiErr(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;
    Ok(Json(members))
}

async fn vault_ws(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(vault_id): Path<String>,
    Query(query): Query<WsQuery>,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiErr> {
    let token = query
        .token
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .or_else(|| extract_bearer_token(&headers))
        .ok_or_else(|| {
            ApiErr(
                StatusCode::UNAUTHORIZED,
                "Missing WebSocket auth token".into(),
            )
        })?;

    let db = state.db.clone();
    let vid = vault_id.clone();
    let has_access = tokio::task::spawn_blocking(move || {
        let user = db.authenticate_token(&token)?;
        db.user_has_vault_access(&user.id, &vid)
    })
    .await
    .map_err(|e| ApiErr(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))??;

    if !has_access {
        return Err(ApiErr(
            StatusCode::FORBIDDEN,
            "You do not have access to this vault".into(),
        ));
    }

    Ok(ws.on_upgrade(move |socket| handle_vault_socket(socket, state.ws_hub, vault_id)))
}

async fn handle_vault_socket(socket: WebSocket, ws_hub: WsHub, vault_id: String) {
    let mut rx = ws_hub.subscribe(&vault_id);
    let (mut sender, mut receiver) = socket.split();

    let mut send_task = tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(msg) => {
                    if sender.send(WsMessage::Text(msg.into())).await.is_err() {
                        break;
                    }
                }
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => break,
            }
        }
    });

    let mut recv_task = tokio::spawn(async move {
        while let Some(Ok(frame)) = receiver.next().await {
            if matches!(frame, WsMessage::Close(_)) {
                break;
            }
        }
    });

    tokio::select! {
        _ = &mut send_task => recv_task.abort(),
        _ = &mut recv_task => send_task.abort(),
    }
}

async fn create_share(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CreateShareBody>,
) -> Result<(StatusCode, Json<CreateShareResponse>), ApiErr> {
    let (user, _) = authenticate_headers(&state.db, &headers).await?;
    let created = state.share_hub.create_share(CreateShareParams {
        owner_user_id: user.id,
        title: body.title,
        cols: body.cols,
        rows: body.rows,
        mode: body.mode,
        ttl_minutes: body.ttl_minutes,
        passcode: body.passcode.as_deref(),
    })?;
    let share_id = created.room.id.clone();
    Ok((
        StatusCode::CREATED,
        Json(CreateShareResponse {
            public_path: format!("/s/{share_id}"),
            share_id,
            host_token: created.host_token,
            mode: created.mode,
            expires_at: created.expires_at,
        }),
    ))
}

async fn update_share(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(share_id): Path<String>,
    Json(body): Json<UpdateShareBody>,
) -> Result<Json<UpdateShareResponse>, ApiErr> {
    let (user, _) = authenticate_headers(&state.db, &headers).await?;
    let mode = state
        .share_hub
        .update_mode(&share_id, &user.id, body.mode)?;
    Ok(Json(UpdateShareResponse { mode }))
}

async fn delete_share(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(share_id): Path<String>,
) -> Result<StatusCode, ApiErr> {
    let (user, _) = authenticate_headers(&state.db, &headers).await?;
    state
        .share_hub
        .stop_share(&share_id, Some(&user.id), "Stopped by host")?;
    Ok(StatusCode::NO_CONTENT)
}

async fn get_share_info(
    State(state): State<AppState>,
    Path(share_id): Path<String>,
) -> Result<Json<ShareInfoResponse>, ApiErr> {
    let room = state
        .share_hub
        .get_active(&share_id)
        .ok_or(ShareHubError::NotFound("Share session not found"))?;
    Ok(Json(ShareInfoResponse {
        share_id: room.id.clone(),
        title: room.title.clone(),
        mode: room.mode(),
        cols: room.cols.load(std::sync::atomic::Ordering::Relaxed),
        rows: room.rows.load(std::sync::atomic::Ordering::Relaxed),
        requires_passcode: room.requires_passcode(),
        viewer_count: room.viewer_count(),
        expires_at: room.expires_at_iso.clone(),
    }))
}

async fn share_viewer_page() -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (header::X_FRAME_OPTIONS, "DENY"),
        ],
        SHARE_VIEWER_HTML,
    )
        .into_response()
}

async fn share_host_ws(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(share_id): Path<String>,
    Query(query): Query<WsQuery>,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiErr> {
    let token = query
        .token
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .or_else(|| extract_bearer_token(&headers))
        .ok_or_else(|| ApiErr(StatusCode::UNAUTHORIZED, "Missing share host token".into()))?;

    let room = state
        .share_hub
        .get_active(&share_id)
        .ok_or(ShareHubError::NotFound("Share session not found"))?;
    if !room.verify_host_token(&token) {
        return Err(ApiErr(
            StatusCode::FORBIDDEN,
            "Invalid share host token".into(),
        ));
    }

    let hub = state.share_hub.clone();
    Ok(ws.on_upgrade(move |socket| handle_share_host_socket(socket, hub, room)))
}

async fn handle_share_host_socket(
    socket: WebSocket,
    hub: ShareHub,
    room: std::sync::Arc<ShareRoom>,
) {
    let mut rx = room.subscribe_host();
    let (mut sender, mut receiver) = socket.split();

    let mut send_task = tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(msg) => {
                    if sender.send(WsMessage::Text(msg.into())).await.is_err() {
                        break;
                    }
                }
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => break,
            }
        }
    });

    let room_in = room.clone();
    let mut recv_task = tokio::spawn(async move {
        #[derive(Deserialize)]
        struct HostFrame {
            #[serde(rename = "type")]
            kind: String,
            data: Option<String>,
            cols: Option<u16>,
            rows: Option<u16>,
            mode: Option<ShareMode>,
        }
        while let Some(Ok(frame)) = receiver.next().await {
            match frame {
                WsMessage::Text(txt) => {
                    let Ok(parsed) = serde_json::from_str::<HostFrame>(&txt) else {
                        continue;
                    };
                    match parsed.kind.as_str() {
                        "output" => {
                            if let Some(b64) = parsed.data {
                                if let Ok(bytes) = BASE64_STD.decode(b64.as_bytes()) {
                                    room_in.push_output(&bytes);
                                }
                            }
                        }
                        "resize" => {
                            if let (Some(c), Some(r)) = (parsed.cols, parsed.rows) {
                                room_in.set_size(c, r);
                            }
                        }
                        "mode" => {
                            if let Some(next_mode) = parsed.mode {
                                room_in.set_mode_internal(next_mode);
                            }
                        }
                        _ => {}
                    }
                }
                WsMessage::Close(_) => break,
                _ => {}
            }
        }
    });

    tokio::select! {
        _ = &mut send_task => recv_task.abort(),
        _ = &mut recv_task => send_task.abort(),
    }

    let _ = hub.stop_share(&room.id, None, "Host disconnected");
}

struct ViewerDropGuard {
    room: std::sync::Arc<ShareRoom>,
}

impl Drop for ViewerDropGuard {
    fn drop(&mut self) {
        self.room.viewer_left();
    }
}

async fn share_viewer_ws(
    State(state): State<AppState>,
    Path(share_id): Path<String>,
    Query(query): Query<ShareViewerQuery>,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiErr> {
    let room = state
        .share_hub
        .get_active(&share_id)
        .ok_or(ShareHubError::NotFound("Share session not found"))?;

    if room.requires_passcode() {
        let rate_key = format!("share-passcode:{share_id}");
        if !state.rate_limiter.allow(&rate_key) {
            return Err(ApiErr(
                StatusCode::TOO_MANY_REQUESTS,
                "Too many passcode attempts; try again later".into(),
            ));
        }
        if !room.verify_passcode(query.passcode.as_deref()) {
            return Err(ApiErr(
                StatusCode::FORBIDDEN,
                "Invalid share passcode".into(),
            ));
        }
    }

    Ok(ws.on_upgrade(move |socket| handle_share_viewer_socket(socket, room)))
}

async fn handle_share_viewer_socket(socket: WebSocket, room: std::sync::Arc<ShareRoom>) {
    let _guard = ViewerDropGuard { room: room.clone() };
    let viewers = room.viewer_joined();
    let mut rx = room.subscribe_viewer();
    let (mut sender, mut receiver) = socket.split();

    let init_frame = serde_json::json!({
        "type": "init",
        "title": room.title,
        "mode": room.mode().as_str(),
        "cols": room.cols.load(std::sync::atomic::Ordering::Relaxed),
        "rows": room.rows.load(std::sync::atomic::Ordering::Relaxed),
        "viewers": viewers,
        "history": BASE64_STD.encode(room.history_bytes()),
    });
    if sender
        .send(WsMessage::Text(init_frame.to_string().into()))
        .await
        .is_err()
    {
        return;
    }

    let (direct_tx, mut direct_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let mut send_task = tokio::spawn(async move {
        loop {
            tokio::select! {
                ev = rx.recv() => match ev {
                    Ok(msg) => {
                        if sender.send(WsMessage::Text(msg.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(RecvError::Lagged(_)) => continue,
                    Err(RecvError::Closed) => break,
                },
                direct = direct_rx.recv() => match direct {
                    Some(msg) => {
                        if sender.send(WsMessage::Text(msg.into())).await.is_err() {
                            break;
                        }
                    }
                    None => break,
                }
            }
        }
    });

    let room_in = room.clone();
    let mut recv_task = tokio::spawn(async move {
        #[derive(Deserialize)]
        struct ViewerFrame {
            #[serde(rename = "type")]
            kind: String,
            data: Option<String>,
        }
        while let Some(Ok(frame)) = receiver.next().await {
            match frame {
                WsMessage::Text(txt) => {
                    let Ok(parsed) = serde_json::from_str::<ViewerFrame>(&txt) else {
                        continue;
                    };
                    if parsed.kind == "input" {
                        if let Some(b64) = parsed.data {
                            if let Ok(bytes) = BASE64_STD.decode(b64.as_bytes()) {
                                if let Err(msg) = room_in.forward_viewer_input(&bytes) {
                                    let err_json = serde_json::json!({
                                        "type": "error",
                                        "message": msg,
                                    });
                                    let _ = direct_tx.send(err_json.to_string());
                                }
                            }
                        }
                    }
                }
                WsMessage::Close(_) => break,
                _ => {}
            }
        }
    });

    tokio::select! {
        _ = &mut send_task => recv_task.abort(),
        _ = &mut recv_task => send_task.abort(),
    }
}
