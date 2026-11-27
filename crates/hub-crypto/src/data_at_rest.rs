//! Local data at rest (ADR 0066): one random 256-bit key per data folder, sealed by the
//! device's OS keystore (see [`crate::vault`]), and the ciphers built from it.
//!
//! - [`DataAtRestKey`] is the install key. It is wiped when dropped.
//! - Each use takes its own subkey through BLAKE3 `derive_key` with a fixed context
//!   ([`DataPurpose`]), so a database page key never seals a document and the reverse.
//! - [`SealedFiles`] seals whole small files (documents, avatars, short codes) with
//!   XChaCha20-Poly1305: a random nonce per write, the file's purpose name as associated data,
//!   and an atomic replace.
//! - [`EncryptedFileBackend`] is a redb storage backend that encrypts each 4 KiB sector with
//!   AES-256-XTS, the sector index being the tweak, so redb can overwrite pages in place.

mod files;
mod sector;
#[cfg(test)]
mod tests;

pub use files::{SealedFiles, write_atomic};
pub use sector::{EncryptedFileBackend, SECTOR_BYTES, SectorCipher, SnapshotBackend};

use zeroize::Zeroizing;

use crate::{EntropyError, entropy::EntropySource};

/// Why sealed data did not open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DataAtRestError {
    /// The bytes are not a sealed file of this build.
    #[error("the sealed data has an unknown layout")]
    UnknownLayout,
    /// The authentication failed: a wrong key, another purpose, or damaged bytes.
    #[error("the sealed data did not authenticate")]
    Unauthenticated,
    #[error("operating-system entropy is unavailable")]
    EntropyUnavailable,
}

impl From<EntropyError> for DataAtRestError {
    fn from(_: EntropyError) -> Self {
        Self::EntropyUnavailable
    }
}

/// What a subkey is for. Each has its own BLAKE3 `derive_key` context; a context never changes
/// once it shipped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataPurpose {
    /// The main database's pages (`hub.redb`).
    DbPages,
    /// The blob store's databases (`content-blobs/blobs.db`, the pin journal).
    Blobs,
    /// Small JSON and binary documents beside the database.
    JsonDocs,
    /// Profile photos.
    Avatars,
    /// The log files.
    Logs,
    /// The short-code book and the held codes.
    ShortCodes,
    /// The salt of the short correlation hashes logs print instead of raw ids.
    LogIds,
}

impl DataPurpose {
    const fn context(self) -> &'static str {
        match self {
            Self::DbPages => "yappers 2026-11-27 data at rest: database pages",
            Self::Blobs => "yappers 2026-11-27 data at rest: blob databases",
            Self::JsonDocs => "yappers 2026-11-27 data at rest: documents",
            Self::Avatars => "yappers 2026-11-27 data at rest: avatars",
            Self::Logs => "yappers 2026-11-27 data at rest: logs",
            Self::ShortCodes => "yappers 2026-11-27 data at rest: short codes",
            Self::LogIds => "yappers 2026-11-27 data at rest: log correlation ids",
        }
    }
}

/// The install's data-at-rest key. Never written anywhere but inside its keystore-sealed record.
pub struct DataAtRestKey(Zeroizing<[u8; 32]>);

impl DataAtRestKey {
    /// A fresh random key.
    pub fn generate(entropy: &mut impl EntropySource) -> Result<Self, EntropyError> {
        let mut key = Zeroizing::new([0_u8; 32]);
        entropy.fill(&mut key[..])?;
        Ok(Self(key))
    }

    /// Test hook: a fixed key, for a test whose two processes open one folder.
    #[cfg(feature = "internal-test-hooks")]
    #[must_use]
    pub fn from_bytes_for_test(bytes: [u8; 32]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    pub(crate) fn from_bytes(bytes: Zeroizing<[u8; 32]>) -> Self {
        Self(bytes)
    }

    pub(crate) fn expose(&self) -> &[u8; 32] {
        &self.0
    }

    /// The 32-byte subkey for `purpose`.
    #[must_use]
    pub fn subkey(&self, purpose: DataPurpose) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(blake3::derive_key(purpose.context(), &self.0[..]))
    }

    /// The sealer of whole files for `purpose`.
    #[must_use]
    pub fn sealed_files(&self, purpose: DataPurpose) -> SealedFiles {
        SealedFiles::new(self.subkey(purpose))
    }

    /// The sector cipher of one database file: `purpose`'s subkey, separated per `file` so two
    /// databases never share sector keys.
    #[must_use]
    pub fn sector_cipher(&self, purpose: DataPurpose, file: &str) -> SectorCipher {
        let subkey = self.subkey(purpose);
        let mut hasher = blake3::Hasher::new_keyed(&subkey);
        hasher.update(b"sector key\0");
        hasher.update(file.as_bytes());
        let mut keys = Zeroizing::new([0_u8; 64]);
        hasher.finalize_xof().fill(&mut keys[..]);
        SectorCipher::new(&keys)
    }

    /// A short, stable, salted hash of `id` for logs: correlates lines of one install without
    /// naming the account, peer, room or device. Eight hex characters.
    #[must_use]
    pub fn log_tag(&self, id: &[u8]) -> String {
        log_tag_with(&self.subkey(DataPurpose::LogIds), id)
    }
}

/// [`DataAtRestKey::log_tag`] with the subkey already derived.
#[must_use]
pub fn log_tag_with(salt: &[u8; 32], id: &[u8]) -> String {
    let hash = blake3::keyed_hash(salt, id);
    data_encoding::HEXLOWER.encode(&hash.as_bytes()[..4])
}

impl Clone for DataAtRestKey {
    fn clone(&self) -> Self {
        Self(Zeroizing::new(*self.0))
    }
}

impl std::fmt::Debug for DataAtRestKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("DataAtRestKey(..)")
    }
}
