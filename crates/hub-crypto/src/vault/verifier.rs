//! A password verifier (test round 1, T44: the duress password). It proves
//! that a password is the one it was made from and holds nothing else: no key
//! and no secret it could open. It is derived with Argon2id at the vault's
//! current parameters, so checking it costs what opening a password-sealed
//! vault costs, and a caller that checks both on every entry takes the same
//! time whichever of the two passwords was entered.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::EntropySource;

use super::{PasswordKdfParams, VaultError, VaultPassword, password};

const MAGIC: &[u8; 8] = b"HUBPWV1\0";
const VERSION: u16 = 1;
const DIGEST_CONTEXT: &str = "iroh-hub 2026-09-30 password verifier v1";
/// The longest encoded verifier.
pub const MAX_PASSWORD_VERIFIER_BYTES: usize = 128;

#[derive(Clone, PartialEq, Eq)]
pub struct PasswordVerifier {
    params: PasswordKdfParams,
    salt: [u8; 16],
    digest: [u8; 32],
}

#[derive(Serialize, Deserialize)]
struct PasswordVerifierWire {
    version: u16,
    params: PasswordKdfParams,
    salt: [u8; 16],
    digest: [u8; 32],
}

impl PasswordVerifier {
    /// A verifier of `password` under a fresh salt.
    pub fn derive(
        password: &VaultPassword,
        entropy: &mut impl EntropySource,
    ) -> Result<Self, VaultError> {
        let mut salt = [0_u8; 16];
        entropy.fill(&mut salt)?;
        let params = PasswordKdfParams::CURRENT;
        let hash = digest(password, params, &salt)?;
        Ok(Self {
            params,
            salt,
            digest: *hash.as_bytes(),
        })
    }

    /// Whether `password` is the one this verifier was made from. The digests
    /// are compared in constant time.
    pub fn matches(&self, password: &VaultPassword) -> Result<bool, VaultError> {
        let actual = digest(password, self.params, &self.salt)?;
        Ok(actual == blake3::Hash::from_bytes(self.digest))
    }

    pub fn encode(&self) -> Result<Vec<u8>, VaultError> {
        let wire = PasswordVerifierWire {
            version: VERSION,
            params: self.params,
            salt: self.salt,
            digest: self.digest,
        };
        let body = postcard::to_allocvec(&wire).map_err(|_| VaultError::InvalidRecord)?;
        let mut encoded = Vec::with_capacity(MAGIC.len() + body.len());
        encoded.extend_from_slice(MAGIC);
        encoded.extend_from_slice(&body);
        if encoded.len() > MAX_PASSWORD_VERIFIER_BYTES {
            return Err(VaultError::RecordTooLarge);
        }
        Ok(encoded)
    }

    pub fn decode(encoded: &[u8]) -> Result<Self, VaultError> {
        if encoded.len() > MAX_PASSWORD_VERIFIER_BYTES || !encoded.starts_with(MAGIC) {
            return Err(VaultError::InvalidRecord);
        }
        let body = &encoded[MAGIC.len()..];
        let (wire, trailing) = postcard::take_from_bytes::<PasswordVerifierWire>(body)
            .map_err(|_| VaultError::InvalidRecord)?;
        if !trailing.is_empty() || wire.version != VERSION {
            return Err(VaultError::InvalidRecord);
        }
        let canonical = postcard::to_allocvec(&wire).map_err(|_| VaultError::InvalidRecord)?;
        if canonical != body {
            return Err(VaultError::InvalidRecord);
        }
        wire.params.validate_bounded()?;
        Ok(Self {
            params: wire.params,
            salt: wire.salt,
            digest: wire.digest,
        })
    }
}

impl fmt::Debug for PasswordVerifier {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PasswordVerifier([REDACTED])")
    }
}

/// The Argon2id output is itself a key-equivalent, so only a one-way,
/// domain-separated digest of it is kept.
fn digest(
    password: &VaultPassword,
    params: PasswordKdfParams,
    salt: &[u8; 16],
) -> Result<blake3::Hash, VaultError> {
    let key = password::derive_key(password, params, salt)?;
    Ok(blake3::Hash::from_bytes(blake3::derive_key(
        DIGEST_CONTEXT,
        &key[..],
    )))
}

#[cfg(test)]
mod tests {
    use crate::OsEntropy;

    use super::*;

    #[test]
    fn a_password_verifier_matches_only_its_own_password() {
        let duress = VaultPassword::new("duress words");
        let verifier = PasswordVerifier::derive(&duress, &mut OsEntropy).unwrap();
        assert_eq!(verifier.matches(&duress), Ok(true));
        let near = VaultPassword::new("duress word");
        assert_eq!(verifier.matches(&near), Ok(false));
        assert_eq!(verifier.matches(&VaultPassword::new("")), Ok(false));

        // A fresh salt: the same password never yields the same verifier.
        let again = PasswordVerifier::derive(&duress, &mut OsEntropy).unwrap();
        assert_ne!(verifier, again);
        assert_eq!(format!("{verifier:?}"), "PasswordVerifier([REDACTED])");
    }

    #[test]
    fn a_password_verifier_round_trips_and_refuses_altered_bytes() {
        let password = VaultPassword::new("round trip");
        let verifier = PasswordVerifier::derive(&password, &mut OsEntropy).unwrap();
        let encoded = verifier.encode().unwrap();
        assert!(encoded.len() <= MAX_PASSWORD_VERIFIER_BYTES);
        let decoded = PasswordVerifier::decode(&encoded).unwrap();
        assert_eq!(decoded, verifier);
        assert_eq!(decoded.matches(&password), Ok(true));

        let mut wrong_magic = encoded.clone();
        wrong_magic[0] ^= 1;
        assert_eq!(
            PasswordVerifier::decode(&wrong_magic),
            Err(VaultError::InvalidRecord)
        );
        let mut trailing = encoded.clone();
        trailing.push(0);
        assert_eq!(
            PasswordVerifier::decode(&trailing),
            Err(VaultError::InvalidRecord)
        );
        assert_eq!(
            PasswordVerifier::decode(&encoded[..encoded.len() - 1]),
            Err(VaultError::InvalidRecord)
        );
    }
}
