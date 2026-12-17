//! HTTP REST client compatible with Lintas Team Sync Go server (`/api/v1/...`).

use std::time::Duration;

use gema_core::GemaError;
use reqwest::Url;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiUser {
    pub id: String,
    pub email: String,
    pub public_key: String,
    pub encrypted_private_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiTeam {
    pub id: String,
    pub name: String,
    pub owner_id: String,
    pub role: String,
    pub invite_code: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiVault {
    pub id: String,
    pub team_id: String,
    pub name: String,
    pub encrypted_key: String,
    pub role: Option<String>,
    pub key_epoch: Option<u32>,
    pub rotation_required: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiAuthResponse {
    pub token: String,
    pub user: ApiUser,
    #[serde(default)]
    pub teams: Vec<ApiTeam>,
    #[serde(default)]
    pub vaults: Vec<ApiVault>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiEncryptedItemInput {
    pub id: String,
    pub entity_type: String,
    pub ciphertext: String,
    pub nonce: String,
    pub deleted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiEncryptedItemOutput {
    pub id: String,
    pub entity_type: String,
    pub version: i64,
    pub ciphertext: String,
    pub nonce: String,
    pub updated_at: String,
    pub deleted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiSyncRequest {
    pub last_version: i64,
    pub pushed_items: Vec<ApiEncryptedItemInput>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_epoch: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiSyncResponse {
    pub current_version: i64,
    #[serde(default)]
    pub pulled_items: Vec<ApiEncryptedItemOutput>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiTeamMember {
    pub id: String,
    pub email: String,
    pub public_key: String,
    pub role: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiVaultMember {
    pub user_id: String,
    pub email: String,
    pub public_key: String,
    pub team_role: String,
    pub has_key: bool,
    pub role: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiInviteResponse {
    pub invite_code: String,
    pub expires_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiJoinResponse {
    pub team_id: String,
    pub team_name: String,
}

#[derive(Deserialize)]
struct ApiErrorBody {
    error: Option<String>,
}

/// Validates and normalizes a Team Sync server address. Defaults bare hostnames to `https://`
/// and rejects unencrypted `http://` for public non-private hosts.
pub fn normalize_server_url(raw: &str) -> Result<String, GemaError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(GemaError::Validation(
            "Enter the team server address".to_string(),
        ));
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    };
    let parsed = Url::parse(&with_scheme)
        .map_err(|_| GemaError::Validation("Team server address is not a valid URL".to_string()))?;

    match parsed.scheme() {
        "https" => {}
        "http" => {
            let host = parsed.host_str().unwrap_or("");
            if !is_private_or_loopback_host(host) {
                return Err(GemaError::Validation(
                    "Use https:// for the team server; plain http:// is only allowed on localhost or private networks".to_string(),
                ));
            }
        }
        _ => {
            return Err(GemaError::Validation(
                "Team server address must use https://".to_string(),
            ));
        }
    }

    Ok(parsed.as_str().trim_end_matches('/').to_string())
}

fn is_private_or_loopback_host(host: &str) -> bool {
    let lower = host.trim_matches(['[', ']']).to_ascii_lowercase();
    if lower == "localhost"
        || lower == "::1"
        || lower.ends_with(".local")
        || lower.ends_with(".internal")
        || lower.ends_with(".lan")
        || lower.ends_with(".localhost")
    {
        return true;
    }
    if let Ok(ip) = lower.parse::<std::net::Ipv4Addr>() {
        let octets = ip.octets();
        return octets[0] == 127
            || octets[0] == 10
            || (octets[0] == 192 && octets[1] == 168)
            || (octets[0] == 172 && (16..=31).contains(&octets[1]));
    }
    false
}

/// Parameters for registering a new E2EE Team Sync account.
#[derive(Debug, Clone, Copy)]
pub struct RegisterParams<'a> {
    pub email: &'a str,
    pub password_hash: &'a str,
    pub public_key: &'a str,
    pub team_name: Option<&'a str>,
    pub encrypted_default_key: Option<&'a str>,
    pub encrypted_private_key: Option<&'a str>,
}

#[derive(Debug, Clone)]
pub struct SyncClient {
    http: reqwest::Client,
}

impl SyncClient {
    pub fn new() -> Result<Self, GemaError> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|err| {
                GemaError::Protocol(format!("failed to create sync HTTP client: {err}"))
            })?;
        Ok(Self { http })
    }

    pub async fn check_health(&self, server_url: &str) -> bool {
        let Ok(base) = normalize_server_url(server_url) else {
            return false;
        };
        self.http
            .get(format!("{base}/health"))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success())
    }

    pub async fn register(
        &self,
        server_url: &str,
        params: &RegisterParams<'_>,
    ) -> Result<ApiAuthResponse, GemaError> {
        let base = normalize_server_url(server_url)?;
        let body = serde_json::json!({
            "email": params.email,
            "password": params.password_hash,
            "publicKey": params.public_key,
            "teamName": params.team_name,
            "encryptedDefaultKey": params.encrypted_default_key,
            "encryptedPrivateKey": params.encrypted_private_key,
            "deviceName": "Gema Terminal",
        });
        let resp = self
            .http
            .post(format!("{base}/api/v1/auth/register"))
            .json(&body)
            .send()
            .await
            .map_err(|err| GemaError::Protocol(format!("Register failed: {err}")))?;
        parse_json_response(resp, "Register").await
    }

    pub async fn login(
        &self,
        server_url: &str,
        email: &str,
        password_hash: &str,
    ) -> Result<ApiAuthResponse, GemaError> {
        let base = normalize_server_url(server_url)?;
        let body = serde_json::json!({
            "email": email,
            "password": password_hash,
            "deviceName": "Gema Terminal",
        });
        let resp = self
            .http
            .post(format!("{base}/api/v1/auth/login"))
            .json(&body)
            .send()
            .await
            .map_err(|err| GemaError::Protocol(format!("Login failed: {err}")))?;
        parse_json_response(resp, "Login").await
    }

    pub async fn get_me(
        &self,
        server_url: &str,
        token: &str,
    ) -> Result<ApiAuthResponse, GemaError> {
        let base = normalize_server_url(server_url)?;
        let resp = self
            .http
            .get(format!("{base}/api/v1/auth/me"))
            .bearer_auth(token)
            .send()
            .await
            .map_err(|err| GemaError::Protocol(format!("Fetch account failed: {err}")))?;
        parse_json_response(resp, "Fetch account").await
    }

    pub async fn set_key_backup(
        &self,
        server_url: &str,
        token: &str,
        encrypted_private_key: &str,
    ) -> Result<(), GemaError> {
        let base = normalize_server_url(server_url)?;
        let resp = self
            .http
            .put(format!("{base}/api/v1/auth/key-backup"))
            .bearer_auth(token)
            .json(&serde_json::json!({ "encryptedPrivateKey": encrypted_private_key }))
            .send()
            .await
            .map_err(|err| GemaError::Protocol(format!("Key backup failed: {err}")))?;
        if resp.status().is_success() || resp.status().as_u16() == 409 {
            Ok(())
        } else {
            Err(GemaError::Protocol(format!(
                "Key backup failed ({})",
                resp.status()
            )))
        }
    }

    pub async fn create_vault(
        &self,
        server_url: &str,
        token: &str,
        team_id: &str,
        name: &str,
        encrypted_key: &str,
    ) -> Result<ApiVault, GemaError> {
        let base = normalize_server_url(server_url)?;
        let resp = self
            .http
            .post(format!("{base}/api/v1/vaults"))
            .bearer_auth(token)
            .json(&serde_json::json!({
                "teamId": team_id,
                "name": name,
                "encryptedKey": encrypted_key,
            }))
            .send()
            .await
            .map_err(|err| GemaError::Protocol(format!("Create vault failed: {err}")))?;
        parse_json_response(resp, "Create vault").await
    }

    pub async fn sync_vault(
        &self,
        server_url: &str,
        token: &str,
        vault_id: &str,
        req: &ApiSyncRequest,
    ) -> Result<ApiSyncResponse, GemaError> {
        let base = normalize_server_url(server_url)?;
        let resp = self
            .http
            .post(format!("{base}/api/v1/vaults/{vault_id}/sync"))
            .bearer_auth(token)
            .json(req)
            .send()
            .await
            .map_err(|err| GemaError::Protocol(format!("Sync failed: {err}")))?;
        parse_json_response(resp, "Sync").await
    }

    pub async fn get_invite(
        &self,
        server_url: &str,
        token: &str,
        team_id: &str,
    ) -> Result<ApiInviteResponse, GemaError> {
        let base = normalize_server_url(server_url)?;
        let resp = self
            .http
            .post(format!("{base}/api/v1/team/invite"))
            .query(&[("teamId", team_id)])
            .bearer_auth(token)
            .send()
            .await
            .map_err(|err| GemaError::Protocol(format!("Invite failed: {err}")))?;
        parse_json_response(resp, "Invite").await
    }

    pub async fn join_team(
        &self,
        server_url: &str,
        token: &str,
        invite_code: &str,
    ) -> Result<ApiJoinResponse, GemaError> {
        let base = normalize_server_url(server_url)?;
        let resp = self
            .http
            .post(format!("{base}/api/v1/team/join"))
            .bearer_auth(token)
            .json(&serde_json::json!({ "inviteCode": invite_code.trim() }))
            .send()
            .await
            .map_err(|err| GemaError::Protocol(format!("Join team failed: {err}")))?;
        parse_json_response(resp, "Join team").await
    }

    pub async fn get_team_members(
        &self,
        server_url: &str,
        token: &str,
        team_id: &str,
    ) -> Result<Vec<ApiTeamMember>, GemaError> {
        let base = normalize_server_url(server_url)?;
        let resp = self
            .http
            .get(format!("{base}/api/v1/team/members"))
            .query(&[("teamId", team_id)])
            .bearer_auth(token)
            .send()
            .await
            .map_err(|err| GemaError::Protocol(format!("List members failed: {err}")))?;
        parse_json_response(resp, "List members").await
    }

    pub async fn share_vault_key(
        &self,
        server_url: &str,
        token: &str,
        vault_id: &str,
        user_id: &str,
        encrypted_key: &str,
        role: &str,
    ) -> Result<(), GemaError> {
        let base = normalize_server_url(server_url)?;
        let resp = self
            .http
            .post(format!("{base}/api/v1/vaults/{vault_id}/share-key"))
            .bearer_auth(token)
            .json(&serde_json::json!({
                "userId": user_id,
                "encryptedKey": encrypted_key,
                "role": role,
            }))
            .send()
            .await
            .map_err(|err| GemaError::Protocol(format!("Share key failed: {err}")))?;
        if resp.status().is_success() {
            Ok(())
        } else {
            let status = resp.status();
            let err_msg = resp
                .json::<ApiErrorBody>()
                .await
                .ok()
                .and_then(|e| e.error)
                .unwrap_or_else(|| format!("Share key failed ({status})"));
            Err(GemaError::Protocol(err_msg))
        }
    }
}

async fn parse_json_response<T: for<'de> Deserialize<'de>>(
    resp: reqwest::Response,
    op: &str,
) -> Result<T, GemaError> {
    let status = resp.status();
    if status.is_success() {
        return resp
            .json::<T>()
            .await
            .map_err(|err| GemaError::Protocol(format!("{op} response JSON invalid: {err}")));
    }
    if status.as_u16() == 401 {
        return Err(GemaError::AuthFailed(format!(
            "{op} unauthorized (401): please sign in again"
        )));
    }
    let body_text = resp.text().await.unwrap_or_default();
    let msg = serde_json::from_str::<ApiErrorBody>(&body_text)
        .ok()
        .and_then(|b| b.error)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("{op} failed ({status})"));
    Err(GemaError::Protocol(msg))
}
