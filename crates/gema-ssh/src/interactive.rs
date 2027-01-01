//! Interactive SSH authentication, progress reporting, and strict Vault-backed
//! host-key verification.

use std::borrow::Cow;
use std::collections::HashSet;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use gema_core::credentials::{ResolvedConnection, ResolvedSecrets};
use gema_core::domain::{KnownHost, KnownHostEntry};
use gema_core::host_key::HostKeyCheck;
use gema_core::{GemaError, HostKeyDecision, HostKeyFingerprint, TermSize};
use gema_crypto::{inspect_private_key, InspectOutcome};
use russh::client::{Handle, KeyboardInteractiveAuthResponse};
use russh::keys::{decode_secret_key, Algorithm};
use russh::Preferred;
use tokio::sync::mpsc;
use zeroize::Zeroizing;

use crate::agent::{is_fido2_algorithm, GemaSshAgent};
use crate::{authenticate_certificate, authenticate_decoded_key, ClientHandler};

/// Boxed `Send` future used across async [`SshPrompter`] callbacks.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Stages emitted while establishing an interactive SSH session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionStep {
    Connecting,
    Handshake,
    Authenticating,
    OpeningShell,
    Ready,
}

/// Progress update emitted during SSH connection establishment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionProgress {
    pub step: ConnectionStep,
    pub message: String,
}

/// Server host-key verification request presented to [`SshPrompter`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostKeyPrompt {
    pub host: String,
    pub port: u16,
    pub check: HostKeyCheck,
    pub fingerprint: HostKeyFingerprint,
}

/// Single prompt item inside a keyboard-interactive SSH authentication challenge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KbdPrompt {
    pub prompt: String,
    pub echo: bool,
}

/// Secret answer entered interactively by the user, redacted in `Debug`.
#[derive(Clone)]
pub struct SecretPromptAnswer {
    pub value: Zeroizing<String>,
    pub save: bool,
}

impl fmt::Debug for SecretPromptAnswer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SecretPromptAnswer")
            .field("value", &"[REDACTED]")
            .field("save", &self.save)
            .finish()
    }
}

/// Kind of secret saved after an interactive prompt succeeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SavedSecretKind {
    Password,
    Passphrase,
}

/// Interactive prompt and persistence callbacks for SSH authentication and host-key trust.
pub trait SshPrompter: Send + Sync {
    fn verify_host_key(&self, req: HostKeyPrompt) -> BoxFuture<'_, HostKeyDecision>;

    fn prompt_username(&self, host: &str) -> BoxFuture<'_, Option<String>>;

    fn prompt_password(
        &self,
        host: &str,
        username: &str,
        retry: bool,
    ) -> BoxFuture<'_, Option<SecretPromptAnswer>>;

    fn prompt_passphrase(
        &self,
        key_label: &str,
        retry: bool,
    ) -> BoxFuture<'_, Option<SecretPromptAnswer>>;

    /// `server` is where the answers go. The other texts are written by the server,
    /// which can claim to be any other one.
    fn prompt_keyboard_interactive(
        &self,
        server: &str,
        name: &str,
        instructions: &str,
        prompts: Vec<KbdPrompt>,
    ) -> BoxFuture<'_, Option<Vec<Zeroizing<String>>>>;

    fn on_host_key_accepted(&self, _entry: KnownHostEntry) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    fn on_secret_saved(
        &self,
        _kind: SavedSecretKind,
        _value: Zeroizing<String>,
    ) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
}

/// Configuration for [`crate::SshSession::connect_interactive`].
#[derive(Clone)]
pub struct SshInteractiveConfig {
    pub connection: ResolvedConnection,
    pub secrets: ResolvedSecrets,
    pub known_hosts: Vec<KnownHost>,
    pub keepalive_seconds: u32,
    pub timeout_seconds: u32,
    pub term_size: TermSize,
    pub channel_capacity: usize,
    pub progress_tx: Option<mpsc::UnboundedSender<ConnectionProgress>>,
    pub agent: Option<GemaSshAgent>,
}

impl fmt::Debug for SshInteractiveConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SshInteractiveConfig")
            .field("connection", &self.connection)
            .field("secrets", &self.secrets)
            .field("known_hosts", &self.known_hosts)
            .field("keepalive_seconds", &self.keepalive_seconds)
            .field("timeout_seconds", &self.timeout_seconds)
            .field("term_size", &self.term_size)
            .field("channel_capacity", &self.channel_capacity)
            .field("agent", &self.agent.is_some())
            .finish()
    }
}

pub(crate) fn emit_progress(
    tx: Option<&mpsc::UnboundedSender<ConnectionProgress>>,
    step: ConnectionStep,
    message: impl Into<String>,
) {
    if let Some(sender) = tx {
        let _ = sender.send(ConnectionProgress {
            step,
            message: message.into(),
        });
    }
}

/// Builds an ordered server host-key algorithm preference list that puts already-trusted
/// key types for this host first, preserving remaining default algorithms afterwards.
pub(crate) fn build_preferred_host_key_algorithms(
    known_hosts: &[KnownHost],
) -> Cow<'static, [Algorithm]> {
    if known_hosts.is_empty() {
        return Preferred::default().key;
    }

    let mut ordered = Vec::new();
    let mut seen = HashSet::new();

    for kh in known_hosts {
        if let Ok(alg) = Algorithm::new(&kh.key_type) {
            if seen.insert(alg.as_str().to_string()) {
                ordered.push(alg);
            }
        }
    }

    for alg in Preferred::default().key.iter() {
        if seen.insert(alg.as_str().to_string()) {
            ordered.push(alg.clone());
        }
    }

    Cow::Owned(ordered)
}

pub(crate) async fn authenticate_interactive(
    handle: &mut Handle<ClientHandler>,
    config: &SshInteractiveConfig,
    username: &str,
    prompter: &Arc<dyn SshPrompter>,
) -> Result<(), GemaError> {
    let mut authenticated = false;
    let mut known_password = config.secrets.password.clone();
    let mut kbd_password_used = false;
    let server = format!(
        "{username}@{}:{}",
        config.connection.host, config.connection.port
    );

    // Step A: Public-key authentication (with up to 3 interactive passphrase attempts if encrypted).
    if let Some(pem) = &config.secrets.private_key {
        let key_label = config.connection.key_id.as_deref().unwrap_or("private key");
        let stored_pass = config.secrets.passphrase.as_deref().map(String::as_str);

        let decoded_key = match inspect_private_key(pem.as_str(), stored_pass) {
            InspectOutcome::Ready(_) => decode_secret_key(pem.as_str(), stored_pass).ok(),
            InspectOutcome::NeedsPassphrase => {
                let mut found = None;
                for attempt in 0..3 {
                    let Some(ans) = prompter.prompt_passphrase(key_label, attempt > 0).await else {
                        break;
                    };
                    if matches!(
                        inspect_private_key(pem.as_str(), Some(ans.value.as_str())),
                        InspectOutcome::Ready(_)
                    ) {
                        if let Ok(key) = decode_secret_key(pem.as_str(), Some(ans.value.as_str())) {
                            if ans.save {
                                prompter
                                    .on_secret_saved(SavedSecretKind::Passphrase, ans.value)
                                    .await;
                            }
                            found = Some(key);
                            break;
                        }
                    }
                }
                found
            }
            InspectOutcome::Invalid(_) => None,
        };

        if let Some(key) = decoded_key {
            if is_fido2_algorithm(key.algorithm()) {
                let fallback_agent;
                let agent = match &config.agent {
                    Some(a) => a,
                    None => {
                        fallback_agent = GemaSshAgent::default();
                        &fallback_agent
                    }
                };
                if let Ok(true) = agent
                    .authenticate_ssh_handle(handle, username, Some(key.public_key()))
                    .await
                {
                    authenticated = true;
                }
            } else {
                if let Some(certificate) = &config.secrets.certificate {
                    authenticated = authenticate_certificate(handle, username, &key, certificate)
                        .await
                        .unwrap_or(false);
                }
                // The server may know the key itself, too.
                authenticated = authenticated
                    || matches!(
                        authenticate_decoded_key(handle, username, key).await,
                        Ok(true)
                    );
            }
        }
    }

    // Step A2: Configured SSH agent keys (OS ssh-agent / FIDO2 resident or hardware keys).
    if !authenticated {
        if let Some(agent) = &config.agent {
            if let Ok(true) = agent.authenticate_ssh_handle(handle, username, None).await {
                authenticated = true;
            }
        }
    }

    // Step B: Stored password from OS keychain.
    if !authenticated {
        if let Some(pw) = &known_password {
            if let Ok(res) = handle.authenticate_password(username, pw.as_str()).await {
                if res.success() {
                    authenticated = true;
                }
            }
        }
    }

    // Step C: Keyboard-interactive authentication.
    let mut kbd_cancelled = false;
    if !authenticated {
        let mut response = handle
            .authenticate_keyboard_interactive_start(username, None)
            .await;

        loop {
            match response {
                Ok(KeyboardInteractiveAuthResponse::Success) => {
                    authenticated = true;
                    break;
                }
                Ok(KeyboardInteractiveAuthResponse::InfoRequest {
                    name,
                    instructions,
                    prompts,
                }) => {
                    if prompts.is_empty() {
                        response = handle
                            .authenticate_keyboard_interactive_respond(Vec::new())
                            .await;
                        continue;
                    }

                    let looks_like_password = prompts.len() == 1
                        && !prompts[0].echo
                        && prompts[0].prompt.to_ascii_lowercase().contains("password");

                    if looks_like_password && !kbd_password_used {
                        if let Some(pw) = &known_password {
                            kbd_password_used = true;
                            response = handle
                                .authenticate_keyboard_interactive_respond(vec![pw
                                    .as_str()
                                    .to_string()])
                                .await;
                            continue;
                        }
                    }

                    let mapped: Vec<KbdPrompt> = prompts
                        .into_iter()
                        .map(|p| KbdPrompt {
                            prompt: p.prompt,
                            echo: p.echo,
                        })
                        .collect();

                    let Some(answers) = prompter
                        .prompt_keyboard_interactive(&server, &name, &instructions, mapped)
                        .await
                    else {
                        kbd_cancelled = true;
                        break;
                    };

                    let raw_answers: Vec<String> =
                        answers.iter().map(|s| s.as_str().to_string()).collect();
                    response = handle
                        .authenticate_keyboard_interactive_respond(raw_answers)
                        .await;
                }
                _ => break,
            }
        }
    }

    // Step D: Interactive password fallback.
    if !authenticated && !kbd_cancelled {
        let had_password = known_password.is_some();
        let Some(ans) = prompter
            .prompt_password(&config.connection.host, username, had_password)
            .await
        else {
            return Err(GemaError::AuthFailed(
                "Authentication cancelled".to_string(),
            ));
        };

        known_password = Some(ans.value.clone());
        let res = handle
            .authenticate_password(username, ans.value.as_str())
            .await
            .map_err(|err| {
                GemaError::AuthFailed(format!("password authentication error: {err}"))
            })?;

        if res.success() {
            if ans.save {
                prompter
                    .on_secret_saved(SavedSecretKind::Password, ans.value)
                    .await;
            }
            authenticated = true;
        }
    }

    let _ = known_password;

    if authenticated {
        Ok(())
    } else if kbd_cancelled {
        Err(GemaError::AuthFailed(
            "Authentication cancelled".to_string(),
        ))
    } else {
        Err(GemaError::AuthFailed(format!(
            "credentials rejected for user '{username}'"
        )))
    }
}
