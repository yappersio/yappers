//! Whole-file sealing: `MAGIC || nonce (24) || XChaCha20-Poly1305 ciphertext`, the purpose name
//! as associated data, written by an atomic replace.

use std::{
    fs,
    io::{self, Write},
    path::Path,
};

use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
use zeroize::Zeroizing;

use super::DataAtRestError;
use crate::entropy::{EntropySource, OsEntropy};

/// The first bytes of every sealed file.
const MAGIC: &[u8; 4] = b"YSF\x01";
const NONCE_BYTES: usize = 24;
const TAG_BYTES: usize = 16;

/// Seals and opens whole files under one subkey.
pub struct SealedFiles {
    key: Zeroizing<[u8; 32]>,
}

impl SealedFiles {
    pub(super) fn new(key: Zeroizing<[u8; 32]>) -> Self {
        Self { key }
    }

    /// `plaintext` sealed for `purpose` (the file's purpose name, bound as associated data, so a
    /// sealed file renamed to another purpose does not open).
    pub fn seal(
        &self,
        purpose: &str,
        plaintext: &[u8],
        entropy: &mut impl EntropySource,
    ) -> Result<Vec<u8>, DataAtRestError> {
        let mut nonce = [0_u8; NONCE_BYTES];
        entropy.fill(&mut nonce)?;
        let ciphertext = XChaCha20Poly1305::new((&*self.key).into())
            .encrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: plaintext,
                    aad: purpose.as_bytes(),
                },
            )
            .map_err(|_| DataAtRestError::Unauthenticated)?;
        let mut sealed = Vec::with_capacity(MAGIC.len() + NONCE_BYTES + ciphertext.len());
        sealed.extend_from_slice(MAGIC);
        sealed.extend_from_slice(&nonce);
        sealed.extend_from_slice(&ciphertext);
        Ok(sealed)
    }

    /// The plaintext of `sealed`, which [`Self::seal`] made for `purpose` under this key.
    pub fn open(
        &self,
        purpose: &str,
        sealed: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, DataAtRestError> {
        let body = sealed
            .strip_prefix(MAGIC.as_slice())
            .filter(|body| body.len() >= NONCE_BYTES + TAG_BYTES)
            .ok_or(DataAtRestError::UnknownLayout)?;
        let (nonce, ciphertext) = body.split_at(NONCE_BYTES);
        let mut nonce_bytes = [0_u8; NONCE_BYTES];
        nonce_bytes.copy_from_slice(nonce);
        XChaCha20Poly1305::new((&*self.key).into())
            .decrypt(
                &XNonce::from(nonce_bytes),
                Payload {
                    msg: ciphertext,
                    aad: purpose.as_bytes(),
                },
            )
            .map(Zeroizing::new)
            .map_err(|_| DataAtRestError::Unauthenticated)
    }

    /// Seals `plaintext` for `purpose` and replaces `path` with it atomically.
    pub fn write(&self, path: &Path, purpose: &str, plaintext: &[u8]) -> io::Result<()> {
        let sealed = self
            .seal(purpose, plaintext, &mut OsEntropy)
            .map_err(io::Error::other)?;
        write_atomic(path, &sealed)
    }

    /// The opened contents of `path`; `Ok(None)` when it does not exist. A file that does not
    /// open (another key, another purpose, damage, a plain file of an older build) is an
    /// `InvalidData` error: the caller treats it as unreadable and starts that file fresh.
    pub fn read(&self, path: &Path, purpose: &str) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
        let sealed = match fs::read(path) {
            Ok(sealed) => sealed,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        self.open(purpose, &sealed)
            .map(Some)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }
}

/// Writes `bytes` to a sibling temporary file, syncs it, and renames it over `path`.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no parent folder"))?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?;
    let mut suffix = [0_u8; 6];
    OsEntropy.fill(&mut suffix).map_err(io::Error::other)?;
    let temporary = parent.join(format!(
        ".{name}.tmp-{}",
        data_encoding::HEXLOWER.encode(&suffix)
    ));
    let written = (|| {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}
