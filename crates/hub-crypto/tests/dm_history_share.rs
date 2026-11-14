//! #182: signing and verification of one DM-history share grant.

use hub_core::{
    dm_history_share::{DmHistoryShareGrantUnsigned, SignedDmHistoryShareGrant},
    ids::{AccountId, DeviceId},
    limits::DM_HISTORY_SHARE_GRANT_LIFETIME_MS,
    wire::{Ed25519PublicKey, WireVersion},
};
use hub_crypto::{
    CryptoError, DeviceKeyBundle, EntropyError, EntropySource,
    verify_dm_history_share_grant_signature,
};

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        Ok(())
    }
}

const UNTIL_MS: u64 = 1_700_000_000_000;

fn unsigned(device: &DeviceKeyBundle) -> DmHistoryShareGrantUnsigned {
    DmHistoryShareGrantUnsigned {
        version: WireVersion::new(),
        grant_id: [0x11; 16],
        owner_account_id: AccountId::from_bytes([0x22; 32]),
        signer_device_id: device.device_id(),
        signer_device_generation: device.generation(),
        requester_account_id: AccountId::from_bytes([0x33; 32]),
        requester_device_id: DeviceId::from_bytes([0x55; 32]),
        requester_device_generation: 7,
        since_ms: UNTIL_MS - 30 * 86_400_000,
        until_ms: UNTIL_MS,
        issued_at_ms: UNTIL_MS,
        expires_at_ms: UNTIL_MS + DM_HISTORY_SHARE_GRANT_LIFETIME_MS,
        ext: Default::default(),
    }
}

#[test]
fn a_grant_signs_and_verifies_with_its_device_key() {
    let device = DeviceKeyBundle::generate(3, &mut PatternEntropy(0x5a)).unwrap();
    let signed = device
        .sign_dm_history_share_grant(unsigned(&device))
        .unwrap();
    verify_dm_history_share_grant_signature(device.signing_key().public_key(), &signed).unwrap();
}

#[test]
fn a_changed_grant_or_signature_is_refused() {
    let device = DeviceKeyBundle::generate(3, &mut PatternEntropy(0x5a)).unwrap();
    let signed = device
        .sign_dm_history_share_grant(unsigned(&device))
        .unwrap();

    let mut altered: SignedDmHistoryShareGrant = signed.clone();
    altered.unsigned.until_ms -= 1;
    assert!(
        verify_dm_history_share_grant_signature(device.signing_key().public_key(), &altered)
            .is_err()
    );

    let mut forged = signed;
    forged.device_signature = hub_core::wire::Ed25519Signature::from_bytes([0; 64]);
    assert!(
        verify_dm_history_share_grant_signature(device.signing_key().public_key(), &forged)
            .is_err()
    );
}

#[test]
fn a_signer_naming_another_device_is_refused() {
    let device = DeviceKeyBundle::generate(3, &mut PatternEntropy(0x5a)).unwrap();
    let other = DeviceKeyBundle::generate(3, &mut PatternEntropy(0x6b)).unwrap();
    let mut value = unsigned(&device);
    value.signer_device_id = other.device_id();
    assert_eq!(
        device.sign_dm_history_share_grant(value),
        Err(CryptoError::SigningIdentityMismatch)
    );
}

#[test]
fn a_grant_with_another_key_does_not_verify() {
    let device = DeviceKeyBundle::generate(3, &mut PatternEntropy(0x5a)).unwrap();
    let other = DeviceKeyBundle::generate(3, &mut PatternEntropy(0x6b)).unwrap();
    let signed = device
        .sign_dm_history_share_grant(unsigned(&device))
        .unwrap();
    assert!(
        verify_dm_history_share_grant_signature(
            Ed25519PublicKey::from_bytes(*other.signing_key().public_key().as_bytes()),
            &signed
        )
        .is_err()
    );
}
