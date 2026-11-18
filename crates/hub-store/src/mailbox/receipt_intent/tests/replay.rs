//! Retained receipt replay applies the same exact-entry reducer without any transport feedback.

use super::*;
use crate::mailbox::test_support::{Entropy, Fixture, authorize};
use hub_core::mailbox::storage_types::{
    client_receive::ClientReceiptEvidence, client_send::DeliveryProgress,
};
use hub_crypto::DeviceKeyBundle;
mod failure;
mod fixture;
use fixture::*;

#[test]
fn understood_signed_evidence_settles_after_transport_expiry_without_ack_or_receipt() {
    let f = Fixture::new();
    let case = accepted(&f, false);
    retain_old(&f, &case);
    let claimed = claim(&f);
    assert_eq!(
        claimed.row().receipt.as_bytes(),
        case.evidence.receipt.as_bytes()
    );
    assert_eq!(
        claimed.row().authority.as_bytes(),
        case.evidence.authority.as_bytes()
    );
    assert_eq!(claimed.row().not_after, 500_000);
    let before = storage_usage(&f);
    let prepared = f
        .store
        .mailbox()
        .prepare_receipt_replay(claimed, &f.local.device)
        .unwrap();
    let result = f.store.mailbox().commit_receipt_replay(prepared).unwrap();
    assert_eq!(result.applied, 1);
    assert!(!result.retained_unknown);
    assert!(evidence_bytes(&f, &case).is_none());
    assert_eq!(storage_usage(&f).rows, before.rows - 1);
    assert_eq!(
        f.store
            .mailbox()
            .load_send(case.key)
            .unwrap()
            .unwrap()
            .row
            .progress,
        DeliveryProgress::READ
    );
    no_feedback(&f);
}

#[test]
fn future_entries_keep_exact_signatures_even_fields_and_horizon_after_known_siblings_replay() {
    let f = Fixture::new();
    let case = accepted(&f, true);
    retain_old(&f, &case);
    let prepared = f
        .store
        .mailbox()
        .prepare_receipt_replay(claim(&f), &f.local.device)
        .unwrap();
    let result = f.store.mailbox().commit_receipt_replay(prepared).unwrap();
    assert_eq!(result.applied, 1);
    assert!(result.retained_unknown);
    let bytes = evidence_bytes(&f, &case).unwrap();
    assert!(bytes.ends_with(&[3, 2, 1, 77]));
    let row: ClientReceiptEvidence = decode_canonical_body(&bytes).unwrap();
    assert!(row.receipt == case.evidence.receipt);
    assert!(row.authority == case.evidence.authority);
    assert_eq!(row.not_after, case.evidence.not_after);
    assert_eq!(row.format_level, hub_core::FORMAT_LEVEL);
    assert!(
        f.store
            .mailbox()
            .claim_receipt_evidence(f.local.account(), None)
            .unwrap()
            .entries
            .is_empty()
    );
    no_feedback(&f);
}

#[test]
fn changed_exact_evidence_or_current_peer_authority_aborts_semantic_replay_without_feedback() {
    for authority_change in [false, true] {
        let f = Fixture::new();
        let mut case = accepted(&f, false);
        retain_old(&f, &case);
        let prepared = f
            .store
            .mailbox()
            .prepare_receipt_replay(claim(&f), &f.local.device)
            .unwrap();
        let before = f
            .store
            .mailbox()
            .load_send(case.key)
            .unwrap()
            .unwrap()
            .row
            .generation;
        if authority_change {
            let next = DeviceKeyBundle::generate(1, &mut Entropy(170)).unwrap();
            let operation = authorize(
                &f.peer.root,
                &next,
                hub_crypto::IrohEndpointSecret::from_bytes([171; 32]).endpoint_id(),
                f.peer.authority.governance_heads().to_vec(),
                1,
            );
            let mut operations = f.peer.authority.operations().to_vec();
            operations.push(operation);
            let authority =
                hub_viewbase::ValidatedMailboxAuthority::validate(f.peer.account(), operations)
                    .unwrap();
            let update = f
                .store
                .mailbox()
                .prepare_control_authority(f.local.account(), authority)
                .unwrap();
            f.store.mailbox().install_control_authority(update).unwrap();
        } else {
            // FORMAT_LEVEL 1 leaves only the level-0 floor below it, so setting the level
            // alone no longer changes the encoded row. Also change the immutable horizon,
            // or this case would replay identical bytes instead of proving the CAS.
            case.evidence.format_level = hub_core::FORMAT_LEVEL.saturating_sub(1);
            case.evidence.not_after += 1;
            retain_old(&f, &case);
        }
        assert!(matches!(
            f.store.mailbox().commit_receipt_replay(prepared),
            Err(MailboxError::StateChanged)
        ));
        assert_eq!(
            f.store
                .mailbox()
                .load_send(case.key)
                .unwrap()
                .unwrap()
                .row
                .generation,
            before
        );
        assert!(evidence_bytes(&f, &case).is_some());
        no_feedback(&f);
        let retry = f
            .store
            .mailbox()
            .prepare_receipt_replay(claim(&f), &f.local.device)
            .unwrap();
        assert!(
            !f.store
                .mailbox()
                .commit_receipt_replay(retry)
                .unwrap()
                .retained_unknown
        );
        assert!(evidence_bytes(&f, &case).is_none());
    }
}

#[test]
fn modified_signed_receipt_proof_is_retained_but_grants_no_semantic_replay() {
    let f = Fixture::new();
    let mut case = accepted(&f, false);
    let mut authority = case.evidence.authority.decode().unwrap();
    authority.artifact_hash = [255; 32];
    case.evidence.authority = hub_core::codec::CanonicalBytes::from_value(&authority).unwrap();
    retain_old(&f, &case);
    let before = f
        .store
        .mailbox()
        .load_send(case.key)
        .unwrap()
        .unwrap()
        .row
        .generation;
    assert!(matches!(
        f.store
            .mailbox()
            .prepare_receipt_replay(claim(&f), &f.local.device),
        Err(MailboxError::Crypto(_))
    ));
    assert!(evidence_bytes(&f, &case).is_some());
    assert_eq!(
        f.store
            .mailbox()
            .load_send(case.key)
            .unwrap()
            .unwrap()
            .row
            .generation,
        before
    );
    no_feedback(&f);
}

fn storage_usage(
    f: &Fixture,
) -> hub_core::mailbox::storage_types::client_receive::ClientReceiveUsage {
    let read = f.store.database().begin_read().unwrap();
    decode_canonical_body(
        read.open_table(schema::MAILBOX_RECEIVE_USAGE)
            .unwrap()
            .get(b"global".as_slice())
            .unwrap()
            .unwrap()
            .value(),
    )
    .unwrap()
}
