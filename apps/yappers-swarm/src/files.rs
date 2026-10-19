//! Attachment payloads: random bytes from a seed, written and hashed in one
//! pass, and the SHA-256 of a file a device saved; [`kinds`] the typed text,
//! JSON and JPEG payloads of the bloat scenario.

pub mod kinds;

use std::{
    fs::File,
    io::{Read, Write},
    path::Path,
};

use sha2::{Digest, Sha256};

use crate::prng::Rng;

const CHUNK: usize = 64 * 1024;

/// Writes `size` pseudo-random bytes drawn from `seed` to `path` and answers
/// their SHA-256 (lowercase hex).
pub fn write_random(path: &Path, seed: u64, size: u64) -> std::io::Result<String> {
    let mut file = File::create(path)?;
    let digest = generate(seed, size, |chunk| file.write_all(chunk))?;
    file.sync_all()?;
    Ok(digest)
}

/// The SHA-256 of what [`write_random`] writes for `seed` and `size`,
/// without writing it: the orchestrator's own expectation of every file.
#[must_use]
pub fn random_sha256(seed: u64, size: u64) -> String {
    generate(seed, size, |_| Ok(())).unwrap_or_default()
}

fn generate(
    seed: u64,
    size: u64,
    mut sink: impl FnMut(&[u8]) -> std::io::Result<()>,
) -> std::io::Result<String> {
    let mut rng = Rng::new(seed);
    let mut hasher = Sha256::new();
    let mut remaining = size;
    let mut buffer = vec![0_u8; CHUNK];
    while remaining > 0 {
        let take = usize::try_from(remaining.min(CHUNK as u64)).unwrap_or(CHUNK);
        for word in buffer[..take].chunks_mut(8) {
            let value = rng.next_u64().to_le_bytes();
            word.copy_from_slice(&value[..word.len()]);
        }
        hasher.update(&buffer[..take]);
        sink(&buffer[..take])?;
        remaining -= take as u64;
    }
    Ok(digest_hex(hasher))
}

/// The SHA-256 (lowercase hex) and length of the file at `path`.
pub fn sha256_file(path: &Path) -> std::io::Result<(String, u64)> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; CHUNK];
    let mut total = 0_u64;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        total += read as u64;
    }
    Ok((digest_hex(hasher), total))
}

fn digest_hex(hasher: Sha256) -> String {
    let bytes: Vec<u8> = hasher.finalize().into_iter().collect();
    crate::hex(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn written_bytes_hash_as_reported() {
        let directory =
            std::env::temp_dir().join(format!("yappers-swarm-files-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("payload.bin");
        let written = write_random(&path, 9, 200_003).unwrap();
        let (read, size) = sha256_file(&path).unwrap();
        assert_eq!(written, read);
        assert_eq!(size, 200_003);
        assert_eq!(write_random(&path, 9, 200_003).unwrap(), written);
        assert_eq!(random_sha256(9, 200_003), written);
        std::fs::remove_dir_all(&directory).unwrap();
    }
}
