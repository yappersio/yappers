//! BKP-03: short codes and restore locators in one directory, one file a key, so the separate
//! client processes of one runtime-e2e run, all on loopback in local-only mode, find each
//! other's records as they would through a pkarr relay. Compiled only with the `swarm-hooks`
//! feature, which no shipped build enables.
//!
//! A record is the newest signed packet of its key, in wire form, at `<dir>/<hex key>`; an older
//! packet leaves it in place. A write goes to a private temporary file first and is renamed over
//! the record, so a reader never sees half a packet.

use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use iroh_dns::pkarr::SignedPacket;

use super::{
    ShortCodePublishReport, ShortCodeRegistry, ShortCodeRegistryError, ShortCodeRegistryFuture,
    record_key, short_code_packet, short_code_payload,
};

/// Signed records in a directory shared by every client of a run (see the module doc).
#[derive(Debug)]
pub struct FileShortCodeRegistry {
    directory: PathBuf,
}

impl FileShortCodeRegistry {
    /// A registry over `directory`, created when missing.
    pub fn new(directory: impl Into<PathBuf>) -> std::io::Result<Self> {
        let directory = directory.into();
        std::fs::create_dir_all(&directory)?;
        Ok(Self { directory })
    }

    fn path(&self, key: &iroh::PublicKey) -> PathBuf {
        let name: String = key
            .as_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        self.directory.join(name)
    }

    fn read(&self, key: &iroh::PublicKey) -> Result<Option<Vec<u8>>, ShortCodeRegistryError> {
        match std::fs::read(self.path(key)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(ShortCodeRegistryError::Unreachable),
        }
    }

    fn keep_newer(&self, packet: &SignedPacket) -> Result<(), ShortCodeRegistryError> {
        let key = packet.public_key();
        let held = self
            .read(&key)?
            .and_then(|bytes| SignedPacket::from_bytes(&bytes).ok());
        if held.is_some_and(|held| held.more_recent_than(packet)) {
            return Ok(());
        }
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let staged = self.directory.join(format!(
            ".{}-{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        write_then_rename(&staged, &self.path(&key), packet.as_bytes())
            .map_err(|_| ShortCodeRegistryError::Unreachable)
    }
}

fn write_then_rename(staged: &Path, target: &Path, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::write(staged, bytes)?;
    std::fs::rename(staged, target).inspect_err(|_| {
        let _ = std::fs::remove_file(staged);
    })
}

impl ShortCodeRegistry for FileShortCodeRegistry {
    fn publish<'a>(
        &'a self,
        seed: &'a [u8; 32],
        payload: &'a [u8],
    ) -> ShortCodeRegistryFuture<'a, Result<ShortCodePublishReport, ShortCodeRegistryError>> {
        Box::pin(async move {
            self.keep_newer(&short_code_packet(seed, payload)?)?;
            Ok(ShortCodePublishReport::default())
        })
    }

    fn resolve<'a>(
        &'a self,
        seed: &'a [u8; 32],
    ) -> ShortCodeRegistryFuture<'a, Result<Option<Vec<u8>>, ShortCodeRegistryError>> {
        Box::pin(async move {
            let Some(bytes) = self.read(&record_key(seed))? else {
                return Ok(None);
            };
            let packet =
                SignedPacket::from_bytes(&bytes).map_err(|_| ShortCodeRegistryError::Corrupt)?;
            short_code_payload(&packet).map(Some)
        })
    }

    fn publish_packet<'a>(
        &'a self,
        packet: &'a [u8],
    ) -> ShortCodeRegistryFuture<'a, Result<ShortCodePublishReport, ShortCodeRegistryError>> {
        Box::pin(async move {
            let packet =
                SignedPacket::from_bytes(packet).map_err(|_| ShortCodeRegistryError::Corrupt)?;
            self.keep_newer(&packet)?;
            Ok(ShortCodePublishReport::default())
        })
    }

    fn resolve_packet<'a>(
        &'a self,
        key: &'a [u8; 32],
    ) -> ShortCodeRegistryFuture<'a, Result<Option<Vec<u8>>, ShortCodeRegistryError>> {
        Box::pin(async move {
            let key =
                iroh::PublicKey::from_bytes(key).map_err(|_| ShortCodeRegistryError::Corrupt)?;
            self.read(&key)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn two_registries_over_one_directory_share_the_newest_record() {
        let directory = tempfile::tempdir().unwrap();
        let first = FileShortCodeRegistry::new(directory.path()).unwrap();
        let second = FileShortCodeRegistry::new(directory.path()).unwrap();
        let seed = [7; 32];
        assert_eq!(second.resolve(&seed).await.unwrap(), None);
        first.publish(&seed, b"first").await.unwrap();
        assert_eq!(
            second.resolve(&seed).await.unwrap(),
            Some(b"first".to_vec())
        );
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        second.publish(&seed, b"second").await.unwrap();
        assert_eq!(
            first.resolve(&seed).await.unwrap(),
            Some(b"second".to_vec())
        );
        let key = record_key(&seed);
        let held = first.resolve_packet(key.as_bytes()).await.unwrap().unwrap();
        assert!(SignedPacket::from_bytes(&held).is_ok());
    }
}
