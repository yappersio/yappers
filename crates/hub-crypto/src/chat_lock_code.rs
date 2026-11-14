//! #173: the chat-lock secret code's salted Argon2id hash. The code is a local second door to the
//! Locked chats view, never a key: only a 16-byte salt and the 32-byte hash are stored, and the
//! same Argon2id parameters as the short-code record root keep the hash expensive to guess.

use argon2::{Algorithm, Argon2, Block, Params, Version};
use thiserror::Error;

/// The parameters the short-code record root uses, so a hash costs the same work.
const CHAT_LOCK_CODE_MEMORY_KIB: u32 = 32 * 1024;
/// See [`CHAT_LOCK_CODE_MEMORY_KIB`].
const CHAT_LOCK_CODE_PASSES: u32 = 3;

#[derive(Debug, Error)]
pub enum ChatLockCodeError {
    #[error("the chat-lock code hash work area is unavailable")]
    Unavailable,
}

/// The Argon2id hash of `code` (UTF-8, already NFC-normalised by the caller) with `salt`.
pub fn hash_chat_lock_code(code: &[u8], salt: &[u8; 16]) -> Result<[u8; 32], ChatLockCodeError> {
    let params = Params::new(
        CHAT_LOCK_CODE_MEMORY_KIB,
        CHAT_LOCK_CODE_PASSES,
        1,
        Some(32),
    )
    .map_err(|_| ChatLockCodeError::Unavailable)?;
    let block_count = params.block_count();
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut blocks = Vec::new();
    blocks
        .try_reserve_exact(block_count)
        .map_err(|_| ChatLockCodeError::Unavailable)?;
    blocks.resize(block_count, Block::default());
    let mut output = [0_u8; 32];
    argon
        .hash_password_into_with_memory(code, salt, &mut output, blocks.as_mut_slice())
        .map_err(|_| ChatLockCodeError::Unavailable)?;
    Ok(output)
}

/// Whether `code` hashes to `expected` under `salt`, comparing without an early exit.
pub fn verify_chat_lock_code(
    code: &[u8],
    salt: &[u8; 16],
    expected: &[u8; 32],
) -> Result<bool, ChatLockCodeError> {
    let actual = hash_chat_lock_code(code, salt)?;
    let mut difference = 0_u8;
    for (left, right) in actual.iter().zip(expected.iter()) {
        difference |= left ^ right;
    }
    Ok(difference == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_hashes_deterministically_and_only_its_own_salt_matches() {
        let salt = [7_u8; 16];
        let first = hash_chat_lock_code("kilit-1234".as_bytes(), &salt).unwrap();
        let second = hash_chat_lock_code("kilit-1234".as_bytes(), &salt).unwrap();
        assert_eq!(first, second);
        assert!(verify_chat_lock_code("kilit-1234".as_bytes(), &salt, &first).unwrap());
        assert!(!verify_chat_lock_code("kilit-1235".as_bytes(), &salt, &first).unwrap());
        assert!(!verify_chat_lock_code("kilit-1234".as_bytes(), &[8_u8; 16], &first).unwrap());
    }
}
