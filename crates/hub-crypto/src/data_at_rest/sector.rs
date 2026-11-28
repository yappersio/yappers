//! AES-256-XTS over 4 KiB sectors, and the redb storage backend that uses it.
//!
//! XTS is the standard length-preserving disk cipher (IEEE 1619): each sector is encrypted on
//! its own with its index as the tweak, so redb rewrites a page in place without a nonce to
//! store and without ever reusing a keystream. It does not authenticate; redb's own page
//! checksums catch a damaged sector, which fails the open as corrupt (Start fresh).
//!
//! A sector whose stored bytes are all zero reads as zeros: that is what `set_len` growth leaves
//! on disk, and redb requires new space to read as zero. A real ciphertext sector is all zero
//! with probability 2^-32768.

use std::{
    fs::File,
    io,
    sync::{Mutex, PoisonError},
};

use aes::{
    Aes256,
    cipher::{KeyInit, generic_array::GenericArray},
};
use redb::{StorageBackend, backends::FileBackend};
use xts_mode::{Xts128, get_tweak_default};
use zeroize::Zeroizing;

/// The sector size: redb's default page size, so a page write is whole sectors.
pub const SECTOR_BYTES: usize = 4096;
const SECTOR: u64 = SECTOR_BYTES as u64;

/// AES-256-XTS with its two keys.
pub struct SectorCipher {
    xts: Xts128<Aes256>,
}

impl SectorCipher {
    /// `keys` is the XTS key: the data key, then the tweak key.
    #[must_use]
    pub fn new(keys: &Zeroizing<[u8; 64]>) -> Self {
        let data = Aes256::new(GenericArray::from_slice(&keys[..32]));
        let tweak = Aes256::new(GenericArray::from_slice(&keys[32..]));
        Self {
            xts: Xts128::new(data, tweak),
        }
    }

    /// Encrypts one whole sector in place; `index` is its tweak.
    pub fn encrypt_sector(&self, sector: &mut [u8], index: u64) {
        self.xts
            .encrypt_sector(sector, get_tweak_default(u128::from(index)));
    }

    /// Decrypts one whole sector in place; `index` is its tweak.
    pub fn decrypt_sector(&self, sector: &mut [u8], index: u64) {
        self.xts
            .decrypt_sector(sector, get_tweak_default(u128::from(index)));
    }

    /// Decrypts `sector` read from disk: all zero stays zero (unwritten space).
    fn open_stored(&self, sector: &mut [u8], index: u64) {
        if sector.iter().any(|byte| *byte != 0) {
            self.decrypt_sector(sector, index);
        }
    }
}

/// A redb backend over a file whose every 4 KiB sector is AES-256-XTS encrypted. It wraps redb's
/// own [`FileBackend`], which keeps the file lock and the positioned reads and writes; this layer
/// only turns byte ranges into whole sectors.
pub struct EncryptedFileBackend {
    inner: FileBackend,
    cipher: SectorCipher,
    /// Read-modify-write of a partly written sector must not interleave with another write.
    writes: Mutex<()>,
}

impl std::fmt::Debug for EncryptedFileBackend {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("EncryptedFileBackend")
    }
}

impl EncryptedFileBackend {
    /// Wraps `file` (opened read and write) with `cipher`. Fails as redb does when another
    /// process holds the file.
    pub fn new(file: File, cipher: SectorCipher) -> Result<Self, redb::DatabaseError> {
        Ok(Self {
            inner: FileBackend::new(file)?,
            cipher,
            writes: Mutex::new(()),
        })
    }

    /// Reads the decrypted sectors `first..first + count` into `buffer`; sectors past the end of
    /// the file read as zeros.
    fn read_sectors(&self, first: u64, buffer: &mut [u8]) -> io::Result<()> {
        let stored = self.inner.len()?;
        let start = first * SECTOR;
        let available = stored.saturating_sub(start).min(buffer.len() as u64) as usize;
        if !available.is_multiple_of(SECTOR_BYTES) {
            return Err(unaligned_file());
        }
        if available > 0 {
            self.inner.read(start, &mut buffer[..available])?;
        }
        buffer[available..].fill(0);
        for (offset, sector) in buffer.chunks_exact_mut(SECTOR_BYTES).enumerate() {
            self.cipher.open_stored(sector, first + offset as u64);
        }
        Ok(())
    }
}

fn unaligned_file() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "an encrypted database file is not whole sectors",
    )
}

/// The whole sectors that cover `offset..offset + len`: the first index and the byte count.
fn covering(offset: u64, len: usize) -> (u64, usize) {
    let first = offset / SECTOR;
    let end = (offset + len as u64).div_ceil(SECTOR);
    (first, ((end - first) * SECTOR) as usize)
}

impl StorageBackend for EncryptedFileBackend {
    fn len(&self) -> io::Result<u64> {
        self.inner.len()
    }

    fn read(&self, offset: u64, out: &mut [u8]) -> io::Result<()> {
        if out.is_empty() {
            return Ok(());
        }
        let end = offset
            .checked_add(out.len() as u64)
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        if end > self.inner.len()? {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        if offset.is_multiple_of(SECTOR) && out.len().is_multiple_of(SECTOR_BYTES) {
            return self.read_sectors(offset / SECTOR, out);
        }
        let (first, bytes) = covering(offset, out.len());
        let mut buffer = Zeroizing::new(vec![0_u8; bytes]);
        self.read_sectors(first, &mut buffer)?;
        let skip = (offset - first * SECTOR) as usize;
        out.copy_from_slice(&buffer[skip..skip + out.len()]);
        Ok(())
    }

    fn set_len(&self, len: u64) -> io::Result<()> {
        if !len.is_multiple_of(SECTOR) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "an encrypted database grows in whole sectors",
            ));
        }
        let _writes = self.writes.lock().unwrap_or_else(PoisonError::into_inner);
        self.inner.set_len(len)
    }

    fn sync_data(&self) -> io::Result<()> {
        self.inner.sync_data()
    }

    fn write(&self, offset: u64, data: &[u8]) -> io::Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        let _writes = self.writes.lock().unwrap_or_else(PoisonError::into_inner);
        let (first, bytes) = covering(offset, data.len());
        let mut buffer = Zeroizing::new(vec![0_u8; bytes]);
        let skip = (offset - first * SECTOR) as usize;
        if skip != 0 || !data.len().is_multiple_of(SECTOR_BYTES) {
            self.read_sectors(first, &mut buffer)?;
        }
        buffer[skip..skip + data.len()].copy_from_slice(data);
        for (index, sector) in buffer.chunks_exact_mut(SECTOR_BYTES).enumerate() {
            self.cipher.encrypt_sector(sector, first + index as u64);
        }
        self.inner.write(first * SECTOR, &buffer)
    }

    fn close(&self) -> io::Result<()> {
        self.inner.close()
    }
}

/// A read-only view of an encrypted database file: redb may write while it opens (its recovery
/// flag, a repair), and those writes stay in memory, so the file itself is never changed. For
/// reading a folder that must stay as it is (salvage, the release gate's fingerprint).
///
/// Memory bound: [`SnapshotState::changed`] keeps every sector redb writes during that open, so a
/// repair of a damaged database can hold close to the database's size in memory. Callers that open
/// large databases this way must budget for that; opening the database normally fails instead of
/// repairing when no repair is acceptable.
pub struct SnapshotBackend {
    inner: EncryptedFileBackend,
    state: Mutex<SnapshotState>,
}

struct SnapshotState {
    len: u64,
    /// How much of the file still reads through: the file's length at the open, lowered by
    /// every shrink, so space a shrink dropped and a later growth brings back reads as zeros,
    /// as it would on disk, never as the stale sectors still in the file.
    disk_len: u64,
    /// Plaintext sectors written since the open, by index.
    changed: std::collections::BTreeMap<u64, Zeroizing<Vec<u8>>>,
}

impl std::fmt::Debug for SnapshotBackend {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("SnapshotBackend")
    }
}

impl SnapshotBackend {
    /// Wraps `file` (opened for reading; the lock redb takes needs write access on some
    /// platforms, so open it read and write) with `cipher`.
    pub fn new(file: File, cipher: SectorCipher) -> Result<Self, redb::DatabaseError> {
        let inner = EncryptedFileBackend::new(file, cipher)?;
        let len = inner.len()?;
        Ok(Self {
            inner,
            state: Mutex::new(SnapshotState {
                len,
                disk_len: len,
                changed: std::collections::BTreeMap::new(),
            }),
        })
    }

    fn sector(&self, state: &SnapshotState, index: u64, out: &mut [u8]) -> io::Result<()> {
        if let Some(changed) = state.changed.get(&index) {
            out.copy_from_slice(changed);
            return Ok(());
        }
        if (index + 1) * SECTOR <= state.disk_len {
            return self.inner.read_sectors(index, out);
        }
        out.fill(0);
        Ok(())
    }
}

impl StorageBackend for SnapshotBackend {
    fn len(&self) -> io::Result<u64> {
        Ok(self
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len)
    }

    fn read(&self, offset: u64, out: &mut [u8]) -> io::Result<()> {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if offset.saturating_add(out.len() as u64) > state.len {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let (first, bytes) = covering(offset, out.len());
        let mut buffer = Zeroizing::new(vec![0_u8; bytes]);
        for (index, sector) in buffer.chunks_exact_mut(SECTOR_BYTES).enumerate() {
            self.sector(&state, first + index as u64, sector)?;
        }
        let skip = (offset - first * SECTOR) as usize;
        out.copy_from_slice(&buffer[skip..skip + out.len()]);
        Ok(())
    }

    fn set_len(&self, len: u64) -> io::Result<()> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let kept = len.div_ceil(SECTOR);
        state.changed.retain(|index, _| *index < kept);
        state.len = len;
        state.disk_len = state.disk_len.min(len);
        Ok(())
    }

    fn sync_data(&self) -> io::Result<()> {
        Ok(())
    }

    fn write(&self, offset: u64, data: &[u8]) -> io::Result<()> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let (first, bytes) = covering(offset, data.len());
        let mut buffer = Zeroizing::new(vec![0_u8; bytes]);
        for (index, sector) in buffer.chunks_exact_mut(SECTOR_BYTES).enumerate() {
            self.sector(&state, first + index as u64, sector)?;
        }
        let skip = (offset - first * SECTOR) as usize;
        buffer[skip..skip + data.len()].copy_from_slice(data);
        for (index, sector) in buffer.chunks_exact(SECTOR_BYTES).enumerate() {
            state
                .changed
                .insert(first + index as u64, Zeroizing::new(sector.to_vec()));
        }
        state.len = state.len.max(offset + data.len() as u64);
        Ok(())
    }

    fn close(&self) -> io::Result<()> {
        self.inner.close()
    }
}
