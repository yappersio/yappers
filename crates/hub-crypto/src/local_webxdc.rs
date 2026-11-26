//! Device-local sealing for a mini app's storage (note 33, S2). The row is a
//! whole instance's `localStorage` map under one key derived from the device's
//! encryption secret, so it is unlinkable across accounts and instances and
//! opens only on the device that wrote it.

use std::fmt;

use hub_core::ids::{AccountId, DeviceId};
use zeroize::Zeroizing;

use crate::{
    DeviceKeyBundle, EntropySource,
    provider::{open_payload, seal_payload},
};

const STORAGE_KEY_DOMAIN: &str = "hub.webxdc.storage-key.v1";
const ADDRESS_KEY_DOMAIN: &str = "hub.webxdc.address-key.v1";
const STORAGE_ROW_DOMAIN: &[u8] = b"hub.webxdc.storage-row.v1";
const NONCE_BYTES: usize = 24;
const TAG_BYTES: usize = hub_core::limits::PAYLOAD_AEAD_TAG_BYTES;

/// The largest plaintext a mini app row may carry. The host enforces a 5 MB
/// key-and-value quota in memory; this envelope adds room for JSON escaping and
/// the map's own punctuation.
pub const MAX_WEBXDC_STORAGE_PLAINTEXT_BYTES: usize = 6 * 1024 * 1024;
/// A sealed row carries its nonce and its authentication tag after the plaintext.
pub const MAX_SEALED_WEBXDC_STORAGE_BYTES: usize =
    MAX_WEBXDC_STORAGE_PLAINTEXT_BYTES + NONCE_BYTES + TAG_BYTES;
/// The opaque instance handle's longest UTF-8 byte length.
pub const MAX_WEBXDC_INSTANCE_BYTES: usize = 64;

/// The key an instance's storage row is sealed with, derived from the local
/// device's encryption secret. It never leaves memory and is never stored.
pub struct WebxdcStorageKey(Zeroizing<[u8; 32]>);

impl Clone for WebxdcStorageKey {
    fn clone(&self) -> Self {
        Self(Zeroizing::new(*self.0))
    }
}

impl fmt::Debug for WebxdcStorageKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("WebxdcStorageKey([REDACTED])")
    }
}

impl WebxdcStorageKey {
    /// The key for `device`'s mini app storage. The device's encryption secret
    /// is the only input, so the row is device-bound.
    #[must_use]
    pub fn for_device(device: &DeviceKeyBundle) -> Self {
        let secret = device.encryption_key().recipient_secret().secret_bytes();
        Self(Zeroizing::new(blake3::derive_key(
            STORAGE_KEY_DOMAIN,
            &secret[..],
        )))
    }

    /// Seal one instance's storage plaintext under a fresh nonce. The row is
    /// bound to the account and the instance name in its associated data.
    pub fn seal(
        &self,
        account: AccountId,
        instance: &str,
        plaintext: &[u8],
        entropy: &mut impl EntropySource,
    ) -> Result<Vec<u8>, WebxdcStorageError> {
        if plaintext.len() > MAX_WEBXDC_STORAGE_PLAINTEXT_BYTES {
            return Err(WebxdcStorageError::MessageTooLarge);
        }
        let aad = storage_aad(account, instance)?;
        let mut nonce = [0_u8; NONCE_BYTES];
        entropy
            .fill(&mut nonce)
            .map_err(|_| WebxdcStorageError::EntropyUnavailable)?;
        let ciphertext = seal_payload(&self.0, &nonce, plaintext, &aad)
            .map_err(|_| WebxdcStorageError::SealFailed)?;
        let mut sealed = Vec::with_capacity(NONCE_BYTES + ciphertext.len());
        sealed.extend_from_slice(&nonce);
        sealed.extend_from_slice(&ciphertext);
        Ok(sealed)
    }

    /// Open one instance's storage row. A row sealed for another account,
    /// another instance or another device does not authenticate.
    pub fn open(
        &self,
        account: AccountId,
        instance: &str,
        sealed: &[u8],
    ) -> Result<Vec<u8>, WebxdcStorageError> {
        if sealed.len() < NONCE_BYTES + TAG_BYTES || sealed.len() > MAX_SEALED_WEBXDC_STORAGE_BYTES
        {
            return Err(WebxdcStorageError::InvalidEncoding);
        }
        let aad = storage_aad(account, instance)?;
        let (nonce, ciphertext) = sealed.split_at(NONCE_BYTES);
        let nonce: [u8; NONCE_BYTES] = nonce
            .try_into()
            .map_err(|_| WebxdcStorageError::InvalidEncoding)?;
        open_payload(&self.0, &nonce, ciphertext, &aad).map_err(|_| WebxdcStorageError::OpenFailed)
    }
}

/// The address key every member of one instance derives from the instance's
/// random 32-byte salt. S3 stores the salt in the instance record; S2 takes it
/// as a parameter. The same account has the same address on every member's
/// device, and two instances with different salts are unlinkable.
pub struct WebxdcAddressKey(Zeroizing<[u8; 32]>);

impl fmt::Debug for WebxdcAddressKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("WebxdcAddressKey([REDACTED])")
    }
}

impl Clone for WebxdcAddressKey {
    fn clone(&self) -> Self {
        Self(Zeroizing::new(*self.0))
    }
}

impl WebxdcAddressKey {
    /// Derive the instance's address key from the salt every member holds.
    #[must_use]
    pub fn for_instance_salt(salt: &[u8; 32]) -> Self {
        Self(Zeroizing::new(blake3::derive_key(
            ADDRESS_KEY_DOMAIN,
            &salt[..],
        )))
    }

    /// `addr(instance, account)`: a keyed BLAKE3 digest of the account id.
    #[must_use]
    pub fn account_addr(&self, account: AccountId) -> String {
        self.digest(account.as_bytes())
    }

    /// The same keyed digest over the device id.
    #[must_use]
    pub fn device_addr(&self, device: DeviceId) -> String {
        self.digest(device.as_bytes())
    }

    fn digest(&self, bytes: &[u8]) -> String {
        let mut hasher = blake3::Hasher::new_keyed(&self.0);
        hasher.update(bytes);
        data_encoding::HEXLOWER.encode(hasher.finalize().as_bytes())
    }
}

fn storage_aad(account: AccountId, instance: &str) -> Result<Vec<u8>, WebxdcStorageError> {
    validate_instance(instance)?;
    let mut aad = Vec::with_capacity(STORAGE_ROW_DOMAIN.len() + 33 + instance.len());
    aad.extend_from_slice(STORAGE_ROW_DOMAIN);
    aad.extend_from_slice(account.as_bytes());
    aad.push(instance.len() as u8);
    aad.extend_from_slice(instance.as_bytes());
    Ok(aad)
}

fn validate_instance(instance: &str) -> Result<(), WebxdcStorageError> {
    if instance.is_empty() || instance.len() > MAX_WEBXDC_INSTANCE_BYTES {
        return Err(WebxdcStorageError::InvalidBinding);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum WebxdcStorageError {
    #[error("mini app storage binding is invalid")]
    InvalidBinding,
    #[error("mini app storage exceeds its byte limit")]
    MessageTooLarge,
    #[error("operating-system entropy is unavailable")]
    EntropyUnavailable,
    #[error("mini app storage sealing failed")]
    SealFailed,
    #[error("mini app storage authentication failed")]
    OpenFailed,
    #[error("sealed mini app storage encoding is invalid")]
    InvalidEncoding,
}

/// A Yapps host key (contract 4.1, `host_key`): the X25519 key pair requests to an instance's
/// host are sealed to. The pinning account's device generates it fresh for a ledger or host
/// pin and keeps the secret sealed in its own store; the authority's other devices receive it
/// in an `APP_HOST_KEY` record.
pub struct AppHostSecret {
    public: [u8; 32],
    secret: Zeroizing<[u8; 32]>,
}

impl fmt::Debug for AppHostSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("AppHostSecret([REDACTED])")
    }
}

impl AppHostSecret {
    /// A fresh key pair from `entropy`.
    pub fn generate(entropy: &mut impl EntropySource) -> Result<Self, crate::CryptoError> {
        let mut ikm = Zeroizing::new([0_u8; 32]);
        entropy.fill(&mut ikm[..])?;
        let (public, secret) = crate::provider::x25519_keypair_from_ikm(&ikm);
        Ok(Self { public, secret })
    }

    /// The key pair whose public key is `public` and secret `secret`, as stored.
    #[must_use]
    pub fn from_parts(public: [u8; 32], secret: [u8; 32]) -> Self {
        Self {
            public,
            secret: Zeroizing::new(secret),
        }
    }

    /// The public key a pin names.
    #[must_use]
    pub const fn public_key(&self) -> [u8; 32] {
        self.public
    }

    /// The secret, for sealing at rest or wrapping for another device of the authority.
    #[must_use]
    pub fn secret_bytes(&self) -> &[u8; 32] {
        &self.secret
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Entropy(u8);

    impl EntropySource for Entropy {
        fn fill(&mut self, bytes: &mut [u8]) -> Result<(), crate::EntropyError> {
            bytes.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }

    fn test_device(seed: u8) -> DeviceKeyBundle {
        DeviceKeyBundle::generate(1, &mut Entropy(seed)).unwrap()
    }

    #[test]
    fn a_row_round_trips_only_for_its_account_and_instance() {
        let device = test_device(1);
        let key = WebxdcStorageKey::for_device(&device);
        let account = AccountId::from_bytes([7; 32]);
        let sealed = key
            .seal(account, "instance-one", b"{\"a\":\"b\"}", &mut Entropy(2))
            .unwrap();
        assert_eq!(
            key.open(account, "instance-one", &sealed).unwrap(),
            b"{\"a\":\"b\"}"
        );
        assert_eq!(
            key.open(AccountId::from_bytes([8; 32]), "instance-one", &sealed),
            Err(WebxdcStorageError::OpenFailed)
        );
        assert_eq!(
            key.open(account, "instance-two", &sealed),
            Err(WebxdcStorageError::OpenFailed)
        );
        assert_eq!(
            WebxdcStorageKey::for_device(&test_device(3)).open(account, "instance-one", &sealed),
            Err(WebxdcStorageError::OpenFailed)
        );
    }

    #[test]
    fn a_tampered_or_truncated_row_is_refused() {
        let key = WebxdcStorageKey::for_device(&test_device(4));
        let account = AccountId::from_bytes([7; 32]);
        let mut sealed = key
            .seal(account, "instance", b"value", &mut Entropy(5))
            .unwrap();
        let last = sealed.len() - 1;
        sealed[last] ^= 0x80;
        assert_eq!(
            key.open(account, "instance", &sealed),
            Err(WebxdcStorageError::OpenFailed)
        );
        assert_eq!(
            key.open(account, "instance", &sealed[..NONCE_BYTES + TAG_BYTES - 1]),
            Err(WebxdcStorageError::InvalidEncoding)
        );
    }

    #[test]
    fn an_oversized_plaintext_is_refused_before_sealing() {
        let key = WebxdcStorageKey::for_device(&test_device(6));
        let account = AccountId::from_bytes([7; 32]);
        let oversized = vec![0_u8; MAX_WEBXDC_STORAGE_PLAINTEXT_BYTES + 1];
        assert_eq!(
            key.seal(account, "instance", &oversized, &mut Entropy(7)),
            Err(WebxdcStorageError::MessageTooLarge)
        );
    }

    #[test]
    fn instance_names_are_bounded() {
        let key = WebxdcStorageKey::for_device(&test_device(8));
        let account = AccountId::from_bytes([7; 32]);
        assert_eq!(
            key.seal(account, "", b"x", &mut Entropy(9)),
            Err(WebxdcStorageError::InvalidBinding)
        );
        let long = "a".repeat(MAX_WEBXDC_INSTANCE_BYTES + 1);
        assert_eq!(
            key.seal(account, &long, b"x", &mut Entropy(9)),
            Err(WebxdcStorageError::InvalidBinding)
        );
    }

    #[test]
    fn the_same_account_gets_the_same_address_on_every_device() {
        // The address key has no device input: two devices that hold the same
        // instance salt compute the same account address.
        let salt = [0x11; 32];
        let one = WebxdcAddressKey::for_instance_salt(&salt);
        let two = WebxdcAddressKey::for_instance_salt(&salt);
        let account = AccountId::from_bytes([7; 32]);
        assert_eq!(one.account_addr(account), two.account_addr(account));
        assert_eq!(one.account_addr(account).len(), 64);
        assert!(
            one.account_addr(account)
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
        );
        assert_ne!(
            one.account_addr(account),
            one.account_addr(AccountId::from_bytes([8; 32]))
        );
        let device_one = DeviceId::from_bytes([0x21; 32]);
        let device_two = DeviceId::from_bytes([0x22; 32]);
        assert_ne!(one.device_addr(device_one), one.device_addr(device_two));
        assert_ne!(
            one.device_addr(device_one),
            data_encoding::HEXLOWER.encode(device_one.as_bytes()),
            "the page must never see the raw device id"
        );
    }

    #[test]
    fn two_instances_with_different_salts_are_unlinkable() {
        let account = AccountId::from_bytes([7; 32]);
        let one = WebxdcAddressKey::for_instance_salt(&[0x11; 32]);
        let two = WebxdcAddressKey::for_instance_salt(&[0x12; 32]);
        assert_ne!(one.account_addr(account), two.account_addr(account));
        let device = DeviceId::from_bytes([0x21; 32]);
        assert_ne!(one.device_addr(device), two.device_addr(device));
    }
}
