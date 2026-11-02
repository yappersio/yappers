//! Public-data shape fixtures; zero signatures deliberately convey no authority.

use super::*;
use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::encode_canonical_body,
    governance::GovernanceRefs,
    hub_card::{HubCard, HubCardUnsigned},
    ids::{AccountId, DeviceId, IrohEndpointId},
    mailbox::{
        authority::{AuthorityLocator, AuthorityRoute},
        ids::{GrantId, StoreId},
        records::RecoveryMetadata,
        request::{RequestBootstrap, RequestEntry},
        service::StoreIntroduction,
        sync_types::MailboxSyncState,
        ticket::DeviceCertificate,
    },
    manifest::{ActiveDeviceEntry, ActiveDevices},
    manifest::{DeviceManifest, ManifestIdBody, derive_manifest_id},
    wire::{Ed25519PublicKey, Ed25519Signature, WireVersion, X25519PublicKey},
};

pub(super) fn page(index: u32, last: bool) -> GovernancePageBytes {
    CanonicalBytes::from_value(&GovernancePage {
        index,
        operations: BoundedVec::new(vec![]).unwrap(),
        last,
        ext: Default::default(),
    })
    .unwrap()
}

fn certificate() -> CanonicalBytes<DeviceCertificate, 262> {
    CanonicalBytes::from_value(&DeviceCertificate {
        device_id: DeviceId::from_bytes([1; 32]),
        device_generation: 1,
        signing_key: [2; 32],
        encryption_key: [3; 32],
        pending: false,
        authorization_id: [4; 32],
        root_signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    })
    .unwrap()
}

pub(super) fn recovery(summary: GovernanceSummary) -> RecoveryStart {
    let store_id = StoreId::from_bytes([1; 16]);
    let introduction = StoreIntroduction {
        store_id,
        endpoint: [2; 32],
        service_key: [3; 32],
        relay_hint: BoundedBytes::new(vec![]).unwrap(),
        expires_at: 9000,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    let route = AuthorityRoute {
        store: CanonicalBytes::from_value(&introduction).unwrap(),
        record_id: [4; 32],
        read_grant: GrantId::from_bytes([5; 16]),
        read_seed: [6; 32],
        ext: Default::default(),
    };
    let authority = AuthorityLocator {
        manifest_id: [7; 32],
        revision: 1,
        plaintext_hash: [8; 32],
        seal_key: [9; 32],
        routes: BoundedVec::new(vec![CanonicalBytes::from_value(&route).unwrap()]).unwrap(),
        ext: Default::default(),
    };
    let bootstrap = RequestBootstrap {
        epoch: 1,
        request_key: [1; 32],
        copy_key: [2; 32],
        entries: BoundedVec::new(vec![
            CanonicalBytes::from_value(&RequestEntry {
                store_id,
                entry_id: [3; 16],
                ext: Default::default(),
            })
            .unwrap(),
        ])
        .unwrap(),
        invitation_token: [4; 32],
        authority_access_hash: [5; 32],
        root_signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    let mailbox = MailboxSyncState {
        account: AccountId::from_bytes([1; 32]),
        publisher_revision: 1,
        mrs: [2; 32],
        epoch: 1,
        authority_epoch: 1,
        request_epoch: 1,
        retained: BoundedVec::new(vec![]).unwrap(),
        rosters: BoundedVec::new(vec![]).unwrap(),
        certificates: BoundedVec::new(vec![]).unwrap(),
        grants: BoundedVec::new(vec![]).unwrap(),
        received: BoundedVec::new(vec![]).unwrap(),
        own_authority: CanonicalBytes::from_value(&authority).unwrap(),
        root_bootstrap: CanonicalBytes::from_value(&bootstrap).unwrap(),
        ext: Default::default(),
    };
    let metadata = RecoveryMetadata {
        mailbox: CanonicalBytes::from_value(&mailbox).unwrap(),
        manifest: BoundedBytes::new(vec![]).unwrap(),
        governance_heads: BoundedVec::new(vec![]).unwrap(),
        contacts: BoundedVec::new(vec![]).unwrap(),
        retired: BoundedVec::new(vec![]).unwrap(),
        ext: Default::default(),
    };
    RecoveryStart {
        metadata: BoundedBytes::new(encode_canonical_body(&metadata).unwrap()).unwrap(),
        governance_pages: summary.pages,
        governance_bytes: summary.bytes,
        governance_digest: summary.digest,
        publisher: certificate(),
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    }
}

pub(super) fn authority(summary: GovernanceSummary) -> AccountAuthorityStart {
    let device = ActiveDeviceEntry {
        device_id: DeviceId::from_bytes([1; 32]),
        device_generation: 1,
        signing_public_key: Ed25519PublicKey::from_bytes([2; 32]),
        encryption_public_key: X25519PublicKey::from_bytes([3; 32]),
        iroh_endpoint_id: IrohEndpointId::from_bytes([4; 32]),
    };
    let body = ManifestIdBody {
        version: WireVersion::new(),
        account_id: AccountId::from_bytes([5; 32]),
        generation: 1,
        governance_heads: GovernanceRefs::new(vec![]).unwrap(),
        active_devices: ActiveDevices::new(vec![device.clone()]).unwrap(),
        ext: Default::default(),
    };
    let manifest = DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&body).unwrap(),
        id_body: body,
    };
    let card = HubCard {
        version: WireVersion::new(),
        unsigned: HubCardUnsigned {
            version: WireVersion::new(),
            account_id: manifest.id_body.account_id,
            rotation_epoch: 1,
            signer_device_id: device.device_id,
            signer_device_generation: 1,
            signer_public_key: device.signing_public_key,
            iroh_endpoint_id: device.iroh_endpoint_id,
            route: None,
            manifest_id: manifest.manifest_id,
            manifest_generation: 1,
            inline_manifest_proof: None,
            ext: Default::default(),
        },
        device_signature: Ed25519Signature::from_bytes([0; 64]),
    };
    AccountAuthorityStart {
        account: manifest.id_body.account_id,
        manifest: BoundedBytes::new(encode_canonical_body(&manifest).unwrap()).unwrap(),
        card: BoundedBytes::new(encode_canonical_body(&card).unwrap()).unwrap(),
        publisher: certificate(),
        revision: 1,
        governance_pages: summary.pages,
        governance_bytes: summary.bytes,
        governance_digest: summary.digest,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    }
}
