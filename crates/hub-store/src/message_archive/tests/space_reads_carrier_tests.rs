//! The account's own Space read positions ride the DM history log and its sibling mailbox
//! carrier (owner decision 2026-11-21): one latest-state row per account, served from the
//! read-marker table, with at most one carrier intent, so an offline sibling gets only the
//! newest positions and never a log of reads.

use hub_core::{
    dm_history::DmHistoryEntryKind,
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    limits::DM_HISTORY_PAGE_ENTRIES,
    sibling_wake::{MAX_WAKE_READS, WakeRead},
};

use crate::{DM_SIBLING_CARRIER_MAX_INTENTS, RoomScopedReadMarkerPosition, Store};

use super::super::MessageArchiveHistoryEntry;

const ACCOUNT: AccountId = AccountId::from_bytes([2; 32]);
const NOW: u64 = 50_000;

fn advance(store: &Store, account: AccountId, channel: u8, created_at_ms: u64) {
    store
        .advance_room_scoped_read_marker(
            account,
            RoomId::from_bytes([1; 32]),
            RoomChannelId::from_bytes([channel; 32]),
            RoomScopedReadMarkerPosition::new(
                created_at_ms,
                RoomOperationId::from_bytes([channel; 32]),
            ),
        )
        .unwrap();
}

/// The Space reads entries `account` serves from the start of the log.
fn served(store: &Store, account: AccountId) -> Vec<(u64, Vec<WakeRead>)> {
    store
        .message_archive()
        .history_page_at(account, 0, DM_HISTORY_PAGE_ENTRIES, usize::MAX, NOW)
        .unwrap()
        .entries
        .into_iter()
        .filter_map(|entry| match entry {
            MessageArchiveHistoryEntry::SpaceReads {
                history_seq,
                account_id,
                reads,
            } => {
                assert_eq!(account_id, account);
                Some((history_seq, reads.reads.as_slice().to_vec()))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn a_burst_of_reads_leaves_one_latest_state_row_and_one_intent() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let archive = store.message_archive();
    for at in 1..=3 {
        advance(&store, ACCOUNT, 7, 1_000 + at);
        assert!(archive.note_space_reads(ACCOUNT, true, NOW + at).unwrap());
    }
    let rows = served(&store, ACCOUNT);
    assert_eq!(rows.len(), 1, "a newer read replaces the row: {rows:?}");
    assert_eq!(rows[0].1.len(), 1);
    assert_eq!(
        rows[0].1[0].created_at_ms, 1_003,
        "the row serves the newest position"
    );
    let intents = archive
        .carrier_intents(ACCOUNT, 0, DM_SIBLING_CARRIER_MAX_INTENTS)
        .unwrap();
    assert_eq!(intents.len(), 1, "one intent per account, not per read");
    assert_eq!(intents[0].subject.kind(), DmHistoryEntryKind::SPACE_READS);
    assert_eq!(intents[0].subject.peer_account_id(), ACCOUNT);
    assert_eq!(intents[0].history_seq, rows[0].0);
    // The carried entry is read when sent: a move after the note goes out with it.
    advance(&store, ACCOUNT, 8, 2_000);
    let Some(MessageArchiveHistoryEntry::SpaceReads { reads, .. }) =
        archive.carrier_entry_at(&intents[0], NOW).unwrap()
    else {
        panic!("the intent carries the Space reads row");
    };
    let channels: Vec<_> = reads
        .reads
        .as_slice()
        .iter()
        .map(|read| read.channel)
        .collect();
    assert_eq!(
        channels,
        vec![
            RoomChannelId::from_bytes([7; 32]),
            RoomChannelId::from_bytes([8; 32])
        ]
    );
    crate::message_archive::audit(&store.database()).unwrap();
    // Without a sibling to carry to, the row still moves for live sync but notes no intent.
    assert!(!archive.note_space_reads(ACCOUNT, false, NOW + 9).unwrap());
    let intents = archive
        .carrier_intents(ACCOUNT, 0, DM_SIBLING_CARRIER_MAX_INTENTS)
        .unwrap();
    assert!(
        intents
            .iter()
            .all(|intent| archive.carrier_entry_at(intent, NOW).unwrap().is_none()),
        "the older intent no longer names the current row"
    );
}

#[test]
fn the_row_carries_only_the_newest_positions_and_never_another_accounts() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let total = u8::try_from(MAX_WAKE_READS + 10).unwrap();
    for channel in 1..=total {
        advance(&store, ACCOUNT, channel, u64::from(channel));
    }
    advance(&store, AccountId::from_bytes([3; 32]), 1, 99_999);
    store
        .message_archive()
        .note_space_reads(ACCOUNT, false, NOW)
        .unwrap();
    let rows = served(&store, ACCOUNT);
    assert_eq!(rows.len(), 1);
    let reads = &rows[0].1;
    assert_eq!(reads.len(), MAX_WAKE_READS);
    assert_eq!(
        reads.iter().map(|read| read.created_at_ms).min(),
        Some(11),
        "the oldest positions are left out"
    );
    assert!(
        reads
            .windows(2)
            .all(|pair| (pair[0].room, pair[0].channel) < (pair[1].room, pair[1].channel)),
        "sorted as the record's shape requires"
    );
    assert!(served(&store, AccountId::from_bytes([3; 32])).is_empty());
}

#[test]
fn an_account_without_read_positions_serves_no_row() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    store
        .message_archive()
        .note_space_reads(ACCOUNT, false, NOW)
        .unwrap();
    assert!(served(&store, ACCOUNT).is_empty());
    crate::message_archive::audit(&store.database()).unwrap();
}
