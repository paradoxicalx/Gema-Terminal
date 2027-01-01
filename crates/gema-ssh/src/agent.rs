//! SSH Agent server, Vault/system agent bridging, agent forwarding channel handler,
//! and FIDO2 (`ed25519-sk` / `ecdsa-sk`) delegation via `AgentClient`.

use std::collections::HashSet;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use bytes::Bytes;
use gema_core::GemaError;
use russh::client::Handle;
use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::agent::AgentIdentity;
use russh::keys::signature::Signer as SignatureSigner;
use russh::keys::ssh_encoding::{Decode, Decoder, Encode};
use russh::keys::ssh_key::private::KeypairData;
use russh::keys::{Algorithm, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey};
use russh::{Channel, ChannelMsg};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::ClientHandler;

const MAX_AGENT_FRAME_LEN: usize = 256 * 1024;
const AGENT_FAILURE: u8 = 5;
const AGENT_REQUEST_IDENTITIES: u8 = 11;
const AGENT_IDENTITIES_ANSWER: u8 = 12;
const AGENT_SIGN_REQUEST: u8 = 13;
const AGENT_SIGN_RESPONSE: u8 = 14;
const AGENT_RSA_SHA2_256: u32 = 2;
const AGENT_RSA_SHA2_512: u32 = 4;

/// Decoded SSH private key registered inside [`GemaSshAgent`].
///
/// Private key material is never exposed in [`fmt::Debug`].
#[derive(Clone)]
pub struct AgentKeyEntry {
    pub key: Arc<PrivateKey>,
    pub comment: String,
}

impl AgentKeyEntry {
    /// Decodes a non-FIDO2 PEM private key for SSH agent authentication and forwarding.
    pub fn from_pem(pem: &str, passphrase: Option<&str>, comment: String) -> Option<Self> {
        let key = russh::keys::decode_secret_key(pem, passphrase).ok()?;
        if is_fido2_algorithm(key.algorithm()) {
            return None;
        }
        Some(Self {
            key: Arc::new(key),
            comment,
        })
    }
}

impl fmt::Debug for AgentKeyEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AgentKeyEntry")
            .field("algorithm", &self.key.algorithm().as_str())
            .field("comment", &self.comment)
            .finish()
    }
}

/// Optional upstream OS agent socket bridged alongside Gema Vault keys.
#[derive(Debug, Clone, Default)]
pub enum SystemAgentTarget {
    #[default]
    DefaultEnv,
    Disabled,
    UnixSocket(PathBuf),
}

/// In-process SSH Agent combining unlocked Gema Vault keys with an optional OS `ssh-agent`
/// (required for hardware FIDO2 `ed25519-sk` / `ecdsa-sk` keys and system agent keys).
#[derive(Debug, Clone)]
pub struct GemaSshAgent {
    local_keys: Arc<Vec<AgentKeyEntry>>,
    system_agent: SystemAgentTarget,
}

impl Default for GemaSshAgent {
    fn default() -> Self {
        Self {
            local_keys: Arc::new(Vec::new()),
            system_agent: SystemAgentTarget::DefaultEnv,
        }
    }
}

impl GemaSshAgent {
    /// Creates an agent backed by unlocked Vault keys plus the OS default `SSH_AUTH_SOCK`/Pageant.
    pub fn with_default_system_agent(local_keys: Vec<AgentKeyEntry>) -> Self {
        Self {
            local_keys: Arc::new(local_keys),
            system_agent: SystemAgentTarget::DefaultEnv,
        }
    }

    /// Creates an isolated agent backed solely by `local_keys` (no OS agent fallback).
    pub fn local_only(local_keys: Vec<AgentKeyEntry>) -> Self {
        Self {
            local_keys: Arc::new(local_keys),
            system_agent: SystemAgentTarget::Disabled,
        }
    }

    /// Creates an agent targeting an explicit Unix-domain socket path (used in tests or custom sockets).
    pub fn with_unix_socket(local_keys: Vec<AgentKeyEntry>, socket_path: PathBuf) -> Self {
        Self {
            local_keys: Arc::new(local_keys),
            system_agent: SystemAgentTarget::UnixSocket(socket_path),
        }
    }

    pub fn system_agent_target(&self) -> &SystemAgentTarget {
        &self.system_agent
    }

    /// Serves OpenSSH agent protocol requests on a forwarded `"auth-agent@openssh.com"` SSH channel.
    pub fn serve_channel(&self, channel: Channel<russh::client::Msg>) {
        let agent = self.clone();
        tokio::spawn(async move {
            let stream = channel.into_stream();
            agent.serve_stream_inner(stream).await;
        });
    }

    /// Serves OpenSSH agent protocol requests on an arbitrary async byte stream until EOF.
    pub fn serve_stream<S>(&self, stream: S)
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let agent = self.clone();
        tokio::spawn(async move {
            agent.serve_stream_inner(stream).await;
        });
    }

    async fn serve_stream_inner<S>(&self, mut stream: S)
    where
        S: AsyncRead + AsyncWrite + Unpin + Send,
    {
        let mut header = [0u8; 4];
        loop {
            if stream.read_exact(&mut header).await.is_err() {
                break;
            }
            let frame_len = u32::from_be_bytes(header) as usize;
            if frame_len == 0 || frame_len > MAX_AGENT_FRAME_LEN {
                break;
            }

            let mut payload = vec![0u8; frame_len];
            if stream.read_exact(&mut payload).await.is_err() {
                break;
            }

            let reply = self.handle_request(&payload).await;
            if write_agent_frame(&mut stream, &reply).await.is_err() {
                break;
            }
        }
        let _ = stream.shutdown().await;
    }

    async fn handle_request(&self, payload: &[u8]) -> Vec<u8> {
        let Some((&opcode, rest)) = payload.split_first() else {
            return vec![AGENT_FAILURE];
        };

        match opcode {
            AGENT_REQUEST_IDENTITIES => self.handle_request_identities().await,
            AGENT_SIGN_REQUEST => self.handle_sign_request(rest).await,
            _ => vec![AGENT_FAILURE],
        }
    }

    async fn handle_request_identities(&self) -> Vec<u8> {
        let mut combined: Vec<(Vec<u8>, String)> = Vec::new();
        let mut seen: HashSet<Vec<u8>> = HashSet::new();

        for entry in self.local_keys.iter() {
            if let Ok(blob) = encode_ssh(entry.key.public_key().key_data()) {
                if seen.insert(blob.clone()) {
                    combined.push((blob, entry.comment.clone()));
                }
            }
        }

        if let Ok(mut sys) = connect_system_agent(&self.system_agent).await {
            if let Ok(identities) = sys.request_identities().await {
                for identity in identities {
                    let (blob_res, comment) = match &identity {
                        AgentIdentity::PublicKey { key, comment } => {
                            (encode_ssh(key.key_data()), comment.clone())
                        }
                        AgentIdentity::Certificate {
                            certificate,
                            comment,
                        } => (encode_ssh(certificate), comment.clone()),
                    };
                    if let Ok(blob) = blob_res {
                        if seen.insert(blob.clone()) {
                            combined.push((blob, comment));
                        }
                    }
                }
            }
        }

        let mut out = Vec::new();
        out.push(AGENT_IDENTITIES_ANSWER);
        let Ok(count) = u32::try_from(combined.len()) else {
            return vec![AGENT_FAILURE];
        };
        if count.encode(&mut out).is_err() {
            return vec![AGENT_FAILURE];
        }
        for (blob, comment) in combined {
            if blob.as_slice().encode(&mut out).is_err() || comment.encode(&mut out).is_err() {
                return vec![AGENT_FAILURE];
            }
        }
        out
    }

    async fn handle_sign_request(&self, rest: &[u8]) -> Vec<u8> {
        let Ok(mut decoder) = Decoder::new(rest) else {
            return vec![AGENT_FAILURE];
        };
        let Ok(blob) = Bytes::decode(&mut decoder) else {
            return vec![AGENT_FAILURE];
        };
        let Ok(data) = Bytes::decode(&mut decoder) else {
            return vec![AGENT_FAILURE];
        };
        let Ok(flags) = u32::decode(&mut decoder) else {
            return vec![AGENT_FAILURE];
        };

        let hash_alg = if flags & AGENT_RSA_SHA2_512 != 0 {
            Some(HashAlg::Sha512)
        } else if flags & AGENT_RSA_SHA2_256 != 0 {
            Some(HashAlg::Sha256)
        } else {
            None
        };

        for entry in self.local_keys.iter() {
            let Ok(entry_blob) = encode_ssh(entry.key.public_key().key_data()) else {
                continue;
            };
            if entry_blob == blob.as_ref() {
                if let Some(sig_bytes) = sign_local_key(&entry.key, hash_alg, &data) {
                    return encode_sign_response(&sig_bytes);
                }
                return vec![AGENT_FAILURE];
            }
        }

        if let Ok(mut sys) = connect_system_agent(&self.system_agent).await {
            if let Ok(identities) = sys.request_identities().await {
                for identity in identities {
                    let pub_key = match &identity {
                        AgentIdentity::PublicKey { key, .. } => Some(key.clone()),
                        AgentIdentity::Certificate { .. } => None,
                    };
                    if let Some(pk) = pub_key {
                        if encode_ssh(pk.key_data()).ok().as_deref() == Some(blob.as_ref()) {
                            if let Ok(sig) = sys.sign_request_signature(&pk, hash_alg, &data).await
                            {
                                if let Ok(sig_bytes) = encode_ssh(&sig) {
                                    return encode_sign_response(&sig_bytes);
                                }
                            }
                            return vec![AGENT_FAILURE];
                        }
                    }
                }
            }
        }

        vec![AGENT_FAILURE]
    }

    /// Attempts SSH public-key authentication against `handle` using an external `ssh-agent`
    /// (such as OS `SSH_AUTH_SOCK`, Pageant, or a test Unix socket).
    ///
    /// When `preferred_public_key` is provided (e.g. a FIDO2 `ed25519-sk` or `ecdsa-sk` key handle),
    /// only the matching agent identity is tried.
    pub(crate) async fn authenticate_ssh_handle(
        &self,
        handle: &mut Handle<ClientHandler>,
        username: &str,
        preferred_public_key: Option<&PublicKey>,
    ) -> Result<bool, GemaError> {
        let Ok(mut client) = connect_system_agent(&self.system_agent).await else {
            return Ok(false);
        };
        let Ok(identities) = client.request_identities().await else {
            return Ok(false);
        };

        for identity in identities {
            let key_data = match &identity {
                AgentIdentity::PublicKey { key, .. } => key.key_data(),
                AgentIdentity::Certificate { certificate, .. } => certificate.public_key(),
            };
            if preferred_public_key.is_some_and(|expected| key_data != expected.key_data()) {
                continue;
            }

            let hash_alg = if key_data.algorithm().is_rsa() {
                handle
                    .best_supported_rsa_hash()
                    .await
                    .ok()
                    .flatten()
                    .flatten()
            } else {
                None
            };

            let result = match identity {
                AgentIdentity::PublicKey { key, .. } => {
                    handle
                        .authenticate_publickey_with(username, key, hash_alg, &mut client)
                        .await
                }
                AgentIdentity::Certificate { certificate, .. } => {
                    handle
                        .authenticate_certificate_with(username, certificate, hash_alg, &mut client)
                        .await
                }
            };
            // The agent can hold the same key with and without a certificate.
            if result.is_ok_and(|res| res.success()) {
                return Ok(true);
            }
        }

        Ok(false)
    }
}

/// Returns `true` when `alg` is a hardware-backed FIDO2 / WebAuthn SSH key (`*-sk`).
pub fn is_fido2_algorithm(alg: Algorithm) -> bool {
    matches!(alg, Algorithm::SkEd25519 | Algorithm::SkEcdsaSha2NistP256)
}

/// Inspects a channel for server agent-forwarding confirmation without failing the shell.
pub(crate) async fn request_agent_forwarding_if_enabled(
    channel: &russh::Channel<russh::client::Msg>,
    enabled: bool,
) {
    if !enabled {
        return;
    }
    if let Err(err) = channel.agent_forward(true).await {
        tracing::debug!(error = %err, "server declined SSH agent forwarding request");
    }
}

/// Connects to the configured upstream OS or test SSH agent.
async fn connect_system_agent(
    target: &SystemAgentTarget,
) -> Result<AgentClient<Box<dyn AgentStream + Send + Unpin>>, russh::keys::Error> {
    match target {
        SystemAgentTarget::Disabled => Err(russh::keys::Error::BadAuthSock),
        #[cfg(unix)]
        SystemAgentTarget::DefaultEnv => AgentClient::connect_env().await.map(AgentClient::dynamic),
        #[cfg(windows)]
        SystemAgentTarget::DefaultEnv => AgentClient::connect_pageant()
            .await
            .map(AgentClient::dynamic),
        #[cfg(not(any(unix, windows)))]
        SystemAgentTarget::DefaultEnv => Err(russh::keys::Error::BadAuthSock),
        #[cfg(unix)]
        SystemAgentTarget::UnixSocket(path) => AgentClient::connect_uds(path)
            .await
            .map(AgentClient::dynamic),
        #[cfg(not(unix))]
        SystemAgentTarget::UnixSocket(_) => Err(russh::keys::Error::BadAuthSock),
    }
}

fn sign_local_key(
    key: &Arc<PrivateKey>,
    hash_alg: Option<HashAlg>,
    data: &[u8],
) -> Option<Vec<u8>> {
    let with_hash = PrivateKeyWithHashAlg::new(Arc::clone(key), hash_alg);
    let sig = match with_hash.key_data() {
        KeypairData::Rsa(rsa_kp) => SignatureSigner::try_sign(&(rsa_kp, hash_alg), data).ok()?,
        keypair => SignatureSigner::try_sign(keypair, data).ok()?,
    };
    encode_ssh(&sig).ok()
}

fn encode_sign_response(sig_bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(5 + sig_bytes.len());
    out.push(AGENT_SIGN_RESPONSE);
    if sig_bytes.encode(&mut out).is_err() {
        return vec![AGENT_FAILURE];
    }
    out
}

fn encode_ssh<E: Encode>(val: &E) -> Result<Vec<u8>, russh::keys::ssh_encoding::Error> {
    let mut buf = Vec::new();
    val.encode(&mut buf)?;
    Ok(buf)
}

async fn write_agent_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    payload: &[u8],
) -> std::io::Result<()> {
    let len = u32::try_from(payload.len()).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "agent frame too big")
    })?;
    writer.write_all(&len.to_be_bytes()).await?;
    writer.write_all(payload).await?;
    writer.flush().await
}

// Keep `ChannelMsg` imported cleanly for documentation/future inspection parity.
const _: fn() = || {
    let _ = std::any::TypeId::of::<ChannelMsg>();
};

#[cfg(test)]
mod tests {
    use super::*;
    use russh::keys::key::safe_rng;
    use tokio::io::duplex;

    #[tokio::test]
    async fn local_agent_lists_identities_and_signs_requests() {
        let key = PrivateKey::random(&mut safe_rng(), Algorithm::Ed25519).expect("ed25519 keygen");
        let pub_key = key.public_key().clone();
        let entry = AgentKeyEntry {
            key: Arc::new(key),
            comment: "vault-ed25519".to_string(),
        };
        assert!(!format!("{entry:?}").contains("PRIVATE"));

        let agent = GemaSshAgent::local_only(vec![entry]);
        let (server_io, client_io) = duplex(16 * 1024);
        agent.serve_stream(server_io);

        let mut client = AgentClient::connect(client_io);
        let identities = client
            .request_identities()
            .await
            .expect("request identities");
        assert_eq!(identities.len(), 1);
        match &identities[0] {
            AgentIdentity::PublicKey { key, comment } => {
                assert_eq!(key.key_data(), pub_key.key_data());
                assert_eq!(comment, "vault-ed25519");
            }
            other => panic!("expected PublicKey identity, got {other:?}"),
        }

        let sig = client
            .sign_request_signature(&pub_key, None, b"gema-challenge")
            .await
            .expect("sign_request_signature should succeed");
        assert_eq!(sig.algorithm(), pub_key.algorithm());
    }
}
