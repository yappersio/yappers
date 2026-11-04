//! Small understood recovery and compact authority fixtures.
#![allow(clippy::unwrap_used)]

use super::*;
use crate::{DeviceKeyBundle, RootSigningKey};
use hub_core::bounded::BoundedBytes;
use hub_core::bounded::BoundedVec;
use hub_core::codec::CanonicalBytes;
use hub_core::codec::encode_canonical_body;
use hub_core::hub_card::HubCardUnsigned;
use hub_core::ids::IrohEndpointId;
use hub_core::mailbox::authority::AccountAuthorityStart;
use hub_core::mailbox::records::RecordHead;
use hub_core::mailbox::records::RecordKind;
use hub_core::mailbox::records::RecoveryMetadata;
use hub_core::mailbox::records::RecoveryStart;
use hub_core::mailbox::sync_types::MailboxSyncState;
use hub_core::manifest::DeviceManifest;
use hub_core::wire::Ed25519Signature;
use hub_core::wire::WireVersion;

pub(super) fn head() -> RecordHead {
    let slot = MailboxSigningKey::from_seed([0x55; 32].into());
    RecordHead {
        kind: RecordKind::RECOVERY,
        revision: 16384,
        record_id: [0x23; 32],
        page_count: 1,
        total_bytes: 200,
        digest: [0x24; 32],
        plaintext_hash: [0x25; 32],
        publisher_slot: slot_id(
            slot.public_key(),
            hub_core::mailbox::ids::StoreId::from_bytes([0x11; 16]),
        )
        .unwrap(),
        expected_current: Some([0x26; 32]),
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: postcard::from_bytes(&[3, 2, 1, 3]).unwrap(),
    }
}

pub(super) fn recovery() -> (RootSigningKey, DeviceKeyBundle, RecoveryStart) {
    let (root, device, certificate, _) = verification_tests::fixture();
    let (request, current, _) = contact_tests::fixture();
    let mailbox = MailboxSyncState {
        account: root.account_id(),
        publisher_revision: 1,
        mrs: [0x29; 32],
        epoch: 1,
        authority_epoch: 1,
        request_epoch: 1,
        retained: BoundedVec::new(vec![]).unwrap(),
        rosters: BoundedVec::new(vec![]).unwrap(),
        certificates: BoundedVec::new(vec![CanonicalBytes::from_value(&certificate).unwrap()])
            .unwrap(),
        grants: BoundedVec::new(vec![]).unwrap(),
        received: BoundedVec::new(vec![]).unwrap(),
        own_authority: request.mailbox().unwrap().authority.clone(),
        root_bootstrap: request.mailbox().unwrap().sender_bootstrap.clone(),
        ext: Default::default(),
    };
    let metadata = RecoveryMetadata {
        mailbox: CanonicalBytes::from_value(&mailbox).unwrap(),
        manifest: BoundedBytes::new(encode_canonical_body(&current).unwrap()).unwrap(),
        governance_heads: BoundedVec::new(vec![]).unwrap(),
        contacts: BoundedVec::new(vec![]).unwrap(),
        retired: BoundedVec::new(vec![]).unwrap(),
        ext: postcard::from_bytes(&[3, 2, 1, 2]).unwrap(),
    };
    let start = RecoveryStart {
        metadata: BoundedBytes::new(encode_canonical_body(&metadata).unwrap()).unwrap(),
        governance_pages: 129,
        governance_bytes: 16384,
        governance_digest: [0x27; 32],
        publisher: CanonicalBytes::from_value(&certificate).unwrap(),
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: postcard::from_bytes(&[3, 2, 1, 1]).unwrap(),
    };
    (root, device, start)
}

pub(super) fn authority() -> (RootSigningKey, DeviceKeyBundle, AccountAuthorityStart) {
    let (root, device, certificate, _) = verification_tests::fixture();
    let (_, current, _) = contact_tests::fixture();
    let card = device.sign_hub_card(card(&device, &current)).unwrap();
    let start = AccountAuthorityStart {
        account: root.account_id(),
        manifest: BoundedBytes::new(encode_canonical_body(&current).unwrap()).unwrap(),
        card: BoundedBytes::new(encode_canonical_body(&card).unwrap()).unwrap(),
        publisher: CanonicalBytes::from_value(&certificate).unwrap(),
        revision: 16384,
        governance_pages: 129,
        governance_bytes: 16384,
        governance_digest: [0x28; 32],
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: postcard::from_bytes(&[3, 2, 1, 1]).unwrap(),
    };
    (root, device, start)
}

fn card(device: &DeviceKeyBundle, current: &DeviceManifest) -> HubCardUnsigned {
    HubCardUnsigned {
        version: WireVersion::new(),
        account_id: current.id_body.account_id,
        rotation_epoch: 1,
        signer_device_id: device.device_id(),
        signer_device_generation: device.generation(),
        signer_public_key: device.signing_key().public_key(),
        iroh_endpoint_id: IrohEndpointId::from_bytes([11; 32]),
        route: None,
        manifest_id: current.manifest_id,
        manifest_generation: 1,
        inline_manifest_proof: None,
        ext: Default::default(),
    }
}
