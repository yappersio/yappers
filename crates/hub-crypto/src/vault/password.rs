use argon2::{Algorithm, Argon2, Block, Params, Version};
use secrecy::ExposeSecret;
use zeroize::Zeroizing;

use super::{PasswordKdfParamsV1, VaultError, VaultPassword};

pub(super) fn derive_key(
    password: &VaultPassword,
    params: PasswordKdfParamsV1,
    salt: &[u8; 16],
) -> Result<Zeroizing<[u8; 32]>, VaultError> {
    params.validate_bounded()?;
    let argon_params = Params::new(
        params.memory_kib,
        params.iterations,
        params.parallelism,
        Some(32),
    )
    .map_err(|_| VaultError::InvalidRecord)?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, argon_params.clone());
    let mut blocks = Vec::new();
    blocks
        .try_reserve_exact(argon_params.block_count())
        .map_err(|_| VaultError::KdfFailed)?;
    blocks.resize(argon_params.block_count(), Block::default());
    let mut memory = Zeroizing::new(blocks);
    let mut output = Zeroizing::new([0_u8; 32]);
    argon
        .hash_password_into_with_memory(
            password.0.expose_secret().as_bytes(),
            salt,
            &mut output[..],
            memory.as_mut_slice(),
        )
        .map_err(|_| VaultError::KdfFailed)?;
    Ok(output)
}
