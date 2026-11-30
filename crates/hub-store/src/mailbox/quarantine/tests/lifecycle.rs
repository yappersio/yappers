//! Peer isolation and expiry return optional custody capacity without halting receives.

use super::*;
use crate::mailbox::test_support::{Fixture, install_receive_grants};
use hub_crypto::mailbox::MailboxSecret;

#[test]
fn a_contacts_1025_bad_copies_are_bounded_rejected_and_do_not_pause_another_peer() {
    let f = Fixture::new();
    install_receive_grants(&f);
    let server = Fixture::stores()[0];
    let secret = MailboxSecret::from_bytes([37; 32].into());
    let grant = secret
        .grant_id(
            server,
            f.local
                .mnemonic
                .derive_mailbox_root(server)
                .unwrap()
                .allocation(),
            f.peer.account(),
        )
        .unwrap();
    for id in 0..1025 {
        let mut body = copy(id).decode().unwrap();
        let mut header = body.header.decode().unwrap();
        header.grant_id = grant;
        body.header = CanonicalBytes::from_value(&header).unwrap();
        f.store
            .mailbox()
            .quarantine_copy(
                f.local.account(),
                server,
                &CanonicalBytes::from_value(&body).unwrap(),
                QuarantineState::INTEGRITY_BLOCKED,
                1,
            )
            .unwrap();
    }
    let read = f.store.database().begin_read().unwrap();
    let usage: hub_core::mailbox::storage_types::client_receive::ClientReceiveUsage =
        decode_canonical_body(
            read.open_table(schema::MAILBOX_QUARANTINE_USAGE)
                .unwrap()
                .get(storage::QUARANTINE.key)
                .unwrap()
                .unwrap()
                .value(),
        )
        .unwrap();
    assert_eq!(usage.rows, MAX_QUARANTINE_PER_GRANT);
    let mut other = copy(2000).decode().unwrap();
    let mut header = other.header.decode().unwrap();
    header.grant_id = GrantId::from_bytes([91; 16]);
    other.header = CanonicalBytes::from_value(&header).unwrap();
    f.store
        .mailbox()
        .quarantine_copy(
            f.local.account(),
            server,
            &CanonicalBytes::from_value(&other).unwrap(),
            QuarantineState::PENDING_KEYS,
            1,
        )
        .unwrap();
    let plan = f
        .store
        .mailbox()
        .plan_receive(f.local.account(), server, &[CopyId::from_bytes([92; 32])])
        .unwrap();
    assert!(plan.can_get);
    assert_eq!(plan.missing.len(), 1);
    assert!(
        plan.acknowledgements
            .iter()
            .all(|a| a.decode().unwrap().disposition
                == hub_core::mailbox::inbox::AckDisposition::REJECTED)
    );
    assert_eq!(plan.acknowledgements.len(), 64);
    let page = f
        .store
        .mailbox()
        .cleanup_receive_evidence(
            f.local.account(),
            EvidencePool::Contact,
            10_000_001 + hub_core::limits::ALLOWED_CLOCK_SKEW_MS,
            None,
        )
        .unwrap();
    assert_eq!(page.removed, 64);
    assert!(page.next.is_some());
}

/// CLK-A18: a receiver whose clock runs behind holds a friend's copies as not due. Past the
/// grant's share the next one is deferred at the store, never rejected, and it is fetched again
/// once a held copy came due and left room.
#[test]
fn not_due_copies_past_a_grants_share_are_deferred_never_rejected() {
    let f = Fixture::new();
    install_receive_grants(&f);
    let server = Fixture::stores()[0];
    let secret = MailboxSecret::from_bytes([37; 32].into());
    let grant = secret
        .grant_id(
            server,
            f.local
                .mnemonic
                .derive_mailbox_root(server)
                .unwrap()
                .allocation(),
            f.peer.account(),
        )
        .unwrap();
    let granted = |id: u32| {
        let mut body = copy(id).decode().unwrap();
        let mut header = body.header.decode().unwrap();
        header.grant_id = grant;
        body.header = CanonicalBytes::from_value(&header).unwrap();
        CanonicalBytes::from_value(&body).unwrap()
    };
    let id_of = |copy: &CanonicalBytes<Copy, 278762>| {
        copy.decode().unwrap().header.decode().unwrap().copy_id
    };
    for id in 0..MAX_QUARANTINE_PER_GRANT {
        f.store
            .mailbox()
            .hold_copy_until_due(f.local.account(), server, &granted(id), 50_000, 1)
            .unwrap();
    }
    let over = granted(MAX_QUARANTINE_PER_GRANT);
    let held = f
        .store
        .mailbox()
        .hold_copy_until_due(f.local.account(), server, &over, 50_000, 1);
    assert!(matches!(held, Err(MailboxError::Capacity(_))), "{held:?}");
    let plan = f
        .store
        .mailbox()
        .plan_receive(f.local.account(), server, &[id_of(&over)])
        .unwrap();
    assert!(
        plan.missing.is_empty(),
        "deferred: no GET while the share is full"
    );
    assert!(
        plan.acknowledgements.is_empty(),
        "a copy only dated ahead is never rejected"
    );
    f.store
        .mailbox()
        .clear_quarantine(f.local.account(), server, id_of(&granted(0)))
        .unwrap();
    let plan = f
        .store
        .mailbox()
        .plan_receive(f.local.account(), server, &[id_of(&over)])
        .unwrap();
    assert_eq!(
        plan.missing,
        vec![id_of(&over)],
        "fetched again once there is room"
    );
}

/// CLK-A18 review: past a friend's full share, a not-due copy waits at the store as long as it
/// can still be delivered: one due a day and a half out is deferred, never rejected. Only one
/// due beyond the longest lifetime a store gives a copy, which no store keeps that long, is
/// refused at once.
#[test]
fn a_not_due_copy_past_a_full_share_is_refused_only_when_undeliverable() {
    let f = Fixture::new();
    install_receive_grants(&f);
    let server = Fixture::stores()[0];
    let secret = MailboxSecret::from_bytes([37; 32].into());
    let grant = secret
        .grant_id(
            server,
            f.local
                .mnemonic
                .derive_mailbox_root(server)
                .unwrap()
                .allocation(),
            f.peer.account(),
        )
        .unwrap();
    let max_lifetime = hub_core::mailbox::provisioning::MAX_RETENTION_MS;
    let granted = |id: u32| {
        let mut body = copy(id).decode().unwrap();
        let mut header = body.header.decode().unwrap();
        header.grant_id = grant;
        header.not_after = max_lifetime + 10 * DAY;
        body.header = CanonicalBytes::from_value(&header).unwrap();
        CanonicalBytes::from_value(&body).unwrap()
    };
    let id_of = |copy: &CanonicalBytes<Copy, 278762>| {
        copy.decode().unwrap().header.decode().unwrap().copy_id
    };
    for id in 0..MAX_QUARANTINE_PER_GRANT {
        f.store
            .mailbox()
            .hold_copy_until_due(f.local.account(), server, &granted(id), 50_000, 1)
            .unwrap();
    }
    let honest = granted(MAX_QUARANTINE_PER_GRANT);
    let held = f.store.mailbox().hold_copy_until_due(
        f.local.account(),
        server,
        &honest,
        1 + 3 * DAY / 2,
        1,
    );
    assert!(matches!(held, Err(MailboxError::Capacity(_))), "{held:?}");
    let plan = f
        .store
        .mailbox()
        .plan_receive(f.local.account(), server, &[id_of(&honest)])
        .unwrap();
    assert!(plan.missing.is_empty(), "deferred at the store");
    assert!(plan.acknowledgements.is_empty(), "never rejected");

    let undeliverable = granted(MAX_QUARANTINE_PER_GRANT + 1);
    f.store
        .mailbox()
        .hold_copy_until_due(
            f.local.account(),
            server,
            &undeliverable,
            1 + max_lifetime + DAY,
            1,
        )
        .unwrap();
    let plan = f
        .store
        .mailbox()
        .plan_receive(f.local.account(), server, &[id_of(&undeliverable)])
        .unwrap();
    assert_eq!(plan.acknowledgements.len(), 1);
    assert_eq!(
        plan.acknowledgements[0].decode().unwrap().disposition,
        hub_core::mailbox::inbox::AckDisposition::REJECTED
    );
}

const DAY: u64 = 24 * 60 * 60 * 1_000;

#[test]
fn expiry_prunes_pending_and_integrity_rows_without_retrying_them() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let account = AccountId::from_bytes([1; 32]);
    let server = StoreId::from_bytes([2; 16]);
    for (id, state) in [
        (1, QuarantineState::PENDING_KEYS),
        (2, QuarantineState::INTEGRITY_BLOCKED),
    ] {
        store
            .mailbox()
            .quarantine_copy(account, server, &copy(id), state, 1)
            .unwrap();
    }
    let now = 10_000_001 + hub_core::limits::ALLOWED_CLOCK_SKEW_MS;
    assert!(
        store
            .mailbox()
            .claim_quarantine_due(account, now, 64)
            .unwrap()
            .is_empty()
    );
    let page = store
        .mailbox()
        .cleanup_receive_evidence(account, EvidencePool::Contact, now, None)
        .unwrap();
    assert_eq!(page.removed, 2);
    assert_eq!(page.issues, 0);
    assert!(
        store
            .mailbox()
            .plan_receive(
                account,
                server,
                &[copy(1).decode().unwrap().header.decode().unwrap().copy_id]
            )
            .unwrap()
            .can_get
    );
}
