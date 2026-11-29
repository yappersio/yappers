//! #142: the pin register's order, deletion hooks and paging.

use super::super::{
    changes::{Tombstone, write_tombstone_in_write},
    pins::{ArchivedPin, PinOutcome},
};
use super::*;
use hub_core::ids::DeliveryId;

fn fixture(
    count: u8,
) -> (
    tempfile::TempDir,
    Store,
    AccountId,
    AccountId,
    Vec<DeliveryId>,
) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let device = test_device(1);
    let account = test_account(1);
    let peer = test_account(2);
    let mut targets = Vec::new();
    for marker in 1..=count {
        let packet = envelope(
            &device,
            account,
            peer,
            LocalMessageDirection::Outgoing,
            marker,
        );
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &packet,
            &text_body("target"),
            1_000 + u64::from(marker),
        )
        .unwrap();
        targets.push(packet.delivery_id);
    }
    (dir, store, account, peer, targets)
}

fn apply(
    store: &Store,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
    pinned: bool,
    changed_at_ms: u64,
    delivery: u8,
) -> PinOutcome {
    store
        .message_archive()
        .apply_pin(
            account,
            peer,
            target,
            pinned,
            changed_at_ms,
            DeliveryId::from_bytes([delivery; 16]),
            account,
        )
        .unwrap()
}

fn row(store: &Store, account: AccountId, peer: AccountId, target: DeliveryId) -> Option<bool> {
    store
        .message_archive()
        .pin(account, peer, target)
        .unwrap()
        .map(|pin| pin.pinned)
}

/// A pin register row has its history log subject, so the audit counts it.
#[test]
fn a_pinned_dm_passes_the_archive_audit() {
    let (_dir, store, account, peer, targets) = fixture(1);
    apply(&store, account, peer, targets[0], true, 1_000, 10);
    super::super::audit::audit(&store.database()).unwrap();
}

/// The later `(changed_at_ms, pin_delivery_id)` wins whatever order the
/// records arrive in.
#[test]
fn the_later_pin_record_wins_whatever_order_they_arrive_in() {
    for (first, second) in [(false, true), (true, false)] {
        let (_dir, store, account, peer, targets) = fixture(1);
        let target = targets[0];
        assert_eq!(
            apply(&store, account, peer, target, first, 1_000, 10),
            PinOutcome::Applied
        );
        assert_eq!(
            apply(&store, account, peer, target, second, 2_000, 11),
            PinOutcome::Applied
        );
        assert_eq!(row(&store, account, peer, target), Some(second));
        // Applying the older one again changes nothing.
        assert_eq!(
            apply(&store, account, peer, target, first, 1_000, 10),
            PinOutcome::Older
        );
        assert_eq!(row(&store, account, peer, target), Some(second));
    }
}

/// A concurrent pin and unpin settle the same from either order: the later
/// time wins, and an equal time is broken by the delivery id.
#[test]
fn a_concurrent_pin_and_unpin_end_the_same_on_both_sides() {
    for (first, second) in [(true, false), (false, true)] {
        let (_dir, store, account, peer, targets) = fixture(1);
        let target = targets[0];
        let _ = apply(&store, account, peer, target, first, 5_000, 20);
        let _ = apply(&store, account, peer, target, second, 5_000, 21);
        assert_eq!(row(&store, account, peer, target), Some(second));
    }
}

#[test]
fn equal_times_are_broken_by_the_delivery_id() {
    let (_dir, store, account, peer, targets) = fixture(1);
    let target = targets[0];
    assert_eq!(
        apply(&store, account, peer, target, true, 7_000, 30),
        PinOutcome::Applied
    );
    assert_eq!(
        apply(&store, account, peer, target, false, 7_000, 31),
        PinOutcome::Applied
    );
    assert_eq!(row(&store, account, peer, target), Some(false));
    assert_eq!(
        apply(&store, account, peer, target, true, 7_000, 30),
        PinOutcome::Older
    );
    assert_eq!(row(&store, account, peer, target), Some(false));
}

#[test]
fn an_unpin_is_kept_so_an_older_pin_cannot_return() {
    let (_dir, store, account, peer, targets) = fixture(1);
    let target = targets[0];
    apply(&store, account, peer, target, true, 2_000, 40);
    apply(&store, account, peer, target, false, 3_000, 41);
    assert_eq!(
        apply(&store, account, peer, target, true, 2_500, 42),
        PinOutcome::Older
    );
    assert_eq!(row(&store, account, peer, target), Some(false));
}

#[test]
fn deleting_a_message_removes_its_pin() {
    let (_dir, store, account, peer, targets) = fixture(1);
    let target = targets[0];
    apply(&store, account, peer, target, true, 2_000, 50);
    let write = store.database().begin_write().unwrap();
    write_tombstone_in_write(
        &write,
        account,
        target,
        Tombstone {
            peer_account_id: peer,
            author_account_id: account,
            deleted_at_ms: 3_000,
        },
    )
    .unwrap();
    write.commit().unwrap();
    assert_eq!(row(&store, account, peer, target), None);
}

/// Deleting a pinned message takes its pin's history log row, so the conversation's history
/// page stays readable.
#[test]
fn deleting_a_pinned_message_keeps_the_history_page_readable() {
    let (_dir, store, account, peer, targets) = fixture(1);
    let target = targets[0];
    apply(&store, account, peer, target, true, 2_000, 50);
    let write = store.database().begin_write().unwrap();
    write_tombstone_in_write(
        &write,
        account,
        target,
        Tombstone {
            peer_account_id: peer,
            author_account_id: account,
            deleted_at_ms: 3_000,
        },
    )
    .unwrap();
    write.commit().unwrap();
    let page = store
        .message_archive()
        .history_page(account, 0, 64, 1 << 20)
        .unwrap();
    assert!(
        page.entries
            .iter()
            .all(|entry| !matches!(entry, crate::MessageArchiveHistoryEntry::Pin { .. }))
    );
}

fn target_of(index: usize) -> DeliveryId {
    let mut bytes = [0_u8; 16];
    bytes[..4].copy_from_slice(&u32::try_from(index).unwrap().to_be_bytes());
    DeliveryId::from_bytes(bytes)
}

/// Writes `count` register rows straight into the table, `pinned(index)` deciding each flag.
fn fill(
    store: &Store,
    account: AccountId,
    peer: AccountId,
    count: usize,
    pinned: impl Fn(usize) -> bool,
) {
    let write = store.database().begin_write().unwrap();
    {
        let mut table = write.open_table(schema::MESSAGE_ARCHIVE_DM_PINS).unwrap();
        for index in 0..count {
            let target = target_of(index);
            let pin = ArchivedPin {
                target,
                pinned: pinned(index),
                changed_at_ms: 1_000 + index as u64,
                pin_delivery_id: DeliveryId::from_bytes([200; 16]),
                actor: account,
            };
            table
                .insert(
                    super::super::pins::key(account, peer, target).as_slice(),
                    super::super::pins::encode_for_test(&pin).as_slice(),
                )
                .unwrap();
        }
    }
    write.commit().unwrap();
}

fn rows(store: &Store, account: AccountId, peer: AccountId) -> usize {
    let read = store.database().begin_read().unwrap();
    let table = read.open_table(schema::MESSAGE_ARCHIVE_DM_PINS).unwrap();
    let prefix = [account.as_bytes().as_slice(), peer.as_bytes().as_slice()].concat();
    table
        .range(prefix.as_slice()..)
        .unwrap()
        .take_while(|row| row.as_ref().unwrap().0.value().starts_with(&prefix))
        .count()
}

/// R9 (never-brick 2026-11-29): a full register drops its oldest unpinned row for a new target,
/// so pin history never blocks a new pin; the dropped row's time becomes a floor, so an older
/// pin of the dropped target cannot come back.
#[test]
fn a_full_pin_register_drops_its_oldest_unpinned_row() {
    let max = super::super::pins::MAX_DM_PIN_ROWS;
    let (_dir, store, account, peer, _targets) = fixture(1);
    fill(&store, account, peer, max, |index| index % 2 == 0);
    let fresh = DeliveryId::from_bytes([201; 16]);
    assert_eq!(
        apply(&store, account, peer, fresh, true, 9_000, 99),
        PinOutcome::Applied
    );
    assert_eq!(row(&store, account, peer, fresh), Some(true));
    // Index 1 (time 1,001) was the oldest unpinned row.
    assert_eq!(row(&store, account, peer, target_of(1)), None);
    assert_eq!(row(&store, account, peer, target_of(0)), Some(true));
    assert_eq!(rows(&store, account, peer), max);
    assert_eq!(
        apply(&store, account, peer, target_of(1), true, 1_000, 98),
        PinOutcome::Older
    );
    // A held target still changes in place.
    assert_eq!(
        apply(&store, account, peer, target_of(2), false, 9_001, 100),
        PinOutcome::Applied
    );
}

/// R9: twice the bound of distinct targets pinned and unpinned over a conversation's life
/// never refuses the newest one.
#[test]
fn pin_history_past_twice_the_bound_never_refuses() {
    let max = super::super::pins::MAX_DM_PIN_ROWS;
    let (_dir, store, account, peer, _targets) = fixture(1);
    fill(&store, account, peer, max, |_| false);
    for index in max..2 * max + 1 {
        assert_eq!(
            apply(
                &store,
                account,
                peer,
                target_of(index),
                false,
                1_000 + index as u64,
                7
            ),
            PinOutcome::Applied
        );
    }
    let newest = target_of(2 * max + 1);
    assert_eq!(
        apply(&store, account, peer, newest, true, 100_000, 8),
        PinOutcome::Applied
    );
    assert_eq!(row(&store, account, peer, newest), Some(true));
    assert_eq!(rows(&store, account, peer), max);
}

/// R9: a friend's pins of messages that never arrive cannot hold the register; the oldest is
/// dropped. Only live pins of held messages refuse (polite refuse).
#[test]
fn orphan_pins_give_way_but_live_pins_refuse() {
    let max = super::super::pins::MAX_DM_PIN_ROWS;
    let (_dir, store, account, peer, targets) = fixture(1);
    fill(&store, account, peer, max - 1, |_| true);
    assert_eq!(
        apply(&store, account, peer, targets[0], true, 500, 1),
        PinOutcome::Applied
    );
    let fresh = DeliveryId::from_bytes([202; 16]);
    assert_eq!(
        apply(&store, account, peer, fresh, true, 9_000, 2),
        PinOutcome::Applied
    );
    // The oldest pin (the held message at time 500) stays; the oldest orphan went.
    assert_eq!(row(&store, account, peer, targets[0]), Some(true));
    assert_eq!(row(&store, account, peer, target_of(0)), None);
    // A new unpin also takes the next orphan's row; one below the floor stays dropped.
    assert_eq!(
        apply(
            &store,
            account,
            peer,
            DeliveryId::from_bytes([203; 16]),
            false,
            9_500,
            3
        ),
        PinOutcome::Applied
    );
    assert_eq!(row(&store, account, peer, target_of(1)), None);
    assert_eq!(
        apply(
            &store,
            account,
            peer,
            DeliveryId::from_bytes([204; 16]),
            true,
            1_000,
            4
        ),
        PinOutcome::Older
    );
    assert_eq!(rows(&store, account, peer), max);
}

#[test]
fn clearing_a_conversation_removes_its_pins() {
    let (_dir, store, account, peer, targets) = fixture(2);
    for (index, target) in targets.iter().enumerate() {
        apply(
            &store,
            account,
            peer,
            *target,
            true,
            2_000 + index as u64,
            60 + index as u8,
        );
    }
    let other_peer = test_account(3);
    let other_target = DeliveryId::from_bytes([90; 16]);
    apply(&store, account, other_peer, other_target, true, 9_000, 90);
    store
        .message_archive()
        .clear_conversation_with_outcome_at(account, peer, 5_000)
        .unwrap();
    for target in targets {
        assert_eq!(row(&store, account, peer, target), None);
    }
    assert_eq!(row(&store, account, other_peer, other_target), Some(true));
}

#[test]
fn the_pinned_page_is_newest_first_and_pages_by_cursor() {
    let (_dir, store, account, peer, targets) = fixture(3);
    for (index, target) in targets.iter().enumerate() {
        apply(
            &store,
            account,
            peer,
            *target,
            true,
            1_000 + index as u64,
            70 + index as u8,
        );
    }
    let other_peer = test_account(3);
    for index in 0_u8..3 {
        apply(
            &store,
            account,
            other_peer,
            DeliveryId::from_bytes([90 + index; 16]),
            true,
            9_000 + u64::from(index),
            90 + index,
        );
    }
    let first = store
        .message_archive()
        .pinned_page(account, peer, None, 2)
        .unwrap();
    assert_eq!(first.pins.len(), 2);
    assert_eq!(first.pins[0].0, targets[2]);
    assert_eq!(first.pins[1].0, targets[1]);
    let cursor = first.next.expect("another page");
    let second = store
        .message_archive()
        .pinned_page(account, peer, Some(cursor), 2)
        .unwrap();
    assert_eq!(second.pins.len(), 1);
    assert_eq!(second.pins[0].0, targets[0]);
    assert_eq!(second.next, None);
}

#[test]
fn a_pin_dated_ahead_is_clamped() {
    let (_dir, store, account, peer, targets) = fixture(1);
    let target = targets[0];
    // The receive clamp is the caller's, as for a reaction; a later record
    // still orders above the clamped one.
    apply(&store, account, peer, target, true, 1_000, 80);
    let held: ArchivedPin = store
        .message_archive()
        .pin(account, peer, target)
        .unwrap()
        .unwrap();
    assert_eq!(held.changed_at_ms, 1_000);
}
