//! Finds, verifies and installs new versions published as GitHub releases.
//!
//! A release carries `update.json` (version, notes, and the name, size and
//! SHA-256 of each installer) and `update.json.sig`, an Ed25519 signature made
//! with a key that never touches GitHub. Control of the GitHub account is
//! therefore not enough to ship an update: anything not covered by the
//! signature is refused, and so is any version that is not newer.
//!
//! Nothing here runs on its own. The app only calls it when the user asks, or
//! after they switched on automatic checks.

mod install;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use base64::Engine as _;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

pub use install::{can_install, install, INSTALLED_BINARY};

/// Where releases are published.
pub const RELEASES_URL: &str = "https://github.com/paradoxicalx/Gema-Terminal/releases";

const MAX_MANIFEST: usize = 64 * 1024;
const MAX_INSTALLER: u64 = 300 * 1024 * 1024;
const MANIFEST_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UpdateError {
    #[error("this build has no update key, so it cannot verify updates")]
    NoKey,
    #[error("no update has been published yet")]
    NotPublished,
    #[error("could not reach the update server: {0}")]
    Network(String),
    #[error("the update is not signed by the Gema developers and was refused")]
    BadSignature,
    #[error("the update information is invalid: {0}")]
    BadManifest(String),
    #[error("the downloaded file does not match the signed release and was deleted")]
    BadFile,
    #[error("version {0} has no installer for this system")]
    NoInstaller(String),
    #[error("could not save the update: {0}")]
    Storage(String),
    #[error("the installation was cancelled")]
    Cancelled,
    #[error("the installation failed: {0}")]
    Install(String),
}

/// The installer of one release, as described by the signed manifest.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Installer {
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

/// A verified release that is newer than the running version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub notes: String,
    /// `None` when there is no installer for this system.
    pub installer: Option<Installer>,
}

#[derive(Deserialize)]
struct Manifest {
    version: String,
    #[serde(default)]
    notes: String,
    files: BTreeMap<String, Installer>,
}

/// Public key built into the app; `None` until a signing key was created.
pub fn embedded_key() -> Option<[u8; 32]> {
    parse_key(include_str!("../update-key.pub"))
}

fn parse_key(text: &str) -> Option<[u8; 32]> {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(line)
        .ok()?;
    bytes.try_into().ok()
}

/// Name of this system in the manifest, e.g. `linux-x86_64`.
pub fn platform() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

/// Strict `major.minor.patch`; anything else is not a release version.
fn parse_version(text: &str) -> Option<(u32, u32, u32)> {
    let mut parts = text.split('.').map(|p| {
        let plain = !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
        plain.then(|| p.parse().ok()).flatten()
    });
    let version = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(version)
}

/// Talks to one release location.
pub struct Updater {
    base: String,
    key: [u8; 32],
    client: reqwest::Client,
}

impl Updater {
    /// The official releases, verified with the built-in key.
    pub fn official() -> Result<Self, UpdateError> {
        let key = embedded_key().ok_or(UpdateError::NoKey)?;
        Self::new(RELEASES_URL, key, true)
    }

    fn new(base: &str, key: [u8; 32], https_only: bool) -> Result<Self, UpdateError> {
        let client = reqwest::Client::builder()
            .user_agent("gema-terminal")
            .https_only(https_only)
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(30))
            .build()
            .map_err(network)?;
        Ok(Self {
            base: base.to_string(),
            key,
            client,
        })
    }

    /// The newest release if it is newer than `current`, else `None`.
    pub async fn check(&self, current: &str) -> Result<Option<Release>, UpdateError> {
        self.check_for(current, &platform()).await
    }

    async fn check_for(
        &self,
        current: &str,
        platform: &str,
    ) -> Result<Option<Release>, UpdateError> {
        let manifest = self.fetch_small("update.json").await?;
        let signature = self.fetch_small("update.json.sig").await?;
        let release = verify_manifest(&manifest, &signature, &self.key, platform)?;
        let newer = parse_version(&release.version) > parse_version(current);
        Ok(newer.then_some(release))
    }

    async fn fetch_small(&self, name: &str) -> Result<Vec<u8>, UpdateError> {
        let url = format!("{}/latest/download/{name}", self.base);
        let request = self.client.get(url).timeout(MANIFEST_TIMEOUT).send();
        let mut response = request.await.map_err(network)?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(UpdateError::NotPublished);
        }
        response = response.error_for_status().map_err(network)?;
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(network)? {
            body.extend_from_slice(&chunk);
            if body.len() > MAX_MANIFEST {
                return Err(UpdateError::BadManifest("too large".to_string()));
            }
        }
        Ok(body)
    }

    /// Downloads the installer into `dir` (which should be private) and checks
    /// it against the signed size and hash. `progress` counts received bytes.
    pub async fn download(
        &self,
        release: &Release,
        dir: &Path,
        progress: &AtomicU64,
    ) -> Result<PathBuf, UpdateError> {
        let installer = release
            .installer
            .as_ref()
            .ok_or_else(|| UpdateError::NoInstaller(release.version.clone()))?;
        let path = dir.join(&installer.name);
        let result = self.download_to(release, installer, &path, progress).await;
        if result.is_err() {
            let _ = tokio::fs::remove_file(&path).await;
        }
        result.map(|()| path)
    }

    async fn download_to(
        &self,
        release: &Release,
        installer: &Installer,
        path: &Path,
        progress: &AtomicU64,
    ) -> Result<(), UpdateError> {
        let url = format!(
            "{}/download/v{}/{}",
            self.base, release.version, installer.name
        );
        let response = self.client.get(url).send().await.map_err(network)?;
        let mut response = response.error_for_status().map_err(network)?;
        // Start from a new file: an old one would keep its permissions.
        let _ = tokio::fs::remove_file(path).await;
        let mut options = tokio::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options.open(path).await.map_err(storage)?;
        let mut hash = Sha256::new();
        let mut received = 0;
        progress.store(0, Ordering::Relaxed);
        while let Some(chunk) = response.chunk().await.map_err(network)? {
            received += chunk.len() as u64;
            // Never store more than was announced.
            if received > installer.size {
                return Err(UpdateError::BadFile);
            }
            hash.update(&chunk);
            file.write_all(&chunk).await.map_err(storage)?;
            progress.store(received, Ordering::Relaxed);
        }
        file.sync_all().await.map_err(storage)?;
        if received != installer.size || hex::encode(hash.finalize()) != installer.sha256 {
            return Err(UpdateError::BadFile);
        }
        Ok(())
    }
}

/// Checks the signature before looking at anything inside the manifest.
fn verify_manifest(
    manifest: &[u8],
    signature: &[u8],
    key: &[u8; 32],
    platform: &str,
) -> Result<Release, UpdateError> {
    let signature = std::str::from_utf8(signature)
        .ok()
        .and_then(|s| {
            base64::engine::general_purpose::STANDARD
                .decode(s.trim())
                .ok()
        })
        .ok_or(UpdateError::BadSignature)?;
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
        .verify(manifest, &signature)
        .map_err(|_| UpdateError::BadSignature)?;

    let bad = |why: &str| UpdateError::BadManifest(why.to_string());
    let mut manifest: Manifest =
        serde_json::from_slice(manifest).map_err(|e| UpdateError::BadManifest(e.to_string()))?;
    parse_version(&manifest.version).ok_or_else(|| bad("version"))?;
    let installer = manifest.files.remove(platform);
    if let Some(file) = &installer {
        let plain_name = file
            .name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b));
        if !plain_name || !file.name.starts_with(|c: char| c.is_ascii_alphanumeric()) {
            return Err(bad("file name"));
        }
        if file.size == 0 || file.size > MAX_INSTALLER {
            return Err(bad("file size"));
        }
        let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
        if file.sha256.len() != 64 || !file.sha256.bytes().all(hex) {
            return Err(bad("file hash"));
        }
    }
    Ok(Release {
        version: manifest.version,
        notes: manifest.notes,
        installer,
    })
}

fn network(err: reqwest::Error) -> UpdateError {
    // The URL only adds noise (GitHub redirects to long signed links).
    UpdateError::Network(err.without_url().to_string())
}

fn storage(err: std::io::Error) -> UpdateError {
    UpdateError::Storage(err.to_string())
}

#[cfg(test)]
mod tests;
