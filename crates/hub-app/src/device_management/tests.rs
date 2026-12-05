use hub_core::{
    bounded::{BoundedBytes, BoundedString},
    codec::{decode_canonical_body, encode_canonical_body},
    document::RelationshipDocumentIdBody,
    domain::{AccountOperationBody, AccountOperationPayload, OperationCausalParents, ProfileSet},
    governance::{
        DeviceAuthorizedPayload, DeviceRevokedWithLanesPayload, DomainOperationPayload,
        GovernanceRefs, OperationIdBody, SignedOpUnsigned, derive_operation_id,
    },
    ids::{FriendRequestId, IrohEndpointId},
    relationship::{
        RelationshipCausalParents, RelationshipContactRemoved, RelationshipEventIdBody,
        RelationshipEventUnsigned, derive_relationship_event_id,
    },
    relationship_publication::{RelationshipDocumentRecord, RelationshipDocumentRecordKind},
    wire::{
        AccountOperationKind, DeviceOperationKind, GovernanceActionKind, RelationshipEventKind,
        WireVersion,
    },
};
use hub_crypto::{DeviceKeyBundle, EntropyError, EntropySource, VaultPassword, VaultRecordKind};
use hub_store::{
    DocumentDescriptor, RelationshipDocumentDescriptor, SourceSelector, Store, VaultKey,
};
use hub_viewbase::{
    ManifestCatalog, RelationshipDocument, RelationshipLaneInput, RelationshipLaneSelector,
    reduce_relationship_lane, validate_complete_governance,
};

use super::*;
use crate::{
    AccountInitializationOutcome, InitialVaultProtector, StateInvalidationScope,
    sync::{AccountDocumentDescriptor, DocumentActor, DocumentLimits, SignedOpDocument},
};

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
    revoke_empty_generation(false);
}

#[test]
fn pending_generation_can_be_removed_with_no_source_heads_or_lanes() {
    revoke_empty_generation(true);
}

fn revoke_empty_generation(pending: bool) {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("device-management-test");
    let AccountInitializationOutcome::Ready(initialized) = app
        .create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::Password(&password))
        .unwrap()
    else {
        panic!("fresh store must create account");
    };
    let account_id = initialized.identity().account_id();
    let target = DeviceKeyBundle::generate(1, &mut PatternEntropy(40)).unwrap();

    let current = load_current_governance(app.store(), account_id).unwrap();
    let payload = DeviceAuthorizedPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        device_id: target.device_id(),
        device_generation: target.generation(),
        signing_public_key: target.signing_key().public_key(),
        encryption_public_key: target.encryption_key().public_key(),
        iroh_endpoint_id: IrohEndpointId::from_bytes([70; 32]),
    };
    let root = unlock_root(&app, account_id, &password);
    let authorization = if pending {
        root.root().authorize_pending_device_payload(
            payload,
            GovernanceRefs::new(current.frontier().to_vec()).unwrap(),
            1,
        )
    } else {
        root.root().authorize_device_payload(
            payload,
            GovernanceRefs::new(current.frontier().to_vec()).unwrap(),
            1,
        )
    }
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
    app.rebuild_account(account_id, &[]).unwrap();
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
            && device.status
                == if pending {
                    DeviceAuthorityStatus::Pending
                } else {
                    DeviceAuthorityStatus::Active
                }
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
    assert_eq!(payload.room_lane_map_root, None);
}

#[test]
fn a_backup_from_before_a_removal_never_brings_the_removed_device_back() {
    // #65: a trusted friend's copy made while the old device was still on the account.
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("device-removal-backup-test");
    let AccountInitializationOutcome::Ready(initialized) = app
        .create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::Password(&password))
        .unwrap()
    else {
        panic!("fresh store must create account");
    };
    let account_id = initialized.identity().account_id();
    let target = DeviceKeyBundle::generate(1, &mut PatternEntropy(90)).unwrap();
    let current = load_current_governance(app.store(), account_id).unwrap();
    let root = unlock_root(&app, account_id, &password);
    let authorization = root
        .root()
        .authorize_device_payload(
            DeviceAuthorizedPayload {
                ext: Default::default(),
                version: WireVersion::new(),
                device_id: target.device_id(),
                device_generation: target.generation(),
                signing_public_key: target.signing_key().public_key(),
                encryption_public_key: target.encryption_key().public_key(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([91; 32]),
            },
            GovernanceRefs::new(current.frontier().to_vec()).unwrap(),
            1,
        )
        .unwrap();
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
    app.rebuild_account(account_id, &[]).unwrap();
    app.rebuild_account_view(account_id).unwrap();
    let older_backup = app
        .export_account_state(
            Some(&root),
            hub_core::account_state_export::ExportPreferences {
                language: BoundedString::new("en".to_owned()).unwrap(),
                theme: BoundedString::new("dark".to_owned()).unwrap(),
                requests_with_code: None,
                requests_from_spaces: None,
                protect_trusted_friends: None,
                nicknames: hub_core::bounded::BoundedVec::new(Vec::new()).unwrap(),
                spaces: hub_core::bounded::BoundedVec::new(Vec::new()).unwrap(),
                desktop_documents: hub_core::bounded::BoundedVec::new(Vec::new()).unwrap(),
                ext: Default::default(),
            },
            &mut hub_crypto::OsEntropy,
        )
        .unwrap();
    root.lock();
    let target_key = (target.device_id(), target.generation());
    let reviewed = app.own_device_review(1).unwrap();
    assert!(reviewed.iter().any(|device| {
        (device.device_id, device.device_generation) == target_key
            && device.status == DeviceAuthorityStatus::Active
    }));

    let (reports, failure) = app
        .devices()
        .revoke_many(unlock_root(&app, account_id, &password), &[target_key]);
    assert!(failure.is_none());
    assert_eq!(reports.len(), 1);
    let frontier = app.store().governance().frontier(account_id).unwrap();

    let root = unlock_root(&app, account_id, &password);
    app.adopt_account_backup(Some(&root), older_backup.bytes())
        .unwrap();
    root.lock();
    // The older copy changes no authority: the removal stands, and the review leaves it out.
    let after = app.store().governance().frontier(account_id).unwrap();
    assert_eq!(after, frontier);
    let listed = app.devices().list().unwrap().devices;
    assert!(listed.iter().any(|device| {
        (device.device_id, device.device_generation) == target_key
            && device.status == DeviceAuthorityStatus::Revoked
    }));
    let reviewed = app.own_device_review(2).unwrap();
    assert!(
        reviewed
            .iter()
            .all(|device| (device.device_id, device.device_generation) != target_key)
    );
}

#[test]
fn stale_revoke_ceremony_cannot_freeze_newly_accepted_target_source() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("stale-revoke-ceremony");
    let AccountInitializationOutcome::Ready(initialized) = app
        .create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::Password(&password))
        .unwrap()
    else {
        panic!("fresh store must create account");
    };
    let account_id = initialized.identity().account_id();
    let target = DeviceKeyBundle::generate(1, &mut PatternEntropy(120)).unwrap();
    let current = load_current_governance(app.store(), account_id).unwrap();
    let root = unlock_root(&app, account_id, &password);
    let authorization = root
        .root()
        .authorize_device_payload(
            DeviceAuthorizedPayload {
                ext: Default::default(),
                version: WireVersion::new(),
                device_id: target.device_id(),
                device_generation: target.generation(),
                signing_public_key: target.signing_key().public_key(),
                encryption_public_key: target.encryption_key().public_key(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([121; 32]),
            },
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
    app.rebuild_account(account_id, &[]).unwrap();
    app.rebuild_account_view(account_id).unwrap();

    let stale = app
        .devices()
        .prepare_revoke(target.device_id(), target.generation())
        .unwrap();
    assert_eq!(stale.frozen_seq(), 0);
    assert_eq!(stale.frozen_head(), None);

    let descriptor = AccountDocumentDescriptor::account_core(account_id).unwrap();
    let profile = ProfileSet {
        version: WireVersion::new(),
        revision: 1,
        profile_parents: OperationCausalParents::new(Vec::new()).unwrap(),
        display_name: BoundedString::new("target-current".to_owned()).unwrap(),
        about: None,
        status: None,
        banner: None,
        ext: Default::default(),
    };
    let payload = AccountOperationPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        operation_kind: AccountOperationKind::PROFILE_SET,
        causal_parents: OperationCausalParents::new(Vec::new()).unwrap(),
        operation_body: AccountOperationBody::new(encode_canonical_body(&profile).unwrap())
            .unwrap(),
    };
    let id_body = OperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id,
        scope_id: descriptor.body.scope_id,
        document_id: descriptor.document_id,
        author_device_id: target.device_id(),
        author_device_generation: target.generation(),
        author_manifest_id: manifest.manifest_id,
        source_seq: 1,
        previous_operation_id: None,
        created_at_ms: 1,
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: DomainOperationPayload::new(encode_canonical_body(&payload).unwrap()).unwrap(),
    };
    let source = target
        .sign_operation(SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id: derive_operation_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap();
    let selector = SourceSelector {
        account_id,
        device_id: target.device_id(),
        device_generation: target.generation(),
    };
    let mut remote_document = SignedOpDocument::create(
        descriptor.clone(),
        DocumentActor::new(target.device_id(), target.generation()).unwrap(),
        DocumentLimits::production(),
    )
    .unwrap();
    remote_document.append(&source).unwrap();
    let mut remote_heads = remote_document
        .heads()
        .into_iter()
        .map(|head| head.0)
        .collect::<Vec<_>>();
    remote_heads.sort_unstable();
    let remote_bytes = remote_document.save().unwrap();
    let stored_descriptor = DocumentDescriptor::new(account_id, descriptor.body.clone()).unwrap();
    let before_stale = load_current_governance(app.store(), account_id).unwrap();
    let published = app
        .store()
        .documents()
        .compare_and_replace(&stored_descriptor, None, &remote_heads, &remote_bytes)
        .unwrap();
    assert_eq!(published.revision, 1);
    assert!(
        app.store()
            .local_sources()
            .load_chain(selector)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        load_current_governance(app.store(), account_id)
            .unwrap()
            .frontier(),
        before_stale.frontier()
    );
    app.rebuild_account(account_id, std::slice::from_ref(&descriptor.body))
        .unwrap();
    app.rebuild_account_view(account_id).unwrap();

    let governance_before_reopen = load_current_governance(app.store(), account_id).unwrap();
    let manifest_before_reopen = governance_before_reopen
        .complete()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone();
    let checkpoint_before_reopen = app
        .store()
        .account_views()
        .materialize_current_checkpoint(account_id)
        .unwrap();
    let document_before_reopen = app
        .store()
        .documents()
        .get(account_id, stored_descriptor.document_id)
        .unwrap()
        .unwrap();
    drop(app);

    let app = HubApp::open(Some(directory.path())).unwrap();
    assert!(matches!(
        app.devices()
            .commit_revoke(unlock_root(&app, account_id, &password), stale),
        Err(DeviceManagementError::StaleRevokeCeremony)
    ));
    let governance_after_stale = load_current_governance(app.store(), account_id).unwrap();
    assert_eq!(
        governance_after_stale.frontier(),
        governance_before_reopen.frontier()
    );
    assert_eq!(
        governance_after_stale.operations(),
        governance_before_reopen.operations()
    );
    assert_eq!(
        governance_after_stale
            .complete()
            .authority_snapshot()
            .unwrap()
            .manifest(),
        &manifest_before_reopen
    );
    assert_eq!(
        app.store()
            .account_views()
            .materialize_current_checkpoint(account_id)
            .unwrap(),
        checkpoint_before_reopen
    );
    assert_eq!(
        app.store()
            .documents()
            .get(account_id, stored_descriptor.document_id)
            .unwrap()
            .unwrap(),
        document_before_reopen
    );
    assert_eq!(
        app.store().local_sources().load_chain(selector).unwrap(),
        Vec::new()
    );
    assert!(app.devices().list().unwrap().devices.iter().any(|device| {
        device.device_id == target.device_id()
            && device.device_generation == target.generation()
            && device.status == DeviceAuthorityStatus::Active
    }));

    let fresh = app
        .devices()
        .prepare_revoke(target.device_id(), target.generation())
        .unwrap();
    assert_eq!(fresh.frozen_seq(), 1);
    assert_eq!(fresh.frozen_head(), Some(source.unsigned.operation_id));
    let report = app
        .devices()
        .commit_revoke(unlock_root(&app, account_id, &password), fresh)
        .unwrap();
    assert_eq!(report.frozen_seq, 1);
    assert_eq!(report.frozen_head, Some(source.unsigned.operation_id));
    drop(app);

    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert!(
        reopened
            .devices()
            .list()
            .unwrap()
            .devices
            .iter()
            .any(|device| {
                device.device_id == target.device_id()
                    && device.device_generation == target.generation()
                    && device.status == DeviceAuthorityStatus::Revoked
            })
    );
}

#[test]
fn revoke_atomically_publishes_accepted_relationship_lane_freeze() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("relationship-freeze-test");
    let AccountInitializationOutcome::Ready(initialized) = app
        .create_seeded_account_fixture(MNEMONIC, InitialVaultProtector::Password(&password))
        .unwrap()
    else {
        panic!("fresh store must create account");
    };
    let account_id = initialized.identity().account_id();
    let target = DeviceKeyBundle::generate(1, &mut PatternEntropy(80)).unwrap();
    let current = load_current_governance(app.store(), account_id).unwrap();
    let authorization = unlock_root(&app, account_id, &password)
        .root()
        .authorize_device_payload(
            DeviceAuthorizedPayload {
                ext: Default::default(),
                version: WireVersion::new(),
                device_id: target.device_id(),
                device_generation: target.generation(),
                signing_public_key: target.signing_key().public_key(),
                encryption_public_key: target.encryption_key().public_key(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([90; 32]),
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
    let requested = RelationshipContactRemoved {
        ext: Default::default(),
        version: WireVersion::new(),
        request_id: FriendRequestId::from_bytes([7; 16]),
        peer_account,
        accepted_event_id: hub_core::ids::RelationshipEventId::from_bytes([199; 32]),
    };
    let event_body = RelationshipEventIdBody {
        ext: hub_core::relationship::RelationshipEventIdExtensions::at(
            hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
            0,
            None,
        ),
        version: WireVersion::new(),
        account_id,
        peer_account,
        author_device_id: target.device_id(),
        author_device_generation: target.generation(),
        author_manifest_id: manifest.manifest_id,
        lane_seq: 1,
        previous_event_id: None,
        causal_parents: RelationshipCausalParents::new(vec![
            hub_core::ids::RelationshipEventId::from_bytes([199; 32]),
        ])
        .unwrap(),
        created_at_ms: 1,
        event_kind: RelationshipEventKind::CONTACT_REMOVED,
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
            incarnation: hub_core::ids::RelationshipEventId::from_bytes([0x1c; 32]),
        },
        governance: &updated,
        events: std::slice::from_ref(&event),
        freeze_openings: &[],
        manifests: &manifests,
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
    app.rebuild_account(account_id, &[]).unwrap();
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
    // ADR 0065 (548b534fc): the revoke's write holds the lane's freeze, and right after it the
    // frozen lane goes whole: this pair holds no live request, so nothing pins the lone removal
    // and nothing of the revoked device's lane -- event or opening -- stays here.
    let records = document.records().unwrap();
    assert!(
        records.iter().all(|record| {
            record.record_kind != RelationshipDocumentRecordKind::FREEZE_OPENING
                && record.event_id != Some(event.unsigned.event_id)
        }),
        "the frozen lane of an ended pair is pruned whole after the revoke"
    );
    assert_eq!(report.device_id, target.device_id());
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
