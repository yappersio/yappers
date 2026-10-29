//! Ticket backoff survives a restart and unfrozen work has an explicit expiry state.
#![allow(clippy::unwrap_used)]

use super::*;
use hub_core::ids::{AccountId, DeliveryId};
use hub_store::mailbox::send_intent::{CompactSend, MAX_UNFROZEN_AGE_MS, SendKey};

fn draft() -> CompactSend {
    CompactSend::new(
        SendKey {
            account: AccountId::from_bytes([1; 32]),
            logical_id: DeliveryId::from_bytes([2; 16]),
            revision: 0,
            kind: InnerKind::PACKET,
        },
        AccountId::from_bytes([3; 32]),
        DeliveryId::from_bytes([2; 16]),
        1000,
        [4; 32],
    )
    .unwrap()
}
fn opportunity(now_ms: u64) -> SendOpportunity {
    SendOpportunity {
        now_ms,
        live_link: false,
        live_started_at_ms: None,
        authority_ready: 0,
    }
}

#[test]
fn ticket_backoff_is_persisted_clamped_and_honored_after_reopen() {
    let temp = tempfile::tempdir().unwrap();
    let store = hub_store::Store::open(Some(temp.path())).unwrap();
    let draft = draft();
    let row = store.mailbox().insert_compact_send(&draft).unwrap();
    assert_eq!(
        next_work(&row, opportunity(1000)).unwrap(),
        vec![SendWork::RefreshTicket]
    );
    let waiting = ticket_refresh_failed(&row, 1000, 10_000).unwrap();
    store
        .mailbox()
        .transition_send(draft.key(), row.generation, &waiting)
        .unwrap();
    drop(store);
    let store = hub_store::Store::open(Some(temp.path())).unwrap();
    let loaded = store.mailbox().load_send(draft.key()).unwrap().unwrap().row;
    assert_eq!(
        next_work(&loaded, opportunity(1000)).unwrap(),
        vec![SendWork::WaitUntil(11000)]
    );
    assert_eq!(
        next_work(&loaded, opportunity(11000)).unwrap(),
        vec![SendWork::RefreshTicket]
    );
    assert_eq!(
        ticket_refresh_failed(&loaded, 11000, u64::MAX)
            .unwrap()
            .due_at_ms,
        11000 + MAX_TICKET_REFRESH_BACKOFF_MS
    );
    assert_eq!(
        ticket_refresh_failed(&row, 1000, 0).unwrap().due_at_ms,
        2000
    );
}

#[test]
fn an_unfrozen_intrinsically_expired_message_becomes_expired_without_inventing_a_copy_deadline() {
    let mut row = draft().row().clone();
    row.intrinsic_expiry_ms = Some(1500);
    assert!(expire(&row, 1499).is_err());
    let waiting = ticket_refresh_failed(&row, 1000, 10_000).unwrap();
    assert_eq!(waiting.due_at_ms, 1500);
    let expired = expire(&waiting, 1500).unwrap();
    assert_eq!(expired.phase, SendPhase::EXPIRED);
    assert_eq!(expired.progress, DeliveryProgress::SENDING);
    assert!(expired.not_after.is_none());
    assert!(expired.inner_hash.is_none());
    assert!(next_work(&expired, opportunity(1500)).unwrap().is_empty());
    assert_eq!(
        ticket_refresh_failed(&row, 1500, 10_000).unwrap().phase,
        SendPhase::EXPIRED
    );
}

#[test]
fn a_peer_that_never_publishes_a_ticket_still_has_a_finite_wait_horizon() {
    let row = draft().row().clone();
    let expired = expire(&row, row.created_at_ms + MAX_UNFROZEN_AGE_MS).unwrap();
    assert_eq!(expired.phase, SendPhase::EXPIRED);
    assert!(
        next_work(&row, opportunity(row.created_at_ms + MAX_UNFROZEN_AGE_MS))
            .unwrap()
            .is_empty()
    );
}
