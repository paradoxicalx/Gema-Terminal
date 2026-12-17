//! Zero-Knowledge E2EE Team Sync engine orchestrating account setup, key wrapping,
//! encrypted delta push/pull, and cross-device foreign-key-safe merges.

use chrono::Utc;
use gema_core::domain::{
    Group, GroupInput, Host, HostInput, Note, NoteInput, PortForward, PortForwardInput,
    SecretUpdate, Snippet, SnippetInput, TeamConfig, TeamVault,
};
use gema_core::GemaError;
use gema_crypto::sync_crypto::{
    decrypt_payload, decrypt_vault_key, derive_default_auth_hash, encrypt_payload,
    encrypt_vault_key, generate_user_keypair, generate_vault_key, public_key_from_private,
    unwrap_private_key_with_password, wrap_private_key_with_password,
};
use gema_storage::VaultStore;
use zeroize::Zeroizing;

use crate::client::{
    normalize_server_url, ApiAuthResponse, ApiEncryptedItemInput, ApiSyncRequest, ApiTeamMember,
    ApiVault, RegisterParams, SyncClient,
};

const ENTITY_ORDER: &[&str] = &["group", "snippet", "host", "port_forward", "note"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncSummary {
    pub vault_id: String,
    pub pushed: usize,
    pub pulled: usize,
    pub current_version: i64,
}

/// Registers a new Team Sync account, generating client-side X25519 identity + password-wrapped
/// private key backup and storing credentials exclusively in the OS keychain.
pub async fn register_account(
    store: &VaultStore,
    server_url: &str,
    email: &str,
    password: &str,
    team_name: &str,
) -> Result<TeamConfig, GemaError> {
    let normalized_url = normalize_server_url(server_url)?;
    let email_clean = email.trim().to_ascii_lowercase();
    if email_clean.is_empty() || !email_clean.contains('@') {
        return Err(GemaError::Validation(
            "Enter a valid email address".to_string(),
        ));
    }
    if password.chars().count() < 8 {
        return Err(GemaError::Validation(
            "Use at least 8 characters for account password".to_string(),
        ));
    }

    let keypair = generate_user_keypair();
    let encrypted_private_key = wrap_private_key_with_password(&keypair.private_key, password)?;
    let default_vault_key = generate_vault_key();
    let encrypted_default_key = encrypt_vault_key(&keypair.public_key, &default_vault_key)?;
    let auth_hash = derive_default_auth_hash(password);

    let team_opt = Some(team_name.trim()).filter(|s| !s.is_empty());

    let client = SyncClient::new()?;
    let auth = client
        .register(
            &normalized_url,
            &RegisterParams {
                email: &email_clean,
                password_hash: &auth_hash,
                public_key: &keypair.public_key,
                team_name: team_opt,
                encrypted_default_key: Some(&encrypted_default_key),
                encrypted_private_key: Some(&encrypted_private_key),
            },
        )
        .await?;

    persist_auth_session(store, &normalized_url, &auth, &keypair.private_key)
}

/// Logs in to an existing Team Sync server and restores the client's X25519 private key from
/// the server-hosted password backup (or fails closed if missing/mismatched).
pub async fn login_account(
    store: &VaultStore,
    server_url: &str,
    email: &str,
    password: &str,
) -> Result<TeamConfig, GemaError> {
    let normalized_url = normalize_server_url(server_url)?;
    let email_clean = email.trim().to_ascii_lowercase();
    if email_clean.is_empty() || password.is_empty() {
        return Err(GemaError::Validation(
            "Email and password are required".to_string(),
        ));
    }

    let auth_hash = derive_default_auth_hash(password);
    let client = SyncClient::new()?;
    let auth = client
        .login(&normalized_url, &email_clean, &auth_hash)
        .await?;

    let priv_key_b64: Zeroizing<String> = if let Some(backup) = &auth.user.encrypted_private_key {
        unwrap_private_key_with_password(backup, password)?
    } else if let Ok(Some(local_priv)) = store.get_sync_private_key() {
        if public_key_from_private(&local_priv).ok().as_deref()
            == Some(auth.user.public_key.as_str())
        {
            let backup = wrap_private_key_with_password(&local_priv, password)?;
            let _ = client
                .set_key_backup(&normalized_url, &auth.token, &backup)
                .await;
            local_priv
        } else {
            return Err(GemaError::AuthFailed(
                "Server has no matching X25519 private key backup for this account".to_string(),
            ));
        }
    } else {
        return Err(GemaError::AuthFailed(
            "Account has no password-wrapped private key backup on the server".to_string(),
        ));
    };

    if public_key_from_private(&priv_key_b64)? != auth.user.public_key {
        return Err(GemaError::AuthFailed(
            "Recovered private key does not match account public key".to_string(),
        ));
    }

    persist_auth_session(store, &normalized_url, &auth, &priv_key_b64)
}

/// Refreshes teams and accessible encrypted vaults from `/api/v1/auth/me`.
pub async fn refresh_account(
    store: &VaultStore,
) -> Result<(TeamConfig, Vec<TeamVault>), GemaError> {
    let cfg = require_config(store)?;
    let token = require_token(store)?;
    let client = SyncClient::new()?;
    let me = client.get_me(&cfg.server_url, &token).await?;
    let updated = persist_account_metadata(store, &cfg.server_url, &me)?;
    let vaults = store.list_team_vaults()?;
    Ok((updated, vaults))
}

/// Creates a new shared E2EE vault in `team_id`, generating a fresh 256-bit vault key wrapped
/// for the current user's X25519 public key.
pub async fn create_shared_vault(
    store: &VaultStore,
    team_id: &str,
    name: &str,
) -> Result<TeamVault, GemaError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(GemaError::Validation(
            "Vault name cannot be empty".to_string(),
        ));
    }
    let cfg = require_config(store)?;
    let token = require_token(store)?;
    let vault_key = generate_vault_key();
    let encrypted_key = encrypt_vault_key(&cfg.public_key, &vault_key)?;

    let client = SyncClient::new()?;
    let api_vault = client
        .create_vault(&cfg.server_url, &token, team_id, trimmed, &encrypted_key)
        .await?;
    let local = api_vault_to_local(&api_vault);
    store.upsert_team_vault(&local)?;
    Ok(local)
}

pub async fn generate_team_invite(store: &VaultStore, team_id: &str) -> Result<String, GemaError> {
    let cfg = require_config(store)?;
    let token = require_token(store)?;
    let client = SyncClient::new()?;
    let res = client.get_invite(&cfg.server_url, &token, team_id).await?;
    Ok(res.invite_code)
}

pub async fn join_team_with_invite(
    store: &VaultStore,
    invite_code: &str,
) -> Result<String, GemaError> {
    let cfg = require_config(store)?;
    let token = require_token(store)?;
    let client = SyncClient::new()?;
    let joined = client
        .join_team(&cfg.server_url, &token, invite_code)
        .await?;
    let _ = refresh_account(store).await?;
    Ok(joined.team_name)
}

pub async fn fetch_team_members(
    store: &VaultStore,
    team_id: &str,
) -> Result<Vec<ApiTeamMember>, GemaError> {
    let cfg = require_config(store)?;
    let token = require_token(store)?;
    let client = SyncClient::new()?;
    client
        .get_team_members(&cfg.server_url, &token, team_id)
        .await
}

/// Unwraps the vault symmetric key with our own X25519 private key and wraps it directly for
/// `recipient_public_key_b64`, then posts to `/api/v1/vaults/{vaultId}/share-key`.
pub async fn share_vault_with_member(
    store: &VaultStore,
    vault_id: &str,
    user_id: &str,
    recipient_public_key_b64: &str,
    role: &str,
) -> Result<(), GemaError> {
    let cfg = require_config(store)?;
    let token = require_token(store)?;
    let priv_key = require_private_key(store)?;
    let vault = store
        .get_team_vault(vault_id)?
        .ok_or_else(|| GemaError::NotFound(format!("Team vault '{vault_id}' not found")))?;

    let vault_key = decrypt_vault_key(&priv_key, &vault.encrypted_key)?;
    let wrapped_for_member = encrypt_vault_key(recipient_public_key_b64, &vault_key)?;

    let client = SyncClient::new()?;
    client
        .share_vault_key(
            &cfg.server_url,
            &token,
            vault_id,
            user_id,
            &wrapped_for_member,
            role,
        )
        .await
}

/// Performs an encrypted bidirectional delta sync for `vault_id`.
pub async fn sync_vault_now(store: &VaultStore, vault_id: &str) -> Result<SyncSummary, GemaError> {
    let cfg = require_config(store)?;
    let token = require_token(store)?;
    let priv_key = require_private_key(store)?;
    let vault = store
        .get_team_vault(vault_id)?
        .ok_or_else(|| GemaError::NotFound(format!("Team vault '{vault_id}' not found")))?;

    let vault_key = decrypt_vault_key(&priv_key, &vault.encrypted_key)?;

    let can_push = vault.role != "viewer";
    let mut pushed_items: Vec<ApiEncryptedItemInput> = Vec::new();
    let tombstones = if can_push {
        store.list_sync_tombstones(vault_id)?
    } else {
        Vec::new()
    };

    if can_push {
        for group in store
            .list_groups()?
            .into_iter()
            .filter(|g| g.vault_id.as_deref() == Some(vault_id))
        {
            let enc = encrypt_payload(&vault_key, &group)?;
            pushed_items.push(ApiEncryptedItemInput {
                id: group.id,
                entity_type: "group".to_string(),
                ciphertext: enc.ciphertext,
                nonce: enc.nonce,
                deleted: false,
            });
        }
        for snippet in store
            .list_snippets()?
            .into_iter()
            .filter(|s| s.vault_id.as_deref() == Some(vault_id))
        {
            let enc = encrypt_payload(&vault_key, &snippet)?;
            pushed_items.push(ApiEncryptedItemInput {
                id: snippet.id,
                entity_type: "snippet".to_string(),
                ciphertext: enc.ciphertext,
                nonce: enc.nonce,
                deleted: false,
            });
        }
        for host in store
            .list_hosts()?
            .into_iter()
            .filter(|h| h.vault_id.as_deref() == Some(vault_id))
        {
            let enc = encrypt_payload(&vault_key, &host)?;
            pushed_items.push(ApiEncryptedItemInput {
                id: host.id,
                entity_type: "host".to_string(),
                ciphertext: enc.ciphertext,
                nonce: enc.nonce,
                deleted: false,
            });
        }
        for pf in store
            .list_port_forwards()?
            .into_iter()
            .filter(|p| p.vault_id.as_deref() == Some(vault_id))
        {
            let enc = encrypt_payload(&vault_key, &pf)?;
            pushed_items.push(ApiEncryptedItemInput {
                id: pf.id,
                entity_type: "port_forward".to_string(),
                ciphertext: enc.ciphertext,
                nonce: enc.nonce,
                deleted: false,
            });
        }
        for note in store
            .list_notes()?
            .into_iter()
            .filter(|n| n.vault_id.as_deref() == Some(vault_id))
        {
            let enc = encrypt_payload(&vault_key, &note)?;
            pushed_items.push(ApiEncryptedItemInput {
                id: note.id,
                entity_type: "note".to_string(),
                ciphertext: enc.ciphertext,
                nonce: enc.nonce,
                deleted: false,
            });
        }
        for tomb in &tombstones {
            let enc = encrypt_payload(
                &vault_key,
                &serde_json::json!({ "id": tomb.entity_id, "deleted": true }),
            )?;
            pushed_items.push(ApiEncryptedItemInput {
                id: tomb.entity_id.clone(),
                entity_type: tomb.entity_type.clone(),
                ciphertext: enc.ciphertext,
                nonce: enc.nonce,
                deleted: true,
            });
        }
    }

    let pushed_count = pushed_items.len();
    let req = ApiSyncRequest {
        last_version: vault.last_version,
        pushed_items,
        key_epoch: Some(vault.key_epoch),
    };

    let client = SyncClient::new()?;
    let resp = client
        .sync_vault(&cfg.server_url, &token, vault_id, &req)
        .await?;

    let mut pulled_items = resp.pulled_items;
    pulled_items.sort_by_key(|item| entity_rank(&item.entity_type));

    let mut pulled_count = 0usize;
    let mut deferred_hosts: Vec<Host> = Vec::new();
    for item in pulled_items {
        if item.deleted {
            store.delete_synced_entity(&item.entity_type, &item.id)?;
            pulled_count += 1;
            continue;
        }
        match item.entity_type.as_str() {
            "group" => {
                let g: Group = decrypt_payload(&vault_key, &item.ciphertext, &item.nonce)?;
                let parent_exists = g
                    .parent_id
                    .as_deref()
                    .and_then(|pid| store.get_group(pid).ok().flatten())
                    .is_some();
                store.save_group(GroupInput {
                    id: Some(g.id),
                    name: g.name,
                    parent_id: if parent_exists { g.parent_id } else { None },
                    default_username: g.default_username,
                    default_port: g.default_port,
                    default_identity_id: g.default_identity_id,
                    theme: g.theme,
                    vault_id: Some(vault_id.to_string()),
                })?;
                pulled_count += 1;
            }
            "snippet" => {
                let s: Snippet = decrypt_payload(&vault_key, &item.ciphertext, &item.nonce)?;
                store.save_snippet(SnippetInput {
                    id: Some(s.id),
                    label: s.label,
                    text: s.text,
                    tags: s.tags,
                    vault_id: Some(vault_id.to_string()),
                })?;
                pulled_count += 1;
            }
            "host" => {
                let h: Host = decrypt_payload(&vault_key, &item.ciphertext, &item.nonce)?;
                deferred_hosts.push(h.clone());
                upsert_synced_host(store, vault_id, &h, false)?;
                pulled_count += 1;
            }
            "port_forward" => {
                let pf: PortForward = decrypt_payload(&vault_key, &item.ciphertext, &item.nonce)?;
                if store.get_host(&pf.host_id)?.is_some() {
                    store.save_port_forward(PortForwardInput {
                        id: Some(pf.id),
                        label: pf.label,
                        forward_type: pf.forward_type,
                        host_id: pf.host_id,
                        bind_address: Some(pf.bind_address),
                        bind_port: pf.bind_port,
                        target_host: pf.target_host,
                        target_port: pf.target_port,
                        auto_start: pf.auto_start,
                        vault_id: Some(vault_id.to_string()),
                    })?;
                    pulled_count += 1;
                }
            }
            "note" => {
                let n: Note = decrypt_payload(&vault_key, &item.ciphertext, &item.nonce)?;
                let valid_host = n
                    .host_id
                    .as_deref()
                    .and_then(|hid| store.get_host(hid).ok().flatten())
                    .map(|h| h.id);
                store.save_note(NoteInput {
                    id: Some(n.id),
                    title: n.title,
                    content: n.content,
                    tags: n.tags,
                    vault_id: Some(vault_id.to_string()),
                    host_id: valid_host,
                })?;
                pulled_count += 1;
            }
            _ => {}
        }
    }

    // Second pass for jump_host_id links once all hosts exist locally.
    for h in deferred_hosts {
        if h.jump_host_id.is_some() {
            let _ = upsert_synced_host(store, vault_id, &h, true);
        }
    }

    if !tombstones.is_empty() {
        store.clear_sync_tombstones(vault_id)?;
    }
    store.update_team_vault_sync_state(vault_id, resp.current_version, &Utc::now().to_rfc3339())?;

    Ok(SyncSummary {
        vault_id: vault_id.to_string(),
        pushed: pushed_count,
        pulled: pulled_count,
        current_version: resp.current_version,
    })
}

fn upsert_synced_host(
    store: &VaultStore,
    vault_id: &str,
    h: &Host,
    apply_jump_host: bool,
) -> Result<(), GemaError> {
    let valid_group = h
        .group_id
        .as_deref()
        .and_then(|gid| store.get_group(gid).ok().flatten())
        .map(|g| g.id);
    let valid_identity = h
        .identity_id
        .as_deref()
        .and_then(|iid| store.get_identity(iid).ok().flatten())
        .map(|i| i.id);
    let valid_key = h
        .key_id
        .as_deref()
        .and_then(|kid| store.get_key(kid).ok().flatten())
        .map(|k| k.id);
    let valid_jump = if apply_jump_host {
        h.jump_host_id
            .as_deref()
            .and_then(|jid| store.get_host(jid).ok().flatten())
            .map(|jh| jh.id)
    } else {
        None
    };

    store.save_host(HostInput {
        id: Some(h.id.clone()),
        label: h.label.clone(),
        address: h.address.clone(),
        port: h.port,
        group_id: valid_group,
        tags: h.tags.clone(),
        os_hint: h.os_hint.clone(),
        username: h.username.clone(),
        password: SecretUpdate::Keep,
        identity_id: valid_identity,
        key_id: valid_key,
        jump_host_id: valid_jump,
        theme: h.theme.clone(),
        agent_forwarding: h.agent_forwarding,
        startup_snippet_id: h.startup_snippet_id.clone(),
        backspace: h.backspace,
        mosh_enabled: h.mosh_enabled,
        telnet_enabled: h.telnet_enabled,
        telnet_port: h.telnet_port,
        telnet_username: h.telnet_username.clone(),
        telnet_password: SecretUpdate::Keep,
        proxy_type: h.proxy_type,
        proxy_host: h.proxy_host.clone(),
        proxy_port: h.proxy_port,
        proxy_username: h.proxy_username.clone(),
        proxy_password: SecretUpdate::Keep,
        favorite: h.favorite,
        vault_id: Some(vault_id.to_string()),
    })?;
    Ok(())
}

fn entity_rank(entity_type: &str) -> usize {
    ENTITY_ORDER
        .iter()
        .position(|&t| t == entity_type)
        .unwrap_or(ENTITY_ORDER.len())
}

fn persist_auth_session(
    store: &VaultStore,
    server_url: &str,
    auth: &ApiAuthResponse,
    private_key_b64: &str,
) -> Result<TeamConfig, GemaError> {
    store.set_sync_token(&auth.token)?;
    store.set_sync_private_key(private_key_b64)?;
    persist_account_metadata(store, server_url, auth)
}

fn persist_account_metadata(
    store: &VaultStore,
    server_url: &str,
    auth: &ApiAuthResponse,
) -> Result<TeamConfig, GemaError> {
    let primary_team = auth.teams.first();
    let now = Utc::now().to_rfc3339();
    let cfg = TeamConfig {
        id: "primary".to_string(),
        server_url: server_url.to_string(),
        user_id: auth.user.id.clone(),
        email: auth.user.email.clone(),
        public_key: auth.user.public_key.clone(),
        team_id: primary_team.map(|t| t.id.clone()),
        team_name: primary_team.map(|t| t.name.clone()),
        team_role: primary_team.map(|t| t.role.clone()),
        created_at: now.clone(),
        updated_at: now,
    };
    store.save_team_config(&cfg)?;
    for v in &auth.vaults {
        store.upsert_team_vault(&api_vault_to_local(v))?;
    }
    Ok(cfg)
}

fn api_vault_to_local(v: &ApiVault) -> TeamVault {
    TeamVault {
        id: v.id.clone(),
        team_id: v.team_id.clone(),
        name: v.name.clone(),
        encrypted_key: v.encrypted_key.clone(),
        role: v.role.clone().unwrap_or_else(|| "editor".to_string()),
        key_epoch: v.key_epoch.unwrap_or(1),
        rotation_required: v.rotation_required.unwrap_or(false),
        last_version: 0,
        last_sync_at: None,
    }
}

fn require_config(store: &VaultStore) -> Result<TeamConfig, GemaError> {
    store
        .get_team_config()?
        .ok_or_else(|| GemaError::NotFound("Team Sync is not signed in".to_string()))
}

fn require_token(store: &VaultStore) -> Result<Zeroizing<String>, GemaError> {
    store.get_sync_token()?.ok_or_else(|| {
        GemaError::SecretsUnavailable(
            "Team Sync session token missing from OS Keychain".to_string(),
        )
    })
}

fn require_private_key(store: &VaultStore) -> Result<Zeroizing<String>, GemaError> {
    store.get_sync_private_key()?.ok_or_else(|| {
        GemaError::SecretsUnavailable("X25519 private key missing from OS Keychain".to_string())
    })
}
