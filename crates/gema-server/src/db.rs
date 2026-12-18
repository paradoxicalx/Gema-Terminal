use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};

use chrono::{Duration, Utc};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::auth::{
    generate_invite_code, generate_session_token, hash_password, hash_token, verify_password,
};

#[derive(Debug, Error)]
pub enum DbError {
    #[error("{0}")]
    Validation(String),
    #[error("{0}")]
    Unauthorized(String),
    #[error("{0}")]
    Forbidden(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Conflict(String),
    #[error("Database error: {0}")]
    Internal(String),
}

impl From<rusqlite::Error> for DbError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Internal(err.to_string())
    }
}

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
    pub teams: Vec<ApiTeam>,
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
    #[serde(default)]
    pub pushed_items: Vec<ApiEncryptedItemInput>,
    #[serde(default)]
    pub key_epoch: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiSyncResponse {
    pub current_version: i64,
    pub pulled_items: Vec<ApiEncryptedItemOutput>,
}

#[derive(Debug, Clone)]
pub struct SyncOutcome {
    pub response: ApiSyncResponse,
    pub did_push: bool,
    pub key_epoch: u32,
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

#[derive(Debug, Clone)]
pub struct AuthUser {
    pub id: String,
    pub email: String,
}

#[derive(Debug, Clone)]
pub struct ServerDb {
    conn: Arc<Mutex<Connection>>,
}

impl ServerDb {
    pub fn open_file(path: &Path) -> Result<Self, DbError> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)
                .map_err(|e| DbError::Internal(format!("create db dir: {e}")))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
            }
        }
        let conn = Connection::open(path)?;
        #[cfg(unix)]
        if path.exists() {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }
        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        db.init_schema()?;
        Ok(db)
    }

    pub fn open_in_memory() -> Result<Self, DbError> {
        let conn = Connection::open_in_memory()?;
        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        db.init_schema()?;
        Ok(db)
    }

    fn init_schema(&self) -> Result<(), DbError> {
        let conn = self.conn.lock().expect("db mutex poisoned");
        conn.execute_batch(
            r#"
            PRAGMA journal_mode = WAL;
            PRAGMA foreign_keys = ON;
            PRAGMA busy_timeout = 5000;

            CREATE TABLE IF NOT EXISTS users (
                id TEXT PRIMARY KEY,
                email TEXT NOT NULL UNIQUE,
                password_hash TEXT NOT NULL,
                public_key TEXT NOT NULL,
                encrypted_private_key TEXT,
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS sessions (
                token_hash TEXT PRIMARY KEY,
                user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                device_name TEXT NOT NULL,
                created_at TEXT NOT NULL,
                expires_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS teams (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                owner_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS team_members (
                team_id TEXT NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
                user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                role TEXT NOT NULL,
                joined_at TEXT NOT NULL,
                PRIMARY KEY (team_id, user_id)
            );

            CREATE TABLE IF NOT EXISTS team_invites (
                code TEXT PRIMARY KEY,
                team_id TEXT NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
                created_by TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                created_at TEXT NOT NULL,
                expires_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS vaults (
                id TEXT PRIMARY KEY,
                team_id TEXT NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
                name TEXT NOT NULL,
                current_version INTEGER NOT NULL DEFAULT 0,
                key_epoch INTEGER NOT NULL DEFAULT 1,
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS vault_keys (
                vault_id TEXT NOT NULL REFERENCES vaults(id) ON DELETE CASCADE,
                user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                encrypted_key TEXT NOT NULL,
                role TEXT NOT NULL,
                rotation_required INTEGER NOT NULL DEFAULT 0,
                updated_at TEXT NOT NULL,
                PRIMARY KEY (vault_id, user_id)
            );

            CREATE TABLE IF NOT EXISTS vault_items (
                vault_id TEXT NOT NULL REFERENCES vaults(id) ON DELETE CASCADE,
                id TEXT NOT NULL,
                entity_type TEXT NOT NULL,
                version INTEGER NOT NULL,
                ciphertext TEXT NOT NULL,
                nonce TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                deleted INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (vault_id, id)
            );

            CREATE INDEX IF NOT EXISTS idx_vault_items_version
                ON vault_items(vault_id, version);
            CREATE INDEX IF NOT EXISTS idx_sessions_user
                ON sessions(user_id);
            "#,
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn register_user(
        &self,
        email: &str,
        password_raw: &str,
        public_key: &str,
        team_name: Option<&str>,
        encrypted_default_key: Option<&str>,
        encrypted_private_key: Option<&str>,
        device_name: Option<&str>,
        session_ttl_days: i64,
    ) -> Result<ApiAuthResponse, DbError> {
        let email_clean = email.trim().to_ascii_lowercase();
        if email_clean.is_empty() || !email_clean.contains('@') {
            return Err(DbError::Validation(
                "Valid email address is required".into(),
            ));
        }
        if password_raw.trim().is_empty() {
            return Err(DbError::Validation("Password is required".into()));
        }
        let pub_key_clean = public_key.trim();
        if pub_key_clean.is_empty() {
            return Err(DbError::Validation("Public key is required".into()));
        }

        let pw_hash = hash_password(password_raw).map_err(|e| DbError::Validation(e.into()))?;
        let token = generate_session_token();
        let tok_hash = hash_token(token.as_str());
        let now = Utc::now();
        let now_str = now.to_rfc3339();
        let exp_str = (now + Duration::days(session_ttl_days.max(1))).to_rfc3339();
        let user_id = Uuid::new_v4().to_string();
        let dev_name = device_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Gema Terminal");

        let mut conn = self.conn.lock().expect("db mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let existing: Option<String> = tx
            .query_row(
                "SELECT id FROM users WHERE email = ?1",
                params![email_clean],
                |r| r.get(0),
            )
            .optional()?;
        if existing.is_some() {
            return Err(DbError::Conflict(
                "An account with this email already exists".into(),
            ));
        }

        let enc_priv_opt = encrypted_private_key
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        tx.execute(
            "INSERT INTO users (id, email, password_hash, public_key, encrypted_private_key, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![user_id, email_clean, pw_hash, pub_key_clean, enc_priv_opt, now_str],
        )?;

        tx.execute(
            "INSERT INTO sessions (token_hash, user_id, device_name, created_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![tok_hash, user_id, dev_name, now_str, exp_str],
        )?;

        let default_team_name = team_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                let prefix = email_clean.split('@').next().unwrap_or("Personal");
                format!("{prefix}'s Team")
            });

        let team_id = Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO teams (id, name, owner_id, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![team_id, default_team_name, user_id, now_str],
        )?;
        tx.execute(
            "INSERT INTO team_members (team_id, user_id, role, joined_at) VALUES (?1, ?2, 'admin', ?3)",
            params![team_id, user_id, now_str],
        )?;

        if let Some(enc_key) = encrypted_default_key
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let vault_id = Uuid::new_v4().to_string();
            tx.execute(
                "INSERT INTO vaults (id, team_id, name, current_version, key_epoch, created_at)
                 VALUES (?1, ?2, 'Default Vault', 0, 1, ?3)",
                params![vault_id, team_id, now_str],
            )?;
            tx.execute(
                "INSERT INTO vault_keys (vault_id, user_id, encrypted_key, role, rotation_required, updated_at)
                 VALUES (?1, ?2, ?3, 'admin', 0, ?4)",
                params![vault_id, user_id, enc_key, now_str],
            )?;
        }

        let bundle = load_account_bundle(&tx, &user_id, token.as_str())?;
        tx.commit()?;
        Ok(bundle)
    }

    pub fn login_user(
        &self,
        email: &str,
        password_raw: &str,
        device_name: Option<&str>,
        session_ttl_days: i64,
    ) -> Result<ApiAuthResponse, DbError> {
        let email_clean = email.trim().to_ascii_lowercase();
        if email_clean.is_empty() || password_raw.is_empty() {
            return Err(DbError::Validation(
                "Email and password are required".into(),
            ));
        }

        let mut conn = self.conn.lock().expect("db mutex poisoned");
        let row: Option<(String, String)> = conn
            .query_row(
                "SELECT id, password_hash FROM users WHERE email = ?1",
                params![email_clean],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;

        let Some((user_id, stored_hash)) = row else {
            return Err(DbError::Unauthorized("Invalid email or password".into()));
        };

        if !verify_password(password_raw, &stored_hash) {
            return Err(DbError::Unauthorized("Invalid email or password".into()));
        }

        let token = generate_session_token();
        let tok_hash = hash_token(token.as_str());
        let now = Utc::now();
        let now_str = now.to_rfc3339();
        let exp_str = (now + Duration::days(session_ttl_days.max(1))).to_rfc3339();
        let dev_name = device_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Gema Terminal");

        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM sessions WHERE expires_at <= ?1",
            params![now_str],
        )?;
        tx.execute(
            "INSERT INTO sessions (token_hash, user_id, device_name, created_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![tok_hash, user_id, dev_name, now_str, exp_str],
        )?;
        let bundle = load_account_bundle(&tx, &user_id, token.as_str())?;
        tx.commit()?;
        Ok(bundle)
    }

    pub fn authenticate_token(&self, token: &str) -> Result<AuthUser, DbError> {
        let tok_clean = token.trim();
        if tok_clean.is_empty() {
            return Err(DbError::Unauthorized("Missing bearer token".into()));
        }
        let tok_hash = hash_token(tok_clean);
        let now_str = Utc::now().to_rfc3339();

        let conn = self.conn.lock().expect("db mutex poisoned");
        let row: Option<(String, String, String)> = conn
            .query_row(
                "SELECT u.id, u.email, s.expires_at
                 FROM sessions s
                 JOIN users u ON u.id = s.user_id
                 WHERE s.token_hash = ?1",
                params![tok_hash],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;

        let Some((id, email, expires_at)) = row else {
            return Err(DbError::Unauthorized("Invalid or expired session".into()));
        };
        if expires_at <= now_str {
            return Err(DbError::Unauthorized("Session expired".into()));
        }
        Ok(AuthUser { id, email })
    }

    pub fn get_account_bundle(
        &self,
        user_id: &str,
        token: &str,
    ) -> Result<ApiAuthResponse, DbError> {
        let conn = self.conn.lock().expect("db mutex poisoned");
        load_account_bundle(&conn, user_id, token)
    }

    pub fn set_key_backup(
        &self,
        user_id: &str,
        encrypted_private_key: &str,
    ) -> Result<(), DbError> {
        let backup = encrypted_private_key.trim();
        if backup.is_empty() {
            return Err(DbError::Validation(
                "Encrypted private key backup cannot be empty".into(),
            ));
        }

        let mut conn = self.conn.lock().expect("db mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing: Option<Option<String>> = tx
            .query_row(
                "SELECT encrypted_private_key FROM users WHERE id = ?1",
                params![user_id],
                |r| r.get(0),
            )
            .optional()?;

        let Some(current) = existing else {
            return Err(DbError::NotFound("User not found".into()));
        };
        if current.as_deref().is_some_and(|s| !s.is_empty()) {
            return Err(DbError::Conflict(
                "Private key backup is already stored on server".into(),
            ));
        }
        tx.execute(
            "UPDATE users SET encrypted_private_key = ?1 WHERE id = ?2",
            params![backup, user_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn create_vault(
        &self,
        user_id: &str,
        team_id: &str,
        name: &str,
        encrypted_key: &str,
    ) -> Result<ApiVault, DbError> {
        let clean_name = name.trim();
        let clean_key = encrypted_key.trim();
        if clean_name.is_empty() || clean_key.is_empty() {
            return Err(DbError::Validation(
                "Vault name and encryptedKey are required".into(),
            ));
        }

        let mut conn = self.conn.lock().expect("db mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let member_role: Option<String> = tx
            .query_row(
                "SELECT role FROM team_members WHERE team_id = ?1 AND user_id = ?2",
                params![team_id, user_id],
                |r| r.get(0),
            )
            .optional()?;
        if member_role.is_none() {
            return Err(DbError::Forbidden(
                "You are not a member of this team".into(),
            ));
        }

        let vault_id = Uuid::new_v4().to_string();
        let now_str = Utc::now().to_rfc3339();
        tx.execute(
            "INSERT INTO vaults (id, team_id, name, current_version, key_epoch, created_at)
             VALUES (?1, ?2, ?3, 0, 1, ?4)",
            params![vault_id, team_id, clean_name, now_str],
        )?;
        tx.execute(
            "INSERT INTO vault_keys (vault_id, user_id, encrypted_key, role, rotation_required, updated_at)
             VALUES (?1, ?2, ?3, 'admin', 0, ?4)",
            params![vault_id, user_id, clean_key, now_str],
        )?;
        tx.commit()?;

        Ok(ApiVault {
            id: vault_id,
            team_id: team_id.to_string(),
            name: clean_name.to_string(),
            encrypted_key: clean_key.to_string(),
            role: Some("admin".to_string()),
            key_epoch: Some(1),
            rotation_required: Some(false),
        })
    }

    pub fn sync_vault(
        &self,
        user_id: &str,
        vault_id: &str,
        req: &ApiSyncRequest,
    ) -> Result<SyncOutcome, DbError> {
        let mut conn = self.conn.lock().expect("db mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let vault_row: Option<(i64, u32, String)> = tx
            .query_row(
                "SELECT v.current_version, v.key_epoch, vk.role
                 FROM vaults v
                 JOIN vault_keys vk ON vk.vault_id = v.id
                 WHERE v.id = ?1 AND vk.user_id = ?2",
                params![vault_id, user_id],
                |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u32, r.get(2)?)),
            )
            .optional()?;

        let Some((mut current_version, key_epoch, role)) = vault_row else {
            return Err(DbError::Forbidden(
                "You do not have access to this vault".into(),
            ));
        };

        if let Some(req_epoch) = req.key_epoch {
            if req_epoch != key_epoch {
                return Err(DbError::Conflict(format!(
                    "Vault key epoch mismatch (client {req_epoch}, server {key_epoch}); refresh keys"
                )));
            }
        }

        if !req.pushed_items.is_empty() && !matches!(role.as_str(), "admin" | "editor") {
            return Err(DbError::Forbidden(
                "Read-only vault members cannot push changes".into(),
            ));
        }

        let pulled_items = {
            let mut stmt = tx.prepare(
                "SELECT id, entity_type, version, ciphertext, nonce, updated_at, deleted
                 FROM vault_items
                 WHERE vault_id = ?1 AND version > ?2
                 ORDER BY version ASC, id ASC",
            )?;
            let rows = stmt.query_map(params![vault_id, req.last_version.max(0)], |r| {
                Ok(ApiEncryptedItemOutput {
                    id: r.get(0)?,
                    entity_type: r.get(1)?,
                    version: r.get(2)?,
                    ciphertext: r.get(3)?,
                    nonce: r.get(4)?,
                    updated_at: r.get(5)?,
                    deleted: r.get::<_, i64>(6)? != 0,
                })
            })?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            out
        };

        let mut did_push = false;
        if !req.pushed_items.is_empty() {
            for item in &req.pushed_items {
                if item.id.trim().is_empty() || item.entity_type.trim().is_empty() {
                    return Err(DbError::Validation(
                        "Pushed items require non-empty id and entityType".into(),
                    ));
                }
            }
            current_version += 1;
            let now_str = Utc::now().to_rfc3339();
            for item in &req.pushed_items {
                tx.execute(
                    "INSERT INTO vault_items
                        (vault_id, id, entity_type, version, ciphertext, nonce, updated_at, deleted)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                     ON CONFLICT(vault_id, id) DO UPDATE SET
                        entity_type = excluded.entity_type,
                        version = excluded.version,
                        ciphertext = excluded.ciphertext,
                        nonce = excluded.nonce,
                        updated_at = excluded.updated_at,
                        deleted = excluded.deleted",
                    params![
                        vault_id,
                        item.id.trim(),
                        item.entity_type.trim(),
                        current_version,
                        item.ciphertext,
                        item.nonce,
                        now_str,
                        i64::from(item.deleted),
                    ],
                )?;
            }
            tx.execute(
                "UPDATE vaults SET current_version = ?1 WHERE id = ?2",
                params![current_version, vault_id],
            )?;
            did_push = true;
        }

        tx.commit()?;
        Ok(SyncOutcome {
            response: ApiSyncResponse {
                current_version,
                pulled_items,
            },
            did_push,
            key_epoch,
        })
    }

    pub fn create_invite(
        &self,
        user_id: &str,
        team_id: &str,
        ttl_hours: i64,
    ) -> Result<ApiInviteResponse, DbError> {
        let mut conn = self.conn.lock().expect("db mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let role: Option<String> = tx
            .query_row(
                "SELECT role FROM team_members WHERE team_id = ?1 AND user_id = ?2",
                params![team_id, user_id],
                |r| r.get(0),
            )
            .optional()?;
        if !matches!(role.as_deref(), Some("admin" | "owner")) {
            return Err(DbError::Forbidden(
                "Only team admins can generate invite codes".into(),
            ));
        }

        let code = generate_invite_code();
        let now = Utc::now();
        let now_str = now.to_rfc3339();
        let expires_at = (now + Duration::hours(ttl_hours.max(1))).to_rfc3339();

        tx.execute(
            "INSERT INTO team_invites (code, team_id, created_by, created_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![code, team_id, user_id, now_str, expires_at],
        )?;
        tx.commit()?;
        Ok(ApiInviteResponse {
            invite_code: code,
            expires_at: Some(expires_at),
        })
    }

    pub fn join_team(&self, user_id: &str, invite_code: &str) -> Result<ApiJoinResponse, DbError> {
        let code_clean = invite_code.trim().to_ascii_uppercase();
        if code_clean.is_empty() {
            return Err(DbError::Validation("Invite code is required".into()));
        }

        let mut conn = self.conn.lock().expect("db mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let invite_row: Option<(String, String, String)> = tx
            .query_row(
                "SELECT i.team_id, t.name, i.expires_at
                 FROM team_invites i
                 JOIN teams t ON t.id = i.team_id
                 WHERE UPPER(i.code) = ?1",
                params![code_clean],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;

        let Some((team_id, team_name, expires_at)) = invite_row else {
            return Err(DbError::NotFound("Invite code not found".into()));
        };

        let now_str = Utc::now().to_rfc3339();
        if expires_at <= now_str {
            return Err(DbError::Validation("Invite code has expired".into()));
        }

        tx.execute(
            "INSERT OR IGNORE INTO team_members (team_id, user_id, role, joined_at)
             VALUES (?1, ?2, 'member', ?3)",
            params![team_id, user_id, now_str],
        )?;
        tx.commit()?;

        Ok(ApiJoinResponse { team_id, team_name })
    }

    pub fn list_team_members(
        &self,
        caller_user_id: &str,
        team_id: &str,
    ) -> Result<Vec<ApiTeamMember>, DbError> {
        let conn = self.conn.lock().expect("db mutex poisoned");
        let is_member: Option<String> = conn
            .query_row(
                "SELECT role FROM team_members WHERE team_id = ?1 AND user_id = ?2",
                params![team_id, caller_user_id],
                |r| r.get(0),
            )
            .optional()?;
        if is_member.is_none() {
            return Err(DbError::Forbidden(
                "You are not a member of this team".into(),
            ));
        }

        let mut stmt = conn.prepare(
            "SELECT u.id, u.email, u.public_key, tm.role
             FROM team_members tm
             JOIN users u ON u.id = tm.user_id
             WHERE tm.team_id = ?1
             ORDER BY u.email ASC",
        )?;
        let rows = stmt.query_map(params![team_id], |r| {
            Ok(ApiTeamMember {
                id: r.get(0)?,
                email: r.get(1)?,
                public_key: r.get(2)?,
                role: r.get(3)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn share_vault_key(
        &self,
        caller_user_id: &str,
        vault_id: &str,
        target_user_id: &str,
        encrypted_key: &str,
        role: &str,
    ) -> Result<u32, DbError> {
        let clean_role = role.trim().to_ascii_lowercase();
        if !matches!(clean_role.as_str(), "admin" | "editor" | "viewer") {
            return Err(DbError::Validation(
                "Vault role must be admin, editor, or viewer".into(),
            ));
        }
        let clean_key = encrypted_key.trim();
        if clean_key.is_empty() {
            return Err(DbError::Validation("encryptedKey is required".into()));
        }

        let mut conn = self.conn.lock().expect("db mutex poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        let vault_info: Option<(String, u32)> = tx
            .query_row(
                "SELECT team_id, key_epoch FROM vaults WHERE id = ?1",
                params![vault_id],
                |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u32)),
            )
            .optional()?;
        let Some((team_id, key_epoch)) = vault_info else {
            return Err(DbError::NotFound("Vault not found".into()));
        };

        let caller_vault_role: Option<String> = tx
            .query_row(
                "SELECT role FROM vault_keys WHERE vault_id = ?1 AND user_id = ?2",
                params![vault_id, caller_user_id],
                |r| r.get(0),
            )
            .optional()?;
        let caller_team_role: Option<String> = tx
            .query_row(
                "SELECT role FROM team_members WHERE team_id = ?1 AND user_id = ?2",
                params![team_id, caller_user_id],
                |r| r.get(0),
            )
            .optional()?;

        let is_authorized = caller_vault_role.as_deref() == Some("admin")
            || (caller_vault_role.is_some()
                && matches!(caller_team_role.as_deref(), Some("admin" | "owner")));
        if !is_authorized {
            return Err(DbError::Forbidden(
                "Only vault admins can share vault keys".into(),
            ));
        }

        let target_in_team: Option<String> = tx
            .query_row(
                "SELECT role FROM team_members WHERE team_id = ?1 AND user_id = ?2",
                params![team_id, target_user_id],
                |r| r.get(0),
            )
            .optional()?;
        if target_in_team.is_none() {
            return Err(DbError::Forbidden(
                "Recipient must be a member of the vault's team first".into(),
            ));
        }

        let now_str = Utc::now().to_rfc3339();
        tx.execute(
            "INSERT INTO vault_keys (vault_id, user_id, encrypted_key, role, rotation_required, updated_at)
             VALUES (?1, ?2, ?3, ?4, 0, ?5)
             ON CONFLICT(vault_id, user_id) DO UPDATE SET
                encrypted_key = excluded.encrypted_key,
                role = excluded.role,
                rotation_required = 0,
                updated_at = excluded.updated_at",
            params![vault_id, target_user_id, clean_key, clean_role, now_str],
        )?;
        tx.commit()?;
        Ok(key_epoch)
    }

    pub fn user_has_vault_access(&self, user_id: &str, vault_id: &str) -> Result<bool, DbError> {
        let conn = self.conn.lock().expect("db mutex poisoned");
        let found: Option<String> = conn
            .query_row(
                "SELECT role FROM vault_keys WHERE vault_id = ?1 AND user_id = ?2",
                params![vault_id, user_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(found.is_some())
    }
}

fn load_account_bundle(
    conn: &Connection,
    user_id: &str,
    token: &str,
) -> Result<ApiAuthResponse, DbError> {
    let user: Option<ApiUser> = conn
        .query_row(
            "SELECT id, email, public_key, encrypted_private_key FROM users WHERE id = ?1",
            params![user_id],
            |r| {
                Ok(ApiUser {
                    id: r.get(0)?,
                    email: r.get(1)?,
                    public_key: r.get(2)?,
                    encrypted_private_key: r.get(3)?,
                })
            },
        )
        .optional()?;

    let Some(user) = user else {
        return Err(DbError::NotFound("User not found".into()));
    };

    let mut team_stmt = conn.prepare(
        "SELECT t.id, t.name, t.owner_id, tm.role
         FROM team_members tm
         JOIN teams t ON t.id = tm.team_id
         WHERE tm.user_id = ?1
         ORDER BY tm.joined_at DESC, t.created_at DESC",
    )?;
    let team_rows = team_stmt.query_map(params![user_id], |r| {
        Ok(ApiTeam {
            id: r.get(0)?,
            name: r.get(1)?,
            owner_id: r.get(2)?,
            role: r.get(3)?,
            invite_code: None,
        })
    })?;
    let mut teams = Vec::new();
    for row in team_rows {
        teams.push(row?);
    }

    let mut vault_stmt = conn.prepare(
        "SELECT v.id, v.team_id, v.name, vk.encrypted_key, vk.role, v.key_epoch, vk.rotation_required
         FROM vault_keys vk
         JOIN vaults v ON v.id = vk.vault_id
         WHERE vk.user_id = ?1
         ORDER BY v.created_at ASC",
    )?;
    let vault_rows = vault_stmt.query_map(params![user_id], |r| {
        Ok(ApiVault {
            id: r.get(0)?,
            team_id: r.get(1)?,
            name: r.get(2)?,
            encrypted_key: r.get(3)?,
            role: Some(r.get(4)?),
            key_epoch: Some(r.get::<_, i64>(5)? as u32),
            rotation_required: Some(r.get::<_, i64>(6)? != 0),
        })
    })?;
    let mut vaults = Vec::new();
    for row in vault_rows {
        vaults.push(row?);
    }

    Ok(ApiAuthResponse {
        token: token.to_string(),
        user,
        teams,
        vaults,
    })
}
