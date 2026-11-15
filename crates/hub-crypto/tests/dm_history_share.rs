//! #182: signing and verification of one DM-history share grant.

use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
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

const SIGNATURE_VECTORS: &str =
    include_str!("../../../testdata/wire/dm-history-share-grant-signature.txt");

fn vector(name: &str) -> Vec<u8> {
    let hex = SIGNATURE_VECTORS
        .lines()
        .find_map(|line| {
            line.strip_prefix(name)
                .and_then(|rest| rest.strip_prefix('='))
        })
        .unwrap_or_else(|| panic!("golden vector {name}"));
    (0..hex.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
        .collect()
}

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

fn signed_fixture() -> (DeviceKeyBundle, SignedDmHistoryShareGrant) {
    let device = DeviceKeyBundle::generate(3, &mut PatternEntropy(0x5a)).unwrap();
    let signed = device
        .sign_dm_history_share_grant(unsigned(&device))
        .unwrap();
    (device, signed)
}

#[test]
fn a_grant_signs_and_verifies_with_its_device_key() {
    let (device, signed) = signed_fixture();
    verify_dm_history_share_grant_signature(device.signing_key().public_key(), &signed).unwrap();
}

/// The device key, the signature and the signed body are pinned: they fix the domain string, the
/// transcript message type and the exact signed bytes.
#[test]
fn the_signed_grant_matches_its_golden_signature() {
    let (device, signed) = signed_fixture();
    assert_eq!(
        device.signing_key().public_key().as_bytes(),
        vector("device_public_key").as_slice()
    );
    assert_eq!(
        signed.device_signature.as_bytes(),
        vector("signature").as_slice()
    );
    assert_eq!(encode_canonical_body(&signed).unwrap(), vector("signed"));

    let public_key = Ed25519PublicKey::from_bytes(vector("device_public_key").try_into().unwrap());
    let golden: SignedDmHistoryShareGrant = decode_canonical_body(&vector("signed")).unwrap();
    assert_eq!(golden, signed);
    verify_dm_history_share_grant_signature(public_key, &golden).unwrap();
}

#[test]
#[ignore = "manual golden signature fixture regeneration"]
fn print_dm_history_share_grant_signature() {
    let (device, signed) = signed_fixture();
    let mut output = String::from(
        "# #182 DM-history-share grant signature: device key, signature, signed body.\n",
    );
    output.push_str("device_public_key=");
    output.push_str(&data_encoding::HEXLOWER.encode(device.signing_key().public_key().as_bytes()));
    output.push('\n');
    output.push_str("signature=");
    output.push_str(&data_encoding::HEXLOWER.encode(signed.device_signature.as_bytes()));
    output.push('\n');
    output.push_str("signed=");
    output.push_str(&data_encoding::HEXLOWER.encode(&encode_canonical_body(&signed).unwrap()));
    output.push('\n');
    if let Some(path) = std::env::var_os("HUB_GOLDEN_OUTPUT") {
        std::fs::write(path, output).unwrap();
    } else {
        print!("{output}");
    }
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
