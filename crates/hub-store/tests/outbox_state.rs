mod support;

use hub_core::{
    governance::{DocumentIdBody, GovernanceRefs, ScopeIdBody, derive_scope_id},
    ids::{AccountId, CapabilityId, GovernanceOpId, IrohEndpointId, MailboxInboxId, PacketId},
    manifest::{
        ActiveDeviceEntry, ActiveDevices, DeviceManifest, ManifestIdBody, derive_manifest_id,
    },
    packet::{PacketEnvelope, derive_packet_id},
    receipt::ReceiptUnsigned,
    wire::{DocumentKind, ReceiptStatus, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, verify_receipt_for_manifest};
use hub_store::{
    DocumentDescriptor, GovernanceStoreError, OutboxMailboxCopyState, OutboxReceiptApplyOutcome,
    OutboxState, OutboxStoreError, SenderSelector, Store,
};
use support::outbox::{
    TwoFillEntropy, build_envelope as build_generic_envelope,
    build_friend_request_envelope as build_envelope, open_store_with_accepted_contact, recipient,
    sender,
};

fn peer_authority_guard(
    store: &Store,
    local_account: AccountId,
    peer_account: AccountId,
) -> hub_store::PeerGovernanceFrontierGuard {
    store
        .peer_governance()
        .snapshot_with_guard(local_account, peer_account)
        .unwrap()
        .1
}

fn mailbox_copy() -> OutboxMailboxCopyState {
    OutboxMailboxCopyState {
        delivery_revision: 0,
        mailbox_endpoint_id: IrohEndpointId::from_bytes([114; 32]),
        mailbox_inbox_id: MailboxInboxId::from_bytes([115; 32]),
        submission_capability_id: CapabilityId::from_bytes([116; 32]),
        acknowledged_at_ms: 2_000,
        requested_copy_expires_at_ms: 3_000,
    }
}

#[test]
fn terminal_history_pruning_allows_more_than_ten_thousand_enqueues_and_restart() {
    struct SequenceEntropy(u128);
    impl hub_crypto::EntropySource for SequenceEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), hub_crypto::EntropyError> {
            self.0 += 1;
            destination.fill(0);
            destination[..16].copy_from_slice(&self.0.to_be_bytes());
            Ok(())
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut entropy = SequenceEntropy(0);
    // Friend requests enqueue without requiring an accepted contact.
    let pending = store
        .outbox()
        .enqueue_new(sender(), recipient(), &mut entropy, build_envelope)
        .unwrap();
    let mut first_terminal = None;
    for sequence in 0..10_001 {
        let delivery = store
            .outbox()
            .enqueue_new(sender(), recipient(), &mut entropy, build_envelope)
            .unwrap_or_else(|error| panic!("enqueue {sequence}: {error}"));
        first_terminal.get_or_insert(delivery.envelope.delivery_id);
        store
            .outbox()
            .cancel(delivery.envelope.delivery_id, 100_000 + sequence)
            .unwrap();
    }
    assert!(
        store
            .outbox()
            .status(first_terminal.unwrap())
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store.outbox().get(pending.envelope.delivery_id).unwrap(),
        Some(pending.clone())
    );
    store.outbox().audit(sender()).unwrap();
    drop(store);
    let store = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        store.outbox().get(pending.envelope.delivery_id).unwrap(),
        Some(pending)
    );
    store.outbox().audit(sender()).unwrap();
}

fn invalidate_account_checkpoint(store: &Store) {
    let account = sender().account_id;
    let descriptor = DocumentDescriptor::new(
        account,
        DocumentIdBody {
            version: WireVersion::new(),
            scope_id: derive_scope_id(&ScopeIdBody::account(account)).unwrap(),
            document_kind: DocumentKind::ACCOUNT_CORE,
            partition: 0,
            generation: 1,
        },
    )
    .unwrap();
    store
        .documents()
        .compare_and_replace(&descriptor, None, &[], b"blocked-contact")
        .unwrap();
}

#[test]
fn generic_enqueue_rejects_unavailable_view_without_committing_after_prior_app_precheck() {
    let temp = tempfile::tempdir().unwrap();
    let store = open_store_with_accepted_contact(temp.path(), sender().account_id, recipient());
    let mut precheck_entropy = TwoFillEntropy::new(218, 219);
    let prechecked = store
        .outbox()
        .enqueue_new(
            sender(),
            recipient(),
            &mut precheck_entropy,
            build_generic_envelope,
        )
        .unwrap();
    store
        .outbox()
        .cancel(prechecked.envelope.delivery_id, 2_000)
        .unwrap();
    invalidate_account_checkpoint(&store);

    let mut rejected_entropy = TwoFillEntropy::new(220, 221);
    assert!(matches!(
        store.outbox().enqueue_new(
            sender(),
            recipient(),
            &mut rejected_entropy,
            build_generic_envelope,
        ),
        Err(OutboxStoreError::AccountViewUnavailable)
    ));
    assert!(store.outbox().pending_due(u64::MAX, 10).unwrap().is_empty());

    // Reusing the allocation entropy proves rejection did not reserve any outbox identity.
    let mut accepted_entropy = TwoFillEntropy::new(220, 221);
    let queued = store
        .outbox()
        .enqueue_new(sender(), recipient(), &mut accepted_entropy, build_envelope)
        .unwrap();
    assert_eq!(queued.envelope.packet_seq, 2);
    store.outbox().audit(sender()).unwrap();
}

#[test]
fn generic_refresh_rejects_unavailable_view_without_mutation() {
    let temp = tempfile::tempdir().unwrap();
    let store = open_store_with_accepted_contact(temp.path(), sender().account_id, recipient());
    let mut initial_entropy = TwoFillEntropy::new(222, 223);
    let initial = store
        .outbox()
        .enqueue_new(
            sender(),
            recipient(),
            &mut initial_entropy,
            build_generic_envelope,
        )
        .unwrap();
    invalidate_account_checkpoint(&store);

    let mut refresh_entropy = TwoFillEntropy::new(224, 225);
    assert!(matches!(
        store.outbox().refresh_revision(
            initial.envelope.delivery_id,
            &mut refresh_entropy,
            build_generic_envelope,
        ),
        Err(OutboxStoreError::AccountViewUnavailable)
    ));
    assert_eq!(
        store.outbox().get(initial.envelope.delivery_id).unwrap(),
        Some(initial)
    );
    store.outbox().audit(sender()).unwrap();
}

#[test]
fn generic_refresh_cannot_change_kind_to_bypass_contact_check() {
    let temp = tempfile::tempdir().unwrap();
    let store = open_store_with_accepted_contact(temp.path(), sender().account_id, recipient());
    let mut initial_entropy = TwoFillEntropy::new(226, 227);
    let initial = store
        .outbox()
        .enqueue_new(
            sender(),
            recipient(),
            &mut initial_entropy,
            build_generic_envelope,
        )
        .unwrap();
    invalidate_account_checkpoint(&store);

    let mut refresh_entropy = TwoFillEntropy::new(228, 229);
    assert!(matches!(
        store.outbox().refresh_revision(
            initial.envelope.delivery_id,
            &mut refresh_entropy,
            build_envelope,
        ),
        Err(OutboxStoreError::PacketKindChanged)
    ));
    assert_eq!(
        store.outbox().get(initial.envelope.delivery_id).unwrap(),
        Some(initial)
    );
    store.outbox().audit(sender()).unwrap();
}

fn queued_with_mailbox_copy(
    store: &Store,
) -> (hub_core::ids::DeliveryId, PacketId, OutboxMailboxCopyState) {
    let mut entropy = TwoFillEntropy::new(112, 113);
    let queued = store
        .outbox()
        .enqueue_new(sender(), recipient(), &mut entropy, build_envelope)
        .unwrap();
    let copy = mailbox_copy();
    store
        .outbox()
        .record_mailbox_acknowledgement(queued.envelope.delivery_id, copy)
        .unwrap();
    (queued.envelope.delivery_id, queued.envelope.packet_id, copy)
}

#[test]
fn retry_schedule_and_cancel_survive_restart() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut entropy = TwoFillEntropy::new(110, 111);
    let queued = store
        .outbox()
        .enqueue_new(sender(), recipient(), &mut entropy, build_envelope)
        .unwrap();
    let delivery_id = queued.envelope.delivery_id;
    let status = store
        .outbox()
        .record_attempt(delivery_id, 2_000, 3_000)
        .unwrap();
    assert_eq!(status.attempt_count, 1);
    assert_eq!(status.last_attempt_at_ms, Some(2_000));
    assert!(store.outbox().pending_due(2_999, 10).unwrap().is_empty());
    assert_eq!(store.outbox().pending_due(3_000, 10).unwrap().len(), 1);
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .outbox()
            .status(delivery_id)
            .unwrap()
            .unwrap()
            .attempt_count,
        1
    );
    let cancelled = reopened.outbox().cancel(delivery_id, 3_100).unwrap();
    assert_eq!(cancelled.state, OutboxState::Cancelled);
    assert_eq!(cancelled.terminal_at_ms, Some(3_100));
    assert_eq!(reopened.outbox().get(delivery_id).unwrap(), None);
    reopened.outbox().audit(sender()).unwrap();
    drop(reopened);

    let final_store = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        final_store
            .outbox()
            .status(delivery_id)
            .unwrap()
            .unwrap()
            .state,
        OutboxState::Cancelled
    );
}

#[test]
fn clear_mailbox_copy_requires_exact_match() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let (delivery_id, packet_id, copy) = queued_with_mailbox_copy(&store);
    store
        .outbox()
        .clear_mailbox_copy_if_matches(delivery_id, packet_id, copy)
        .unwrap();
    assert_eq!(
        store
            .outbox()
            .get(delivery_id)
            .unwrap()
            .unwrap()
            .mailbox_copy,
        None
    );
}

#[test]
fn mismatched_mailbox_copy_retirement_leaves_copy() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let (delivery_id, packet_id, copy) = queued_with_mailbox_copy(&store);
    let mismatched_copy = OutboxMailboxCopyState {
        mailbox_inbox_id: MailboxInboxId::from_bytes([117; 32]),
        ..copy
    };
    assert!(matches!(
        store
            .outbox()
            .clear_mailbox_copy_if_matches(delivery_id, packet_id, mismatched_copy),
        Err(OutboxStoreError::MailboxCopyMismatch)
    ));
    assert_eq!(
        store
            .outbox()
            .get(delivery_id)
            .unwrap()
            .unwrap()
            .mailbox_copy,
        Some(copy)
    );
    assert!(matches!(
        store.outbox().clear_mailbox_copy_if_matches(
            delivery_id,
            PacketId::from_bytes([118; 32]),
            copy,
        ),
        Err(OutboxStoreError::MailboxCopyMismatch)
    ));
    assert_eq!(
        store
            .outbox()
            .get(delivery_id)
            .unwrap()
            .unwrap()
            .mailbox_copy,
        Some(copy)
    );
}

#[test]
fn revision_refresh_is_blocked_while_mailbox_copy_remains() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let (delivery_id, _, copy) = queued_with_mailbox_copy(&store);
    let mut refresh_entropy = TwoFillEntropy::new(117, 118);
    assert!(matches!(
        store
            .outbox()
            .refresh_revision(delivery_id, &mut refresh_entropy, build_envelope),
        Err(OutboxStoreError::MailboxCopyRetirementRequired)
    ));
    let current = store.outbox().get(delivery_id).unwrap().unwrap();
    assert_eq!(current.envelope.delivery_revision, 0);
    assert_eq!(current.mailbox_copy, Some(copy));
}

#[test]
fn mailbox_copy_retirement_state_survives_restart() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let (delivery_id, packet_id, copy) = queued_with_mailbox_copy(&store);
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .outbox()
            .get(delivery_id)
            .unwrap()
            .unwrap()
            .mailbox_copy,
        Some(copy)
    );
    reopened
        .outbox()
        .clear_mailbox_copy_if_matches(delivery_id, packet_id, copy)
        .unwrap();
    drop(reopened);

    let final_store = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        final_store
            .outbox()
            .get(delivery_id)
            .unwrap()
            .unwrap()
            .mailbox_copy,
        None
    );
}

#[test]
fn revision_refresh_succeeds_after_mailbox_copy_retirement() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let (delivery_id, packet_id, copy) = queued_with_mailbox_copy(&store);
    store
        .outbox()
        .clear_mailbox_copy_if_matches(delivery_id, packet_id, copy)
        .unwrap();
    let mut refresh_entropy = TwoFillEntropy::new(117, 118);
    let refreshed = store
        .outbox()
        .refresh_revision(delivery_id, &mut refresh_entropy, build_envelope)
        .unwrap();
    assert_eq!(refreshed.envelope.delivery_revision, 1);
    assert_eq!(refreshed.mailbox_copy, None);
}

#[test]
fn stale_governance_frontier_cannot_create_outbox_revision() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let stale = [GovernanceOpId::from_bytes([123; 32])];
    let mut rejected_entropy = TwoFillEntropy::new(117, 118);
    assert!(matches!(
        store
            .outbox()
            .enqueue_new_with_payload_source_at_governance_frontier(
                sender(),
                recipient(),
                &stale,
                &mut rejected_entropy,
                |allocation, entropy| Ok((build_envelope(allocation, entropy)?, vec![1])),
            ),
        Err(OutboxStoreError::Governance(
            GovernanceStoreError::FrontierConflict { .. }
        ))
    ));
    assert!(store.outbox().pending_due(u64::MAX, 10).unwrap().is_empty());
    let mut entropy = TwoFillEntropy::new(119, 120);
    let queued = store
        .outbox()
        .enqueue_new(sender(), recipient(), &mut entropy, build_envelope)
        .unwrap();
    let mut refresh_entropy = TwoFillEntropy::new(121, 122);
    assert!(matches!(
        store.outbox().refresh_revision_at_governance_frontier(
            queued.envelope.delivery_id,
            &stale,
            &mut refresh_entropy,
            build_envelope,
        ),
        Err(OutboxStoreError::Governance(
            GovernanceStoreError::FrontierConflict { .. }
        ))
    ));
    let current = store
        .outbox()
        .get(queued.envelope.delivery_id)
        .unwrap()
        .unwrap();
    assert_eq!(current.envelope, queued.envelope);
}

#[test]
fn peer_due_query_applies_limit_after_peer_filter() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let target_peer = AccountId::from_bytes([4; 32]);
    let mut first_entropy = TwoFillEntropy::new(10, 11);
    let first = store
        .outbox()
        .enqueue_new(sender(), recipient(), &mut first_entropy, build_envelope)
        .unwrap();
    let mut target_entropy = TwoFillEntropy::new(20, 21);
    let other_sender = SenderSelector {
        account_id: AccountId::from_bytes([5; 32]),
        ..sender()
    };
    let mut other_entropy = TwoFillEntropy::new(15, 16);
    let other = store
        .outbox()
        .enqueue_new(
            other_sender,
            target_peer,
            &mut other_entropy,
            |allocation, entropy| {
                let mut envelope = build_envelope(allocation, entropy)?;
                envelope.from_account = other_sender.account_id;
                envelope.to_account = target_peer;
                envelope.packet_id = derive_packet_id(&envelope.packet_id_body()).unwrap();
                Ok(envelope)
            },
        )
        .unwrap();
    let target = store
        .outbox()
        .enqueue_new(
            sender(),
            target_peer,
            &mut target_entropy,
            |allocation, entropy| {
                let mut envelope = build_envelope(allocation, entropy)?;
                envelope.to_account = target_peer;
                envelope.packet_id = derive_packet_id(&envelope.packet_id_body()).unwrap();
                Ok(envelope)
            },
        )
        .unwrap();

    assert_eq!(
        store.outbox().pending_due(u64::MAX, 1).unwrap(),
        vec![first]
    );
    assert_eq!(
        store
            .outbox()
            .pending_due_for_peer(u64::MAX, target_peer, 1)
            .unwrap(),
        vec![other]
    );
    assert_eq!(
        store
            .outbox()
            .pending_due_for_route(u64::MAX, sender().account_id, target_peer, 1)
            .unwrap(),
        vec![target]
    );
}

#[test]
fn bounded_attempt_history_survives_restart() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut entropy = TwoFillEntropy::new(108, 109);
    let queued = store
        .outbox()
        .enqueue_new(sender(), recipient(), &mut entropy, build_envelope)
        .unwrap();
    for attempt in 1..=70_u64 {
        store
            .outbox()
            .record_attempt(
                queued.envelope.delivery_id,
                2_000 + attempt,
                3_000 + attempt,
            )
            .unwrap();
    }
    let history = store
        .outbox()
        .attempt_history(queued.envelope.delivery_id, 50)
        .unwrap();
    assert_eq!(history.len(), 50);
    assert_eq!(history[0].attempt_number, 70);
    assert_eq!(history[49].attempt_number, 21);
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    let status = reopened
        .outbox()
        .status(queued.envelope.delivery_id)
        .unwrap()
        .unwrap();
    assert_eq!(status.attempt_count, 70);
    assert_eq!(status.last_attempt_at_ms, Some(2_070));
    assert_eq!(
        reopened
            .outbox()
            .attempt_history(queued.envelope.delivery_id, 1)
            .unwrap()[0]
            .attempt_number,
        70
    );
}

#[test]
fn generic_packets_cannot_expire_or_dead_letter_by_time() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut entropy = TwoFillEntropy::new(112, 113);
    let queued = store
        .outbox()
        .enqueue_new(sender(), recipient(), &mut entropy, build_envelope)
        .unwrap();
    let delivery_id = queued.envelope.delivery_id;
    assert!(matches!(
        store.outbox().expire(delivery_id, u64::MAX),
        Err(OutboxStoreError::NotExpired)
    ));
    assert!(matches!(
        store.outbox().dead_letter(delivery_id, u64::MAX),
        Err(OutboxStoreError::NotExpired)
    ));
    assert_eq!(
        store.outbox().status(delivery_id).unwrap().unwrap().state,
        OutboxState::Pending
    );
}

#[test]
fn explicitly_expiring_packet_transitions_only_at_expiry() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut entropy = TwoFillEntropy::new(114, 115);
    let queued = store
        .outbox()
        .enqueue_new(
            sender(),
            recipient(),
            &mut entropy,
            |allocation, entropy| {
                let mut envelope = build_envelope(allocation, entropy)?;
                envelope.expires_at_ms = Some(5_000);
                envelope.packet_id = derive_packet_id(&envelope.packet_id_body())
                    .expect("derive expiring packet id");
                Ok(envelope)
            },
        )
        .unwrap();
    let delivery_id = queued.envelope.delivery_id;
    assert!(matches!(
        store.outbox().expire(delivery_id, 4_999),
        Err(OutboxStoreError::NotExpired)
    ));
    let expired = store.outbox().expire(delivery_id, 5_000).unwrap();
    assert_eq!(expired.state, OutboxState::Expired);
    assert_eq!(store.outbox().get(delivery_id).unwrap(), None);
}

#[test]
fn receipt_state_binding() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut key_entropy = TwoFillEntropy::new(120, 121);
    let device = DeviceKeyBundle::generate(1, &mut key_entropy).unwrap();
    let recipient_manifest = manifest(recipient(), &device, 1);
    let mut enqueue_entropy = TwoFillEntropy::new(122, 123);
    let queued = store
        .outbox()
        .enqueue_new_with_payload_source(
            sender(),
            recipient(),
            &mut enqueue_entropy,
            |allocation, entropy| {
                let mut envelope = build_envelope(allocation, entropy)?;
                envelope.recipient_manifest_id = recipient_manifest.manifest_id;
                envelope.packet_id = derive_packet_id(&envelope.packet_id_body()).unwrap();
                Ok((envelope, b"sealed-source".to_vec()))
            },
        )
        .unwrap();

    for invalid in [
        InvalidReceipt::Direction,
        InvalidReceipt::Revision,
        InvalidReceipt::Packet,
        InvalidReceipt::Manifest,
    ] {
        let receipt = signed_receipt(&device, &recipient_manifest, &queued.envelope, invalid);
        let verification_manifest = if invalid == InvalidReceipt::Manifest {
            manifest(recipient(), &device, 2)
        } else {
            recipient_manifest.clone()
        };
        let verified = verify_receipt_for_manifest(&receipt, &verification_manifest).unwrap();
        assert!(matches!(
            store.outbox().apply_receipt(
                verified,
                &peer_authority_guard(
                    &store,
                    queued.envelope.from_account,
                    queued.envelope.to_account,
                ),
                4_000,
            ),
            Err(OutboxStoreError::ReceiptMismatch)
        ));
        assert_eq!(
            store
                .outbox()
                .status(queued.envelope.delivery_id)
                .unwrap()
                .unwrap()
                .state,
            OutboxState::Pending
        );
    }

    let receipt = signed_receipt(
        &device,
        &recipient_manifest,
        &queued.envelope,
        InvalidReceipt::None,
    );
    let verified = verify_receipt_for_manifest(&receipt, &recipient_manifest).unwrap();
    let authority_guard = peer_authority_guard(
        &store,
        queued.envelope.from_account,
        queued.envelope.to_account,
    );
    let delivered = store
        .outbox()
        .apply_receipt(verified, &authority_guard, 4_000)
        .unwrap();
    assert_eq!(delivered.state, OutboxState::Delivered);
    assert_eq!(delivered.terminal_at_ms, Some(4_000));
    assert_eq!(
        store
            .outbox()
            .archived_received_receipt_identity(queued.envelope.delivery_id)
            .unwrap(),
        Some(hub_store::OutboxReceivedReceiptIdentity {
            delivery_revision: queued.envelope.delivery_revision,
            packet_id: queued.envelope.packet_id,
        })
    );
    let replay = verify_receipt_for_manifest(&receipt, &recipient_manifest).unwrap();
    assert_eq!(
        store
            .outbox()
            .apply_receipt(replay, &authority_guard, 5_000)
            .unwrap(),
        delivered
    );
    let altered_receipt_bytes = device
        .sign_receipt(ReceiptUnsigned {
            receipt_seq: 2,
            received_at_ms: 2_500,
            ..receipt.unsigned.clone()
        })
        .unwrap();
    assert_ne!(altered_receipt_bytes, receipt);
    let semantic_replay =
        verify_receipt_for_manifest(&altered_receipt_bytes, &recipient_manifest).unwrap();
    assert!(matches!(
        store
            .outbox()
            .apply_receipt(semantic_replay, &authority_guard, 5_100),
        Err(OutboxStoreError::ReceiptMismatch)
    ));
    assert_eq!(
        store.outbox().get(queued.envelope.delivery_id).unwrap(),
        None
    );
    assert_eq!(
        store
            .outbox()
            .payload_source(queued.envelope.delivery_id)
            .unwrap(),
        None
    );
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .outbox()
            .status(queued.envelope.delivery_id)
            .unwrap()
            .unwrap()
            .state,
        OutboxState::Delivered
    );
    reopened.outbox().audit(sender()).unwrap();
}

#[test]
fn direct_receipt_records_one_attempt_atomically() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut key_entropy = TwoFillEntropy::new(130, 131);
    let device = DeviceKeyBundle::generate(1, &mut key_entropy).unwrap();
    let recipient_manifest = manifest(recipient(), &device, 1);
    let mut enqueue_entropy = TwoFillEntropy::new(132, 133);
    let queued = store
        .outbox()
        .enqueue_new_with_payload_source(
            sender(),
            recipient(),
            &mut enqueue_entropy,
            |allocation, entropy| {
                let mut envelope = build_envelope(allocation, entropy)?;
                envelope.recipient_manifest_id = recipient_manifest.manifest_id;
                envelope.packet_id = derive_packet_id(&envelope.packet_id_body()).unwrap();
                Ok((envelope, b"sealed-source".to_vec()))
            },
        )
        .unwrap();
    let receipt = signed_receipt(
        &device,
        &recipient_manifest,
        &queued.envelope,
        InvalidReceipt::None,
    );
    let verified = verify_receipt_for_manifest(&receipt, &recipient_manifest).unwrap();
    let first = store
        .outbox()
        .apply_direct_receipt_attempt_with_historical_authority_with_outcome(
            verified,
            &recipient_manifest,
            4_000,
        )
        .unwrap();
    assert_eq!(first.status().attempt_count, 1);
    assert_eq!(first.status().last_attempt_at_ms, Some(4_000));
    let history = store
        .outbox()
        .attempt_history(queued.envelope.delivery_id, 2)
        .unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].attempt_number, 1);
    assert_eq!(history[0].attempted_at_ms, 4_000);
    assert_eq!(history[0].next_retry_at_ms, 4_000);

    let replay = verify_receipt_for_manifest(&receipt, &recipient_manifest).unwrap();
    let duplicate = store
        .outbox()
        .apply_direct_receipt_attempt_with_historical_authority_with_outcome(
            replay,
            &recipient_manifest,
            5_000,
        )
        .unwrap();
    assert_eq!(duplicate.status().attempt_count, 1);
    assert_eq!(duplicate.status().last_attempt_at_ms, Some(4_000));
    assert_eq!(
        store
            .outbox()
            .attempt_history(queued.envelope.delivery_id, 2)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn historical_manifest_receipt_settles_without_current_peer_authority() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut key_entropy = TwoFillEntropy::new(229, 230);
    let device = DeviceKeyBundle::generate(1, &mut key_entropy).unwrap();
    let recipient_manifest = manifest(recipient(), &device, 1);
    let mut enqueue_entropy = TwoFillEntropy::new(231, 232);
    let queued = store
        .outbox()
        .enqueue_new_with_payload_source(
            sender(),
            recipient(),
            &mut enqueue_entropy,
            |allocation, entropy| {
                let mut envelope = build_envelope(allocation, entropy)?;
                envelope.recipient_manifest_id = recipient_manifest.manifest_id;
                envelope.packet_id = derive_packet_id(&envelope.packet_id_body()).unwrap();
                Ok((envelope, b"sealed-source".to_vec()))
            },
        )
        .unwrap();

    let mismatched = signed_receipt(
        &device,
        &recipient_manifest,
        &queued.envelope,
        InvalidReceipt::Packet,
    );
    let mismatched = verify_receipt_for_manifest(&mismatched, &recipient_manifest).unwrap();
    assert!(matches!(
        store.outbox().apply_receipt_with_historical_authority(
            mismatched,
            &recipient_manifest,
            4_000,
        ),
        Err(OutboxStoreError::ReceiptMismatch)
    ));
    assert_eq!(
        store.outbox().get(queued.envelope.delivery_id).unwrap(),
        Some(queued.clone())
    );
    assert_eq!(
        store
            .outbox()
            .payload_source(queued.envelope.delivery_id)
            .unwrap(),
        Some(b"sealed-source".to_vec())
    );

    let receipt = signed_receipt(
        &device,
        &recipient_manifest,
        &queued.envelope,
        InvalidReceipt::None,
    );
    let delivered = store
        .outbox()
        .apply_receipt_with_historical_authority(
            verify_receipt_for_manifest(&receipt, &recipient_manifest).unwrap(),
            &recipient_manifest,
            4_100,
        )
        .unwrap();
    assert_eq!(delivered.state, OutboxState::Delivered);
    assert_eq!(delivered.terminal_at_ms, Some(4_100));
    assert_eq!(
        store
            .outbox()
            .apply_receipt_with_historical_authority(
                verify_receipt_for_manifest(&receipt, &recipient_manifest).unwrap(),
                &recipient_manifest,
                4_200,
            )
            .unwrap(),
        delivered
    );
}

/// P-MULTI-DEVICE-DM D1: every recipient device answers a fanned-out packet with its own
/// receipt. The first one delivers and stays archived; a later one from another device of
/// the recipient account is already delivered, not a mismatch.
#[test]
fn second_device_receipt_is_already_delivered() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let first = DeviceKeyBundle::generate(1, &mut TwoFillEntropy::new(140, 141)).unwrap();
    let second = DeviceKeyBundle::generate(1, &mut TwoFillEntropy::new(142, 143)).unwrap();
    let recipient_manifest = devices_manifest(recipient(), &[&first, &second], 1);
    let queued = store
        .outbox()
        .enqueue_new(
            sender(),
            recipient(),
            &mut TwoFillEntropy::new(144, 145),
            |allocation, entropy| packet_for_manifest(allocation, entropy, &recipient_manifest),
        )
        .unwrap();
    let verified = |receipt: &hub_core::receipt::Receipt| {
        verify_receipt_for_manifest(receipt, &recipient_manifest).unwrap()
    };
    let first_receipt = signed_receipt(
        &first,
        &recipient_manifest,
        &queued.envelope,
        InvalidReceipt::None,
    );
    let applied = store
        .outbox()
        .apply_direct_receipt_attempt_with_historical_authority_with_outcome(
            verified(&first_receipt),
            &recipient_manifest,
            4_000,
        )
        .unwrap();
    assert!(matches!(applied, OutboxReceiptApplyOutcome::Applied { .. }));

    let second_receipt = second
        .sign_receipt(ReceiptUnsigned {
            receiving_device: second.device_id(),
            receiving_device_generation: second.generation(),
            received_at_ms: 2_100,
            ..first_receipt.unsigned.clone()
        })
        .unwrap();
    let later = store
        .outbox()
        .apply_direct_receipt_attempt_with_historical_authority_with_outcome(
            verified(&second_receipt),
            &recipient_manifest,
            4_100,
        )
        .unwrap();
    assert!(matches!(
        later,
        OutboxReceiptApplyOutcome::AlreadyDelivered { .. }
    ));
    assert_eq!(later.status(), applied.status());
    let guard = peer_authority_guard(
        &store,
        queued.envelope.from_account,
        queued.envelope.to_account,
    );
    assert!(matches!(
        store
            .outbox()
            .apply_receipt_with_outcome(verified(&second_receipt), &guard, 4_200)
            .unwrap(),
        OutboxReceiptApplyOutcome::AlreadyDelivered { .. }
    ));

    // The first receipt stays archived: it replays as delivered, while a different
    // receipt from that same device is still a mismatch.
    assert!(matches!(
        store
            .outbox()
            .apply_receipt_with_historical_authority_with_outcome(
                verified(&first_receipt),
                &recipient_manifest,
                4_300,
            )
            .unwrap(),
        OutboxReceiptApplyOutcome::AlreadyDelivered { .. }
    ));
    let altered = first
        .sign_receipt(ReceiptUnsigned {
            receipt_seq: 2,
            ..first_receipt.unsigned.clone()
        })
        .unwrap();
    assert!(matches!(
        store.outbox().apply_receipt_with_historical_authority(
            verified(&altered),
            &recipient_manifest,
            4_400,
        ),
        Err(OutboxStoreError::ReceiptMismatch)
    ));
    assert_eq!(
        store
            .outbox()
            .archived_received_receipt_identity(queued.envelope.delivery_id)
            .unwrap(),
        Some(hub_store::OutboxReceivedReceiptIdentity {
            delivery_revision: queued.envelope.delivery_revision,
            packet_id: queued.envelope.packet_id,
        })
    );
    let status = store
        .outbox()
        .status(queued.envelope.delivery_id)
        .unwrap()
        .unwrap();
    assert_eq!(status.state, OutboxState::Delivered);
    assert_eq!(status.attempt_count, 1);
    assert_eq!(status.terminal_at_ms, Some(4_000));
    store.outbox().audit(sender()).unwrap();
}

/// A later receipt for a delivered packet settles only from the recipient account: one that
/// names another account is a mismatch, and one claiming the recipient account but signed
/// by a device outside its manifest fails authority.
#[test]
fn receipt_from_another_account_is_still_refused() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let device = DeviceKeyBundle::generate(1, &mut TwoFillEntropy::new(146, 147)).unwrap();
    let outsider = DeviceKeyBundle::generate(1, &mut TwoFillEntropy::new(148, 149)).unwrap();
    let recipient_manifest = manifest(recipient(), &device, 1);
    let other_account = AccountId::from_bytes([97; 32]);
    let other_manifest = manifest(other_account, &outsider, 1);
    let queued = store
        .outbox()
        .enqueue_new(
            sender(),
            recipient(),
            &mut TwoFillEntropy::new(150, 151),
            |allocation, entropy| packet_for_manifest(allocation, entropy, &recipient_manifest),
        )
        .unwrap();
    let receipt = signed_receipt(
        &device,
        &recipient_manifest,
        &queued.envelope,
        InvalidReceipt::None,
    );
    let delivered = store
        .outbox()
        .apply_receipt_with_historical_authority(
            verify_receipt_for_manifest(&receipt, &recipient_manifest).unwrap(),
            &recipient_manifest,
            4_000,
        )
        .unwrap();
    assert_eq!(delivered.state, OutboxState::Delivered);

    let other_receipt = outsider
        .sign_receipt(ReceiptUnsigned {
            receiver_account: other_account,
            receiving_device: outsider.device_id(),
            receiving_device_generation: outsider.generation(),
            recipient_manifest_id: other_manifest.manifest_id,
            ..receipt.unsigned.clone()
        })
        .unwrap();
    assert!(matches!(
        store.outbox().apply_receipt_with_historical_authority(
            verify_receipt_for_manifest(&other_receipt, &other_manifest).unwrap(),
            &other_manifest,
            4_100,
        ),
        Err(OutboxStoreError::ReceiptMismatch)
    ));

    // Verified against a manifest that wrongly lists the outsider under the recipient
    // account; the store checks it against the real one.
    let forged_manifest = manifest(recipient(), &outsider, 1);
    let forged = outsider
        .sign_receipt(ReceiptUnsigned {
            receiving_device: outsider.device_id(),
            receiving_device_generation: outsider.generation(),
            recipient_manifest_id: forged_manifest.manifest_id,
            ..receipt.unsigned.clone()
        })
        .unwrap();
    assert!(matches!(
        store.outbox().apply_receipt_with_historical_authority(
            verify_receipt_for_manifest(&forged, &forged_manifest).unwrap(),
            &recipient_manifest,
            4_200,
        ),
        Err(OutboxStoreError::ReceiptAuthorityMismatch)
    ));
    assert_eq!(
        store
            .outbox()
            .status(queued.envelope.delivery_id)
            .unwrap()
            .unwrap(),
        delivered
    );
}

#[test]
fn receipt_guard_account_mismatch_leaves_pending_state_unchanged() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut key_entropy = TwoFillEntropy::new(124, 125);
    let device = DeviceKeyBundle::generate(1, &mut key_entropy).unwrap();
    let recipient_manifest = manifest(recipient(), &device, 1);
    let mut enqueue_entropy = TwoFillEntropy::new(126, 127);
    let queued = store
        .outbox()
        .enqueue_new_with_payload_source(
            sender(),
            recipient(),
            &mut enqueue_entropy,
            |allocation, entropy| {
                let mut envelope = build_envelope(allocation, entropy)?;
                envelope.recipient_manifest_id = recipient_manifest.manifest_id;
                envelope.packet_id = derive_packet_id(&envelope.packet_id_body()).unwrap();
                Ok((envelope, b"sealed-source".to_vec()))
            },
        )
        .unwrap();
    let receipt = signed_receipt(
        &device,
        &recipient_manifest,
        &queued.envelope,
        InvalidReceipt::None,
    );
    let verified = verify_receipt_for_manifest(&receipt, &recipient_manifest).unwrap();
    let mismatched_guard = peer_authority_guard(
        &store,
        queued.envelope.from_account,
        AccountId::from_bytes([99; 32]),
    );

    assert!(matches!(
        store
            .outbox()
            .apply_receipt(verified, &mismatched_guard, 4_000),
        Err(OutboxStoreError::PeerGovernanceGuardMismatch)
    ));
    assert_eq!(
        store.outbox().get(queued.envelope.delivery_id).unwrap(),
        Some(queued.clone())
    );
    assert_eq!(
        store
            .outbox()
            .payload_source(queued.envelope.delivery_id)
            .unwrap(),
        Some(b"sealed-source".to_vec())
    );
    assert_eq!(
        store
            .outbox()
            .archived_received_receipt_identity(queued.envelope.delivery_id)
            .unwrap(),
        None
    );
}

#[test]
fn stale_manifest_revision_receipt_completes_logical_delivery() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut key_entropy = TwoFillEntropy::new(124, 125);
    let device = DeviceKeyBundle::generate(1, &mut key_entropy).unwrap();
    let recipient_manifest = manifest(recipient(), &device, 1);
    let refreshed_manifest = manifest(recipient(), &device, 2);
    let mut first_entropy = TwoFillEntropy::new(126, 127);
    let first = store
        .outbox()
        .enqueue_new(
            sender(),
            recipient(),
            &mut first_entropy,
            |allocation, entropy| packet_for_manifest(allocation, entropy, &recipient_manifest),
        )
        .unwrap();
    let mut refresh_entropy = TwoFillEntropy::new(128, 129);
    let refreshed = store
        .outbox()
        .refresh_revision(
            first.envelope.delivery_id,
            &mut refresh_entropy,
            |allocation, entropy| packet_for_manifest(allocation, entropy, &refreshed_manifest),
        )
        .unwrap();
    assert_eq!(refreshed.envelope.delivery_revision, 1);
    assert_eq!(refreshed.envelope.packet_seq, first.envelope.packet_seq + 1);
    assert_ne!(refreshed.envelope.nonce, first.envelope.nonce);
    assert_ne!(
        refreshed.envelope.recipient_manifest_id,
        first.envelope.recipient_manifest_id
    );
    assert_eq!(
        store
            .outbox()
            .get(first.envelope.delivery_id)
            .unwrap()
            .unwrap()
            .envelope,
        refreshed.envelope
    );

    let stale_receipt = signed_receipt(
        &device,
        &recipient_manifest,
        &first.envelope,
        InvalidReceipt::None,
    );
    let verified = verify_receipt_for_manifest(&stale_receipt, &recipient_manifest).unwrap();
    assert_eq!(
        store
            .outbox()
            .apply_receipt(
                verified,
                &peer_authority_guard(
                    &store,
                    first.envelope.from_account,
                    first.envelope.to_account,
                ),
                4_000,
            )
            .unwrap()
            .state,
        OutboxState::Delivered
    );
    assert_eq!(
        store.outbox().get(first.envelope.delivery_id).unwrap(),
        None
    );
    store.outbox().audit(sender()).unwrap();
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .outbox()
            .status(first.envelope.delivery_id)
            .unwrap()
            .unwrap()
            .state,
        OutboxState::Delivered
    );
}

#[test]
fn failed_refresh_rolls_back_revision_identity_allocation() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut first_entropy = TwoFillEntropy::new(130, 131);
    let first = store
        .outbox()
        .enqueue_new(sender(), recipient(), &mut first_entropy, build_envelope)
        .unwrap();
    let mut failed_entropy = TwoFillEntropy::new(132, 133);
    assert!(matches!(
        store.outbox().refresh_revision(
            first.envelope.delivery_id,
            &mut failed_entropy,
            |_allocation, _entropy| Err(hub_crypto::CryptoError::PayloadEncryptionFailed),
        ),
        Err(OutboxStoreError::Crypto(
            hub_crypto::CryptoError::PayloadEncryptionFailed
        ))
    ));
    let mut successful_entropy = TwoFillEntropy::new(134, 135);
    let refreshed = store
        .outbox()
        .refresh_revision(
            first.envelope.delivery_id,
            &mut successful_entropy,
            build_envelope,
        )
        .unwrap();
    assert_eq!(refreshed.envelope.delivery_revision, 1);
    assert_eq!(refreshed.envelope.packet_seq, 2);
    store.outbox().audit(sender()).unwrap();
}

#[test]
fn revision_quota_and_multi_revision_cancel_are_bounded() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(Some(temp.path())).unwrap();
    let mut first_entropy = TwoFillEntropy::new(136, 137);
    let first = store
        .outbox()
        .enqueue_new(sender(), recipient(), &mut first_entropy, build_envelope)
        .unwrap();
    for revision in 1..8_u8 {
        let mut entropy = TwoFillEntropy::new(170 + revision, 180 + revision);
        let refreshed = store
            .outbox()
            .refresh_revision(first.envelope.delivery_id, &mut entropy, build_envelope)
            .unwrap();
        assert_eq!(refreshed.envelope.delivery_revision, u32::from(revision));
    }
    let mut over_quota = TwoFillEntropy::new(160, 161);
    assert!(matches!(
        store.outbox().refresh_revision(
            first.envelope.delivery_id,
            &mut over_quota,
            build_envelope,
        ),
        Err(OutboxStoreError::RevisionQuotaExceeded)
    ));
    assert_eq!(
        store
            .outbox()
            .get(first.envelope.delivery_id)
            .unwrap()
            .unwrap()
            .envelope
            .delivery_revision,
        7
    );
    assert_eq!(
        store
            .outbox()
            .cancel(first.envelope.delivery_id, 9_000)
            .unwrap()
            .state,
        OutboxState::Cancelled
    );
    store.outbox().audit(sender()).unwrap();
    drop(store);

    let reopened = Store::open(Some(temp.path())).unwrap();
    assert_eq!(
        reopened
            .outbox()
            .status(first.envelope.delivery_id)
            .unwrap()
            .unwrap()
            .state,
        OutboxState::Cancelled
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InvalidReceipt {
    None,
    Direction,
    Revision,
    Packet,
    Manifest,
}

fn signed_receipt(
    device: &DeviceKeyBundle,
    recipient_manifest: &DeviceManifest,
    envelope: &PacketEnvelope,
    invalid: InvalidReceipt,
) -> hub_core::receipt::Receipt {
    let alternate_manifest = manifest(recipient(), device, 2);
    device
        .sign_receipt(ReceiptUnsigned {
            version: WireVersion::new(),
            delivery_id: envelope.delivery_id,
            delivery_revision: if invalid == InvalidReceipt::Revision {
                envelope.delivery_revision + 1
            } else {
                envelope.delivery_revision
            },
            packet_id: if invalid == InvalidReceipt::Packet {
                PacketId::from_bytes([99; 32])
            } else {
                envelope.packet_id
            },
            sender_account: if invalid == InvalidReceipt::Direction {
                AccountId::from_bytes([98; 32])
            } else {
                envelope.from_account
            },
            receiver_account: envelope.to_account,
            receiving_device: device.device_id(),
            receiving_device_generation: device.generation(),
            recipient_manifest_id: if invalid == InvalidReceipt::Manifest {
                alternate_manifest.manifest_id
            } else {
                recipient_manifest.manifest_id
            },
            receipt_seq: 1,
            status: ReceiptStatus::RECEIVED,
            received_at_ms: 2_000,
            ext: Default::default(),
        })
        .unwrap()
}

fn packet_for_manifest(
    allocation: hub_store::OutboxAllocation,
    entropy: &mut impl hub_crypto::EntropySource,
    manifest: &DeviceManifest,
) -> Result<PacketEnvelope, hub_crypto::CryptoError> {
    let mut envelope = build_envelope(allocation, entropy)?;
    envelope.recipient_manifest_id = manifest.manifest_id;
    envelope.packet_id = derive_packet_id(&envelope.packet_id_body()).unwrap();
    Ok(envelope)
}

fn manifest(account_id: AccountId, device: &DeviceKeyBundle, generation: u32) -> DeviceManifest {
    devices_manifest(account_id, &[device], generation)
}

fn devices_manifest(
    account_id: AccountId,
    devices: &[&DeviceKeyBundle],
    generation: u32,
) -> DeviceManifest {
    let mut entries = devices
        .iter()
        .map(|device| ActiveDeviceEntry {
            device_id: device.device_id(),
            device_generation: device.generation(),
            signing_public_key: device.signing_key().public_key(),
            encryption_public_key: device.encryption_key().public_key(),
            iroh_endpoint_id: IrohEndpointId::from_bytes(*device.device_id().as_bytes()),
        })
        .collect::<Vec<_>>();
    entries.sort_unstable_by_key(|entry| entry.device_id);
    let id_body = ManifestIdBody {
        version: WireVersion::new(),
        account_id,
        generation,
        governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
        active_devices: ActiveDevices::new(entries).unwrap(),
        mailbox_inbox_id: MailboxInboxId::from_bytes([5; 32]),
    };
    DeviceManifest {
        version: WireVersion::new(),
        manifest_id: derive_manifest_id(&id_body).unwrap(),
        id_body,
    }
}
