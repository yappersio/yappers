//! Signed self-updates for the headless Yappers server.
//!
//! A release publishes `yappers-server-<target-triple>[.exe]` and a detached
//! `<asset>.sig`. The signature is the base64 encoding of a 64-byte Ed25519
//! signature over this exact domain-separated message:
//!
//! ```text
//! b"yappers-server-update-v1\n" || version || b"\n" || target || b"\n" || sha256(binary)
//! ```
//!
//! `version` is the release tag with one leading `v` removed, `target` is the
//! exact target triple in the asset name, and `sha256(binary)` is the 32-byte
//! digest. [`signed_message`] produces those bytes. The public key is the
//! base64 encoding of the raw 32-byte Ed25519 verifying key.
//!
//! Binding the version and target prevents a genuinely signed older binary
//! from being relabelled as a newer release, or reused for another platform.
//!
//! This crate never executes a downloaded file. [`check`] only reports a newer
//! release, [`download_and_verify`] stages it beside the running binary,
//! [`install`] swaps it in, and [`rollback`] restores `<name>.previous`. The
//! caller decides when any of those happen.

mod download;
mod github;
mod install;
mod verify;

use std::path::{Path, PathBuf};

pub use github::Release;
use thiserror::Error;

/// GitHub's latest-release endpoint of the public releases repository.
pub const DEFAULT_RELEASES_URL: &str =
    "https://api.github.com/repos/yappersio/yappers-releases/releases/latest";

/// Base64 of the raw 32-byte Ed25519 verifying key that signs releases.
/// The placeholder default makes every verification fail loudly.
pub const UPDATE_PUBLIC_KEY: &str = "aQLkivKnkSRMANMAr2MIk+dQ8rTZwwOAdRgn1vw+DNI=";

/// The largest binary this crate will download, before or during the transfer.
pub const MAX_BINARY_BYTES: u64 = 200 * 1024 * 1024;

/// The host target triple, recorded by `build.rs` from Cargo's `TARGET`.
pub const TARGET_TRIPLE: &str = env!("HUB_SELF_UPDATE_TARGET");

/// GitHub release metadata is small; refuse a runaway response early.
pub const MAX_RELEASE_METADATA_BYTES: u64 = 8 * 1024 * 1024;

/// A detached signature is 64 bytes, or 88 bytes as padded base64.
pub const MAX_SIGNATURE_BYTES: u64 = 4 * 1024;

/// The exact bytes covered by a release signature.
///
/// The message is:
///
/// ```text
/// b"yappers-server-update-v1\n" || version || b"\n" || target || b"\n" || sha256(binary)
/// ```
///
/// `version` is the release tag with one leading `v` removed, and `target` is
/// the exact target triple in the asset name. Both must match the release being
/// installed; otherwise the signature is refused.
pub fn signed_message(version: &str, target: &str, binary_digest: &[u8; 32]) -> Vec<u8> {
    let mut message =
        Vec::with_capacity(b"yappers-server-update-v1\n".len() + version.len() + target.len() + 34);
    message.extend_from_slice(b"yappers-server-update-v1\n");
    message.extend_from_slice(version.as_bytes());
    message.push(b'\n');
    message.extend_from_slice(target.as_bytes());
    message.push(b'\n');
    message.extend_from_slice(binary_digest);
    message
}

/// Where the release API lives, which target to pick, and which binary to
/// replace.
#[derive(Clone, Debug)]
pub struct UpdateConfig {
    /// Latest-release API endpoint. The default is [`DEFAULT_RELEASES_URL`].
    pub releases_url: String,
    /// Target triple used in the asset name. The default is [`TARGET_TRIPLE`].
    pub target: String,
    /// The installed binary to replace; its directory receives the temporary
    /// download, so the final rename stays on one filesystem.
    pub binary_path: PathBuf,
    /// The base64 Ed25519 key releases are verified with. The default is the compiled-in
    /// [`UPDATE_PUBLIC_KEY`]; only tests set another, with a key they made themselves.
    pub public_key: String,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            releases_url: DEFAULT_RELEASES_URL.to_owned(),
            target: TARGET_TRIPLE.to_owned(),
            binary_path: std::env::current_exe()
                .unwrap_or_else(|_| PathBuf::from("yappers-server")),
            public_key: UPDATE_PUBLIC_KEY.to_owned(),
        }
    }
}

impl UpdateConfig {
    /// A configuration for a specific installed binary.
    pub fn for_binary(binary_path: impl Into<PathBuf>) -> Self {
        Self {
            binary_path: binary_path.into(),
            ..Self::default()
        }
    }
}

/// A downloaded and verified binary, still staged beside the installed one.
///
/// Dropping it without [`install`] deletes the staged file.
#[derive(Debug)]
pub struct VerifiedBinary {
    path: PathBuf,
    target: PathBuf,
    version: String,
}

impl VerifiedBinary {
    /// The staged file that [`install`] will move into place.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The installed binary this update replaces.
    pub fn target(&self) -> &Path {
        &self.target
    }

    /// The release version that produced this file.
    pub fn version(&self) -> &str {
        &self.version
    }
}

impl Drop for VerifiedBinary {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// A self-update failure with no ambiguous outcomes.
#[derive(Debug, Error)]
pub enum UpdateError {
    /// The compiled-in key is still the release owner's placeholder.
    #[error(
        "update public key is the {{{{YAPPERS_SERVER_UPDATE_PUBKEY}}}} placeholder; \
         replace it before building a release"
    )]
    PlaceholderPublicKey,
    /// The key is not a raw 32-byte Ed25519 verifying key in base64.
    #[error("update public key is not a base64-encoded 32-byte Ed25519 key")]
    InvalidPublicKey,
    /// The `.sig` asset is not a raw 64-byte Ed25519 signature in base64.
    #[error("update signature is not a base64-encoded 64-byte Ed25519 signature")]
    InvalidSignature,
    /// The signature is well-formed but does not cover this release's version,
    /// target and binary.
    #[error("update signature does not match this release's version, target, or binary")]
    SignatureMismatch,
    /// A response declared or sent more bytes than the update limit allows.
    #[error("{name} is larger than the {limit}-byte update limit")]
    AssetTooLarge {
        /// The asset being downloaded.
        name: String,
        /// The applicable byte limit.
        limit: u64,
    },
    /// The release has the binary but forgot its detached signature.
    #[error("release asset {0} has no detached .sig asset")]
    MissingSignature(String),
    /// The release API URL still contains a placeholder.
    #[error("the release API URL still contains a placeholder: {0}")]
    PlaceholderReleaseUrl(String),
    /// The HTTP client could not complete the request.
    #[error("HTTP request failed: {0}")]
    Http(#[from] reqwest::Error),
    /// GitHub returned something other than release JSON.
    #[error("release metadata is not valid JSON: {0}")]
    Json(#[from] serde_json::Error),
    /// The rustls client configuration could not be built.
    #[error("TLS setup failed: {0}")]
    Tls(String),
    /// A local file operation failed.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// There is no `<name>.previous` to restore.
    #[error("no {0} file is available for rollback")]
    NothingToRollBack(String),
    /// The configured binary path has no directory to stage a download in.
    #[error("the current binary path has no parent directory")]
    NoParentDirectory,
}

/// Ask the release API for the latest release and return it only when it is
/// newer than `current_version` and carries this target's binary and signature.
///
/// A release without a binary for this target is not an error; `Ok(None)`
/// means there is nothing to install.
pub async fn check(
    current_version: &str,
    config: &UpdateConfig,
) -> Result<Option<Release>, UpdateError> {
    if config.releases_url.contains("{{") {
        return Err(UpdateError::PlaceholderReleaseUrl(
            config.releases_url.clone(),
        ));
    }
    let response = download::client()?
        .get(&config.releases_url)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await?
        .error_for_status()?;
    let body =
        download::read_bounded(response, MAX_RELEASE_METADATA_BYTES, "release metadata").await?;
    github::parse_latest(&body, current_version, &config.target)
}

/// Download the release binary and its detached signature, then verify the
/// signature before returning the staged file.
pub async fn download_and_verify(
    release: &Release,
    config: &UpdateConfig,
) -> Result<VerifiedBinary, UpdateError> {
    // Fail before touching the network when the build still has the placeholder.
    verify::decode_public_key(&config.public_key)?;

    let parent = config
        .binary_path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .ok_or(UpdateError::NoParentDirectory)?;
    let mut staged = tempfile::Builder::new()
        .prefix(".yappers-server-update-")
        .suffix(".tmp")
        .tempfile_in(parent)?;

    let client = download::client()?;
    let response = client
        .get(&release.asset_url)
        .send()
        .await?
        .error_for_status()?;
    let digest =
        download::download_binary(response, staged.as_file_mut(), &release.asset_name).await?;
    staged.as_file().sync_all()?;

    let response = client
        .get(&release.signature_url)
        .send()
        .await?
        .error_for_status()?;
    let signature_text =
        download::read_bounded(response, MAX_SIGNATURE_BYTES, &release.signature_name).await?;
    let signature = verify::decode_signature(&signature_text)?;
    verify::verify_release(
        &release.version,
        &config.target,
        &digest,
        &signature,
        &config.public_key,
    )?;

    let (_file, path) = staged
        .keep()
        .map_err(|error| UpdateError::Io(error.error))?;
    Ok(VerifiedBinary {
        path,
        target: config.binary_path.clone(),
        version: release.version.clone(),
    })
}

/// Atomically swap a verified binary into place.
///
/// The running binary is renamed to `<name>.previous` first, which Windows
/// allows even while the executable is running. The staged file is then
/// renamed onto the original path. On Unix the installed file gets execute
/// permission.
pub fn install(verified: VerifiedBinary) -> Result<(), UpdateError> {
    install::install(verified)
}

/// Restore `<name>.previous` over the configured binary.
pub fn rollback(config: &UpdateConfig) -> Result<(), UpdateError> {
    install::rollback(&config.binary_path)
}
