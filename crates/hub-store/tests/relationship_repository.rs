use hub_core::{
    bounded::BoundedBytes,
    codec::encode_canonical_body,
    governance::GovernanceRefsV1,
    governance::{DocumentIdBodyV1, ScopeIdBodyV1, derive_scope_id},
    ids::{
        AccountId, FriendRequestId, GovernanceOpId, IrohEndpointId, MailboxInboxId, ManifestId,
        RelationshipEventId,
    },
    manifest::{DirectAddressesV1, RelayUrlsV1, TransportBindingUnsignedV1},
    relationship::{
        RelationshipCausalParentsV1, RelationshipContactRequestedV1, RelationshipEventIdBodyV1,
        RelationshipEventUnsignedV1, SignedRelationshipEventV1, derive_relationship_event_id,
    },
    relationship_store::{RelationshipLaneQuarantineStateV1, RelationshipLaneReductionOutcomeV1},
    wire::{DocumentKindV1, RelationshipEventKindV1, WireVersionV1},
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};
use hub_store::{CURRENT_SCHEMA_VERSION, DocumentDescriptor, RelationshipStoreError, Store};
use hub_viewbase::{
    CompleteGovernance, ManifestCatalog, RelationshipLaneInput, RelationshipLaneQuarantine,
    RelationshipLaneReduction, RelationshipLaneSelector, reduce_relationship_lane,
    validate_complete_governance,
};
use redb::TableDefinition;

#[test]
fn linear_lane_append_is_idempotent_durable_and_usage_accounted() {
    let fixture = Fixture::new();
    let first = fixture.event(1, None, 1);
    let second = fixture.event(2, Some(id(&first)), 2);
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();

    let first_reduction = fixture.reduce(std::slice::from_ref(&first));
    let first_outcome = store
        .relationships()
        .append_verified_lane(fixture.account(), &first_reduction)
        .unwrap();
    assert_eq!(first_outcome.inserted_events, 1);
    assert!(first_outcome.created_peer_reservation);

    let complete = fixture.reduce(&[second.clone(), first.clone()]);
    let second_outcome = store
        .relationships()
        .append_verified_lane(fixture.account(), &complete)
        .unwrap();
    assert_eq!(second_outcome.inserted_events, 1);
    assert!(!second_outcome.created_peer_reservation);
    let repeated = store
        .relationships()
        .append_verified_lane(fixture.account(), &complete)
        .unwrap();
    assert_eq!(repeated.inserted_events, 0);
    assert!(!repeated.created_peer_reservation);

    let lane = store
        .relationships()
        .load_lane(fixture.account(), fixture.selector())
        .unwrap()
        .unwrap();
    assert_eq!(lane.events.len(), 2);
    assert_eq!(
        lane.reduction.outcome,
        RelationshipLaneReductionOutcomeV1::LINEAR
    );
    assert_eq!(lane.reduction.common_seq, 2);
    assert_eq!(lane.reduction.common_head, Some(id(&second)));
    assert_eq!(lane.reduction.raw_heads.as_slice(), &[id(&second)]);
    let usage = store.relationships().usage(fixture.account()).unwrap();
    assert_eq!(usage.event_count, 2);
    assert!(usage.event_bytes > 0);
    assert_eq!(usage.peer_reservation_count, 1);
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .relationships()
            .load_lane(fixture.account(), fixture.selector())
            .unwrap()
            .unwrap(),
        lane
    );
    assert_eq!(
        reopened.relationships().usage(fixture.account()).unwrap(),
        usage
    );
}

#[test]
fn fork_candidates_are_preserved_and_arrival_order_converges() {
    let fixture = Fixture::new();
    let first = fixture.event(1, None, 10);
    let left = fixture.event(2, Some(id(&first)), 11);
    let right = fixture.event(2, Some(id(&first)), 12);
    let orders = [
        vec![right.clone(), first.clone(), left.clone()],
        vec![left.clone(), right.clone(), first.clone()],
    ];
    let mut snapshots = Vec::new();
    for order in orders {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let reduction = fixture.reduce(&order);
        assert_eq!(reduction.verified_events().len(), 3);
        store
            .relationships()
            .append_verified_lane(fixture.account(), &reduction)
            .unwrap();
        let snapshot = store
            .relationships()
            .load_lane(fixture.account(), fixture.selector())
            .unwrap()
            .unwrap();
        assert_eq!(
            snapshot.reduction.outcome,
            RelationshipLaneReductionOutcomeV1::FORKED
        );
        assert_eq!(snapshot.reduction.common_seq, 1);
        assert_eq!(snapshot.reduction.common_head, Some(id(&first)));
        assert_eq!(snapshot.reduction.raw_heads.len(), 2);
        snapshots.push(snapshot);
    }
    assert_eq!(snapshots[0], snapshots[1]);
}

#[test]
fn gapped_lane_is_durable_but_invalid_or_stale_capabilities_cannot_mutate() {
    let fixture = Fixture::new();
    let first = fixture.event(1, None, 20);
    let gap = fixture.event(3, Some(RelationshipEventId::from_bytes([99; 32])), 21);
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let gapped = fixture.reduce(&[gap.clone(), first.clone()]);
    store
        .relationships()
        .append_verified_lane(fixture.account(), &gapped)
        .unwrap();
    let before = store.relationships().usage(fixture.account()).unwrap();
    let snapshot = store
        .relationships()
        .load_lane(fixture.account(), fixture.selector())
        .unwrap()
        .unwrap();
    assert_eq!(
        snapshot.reduction.outcome,
        RelationshipLaneReductionOutcomeV1::GAPPED
    );

    let stale = fixture.reduce(std::slice::from_ref(&first));
    assert!(matches!(
        store
            .relationships()
            .append_verified_lane(fixture.account(), &stale),
        Err(RelationshipStoreError::StaleLaneReduction)
    ));
    let mut invalid = first;
    invalid.device_signature = hub_core::wire::Ed25519SignatureV1::from_bytes([0; 64]);
    let rejected = fixture.reduce(&[invalid]);
    assert!(rejected.verified_events().is_empty());
    assert!(matches!(
        store
            .relationships()
            .append_verified_lane(fixture.account(), &rejected),
        Err(RelationshipStoreError::EmptyLane)
    ));
    assert_eq!(
        store.relationships().usage(fixture.account()).unwrap(),
        before
    );
}

#[test]
fn changed_manifest_anchor_is_persisted_as_gapped_not_linear() {
    let fixture = Fixture::new();
    let first = fixture.event(1, None, 25);
    let changed =
        fixture.event_with_manifest(fixture.alternate_manifest_id, 2, Some(id(&first)), 26);
    let reduction = fixture.reduce(&[first.clone(), changed.clone()]);
    assert_eq!(reduction.verified_events().len(), 2);
    assert_eq!(reduction.accepted().len(), 1);
    assert_eq!(id(&reduction.accepted()[0]), id(&first));

    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    store
        .relationships()
        .append_verified_lane(fixture.account(), &reduction)
        .unwrap();
    let snapshot = store
        .relationships()
        .load_lane(fixture.account(), fixture.selector())
        .unwrap()
        .unwrap();
    assert_eq!(
        snapshot.reduction.outcome,
        RelationshipLaneReductionOutcomeV1::GAPPED
    );
    assert_eq!(snapshot.reduction.common_seq, 1);
    assert_eq!(snapshot.reduction.common_head, Some(id(&first)));
    assert_eq!(snapshot.reduction.raw_heads.len(), 2);
    drop(store);
    Store::open(Some(temp.path())).unwrap();
}

#[test]
fn lane_overflow_quarantine_is_idempotent_durable_and_denial_only() {
    let fixture = Fixture::new();
    let events = overflow_events(&fixture);
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    store
        .relationships()
        .append_verified_lane(fixture.account(), &fixture.reduce(&events[..64]))
        .unwrap();
    let overflow = fixture.reduce(&events);
    assert!(overflow.overflow_witness().is_some());

    let inserted = store
        .relationships()
        .quarantine_lane_overflow(fixture.account(), &overflow)
        .unwrap();
    assert!(inserted.inserted);
    assert_eq!(inserted.frontier.revision, 1);
    assert_eq!(inserted.frontier.lane_count, 1);
    let duplicate = store
        .relationships()
        .quarantine_lane_overflow(fixture.account(), &overflow)
        .unwrap();
    assert!(!duplicate.inserted);
    assert_eq!(duplicate.frontier, inserted.frontier);
    let usage = store.relationships().usage(fixture.account()).unwrap();
    assert_eq!(usage.event_count, 64);
    assert_eq!(usage.lane_quarantine_count, 1);

    let snapshot = store
        .relationships()
        .load_lane_quarantine(fixture.account(), fixture.selector())
        .unwrap()
        .unwrap();
    assert_eq!(
        snapshot.record.state,
        RelationshipLaneQuarantineStateV1::UNPUBLISHED
    );
    let denied = reduce_relationship_lane(RelationshipLaneInput {
        selector: fixture.selector(),
        governance: &fixture.governance,
        events: &events[..64],
        freeze_openings: &[],
        manifests: &fixture.catalog,
        quarantine: snapshot.denial,
    })
    .unwrap();
    assert!(denied.accepted().is_empty());
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .relationships()
            .quarantine_frontier(fixture.account())
            .unwrap(),
        inserted.frontier
    );
    assert!(
        reopened
            .relationships()
            .load_lane_quarantine(fixture.account(), fixture.selector())
            .unwrap()
            .is_some()
    );
}

#[test]
fn stale_lane_overflow_cannot_quarantine_or_advance_frontier() {
    let fixture = Fixture::new();
    let persisted = fixture.event(1, None, 200);
    let candidates = (1..=65_u8)
        .map(|marker| fixture.event(1, None, marker))
        .collect::<Vec<_>>();
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    store
        .relationships()
        .append_verified_lane(fixture.account(), &fixture.reduce(&[persisted]))
        .unwrap();
    let overflow = fixture.reduce(&candidates);
    assert!(matches!(
        store
            .relationships()
            .quarantine_lane_overflow(fixture.account(), &overflow),
        Err(RelationshipStoreError::StaleOverflowReduction)
    ));
    let usage = store.relationships().usage(fixture.account()).unwrap();
    assert_eq!(usage.lane_quarantine_count, 0);
    assert_eq!(
        store
            .relationships()
            .quarantine_frontier(fixture.account())
            .unwrap()
            .revision,
        0
    );
}

#[test]
fn restart_audit_rejects_quarantine_row_or_frontier_loss() {
    for table_name in [
        "relationship_lane_quarantine",
        "relationship_quarantine_frontier",
    ] {
        let fixture = Fixture::new();
        let events = overflow_events(&fixture);
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        store
            .relationships()
            .append_verified_lane(fixture.account(), &fixture.reduce(&events[..64]))
            .unwrap();
        store
            .relationships()
            .quarantine_lane_overflow(fixture.account(), &fixture.reduce(&events))
            .unwrap();
        let path = store.database_path();
        drop(store);
        let database = redb::Database::open(path).unwrap();
        let write = database.begin_write().unwrap();
        write
            .open_table(TableDefinition::<&[u8], &[u8]>::new(table_name))
            .unwrap()
            .retain(|_, _| false)
            .unwrap();
        write.commit().unwrap();
        drop(database);
        assert!(
            Store::open(Some(temp.path())).is_err(),
            "accepted loss of {table_name}"
        );
    }
}

#[test]
fn restart_audit_rejects_each_cross_index_and_usage_loss() {
    for table_name in [
        "relationship_events",
        "relationship_lane_index",
        "relationship_lane_reduction",
        "relationship_peer_reservations",
        "relationship_usage",
        "relationship_directory_usage",
        "relationship_quarantine_frontier",
    ] {
        let fixture = Fixture::new();
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let first = fixture.event(1, None, 30);
        store
            .relationships()
            .append_verified_lane(fixture.account(), &fixture.reduce(&[first]))
            .unwrap();
        let path = store.database_path();
        drop(store);

        let database = redb::Database::open(path).unwrap();
        let write = database.begin_write().unwrap();
        write
            .open_table(TableDefinition::<&[u8], &[u8]>::new(table_name))
            .unwrap()
            .retain(|_, _| false)
            .unwrap();
        write.commit().unwrap();
        drop(database);
        assert!(
            Store::open(Some(temp.path())).is_err(),
            "accepted loss of {table_name}"
        );
    }
}

#[test]
fn relationship_reservation_requires_the_published_account_document_reserve() {
    let fixture = Fixture::new();
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    for partition in 0..=512_u32 {
        let descriptor = DocumentDescriptor::new(
            fixture.account(),
            DocumentIdBodyV1 {
                version: WireVersionV1::new(),
                scope_id: derive_scope_id(&ScopeIdBodyV1::account(fixture.account())).unwrap(),
                document_kind: DocumentKindV1::NOTE,
                partition,
                generation: 1,
            },
        )
        .unwrap();
        store
            .documents()
            .compare_and_replace(&descriptor, None, &[], &[])
            .unwrap();
    }
    let event = fixture.event(1, None, 40);
    assert!(matches!(
        store
            .relationships()
            .append_verified_lane(fixture.account(), &fixture.reduce(&[event])),
        Err(RelationshipStoreError::AccountDocumentReserveUnavailable)
    ));
    assert_eq!(
        store.relationships().usage(fixture.account()).unwrap(),
        Default::default()
    );
}

#[test]
fn schema_v12_reservations_backfill_empty_quarantine_frontier() {
    let fixture = Fixture::new();
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let first = fixture.event(1, None, 90);
    store
        .relationships()
        .append_verified_lane(fixture.account(), &fixture.reduce(&[first]))
        .unwrap();
    let path = store.database_path();
    drop(store);

    let database = redb::Database::open(path).unwrap();
    let write = database.begin_write().unwrap();
    write
        .open_table(TableDefinition::<&[u8], &[u8]>::new(
            "relationship_quarantine_frontier",
        ))
        .unwrap()
        .retain(|_, _| false)
        .unwrap();
    write
        .open_table(redb::TableDefinition::<&str, u64>::new("meta_v1"))
        .unwrap()
        .insert("schema_version", 12)
        .unwrap();
    write.commit().unwrap();
    drop(database);

    let migrated = Store::open(Some(temp.path())).unwrap();
    assert_eq!(migrated.schema_version().unwrap(), CURRENT_SCHEMA_VERSION);
    let frontier = migrated
        .relationships()
        .quarantine_frontier(fixture.account())
        .unwrap();
    assert_eq!(frontier.revision, 0);
    assert_eq!(frontier.lane_count, 0);
    assert_eq!(frontier.selector_count, 0);
}

struct Fixture {
    root: hub_crypto::RootSigningKey,
    device: DeviceKeyBundle,
    peer: AccountId,
    governance: CompleteGovernance,
    manifest_id: ManifestId,
    alternate_manifest_id: ManifestId,
    catalog: ManifestCatalog,
}

impl Fixture {
    fn new() -> Self {
        let root = AccountMnemonic::import(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        )
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut ScriptEntropy::new()).unwrap();
        let binding = device
            .sign_transport_binding(TransportBindingUnsignedV1 {
                version: WireVersionV1::new(),
                account_id: root.account_id(),
                device_id: device.device_id(),
                device_generation: 1,
                iroh_endpoint_id: IrohEndpointId::from_bytes([8; 32]),
                addressing_generation: 1,
                direct_addresses: DirectAddressesV1::new(Vec::new()).unwrap(),
                relay_urls: RelayUrlsV1::new(Vec::new()).unwrap(),
            })
            .unwrap();
        let authorize = root
            .authorize_device(
                &device,
                binding,
                MailboxInboxId::from_bytes([9; 32]),
                refs([]),
                0,
            )
            .unwrap();
        let initial_governance =
            validate_complete_governance(root.account_id(), std::slice::from_ref(&authorize))
                .unwrap();
        let manifest = initial_governance.reduction().manifest.clone().unwrap();
        let alternate = DeviceKeyBundle::generate(
            1,
            &mut ScriptEntropy {
                values: [[14; 32], [15; 32], [16; 32]],
                index: 0,
            },
        )
        .unwrap();
        let alternate_binding = alternate
            .sign_transport_binding(TransportBindingUnsignedV1 {
                version: WireVersionV1::new(),
                account_id: root.account_id(),
                device_id: alternate.device_id(),
                device_generation: 1,
                iroh_endpoint_id: IrohEndpointId::from_bytes([18; 32]),
                addressing_generation: 1,
                direct_addresses: DirectAddressesV1::new(Vec::new()).unwrap(),
                relay_urls: RelayUrlsV1::new(Vec::new()).unwrap(),
            })
            .unwrap();
        let alternate_authorize = root
            .authorize_device(
                &alternate,
                alternate_binding,
                MailboxInboxId::from_bytes([19; 32]),
                refs([authorize.unsigned.governance_op_id]),
                1,
            )
            .unwrap();
        let operations = [authorize.clone(), alternate_authorize];
        let governance = validate_complete_governance(root.account_id(), &operations).unwrap();
        let alternate_manifest = governance.reduction().manifest.clone().unwrap();
        let mut catalog = ManifestCatalog::new();
        catalog
            .validate_and_insert(&manifest, std::slice::from_ref(&authorize))
            .unwrap();
        catalog
            .validate_and_insert(&alternate_manifest, &operations)
            .unwrap();
        Self {
            root,
            device,
            peer: AccountId::from_bytes([77; 32]),
            governance,
            manifest_id: manifest.manifest_id,
            alternate_manifest_id: alternate_manifest.manifest_id,
            catalog,
        }
    }

    fn account(&self) -> AccountId {
        self.root.account_id()
    }

    fn selector(&self) -> RelationshipLaneSelector {
        RelationshipLaneSelector {
            event_account: self.account(),
            peer_account: self.peer,
            device_id: self.device.device_id(),
            device_generation: 1,
        }
    }

    fn event(
        &self,
        sequence: u16,
        previous: Option<RelationshipEventId>,
        marker: u8,
    ) -> SignedRelationshipEventV1 {
        self.event_with_manifest(self.manifest_id, sequence, previous, marker)
    }

    fn event_with_manifest(
        &self,
        manifest_id: ManifestId,
        sequence: u16,
        previous: Option<RelationshipEventId>,
        marker: u8,
    ) -> SignedRelationshipEventV1 {
        let payload = RelationshipContactRequestedV1 {
            version: WireVersionV1::new(),
            request_id: FriendRequestId::from_bytes([marker; 16]),
            peer_account: self.peer,
        };
        let id_body = RelationshipEventIdBodyV1 {
            version: WireVersionV1::new(),
            account_id: self.account(),
            peer_account: self.peer,
            author_device_id: self.device.device_id(),
            author_device_generation: 1,
            author_manifest_id: manifest_id,
            lane_seq: sequence,
            previous_event_id: previous,
            causal_parents: RelationshipCausalParentsV1::new(Vec::new()).unwrap(),
            created_at_ms: u64::from(marker),
            event_kind: RelationshipEventKindV1::CONTACT_REQUESTED,
            event_body: BoundedBytes::new(encode_canonical_body(&payload).unwrap()).unwrap(),
        };
        let event_id = derive_relationship_event_id(&id_body).unwrap();
        self.device
            .sign_relationship_event(RelationshipEventUnsignedV1 {
                version: WireVersionV1::new(),
                event_id,
                id_body,
            })
            .unwrap()
    }

    fn reduce(&self, events: &[SignedRelationshipEventV1]) -> RelationshipLaneReduction {
        reduce_relationship_lane(RelationshipLaneInput {
            selector: self.selector(),
            governance: &self.governance,
            events,
            freeze_openings: &[],
            manifests: &self.catalog,
            quarantine: RelationshipLaneQuarantine::default(),
        })
        .unwrap()
    }
}

struct ScriptEntropy {
    values: [[u8; 32]; 3],
    index: usize,
}

impl ScriptEntropy {
    fn new() -> Self {
        Self {
            values: [[4; 32], [5; 32], [6; 32]],
            index: 0,
        }
    }
}

impl EntropySource for ScriptEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.copy_from_slice(&self.values[self.index]);
        self.index += 1;
        Ok(())
    }
}

fn refs<const N: usize>(ids: [GovernanceOpId; N]) -> GovernanceRefsV1 {
    GovernanceRefsV1::new(ids.into()).unwrap()
}

fn id(event: &SignedRelationshipEventV1) -> RelationshipEventId {
    event.unsigned.event_id
}

fn overflow_events(fixture: &Fixture) -> Vec<SignedRelationshipEventV1> {
    let mut events = Vec::new();
    for sequence in 1..=63_u16 {
        let previous = events.last().map(id);
        events.push(fixture.event(sequence, previous, sequence as u8));
    }
    let previous = events.last().map(id);
    events.push(fixture.event(64, previous, 64));
    events.push(fixture.event(64, previous, 65));
    events
}
