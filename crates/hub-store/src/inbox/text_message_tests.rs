use crate::{InboxReceiveContext, InboxReceiveKind, InboxStoreError, Store};
use hub_core::{
    account_view::{
        AccountDocumentFrontier, AccountDocumentFrontiers, AccountEvidenceFrontier,
        AccountGovernanceHeads, AccountPeerGovernanceFrontiers, AccountViewCheckpoint,
        AccountViewIdBody, AccountViewSnapshot, ContactViews, TrustedRelationshipLaneHeads,
        derive_account_view_id,
    },
    bounded::BoundedVec,
    codec::encode_canonical_body,
    device_sync::SyncHeads,
    document::{RelationshipDocumentIdBody, SyncDocumentDescriptor},
    governance::{GovernanceRefs, RootGovernanceEnvelope},
    ids::{
        AccountId, DeliveryId, FriendRequestId, IrohEndpointId, MailboxInboxId, ManifestId,
        OperationId, RelationshipEventId,
    },
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, DirectAddresses, ManifestIdBody,
        RelayUrls, TransportBinding, TransportBindingUnsigned, derive_manifest_id,
    },
    receipt::ReceiptUnsigned,
    relationship_store::RelationshipQuarantineFrontier,
    view::{
        ContactView, RelationshipEventProvenance, RelationshipFreezeGovernanceIds,
        RelationshipGovernanceHeads,
    },
    wire::{ContactState, ContentType, PacketKind, PayloadClass, ReceiptStatus, WireVersion},
};
use hub_crypto::{
    AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, LocalMessageDirection,
    PacketMetadata, RootSigningKey, VerifiedPacket, VerifiedReceipt, decrypt_verified_packet,
    encrypt_packet, open_local_message, verify_receipt_for_manifest,
};
use hub_viewbase::validate_complete_governance;
use redb::TableDefinition;

const ACCOUNT_VIEW_CHECKPOINTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("account_view_checkpoints");
const MESSAGE_CONTENT_TYPE: &str = "text/plain; charset=utf-8";
const SENDER_MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

struct PatternEntropy(u8);

impl EntropySource for PatternEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        self.0 = self.0.wrapping_add(1);
        Ok(())
    }
}

struct FailEntropy;

impl EntropySource for FailEntropy {
    fn fill(&mut self, _destination: &mut [u8]) -> Result<(), EntropyError> {
        Err(EntropyError::Unavailable)
    }
}

struct Fixture {
    sender_account: AccountId,
    receiver_account: AccountId,
    sender: DeviceKeyBundle,
    sender_root: RootSigningKey,
    sender_governance: Vec<RootGovernanceEnvelope>,
    receiver: DeviceKeyBundle,
    sender_manifest: DeviceManifest,
    receiver_manifest: DeviceManifest,
}

impl Fixture {
    fn new() -> Self {
        let sender_root = AccountMnemonic::import(SENDER_MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let sender_account = sender_root.account_id();
        let receiver_account = AccountId::from_bytes([2; 32]);
        let sender = DeviceKeyBundle::generate(1, &mut PatternEntropy(10)).unwrap();
        let receiver = DeviceKeyBundle::generate(1, &mut PatternEntropy(40)).unwrap();
        let authorization = sender_root
            .authorize_device(
                &sender,
                transport_binding(sender_account, &sender, 1),
                MailboxInboxId::from_bytes([1; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let sender_governance = vec![authorization];
        let sender_manifest = validate_complete_governance(sender_account, &sender_governance)
            .unwrap()
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        Self {
            sender_manifest,
            receiver_manifest: manifest(receiver_account, &receiver, 2),
            sender_account,
            receiver_account,
            sender,
            sender_root,
            sender_governance,
            receiver,
        }
    }

    fn governance_after_sender_revoke(&self) -> Vec<RootGovernanceEnvelope> {
        let replacement = DeviceKeyBundle::generate(1, &mut PatternEntropy(130)).unwrap();
        let authorization = self
            .sender_root
            .authorize_device(
                &replacement,
                transport_binding(self.sender_account, &replacement, 3),
                self.sender_manifest.id_body.mailbox_inbox_id,
                GovernanceRefs::new(vec![self.sender_governance[0].unsigned.governance_op_id])
                    .unwrap(),
                1,
            )
            .unwrap();
        let revoke = self
            .sender_root
            .revoke_device(
                self.sender.device_id(),
                self.sender.generation(),
                0,
                None,
                GovernanceRefs::new(vec![authorization.unsigned.governance_op_id]).unwrap(),
                2,
            )
            .unwrap();
        vec![self.sender_governance[0].clone(), authorization, revoke]
    }

    fn packet(
        &self,
        packet_seq: u64,
        delivery_marker: u8,
        delivery_revision: u32,
        plaintext: &[u8],
    ) -> VerifiedPacket {
        let envelope = encrypt_packet(
            &self.sender,
            &self.sender_manifest,
            &self.receiver_manifest,
            PacketMetadata {
                delivery_id: DeliveryId::from_bytes([delivery_marker; 16]),
                delivery_revision,
                packet_seq,
                created_at_ms: 1_000 + packet_seq,
                expires_at_ms: None,
                kind: PacketKind::GENERIC,
                content_type: ContentType::new(MESSAGE_CONTENT_TYPE.to_owned()).unwrap(),
                schema_version: 1,
                payload_class: PayloadClass::INLINE,
            },
            plaintext,
            &mut PatternEntropy(delivery_marker.wrapping_add(packet_seq as u8)),
        )
        .unwrap();
        decrypt_verified_packet(
            &self.receiver,
            &self.receiver_manifest,
            &self.sender_manifest,
            &envelope,
            10_000,
        )
        .unwrap()
        .0
    }

    fn receipt(&self, context: InboxReceiveContext<'_>) -> VerifiedReceipt {
        let receipt = self
            .receiver
            .sign_receipt(ReceiptUnsigned {
                version: WireVersion::new(),
                delivery_id: context.envelope.delivery_id,
                delivery_revision: context.envelope.delivery_revision,
                packet_id: context.envelope.packet_id,
                sender_account: context.envelope.from_account,
                receiver_account: context.envelope.to_account,
                receiving_device: self.receiver.device_id(),
                receiving_device_generation: self.receiver.generation(),
                recipient_manifest_id: context.envelope.recipient_manifest_id,
                receipt_seq: context.receipt_seq,
                status: ReceiptStatus::RECEIVED,
                received_at_ms: 2_000 + context.receipt_seq,
            })
            .unwrap();
        verify_receipt_for_manifest(&receipt, &self.receiver_manifest).unwrap()
    }

    fn authority_guard(&self, store: &Store) -> crate::PeerGovernanceFrontierGuard {
        store
            .peer_governance()
            .snapshot_with_guard(self.receiver_account, self.sender_account)
            .unwrap()
            .1
    }
}

#[test]
fn current_sender_manifest_is_accepted_and_text_is_archived() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let fixture = Fixture::new();
    install_accepted_checkpoint(&store, &fixture);
    let plaintext = b"incoming encrypted history";
    let packet = fixture.packet(1, 10, 0, plaintext);

    let outcome = store
        .inbox()
        .receive_text_message(
            &packet,
            &fixture.authority_guard(&store),
            &fixture.receiver,
            plaintext,
            2_000,
            &mut PatternEntropy(70),
            |context| Ok(fixture.receipt(context)),
        )
        .unwrap();

    assert_eq!(outcome.kind, InboxReceiveKind::NewDelivery);
    assert_eq!(
        store
            .inbox()
            .lookup_receipt(packet.envelope().packet_id)
            .unwrap(),
        Some(outcome.receipt.clone())
    );
    let page = store
        .message_archive()
        .page(fixture.receiver_account, fixture.sender_account, None, 10)
        .unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(
        page.messages[0].direction(),
        LocalMessageDirection::Incoming
    );
    let binding = page.messages[0].binding(&fixture.receiver).unwrap();
    assert_eq!(
        open_local_message(&fixture.receiver, &binding, page.messages[0].sealed()).unwrap(),
        "incoming encrypted history"
    );
}

#[test]
fn sender_frontier_guard_rejects_revoke_before_receive_without_evidence_load() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let fixture = Fixture::new();
    install_accepted_checkpoint(&store, &fixture);
    let authority_guard = fixture.authority_guard(&store);
    let plaintext = b"frontier changed before receive";
    let packet = fixture.packet(1, 71, 0, plaintext);
    store
        .peer_governance()
        .merge_verified_closure(
            fixture.receiver_account,
            fixture.sender_account,
            &fixture.governance_after_sender_revoke(),
        )
        .unwrap();

    crate::peer_governance::reset_write_evidence_load_counters();
    let error = store
        .inbox()
        .receive_text_message(
            &packet,
            &authority_guard,
            &fixture.receiver,
            plaintext,
            2_000,
            &mut PatternEntropy(72),
            |_| panic!("stale authority must not build a receipt"),
        )
        .unwrap_err();
    assert!(matches!(error, InboxStoreError::SenderAuthorityChanged));
    assert_eq!(
        crate::peer_governance::write_evidence_load_counters(),
        (0, 0)
    );
    assert_eq!(
        store
            .inbox()
            .lookup_packet(packet.envelope().packet_id)
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .inbox()
            .lookup_receipt(packet.envelope().packet_id)
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .inbox()
            .replay_snapshot(
                fixture.sender_account,
                fixture.sender.device_id(),
                fixture.sender.generation(),
            )
            .unwrap(),
        None
    );
    assert!(
        store
            .message_archive()
            .page(fixture.receiver_account, fixture.sender_account, None, 10)
            .unwrap()
            .messages
            .is_empty()
    );
    drop(store);

    let reopened = Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened
            .inbox()
            .lookup_receipt(packet.envelope().packet_id)
            .unwrap(),
        None
    );
    assert!(
        reopened
            .message_archive()
            .page(fixture.receiver_account, fixture.sender_account, None, 10)
            .unwrap()
            .messages
            .is_empty()
    );
}

#[test]
fn stale_duplicate_after_revoke_does_not_return_old_receipt() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let fixture = Fixture::new();
    install_accepted_checkpoint(&store, &fixture);
    let authority_guard = fixture.authority_guard(&store);
    let plaintext = b"durable before revoke";
    let packet = fixture.packet(1, 73, 0, plaintext);
    let first = store
        .inbox()
        .receive_text_message(
            &packet,
            &authority_guard,
            &fixture.receiver,
            plaintext,
            2_000,
            &mut PatternEntropy(74),
            |context| Ok(fixture.receipt(context)),
        )
        .unwrap();
    store
        .peer_governance()
        .merge_verified_closure(
            fixture.receiver_account,
            fixture.sender_account,
            &fixture.governance_after_sender_revoke(),
        )
        .unwrap();

    let error = store
        .inbox()
        .receive_text_message(
            &packet,
            &authority_guard,
            &fixture.receiver,
            plaintext,
            2_100,
            &mut PatternEntropy(75),
            |_| panic!("stale duplicate must not return or rebuild a receipt"),
        )
        .unwrap_err();
    assert!(matches!(error, InboxStoreError::SenderAuthorityChanged));
    assert_eq!(
        store
            .inbox()
            .lookup_receipt(packet.envelope().packet_id)
            .unwrap(),
        Some(first.receipt.clone())
    );
    drop(store);

    let reopened = Store::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened
            .inbox()
            .lookup_receipt(packet.envelope().packet_id)
            .unwrap(),
        Some(first.receipt)
    );
}

#[test]
fn revoked_sender_manifest_is_rejected_without_inbox_effects() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let fixture = Fixture::new();
    install_accepted_checkpoint(&store, &fixture);
    store
        .peer_governance()
        .merge_verified_closure(
            fixture.receiver_account,
            fixture.sender_account,
            &fixture.governance_after_sender_revoke(),
        )
        .unwrap();
    let plaintext = b"stale sender authority";
    let packet = fixture.packet(1, 14, 0, plaintext);

    let error = store
        .inbox()
        .receive_text_message(
            &packet,
            &fixture.authority_guard(&store),
            &fixture.receiver,
            plaintext,
            2_000,
            &mut PatternEntropy(140),
            |_| panic!("stale sender must not build a receipt"),
        )
        .unwrap_err();

    assert!(matches!(error, InboxStoreError::SenderAuthorityChanged));
    assert_eq!(
        store
            .inbox()
            .lookup_packet(packet.envelope().packet_id)
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .inbox()
            .lookup_receipt(packet.envelope().packet_id)
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .inbox()
            .replay_snapshot(
                fixture.sender_account,
                fixture.sender.device_id(),
                fixture.sender.generation(),
            )
            .unwrap(),
        None
    );
    assert!(
        store
            .message_archive()
            .page(fixture.receiver_account, fixture.sender_account, None, 10)
            .unwrap()
            .messages
            .is_empty()
    );
}

#[test]
fn refresh_required_sender_authority_is_rejected_without_inbox_effects() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let fixture = Fixture::new();
    install_accepted_checkpoint(&store, &fixture);
    let write = store.database().begin_write().unwrap();
    crate::peer_governance::mark_refresh_required_in_write(
        &write,
        fixture.receiver_account,
        fixture.sender_account,
    )
    .unwrap();
    write.commit().unwrap();
    let plaintext = b"authority refresh in progress";
    let packet = fixture.packet(1, 15, 0, plaintext);

    let error = store
        .inbox()
        .receive_text_message(
            &packet,
            &fixture.authority_guard(&store),
            &fixture.receiver,
            plaintext,
            2_000,
            &mut PatternEntropy(150),
            |_| panic!("refresh-required authority must not build a receipt"),
        )
        .unwrap_err();

    assert!(matches!(error, InboxStoreError::SenderAuthorityChanged));
    assert_eq!(
        store
            .inbox()
            .lookup_packet(packet.envelope().packet_id)
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .inbox()
            .lookup_receipt(packet.envelope().packet_id)
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .inbox()
            .replay_snapshot(
                fixture.sender_account,
                fixture.sender.device_id(),
                fixture.sender.generation(),
            )
            .unwrap(),
        None
    );
}

#[test]
fn missing_sender_authority_is_rejected_without_inbox_effects() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let fixture = Fixture::new();
    install_accepted_checkpoint(&store, &fixture);
    let write = store.database().begin_write().unwrap();
    {
        let mut evidence = write
            .open_table(crate::schema::PEER_GOVERNANCE_EVIDENCE)
            .unwrap();
        evidence.retain(|_, _| false).unwrap();
    }
    {
        let mut frontiers = write
            .open_table(crate::schema::PEER_GOVERNANCE_FRONTIER)
            .unwrap();
        frontiers.retain(|_, _| false).unwrap();
    }
    write.commit().unwrap();
    let plaintext = b"missing sender authority";
    let packet = fixture.packet(1, 16, 0, plaintext);

    let error = store
        .inbox()
        .receive_text_message(
            &packet,
            &fixture.authority_guard(&store),
            &fixture.receiver,
            plaintext,
            2_000,
            &mut PatternEntropy(160),
            |_| panic!("missing authority must not build a receipt"),
        )
        .unwrap_err();

    assert!(matches!(error, InboxStoreError::SenderAuthorityUnavailable));
    assert_eq!(
        store
            .inbox()
            .lookup_packet(packet.envelope().packet_id)
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .inbox()
            .lookup_receipt(packet.envelope().packet_id)
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .inbox()
            .replay_snapshot(
                fixture.sender_account,
                fixture.sender.device_id(),
                fixture.sender.generation(),
            )
            .unwrap(),
        None
    );
}

#[test]
fn text_message_wrong_local_device_writes_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let fixture = Fixture::new();
    install_accepted_checkpoint(&store, &fixture);
    let plaintext = b"wrong local device";
    let packet = fixture.packet(1, 13, 0, plaintext);
    let other_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(120)).unwrap();

    let error = store
        .inbox()
        .receive_text_message(
            &packet,
            &fixture.authority_guard(&store),
            &other_device,
            plaintext,
            2_000,
            &mut PatternEntropy(121),
            |_| panic!("receiver mismatch must not build a receipt"),
        )
        .unwrap_err();

    assert!(matches!(error, InboxStoreError::ReceiverMismatch));
    assert!(
        store
            .inbox()
            .lookup_receipt(packet.envelope().packet_id)
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .message_archive()
            .page(fixture.receiver_account, fixture.sender_account, None, 10)
            .unwrap()
            .messages
            .is_empty()
    );
}

#[test]
fn text_message_archive_failure_rolls_back_receipt_and_inbox() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let fixture = Fixture::new();
    install_accepted_checkpoint(&store, &fixture);
    let plaintext = b"archive failure must abort receive";
    let packet = fixture.packet(1, 11, 0, plaintext);

    let error = store.inbox().receive_text_message(
        &packet,
        &fixture.authority_guard(&store),
        &fixture.receiver,
        plaintext,
        2_000,
        &mut FailEntropy,
        |context| Ok(fixture.receipt(context)),
    );
    assert!(matches!(error, Err(InboxStoreError::MessageArchive(_))));
    assert!(
        store
            .inbox()
            .lookup_receipt(packet.envelope().packet_id)
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .inbox()
            .lookup_packet(packet.envelope().packet_id)
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .message_archive()
            .page(fixture.receiver_account, fixture.sender_account, None, 10)
            .unwrap()
            .messages
            .is_empty()
    );

    drop(store);
    let store = Store::open(Some(directory.path())).unwrap();
    assert!(
        store
            .inbox()
            .lookup_receipt(packet.envelope().packet_id)
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .inbox()
            .lookup_packet(packet.envelope().packet_id)
            .unwrap()
            .is_none()
    );

    let retry = store
        .inbox()
        .receive_text_message(
            &packet,
            &fixture.authority_guard(&store),
            &fixture.receiver,
            plaintext,
            2_000,
            &mut PatternEntropy(80),
            |context| Ok(fixture.receipt(context)),
        )
        .unwrap();
    assert_eq!(retry.receipt.unsigned.receipt_seq, 1);
}

#[test]
fn text_message_duplicate_and_later_revision_stay_cleared() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let fixture = Fixture::new();
    install_accepted_checkpoint(&store, &fixture);
    let first_plaintext = b"first message copy";
    let first = fixture.packet(1, 12, 0, first_plaintext);

    store
        .inbox()
        .receive_text_message(
            &first,
            &fixture.authority_guard(&store),
            &fixture.receiver,
            first_plaintext,
            2_000,
            &mut PatternEntropy(90),
            |context| Ok(fixture.receipt(context)),
        )
        .unwrap();
    assert_eq!(
        store
            .message_archive()
            .clear_conversation(fixture.receiver_account, fixture.sender_account)
            .unwrap(),
        1
    );

    let duplicate = store
        .inbox()
        .receive_text_message(
            &first,
            &fixture.authority_guard(&store),
            &fixture.receiver,
            first_plaintext,
            2_100,
            &mut PatternEntropy(100),
            |_| panic!("duplicate must reuse its stored receipt"),
        )
        .unwrap();
    assert_eq!(duplicate.kind, InboxReceiveKind::DuplicateDelivery);

    let revised_plaintext = b"later revision copy";
    let revised = fixture.packet(2, 12, 1, revised_plaintext);
    let revised_outcome = store
        .inbox()
        .receive_text_message(
            &revised,
            &fixture.authority_guard(&store),
            &fixture.receiver,
            revised_plaintext,
            2_200,
            &mut PatternEntropy(110),
            |context| Ok(fixture.receipt(context)),
        )
        .unwrap();
    assert_eq!(revised_outcome.kind, InboxReceiveKind::DuplicateDelivery);
    assert!(
        store
            .message_archive()
            .page(fixture.receiver_account, fixture.sender_account, None, 10)
            .unwrap()
            .messages
            .is_empty()
    );
}

#[test]
fn pending_blocked_and_removed_contacts_reject_guarded_packets() {
    for (index, state) in [
        Some(ContactState::PENDING),
        Some(ContactState::BLOCKED),
        None,
    ]
    .into_iter()
    .enumerate()
    {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(Some(directory.path())).unwrap();
        let fixture = Fixture::new();
        install_checkpoint(&store, &fixture, state);
        let plaintext = b"not accepted";
        let packet = fixture.packet(1, 80 + index as u8, 0, plaintext);
        let error = store
            .inbox()
            .receive_text_message(
                &packet,
                &fixture.authority_guard(&store),
                &fixture.receiver,
                plaintext,
                2_000,
                &mut PatternEntropy(90 + index as u8),
                |_| panic!("non-accepted contact must not build a receipt"),
            )
            .unwrap_err();
        assert!(matches!(error, InboxStoreError::ContactNotAccepted));
        assert_eq!(
            store
                .inbox()
                .lookup_packet(packet.envelope().packet_id)
                .unwrap(),
            None
        );
        assert_eq!(
            store
                .inbox()
                .lookup_receipt(packet.envelope().packet_id)
                .unwrap(),
            None
        );
    }
}

fn install_accepted_checkpoint(store: &Store, fixture: &Fixture) {
    install_checkpoint(store, fixture, Some(ContactState::ACCEPTED));
}

fn install_checkpoint(store: &Store, fixture: &Fixture, state: Option<ContactState>) {
    let peer_frontier = store
        .peer_governance()
        .merge_verified_closure(
            fixture.receiver_account,
            fixture.sender_account,
            &fixture.sender_governance,
        )
        .unwrap();
    let descriptor = SyncDocumentDescriptor::relationship(RelationshipDocumentIdBody {
        version: WireVersion::new(),
        owner_account: fixture.receiver_account,
        peer_account: fixture.sender_account,
        generation: 1,
    });
    let id_body = AccountViewIdBody {
        version: WireVersion::new(),
        account_id: fixture.receiver_account,
        manifest: fixture.receiver_manifest.clone(),
        source_heads: BoundedVec::new(Vec::new()).unwrap(),
        relationship_heads: TrustedRelationshipLaneHeads::new(Vec::new()).unwrap(),
        profile: None,
        contacts: ContactViews::new(match state {
            Some(state) if state == ContactState::ACCEPTED => vec![ContactView {
                version: WireVersion::new(),
                peer_account: fixture.sender_account,
                state,
                request_id: Some(FriendRequestId::from_bytes([50; 16])),
                requested: Some(provenance(
                    51,
                    fixture.sender_account,
                    fixture.sender_manifest.manifest_id,
                )),
                accepted: Some(provenance(
                    52,
                    fixture.receiver_account,
                    fixture.receiver_manifest.manifest_id,
                )),
                private_policy_operation_id: None,
            }],
            Some(state) if state == ContactState::PENDING => vec![ContactView {
                version: WireVersion::new(),
                peer_account: fixture.sender_account,
                state,
                request_id: Some(FriendRequestId::from_bytes([50; 16])),
                requested: Some(provenance(
                    51,
                    fixture.sender_account,
                    fixture.sender_manifest.manifest_id,
                )),
                accepted: None,
                private_policy_operation_id: None,
            }],
            Some(state) if state == ContactState::BLOCKED => vec![ContactView {
                version: WireVersion::new(),
                peer_account: fixture.sender_account,
                state,
                request_id: None,
                requested: None,
                accepted: None,
                private_policy_operation_id: Some(OperationId::from_bytes([53; 32])),
            }],
            Some(_) => panic!("unsupported contact state fixture"),
            None => Vec::new(),
        })
        .unwrap(),
        created_rooms: BoundedVec::new(Vec::new()).unwrap(),
        room_memberships: BoundedVec::new(Vec::new()).unwrap(),
        activity_retention: None,
        activity: BoundedVec::new(Vec::new()).unwrap(),
    };
    let checkpoint = AccountViewCheckpoint {
        version: WireVersion::new(),
        account_id: fixture.receiver_account,
        frontier: AccountEvidenceFrontier {
            version: WireVersion::new(),
            account_id: fixture.receiver_account,
            governance_heads: AccountGovernanceHeads::new(Vec::new()).unwrap(),
            source_heads: BoundedVec::new(Vec::new()).unwrap(),
            quarantine: RelationshipQuarantineFrontier::empty(fixture.receiver_account).unwrap(),
            documents: AccountDocumentFrontiers::new(vec![AccountDocumentFrontier {
                document_id: descriptor.derive_document_id().unwrap(),
                descriptor,
                revision: 1,
                heads: SyncHeads::new(Vec::new()).unwrap(),
            }])
            .unwrap(),
            peer_governance: AccountPeerGovernanceFrontiers::new(vec![peer_frontier]).unwrap(),
        },
        snapshot: AccountViewSnapshot {
            version: WireVersion::new(),
            view_id: derive_account_view_id(&id_body).unwrap(),
            id_body,
        },
    };
    checkpoint.validate_integrity().unwrap();
    let write = store.database().begin_write().unwrap();
    write
        .open_table(ACCOUNT_VIEW_CHECKPOINTS)
        .unwrap()
        .insert(
            fixture.receiver_account.as_bytes().as_slice(),
            encode_canonical_body(&checkpoint).unwrap().as_slice(),
        )
        .unwrap();
    write.commit().unwrap();
}

fn provenance(
    marker: u8,
    event_account: AccountId,
    author_manifest_id: ManifestId,
) -> RelationshipEventProvenance {
    RelationshipEventProvenance {
        version: WireVersion::new(),
        event_id: RelationshipEventId::from_bytes([marker; 32]),
        event_account,
        author_manifest_id,
        governance_heads: RelationshipGovernanceHeads::new(Vec::new()).unwrap(),
        freeze_governance_ids: RelationshipFreezeGovernanceIds::new(Vec::new()).unwrap(),
    }
}

fn manifest(account_id: AccountId, device: &DeviceKeyBundle, marker: u8) -> DeviceManifest {
    let transport_binding = transport_binding(account_id, device, marker);
    let id_body = ManifestIdBody {
        version: WireVersion::new(),
        account_id,
        generation: 1,
        governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
        active_devices: ActiveDevices::new(vec![ActiveDeviceEntry {
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            transport_binding,
        }])
        .unwrap(),
        mailbox_inbox_id: MailboxInboxId::from_bytes([marker; 32]),
    };
    DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&id_body).unwrap(),
        id_body,
    }
}

fn transport_binding(
    account_id: AccountId,
    device: &DeviceKeyBundle,
    marker: u8,
) -> TransportBinding {
    device
        .sign_transport_binding(TransportBindingUnsigned {
            version: WireVersion::new(),
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            iroh_endpoint_id: IrohEndpointId::from_bytes([marker; 32]),
            addressing_generation: 1,
            direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
            relay_urls: RelayUrls::new(Vec::new()).unwrap(),
        })
        .unwrap()
}
