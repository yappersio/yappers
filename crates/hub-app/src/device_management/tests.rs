use hub_core::{
    bounded::BoundedBytes,
    codec::{decode_canonical_body, encode_canonical_body},
    document::RelationshipDocumentIdBody,
    governance::{DeviceAuthorizedPayload, DeviceRevokedWithLanesPayload, GovernanceRefs},
    ids::{FriendRequestId, IrohEndpointId},
    manifest::{DirectAddresses, RelayUrls, TransportBindingUnsigned},
    relationship::{
        RelationshipCausalParents, RelationshipContactRequested, RelationshipEventIdBody,
        RelationshipEventUnsigned, derive_relationship_event_id,
    },
    relationship_publication::{RelationshipDocumentRecord, RelationshipDocumentRecordKind},
    relationship_smt::RelationshipLaneFreezeOpening,
    room_cutoff::RoomLaneMap,
    wire::{GovernanceActionKind, RelationshipEventKind, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource, VaultPassword, VaultRecordKind};
use hub_store::{RelationshipDocumentDescriptor, Store, VaultKey};
use hub_viewbase::{
    ExternalContactEvidenceCatalog, ManifestCatalog, RelationshipDocument, RelationshipLaneInput,
    RelationshipLaneQuarantine, RelationshipLaneSelector, reduce_relationship_lane,
    validate_complete_governance,
};

use super::*;
use crate::{AccountInitializationOutcome, InitialVaultProtector, StateInvalidationScope};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

#[test]
fn lists_and_revokes_active_device_at_validated_empty_head() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("device-management-test");
    let AccountInitializationOutcome::Ready(initialized) = app
        .import_account(MNEMONIC, InitialVaultProtector::Password(&password))
        .unwrap()
    else {
        panic!("fresh store must create account");
    };
    let account_id = initialized.identity().account_id();
    let target = DeviceKeyBundle::generate(1, &mut PatternEntropy(40)).unwrap();
    let binding = target
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id,
            device_id: target.device_id(),
            device_generation: target.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([70; 32]),
            addressing_generation: 1,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();

    let current = load_current_governance(app.store(), account_id).unwrap();
    let complete = validate_complete_governance(account_id, current.operations()).unwrap();
    let payload = DeviceAuthorizedPayload {
        version: WireVersion::new(),
        device_id: target.device_id(),
        device_generation: target.generation(),
        signing_public_key: target.signing_key().public_key(),
        encryption_public_key: target.encryption_key().public_key(),
        initial_transport_binding: binding,
        mailbox_inbox_id: complete.reduction().mailbox_inbox_id.unwrap(),
    };
    let root = unlock_root(&app, account_id, &password);
    let authorization = root
        .root()
        .authorize_device_payload(
            payload,
            GovernanceRefs::new(current.frontier().to_vec()).unwrap(),
            1,
        )
        .unwrap();
    root.lock();
    let mut operations = current.operations().to_vec();
    operations.push(authorization.clone());
    let updated = validate_complete_governance(account_id, &operations).unwrap();
    let manifest = updated.authority_snapshot().unwrap().manifest().clone();
    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(&manifest, &operations).unwrap();
    app.store()
        .append_governance_with_manifest(
            &authorization,
            current.frontier(),
            &catalog.validated_manifest(manifest.manifest_id).unwrap(),
        )
        .unwrap();
    app.rebuild_account(account_id, &[], &ExternalContactEvidenceCatalog::empty())
        .unwrap();
    app.rebuild_account_view(account_id).unwrap();

    let local = initialized.identity();
    assert!(matches!(
        app.devices()
            .prepare_revoke(local.device_id(), local.device_generation()),
        Err(DeviceManagementError::CannotRevokeLocalDevice)
    ));

    let before = app.devices().list().unwrap();
    assert_eq!(before.devices.len(), 2);
    assert!(before.devices.iter().any(|device| {
        device.device_id == target.device_id()
            && device.status == DeviceAuthorityStatus::Active
            && !device.is_local
    }));

    let prepared = app
        .devices()
        .prepare_revoke(target.device_id(), target.generation())
        .unwrap();
    assert_eq!(prepared.frozen_seq(), 0);
    assert_eq!(prepared.frozen_head(), None);
    let report = app
        .devices()
        .commit_revoke(unlock_root(&app, account_id, &password), prepared)
        .unwrap();
    assert_eq!(report.device_id, target.device_id());
    assert!(!report.view_refresh_degraded);

    let after = app.devices().list().unwrap();
    assert!(after.devices.iter().any(|device| {
        device.device_id == target.device_id() && device.status == DeviceAuthorityStatus::Revoked
    }));
    let governance = load_current_governance(app.store(), account_id).unwrap();
    let revoke = governance
        .operations()
        .iter()
        .find(|operation| operation.unsigned.governance_op_id == report.governance_op_id)
        .unwrap();
    assert_eq!(
        revoke.unsigned.id_body.action_kind,
        GovernanceActionKind::REVOKE_WITH_LANES
    );
    let payload = decode_canonical_body::<DeviceRevokedWithLanesPayload>(
        revoke.unsigned.id_body.action_payload.as_slice(),
    )
    .unwrap();
    assert_eq!(
        payload.room_lane_map_root,
        Some(RoomLaneMap::from_untrusted_heads(&[]).unwrap().root())
    );
}

#[test]
fn revoke_atomically_publishes_accepted_relationship_lane_freeze() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("relationship-freeze-test");
    let AccountInitializationOutcome::Ready(initialized) = app
        .import_account(MNEMONIC, InitialVaultProtector::Password(&password))
        .unwrap()
    else {
        panic!("fresh store must create account");
    };
    let account_id = initialized.identity().account_id();
    let target = DeviceKeyBundle::generate(1, &mut PatternEntropy(80)).unwrap();
    let binding = target
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id,
            device_id: target.device_id(),
            device_generation: target.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([90; 32]),
            addressing_generation: 1,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap();
    let current = load_current_governance(app.store(), account_id).unwrap();
    let complete = validate_complete_governance(account_id, current.operations()).unwrap();
    let authorization = unlock_root(&app, account_id, &password)
        .root()
        .authorize_device_payload(
            DeviceAuthorizedPayload {
                version: WireVersion::new(),
                device_id: target.device_id(),
                device_generation: target.generation(),
                signing_public_key: target.signing_key().public_key(),
                encryption_public_key: target.encryption_key().public_key(),
                initial_transport_binding: binding,
                mailbox_inbox_id: complete.reduction().mailbox_inbox_id.unwrap(),
            },
            GovernanceRefs::new(current.frontier().to_vec()).unwrap(),
            1,
        )
        .unwrap();
    let mut operations = current.operations().to_vec();
    operations.push(authorization.clone());
    let updated = validate_complete_governance(account_id, &operations).unwrap();
    let manifest = updated.authority_snapshot().unwrap().manifest().clone();
    let mut manifests = ManifestCatalog::new();
    manifests
        .validate_and_insert(&manifest, &operations)
        .unwrap();
    app.store()
        .append_governance_with_manifest(
            &authorization,
            current.frontier(),
            &manifests.validated_manifest(manifest.manifest_id).unwrap(),
        )
        .unwrap();

    let peer_account = AccountId::from_bytes([201; 32]);
    let requested = RelationshipContactRequested {
        version: WireVersion::new(),
        request_id: FriendRequestId::from_bytes([7; 16]),
        peer_account,
        display_name: hub_core::bounded::BoundedString::new("Peer".to_owned()).unwrap(),
        avatar_included: false,
    };
    let event_body = RelationshipEventIdBody {
        version: WireVersion::new(),
        account_id,
        peer_account,
        author_device_id: target.device_id(),
        author_device_generation: target.generation(),
        author_manifest_id: manifest.manifest_id,
        lane_seq: 1,
        previous_event_id: None,
        causal_parents: RelationshipCausalParents::new(Vec::new()).unwrap(),
        created_at_ms: 1,
        event_kind: RelationshipEventKind::CONTACT_REQUESTED,
        event_body: BoundedBytes::new(encode_canonical_body(&requested).unwrap()).unwrap(),
    };
    let event = target
        .sign_relationship_event(RelationshipEventUnsigned {
            version: WireVersion::new(),
            event_id: derive_relationship_event_id(&event_body).unwrap(),
            id_body: event_body,
        })
        .unwrap();
    let reduction = reduce_relationship_lane(RelationshipLaneInput {
        selector: RelationshipLaneSelector {
            event_account: account_id,
            peer_account,
            device_id: target.device_id(),
            device_generation: target.generation(),
        },
        governance: &updated,
        events: std::slice::from_ref(&event),
        freeze_openings: &[],
        manifests: &manifests,
        quarantine: RelationshipLaneQuarantine::default(),
    })
    .unwrap();
    app.store()
        .relationships()
        .publish_authored_relationship(
            account_id,
            event.unsigned.event_id,
            &reduction,
            &[RelationshipDocumentRecord::relationship_event(&event).unwrap()],
        )
        .unwrap();
    app.rebuild_account(account_id, &[], &ExternalContactEvidenceCatalog::empty())
        .unwrap();
    app.rebuild_account_view(account_id).unwrap();

    let prepared = app
        .devices()
        .prepare_revoke(target.device_id(), target.generation())
        .unwrap();
    let mut invalidations = app.subscribe_state_invalidations();
    let report = app
        .devices()
        .commit_revoke(unlock_root(&app, account_id, &password), prepared)
        .unwrap();
    assert!(!report.view_refresh_degraded);
    let invalidation = invalidations.try_recv().unwrap();
    assert_eq!(invalidation.account_id, account_id);
    assert_eq!(
        invalidation.scopes.as_ref(),
        &[
            StateInvalidationScope::AccountProjection,
            StateInvalidationScope::NetworkRoutes,
        ]
    );
    let descriptor = RelationshipDocumentDescriptor::new(RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: account_id,
        peer_account,
        generation: 1,
    })
    .unwrap();
    let snapshot = app
        .store()
        .documents()
        .get_relationship(&descriptor)
        .unwrap()
        .unwrap();
    let mut document = RelationshipDocument::load(descriptor.id_body, &snapshot.bytes).unwrap();
    let opening = document
        .records()
        .unwrap()
        .into_iter()
        .find(|record| record.record_kind == RelationshipDocumentRecordKind::FREEZE_OPENING)
        .map(|record| {
            decode_canonical_body::<RelationshipLaneFreezeOpening>(record.value.as_slice()).unwrap()
        })
        .unwrap();
    assert_eq!(opening.revoke_governance_op_id, report.governance_op_id);
    assert_eq!(opening.lane_head.event_id, event.unsigned.event_id);
    drop(app);
    Store::open(Some(directory.path())).unwrap();
}

fn unlock_root(app: &HubApp, account_id: AccountId, password: &VaultPassword) -> RootVaultSession {
    app.store()
        .vault()
        .unlock_root_password(
            VaultKey::new(account_id, VaultRecordKind::Root),
            password,
            0,
        )
        .unwrap()
}
