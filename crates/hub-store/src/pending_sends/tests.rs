use hub_core::ids::{
    AccountId, DeliveryId, DeviceId, PacketId, RoomChannelId, RoomId, RoomMessageId,
    RoomOperationId,
};

use super::*;
use crate::Store;

fn owner(account: u8, device: u8, generation: u32) -> PendingSendOwner {
    PendingSendOwner {
        account_id: AccountId::from_bytes([account; 32]),
        device_id: DeviceId::from_bytes([device; 32]),
        device_generation: generation,
    }
}

fn request(byte: u8) -> SendRequestId {
    SendRequestId::from_bytes([byte; 16])
}

fn space_receipt(byte: u8) -> SendReceipt {
    SendReceipt::Space {
        room_id: RoomId::from_bytes([byte; 32]),
        channel_id: RoomChannelId::from_bytes([byte.wrapping_add(1); 32]),
        message_id: RoomMessageId::from_bytes([byte.wrapping_add(2); 32]),
        operation_id: RoomOperationId::from_bytes([byte.wrapping_add(3); 32]),
    }
}

fn complete(
    store: &Store,
    owner: PendingSendOwner,
    request_id: SendRequestId,
    receipt: SendReceipt,
) -> Result<(), PendingSendError> {
    let write = store.database().begin_write().unwrap();
    match complete_pending_send_in_write(&write, PendingSendRequest { owner, request_id }, receipt)
    {
        Ok(()) => {
            write.commit().unwrap();
            Ok(())
        }
        Err(error) => {
            write.abort().unwrap();
            Err(error)
        }
    }
}

fn requests(rows: &[PendingSendRow]) -> Vec<SendRequestId> {
    rows.iter().map(|row| row.request_id).collect()
}

/// The count names only the owner's own rows, and never opens an intent.
#[test]
fn pending_send_count_reads_only_this_owners_row_count() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let mine = owner(1, 2, 1);
    let other = owner(1, 3, 1);
    assert_eq!(store.pending_send_count(mine).unwrap(), 0);
    for byte in [10, 11, 12] {
        store
            .put_pending_send(mine, request(byte), 1_000, &[byte; 40])
            .unwrap();
    }
    store
        .put_pending_send(other, request(20), 1_000, &[20; 40])
        .unwrap();
    assert_eq!(store.pending_send_count(mine).unwrap(), 3);
    assert_eq!(store.pending_send_count(other).unwrap(), 1);
    store.discard_pending_send(mine, request(11)).unwrap();
    assert_eq!(store.pending_send_count(mine).unwrap(), 2);
}

/// FE-02: the messages a user sent that did not commit -- the first failed,
/// two more waiting behind it -- come back after the store reopens with their
/// sealed intents, in the order they were written, the first still failed with
/// its reason and the others still waiting.
#[test]
fn unsent_messages_survive_a_reopen_with_their_text_order_and_retry_state() {
    let directory = tempfile::tempdir().unwrap();
    let mine = owner(1, 2, 1);
    {
        let store = Store::open(Some(directory.path())).unwrap();
        for (byte, at) in [(10, 1_000), (11, 1_001), (12, 1_002)] {
            assert_eq!(
                store
                    .put_pending_send(mine, request(byte), at, &[byte; 40])
                    .unwrap(),
                PendingSendPut::Added
            );
        }
        assert!(
            store
                .mark_pending_send(
                    mine,
                    request(10),
                    PendingSendState::Failed,
                    Some("scoped_storage_unavailable"),
                )
                .unwrap()
        );
        // Kept again, nothing changes.
        assert_eq!(
            store
                .put_pending_send(mine, request(11), 9_999, &[0xEE; 8])
                .unwrap(),
            PendingSendPut::AlreadyPending
        );
    }
    let store = Store::open(Some(directory.path())).unwrap();
    let rows = store.pending_sends(mine).unwrap();
    assert_eq!(requests(&rows), vec![request(10), request(11), request(12)]);
    assert_eq!(rows[0].state, PendingSendState::Failed);
    assert_eq!(
        rows[0].error_code.as_deref(),
        Some("scoped_storage_unavailable")
    );
    assert_eq!(rows[0].sealed, vec![10; 40]);
    assert_eq!(rows[1].state, PendingSendState::Queued);
    assert_eq!(rows[1].error_code, None);
    assert_eq!(rows[1].created_at_ms, 1_001);
    assert_eq!(rows[1].sealed, vec![11; 40]);
    assert_eq!(rows[2].state, PendingSendState::Queued);

    // A retry waits again; a discarded one goes, and the others keep their order.
    assert!(
        store
            .mark_pending_send(mine, request(10), PendingSendState::Queued, None)
            .unwrap()
    );
    assert!(store.discard_pending_send(mine, request(11)).unwrap());
    assert!(!store.discard_pending_send(mine, request(11)).unwrap());
    let rows = store.pending_sends(mine).unwrap();
    assert_eq!(requests(&rows), vec![request(10), request(12)]);
    assert_eq!(rows[0].state, PendingSendState::Queued);
    assert_eq!(rows[0].error_code, None);
    audit(&store.database()).unwrap();
    // The sealed intent never shows in a log line, only its size.
    let logged = format!("{:?}", rows[1]);
    assert!(logged.contains("sealed_bytes: 40") && !logged.contains("sealed: "));
}

/// The commit that completes a request drops its row and keeps its receipt;
/// every later completion of the same request is refused with that receipt,
/// and keeping it again answers with it, so no request commits twice.
#[test]
fn a_completed_request_answers_with_its_receipt_and_never_completes_again() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let mine = owner(1, 2, 1);
    store
        .put_pending_send(mine, request(20), 1_000, &[1; 16])
        .unwrap();
    store
        .put_pending_send(mine, request(21), 1_001, &[2; 16])
        .unwrap();
    complete(&store, mine, request(20), space_receipt(5)).unwrap();
    assert_eq!(
        requests(&store.pending_sends(mine).unwrap()),
        vec![request(21)]
    );
    assert_eq!(
        store.send_receipt(mine, request(20)).unwrap(),
        Some(space_receipt(5))
    );
    let again = complete(&store, mine, request(20), space_receipt(9));
    assert!(
        matches!(again, Err(PendingSendError::AlreadySent(ref receipt)) if **receipt == space_receipt(5)),
        "{again:?}"
    );
    assert_eq!(
        store
            .put_pending_send(mine, request(20), 2_000, &[1; 16])
            .unwrap(),
        PendingSendPut::AlreadySent(space_receipt(5))
    );
    // A request the app never kept completes too, once.
    let direct = SendReceipt::Direct {
        peer_account_id: AccountId::from_bytes([7; 32]),
        delivery_id: DeliveryId::from_bytes([8; 16]),
        packet_id: PacketId::from_bytes([9; 32]),
    };
    complete(&store, mine, request(22), direct).unwrap();
    assert_eq!(store.send_receipt(mine, request(22)).unwrap(), Some(direct));
    assert!(!store.discard_pending_send(mine, request(22)).unwrap());
    assert!(
        !store
            .mark_pending_send(mine, request(22), PendingSendState::Failed, None)
            .unwrap()
    );
    audit(&store.database()).unwrap();
}

/// The row's removal and the receipt are written by the commit's own
/// transaction: aborted, it leaves the row and no receipt.
#[test]
fn a_completion_lands_or_drops_with_the_commit_that_carries_it() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let mine = owner(1, 2, 1);
    store
        .put_pending_send(mine, request(30), 1_000, &[3; 16])
        .unwrap();
    {
        let write = store.database().begin_write().unwrap();
        complete_pending_send_in_write(
            &write,
            PendingSendRequest {
                owner: mine,
                request_id: request(30),
            },
            space_receipt(1),
        )
        .unwrap();
        write.abort().unwrap();
    }
    assert_eq!(
        requests(&store.pending_sends(mine).unwrap()),
        vec![request(30)]
    );
    assert_eq!(store.send_receipt(mine, request(30)).unwrap(), None);
    complete(&store, mine, request(30), space_receipt(1)).unwrap();
    assert!(store.pending_sends(mine).unwrap().is_empty());
    audit(&store.database()).unwrap();
}

/// Another account, another device or another generation of the same device
/// never sees, changes or completes a row: each owner's rows and receipts are
/// its own.
#[test]
fn another_owner_neither_sees_nor_completes_the_rows() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let mine = owner(1, 2, 1);
    store
        .put_pending_send(mine, request(40), 1_000, &[4; 16])
        .unwrap();
    for other in [owner(3, 2, 1), owner(1, 3, 1), owner(1, 2, 2)] {
        assert!(store.pending_sends(other).unwrap().is_empty());
        assert!(!store.discard_pending_send(other, request(40)).unwrap());
        assert!(
            !store
                .mark_pending_send(other, request(40), PendingSendState::Failed, None)
                .unwrap()
        );
        assert_eq!(store.send_receipt(other, request(40)).unwrap(), None);
    }
    // The same request id under another owner is another request.
    complete(&store, owner(3, 2, 1), request(40), space_receipt(2)).unwrap();
    assert_eq!(
        requests(&store.pending_sends(mine).unwrap()),
        vec![request(40)]
    );
    assert_eq!(store.send_receipt(mine, request(40)).unwrap(), None);
    complete(&store, mine, request(40), space_receipt(3)).unwrap();
    assert_eq!(
        store.send_receipt(mine, request(40)).unwrap(),
        Some(space_receipt(3))
    );
    assert_eq!(
        store.send_receipt(owner(3, 2, 1), request(40)).unwrap(),
        Some(space_receipt(2))
    );
    audit(&store.database()).unwrap();
}

/// An owner keeps at most its bound of unsent messages, and of receipts the
/// newest ones; an older receipt goes with its request.
#[test]
fn unsent_messages_and_receipts_stay_within_their_bounds() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let mine = owner(1, 2, 1);
    let id = |index: usize| {
        let mut bytes = [0xA0_u8; 16];
        bytes[..8].copy_from_slice(&(index as u64 + 1).to_be_bytes());
        SendRequestId::from_bytes(bytes)
    };
    for index in 0..MAX_PENDING_SENDS_PER_OWNER {
        store.put_pending_send(mine, id(index), 1, &[1]).unwrap();
    }
    assert!(matches!(
        store.put_pending_send(mine, id(9_999), 1, &[1]),
        Err(PendingSendError::QuotaExceeded)
    ));
    assert!(matches!(
        store.put_pending_send(
            mine,
            request(50),
            1,
            &vec![0; MAX_PENDING_SEND_SEALED_BYTES + 1]
        ),
        Err(PendingSendError::Invalid(_))
    ));
    for index in 0..MAX_SEND_RECEIPTS_PER_OWNER + 2 {
        complete(&store, mine, id(index), space_receipt(index as u8)).unwrap();
    }
    assert!(store.pending_sends(mine).unwrap().is_empty());
    assert_eq!(store.send_receipt(mine, id(0)).unwrap(), None);
    assert_eq!(store.send_receipt(mine, id(1)).unwrap(), None);
    assert_eq!(
        store.send_receipt(mine, id(2)).unwrap(),
        Some(space_receipt(2))
    );
    audit(&store.database()).unwrap();
}

#[test]
fn unreadable_sends_keep_their_bytes_without_using_the_active_quota() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let mine = owner(1, 2, 1);
    let id = |index: usize| SendRequestId::from_bytes((index as u128 + 1).to_be_bytes());
    for index in 0..MAX_PENDING_SENDS_PER_OWNER {
        store.put_pending_send(mine, id(index), 1, &[42]).unwrap();
        store
            .mark_pending_send(
                mine,
                id(index),
                PendingSendState::Failed,
                Some("send_unreadable"),
            )
            .unwrap();
    }
    store.put_pending_send(mine, id(999), 2, &[7]).unwrap();
    let rows = store.pending_sends(mine).unwrap();
    assert_eq!(rows.len(), MAX_PENDING_SENDS_PER_OWNER + 1);
    assert_eq!(rows[0].sealed, [42]);
    assert_eq!(rows.last().unwrap().request_id, id(999));
    audit(&store.database()).unwrap();
}

/// Rows sealed under another generation of this device, or another device
/// of this account, can never be opened again: dropping them for the
/// current owner removes their unsent rows, requests and receipts, and
/// leaves the current owner's rows and another account's rows as they were.
#[test]
fn rows_of_another_device_generation_are_dropped_and_the_current_ones_stay() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let current = owner(1, 2, 2);
    let older = owner(1, 2, 1);
    let sibling = owner(1, 3, 1);
    let other_account = owner(4, 2, 1);
    for (who, byte) in [
        (current, 70),
        (older, 71),
        (sibling, 72),
        (other_account, 73),
    ] {
        store
            .put_pending_send(who, request(byte), 1_000, &[byte; 8])
            .unwrap();
        complete(&store, who, request(byte + 10), space_receipt(byte)).unwrap();
    }

    let dropped = store.drop_pending_sends_of_other_devices(current).unwrap();
    // Each of the two stale owners held a row, its request, a receipt and its request.
    assert_eq!(dropped, 8);
    for stale in [older, sibling] {
        assert!(store.pending_sends(stale).unwrap().is_empty());
        assert_eq!(store.send_receipt(stale, request(81)).unwrap(), None);
        assert_eq!(store.send_receipt(stale, request(82)).unwrap(), None);
    }
    assert_eq!(
        requests(&store.pending_sends(current).unwrap()),
        vec![request(70)]
    );
    assert_eq!(
        store.send_receipt(current, request(80)).unwrap(),
        Some(space_receipt(70))
    );
    assert_eq!(
        requests(&store.pending_sends(other_account).unwrap()),
        vec![request(73)]
    );
    assert_eq!(
        store.send_receipt(other_account, request(83)).unwrap(),
        Some(space_receipt(73))
    );
    // Nothing more to drop.
    assert_eq!(
        store.drop_pending_sends_of_other_devices(current).unwrap(),
        0
    );
    audit(&store.database()).unwrap();
}
