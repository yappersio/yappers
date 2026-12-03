//! P-ACCOUNT-LOG AL1: the account-view evidence revision.

use hub_core::{
    account_view::{
        AccountDocumentFrontier, AccountEvidenceFrontier, AccountGovernanceHeads,
        AccountPeerGovernanceFrontiers, AccountViewCheckpoint, AccountViewIdBody,
        AccountViewPeerRow, AccountViewRetirementFrontier, AccountViewSnapshot,
        TrustedRelationshipLaneHeads, derive_account_view_id,
    },
    bounded::{BoundedBytes, BoundedVec},
    document::SyncDocumentDescriptor,
    governance::{
        DocumentIdBody, GovernanceEnvelope, GovernanceRefs, OperationIdBody, ScopeIdBody, SignedOp,
        SignedOpUnsigned, derive_document_id, derive_operation_id, derive_scope_id,
    },
    ids::{AccountId, IrohEndpointId, ManifestId, OperationId},
    view::{ContactView, SpaceDirectoryViews},
    wire::{DeviceOperationKind, DocumentKind, Ed25519Signature, WireVersion},
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, RootSigningKey};
use hub_viewbase::{ManifestCatalog, ValidatedManifest, validate_complete_governance};
use redb::ReadableDatabase;

use super::*;
use crate::{DocumentDescriptor, account_evidence};

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        self.0 = self.0.wrapping_add(1);
        destination.fill(self.0);
        Ok(())
    }
}

/// An account's root, its governance and the manifest that governance names.
struct Identity {
    root: RootSigningKey,
    account: AccountId,
    operations: Vec<GovernanceEnvelope>,
}

impl Identity {
    fn new(marker: u8) -> Self {
        let root = AccountMnemonic::generate(&mut PatternEntropy(marker))
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let account = root.account_id();
        let mut identity = Self {
            root,
            account,
            operations: Vec::new(),
        };
        identity.authorize(marker.wrapping_add(50));
        identity
    }

    /// Authorizes one more device on top of the governance so far.
    fn authorize(&mut self, marker: u8) {
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(marker)).unwrap();
        let parents = self
            .operations
            .last()
            .map(|operation| vec![operation.unsigned.governance_op_id])
            .unwrap_or_default();
        let height = self.operations.len() as u64;
        self.operations.push(
            self.root
                .authorize_device(
                    &device,
                    IrohEndpointId::from_bytes([marker; 32]),
                    GovernanceRefs::new(parents).unwrap(),
                    height,
                )
                .unwrap(),
        );
    }

    fn frontier(&self) -> Vec<hub_core::ids::GovernanceOpId> {
        vec![self.operations.last().unwrap().unsigned.governance_op_id]
    }

    fn manifest(&self) -> ValidatedManifest {
        let authority = validate_complete_governance(self.account, &self.operations)
            .unwrap()
            .authority_snapshot()
            .unwrap();
        let mut catalog = ManifestCatalog::new();
        catalog
            .validate_and_insert(authority.manifest(), &self.operations)
            .unwrap();
        catalog
            .validated_manifest(authority.manifest().manifest_id)
            .unwrap()
    }

    /// Stores the governance and its manifest, as the account's own.
    fn install(&self, store: &Store) {
        store
            .governance()
            .merge_closure(&self.operations, &self.frontier())
            .unwrap();
        store.manifests().put_trusted(&self.manifest()).unwrap();
    }

    /// Publishes a checkpoint of the account at its current governance.
    fn publish_checkpoint(&self, store: &Store) -> AccountViewCheckpoint {
        self.publish_checkpoint_with_contacts(store, Vec::new())
    }

    /// [`Self::publish_checkpoint`] with `contacts` in the view.
    fn publish_checkpoint_with_contacts(
        &self,
        store: &Store,
        contacts: Vec<ContactView>,
    ) -> AccountViewCheckpoint {
        let manifest = self.manifest().manifest().clone();
        let account = self.account;
        // Each contact's relationship document and peer governance, as its evidence frontier
        // names them.
        let mut documents = contacts
            .iter()
            .map(|contact| {
                let descriptor = hub_core::document::SyncDocumentDescriptor::relationship(
                    hub_core::document::RelationshipDocumentIdBody {
                        version: WireVersion::new(),
                        owner_account: account,
                        peer_account: contact.peer_account,
                        generation: 1,
                    },
                );
                hub_core::account_view::AccountDocumentFrontier {
                    document_id: descriptor.derive_document_id().unwrap(),
                    descriptor,
                    revision: 1,
                    heads: BoundedVec::new(Vec::new()).unwrap(),
                }
            })
            .collect::<Vec<_>>();
        documents.sort_by_key(|document| document.document_id);
        let peer_governance = contacts
            .iter()
            .map(|contact| empty_peer_frontier(account, contact.peer_account).unwrap())
            .collect::<Vec<_>>();
        let id_body = AccountViewIdBody {
            version: WireVersion::new(),
            account_id: account,
            manifest: manifest.clone(),
            source_heads: BoundedVec::new(Vec::new()).unwrap(),
            relationship_heads: TrustedRelationshipLaneHeads::new(Vec::new()).unwrap(),
            profile: None,
            contacts: BoundedVec::new(contacts).unwrap(),
            space_directory: SpaceDirectoryViews::new(Vec::new()).unwrap(),
        };
        let checkpoint = AccountViewCheckpoint {
            version: WireVersion::new(),
            account_id: account,
            frontier: AccountEvidenceFrontier {
                version: WireVersion::new(),
                account_id: account,
                governance_heads: AccountGovernanceHeads::new(
                    manifest.id_body.governance_heads.as_slice().to_vec(),
                )
                .unwrap(),
                source_heads: BoundedVec::new(Vec::new()).unwrap(),
                documents: BoundedVec::new(documents).unwrap(),
                peer_governance: AccountPeerGovernanceFrontiers::new(peer_governance).unwrap(),
            },
            snapshot: AccountViewSnapshot {
                version: WireVersion::new(),
                view_id: derive_account_view_id(&id_body).unwrap(),
                id_body,
            },
        };
        checkpoint.validate_integrity().unwrap();
        put_trusted_checkpoint_for_test(store, &checkpoint);
        checkpoint
    }
}

fn account_document(account: AccountId, kind: DocumentKind, partition: u32) -> DocumentDescriptor {
    DocumentDescriptor::new(
        account,
        DocumentIdBody {
            version: WireVersion::new(),
            scope_id: derive_scope_id(&ScopeIdBody::account(account)).unwrap(),
            document_kind: kind,
            partition,
            generation: 1,
        },
    )
    .unwrap()
}

fn revision(store: &Store, account: AccountId) -> u64 {
    let read = store.database().begin_read().unwrap();
    account_evidence::revision_in_read(&read, account).unwrap()
}

fn current(store: &Store, account: AccountId) -> Option<std::sync::Arc<AccountViewCheckpoint>> {
    store
        .account_views()
        .materialize_current_checkpoint(account)
        .unwrap()
}

fn reserve(store: &Store, local: AccountId, peer: AccountId) {
    let write = store.database().begin_write().unwrap();
    crate::relationship::reservation::install_reserved_for_test(&write, local, peer);
    write.commit().unwrap();
}

fn source_operation(account: AccountId) -> SignedOp {
    let scope_id = derive_scope_id(&ScopeIdBody::account(account)).unwrap();
    let id_body = OperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: account,
        scope_id,
        document_id: derive_document_id(&DocumentIdBody {
            version: WireVersion::new(),
            scope_id,
            document_kind: DocumentKind::NOTE,
            partition: 1,
            generation: 1,
        })
        .unwrap(),
        author_device_id: hub_core::ids::DeviceId::from_bytes([4; 32]),
        author_device_generation: 1,
        author_manifest_id: ManifestId::from_bytes([5; 32]),
        source_seq: 1,
        previous_operation_id: None,
        created_at_ms: 1,
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: BoundedBytes::new(vec![1]).unwrap(),
    };
    SignedOp {
        version: WireVersion::new(),
        unsigned: SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id: derive_operation_id(&id_body).unwrap(),
            id_body,
        },
        device_signature: Ed25519Signature::from_bytes([7; 64]),
    }
}

/// One writer of a table the evidence loader reads: what it needs before the checkpoint is
/// published, and the write itself.
struct EvidenceWriter {
    name: &'static str,
    setup: fn(&Store, &mut Identity, &Identity),
    write: fn(&Store, &mut Identity, &Identity),
}

const EVIDENCE_WRITERS: &[EvidenceWriter] = &[
    EvidenceWriter {
        name: "account document",
        setup: |_, _, _| {},
        write: |store, identity, _| {
            store
                .documents()
                .compare_and_replace(
                    &account_document(identity.account, DocumentKind::NOTE, 1),
                    None,
                    &[],
                    b"note",
                )
                .unwrap();
        },
    },
    EvidenceWriter {
        name: "governance",
        setup: |_, _, _| {},
        write: |store, identity, _| {
            identity.authorize(90);
            store
                .governance()
                .merge_closure(&identity.operations, &identity.frontier())
                .unwrap();
        },
    },
    EvidenceWriter {
        name: "own manifest",
        setup: |store, identity, _| {
            identity.authorize(91);
            store
                .governance()
                .merge_closure(&identity.operations, &identity.frontier())
                .unwrap();
        },
        write: |store, identity, _| {
            store.manifests().put_trusted(&identity.manifest()).unwrap();
        },
    },
    EvidenceWriter {
        name: "local source log",
        setup: |_, _, _| {},
        write: |store, identity, _| {
            store
                .local_sources()
                .append_local_operation(&source_operation(identity.account), None)
                .unwrap();
        },
    },
    EvidenceWriter {
        name: "relationship reservation frontier",
        setup: |_, _, _| {},
        write: |store, identity, peer| reserve(store, identity.account, peer.account),
    },
    EvidenceWriter {
        name: "relationship peer governance and manifest",
        setup: |store, identity, peer| reserve(store, identity.account, peer.account),
        write: |store, identity, peer| {
            store
                .peer_governance()
                .merge_verified_closure(identity.account, peer.account, &peer.operations)
                .unwrap();
        },
    },
    EvidenceWriter {
        name: "relationship peer manifest",
        setup: |store, identity, peer| reserve(store, identity.account, peer.account),
        write: |store, _, peer| {
            store.manifests().put_trusted(&peer.manifest()).unwrap();
        },
    },
];

/// A store holding `identity` with a published checkpoint, after `writer`'s setup.
fn published(writer: &EvidenceWriter) -> (tempfile::TempDir, Store, Identity, Identity) {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut identity = Identity::new(1);
    let peer = Identity::new(120);
    identity.install(&store);
    (writer.setup)(&store, &mut identity, &peer);
    identity.publish_checkpoint(&store);
    assert!(
        current(&store, identity.account).is_some(),
        "{}",
        writer.name
    );
    (temp, store, identity, peer)
}

/// HIGH: a validated view must be the store's current rows, not whatever checkpoint the caller
/// happened to hold.
#[test]
fn validated_view_for_checkpoint_rejects_a_checkpoint_that_is_not_current() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let identity = Identity::new(1);
    let friend = Identity::new(120);
    let late = Identity::new(140);
    identity.install(&store);
    reserve(&store, identity.account, friend.account);
    reserve(&store, identity.account, late.account);
    let old = identity
        .publish_checkpoint_with_contacts(&store, vec![accepted(identity.account, friend.account)]);
    let current = identity.publish_checkpoint_with_contacts(
        &store,
        vec![
            accepted(identity.account, friend.account),
            accepted(identity.account, late.account),
        ],
    );

    assert!(
        store
            .account_views()
            .validated_view_for_checkpoint(old)
            .is_err(),
        "a checkpoint older than the current rows must be refused"
    );
    store
        .account_views()
        .validated_view_for_checkpoint(current)
        .expect("the current checkpoint is accepted");
}

/// HIGH: a whole-view receipt is not current while a peer has a dirty mark, even at the same
/// revision and view root.
#[test]
fn a_receipt_is_not_current_while_a_peer_is_dirty() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let identity = Identity::new(1);
    let friend = Identity::new(120);
    identity.install(&store);
    reserve(&store, identity.account, friend.account);
    let checkpoint = identity
        .publish_checkpoint_with_contacts(&store, vec![accepted(identity.account, friend.account)]);
    let (_, receipt) = store
        .account_views()
        .validated_view_for_checkpoint(checkpoint.clone())
        .unwrap();
    assert!(store.account_views().receipt_is_current(&receipt).unwrap());

    let write = store.database().begin_write().unwrap();
    let revision = account_evidence::revision_in_write(&write, identity.account).unwrap();
    rows::mark_dirty(&write, identity.account, friend.account, revision).unwrap();
    write.commit().unwrap();
    assert!(
        !store.account_views().receipt_is_current(&receipt).unwrap(),
        "a dirty peer makes the whole-view receipt stale"
    );
    assert!(
        store
            .account_views()
            .validated_view_for_checkpoint(checkpoint)
            .is_err(),
        "a validated view is only minted from a fully current view"
    );
}

/// CRITICAL: two publications commit in one order and patch the fold in the other. The older
/// patch is dropped, so its peer change (a removal here) never reaches the fold, while the fold
/// is stamped with the newer state and answers `current_view`.
#[test]
fn an_older_publication_patch_does_not_leave_a_stale_row_current() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let identity = Identity::new(1);
    let removed = Identity::new(120);
    let changed = Identity::new(140);
    identity.install(&store);
    reserve(&store, identity.account, removed.account);
    reserve(&store, identity.account, changed.account);
    let mut contacts = vec![
        accepted(identity.account, removed.account),
        accepted(identity.account, changed.account),
    ];
    contacts.sort_by_key(|contact| contact.peer_account);
    identity.publish_checkpoint_with_contacts(&store, contacts);

    // Thread A's commit: remove the removed peer's row and move the state to revision R+1.
    let write = store.database().begin_write().unwrap();
    let old_state = rows::read_state_in_write(&write, identity.account)
        .unwrap()
        .unwrap();
    let old_row = rows::read_peer_row_in_write(&write, identity.account, removed.account)
        .unwrap()
        .unwrap();
    rows::remove_peer_row(&write, identity.account, removed.account).unwrap();
    let mut state_a = old_state.clone();
    apply_peer_delta(&mut state_a, Some(&old_row), None);
    state_a.view_revision = state_a.view_revision.saturating_add(1);
    state_a.view_root =
        hub_core::account_view::derive_view_root(&state_a.header_hash, &state_a.peers_acc);
    rows::write_state(&write, &state_a).unwrap();
    write.commit().unwrap();

    // Thread B's commit: change the other peer's row and move the state to revision R+2. Its
    // transaction read state A, so its state already excludes the removed peer.
    let write = store.database().begin_write().unwrap();
    let old_row = rows::read_peer_row_in_write(&write, identity.account, changed.account)
        .unwrap()
        .unwrap();
    let mut new_row = old_row.clone();
    new_row.pending_inbound = true;
    new_row.row_hash = new_row.derive_row_hash();
    rows::write_peer_row(&write, &new_row).unwrap();
    let mut state_b = state_a.clone();
    apply_peer_delta(&mut state_b, Some(&old_row), Some(&new_row));
    state_b.view_revision = state_b.view_revision.saturating_add(1);
    state_b.view_root =
        hub_core::account_view::derive_view_root(&state_b.header_hash, &state_b.peers_acc);
    rows::write_state(&write, &state_b).unwrap();
    write.commit().unwrap();

    // Thread B patches the fold first, then thread A's older patch arrives.
    store.account_view_fold().patch(
        identity.account,
        state_b.clone(),
        HeaderPatch::Unchanged,
        vec![(changed.account, Some(std::sync::Arc::new(new_row)))],
    );
    store.account_view_fold().patch(
        identity.account,
        state_a,
        HeaderPatch::Unchanged,
        vec![(removed.account, None)],
    );

    let view = store
        .account_views()
        .current_view(identity.account)
        .unwrap()
        .expect("the persisted state is current");
    assert!(
        view.peer(removed.account).is_none(),
        "the removed peer's row must not survive an older patch"
    );
    assert!(view.peer(changed.account).is_some());
    assert_eq!(view.contacts().count(), 1);
}

/// A retired pair keeps its row and document but takes no live slot and no catalog entry: an
/// account full of retired pairs can still add a friend.
fn retired_peer_row(account: AccountId, index: u32) -> AccountViewPeerRow {
    let mut peer_bytes = [0_u8; 32];
    peer_bytes[..4].copy_from_slice(&index.to_be_bytes());
    peer_bytes[4] = 0xA5;
    let peer = AccountId::from_bytes(peer_bytes);
    let descriptor = hub_core::document::RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: account,
        peer_account: peer,
        generation: 1,
    };
    let sync = SyncDocumentDescriptor::relationship(descriptor);
    let document_id = sync.derive_document_id().unwrap();
    let mut retired_bytes = [0_u8; 32];
    retired_bytes[..4].copy_from_slice(&index.to_be_bytes());
    retired_bytes[4] = 0x5A;
    let mut row = AccountViewPeerRow {
        version: WireVersion::new(),
        account_id: account,
        peer_account: peer,
        contact: None,
        relationship_heads: TrustedRelationshipLaneHeads::new(Vec::new()).unwrap(),
        document: Some(AccountDocumentFrontier {
            document_id,
            descriptor: sync,
            revision: 1,
            heads: BoundedVec::new(Vec::new()).unwrap(),
        }),
        peer_governance: None,
        retired: Some(OperationId::from_bytes(retired_bytes)),
        retirement_frontier: AccountViewRetirementFrontier::new(Vec::new()).unwrap(),
        pending_inbound: false,
        policy_digest: hub_core::account_view::empty_peer_policy_digest(),
        row_hash: [0; 32],
    };
    row.row_hash = row.derive_row_hash();
    row
}

#[test]
fn retired_pairs_do_not_fill_the_live_catalog_or_friend_slots() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let identity = Identity::new(1);
    identity.install(&store);
    identity.publish_checkpoint(&store);
    let mut peers = BTreeMap::new();
    for index in 0..hub_core::device_catalog::MAX_CATALOG_PEERS as u32 {
        let row = retired_peer_row(identity.account, index);
        peers.insert(row.peer_account, row);
    }
    let write = store.database().begin_write().unwrap();
    let previous = rows::read_state_in_write(&write, identity.account)
        .unwrap()
        .unwrap();
    let header = rows::read_header(&store.database().begin_read().unwrap(), identity.account)
        .unwrap()
        .unwrap();
    let state = rows::state_for_rows(
        identity.account,
        previous.view_revision.saturating_add(1),
        previous.account_touch,
        previous.dirty_sequence,
        &header,
        &peers,
    );
    rows::apply_row_set_in_write(&write, &header, &peers, &state).unwrap();
    write.commit().unwrap();

    let view = store
        .account_views()
        .current_view(identity.account)
        .unwrap()
        .unwrap();
    let checkpoint = view.materialize_checkpoint().unwrap();
    let (validated, receipt) = store
        .account_views()
        .validated_view_for_checkpoint(checkpoint)
        .unwrap();
    store
        .relationships()
        .prepare_growth_admission_for_current(
            &receipt,
            &validated,
            AccountId::from_bytes([0xEE; 32]),
        )
        .expect("retired pairs take no live slot and no catalog entry");
}

/// MEDIUM: the request-outbox writer rechecks the header, so an account-wide touch between the
/// read and the write is seen and the request stays open.
#[test]
fn finish_accepted_direct_requests_rechecks_the_header_in_its_writer() {
    use hub_core::{
        codec::CanonicalBytes,
        mailbox::{
            request::RequestPlain,
            storage_types::client_request::{ClientRequestIntent, RequestIntentPhase},
        },
    };

    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let identity = Identity::new(1);
    let requester = Identity::new(120);
    identity.install(&store);
    reserve(&store, identity.account, requester.account);
    let card = hub_core::hub_card::HubCard {
        version: WireVersion::new(),
        unsigned: hub_core::hub_card::HubCardUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: identity.account,
            rotation_epoch: 1,
            signer_device_id: hub_core::ids::DeviceId::from_bytes([2; 32]),
            signer_device_generation: 1,
            signer_public_key: hub_core::wire::Ed25519PublicKey::from_bytes([3; 32]),
            iroh_endpoint_id: IrohEndpointId::from_bytes([4; 32]),
            route: None,
            manifest_id: ManifestId::from_bytes([5; 32]),
            manifest_generation: 1,
            inline_manifest_proof: None,
        },
        device_signature: Ed25519Signature::from_bytes([0; 64]),
    };
    let request = RequestPlain {
        request_id: [7; 16],
        sender: identity.account,
        name: BoundedBytes::new(Vec::new()).unwrap(),
        recipient: requester.account,
        greeting: BoundedBytes::new(Vec::new()).unwrap(),
        created_at: 1,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: hub_core::mailbox::request::RequestPlainExtensions {
            author_manifest_id: Some(card.unsigned.manifest_id.into_bytes()),
            direct_card: Some(
                BoundedBytes::new(hub_core::codec::encode_canonical_body(&card).unwrap()).unwrap(),
            ),
            ..Default::default()
        },
    };
    let event_id =
        hub_core::relationship_publication::derive_relationship_mailbox_request_id(&request)
            .unwrap();
    let provenance = |marker: u8, event_account| hub_core::view::RelationshipEventProvenance {
        version: WireVersion::new(),
        event_id: if marker == 4 {
            event_id
        } else {
            hub_core::ids::RelationshipEventId::from_bytes([marker; 32])
        },
        event_account,
        author_manifest_id: ManifestId::from_bytes([marker; 32]),
        governance_heads: hub_core::view::RelationshipGovernanceHeads::new(Vec::new()).unwrap(),
        freeze_governance_ids: hub_core::view::RelationshipFreezeGovernanceIds::new(Vec::new())
            .unwrap(),
    };
    let contact = ContactView {
        version: WireVersion::new(),
        peer_account: requester.account,
        state: hub_core::wire::ContactState::ACCEPTED,
        request_id: Some(hub_core::ids::FriendRequestId::from_bytes(
            request.request_id,
        )),
        requested: Some(provenance(4, identity.account)),
        accepted: Some(provenance(5, requester.account)),
        private_policy_operation_id: None,
    };
    identity.publish_checkpoint_with_contacts(&store, vec![contact]);
    let intent = ClientRequestIntent {
        account: identity.account,
        peer: requester.account,
        request_id: request.request_id,
        request: CanonicalBytes::from_value(&request).unwrap(),
        seed: [0; 32],
        destinations: BoundedVec::new(Vec::new()).unwrap(),
        not_after: 100,
        authority_fingerprint: [0; 32],
        phase: RequestIntentPhase::OPEN,
        ext: Default::default(),
    };
    let key = [
        b"request-out/".as_slice(),
        identity.account.as_bytes(),
        &request.request_id,
    ]
    .concat();
    let write = store.database().begin_write().unwrap();
    write
        .open_table(crate::mailbox::schema::MAILBOX_CONTROL)
        .unwrap()
        .insert(
            key.as_slice(),
            hub_core::codec::encode_canonical_body(&intent)
                .unwrap()
                .as_slice(),
        )
        .unwrap();
    write.commit().unwrap();

    crate::mailbox::requests::test_hooks::set_before_write(Box::new(move |store: &Store| {
        let write = store.database().begin_write().unwrap();
        account_evidence::touch_account_in_write(&write, identity.account).unwrap();
        write.commit().unwrap();
    }));
    let result = store
        .mailbox()
        .finish_accepted_direct_requests(identity.account, std::slice::from_ref(&intent));
    assert!(
        matches!(result, Err(crate::mailbox::MailboxError::StateChanged)),
        "the writer must see the header the read required: {result:?}"
    );
    assert_eq!(
        store
            .mailbox()
            .request_intent(identity.account, intent.request_id)
            .unwrap()
            .unwrap()
            .phase,
        RequestIntentPhase::OPEN
    );
}

#[test]
fn current_checkpoint_is_read_without_loading_evidence() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let identity = Identity::new(1);
    identity.install(&store);
    for partition in 1..=32 {
        store
            .documents()
            .compare_and_replace(
                &account_document(identity.account, DocumentKind::NOTE, partition),
                None,
                &[],
                &vec![7; 64 * 1024],
            )
            .unwrap();
    }
    let checkpoint = identity.publish_checkpoint(&store);

    let loads = evidence_loads_for_test();
    for _ in 0..100 {
        assert_eq!(
            current(&store, identity.account),
            Some(std::sync::Arc::new(checkpoint.clone()))
        );
    }
    let read = store.database().begin_read().unwrap();
    prepare_current_accepted_contact_in_read(
        &read,
        identity.account,
        AccountId::from_bytes([9; 32]),
    )
    .expect_err("the checkpoint holds no contact");
    drop(read);
    assert_eq!(evidence_loads_for_test(), loads);
}

#[test]
fn every_evidence_writer_bumps_the_revision() {
    for writer in EVIDENCE_WRITERS {
        let (_temp, store, mut identity, peer) = published(writer);
        let before = revision(&store, identity.account);
        (writer.write)(&store, &mut identity, &peer);
        assert!(
            revision(&store, identity.account) > before,
            "{} must bump the revision",
            writer.name
        );
        assert!(
            current(&store, identity.account).is_none(),
            "{} must leave the view stale",
            writer.name
        );
    }
}

#[test]
fn publish_after_any_evidence_write_is_refused() {
    for writer in EVIDENCE_WRITERS {
        let (_temp, store, mut identity, peer) = published(writer);
        let candidate = store
            .account_views()
            .load_checkpoint_candidate(identity.account)
            .unwrap();
        (writer.write)(&store, &mut identity, &peer);
        let write = store.database().begin_write().unwrap();
        assert!(
            matches!(
                check_prepared_account_evidence_in_write(
                    &write,
                    candidate.prepared_account_cas().unwrap(),
                ),
                Err(AccountViewCheckpointStoreError::CandidateChanged)
            ),
            "a publication after {} must be refused",
            writer.name
        );
    }
}

#[test]
fn peer_manifest_write_bumps_only_a_relationship_peer() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let identity = Identity::new(1);
    let contact = Identity::new(120);
    let stranger = Identity::new(140);
    identity.install(&store);
    reserve(&store, identity.account, contact.account);
    identity.publish_checkpoint(&store);
    let before = revision(&store, identity.account);

    store.manifests().put_trusted(&stranger.manifest()).unwrap();
    assert_eq!(revision(&store, identity.account), before);
    assert!(current(&store, identity.account).is_some());
    {
        let read = store.database().begin_read().unwrap();
        assert!(
            crate::account_view::rows::read_dirty_mark(&read, identity.account, stranger.account)
                .unwrap()
                .is_none()
        );
    }

    store.manifests().put_trusted(&contact.manifest()).unwrap();
    assert!(revision(&store, identity.account) > before);
    assert!(current(&store, identity.account).is_none());
    {
        // The mailbox request anchor the view reduces is a peer manifest write: it marks only
        // that peer dirty, and the header survives for the other peers.
        let read = store.database().begin_read().unwrap();
        assert!(
            crate::account_view::rows::read_dirty_mark(&read, identity.account, contact.account)
                .unwrap()
                .is_some()
        );
        assert!(
            crate::account_view::rows::read_header(&read, identity.account)
                .unwrap()
                .is_some()
        );
    }
}

#[test]
fn space_member_governance_leaves_the_view_current() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let identity = Identity::new(1);
    let member = Identity::new(150);
    identity.install(&store);
    let checkpoint = identity.publish_checkpoint(&store);
    let before = revision(&store, identity.account);

    store
        .peer_governance()
        .merge_verified_closure(identity.account, member.account, &member.operations)
        .unwrap();
    assert_eq!(revision(&store, identity.account), before);
    assert_eq!(
        current(&store, identity.account),
        Some(std::sync::Arc::new(checkpoint))
    );
}

/// An Accepted contact of `peer` in `local`'s view.
fn accepted(local: AccountId, peer: AccountId) -> ContactView {
    let provenance = |marker: u8, event_account| hub_core::view::RelationshipEventProvenance {
        version: WireVersion::new(),
        event_id: hub_core::ids::RelationshipEventId::from_bytes([marker; 32]),
        event_account,
        author_manifest_id: ManifestId::from_bytes([marker; 32]),
        governance_heads: hub_core::view::RelationshipGovernanceHeads::new(Vec::new()).unwrap(),
        freeze_governance_ids: hub_core::view::RelationshipFreezeGovernanceIds::new(Vec::new())
            .unwrap(),
    };
    ContactView {
        version: WireVersion::new(),
        peer_account: peer,
        state: hub_core::wire::ContactState::ACCEPTED,
        request_id: Some(hub_core::ids::FriendRequestId::from_bytes([3; 16])),
        requested: Some(provenance(4, peer)),
        accepted: Some(provenance(5, local)),
        private_policy_operation_id: None,
    }
}

/// MEDIUM-4: a burst of evidence writes for another relationship peer drops the stored view, and
/// no view publishes while it lasts. A send to a contact the last published view accepted, whose
/// pair none of those writes touched, is still authorized in its write; a send to the peer they
/// touched is not, and neither is any send once the account's own evidence changes -- the
/// relationship document a removal lands in among it.
#[test]
fn other_peers_evidence_leaves_an_untouched_accepted_contact_authorized_in_write() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let identity = Identity::new(1);
    let friend = Identity::new(120);
    let mut other = Identity::new(140);
    identity.install(&store);
    reserve(&store, identity.account, friend.account);
    reserve(&store, identity.account, other.account);
    let mut contacts = vec![
        accepted(identity.account, friend.account),
        accepted(identity.account, other.account),
    ];
    contacts.sort_by_key(|contact| contact.peer_account);
    identity.publish_checkpoint_with_contacts(&store, contacts.clone());
    let authorized = |peer: AccountId| {
        let write = store.database().begin_write().unwrap();
        require_accepted_contact_in_write(&write, identity.account, peer)
    };
    let unavailable = |peer: AccountId| {
        matches!(
            authorized(peer),
            Err(AcceptedContactInWriteError::AccountViewUnavailable)
        )
    };
    authorized(friend.account).unwrap();

    for marker in 0..8 {
        other.authorize(200 + marker);
        store
            .peer_governance()
            .merge_verified_closure(identity.account, other.account, &other.operations)
            .unwrap();
        store.manifests().put_trusted(&other.manifest()).unwrap();
        assert!(current(&store, identity.account).is_none());
        authorized(friend.account).expect("the untouched friend stays authorized");
        assert!(
            unavailable(other.account),
            "the touched peer waits for a view"
        );
    }

    store
        .documents()
        .compare_and_replace(
            &account_document(identity.account, DocumentKind::NOTE, 1),
            None,
            &[],
            b"note",
        )
        .unwrap();
    assert!(
        unavailable(friend.account),
        "the account's own evidence changed"
    );

    identity.publish_checkpoint_with_contacts(&store, contacts);
    authorized(friend.account).unwrap();
    store
        .peer_governance()
        .merge_verified_closure(identity.account, friend.account, &friend.operations)
        .unwrap();
    assert!(
        unavailable(friend.account),
        "the friend's own evidence changed"
    );
}

/// A relationship document left with no reservation is not a forgotten stranger: the view
/// leaves the row out and warns, never silently.
#[test]
fn a_document_with_no_reservation_warns() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let local = AccountId::from_bytes([0xB1; 32]);
    let peer = AccountId::from_bytes([0xB2; 32]);
    let descriptor = crate::relationship::request_nodes::descriptor(local, peer).unwrap();
    let mut document = hub_viewbase::RelationshipDocument::new(descriptor.id_body.clone()).unwrap();
    let saved = document.save().unwrap();
    let write = crate::durable_write(&store.database()).unwrap();
    crate::documents::replace_relationship_document_in_transaction(
        &write,
        &descriptor,
        None,
        &saved.heads,
        &saved.bytes,
    )
    .unwrap();
    write.commit().unwrap();
    let before = super::MISSING_RESERVATION_WARNINGS.load(std::sync::atomic::Ordering::Relaxed);
    assert!(
        store
            .account_views()
            .load_peer_evidence_in_read(local, peer)
            .unwrap()
            .is_none()
    );
    assert!(
        super::MISSING_RESERVATION_WARNINGS.load(std::sync::atomic::Ordering::Relaxed) > before
    );
}
