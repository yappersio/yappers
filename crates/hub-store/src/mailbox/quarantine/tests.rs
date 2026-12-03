//! Quarantine refuses new custody at its cap and never creates a holder ACK.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
mod claims;
mod fetch_evidence;
mod lifecycle;
mod scan;
use hub_core::{
    bounded::BoundedBytes,
    mailbox::{
        copy::{CopyHeader, SizeClass, Wake, ciphertext_size},
        ids::GrantId,
    },
};

fn copy(id: u32) -> CanonicalBytes<Copy, 278762> {
    let mut bytes = [0; 32];
    bytes[..4].copy_from_slice(&id.to_be_bytes());
    CanonicalBytes::from_value(&Copy {
        header: CanonicalBytes::from_value(&CopyHeader {
            copy_id: CopyId::from_bytes(bytes),
            grant_id: GrantId::from_bytes([(id / 64 + 3) as u8; 16]),
            epoch: 1,
            not_after: 10_000_000,
            wake: Wake::NONE,
            size_class: SizeClass::KIB_1,
            ext: Default::default(),
        })
        .unwrap(),
        enc: [4; 32],
        ciphertext: BoundedBytes::new(vec![5; ciphertext_size(SizeClass::KIB_1).unwrap()]).unwrap(),
        ext: Default::default(),
    })
    .unwrap()
}

#[test]
fn pending_keys_are_claimed_once_per_retry_and_create_no_ack() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let account = AccountId::from_bytes([1; 32]);
    let server = StoreId::from_bytes([2; 16]);
    let copy = copy(1);
    let id = copy.decode().unwrap().header.decode().unwrap().copy_id;
    store
        .mailbox()
        .quarantine_copy(account, server, &copy, QuarantineState::PENDING_KEYS, 10)
        .unwrap();
    assert!(
        store
            .mailbox()
            .claim_quarantine_due(account, 30009, 64)
            .unwrap()
            .is_empty()
    );
    let claimed = store
        .mailbox()
        .claim_quarantine_due(account, 30010, 64)
        .unwrap();
    assert_eq!(claimed.len(), 1);
    assert!(claimed[0].copy == copy);
    assert!(
        store
            .mailbox()
            .claim_quarantine_due(account, 30010, 64)
            .unwrap()
            .is_empty()
    );
    let plan = store
        .mailbox()
        .plan_receive(account, server, &[id])
        .unwrap();
    assert!(plan.missing.is_empty());
    assert!(plan.acknowledgements.is_empty());
    assert!(
        store
            .mailbox()
            .held_disposition(account, server, id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store
            .mailbox()
            .claim_quarantine_due(account, 90010, 64)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn full_quarantine_refuses_new_rows_but_keeps_exact_existing_custody() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let account = AccountId::from_bytes([1; 32]);
    let server = StoreId::from_bytes([2; 16]);
    let database = store.database();
    let write = crate::durable_write(&database).unwrap();
    let mut table = write.open_table(schema::MAILBOX_QUARANTINE).unwrap();
    for id in 0..1024 {
        let state = if id < 512 {
            QuarantineState::PENDING_KEYS
        } else {
            QuarantineState::INTEGRITY_BLOCKED
        };
        let copy = copy(id);
        let id = copy.decode().unwrap().header.decode().unwrap().copy_id;
        let key = key(account, server, id);
        let row = ClientQuarantineRow {
            account,
            store: server,
            copy,
            created_at_ms: 1,
            next_retry_ms: 30001,
            state,
            format_level: hub_core::FORMAT_LEVEL,
            ext: Default::default(),
        };
        let bytes = encode_canonical_body(&row).unwrap();
        bounds::charge_row(&write, &row, key.len(), None, Some(bytes.len())).unwrap();
        table.insert(key.as_slice(), bytes.as_slice()).unwrap();
    }
    drop(table);
    write.commit().unwrap();
    assert!(matches!(
        store.mailbox().quarantine_copy(
            account,
            server,
            &copy(1024),
            QuarantineState::PENDING_KEYS,
            1
        ),
        Err(MailboxError::Capacity(_))
    ));
    store
        .mailbox()
        .quarantine_copy(account, server, &copy(0), QuarantineState::PENDING_KEYS, 1)
        .unwrap();
    let plan = store.mailbox().plan_receive(account, server, &[]).unwrap();
    assert!(plan.can_get);
    assert!(plan.acknowledgements.is_empty());
    let first = copy(0).decode().unwrap().header.decode().unwrap().copy_id;
    store
        .mailbox()
        .clear_quarantine(account, server, first)
        .unwrap();
    store
        .mailbox()
        .quarantine_copy(
            account,
            server,
            &copy(1024),
            QuarantineState::PENDING_KEYS,
            1,
        )
        .unwrap();
}

#[test]
fn a_new_format_retries_unsupported_custody_once_without_renewing_first_observation() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let account = AccountId::from_bytes([1; 32]);
    let server = StoreId::from_bytes([2; 16]);
    let copy = copy(1);
    store
        .mailbox()
        .quarantine_copy(
            account,
            server,
            &copy,
            QuarantineState::UNSUPPORTED_AUTHORITY,
            10,
        )
        .unwrap();
    assert!(
        store
            .mailbox()
            .claim_quarantine_due(account, 999999, 64)
            .unwrap()
            .is_empty()
    );
    let id = copy.decode().unwrap().header.decode().unwrap().copy_id;
    let key = key(account, server, id);
    let database = store.database();
    let write = crate::durable_write(&database).unwrap();
    let mut table = write.open_table(schema::MAILBOX_QUARANTINE).unwrap();
    let mut row: ClientQuarantineRow = {
        let raw = table.get(key.as_slice()).unwrap().unwrap();
        decode_canonical_body(raw.value()).unwrap()
    };
    row.format_level = 0;
    table
        .insert(
            key.as_slice(),
            encode_canonical_body(&row).unwrap().as_slice(),
        )
        .unwrap();
    drop(table);
    write.commit().unwrap();
    let rows = store
        .mailbox()
        .claim_quarantine_due(account, 999999, 64)
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].created_at_ms, 10);
    assert!(rows[0].copy == copy);
    assert!(
        store
            .mailbox()
            .claim_quarantine_due(account, 999999, 64)
            .unwrap()
            .is_empty()
    );
}

/// MC-5: a quarantine pool other friends filled is no reason to refuse this friend's copy;
/// only its own peer share being full is.
#[test]
fn only_a_peers_own_full_share_refuses_its_copy() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let account = AccountId::from_bytes([1; 32]);
    let server = StoreId::from_bytes([2; 16]);
    let friend = AccountId::from_bytes([8; 32]);
    let row = |id: u32, peer: AccountId, state: QuarantineState| {
        let mut row = ClientQuarantineRow {
            account,
            store: server,
            copy: copy(id),
            created_at_ms: 1,
            next_retry_ms: 30001,
            state,
            format_level: hub_core::FORMAT_LEVEL,
            ext: Default::default(),
        };
        row.ext.peer = Some(peer);
        row
    };
    let database = store.database();
    let write = crate::durable_write(&database).unwrap();
    let charge = |id: u32, peer: AccountId, state: QuarantineState| {
        let row = row(id, peer, state);
        let key = key(
            account,
            server,
            row.copy.decode().unwrap().header.decode().unwrap().copy_id,
        );
        let bytes = encode_canonical_body(&row).unwrap();
        (row, key.len(), bytes.len())
    };
    // Eight other friends, each at its own share, fill the account's shared pool.
    for chunk in 0..8_u32 {
        let peer = AccountId::from_bytes([10 + chunk as u8; 32]);
        let state = if chunk < 4 {
            QuarantineState::PENDING_KEYS
        } else {
            QuarantineState::INTEGRITY_BLOCKED
        };
        for id in chunk * 128..chunk * 128 + 128 {
            let (row, key, bytes) = charge(id, peer, state);
            bounds::charge_row(&write, &row, key, None, Some(bytes)).unwrap();
        }
    }
    let (fresh, key_len, bytes) = charge(5_000, friend, QuarantineState::PENDING_KEYS);
    assert!(matches!(
        bounds::charge_row(&write, &fresh, key_len, None, Some(bytes)),
        Err(MailboxError::Capacity(_))
    ));
    assert!(
        bounds::own_scope_full(&write, &fresh, key_len, None, Some(bytes))
            .unwrap()
            .is_none(),
        "the shared pool is full, not the friend's own share"
    );
    // A peer whose own share is full is refused for itself.
    let flooder = AccountId::from_bytes([10; 32]);
    let (flood, key_len, bytes) = charge(6_000, flooder, QuarantineState::PENDING_KEYS);
    assert_eq!(
        bounds::own_scope_full(&write, &flood, key_len, None, Some(bytes)).unwrap(),
        Some(crate::mailbox::inbox_state::DeferredScope::QuarantinePeer(
            flooder
        ))
    );
}

/// B1: a copy deferred because the shared quarantine pool is full is not fetched again until
/// the pool has room.
#[test]
fn a_deferred_copy_waits_for_room_in_the_shared_pool() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let account = AccountId::from_bytes([1; 32]);
    let server = StoreId::from_bytes([2; 16]);
    let database = store.database();
    let write = crate::durable_write(&database).unwrap();
    let mut table = write.open_table(schema::MAILBOX_QUARANTINE).unwrap();
    for id in 0..1024 {
        let state = if id < 512 {
            QuarantineState::PENDING_KEYS
        } else {
            QuarantineState::INTEGRITY_BLOCKED
        };
        let copy = copy(id);
        let id = copy.decode().unwrap().header.decode().unwrap().copy_id;
        let key = key(account, server, id);
        let row = ClientQuarantineRow {
            account,
            store: server,
            copy,
            created_at_ms: 1,
            next_retry_ms: 30001,
            state,
            format_level: hub_core::FORMAT_LEVEL,
            ext: Default::default(),
        };
        let bytes = encode_canonical_body(&row).unwrap();
        bounds::charge_row(&write, &row, key.len(), None, Some(bytes.len())).unwrap();
        table.insert(key.as_slice(), bytes.as_slice()).unwrap();
    }
    drop(table);
    let deferred = copy(4000)
        .decode()
        .unwrap()
        .header
        .decode()
        .unwrap()
        .copy_id;
    crate::mailbox::inbox_state::skips::defer(
        &write,
        account,
        server,
        deferred,
        crate::mailbox::inbox_state::DeferredScope::Global,
        1,
        1,
    )
    .unwrap();
    write.commit().unwrap();
    for _ in 0..2 {
        let plan = store
            .mailbox()
            .plan_receive(account, server, &[deferred])
            .unwrap();
        assert!(
            plan.missing.is_empty(),
            "no GET while the shared pool is full"
        );
        assert!(plan.acknowledgements.is_empty());
    }
    let first = copy(0).decode().unwrap().header.decode().unwrap().copy_id;
    store
        .mailbox()
        .clear_quarantine(account, server, first)
        .unwrap();
    let plan = store
        .mailbox()
        .plan_receive(account, server, &[deferred])
        .unwrap();
    assert_eq!(
        plan.missing,
        vec![deferred],
        "fetched once the pool has room"
    );
}

/// MB-1: a copy refused by the per-kind 512-row scope stays deferred while that kind is full,
/// even though the global scope still has room (512 of 1,024 rows).
#[test]
fn a_deferred_copy_waits_for_room_in_the_kind_scope_that_refused_it() {
    let directory = tempfile::tempdir().unwrap();
    let store = crate::Store::open(Some(directory.path())).unwrap();
    let account = AccountId::from_bytes([1; 32]);
    let server = StoreId::from_bytes([2; 16]);
    let database = store.database();
    let write = crate::durable_write(&database).unwrap();
    let mut table = write.open_table(schema::MAILBOX_QUARANTINE).unwrap();
    for id in 0..512 {
        let copy = copy(id);
        let id = copy.decode().unwrap().header.decode().unwrap().copy_id;
        let key = key(account, server, id);
        let row = ClientQuarantineRow {
            account,
            store: server,
            copy,
            created_at_ms: 1,
            next_retry_ms: 30001,
            state: QuarantineState::PENDING_KEYS,
            format_level: hub_core::FORMAT_LEVEL,
            ext: Default::default(),
        };
        let bytes = encode_canonical_body(&row).unwrap();
        bounds::charge_row(&write, &row, key.len(), None, Some(bytes.len())).unwrap();
        table.insert(key.as_slice(), bytes.as_slice()).unwrap();
    }
    drop(table);
    let deferred_copy = copy(4000);
    let deferred = deferred_copy
        .decode()
        .unwrap()
        .header
        .decode()
        .unwrap()
        .copy_id;
    let deferred_key = key(account, server, deferred);
    let deferred_row = ClientQuarantineRow {
        account,
        store: server,
        copy: deferred_copy,
        created_at_ms: 1,
        next_retry_ms: 30001,
        state: QuarantineState::PENDING_KEYS,
        format_level: hub_core::FORMAT_LEVEL,
        ext: Default::default(),
    };
    let deferred_bytes = encode_canonical_body(&deferred_row).unwrap();
    crate::mailbox::inbox_state::skips::defer(
        &write,
        account,
        server,
        deferred,
        crate::mailbox::inbox_state::DeferredScope::Kind(QuarantineState::PENDING_KEYS.code()),
        1,
        u64::try_from(deferred_key.len() + deferred_bytes.len()).unwrap(),
    )
    .unwrap();
    write.commit().unwrap();
    let global = store
        .mailbox()
        .plan_receive(account, server, &[deferred])
        .unwrap();
    assert!(
        global.missing.is_empty(),
        "the kind scope is full while the global scope is half full"
    );
    let first = copy(0).decode().unwrap().header.decode().unwrap().copy_id;
    store
        .mailbox()
        .clear_quarantine(account, server, first)
        .unwrap();
    let plan = store
        .mailbox()
        .plan_receive(account, server, &[deferred])
        .unwrap();
    assert_eq!(
        plan.missing,
        vec![deferred],
        "fetched once the kind scope has room"
    );
}
