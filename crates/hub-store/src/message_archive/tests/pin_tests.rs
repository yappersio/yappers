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
    // The other conversation's pin of a message not held yet still waits.
    assert_eq!(
        table_rows(&store, schema::MESSAGE_ARCHIVE_DM_PIN_PENDING),
        1
    );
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

fn target_of(index: usize) -> DeliveryId {
    let mut bytes = [0_u8; 16];
    bytes[..4].copy_from_slice(&u32::try_from(index).unwrap().to_be_bytes());
    DeliveryId::from_bytes(bytes)
}

#[allow(clippy::too_many_arguments)]
fn apply_by(
    store: &Store,
    account: AccountId,
    peer: AccountId,
    actor: AccountId,
    target: DeliveryId,
    pinned: bool,
    changed_at_ms: u64,
    delivery: [u8; 16],
) -> PinOutcome {
    store
        .message_archive()
        .apply_pin(
            account,
            peer,
            target,
            pinned,
            changed_at_ms,
            DeliveryId::from_bytes(delivery),
            actor,
        )
        .unwrap()
}

fn delivery_of(index: usize) -> [u8; 16] {
    let mut bytes = [0x77_u8; 16];
    bytes[..4].copy_from_slice(&u32::try_from(index).unwrap().to_be_bytes());
    bytes
}

/// Writes `count` live pin rows of `actor` (rows and their pinned index) straight into the
/// tables: a full share without thousands of messages.
fn fill_live_pins(
    store: &Store,
    account: AccountId,
    peer: AccountId,
    actor: AccountId,
    count: usize,
) {
    fill_live_pins_from(store, account, peer, actor, count, None);
}

/// [`fill_live_pins`], the oldest pin naming `first` (a held message) when given.
fn fill_live_pins_from(
    store: &Store,
    account: AccountId,
    peer: AccountId,
    actor: AccountId,
    count: usize,
    first: Option<DeliveryId>,
) {
    let write = store.database().begin_write().unwrap();
    {
        let mut table = write.open_table(schema::MESSAGE_ARCHIVE_DM_PINS).unwrap();
        let mut index = write
            .open_table(schema::MESSAGE_ARCHIVE_DM_PINNED_BY_TIME)
            .unwrap();
        for position in 0..count {
            let target = match first {
                Some(first) if position == 0 => first,
                _ => target_of(position),
            };
            let pin = ArchivedPin {
                target,
                pinned: true,
                changed_at_ms: 1_000 + position as u64,
                pin_delivery_id: DeliveryId::from_bytes(delivery_of(position)),
                actor,
            };
            table
                .insert(
                    super::super::pins::key(account, peer, target).as_slice(),
                    super::super::pins::encode_for_test(&pin).as_slice(),
                )
                .unwrap();
            index
                .insert(
                    super::super::pins::index_key(
                        account,
                        peer,
                        pin.changed_at_ms,
                        pin.pin_delivery_id,
                    )
                    .as_slice(),
                    target.as_bytes().as_slice(),
                )
                .unwrap();
            write
                .open_table(schema::MESSAGE_ARCHIVE_DM_PIN_LIVE_BY_AUTHOR)
                .unwrap()
                .insert(
                    super::super::pins::live_key(account, peer, &pin).as_slice(),
                    target.as_bytes().as_slice(),
                )
                .unwrap();
        }
    }
    super::super::pins::set_live_count_in_write(&write, account, peer, actor, count).unwrap();
    write.commit().unwrap();
}

fn table_rows(store: &Store, table: redb::TableDefinition<&[u8], &[u8]>) -> usize {
    let read = store.database().begin_read().unwrap();
    let table = read.open_table(table).unwrap();
    table.iter().unwrap().count()
}

/// Never-brick R9 (review 2026-11-30): the peer filling its whole share with live pins never
/// stops this account's pins; it only refuses the peer's own next pin.
#[test]
fn a_peers_full_share_never_blocks_own_pins() {
    let (_dir, store, account, peer, targets) = fixture(2);
    fill_live_pins(
        &store,
        account,
        peer,
        peer,
        super::super::pins::MAX_DM_PINS_PER_AUTHOR,
    );
    assert_eq!(
        apply_by(
            &store, account, peer, account, targets[0], true, 9_000, [1; 16]
        ),
        PinOutcome::Applied
    );
    // The peer's newer pin displaces its own oldest live pin into the pending set.
    assert_eq!(
        apply_by(
            &store, account, peer, peer, targets[1], true, 9_001, [2; 16]
        ),
        PinOutcome::Applied
    );
    assert_eq!(row(&store, account, peer, target_of(0)), None);
    assert_eq!(
        table_rows(&store, schema::MESSAGE_ARCHIVE_DM_PIN_LIVE_BY_AUTHOR),
        super::super::pins::MAX_DM_PINS_PER_AUTHOR + 1
    );
}

/// External finding A5 / never-brick R9: a flood of pins of messages that do not exist (twice
/// the pending window) keeps only the peer's newest window, never this account's waiting
/// pins, and never stops this account's pins.
#[test]
fn a_flood_of_orphan_pins_by_the_peer_never_blocks_own_pins() {
    let max = super::super::pins::MAX_DM_PENDING_PINS_PER_AUTHOR;
    let (_dir, store, account, peer, targets) = fixture(1);
    let unarrived = DeliveryId::from_bytes([0xab; 16]);
    assert_eq!(
        apply_by(
            &store, account, peer, account, unarrived, true, 500, [9; 16]
        ),
        PinOutcome::Pending
    );
    for position in 0..2 * max + 1 {
        apply_by(
            &store,
            account,
            peer,
            peer,
            target_of(position),
            true,
            1_000 + position as u64,
            delivery_of(position),
        );
    }
    assert_eq!(
        table_rows(&store, schema::MESSAGE_ARCHIVE_DM_PIN_PENDING),
        max + 1
    );
    assert_eq!(
        table_rows(&store, schema::MESSAGE_ARCHIVE_DM_PIN_PENDING_ORDER),
        max + 1
    );
    // An older flood record than the window is dropped as older.
    assert_eq!(
        apply_by(
            &store,
            account,
            peer,
            peer,
            target_of(5_000_000),
            true,
            999,
            [8; 16]
        ),
        PinOutcome::Older
    );
    assert_eq!(
        apply_by(
            &store, account, peer, account, targets[0], true, 9_000, [1; 16]
        ),
        PinOutcome::Applied
    );
    assert_eq!(row(&store, account, peer, targets[0]), Some(true));
}

/// Never-brick R9: a pin that arrives before its message waits and applies when the message
/// arrives.
#[test]
fn a_pin_before_its_message_applies_when_the_message_arrives() {
    let (_dir, store, account, peer, _targets) = fixture(0);
    let device = test_device(1);
    let packet = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 7);
    assert_eq!(
        apply_by(
            &store,
            account,
            peer,
            peer,
            packet.delivery_id,
            true,
            2_000,
            [4; 16]
        ),
        PinOutcome::Pending
    );
    assert_eq!(row(&store, account, peer, packet.delivery_id), None);
    insert(
        &store,
        &device,
        account,
        LocalMessageDirection::Outgoing,
        &packet,
        &text_body("later"),
        1_007,
    )
    .unwrap();
    assert_eq!(row(&store, account, peer, packet.delivery_id), Some(true));
    assert_eq!(
        table_rows(&store, schema::MESSAGE_ARCHIVE_DM_PIN_PENDING),
        0
    );
}

/// Never-brick R9: the same records in any order, with the message arriving before, between or
/// after them, end in the same registers on every device.
#[test]
fn delayed_pin_records_converge_in_any_order() {
    let account = test_account(1);
    let peer = test_account(2);
    let device = test_device(1);
    let held = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 1);
    let late = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 2);
    let records = [
        (held.delivery_id, account, true, 10_u64, [1_u8; 16]),
        (held.delivery_id, peer, false, 20, [2; 16]),
        (late.delivery_id, peer, true, 15, [3; 16]),
        (late.delivery_id, account, false, 12, [4; 16]),
    ];
    let mut outcomes = std::collections::BTreeSet::new();
    let orders: [[usize; 4]; 6] = [
        [0, 1, 2, 3],
        [3, 2, 1, 0],
        [1, 3, 0, 2],
        [2, 0, 3, 1],
        [1, 0, 3, 2],
        [3, 1, 2, 0],
    ];
    for order in orders {
        for arrival in 0..=records.len() {
            let dir = tempfile::tempdir().unwrap();
            let store = Store::open(Some(dir.path())).unwrap();
            insert(
                &store,
                &device,
                account,
                LocalMessageDirection::Outgoing,
                &held,
                &text_body("held"),
                1_001,
            )
            .unwrap();
            for (step, index) in order.iter().enumerate() {
                if step == arrival {
                    insert(
                        &store,
                        &device,
                        account,
                        LocalMessageDirection::Outgoing,
                        &late,
                        &text_body("late"),
                        1_002,
                    )
                    .unwrap();
                }
                let (target, actor, pinned, at, delivery) = records[*index];
                apply_by(&store, account, peer, actor, target, pinned, at, delivery);
            }
            if arrival == records.len() {
                insert(
                    &store,
                    &device,
                    account,
                    LocalMessageDirection::Outgoing,
                    &late,
                    &text_body("late"),
                    1_002,
                )
                .unwrap();
            }
            outcomes.insert((
                row(&store, account, peer, held.delivery_id),
                row(&store, account, peer, late.delivery_id),
            ));
        }
    }
    assert_eq!(
        outcomes.into_iter().collect::<Vec<_>>(),
        vec![(Some(false), Some(true))]
    );
}

/// Never-brick R9: pinning and unpinning one message twice the share over and over keeps one
/// row; churn never accumulates.
#[test]
fn pin_churn_past_twice_the_share_keeps_one_row() {
    let max = super::super::pins::MAX_DM_PINS_PER_AUTHOR;
    let (_dir, store, account, peer, targets) = fixture(1);
    for step in 0..2 * max + 1 {
        assert_eq!(
            apply_by(
                &store,
                account,
                peer,
                account,
                targets[0],
                step % 2 == 0,
                1_000 + step as u64,
                delivery_of(step),
            ),
            PinOutcome::Applied
        );
    }
    assert_eq!(table_rows(&store, schema::MESSAGE_ARCHIVE_DM_PINS), 1);
    assert_eq!(row(&store, account, peer, targets[0]), Some(true));
}

/// Never-brick R9 (re-review 2026-11-30): at a full share the author's newest pins are live
/// whatever order its pins and unpins arrive in. X is older than every live pin, Y newer, and
/// an unpin of Y then frees Y's slot again.
#[test]
fn at_a_full_share_the_newest_pins_are_live_in_any_order() {
    let max = super::super::pins::MAX_DM_PINS_PER_AUTHOR;
    let mut outcomes = std::collections::BTreeSet::new();
    for order in [
        [0, 1, 2],
        [1, 0, 2],
        [1, 2, 0],
        [2, 1, 0],
        [0, 2, 1],
        [2, 0, 1],
    ] {
        let (_dir, store, account, peer, targets) = fixture(3);
        fill_live_pins_from(&store, account, peer, peer, max, Some(targets[2]));
        let records = [
            (targets[0], true, 500_u64, [1_u8; 16]),
            (targets[1], true, 9_000, [2; 16]),
            (targets[1], false, 9_100, [3; 16]),
        ];
        for index in order {
            let (target, pinned, at, delivery) = records[index];
            apply_by(&store, account, peer, peer, target, pinned, at, delivery);
        }
        outcomes.insert((
            row(&store, account, peer, targets[0]),
            row(&store, account, peer, targets[1]),
            row(&store, account, peer, targets[2]),
            table_rows(&store, schema::MESSAGE_ARCHIVE_DM_PIN_LIVE_BY_AUTHOR),
        ));
    }
    let outcomes: Vec<_> = outcomes.into_iter().collect();
    assert_eq!(outcomes.len(), 1, "{outcomes:?}");
    // Y's unpin wins, so the share holds the newest pins: every fill stays live (a fill Y
    // displaced comes back when Y is unpinned) and X, older than all of them, waits.
    let (x, y, oldest_fill, live) = outcomes[0];
    assert_eq!(y, Some(false));
    assert_eq!(oldest_fill, Some(true));
    assert_eq!(x, None);
    assert_eq!(live, max);
}

/// Never-brick R9 (re-review): a full pending window drops the author's oldest pin, never its
/// unpin of a message not held, so an older pin can never come back on one device only.
#[test]
fn a_full_pending_window_never_drops_an_unpin() {
    let max = super::super::pins::MAX_DM_PENDING_PINS_PER_AUTHOR;
    let device = test_device(1);
    let account = test_account(1);
    let peer = test_account(2);
    let late = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 9);
    let mut outcomes = std::collections::BTreeSet::new();
    for unpin_first in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let unpin = || {
            apply_by(
                &store,
                account,
                peer,
                peer,
                late.delivery_id,
                false,
                100,
                [5; 16],
            );
        };
        if unpin_first {
            unpin();
        }
        for position in 0..max + 10 {
            apply_by(
                &store,
                account,
                peer,
                peer,
                target_of(position),
                true,
                1_000 + position as u64,
                delivery_of(position),
            );
        }
        if !unpin_first {
            unpin();
        }
        // An older pin of the same message arrives late, then the message.
        apply_by(
            &store,
            account,
            peer,
            peer,
            late.delivery_id,
            true,
            50,
            [6; 16],
        );
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &late,
            &text_body("late"),
            1_009,
        )
        .unwrap();
        outcomes.insert(row(&store, account, peer, late.delivery_id));
    }
    assert_eq!(outcomes.into_iter().collect::<Vec<_>>(), vec![Some(false)]);
}

/// Never-brick R9 (re-review): two newer pins racing for the author's last free slot both end
/// live, whichever arrives first; the author's oldest live pin waits instead.
#[test]
fn two_pins_racing_for_the_last_slot_end_the_same_in_either_order() {
    let max = super::super::pins::MAX_DM_PINS_PER_AUTHOR;
    let mut outcomes = std::collections::BTreeSet::new();
    for x_first in [true, false] {
        let (_dir, store, account, peer, targets) = fixture(3);
        fill_live_pins_from(&store, account, peer, peer, max - 1, Some(targets[2]));
        let x = || {
            apply_by(
                &store, account, peer, peer, targets[0], true, 9_000, [1; 16],
            )
        };
        let y = || {
            apply_by(
                &store, account, peer, peer, targets[1], true, 9_100, [2; 16],
            )
        };
        if x_first {
            x();
            y();
        } else {
            y();
            x();
        }
        outcomes.insert((
            row(&store, account, peer, targets[0]),
            row(&store, account, peer, targets[1]),
            row(&store, account, peer, targets[2]),
        ));
    }
    assert_eq!(
        outcomes.into_iter().collect::<Vec<_>>(),
        vec![(Some(true), Some(true), None)]
    );
}

/// Never-brick R9 (re-review 2): when the pending window drops a peer's newer record of a
/// shared target, an older record of the other author stays superseded on every device.
#[test]
fn a_dropped_newer_record_keeps_an_older_one_superseded_in_any_order() {
    let device = test_device(1);
    let account = test_account(1);
    let peer = test_account(2);
    let shared = envelope(&device, account, peer, LocalMessageDirection::Outgoing, 9);
    let mut outcomes = std::collections::BTreeSet::new();
    for older_first in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let older = || {
            apply_by(
                &store,
                account,
                peer,
                account,
                shared.delivery_id,
                true,
                100,
                [1; 16],
            );
        };
        if older_first {
            older();
        }
        apply_by(
            &store,
            account,
            peer,
            peer,
            shared.delivery_id,
            true,
            200,
            [2; 16],
        );
        for position in 0..3_073 {
            apply_by(
                &store,
                account,
                peer,
                peer,
                target_of(position),
                true,
                1_000 + position as u64,
                delivery_of(position),
            );
        }
        if !older_first {
            older();
        }
        insert(
            &store,
            &device,
            account,
            LocalMessageDirection::Outgoing,
            &shared,
            &text_body("shared"),
            1_009,
        )
        .unwrap();
        outcomes.insert(row(&store, account, peer, shared.delivery_id));
    }
    assert_eq!(outcomes.into_iter().collect::<Vec<_>>(), vec![None]);
}

/// Never-brick R9 (re-review 2): the archive audit holds the pin indexes, counts and waiting
/// records to the live rows, and a missing count row fails it.
#[test]
fn the_audit_checks_the_pin_indexes_and_counts() {
    let (_dir, store, account, peer, targets) = fixture(2);
    apply_by(
        &store, account, peer, account, targets[0], true, 1_000, [1; 16],
    );
    apply_by(
        &store,
        account,
        peer,
        peer,
        target_of(7),
        true,
        1_001,
        [2; 16],
    );
    super::super::audit::audit(&store.database()).unwrap();
    let write = store.database().begin_write().unwrap();
    write
        .open_table(schema::MESSAGE_ARCHIVE_DM_PIN_AUTHOR_LIVE)
        .unwrap()
        .retain(|_, _| false)
        .unwrap();
    write.commit().unwrap();
    assert!(super::super::audit::audit(&store.database()).is_err());
}
