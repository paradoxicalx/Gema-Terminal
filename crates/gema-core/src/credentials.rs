//! Pure credential and settings inheritance (`host -> identity -> group chain -> fallback 22`).

use std::collections::{HashMap, HashSet};
use std::fmt;

use zeroize::Zeroizing;

use crate::domain::{BackspaceMode, Group, Host, Id, Identity, ProxyType};
use crate::GemaError;

/// Non-secret connection attributes resolved through host, identity, and group inheritance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedConnection {
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub identity_id: Option<Id>,
    pub key_id: Option<Id>,
    pub theme: Option<String>,
    pub host_id: Id,
    pub jump_host_id: Option<Id>,
    pub agent_forwarding: bool,
    pub startup_snippet_id: Option<Id>,
    pub backspace: BackspaceMode,
    pub mosh_enabled: bool,
    pub telnet_enabled: bool,
    pub telnet_port: Option<u16>,
    pub telnet_username: Option<String>,
    pub proxy_type: Option<ProxyType>,
    pub proxy_host: Option<String>,
    pub proxy_port: Option<u16>,
    pub proxy_username: Option<String>,
}

/// Sensitive credentials fetched from the OS keychain for a resolved connection.
///
/// All values are wrapped in [`Zeroizing`] and redacted from `Debug` output.
#[derive(Clone, Default)]
pub struct ResolvedSecrets {
    pub password: Option<Zeroizing<String>>,
    pub private_key: Option<Zeroizing<String>>,
    pub passphrase: Option<Zeroizing<String>>,
    /// Belongs to `private_key`. Not a secret.
    pub certificate: Option<String>,
    pub telnet_password: Option<Zeroizing<String>>,
    pub proxy_password: Option<Zeroizing<String>>,
}

impl fmt::Debug for ResolvedSecrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let redact = |opt: &Option<Zeroizing<String>>| opt.as_ref().map(|_| "[REDACTED]");
        f.debug_struct("ResolvedSecrets")
            .field("password", &redact(&self.password))
            .field("private_key", &redact(&self.private_key))
            .field("passphrase", &redact(&self.passphrase))
            .field("certificate", &self.certificate.is_some())
            .field("telnet_password", &redact(&self.telnet_password))
            .field("proxy_password", &redact(&self.proxy_password))
            .finish()
    }
}

/// Walks the group ancestor chain from `start`, guarding against cycles.
pub fn group_chain<'a>(groups: &'a [Group], start: Option<&str>) -> Vec<&'a Group> {
    let by_id: HashMap<&str, &Group> = groups.iter().map(|g| (g.id.as_str(), g)).collect();
    let mut chain = Vec::new();
    let mut seen = HashSet::new();
    let mut cur = start;

    while let Some(id) = cur {
        if !seen.insert(id) {
            break;
        }
        let Some(&group) = by_id.get(id) else {
            break;
        };
        chain.push(group);
        cur = group.parent_id.as_deref();
    }

    chain
}

/// Resolves effective connection settings using Lintas inheritance rules:
/// - `port`: `host.port ?? nearest group.default_port ?? 22`
/// - `identity_id`: `host.identity_id ?? nearest group.default_identity_id`
/// - `username`: `host.username ?? identity.username ?? nearest group.default_username`
/// - `key_id`: `host.key_id ?? identity.key_id`
/// - `theme`: `host.theme ?? nearest group.theme`
pub fn resolve_host_connection(
    host: &Host,
    groups: &[Group],
    identities: &[Identity],
) -> ResolvedConnection {
    let chain = group_chain(groups, host.group_id.as_deref());
    let identity_id = host
        .identity_id
        .clone()
        .or_else(|| chain.iter().find_map(|g| g.default_identity_id.clone()));

    let identity = identity_id
        .as_deref()
        .and_then(|id| identities.iter().find(|ident| ident.id == id));

    let key_id = host
        .key_id
        .clone()
        .or_else(|| identity.and_then(|ident| ident.key_id.clone()));

    let port = host
        .port
        .or_else(|| chain.iter().find_map(|g| g.default_port))
        .unwrap_or(22);

    let username = host
        .username
        .clone()
        .or_else(|| identity.map(|ident| ident.username.clone()))
        .or_else(|| chain.iter().find_map(|g| g.default_username.clone()));

    let theme = host
        .theme
        .clone()
        .or_else(|| chain.iter().find_map(|g| g.theme.clone()));

    ResolvedConnection {
        host: host.address.clone(),
        port,
        username,
        identity_id,
        key_id,
        theme,
        host_id: host.id.clone(),
        jump_host_id: host.jump_host_id.clone(),
        agent_forwarding: host.agent_forwarding,
        startup_snippet_id: host.startup_snippet_id.clone(),
        backspace: host.backspace,
        mosh_enabled: host.mosh_enabled,
        telnet_enabled: host.telnet_enabled,
        telnet_port: host.telnet_port,
        telnet_username: host.telnet_username.clone(),
        proxy_type: host.proxy_type,
        proxy_host: host.proxy_host.clone(),
        proxy_port: host.proxy_port,
        proxy_username: host.proxy_username.clone(),
    }
}

/// Resolves the ordered list of jump-host IDs required before connecting to `target_host_id`.
///
/// Order is **outermost bastion first** -> **innermost jump host last** (e.g. for
/// `target -> jump1 -> jump2`, returns `[jump2, jump1]`). Rejects circular references and missing
/// intermediate jump hosts.
pub fn resolve_jump_chain(hosts: &[Host], target_host_id: &str) -> Result<Vec<Id>, GemaError> {
    let by_id: HashMap<&str, &Host> = hosts.iter().map(|h| (h.id.as_str(), h)).collect();
    let target = by_id
        .get(target_host_id)
        .ok_or_else(|| GemaError::NotFound(format!("host '{target_host_id}' not found")))?;

    let mut seen: HashSet<&str> = HashSet::new();
    seen.insert(target.id.as_str());

    let mut chain_inner_to_outer: Vec<Id> = Vec::new();
    let mut cur = target.jump_host_id.as_deref();

    while let Some(jump_id) = cur {
        if !seen.insert(jump_id) {
            return Err(GemaError::Validation(
                "Circular jump host reference detected".to_string(),
            ));
        }
        let jump_host = by_id
            .get(jump_id)
            .ok_or_else(|| GemaError::NotFound(format!("jump host '{jump_id}' not found")))?;
        chain_inner_to_outer.push(jump_host.id.clone());
        cur = jump_host.jump_host_id.as_deref();
    }

    chain_inner_to_outer.reverse();
    Ok(chain_inner_to_outer)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_group(
        id: &str,
        parent_id: Option<&str>,
        username: Option<&str>,
        port: Option<u16>,
        identity_id: Option<&str>,
        theme: Option<&str>,
    ) -> Group {
        Group {
            id: id.to_string(),
            name: id.to_string(),
            parent_id: parent_id.map(str::to_owned),
            default_username: username.map(str::to_owned),
            default_port: port,
            default_identity_id: identity_id.map(str::to_owned),
            theme: theme.map(str::to_owned),
            vault_id: None,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    fn sample_host(group_id: Option<&str>) -> Host {
        Host {
            id: "h1".to_string(),
            label: "web-01".to_string(),
            address: "10.0.0.10".to_string(),
            port: None,
            group_id: group_id.map(str::to_owned),
            tags: Vec::new(),
            os_hint: None,
            username: None,
            has_password: false,
            identity_id: None,
            key_id: None,
            jump_host_id: None,
            theme: None,
            agent_forwarding: false,
            startup_snippet_id: None,
            backspace: BackspaceMode::Default,
            mosh_enabled: false,
            telnet_enabled: false,
            telnet_port: None,
            telnet_username: None,
            has_telnet_password: false,
            proxy_type: None,
            proxy_host: None,
            proxy_port: None,
            proxy_username: None,
            has_proxy_password: false,
            favorite: false,
            vault_id: None,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn inherits_through_nested_groups_and_identity_then_falls_back_to_22() {
        let groups = vec![
            sample_group(
                "root",
                None,
                Some("root-user"),
                Some(2200),
                Some("id1"),
                Some("nord"),
            ),
            sample_group("child", Some("root"), Some("child-user"), None, None, None),
        ];
        let identities = vec![Identity {
            id: "id1".to_string(),
            label: "Deploy".to_string(),
            username: "deploy".to_string(),
            has_password: true,
            key_id: Some("k1".to_string()),
            created_at: String::new(),
            updated_at: String::new(),
        }];

        let host = sample_host(Some("child"));
        let resolved = resolve_host_connection(&host, &groups, &identities);
        assert_eq!(resolved.port, 2200);
        assert_eq!(resolved.identity_id.as_deref(), Some("id1"));
        assert_eq!(resolved.username.as_deref(), Some("deploy"));
        assert_eq!(resolved.key_id.as_deref(), Some("k1"));
        assert_eq!(resolved.theme.as_deref(), Some("nord"));

        // Host with no group falls back to port 22.
        let orphan = sample_host(None);
        let orphan_resolved = resolve_host_connection(&orphan, &groups, &identities);
        assert_eq!(orphan_resolved.port, 22);
        assert_eq!(orphan_resolved.username, None);
    }

    #[test]
    fn host_overrides_and_group_cycles_terminate_safely() {
        let groups = vec![
            sample_group("g1", Some("g2"), Some("u1"), Some(2222), None, None),
            sample_group("g2", Some("g1"), Some("u2"), Some(2233), None, None),
        ];
        let mut host = sample_host(Some("g1"));
        host.username = Some("explicit".to_string());
        host.port = Some(2244);

        let resolved = resolve_host_connection(&host, &groups, &[]);
        assert_eq!(resolved.username.as_deref(), Some("explicit"));
        assert_eq!(resolved.port, 2244);
    }

    #[test]
    fn resolved_secrets_debug_redacts_all_fields() {
        let secrets = ResolvedSecrets {
            password: Some(Zeroizing::new("pw1".to_string())),
            private_key: Some(Zeroizing::new("priv1".to_string())),
            passphrase: Some(Zeroizing::new("pass1".to_string())),
            certificate: None,
            telnet_password: Some(Zeroizing::new("tel1".to_string())),
            proxy_password: Some(Zeroizing::new("prox1".to_string())),
        };
        let rendered = format!("{secrets:?}");
        for leak in ["pw1", "priv1", "pass1", "tel1", "prox1"] {
            assert!(!rendered.contains(leak));
        }
        assert!(rendered.contains("REDACTED"));
    }

    #[test]
    fn resolves_ordered_multi_hop_jump_chain_and_rejects_cycles_or_missing() {
        let mut jump2 = sample_host(None);
        jump2.id = "jump2".to_string();

        let mut jump1 = sample_host(None);
        jump1.id = "jump1".to_string();
        jump1.jump_host_id = Some("jump2".to_string());

        let mut target = sample_host(None);
        target.id = "target".to_string();
        target.jump_host_id = Some("jump1".to_string());

        let direct = sample_host(None);
        let hosts = vec![target.clone(), jump1.clone(), jump2.clone(), direct.clone()];

        assert!(resolve_jump_chain(&hosts, "h1").expect("0 hops").is_empty());
        assert_eq!(
            resolve_jump_chain(&hosts, "jump1").expect("1 hop"),
            vec!["jump2".to_string()]
        );
        assert_eq!(
            resolve_jump_chain(&hosts, "target").expect("2 hops"),
            vec!["jump2".to_string(), "jump1".to_string()]
        );

        let mut missing_target = sample_host(None);
        missing_target.id = "broken".to_string();
        missing_target.jump_host_id = Some("does-not-exist".to_string());
        assert!(matches!(
            resolve_jump_chain(&[missing_target], "broken"),
            Err(GemaError::NotFound(_))
        ));

        let mut c1 = sample_host(None);
        c1.id = "c1".to_string();
        c1.jump_host_id = Some("c2".to_string());
        let mut c2 = sample_host(None);
        c2.id = "c2".to_string();
        c2.jump_host_id = Some("c1".to_string());
        assert!(matches!(
            resolve_jump_chain(&[c1, c2], "c1"),
            Err(GemaError::Validation(_))
        ));
    }
}
