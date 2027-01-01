//! Repository operations over SQLite metadata and OS keychain secrets.

use std::collections::HashSet;
use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};

use chrono::{Duration as ChronoDuration, Utc};
use gema_core::credentials::{
    resolve_host_connection, resolve_jump_chain, ResolvedConnection, ResolvedSecrets,
};
use gema_core::domain::{
    BackspaceMode, BrowserProfile, BrowserProfileInput, Group, GroupInput, Host, HostInput, Id,
    Identity, IdentityInput, KeyType, KnownHost, KnownHostEntry, Note, NoteInput, PortForward,
    PortForwardInput, PortForwardType, ProxyType, RemoteDesktop, RemoteDesktopInput,
    RemoteProtocol, SecretUpdate, SessionLog, SessionLogInput, SessionLogPruneResult,
    SessionLogType, Settings, Snippet, SnippetInput, SshKey, SshKeyInput, SyncTombstone,
    TeamConfig, TeamVault,
};
use gema_core::host_key::{check_host_key, HostKeyCheck};
use gema_core::quick_connect::normalize_host_address;
use gema_core::GemaError;
use rusqlite::{params, Connection, OptionalExtension, Row};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::migrations::initialize_and_migrate;
use crate::secrets::{
    host_password_key, host_proxy_password_key, host_telnet_password_key, identity_password_key,
    key_passphrase_key, key_private_key, legacy_remote_desktop_password_key,
    remote_desktop_password_key, SecretStore,
};

const AI_API_KEY_SECRET: &str = "gema:ai:api_key";
const APP_LOCK_SECRET: &str = "gema:app_lock";
const APP_LOCK_TEXT: &str = "gema app lock";

/// What a password for the app lock turned out to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockCheck {
    Right,
    Wrong,
    /// The keychain works, but has no password for the lock.
    NoPassword,
}

/// A text that only the right password can decrypt. The password itself is not kept.
#[derive(serde::Serialize, serde::Deserialize)]
struct LockVerifier {
    kdf: gema_crypto::export_crypto::KdfParams,
    sealed: String,
}
const SYNC_TOKEN_SECRET: &str = "gema:sync:bearer_token";
const SYNC_PRIVATE_KEY_SECRET: &str = "gema:sync:x25519_private_key";

/// Decrypted secrets belonging to a single [`Host`].
#[derive(Clone, Default)]
pub struct HostSecrets {
    pub password: Option<Zeroizing<String>>,
    pub telnet_password: Option<Zeroizing<String>>,
    pub proxy_password: Option<Zeroizing<String>>,
}

impl fmt::Debug for HostSecrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let redact = |opt: &Option<Zeroizing<String>>| opt.as_ref().map(|_| "[REDACTED]");
        f.debug_struct("HostSecrets")
            .field("password", &redact(&self.password))
            .field("telnet_password", &redact(&self.telnet_password))
            .field("proxy_password", &redact(&self.proxy_password))
            .finish()
    }
}

/// Decrypted key material belonging to a single [`SshKey`].
#[derive(Clone)]
pub struct KeySecrets {
    pub private_key: Zeroizing<String>,
    pub passphrase: Option<Zeroizing<String>>,
}

impl fmt::Debug for KeySecrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeySecrets")
            .field("private_key", &"[REDACTED]")
            .field(
                "passphrase",
                &self.passphrase.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

/// Thread-safe Vault storage facade combining SQLite persistence with [`SecretStore`].
pub struct VaultStore {
    conn: Mutex<Connection>,
    secrets: Arc<dyn SecretStore>,
}

const OPEN_TABS: &str = "openTabs";

impl VaultStore {
    /// Opens or creates a file-backed Vault database with `0700` dir and `0600` file permissions.
    pub fn open(path: &Path, secrets: Arc<dyn SecretStore>) -> Result<Self, GemaError> {
        crate::migrations::ensure_secure_parent_dir(path)?;
        let mut conn = Connection::open(path).map_err(|err| {
            GemaError::Storage(format!(
                "failed to open SQLite database {}: {err}",
                path.display()
            ))
        })?;
        initialize_and_migrate(&mut conn, Some(path))?;
        Ok(Self {
            conn: Mutex::new(conn),
            secrets,
        })
    }

    /// Opens an ephemeral in-memory Vault database (useful for tests).
    pub fn open_in_memory(secrets: Arc<dyn SecretStore>) -> Result<Self, GemaError> {
        let mut conn = Connection::open_in_memory().map_err(|err| {
            GemaError::Storage(format!("failed to open in-memory SQLite database: {err}"))
        })?;
        initialize_and_migrate(&mut conn, None)?;
        Ok(Self {
            conn: Mutex::new(conn),
            secrets,
        })
    }

    fn lock_conn(&self) -> Result<MutexGuard<'_, Connection>, GemaError> {
        self.conn
            .lock()
            .map_err(|_| GemaError::Storage("Vault SQLite connection lock poisoned".to_string()))
    }

    // -------------------------------------------------------------------------
    // Groups
    // -------------------------------------------------------------------------

    pub fn list_groups(&self) -> Result<Vec<Group>, GemaError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare("SELECT * FROM groups ORDER BY name COLLATE NOCASE")
            .map_err(map_sql_err)?;
        let rows = stmt.query_map([], row_to_group).map_err(map_sql_err)?;
        collect_rows(rows)
    }

    pub fn get_group(&self, id: &str) -> Result<Option<Group>, GemaError> {
        let conn = self.lock_conn()?;
        conn.query_row("SELECT * FROM groups WHERE id = ?1", [id], row_to_group)
            .optional()
            .map_err(map_sql_err)
    }

    pub fn save_group(&self, input: GroupInput) -> Result<Group, GemaError> {
        let name = input.name.trim().to_string();
        if name.is_empty() {
            return Err(GemaError::Validation("Group name is required".to_string()));
        }
        let default_port = validate_port(input.default_port)?;
        let id = input.id.unwrap_or_else(new_id);
        let parent_id = empty_to_null(input.parent_id);

        let conn = self.lock_conn()?;
        assert_no_group_cycle(&conn, &id, parent_id.as_deref())?;

        let existing: Option<Group> = conn
            .query_row("SELECT * FROM groups WHERE id = ?1", [&id], row_to_group)
            .optional()
            .map_err(map_sql_err)?;

        let timestamp = now_iso();
        let created_at = existing
            .as_ref()
            .map(|g| g.created_at.clone())
            .unwrap_or_else(|| timestamp.clone());
        let vault_id = input
            .vault_id
            .or_else(|| existing.as_ref().and_then(|g| g.vault_id.clone()));

        conn.execute(
            "INSERT INTO groups (
                id, name, parent_id, default_username, default_port,
                default_identity_id, theme, vault_id, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                parent_id = excluded.parent_id,
                default_username = excluded.default_username,
                default_port = excluded.default_port,
                default_identity_id = excluded.default_identity_id,
                theme = excluded.theme,
                vault_id = excluded.vault_id,
                updated_at = excluded.updated_at",
            params![
                id,
                name,
                parent_id,
                empty_to_null(input.default_username),
                default_port.map(i64::from),
                empty_to_null(input.default_identity_id),
                empty_to_null(input.theme),
                empty_to_null(vault_id),
                created_at,
                timestamp,
            ],
        )
        .map_err(map_sql_err)?;

        conn.query_row("SELECT * FROM groups WHERE id = ?1", [&id], row_to_group)
            .map_err(map_sql_err)
    }

    pub fn delete_group(&self, id: &str) -> Result<(), GemaError> {
        let conn = self.lock_conn()?;
        let vault_id: Option<String> = conn
            .query_row("SELECT vault_id FROM groups WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()
            .map_err(map_sql_err)?
            .flatten();
        let changed = conn
            .execute("DELETE FROM groups WHERE id = ?1", [id])
            .map_err(map_sql_err)?;
        if changed > 0 {
            if let Some(vid) = vault_id {
                insert_tombstone_conn(&conn, &vid, "group", id)?;
            }
        }
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Hosts
    // -------------------------------------------------------------------------

    pub fn list_hosts(&self) -> Result<Vec<Host>, GemaError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare("SELECT * FROM hosts ORDER BY label COLLATE NOCASE")
            .map_err(map_sql_err)?;
        let rows = stmt.query_map([], row_to_host).map_err(map_sql_err)?;
        collect_rows(rows)
    }

    pub fn get_host(&self, id: &str) -> Result<Option<Host>, GemaError> {
        let conn = self.lock_conn()?;
        conn.query_row("SELECT * FROM hosts WHERE id = ?1", [id], row_to_host)
            .optional()
            .map_err(map_sql_err)
    }

    pub fn save_host(&self, input: HostInput) -> Result<Host, GemaError> {
        if input.address.trim().is_empty() {
            return Err(GemaError::Validation("Address is required".to_string()));
        }
        let address = normalize_host_address(&input.address).ok_or_else(|| {
            GemaError::Validation("Enter a valid host name or IP address".to_string())
        })?;
        let label = if input.label.trim().is_empty() {
            address.clone()
        } else {
            input.label.trim().to_string()
        };

        let port = validate_port(input.port)?;
        let telnet_port = validate_port(input.telnet_port)?;
        let proxy_port = validate_port(input.proxy_port)?;

        let id = input.id.unwrap_or_else(new_id);
        let jump_host_id = empty_to_null(input.jump_host_id);
        let tags_json = serde_json::to_string(&normalize_tags(input.tags))
            .map_err(|err| GemaError::Storage(format!("failed to serialize host tags: {err}")))?;

        let conn = self.lock_conn()?;
        assert_no_jump_cycle(&conn, &id, jump_host_id.as_deref())?;

        let existing: Option<Host> = conn
            .query_row("SELECT * FROM hosts WHERE id = ?1", [&id], row_to_host)
            .optional()
            .map_err(map_sql_err)?;

        // Seal/clear secrets in OS keychain BEFORE persisting SQLite flags (fail-closed).
        let has_password = apply_secret_update(
            self.secrets.as_ref(),
            &host_password_key(&id),
            existing.as_ref().is_some_and(|h| h.has_password),
            &input.password,
        )?;
        let has_telnet_password = apply_secret_update(
            self.secrets.as_ref(),
            &host_telnet_password_key(&id),
            existing.as_ref().is_some_and(|h| h.has_telnet_password),
            &input.telnet_password,
        )?;
        let has_proxy_password = apply_secret_update(
            self.secrets.as_ref(),
            &host_proxy_password_key(&id),
            existing.as_ref().is_some_and(|h| h.has_proxy_password),
            &input.proxy_password,
        )?;

        let timestamp = now_iso();
        let created_at = existing
            .as_ref()
            .map(|h| h.created_at.clone())
            .unwrap_or_else(|| timestamp.clone());
        let vault_id = input
            .vault_id
            .or_else(|| existing.as_ref().and_then(|h| h.vault_id.clone()));

        conn.execute(
            "INSERT INTO hosts (
                id, label, address, port, group_id, tags, os_hint, username, has_password,
                identity_id, key_id, jump_host_id, theme, agent_forwarding, startup_snippet_id,
                backspace, mosh_enabled, telnet_enabled, telnet_port, telnet_username,
                has_telnet_password, proxy_type, proxy_host, proxy_port, proxy_username,
                has_proxy_password, favorite, vault_id, created_at, updated_at
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9,
                ?10, ?11, ?12, ?13, ?14, ?15,
                ?16, ?17, ?18, ?19, ?20,
                ?21, ?22, ?23, ?24, ?25,
                ?26, ?27, ?28, ?29, ?30
             )
             ON CONFLICT(id) DO UPDATE SET
                label = excluded.label,
                address = excluded.address,
                port = excluded.port,
                group_id = excluded.group_id,
                tags = excluded.tags,
                os_hint = excluded.os_hint,
                username = excluded.username,
                has_password = excluded.has_password,
                identity_id = excluded.identity_id,
                key_id = excluded.key_id,
                jump_host_id = excluded.jump_host_id,
                theme = excluded.theme,
                agent_forwarding = excluded.agent_forwarding,
                startup_snippet_id = excluded.startup_snippet_id,
                backspace = excluded.backspace,
                mosh_enabled = excluded.mosh_enabled,
                telnet_enabled = excluded.telnet_enabled,
                telnet_port = excluded.telnet_port,
                telnet_username = excluded.telnet_username,
                has_telnet_password = excluded.has_telnet_password,
                proxy_type = excluded.proxy_type,
                proxy_host = excluded.proxy_host,
                proxy_port = excluded.proxy_port,
                proxy_username = excluded.proxy_username,
                has_proxy_password = excluded.has_proxy_password,
                favorite = excluded.favorite,
                vault_id = excluded.vault_id,
                updated_at = excluded.updated_at",
            params![
                id,
                label,
                address,
                port.map(i64::from),
                empty_to_null(input.group_id),
                tags_json,
                empty_to_null(input.os_hint),
                empty_to_null(input.username),
                bool_to_i64(has_password),
                empty_to_null(input.identity_id),
                empty_to_null(input.key_id),
                jump_host_id,
                empty_to_null(input.theme),
                bool_to_i64(input.agent_forwarding),
                empty_to_null(input.startup_snippet_id),
                input.backspace.as_str(),
                bool_to_i64(input.mosh_enabled),
                bool_to_i64(input.telnet_enabled),
                telnet_port.map(i64::from),
                empty_to_null(input.telnet_username),
                bool_to_i64(has_telnet_password),
                input.proxy_type.map(|p| p.as_str().to_string()),
                empty_to_null(input.proxy_host),
                proxy_port.map(i64::from),
                empty_to_null(input.proxy_username),
                bool_to_i64(has_proxy_password),
                bool_to_i64(input.favorite),
                empty_to_null(vault_id),
                created_at,
                timestamp,
            ],
        )
        .map_err(map_sql_err)?;

        conn.query_row("SELECT * FROM hosts WHERE id = ?1", [&id], row_to_host)
            .map_err(map_sql_err)
    }

    pub fn delete_host(&self, id: &str) -> Result<(), GemaError> {
        let existing = {
            let conn = self.lock_conn()?;
            let existing: Option<Host> = conn
                .query_row("SELECT * FROM hosts WHERE id = ?1", [id], row_to_host)
                .optional()
                .map_err(map_sql_err)?;
            let changed = conn
                .execute("DELETE FROM hosts WHERE id = ?1", [id])
                .map_err(map_sql_err)?;
            if changed > 0 {
                if let Some(vid) = existing.as_ref().and_then(|h| h.vault_id.as_deref()) {
                    insert_tombstone_conn(&conn, vid, "host", id)?;
                }
            }
            existing
        };

        if let Some(host) = existing {
            if host.has_password {
                self.secrets.delete_secret(&host_password_key(id))?;
            }
            if host.has_telnet_password {
                self.secrets.delete_secret(&host_telnet_password_key(id))?;
            }
            if host.has_proxy_password {
                self.secrets.delete_secret(&host_proxy_password_key(id))?;
            }
        }
        Ok(())
    }

    pub fn get_host_secrets(&self, id: &str) -> Result<HostSecrets, GemaError> {
        let host = self
            .get_host(id)?
            .ok_or_else(|| GemaError::NotFound(format!("host '{id}' not found")))?;

        Ok(HostSecrets {
            password: if host.has_password {
                self.secrets.get_secret(&host_password_key(id))?
            } else {
                None
            },
            telnet_password: if host.has_telnet_password {
                self.secrets.get_secret(&host_telnet_password_key(id))?
            } else {
                None
            },
            proxy_password: if host.has_proxy_password {
                self.secrets.get_secret(&host_proxy_password_key(id))?
            } else {
                None
            },
        })
    }

    // -------------------------------------------------------------------------
    // Identities
    // -------------------------------------------------------------------------

    pub fn list_identities(&self) -> Result<Vec<Identity>, GemaError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare("SELECT * FROM identities ORDER BY label COLLATE NOCASE")
            .map_err(map_sql_err)?;
        let rows = stmt.query_map([], row_to_identity).map_err(map_sql_err)?;
        collect_rows(rows)
    }

    pub fn get_identity(&self, id: &str) -> Result<Option<Identity>, GemaError> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT * FROM identities WHERE id = ?1",
            [id],
            row_to_identity,
        )
        .optional()
        .map_err(map_sql_err)
    }

    pub fn save_identity(&self, input: IdentityInput) -> Result<Identity, GemaError> {
        let label = input.label.trim().to_string();
        if label.is_empty() {
            return Err(GemaError::Validation(
                "Identity label is required".to_string(),
            ));
        }
        let username = input.username.trim().to_string();
        if username.is_empty() {
            return Err(GemaError::Validation(
                "Identity username is required".to_string(),
            ));
        }

        let id = input.id.unwrap_or_else(new_id);
        let conn = self.lock_conn()?;
        let existing: Option<Identity> = conn
            .query_row(
                "SELECT * FROM identities WHERE id = ?1",
                [&id],
                row_to_identity,
            )
            .optional()
            .map_err(map_sql_err)?;

        let has_password = apply_secret_update(
            self.secrets.as_ref(),
            &identity_password_key(&id),
            existing.as_ref().is_some_and(|i| i.has_password),
            &input.password,
        )?;

        let timestamp = now_iso();
        let created_at = existing
            .as_ref()
            .map(|i| i.created_at.clone())
            .unwrap_or_else(|| timestamp.clone());

        conn.execute(
            "INSERT INTO identities (id, label, username, has_password, key_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET
                label = excluded.label,
                username = excluded.username,
                has_password = excluded.has_password,
                key_id = excluded.key_id,
                updated_at = excluded.updated_at",
            params![
                id,
                label,
                username,
                bool_to_i64(has_password),
                empty_to_null(input.key_id),
                created_at,
                timestamp,
            ],
        )
        .map_err(map_sql_err)?;

        conn.query_row(
            "SELECT * FROM identities WHERE id = ?1",
            [&id],
            row_to_identity,
        )
        .map_err(map_sql_err)
    }

    pub fn delete_identity(&self, id: &str) -> Result<(), GemaError> {
        let existing = {
            let conn = self.lock_conn()?;
            let existing: Option<Identity> = conn
                .query_row(
                    "SELECT * FROM identities WHERE id = ?1",
                    [id],
                    row_to_identity,
                )
                .optional()
                .map_err(map_sql_err)?;
            conn.execute("DELETE FROM identities WHERE id = ?1", [id])
                .map_err(map_sql_err)?;
            existing
        };

        if existing.is_some_and(|i| i.has_password) {
            self.secrets.delete_secret(&identity_password_key(id))?;
        }
        Ok(())
    }

    pub fn get_identity_password(&self, id: &str) -> Result<Option<Zeroizing<String>>, GemaError> {
        let identity = self
            .get_identity(id)?
            .ok_or_else(|| GemaError::NotFound(format!("identity '{id}' not found")))?;
        if !identity.has_password {
            return Ok(None);
        }
        self.secrets.get_secret(&identity_password_key(id))
    }

    // -------------------------------------------------------------------------
    // SSH Keys
    // -------------------------------------------------------------------------

    pub fn list_keys(&self) -> Result<Vec<SshKey>, GemaError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare("SELECT * FROM keys ORDER BY label COLLATE NOCASE")
            .map_err(map_sql_err)?;
        let rows = stmt.query_map([], row_to_key).map_err(map_sql_err)?;
        collect_rows(rows)
    }

    pub fn get_key(&self, id: &str) -> Result<Option<SshKey>, GemaError> {
        let conn = self.lock_conn()?;
        conn.query_row("SELECT * FROM keys WHERE id = ?1", [id], row_to_key)
            .optional()
            .map_err(map_sql_err)
    }

    pub fn save_key(&self, input: SshKeyInput) -> Result<SshKey, GemaError> {
        let label = input.label.trim().to_string();
        if label.is_empty() {
            return Err(GemaError::Validation("Key label is required".to_string()));
        }
        if input.private_key.trim().is_empty() {
            return Err(GemaError::Validation(
                "Private key content is required".to_string(),
            ));
        }

        let id = input.id.unwrap_or_else(new_id);
        let conn = self.lock_conn()?;
        let existing: Option<SshKey> = conn
            .query_row("SELECT * FROM keys WHERE id = ?1", [&id], row_to_key)
            .optional()
            .map_err(map_sql_err)?;

        // Fail closed if OS keychain cannot seal private key or passphrase.
        self.secrets
            .set_secret(&key_private_key(&id), input.private_key.as_str())?;
        let has_passphrase = apply_secret_update(
            self.secrets.as_ref(),
            &key_passphrase_key(&id),
            existing.as_ref().is_some_and(|k| k.has_passphrase),
            &input.passphrase,
        )?;

        let timestamp = now_iso();
        let created_at = existing
            .as_ref()
            .map(|k| k.created_at.clone())
            .unwrap_or_else(|| timestamp.clone());

        conn.execute(
            "INSERT INTO keys (id, label, type, public_key, encrypted, has_passphrase, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(id) DO UPDATE SET
                label = excluded.label,
                type = excluded.type,
                public_key = excluded.public_key,
                encrypted = excluded.encrypted,
                has_passphrase = excluded.has_passphrase,
                updated_at = excluded.updated_at",
            params![
                id,
                label,
                input.key_type.as_str(),
                input.public_key.trim(),
                bool_to_i64(input.encrypted),
                bool_to_i64(has_passphrase),
                created_at,
                timestamp,
            ],
        )
        .map_err(map_sql_err)?;

        conn.query_row("SELECT * FROM keys WHERE id = ?1", [&id], row_to_key)
            .map_err(map_sql_err)
    }

    /// Sets the certificate of a key; an empty one removes it.
    pub fn set_key_certificate(&self, id: &str, certificate: &str) -> Result<(), GemaError> {
        let certificate = Some(certificate.trim()).filter(|c| !c.is_empty());
        self.lock_conn()?
            .execute(
                "UPDATE keys SET certificate = ?2 WHERE id = ?1",
                params![id, certificate],
            )
            .map_err(map_sql_err)?;
        Ok(())
    }

    pub fn delete_key(&self, id: &str) -> Result<(), GemaError> {
        let existing = {
            let conn = self.lock_conn()?;
            let existing: Option<SshKey> = conn
                .query_row("SELECT * FROM keys WHERE id = ?1", [id], row_to_key)
                .optional()
                .map_err(map_sql_err)?;
            conn.execute("DELETE FROM keys WHERE id = ?1", [id])
                .map_err(map_sql_err)?;
            existing
        };

        if let Some(key) = existing {
            self.secrets.delete_secret(&key_private_key(id))?;
            if key.has_passphrase {
                self.secrets.delete_secret(&key_passphrase_key(id))?;
            }
        }
        Ok(())
    }

    pub fn get_key_secrets(&self, id: &str) -> Result<KeySecrets, GemaError> {
        let key = self
            .get_key(id)?
            .ok_or_else(|| GemaError::NotFound(format!("SSH key '{id}' not found")))?;

        let private_key = self
            .secrets
            .get_secret(&key_private_key(id))?
            .ok_or_else(|| {
                GemaError::SecretsUnavailable(format!(
                    "private key material missing from OS keychain for key '{}'",
                    key.label
                ))
            })?;

        let passphrase = if key.has_passphrase {
            self.secrets.get_secret(&key_passphrase_key(id))?
        } else {
            None
        };

        Ok(KeySecrets {
            private_key,
            passphrase,
        })
    }

    // -------------------------------------------------------------------------
    // Known Hosts
    // -------------------------------------------------------------------------

    pub fn list_known_hosts(&self) -> Result<Vec<KnownHost>, GemaError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare("SELECT * FROM known_hosts ORDER BY host, port")
            .map_err(map_sql_err)?;
        let rows = stmt.query_map([], row_to_known_host).map_err(map_sql_err)?;
        collect_rows(rows)
    }

    pub fn find_known_hosts(&self, host: &str, port: u16) -> Result<Vec<KnownHost>, GemaError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare("SELECT * FROM known_hosts WHERE host = ?1 AND port = ?2")
            .map_err(map_sql_err)?;
        let rows = stmt
            .query_map(
                params![host.to_lowercase(), i64::from(port)],
                row_to_known_host,
            )
            .map_err(map_sql_err)?;
        collect_rows(rows)
    }

    pub fn check_host_key(
        &self,
        host: &str,
        port: u16,
        key_type: &str,
        fingerprint: &str,
    ) -> Result<HostKeyCheck, GemaError> {
        let entries = self.find_known_hosts(host, port)?;
        Ok(check_host_key(&entries, key_type, fingerprint))
    }

    pub fn upsert_known_host(&self, entry: &KnownHostEntry) -> Result<KnownHost, GemaError> {
        let host = entry.host.trim().to_lowercase();
        if host.is_empty() {
            return Err(GemaError::Validation(
                "Known host name is required".to_string(),
            ));
        }
        validate_port(Some(entry.port))?;

        let id = new_id();
        let added_at = now_iso();
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO known_hosts (id, host, port, key_type, fingerprint_sha256, public_key, added_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(host, port, key_type) DO UPDATE SET
                fingerprint_sha256 = excluded.fingerprint_sha256,
                public_key = excluded.public_key,
                added_at = excluded.added_at",
            params![
                id,
                host,
                i64::from(entry.port),
                entry.key_type,
                entry.fingerprint,
                entry.public_key,
                added_at,
            ],
        )
        .map_err(map_sql_err)?;

        conn.query_row(
            "SELECT * FROM known_hosts WHERE host = ?1 AND port = ?2 AND key_type = ?3",
            params![host, i64::from(entry.port), entry.key_type],
            row_to_known_host,
        )
        .map_err(map_sql_err)
    }

    /// Inserts a trusted known-host entry only if `(host, port, key_type)` is absent.
    ///
    /// Returns `Ok(true)` if inserted, `Ok(false)` if already present (never overwrites).
    pub fn merge_known_host_if_absent(&self, entry: &KnownHostEntry) -> Result<bool, GemaError> {
        let host = entry.host.trim().to_lowercase();
        let id = new_id();
        let added_at = now_iso();
        let conn = self.lock_conn()?;
        let affected = conn
            .execute(
                "INSERT INTO known_hosts (id, host, port, key_type, fingerprint_sha256, public_key, added_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(host, port, key_type) DO NOTHING",
                params![
                    id,
                    host,
                    i64::from(entry.port),
                    entry.key_type,
                    entry.fingerprint,
                    entry.public_key,
                    added_at,
                ],
            )
            .map_err(map_sql_err)?;
        Ok(affected > 0)
    }

    pub fn delete_known_host(&self, id: &str) -> Result<(), GemaError> {
        let conn = self.lock_conn()?;
        conn.execute("DELETE FROM known_hosts WHERE id = ?1", [id])
            .map_err(map_sql_err)?;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Settings
    // -------------------------------------------------------------------------

    pub fn get_settings(&self) -> Result<Settings, GemaError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare("SELECT key, value FROM settings")
            .map_err(map_sql_err)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(map_sql_err)?;

        let mut map = serde_json::Map::new();
        for item in rows {
            let (k, raw_val) = item.map_err(map_sql_err)?;
            if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&raw_val) {
                map.insert(k, parsed);
            }
        }

        if map.is_empty() {
            return Ok(Settings::default());
        }

        serde_json::from_value(serde_json::Value::Object(map))
            .map_err(|err| GemaError::Storage(format!("failed to decode settings: {err}")))
    }

    pub fn save_settings(&self, settings: &Settings) -> Result<(), GemaError> {
        let value = serde_json::to_value(settings)
            .map_err(|err| GemaError::Storage(format!("failed to serialize settings: {err}")))?;
        let obj = value
            .as_object()
            .ok_or_else(|| GemaError::Storage("settings must serialize to object".to_string()))?;

        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(map_sql_err)?;
        for (k, v) in obj {
            let encoded = serde_json::to_string(v).map_err(|err| {
                GemaError::Storage(format!("failed to serialize setting '{k}': {err}"))
            })?;
            tx.execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![k, encoded],
            )
            .map_err(map_sql_err)?;
        }
        tx.commit().map_err(map_sql_err)
    }

    /// The tabs that were open last time, in the format of the app. Kept beside the
    /// settings, but not a part of them: exports do not contain it.
    pub fn get_open_tabs(&self) -> Result<Option<String>, GemaError> {
        self.lock_conn()?
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                [OPEN_TABS],
                |row| row.get(0),
            )
            .optional()
            .map_err(map_sql_err)
    }

    pub fn set_open_tabs(&self, tabs: Option<&str>) -> Result<(), GemaError> {
        let conn = self.lock_conn()?;
        match tabs {
            Some(tabs) => conn.execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![OPEN_TABS, tabs],
            ),
            None => conn.execute("DELETE FROM settings WHERE key = ?1", [OPEN_TABS]),
        }
        .map_err(map_sql_err)?;
        Ok(())
    }

    pub fn has_ai_api_key(&self) -> bool {
        matches!(self.secrets.get_secret(AI_API_KEY_SECRET), Ok(Some(v)) if !v.is_empty())
    }

    pub fn get_ai_api_key(&self) -> Result<Option<Zeroizing<String>>, GemaError> {
        self.secrets.get_secret(AI_API_KEY_SECRET)
    }

    pub fn set_ai_api_key(&self, api_key: Option<&str>) -> Result<(), GemaError> {
        let cleaned = api_key.map(str::trim).filter(|s| !s.is_empty());
        match cleaned {
            Some(secret) => self.secrets.set_secret(AI_API_KEY_SECRET, secret),
            None => self.secrets.delete_secret(AI_API_KEY_SECRET),
        }
    }

    /// Keeps a verifier for the password of the app lock in the keychain. Slow on purpose.
    pub fn set_app_lock(&self, password: &str) -> Result<(), GemaError> {
        use gema_crypto::export_crypto::{derive_key, new_kdf, seal_value};
        let kdf = new_kdf();
        let sealed = seal_value(&*derive_key(password, &kdf)?, APP_LOCK_TEXT)?;
        let verifier = serde_json::to_string(&LockVerifier { kdf, sealed })
            .map_err(|err| GemaError::Storage(format!("failed to save the app lock: {err}")))?;
        self.secrets.set_secret(APP_LOCK_SECRET, &verifier)
    }

    /// Whether a password for the app lock is saved.
    pub fn has_app_lock(&self) -> Result<bool, GemaError> {
        Ok(self.secrets.get_secret(APP_LOCK_SECRET)?.is_some())
    }

    /// Fails when the keychain cannot be read. The app has to stay locked then.
    pub fn check_app_lock(&self, password: &str) -> Result<LockCheck, GemaError> {
        use gema_crypto::export_crypto::{derive_key, open_value};
        let Some(verifier) = self.secrets.get_secret(APP_LOCK_SECRET)? else {
            return Ok(LockCheck::NoPassword);
        };
        let verifier: LockVerifier = serde_json::from_str(&verifier)
            .map_err(|_| GemaError::Storage("The saved lock password is damaged".to_string()))?;
        let key = derive_key(password, &verifier.kdf)?;
        Ok(match open_value(&key, &verifier.sealed) {
            Ok(text) if text.as_str() == APP_LOCK_TEXT => LockCheck::Right,
            _ => LockCheck::Wrong,
        })
    }

    /// Removes the password of the app lock if `password` is the right one.
    pub fn remove_app_lock(&self, password: &str) -> Result<LockCheck, GemaError> {
        let check = self.check_app_lock(password)?;
        if check == LockCheck::Right {
            self.secrets.delete_secret(APP_LOCK_SECRET)?;
        }
        Ok(check)
    }

    // -------------------------------------------------------------------------
    // Credential Resolution
    // -------------------------------------------------------------------------

    /// Resolves inherited connection metadata and fetches required secrets from [`SecretStore`].
    pub fn resolve_host_credentials(
        &self,
        host_id: &str,
    ) -> Result<(ResolvedConnection, ResolvedSecrets), GemaError> {
        let host = self
            .get_host(host_id)?
            .ok_or_else(|| GemaError::NotFound(format!("host '{host_id}' not found")))?;
        let groups = self.list_groups()?;
        let identities = self.list_identities()?;

        let resolved = resolve_host_connection(&host, &groups, &identities);
        let host_secrets = self.get_host_secrets(host_id)?;

        let password = match host_secrets.password {
            Some(pw) => Some(pw),
            None => match resolved.identity_id.as_deref() {
                Some(identity_id) => self.get_identity_password(identity_id)?,
                None => None,
            },
        };

        let (private_key, passphrase, certificate) = match resolved.key_id.as_deref() {
            Some(key_id) => {
                let ks = self.get_key_secrets(key_id)?;
                let certificate = self.get_key(key_id)?.and_then(|key| key.certificate);
                (Some(ks.private_key), ks.passphrase, certificate)
            }
            None => (None, None, None),
        };

        let secrets = ResolvedSecrets {
            password,
            private_key,
            passphrase,
            certificate,
            telnet_password: host_secrets.telnet_password,
            proxy_password: host_secrets.proxy_password,
        };

        Ok((resolved, secrets))
    }

    /// Resolves the ordered multi-hop jump chain for `host_id` (outermost bastion first,
    /// final target host last), returning connection metadata, secrets, and known hosts per hop.
    pub fn resolve_host_jump_chain(
        &self,
        host_id: &str,
    ) -> Result<Vec<(ResolvedConnection, ResolvedSecrets, Vec<KnownHost>)>, GemaError> {
        let hosts = self.list_hosts()?;
        let mut hop_ids = resolve_jump_chain(&hosts, host_id)?;
        hop_ids.push(host_id.to_string());

        let mut chain = Vec::with_capacity(hop_ids.len());
        for hop_id in hop_ids {
            let (conn, secrets) = self.resolve_host_credentials(&hop_id)?;
            let known = self.find_known_hosts(&conn.host, conn.port)?;
            chain.push((conn, secrets, known));
        }
        Ok(chain)
    }

    // -------------------------------------------------------------------------
    // Snippets
    // -------------------------------------------------------------------------

    pub fn list_snippets(&self) -> Result<Vec<Snippet>, GemaError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare("SELECT * FROM snippets ORDER BY label COLLATE NOCASE")
            .map_err(map_sql_err)?;
        let rows = stmt.query_map([], row_to_snippet).map_err(map_sql_err)?;
        collect_rows(rows)
    }

    pub fn get_snippet(&self, id: &str) -> Result<Option<Snippet>, GemaError> {
        let conn = self.lock_conn()?;
        conn.query_row("SELECT * FROM snippets WHERE id = ?1", [id], row_to_snippet)
            .optional()
            .map_err(map_sql_err)
    }

    pub fn save_snippet(&self, input: SnippetInput) -> Result<Snippet, GemaError> {
        let label = input.label.trim().to_string();
        if label.is_empty() {
            return Err(GemaError::Validation(
                "Snippet label is required".to_string(),
            ));
        }
        if input.text.trim().is_empty() {
            return Err(GemaError::Validation(
                "Snippet command text is required".to_string(),
            ));
        }

        let id = input.id.unwrap_or_else(new_id);
        let tags_json = serde_json::to_string(&normalize_tags(input.tags))
            .map_err(|err| GemaError::Storage(format!("failed to encode snippet tags: {err}")))?;
        let vault_id = empty_to_null(input.vault_id);

        let conn = self.lock_conn()?;
        let existing = conn
            .query_row(
                "SELECT * FROM snippets WHERE id = ?1",
                [&id],
                row_to_snippet,
            )
            .optional()
            .map_err(map_sql_err)?;

        let timestamp = now_iso();
        let created_at = existing
            .as_ref()
            .map(|s| s.created_at.clone())
            .unwrap_or_else(|| timestamp.clone());

        conn.execute(
            "INSERT INTO snippets (id, label, text, tags, vault_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET
                label = excluded.label,
                text = excluded.text,
                tags = excluded.tags,
                vault_id = excluded.vault_id,
                updated_at = excluded.updated_at",
            params![id, label, input.text, tags_json, vault_id, created_at, timestamp,],
        )
        .map_err(map_sql_err)?;

        conn.query_row(
            "SELECT * FROM snippets WHERE id = ?1",
            [&id],
            row_to_snippet,
        )
        .map_err(map_sql_err)
    }

    pub fn delete_snippet(&self, id: &str) -> Result<(), GemaError> {
        let conn = self.lock_conn()?;
        let vault_id: Option<String> = conn
            .query_row("SELECT vault_id FROM snippets WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()
            .map_err(map_sql_err)?
            .flatten();
        let changed = conn
            .execute("DELETE FROM snippets WHERE id = ?1", [id])
            .map_err(map_sql_err)?;
        if changed > 0 {
            if let Some(vid) = vault_id {
                insert_tombstone_conn(&conn, &vid, "snippet", id)?;
            }
        }
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Port Forwards
    // -------------------------------------------------------------------------

    pub fn list_remote_desktops(&self) -> Result<Vec<RemoteDesktop>, GemaError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare("SELECT * FROM remote_desktops ORDER BY label COLLATE NOCASE")
            .map_err(map_sql_err)?;
        let rows = stmt
            .query_map([], row_to_remote_desktop)
            .map_err(map_sql_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(map_sql_err)
    }

    pub fn get_remote_desktop(&self, id: &str) -> Result<Option<RemoteDesktop>, GemaError> {
        self.lock_conn()?
            .query_row(
                "SELECT * FROM remote_desktops WHERE id = ?1",
                [id],
                row_to_remote_desktop,
            )
            .optional()
            .map_err(map_sql_err)
    }

    /// Creates or updates a remote desktop. The password goes to the OS
    /// keychain first, so nothing is saved when the keychain is unavailable.
    pub fn save_remote_desktop(
        &self,
        input: RemoteDesktopInput,
    ) -> Result<RemoteDesktop, GemaError> {
        let address = input.address.trim().to_string();
        if address.is_empty() {
            return Err(GemaError::Validation("Address is required".to_string()));
        }
        let port = validate_port(input.port)?;
        let is_rdp = input.protocol == RemoteProtocol::Rdp;
        let username = empty_to_null(input.username).filter(|_| is_rdp);
        if is_rdp && username.is_none() {
            return Err(GemaError::Validation(
                "Username is required for Remote Desktop (RDP)".to_string(),
            ));
        }
        let label = empty_to_null(Some(input.label)).unwrap_or_else(|| address.clone());
        let id = input.id.unwrap_or_else(new_id);
        let existing = self.get_remote_desktop(&id)?;
        let had_password = existing.as_ref().is_some_and(|d| d.has_password);
        let has_password = apply_secret_update(
            self.secrets.as_ref(),
            &remote_desktop_password_key(&id),
            had_password,
            &input.password,
        )?;
        if had_password && !matches!(input.password, SecretUpdate::Keep) {
            self.delete_legacy_remote_password(&id)?;
        }
        let timestamp = now_iso();
        let created_at = existing.map_or_else(|| timestamp.clone(), |d| d.created_at);
        self.lock_conn()?
            .execute(
                "INSERT INTO remote_desktops (
                    id, label, protocol, address, port, username, domain, nla,
                    via_host_id, has_password, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
                 ON CONFLICT(id) DO UPDATE SET
                    label = excluded.label,
                    protocol = excluded.protocol,
                    address = excluded.address,
                    port = excluded.port,
                    username = excluded.username,
                    domain = excluded.domain,
                    nla = excluded.nla,
                    via_host_id = excluded.via_host_id,
                    has_password = excluded.has_password,
                    updated_at = excluded.updated_at",
                params![
                    id,
                    label,
                    input.protocol.as_str(),
                    address,
                    port.map(i64::from),
                    username,
                    empty_to_null(input.domain).filter(|_| is_rdp),
                    bool_to_i64(input.nla),
                    empty_to_null(input.via_host_id),
                    bool_to_i64(has_password),
                    created_at,
                    timestamp,
                ],
            )
            .map_err(map_sql_err)?;
        self.get_remote_desktop(&id)?
            .ok_or_else(|| GemaError::Storage("remote desktop was not saved".to_string()))
    }

    pub fn delete_remote_desktop(&self, id: &str) -> Result<(), GemaError> {
        if self.get_remote_desktop(id)?.is_some_and(|d| d.has_password) {
            self.secrets
                .delete_secret(&remote_desktop_password_key(id))?;
            self.delete_legacy_remote_password(id)?;
        }
        let conn = self.lock_conn()?;
        conn.execute("DELETE FROM rdp_certificates WHERE remote_id = ?1", [id])
            .map_err(map_sql_err)?;
        conn.execute("DELETE FROM remote_desktops WHERE id = ?1", [id])
            .map_err(map_sql_err)?;
        Ok(())
    }

    /// The saved password, read from the OS keychain.
    pub fn get_remote_desktop_password(
        &self,
        id: &str,
    ) -> Result<Option<Zeroizing<String>>, GemaError> {
        if !self.get_remote_desktop(id)?.is_some_and(|d| d.has_password) {
            return Ok(None);
        }
        if let Some(password) = self.secrets.get_secret(&remote_desktop_password_key(id))? {
            return Ok(Some(password));
        }
        match legacy_remote_desktop_password_key(id) {
            Some(key) => self.secrets.get_secret(&key),
            None => Ok(None),
        }
    }

    fn delete_legacy_remote_password(&self, id: &str) -> Result<(), GemaError> {
        match legacy_remote_desktop_password_key(id) {
            Some(key) => self.secrets.delete_secret(&key),
            None => Ok(()),
        }
    }

    /// SHA-256 fingerprint of the RDP certificate trusted for this connection.
    pub fn rdp_certificate(&self, remote_id: &str) -> Result<Option<String>, GemaError> {
        self.lock_conn()?
            .query_row(
                "SELECT fingerprint FROM rdp_certificates WHERE remote_id = ?1",
                [remote_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(map_sql_err)
    }

    /// Trusts `fingerprint` for this connection, replacing any previous one.
    /// Call it only after the user has explicitly approved the certificate.
    pub fn pin_rdp_certificate(&self, remote_id: &str, fingerprint: &str) -> Result<(), GemaError> {
        self.lock_conn()?
            .execute(
                "INSERT INTO rdp_certificates (remote_id, fingerprint, pinned_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(remote_id) DO UPDATE SET
                    fingerprint = excluded.fingerprint, pinned_at = excluded.pinned_at",
                params![remote_id, fingerprint, now_iso()],
            )
            .map_err(map_sql_err)?;
        Ok(())
    }

    pub fn list_port_forwards(&self) -> Result<Vec<PortForward>, GemaError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare("SELECT * FROM port_forwards ORDER BY label COLLATE NOCASE")
            .map_err(map_sql_err)?;
        let rows = stmt
            .query_map([], row_to_port_forward)
            .map_err(map_sql_err)?;
        collect_rows(rows)
    }

    pub fn list_port_forwards_for_host(
        &self,
        host_id: &str,
    ) -> Result<Vec<PortForward>, GemaError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare("SELECT * FROM port_forwards WHERE host_id = ?1 ORDER BY label COLLATE NOCASE")
            .map_err(map_sql_err)?;
        let rows = stmt
            .query_map([host_id], row_to_port_forward)
            .map_err(map_sql_err)?;
        collect_rows(rows)
    }

    pub fn get_port_forward(&self, id: &str) -> Result<Option<PortForward>, GemaError> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT * FROM port_forwards WHERE id = ?1",
            [id],
            row_to_port_forward,
        )
        .optional()
        .map_err(map_sql_err)
    }

    pub fn save_port_forward(&self, input: PortForwardInput) -> Result<PortForward, GemaError> {
        let label = input.label.trim().to_string();
        if label.is_empty() {
            return Err(GemaError::Validation(
                "Port forward label is required".to_string(),
            ));
        }
        if input.bind_port == 0 {
            return Err(GemaError::Validation(
                "Bind port must be between 1 and 65535".to_string(),
            ));
        }
        let bind_address =
            empty_to_null(input.bind_address).unwrap_or_else(|| "127.0.0.1".to_string());

        let (target_host, target_port) = match input.forward_type {
            PortForwardType::Dynamic => (None, None),
            PortForwardType::Local | PortForwardType::Remote => {
                let target_host = empty_to_null(input.target_host).ok_or_else(|| {
                    GemaError::Validation(
                        "Target host is required for local/remote port forwards".to_string(),
                    )
                })?;
                let target_port = match input.target_port {
                    Some(p) if p > 0 => p,
                    _ => {
                        return Err(GemaError::Validation(
                            "Target port must be between 1 and 65535".to_string(),
                        ))
                    }
                };
                (Some(target_host), Some(target_port))
            }
        };

        let id = input.id.unwrap_or_else(new_id);
        let vault_id = empty_to_null(input.vault_id);

        let conn = self.lock_conn()?;
        let host_exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM hosts WHERE id = ?1)",
                [&input.host_id],
                |row| row.get::<_, i64>(0),
            )
            .map_err(map_sql_err)?
            == 1;
        if !host_exists {
            return Err(GemaError::NotFound(format!(
                "host '{}' not found",
                input.host_id
            )));
        }

        let existing = conn
            .query_row(
                "SELECT * FROM port_forwards WHERE id = ?1",
                [&id],
                row_to_port_forward,
            )
            .optional()
            .map_err(map_sql_err)?;

        let timestamp = now_iso();
        let created_at = existing
            .as_ref()
            .map(|pf| pf.created_at.clone())
            .unwrap_or_else(|| timestamp.clone());

        conn.execute(
            "INSERT INTO port_forwards (
                id, label, type, host_id, bind_address, bind_port,
                target_host, target_port, auto_start, vault_id, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT(id) DO UPDATE SET
                label = excluded.label,
                type = excluded.type,
                host_id = excluded.host_id,
                bind_address = excluded.bind_address,
                bind_port = excluded.bind_port,
                target_host = excluded.target_host,
                target_port = excluded.target_port,
                auto_start = excluded.auto_start,
                vault_id = excluded.vault_id,
                updated_at = excluded.updated_at",
            params![
                id,
                label,
                input.forward_type.as_str(),
                input.host_id,
                bind_address,
                i64::from(input.bind_port),
                target_host,
                target_port.map(i64::from),
                bool_to_i64(input.auto_start),
                vault_id,
                created_at,
                timestamp,
            ],
        )
        .map_err(map_sql_err)?;

        conn.query_row(
            "SELECT * FROM port_forwards WHERE id = ?1",
            [&id],
            row_to_port_forward,
        )
        .map_err(map_sql_err)
    }

    pub fn delete_port_forward(&self, id: &str) -> Result<(), GemaError> {
        let conn = self.lock_conn()?;
        let vault_id: Option<String> = conn
            .query_row(
                "SELECT vault_id FROM port_forwards WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sql_err)?
            .flatten();
        let changed = conn
            .execute("DELETE FROM port_forwards WHERE id = ?1", [id])
            .map_err(map_sql_err)?;
        if changed > 0 {
            if let Some(vid) = vault_id {
                insert_tombstone_conn(&conn, &vid, "port_forward", id)?;
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------------
    // Vault Markdown Notes (v3)
    // ------------------------------------------------------------------

    pub fn list_notes(&self) -> Result<Vec<Note>, GemaError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare("SELECT * FROM notes ORDER BY updated_at DESC, title COLLATE NOCASE")
            .map_err(map_sql_err)?;
        let rows = stmt.query_map([], row_to_note).map_err(map_sql_err)?;
        collect_rows(rows)
    }

    pub fn get_note(&self, id: &str) -> Result<Option<Note>, GemaError> {
        let conn = self.lock_conn()?;
        conn.query_row("SELECT * FROM notes WHERE id = ?1", [id], row_to_note)
            .optional()
            .map_err(map_sql_err)
    }

    pub fn save_note(&self, input: NoteInput) -> Result<Note, GemaError> {
        let title = input.title.trim().to_string();
        if title.is_empty() {
            return Err(GemaError::Validation("Note title is required".to_string()));
        }
        let conn = self.lock_conn()?;
        let id = input
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(new_id);

        let existing = conn
            .query_row("SELECT * FROM notes WHERE id = ?1", [&id], row_to_note)
            .optional()
            .map_err(map_sql_err)?;

        let host_id = empty_to_null(input.host_id);
        if let Some(ref hid) = host_id {
            let exists: Option<String> = conn
                .query_row("SELECT id FROM hosts WHERE id = ?1", [hid], |r| r.get(0))
                .optional()
                .map_err(map_sql_err)?;
            if exists.is_none() {
                return Err(GemaError::NotFound(format!("host '{hid}'")));
            }
        }

        let tags_json = serde_json::to_string(&normalize_tags(input.tags))
            .map_err(|err| GemaError::Storage(format!("failed to serialize note tags: {err}")))?;
        let vault_id = empty_to_null(input.vault_id)
            .or_else(|| existing.as_ref().and_then(|n| n.vault_id.clone()));
        let timestamp = now_iso();
        let created_at = existing
            .as_ref()
            .map(|n| n.created_at.clone())
            .unwrap_or_else(|| timestamp.clone());

        conn.execute(
            "INSERT INTO notes (
                id, title, content, tags, vault_id, host_id, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(id) DO UPDATE SET
                title = excluded.title,
                content = excluded.content,
                tags = excluded.tags,
                vault_id = excluded.vault_id,
                host_id = excluded.host_id,
                updated_at = excluded.updated_at",
            params![
                id,
                title,
                input.content,
                tags_json,
                vault_id,
                host_id,
                created_at,
                timestamp,
            ],
        )
        .map_err(map_sql_err)?;

        conn.query_row("SELECT * FROM notes WHERE id = ?1", [&id], row_to_note)
            .map_err(map_sql_err)
    }

    pub fn delete_note(&self, id: &str) -> Result<(), GemaError> {
        let conn = self.lock_conn()?;
        let vault_id: Option<String> = conn
            .query_row("SELECT vault_id FROM notes WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()
            .map_err(map_sql_err)?
            .flatten();
        let changed = conn
            .execute("DELETE FROM notes WHERE id = ?1", [id])
            .map_err(map_sql_err)?;
        if changed > 0 {
            if let Some(vid) = vault_id {
                insert_tombstone_conn(&conn, &vid, "note", id)?;
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------------
    // Persistent Browser Profiles (v5)
    // ------------------------------------------------------------------

    pub fn list_browser_profiles(&self) -> Result<Vec<BrowserProfile>, GemaError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare("SELECT * FROM browser_profiles ORDER BY label COLLATE NOCASE ASC")
            .map_err(map_sql_err)?;
        let rows = stmt
            .query_map([], row_to_browser_profile)
            .map_err(map_sql_err)?;
        collect_rows(rows)
    }

    pub fn create_browser_profile(
        &self,
        input: BrowserProfileInput,
    ) -> Result<BrowserProfile, GemaError> {
        let label = input.label.trim().to_string();
        if label.is_empty() {
            return Err(GemaError::Validation(
                "Browser profile label is required".to_string(),
            ));
        }
        let url = input.url.trim().to_string();
        let tags_json = serde_json::to_string(&normalize_tags(input.tags))
            .map_err(|err| GemaError::Storage(format!("failed to serialize tags: {err}")))?;
        let id = new_id();
        let timestamp = now_iso();

        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO browser_profiles (
                id, label, url, ignore_tls_errors, tags_json, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                id,
                label,
                url,
                bool_to_i64(input.ignore_tls_errors),
                tags_json,
                timestamp,
                timestamp,
            ],
        )
        .map_err(map_sql_err)?;

        conn.query_row(
            "SELECT * FROM browser_profiles WHERE id = ?1",
            [&id],
            row_to_browser_profile,
        )
        .map_err(map_sql_err)
    }

    pub fn update_browser_profile(
        &self,
        id: &str,
        input: BrowserProfileInput,
    ) -> Result<BrowserProfile, GemaError> {
        let label = input.label.trim().to_string();
        if label.is_empty() {
            return Err(GemaError::Validation(
                "Browser profile label is required".to_string(),
            ));
        }
        let url = input.url.trim().to_string();
        let tags_json = serde_json::to_string(&normalize_tags(input.tags))
            .map_err(|err| GemaError::Storage(format!("failed to serialize tags: {err}")))?;
        let timestamp = now_iso();

        let conn = self.lock_conn()?;
        let changed = conn
            .execute(
                "UPDATE browser_profiles
                 SET label = ?2, url = ?3, ignore_tls_errors = ?4, tags_json = ?5, updated_at = ?6
                 WHERE id = ?1",
                params![
                    id,
                    label,
                    url,
                    bool_to_i64(input.ignore_tls_errors),
                    tags_json,
                    timestamp,
                ],
            )
            .map_err(map_sql_err)?;
        if changed == 0 {
            return Err(GemaError::NotFound(format!("browser profile '{id}'")));
        }

        conn.query_row(
            "SELECT * FROM browser_profiles WHERE id = ?1",
            [id],
            row_to_browser_profile,
        )
        .map_err(map_sql_err)
    }

    pub fn delete_browser_profile(&self, id: &str) -> Result<(), GemaError> {
        let conn = self.lock_conn()?;
        conn.execute("DELETE FROM browser_profiles WHERE id = ?1", [id])
            .map_err(map_sql_err)?;
        Ok(())
    }

    // ------------------------------------------------------------------
    // Session Logs Metadata & Retention (v3)
    // ------------------------------------------------------------------

    pub fn list_session_logs(
        &self,
        search: Option<&str>,
        session_type: Option<SessionLogType>,
        limit: Option<usize>,
    ) -> Result<Vec<SessionLog>, GemaError> {
        let conn = self.lock_conn()?;
        let mut sql = String::from("SELECT * FROM session_logs");
        let mut conditions: Vec<&'static str> = Vec::new();
        let mut values: Vec<rusqlite::types::Value> = Vec::new();

        if let Some(q) = search.map(str::trim).filter(|s| !s.is_empty()) {
            let pattern = format!("%{q}%");
            conditions.push("(host_label LIKE ?1 OR target_address LIKE ?1 OR user_email LIKE ?1)");
            values.push(rusqlite::types::Value::Text(pattern));
        }

        if let Some(kind) = session_type {
            let idx = values.len() + 1;
            let clause = match idx {
                1 => "session_type = ?1",
                _ => "session_type = ?2",
            };
            conditions.push(clause);
            values.push(rusqlite::types::Value::Text(kind.as_str().to_string()));
        }

        if !conditions.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&conditions.join(" AND "));
        }
        sql.push_str(" ORDER BY started_at DESC");

        if let Some(lim) = limit.filter(|l| *l > 0) {
            let idx = values.len() + 1;
            sql.push_str(&format!(" LIMIT ?{idx}"));
            values.push(rusqlite::types::Value::Integer(
                i64::try_from(lim).unwrap_or(i64::MAX),
            ));
        }

        let mut stmt = conn.prepare(&sql).map_err(map_sql_err)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(values), row_to_session_log)
            .map_err(map_sql_err)?;
        collect_rows(rows)
    }

    pub fn get_session_log(&self, id: &str) -> Result<Option<SessionLog>, GemaError> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT * FROM session_logs WHERE id = ?1",
            [id],
            row_to_session_log,
        )
        .optional()
        .map_err(map_sql_err)
    }

    pub fn create_session_log(&self, input: SessionLogInput) -> Result<SessionLog, GemaError> {
        let conn = self.lock_conn()?;
        let id = input
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(new_id);
        let started_at = input
            .started_at
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(now_iso);
        let host_id = empty_to_null(input.host_id);
        let user_email = empty_to_null(input.user_email);

        conn.execute(
            "INSERT INTO session_logs (
                id, session_id, session_type, host_id, host_label, target_address,
                started_at, ended_at, byte_count, file_path, saved, user_email
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                id,
                input.session_id,
                input.session_type.as_str(),
                host_id,
                input.host_label,
                input.target_address,
                started_at,
                input.ended_at,
                i64::try_from(input.byte_count).unwrap_or(i64::MAX),
                input.file_path,
                bool_to_i64(input.saved),
                user_email,
            ],
        )
        .map_err(map_sql_err)?;

        conn.query_row(
            "SELECT * FROM session_logs WHERE id = ?1",
            [&id],
            row_to_session_log,
        )
        .map_err(map_sql_err)
    }

    pub fn update_session_log(
        &self,
        id: &str,
        ended_at: Option<String>,
        byte_count: u64,
    ) -> Result<Option<SessionLog>, GemaError> {
        let conn = self.lock_conn()?;
        let existing = conn
            .query_row(
                "SELECT * FROM session_logs WHERE id = ?1",
                [id],
                row_to_session_log,
            )
            .optional()
            .map_err(map_sql_err)?;
        let Some(current) = existing else {
            return Ok(None);
        };
        let next_ended = ended_at.or(current.ended_at);

        conn.execute(
            "UPDATE session_logs SET ended_at = ?1, byte_count = ?2 WHERE id = ?3",
            params![
                next_ended,
                i64::try_from(byte_count).unwrap_or(i64::MAX),
                id,
            ],
        )
        .map_err(map_sql_err)?;

        conn.query_row(
            "SELECT * FROM session_logs WHERE id = ?1",
            [id],
            row_to_session_log,
        )
        .optional()
        .map_err(map_sql_err)
    }

    pub fn toggle_session_log_saved(
        &self,
        id: &str,
        saved: bool,
    ) -> Result<Option<SessionLog>, GemaError> {
        let conn = self.lock_conn()?;
        let changed = conn
            .execute(
                "UPDATE session_logs SET saved = ?1 WHERE id = ?2",
                params![bool_to_i64(saved), id],
            )
            .map_err(map_sql_err)?;
        if changed == 0 {
            return Ok(None);
        }
        conn.query_row(
            "SELECT * FROM session_logs WHERE id = ?1",
            [id],
            row_to_session_log,
        )
        .optional()
        .map_err(map_sql_err)
    }

    pub fn delete_session_log(&self, id: &str) -> Result<(), GemaError> {
        let mut conn = self.lock_conn()?;
        let file_path: Option<String> = conn
            .query_row(
                "SELECT file_path FROM session_logs WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()
            .map_err(map_sql_err)?;
        if let Some(path) = file_path {
            let _ = std::fs::remove_file(path);
        }
        let tx = conn.transaction().map_err(map_sql_err)?;
        tx.execute("DELETE FROM session_logs WHERE id = ?1", [id])
            .map_err(map_sql_err)?;
        tx.commit().map_err(map_sql_err)?;
        Ok(())
    }

    pub fn clear_unsaved_session_logs(&self) -> Result<SessionLogPruneResult, GemaError> {
        let mut conn = self.lock_conn()?;
        remove_matching_session_logs(
            &mut conn,
            "SELECT id, file_path, byte_count FROM session_logs WHERE saved = 0",
            [],
        )
    }

    pub fn prune_session_logs(
        &self,
        older_than_days: u32,
    ) -> Result<SessionLogPruneResult, GemaError> {
        if older_than_days == 0 {
            return Ok(SessionLogPruneResult::default());
        }
        let cutoff = (Utc::now() - ChronoDuration::days(i64::from(older_than_days))).to_rfc3339();
        let mut conn = self.lock_conn()?;
        remove_matching_session_logs(
            &mut conn,
            "SELECT id, file_path, byte_count FROM session_logs WHERE saved = 0 AND started_at < ?1",
            params![cutoff],
        )
    }

    // ------------------------------------------------------------------
    // Zero-Knowledge Team Sync Credentials, Config, Vaults & Tombstones
    // ------------------------------------------------------------------

    pub fn get_sync_token(&self) -> Result<Option<Zeroizing<String>>, GemaError> {
        self.secrets.get_secret(SYNC_TOKEN_SECRET)
    }

    pub fn set_sync_token(&self, token: &str) -> Result<(), GemaError> {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            return Err(GemaError::Validation(
                "Team sync bearer token cannot be empty".to_string(),
            ));
        }
        self.secrets.set_secret(SYNC_TOKEN_SECRET, trimmed)
    }

    pub fn get_sync_private_key(&self) -> Result<Option<Zeroizing<String>>, GemaError> {
        self.secrets.get_secret(SYNC_PRIVATE_KEY_SECRET)
    }

    pub fn set_sync_private_key(&self, private_key_b64: &str) -> Result<(), GemaError> {
        let trimmed = private_key_b64.trim();
        if trimmed.is_empty() {
            return Err(GemaError::Validation(
                "X25519 private key cannot be empty".to_string(),
            ));
        }
        self.secrets.set_secret(SYNC_PRIVATE_KEY_SECRET, trimmed)
    }

    pub fn clear_sync_credentials(&self) -> Result<(), GemaError> {
        self.secrets.delete_secret(SYNC_TOKEN_SECRET)?;
        self.secrets.delete_secret(SYNC_PRIVATE_KEY_SECRET)?;
        Ok(())
    }

    pub fn get_team_config(&self) -> Result<Option<TeamConfig>, GemaError> {
        let conn = self.lock_conn()?;
        conn.query_row("SELECT * FROM team_configs LIMIT 1", [], row_to_team_config)
            .optional()
            .map_err(map_sql_err)
    }

    pub fn save_team_config(&self, config: &TeamConfig) -> Result<(), GemaError> {
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(map_sql_err)?;
        tx.execute("DELETE FROM team_configs", [])
            .map_err(map_sql_err)?;
        tx.execute(
            "INSERT INTO team_configs (
                id, server_url, user_id, email, public_key,
                team_id, team_name, team_role, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                config.id,
                config.server_url,
                config.user_id,
                config.email,
                config.public_key,
                config.team_id,
                config.team_name,
                config.team_role,
                config.created_at,
                config.updated_at,
            ],
        )
        .map_err(map_sql_err)?;
        tx.commit().map_err(map_sql_err)
    }

    pub fn clear_team_config(&self) -> Result<(), GemaError> {
        {
            let mut conn = self.lock_conn()?;
            let tx = conn.transaction().map_err(map_sql_err)?;
            tx.execute("DELETE FROM team_configs", [])
                .map_err(map_sql_err)?;
            tx.execute("DELETE FROM team_vaults", [])
                .map_err(map_sql_err)?;
            tx.execute("DELETE FROM sync_tombstones", [])
                .map_err(map_sql_err)?;
            tx.commit().map_err(map_sql_err)?;
        }
        let _ = self.clear_sync_credentials();
        Ok(())
    }

    pub fn list_team_vaults(&self) -> Result<Vec<TeamVault>, GemaError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare("SELECT * FROM team_vaults ORDER BY name COLLATE NOCASE")
            .map_err(map_sql_err)?;
        let rows = stmt.query_map([], row_to_team_vault).map_err(map_sql_err)?;
        collect_rows(rows)
    }

    pub fn get_team_vault(&self, vault_id: &str) -> Result<Option<TeamVault>, GemaError> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "SELECT * FROM team_vaults WHERE id = ?1",
            [vault_id],
            row_to_team_vault,
        )
        .optional()
        .map_err(map_sql_err)
    }

    pub fn upsert_team_vault(&self, vault: &TeamVault) -> Result<(), GemaError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "INSERT INTO team_vaults (
                id, team_id, name, encrypted_key, role, key_epoch,
                rotation_required, last_version, last_sync_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(id) DO UPDATE SET
                team_id = excluded.team_id,
                name = excluded.name,
                encrypted_key = excluded.encrypted_key,
                role = excluded.role,
                key_epoch = excluded.key_epoch,
                rotation_required = excluded.rotation_required",
            params![
                vault.id,
                vault.team_id,
                vault.name,
                vault.encrypted_key,
                vault.role,
                i64::from(vault.key_epoch),
                bool_to_i64(vault.rotation_required),
                vault.last_version,
                vault.last_sync_at,
            ],
        )
        .map_err(map_sql_err)?;
        Ok(())
    }

    pub fn update_team_vault_sync_state(
        &self,
        vault_id: &str,
        last_version: i64,
        last_sync_at: &str,
    ) -> Result<(), GemaError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "UPDATE team_vaults SET last_version = ?1, last_sync_at = ?2 WHERE id = ?3",
            params![last_version, last_sync_at, vault_id],
        )
        .map_err(map_sql_err)?;
        Ok(())
    }

    pub fn list_sync_tombstones(&self, vault_id: &str) -> Result<Vec<SyncTombstone>, GemaError> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT vault_id, entity_type, entity_id, deleted_at
                 FROM sync_tombstones WHERE vault_id = ?1 ORDER BY deleted_at ASC",
            )
            .map_err(map_sql_err)?;
        let rows = stmt
            .query_map([vault_id], |row| {
                Ok(SyncTombstone {
                    vault_id: row.get("vault_id")?,
                    entity_type: row.get("entity_type")?,
                    entity_id: row.get("entity_id")?,
                    deleted_at: row.get("deleted_at")?,
                })
            })
            .map_err(map_sql_err)?;
        collect_rows(rows)
    }

    pub fn record_sync_tombstone(
        &self,
        vault_id: &str,
        entity_type: &str,
        entity_id: &str,
    ) -> Result<(), GemaError> {
        let conn = self.lock_conn()?;
        insert_tombstone_conn(&conn, vault_id, entity_type, entity_id)
    }

    pub fn clear_sync_tombstones(&self, vault_id: &str) -> Result<(), GemaError> {
        let conn = self.lock_conn()?;
        conn.execute(
            "DELETE FROM sync_tombstones WHERE vault_id = ?1",
            [vault_id],
        )
        .map_err(map_sql_err)?;
        Ok(())
    }

    /// Removes an entity locally when applying a remote `deleted: true` sync item without
    /// generating a redundant tombstone.
    pub fn delete_synced_entity(&self, entity_type: &str, id: &str) -> Result<(), GemaError> {
        match entity_type {
            "host" => {
                let existing = {
                    let conn = self.lock_conn()?;
                    let existing: Option<Host> = conn
                        .query_row("SELECT * FROM hosts WHERE id = ?1", [id], row_to_host)
                        .optional()
                        .map_err(map_sql_err)?;
                    conn.execute("DELETE FROM hosts WHERE id = ?1", [id])
                        .map_err(map_sql_err)?;
                    existing
                };
                if let Some(host) = existing {
                    if host.has_password {
                        let _ = self.secrets.delete_secret(&host_password_key(id));
                    }
                    if host.has_telnet_password {
                        let _ = self.secrets.delete_secret(&host_telnet_password_key(id));
                    }
                    if host.has_proxy_password {
                        let _ = self.secrets.delete_secret(&host_proxy_password_key(id));
                    }
                }
            }
            "group" => {
                let conn = self.lock_conn()?;
                conn.execute("DELETE FROM groups WHERE id = ?1", [id])
                    .map_err(map_sql_err)?;
            }
            "snippet" => {
                let conn = self.lock_conn()?;
                conn.execute("DELETE FROM snippets WHERE id = ?1", [id])
                    .map_err(map_sql_err)?;
            }
            "port_forward" => {
                let conn = self.lock_conn()?;
                conn.execute("DELETE FROM port_forwards WHERE id = ?1", [id])
                    .map_err(map_sql_err)?;
            }
            "note" => {
                let conn = self.lock_conn()?;
                conn.execute("DELETE FROM notes WHERE id = ?1", [id])
                    .map_err(map_sql_err)?;
            }
            _ => {}
        }
        Ok(())
    }
}

fn insert_tombstone_conn(
    conn: &Connection,
    vault_id: &str,
    entity_type: &str,
    entity_id: &str,
) -> Result<(), GemaError> {
    conn.execute(
        "INSERT INTO sync_tombstones (vault_id, entity_type, entity_id, deleted_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(vault_id, entity_type, entity_id) DO UPDATE SET deleted_at = excluded.deleted_at",
        params![vault_id, entity_type, entity_id, now_iso()],
    )
    .map_err(map_sql_err)?;
    Ok(())
}

fn remove_matching_session_logs<P: rusqlite::Params>(
    conn: &mut Connection,
    select_sql: &str,
    params: P,
) -> Result<SessionLogPruneResult, GemaError> {
    let candidates: Vec<(String, String, u64)> = {
        let mut stmt = conn.prepare(select_sql).map_err(map_sql_err)?;
        let rows = stmt
            .query_map(params, |row| {
                let id: String = row.get(0)?;
                let path: String = row.get(1)?;
                let bytes_i64: i64 = row.get(2)?;
                Ok((id, path, u64::try_from(bytes_i64).unwrap_or(0)))
            })
            .map_err(map_sql_err)?;
        collect_rows(rows)?
    };

    if candidates.is_empty() {
        return Ok(SessionLogPruneResult::default());
    }

    let mut freed_bytes: u64 = 0;
    let tx = conn.transaction().map_err(map_sql_err)?;
    {
        let mut del = tx
            .prepare("DELETE FROM session_logs WHERE id = ?1")
            .map_err(map_sql_err)?;
        for (id, path, bytes) in &candidates {
            let _ = std::fs::remove_file(path);
            freed_bytes = freed_bytes.saturating_add(*bytes);
            del.execute([id]).map_err(map_sql_err)?;
        }
    }
    tx.commit().map_err(map_sql_err)?;

    Ok(SessionLogPruneResult {
        pruned_count: candidates.len(),
        freed_bytes,
    })
}

fn new_id() -> Id {
    Uuid::new_v4().to_string()
}

fn now_iso() -> String {
    Utc::now().to_rfc3339()
}

fn bool_to_i64(flag: bool) -> i64 {
    i64::from(flag)
}

fn empty_to_null(value: Option<String>) -> Option<String> {
    value.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

fn validate_port(port: Option<u16>) -> Result<Option<u16>, GemaError> {
    match port {
        Some(0) => Err(GemaError::Validation(
            "Port must be between 1 and 65535".to_string(),
        )),
        other => Ok(other),
    }
}

fn normalize_tags(tags: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in tags {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
            out.push(trimmed.to_string());
        }
    }
    out
}

fn apply_secret_update(
    secrets: &dyn SecretStore,
    key: &str,
    existing_has: bool,
    update: &SecretUpdate,
) -> Result<bool, GemaError> {
    match update {
        SecretUpdate::Keep => Ok(existing_has),
        SecretUpdate::Clear => {
            if existing_has {
                secrets.delete_secret(key)?;
            }
            Ok(false)
        }
        SecretUpdate::Set(value) => {
            if value.is_empty() {
                if existing_has {
                    secrets.delete_secret(key)?;
                }
                Ok(false)
            } else {
                secrets.set_secret(key, value.as_str())?;
                Ok(true)
            }
        }
    }
}

fn assert_no_group_cycle(
    conn: &Connection,
    group_id: &str,
    parent_id: Option<&str>,
) -> Result<(), GemaError> {
    let mut cur = parent_id.map(str::to_owned);
    let mut seen = HashSet::new();
    while let Some(id) = cur {
        if id == group_id || !seen.insert(id.clone()) {
            return Err(GemaError::Validation(
                "A group cannot be inside itself".to_string(),
            ));
        }
        cur = conn
            .query_row("SELECT parent_id FROM groups WHERE id = ?1", [&id], |row| {
                row.get::<_, Option<String>>(0)
            })
            .optional()
            .map_err(map_sql_err)?
            .flatten();
    }
    Ok(())
}

fn assert_no_jump_cycle(
    conn: &Connection,
    host_id: &str,
    jump_host_id: Option<&str>,
) -> Result<(), GemaError> {
    let mut cur = jump_host_id.map(str::to_owned);
    let mut seen = HashSet::new();
    while let Some(id) = cur {
        if id == host_id || !seen.insert(id.clone()) {
            return Err(GemaError::Validation(
                "Circular jump host reference detected".to_string(),
            ));
        }
        cur = conn
            .query_row(
                "SELECT jump_host_id FROM hosts WHERE id = ?1",
                [&id],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()
            .map_err(map_sql_err)?
            .flatten();
    }
    Ok(())
}

fn row_to_group(row: &Row<'_>) -> rusqlite::Result<Group> {
    let port_i64: Option<i64> = row.get("default_port")?;
    Ok(Group {
        id: row.get("id")?,
        name: row.get("name")?,
        parent_id: row.get("parent_id")?,
        default_username: row.get("default_username")?,
        default_port: port_i64.and_then(|p| u16::try_from(p).ok()),
        default_identity_id: row.get("default_identity_id")?,
        theme: row.get("theme")?,
        vault_id: row.get("vault_id")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn row_to_host(row: &Row<'_>) -> rusqlite::Result<Host> {
    let port_i64: Option<i64> = row.get("port")?;
    let telnet_port_i64: Option<i64> = row.get("telnet_port")?;
    let proxy_port_i64: Option<i64> = row.get("proxy_port")?;
    let tags_raw: String = row.get("tags")?;
    let tags: Vec<String> = serde_json::from_str(&tags_raw).unwrap_or_default();
    let backspace_raw: String = row.get("backspace")?;
    let proxy_type_raw: Option<String> = row.get("proxy_type")?;

    Ok(Host {
        id: row.get("id")?,
        label: row.get("label")?,
        address: row.get("address")?,
        port: port_i64.and_then(|p| u16::try_from(p).ok()),
        group_id: row.get("group_id")?,
        tags,
        os_hint: row.get("os_hint")?,
        username: row.get("username")?,
        has_password: row.get::<_, i64>("has_password")? == 1,
        identity_id: row.get("identity_id")?,
        key_id: row.get("key_id")?,
        jump_host_id: row.get("jump_host_id")?,
        theme: row.get("theme")?,
        agent_forwarding: row.get::<_, i64>("agent_forwarding")? == 1,
        startup_snippet_id: row.get("startup_snippet_id")?,
        backspace: BackspaceMode::parse(&backspace_raw),
        mosh_enabled: row.get::<_, i64>("mosh_enabled")? == 1,
        telnet_enabled: row.get::<_, i64>("telnet_enabled")? == 1,
        telnet_port: telnet_port_i64.and_then(|p| u16::try_from(p).ok()),
        telnet_username: row.get("telnet_username")?,
        has_telnet_password: row.get::<_, i64>("has_telnet_password")? == 1,
        proxy_type: proxy_type_raw.as_deref().and_then(ProxyType::parse),
        proxy_host: row.get("proxy_host")?,
        proxy_port: proxy_port_i64.and_then(|p| u16::try_from(p).ok()),
        proxy_username: row.get("proxy_username")?,
        has_proxy_password: row.get::<_, i64>("has_proxy_password")? == 1,
        favorite: row.get::<_, i64>("favorite")? == 1,
        vault_id: row.get("vault_id")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn row_to_identity(row: &Row<'_>) -> rusqlite::Result<Identity> {
    Ok(Identity {
        id: row.get("id")?,
        label: row.get("label")?,
        username: row.get("username")?,
        has_password: row.get::<_, i64>("has_password")? == 1,
        key_id: row.get("key_id")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn row_to_key(row: &Row<'_>) -> rusqlite::Result<SshKey> {
    let type_raw: String = row.get("type")?;
    let key_type = KeyType::parse(&type_raw).unwrap_or(KeyType::Ed25519);
    Ok(SshKey {
        id: row.get("id")?,
        label: row.get("label")?,
        key_type,
        public_key: row.get("public_key")?,
        certificate: row.get("certificate")?,
        encrypted: row.get::<_, i64>("encrypted")? == 1,
        has_passphrase: row.get::<_, i64>("has_passphrase")? == 1,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn row_to_known_host(row: &Row<'_>) -> rusqlite::Result<KnownHost> {
    let port_i64: i64 = row.get("port")?;
    Ok(KnownHost {
        id: row.get("id")?,
        host: row.get("host")?,
        port: u16::try_from(port_i64).unwrap_or(22),
        key_type: row.get("key_type")?,
        fingerprint: row.get("fingerprint_sha256")?,
        public_key: row.get("public_key")?,
        added_at: row.get("added_at")?,
    })
}

fn row_to_snippet(row: &Row<'_>) -> rusqlite::Result<Snippet> {
    let tags_raw: String = row.get("tags")?;
    let tags: Vec<String> = serde_json::from_str(&tags_raw).unwrap_or_default();
    Ok(Snippet {
        id: row.get("id")?,
        label: row.get("label")?,
        text: row.get("text")?,
        tags,
        vault_id: row.get("vault_id")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn row_to_remote_desktop(row: &Row<'_>) -> rusqlite::Result<RemoteDesktop> {
    let protocol: String = row.get("protocol")?;
    let port: Option<i64> = row.get("port")?;
    Ok(RemoteDesktop {
        id: row.get("id")?,
        label: row.get("label")?,
        protocol: RemoteProtocol::parse(&protocol).unwrap_or_default(),
        address: row.get("address")?,
        port: port.and_then(|p| u16::try_from(p).ok()),
        username: row.get("username")?,
        domain: row.get("domain")?,
        nla: row.get::<_, i64>("nla")? == 1,
        via_host_id: row.get("via_host_id")?,
        has_password: row.get::<_, i64>("has_password")? == 1,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn row_to_port_forward(row: &Row<'_>) -> rusqlite::Result<PortForward> {
    let type_raw: String = row.get("type")?;
    let forward_type = PortForwardType::parse(&type_raw).unwrap_or(PortForwardType::Local);
    let bind_port_i64: i64 = row.get("bind_port")?;
    let target_port_i64: Option<i64> = row.get("target_port")?;
    Ok(PortForward {
        id: row.get("id")?,
        label: row.get("label")?,
        forward_type,
        host_id: row.get("host_id")?,
        bind_address: row.get("bind_address")?,
        bind_port: u16::try_from(bind_port_i64).unwrap_or(0),
        target_host: row.get("target_host")?,
        target_port: target_port_i64.and_then(|p| u16::try_from(p).ok()),
        auto_start: row.get::<_, i64>("auto_start")? == 1,
        vault_id: row.get("vault_id")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn row_to_note(row: &Row<'_>) -> rusqlite::Result<Note> {
    let tags_raw: String = row.get("tags")?;
    let tags: Vec<String> = serde_json::from_str(&tags_raw).unwrap_or_default();
    Ok(Note {
        id: row.get("id")?,
        title: row.get("title")?,
        content: row.get("content")?,
        tags,
        vault_id: row.get("vault_id")?,
        host_id: row.get("host_id")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn row_to_session_log(row: &Row<'_>) -> rusqlite::Result<SessionLog> {
    let type_raw: String = row.get("session_type")?;
    let byte_count_i64: i64 = row.get("byte_count")?;
    Ok(SessionLog {
        id: row.get("id")?,
        session_id: row.get("session_id")?,
        session_type: SessionLogType::parse(&type_raw).unwrap_or_default(),
        host_id: row.get("host_id")?,
        host_label: row.get("host_label")?,
        target_address: row.get("target_address")?,
        started_at: row.get("started_at")?,
        ended_at: row.get("ended_at")?,
        byte_count: u64::try_from(byte_count_i64).unwrap_or(0),
        file_path: row.get("file_path")?,
        saved: row.get::<_, i64>("saved")? == 1,
        user_email: row.get("user_email")?,
    })
}

fn row_to_team_config(row: &Row<'_>) -> rusqlite::Result<TeamConfig> {
    Ok(TeamConfig {
        id: row.get("id")?,
        server_url: row.get("server_url")?,
        user_id: row.get("user_id")?,
        email: row.get("email")?,
        public_key: row.get("public_key")?,
        team_id: row.get("team_id")?,
        team_name: row.get("team_name")?,
        team_role: row.get("team_role")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn row_to_team_vault(row: &Row<'_>) -> rusqlite::Result<TeamVault> {
    let epoch_i64: i64 = row.get("key_epoch")?;
    Ok(TeamVault {
        id: row.get("id")?,
        team_id: row.get("team_id")?,
        name: row.get("name")?,
        encrypted_key: row.get("encrypted_key")?,
        role: row.get("role")?,
        key_epoch: u32::try_from(epoch_i64).unwrap_or(1),
        rotation_required: row.get::<_, i64>("rotation_required")? == 1,
        last_version: row.get("last_version")?,
        last_sync_at: row.get("last_sync_at")?,
    })
}

fn row_to_browser_profile(row: &Row<'_>) -> rusqlite::Result<BrowserProfile> {
    let tags_raw: String = row.get("tags_json")?;
    let tags: Vec<String> = serde_json::from_str(&tags_raw).unwrap_or_default();
    Ok(BrowserProfile {
        id: row.get("id")?,
        label: row.get("label")?,
        url: row.get("url")?,
        ignore_tls_errors: row.get::<_, i64>("ignore_tls_errors")? == 1,
        tags,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn collect_rows<T>(
    rows: rusqlite::MappedRows<'_, impl FnMut(&Row<'_>) -> rusqlite::Result<T>>,
) -> Result<Vec<T>, GemaError> {
    let mut out = Vec::new();
    for item in rows {
        out.push(item.map_err(map_sql_err)?);
    }
    Ok(out)
}

fn map_sql_err(err: rusqlite::Error) -> GemaError {
    GemaError::Storage(format!("SQLite error: {err}"))
}
