use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast::error::RecvError;

use crate::auth::AuthRateLimiter;
use crate::config::ServerConfig;
use crate::db::{
    ApiAuthResponse, ApiInviteResponse, ApiJoinResponse, ApiSyncRequest, ApiSyncResponse,
    ApiTeamMember, ApiVault, AuthUser, DbError, ServerDb,
};
use crate::ws_hub::WsHub;

#[derive(Clone)]
pub struct AppState {
    pub config: ServerConfig,
    pub db: ServerDb,
    pub ws_hub: WsHub,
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

pub fn build_router(state: AppState) -> Router {
    let max_body = state.config.max_body_bytes;
    Router::new()
        .route("/health", get(health))
        .route("/healthz", get(health))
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
