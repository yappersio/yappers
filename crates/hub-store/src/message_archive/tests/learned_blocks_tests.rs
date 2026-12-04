//! A sibling's history can arrive before its account-policy checkpoint.
use super::*;
use hub_core::{
    channel_reaction::ChannelReactionEmoji, dm_history::DmHistoryReaction, ids::OperationId,
};
use hub_viewbase::BlockInterval;

const START: u64 = 1_000_000;
const END: u64 = 1_600_000;
const DURING: u64 = 1_300_000;

fn learn(store: &Store, account: AccountId, peer: AccountId) {
    let write = store.database().begin_write().unwrap();
    crate::account_blocks::record_intervals_in_write(
        &write,
        account,
        &std::collections::BTreeMap::from([(
            peer,
            vec![BlockInterval {
                block_operation_id: OperationId::from_bytes([9; 32]),
                blocked_at_ms: START,
                unblocked_at_ms: Some(END),
            }],
        )]),
    )
    .unwrap();
    write.commit().unwrap();
}

fn reaction(target: DeliveryId, reactor: AccountId) -> DmHistoryReaction {
    let mut reaction_delivery = *target.as_bytes();
    reaction_delivery[0] ^= 0x50;
    DmHistoryReaction {
        target,
        reaction_delivery_id: DeliveryId::from_bytes(reaction_delivery),
        reactor,
        emojis: vec![ChannelReactionEmoji::new("\u{1f44d}".to_owned()).unwrap()]
            .try_into()
            .unwrap(),
        revision: 1,
        reacted_at_ms: DURING,
        ext: Default::default(),
    }
}

#[test]
fn a_late_block_interval_removes_the_earlier_sibling_copy_and_peer_changes() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(170);
    let (account, peer) = (test_account(170), test_account(171));
    let archive = store.message_archive();
    for (marker, at, direction) in [
        (41, DURING, LocalMessageDirection::Incoming),
        (42, START - 1, LocalMessageDirection::Incoming),
        (43, DURING, LocalMessageDirection::Outgoing),
        (46, START - 1, LocalMessageDirection::Incoming),
    ] {
        assert!(matches!(
            copied(&store, &device, account, peer, marker, at, direction),
            MessageArchiveInsertOutcome::Inserted { .. }
        ));
    }
    let edit = DmHistoryEdit {
        edited_at_ms: DURING,
        ..edit(peer, 42, Some(ActivityDirection::RECEIVED))
    };
    assert!(
        archive
            .admit_copied_edit(&device, account, peer, &edit, END + 1, &mut TestEntropy(1))
            .unwrap()
    );
    for (target, reactor) in [(bound_id(account, 43), peer), (bound_id(peer, 42), account)] {
        assert!(
            archive
                .admit_copied_reaction(
                    &device,
                    account,
                    peer,
                    &reaction(target, reactor),
                    END + 1,
                    &mut TestEntropy(2)
                )
                .unwrap()
        );
    }
    assert!(copied_delete(
        &store,
        account,
        peer,
        bound_id(peer, 46),
        DURING
    ));
    let before = archive.page_at(account, peer, None, 20, END + 2).unwrap();
    assert_eq!(before.messages.len(), 3);
    assert_eq!(before.edits.len(), 1);
    for target in [bound_id(peer, 42), bound_id(account, 43)] {
        assert_eq!(archive.reactions(account, peer, target).unwrap().len(), 1);
    }

    learn(&store, account, peer);
    let after = archive.page_at(account, peer, None, 20, END + 2).unwrap();
    assert_eq!(after.messages.len(), 2);
    assert!(
        after
            .messages
            .iter()
            .all(|m| m.delivery_id != bound_id(peer, 41))
    );
    assert!(after.edits.is_empty());
    assert!(
        archive
            .reactions(account, peer, bound_id(account, 43))
            .unwrap()
            .is_empty()
    );
    let own = archive
        .reactions(account, peer, bound_id(peer, 42))
        .unwrap();
    assert_eq!(own.len(), 1);
    assert_eq!(own[0].reactor(), account);
    // A peer's blocked-time delete no longer suppresses an earlier genuine DM on replay.
    assert!(matches!(
        copied(
            &store,
            &device,
            account,
            peer,
            46,
            START - 1,
            LocalMessageDirection::Incoming
        ),
        MessageArchiveInsertOutcome::Inserted { .. }
    ));
    assert!(!matches!(
        copied(
            &store,
            &device,
            account,
            peer,
            41,
            DURING,
            LocalMessageDirection::Incoming
        ),
        MessageArchiveInsertOutcome::Inserted { .. }
    ));
    super::super::super::audit::audit(&store.database()).unwrap();
    drop(store);
    let reopened = Store::open(Some(directory.path())).unwrap();
    let after = reopened
        .message_archive()
        .page_at(account, peer, None, 20, END + 2)
        .unwrap();
    assert_eq!(after.messages.len(), 3);
    assert!(after.edits.is_empty());
    assert_eq!(
        reopened
            .message_archive()
            .reactions(account, peer, bound_id(peer, 42))
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn learning_the_interval_keeps_outside_times_own_items_and_other_conversations() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(170);
    let (account, peer, other) = (test_account(170), test_account(171), test_account(172));
    for (marker, at) in [(1, START - 1), (2, START), (3, END - 1), (4, END)] {
        copied(
            &store,
            &device,
            account,
            peer,
            marker,
            at,
            LocalMessageDirection::Incoming,
        );
    }
    copied(
        &store,
        &device,
        account,
        peer,
        5,
        DURING,
        LocalMessageDirection::Outgoing,
    );
    copied(
        &store,
        &device,
        account,
        other,
        6,
        DURING,
        LocalMessageDirection::Incoming,
    );
    learn(&store, account, peer);
    let page = store
        .message_archive()
        .page_at(account, peer, None, 20, END + 2)
        .unwrap();
    let mut deliveries: Vec<_> = page.messages.iter().map(|m| m.delivery_id).collect();
    deliveries.sort();
    assert_eq!(deliveries, {
        let mut expected = [bound_id(peer, 1), bound_id(peer, 4), bound_id(account, 5)];
        expected.sort();
        expected
    });
    assert_eq!(
        store
            .message_archive()
            .page_at(account, other, None, 20, END + 2)
            .unwrap()
            .messages
            .len(),
        1
    );
    super::super::super::audit::audit(&store.database()).unwrap();
}

#[test]
fn learning_an_interval_removes_blocked_pending_changes_before_their_target_arrives() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Some(directory.path())).unwrap();
    let device = test_device(170);
    let (account, peer) = (test_account(170), test_account(171));
    let archive = store.message_archive();
    let edit = DmHistoryEdit {
        edited_at_ms: DURING,
        ..edit(peer, 44, Some(ActivityDirection::RECEIVED))
    };
    archive
        .admit_copied_edit(&device, account, peer, &edit, END + 1, &mut TestEntropy(3))
        .unwrap();
    archive
        .admit_copied_reaction(
            &device,
            account,
            peer,
            &reaction(bound_id(peer, 44), peer),
            END + 1,
            &mut TestEntropy(4),
        )
        .unwrap();
    let write = store.database().begin_write().unwrap();
    super::super::super::changes::apply_delete_in_write(
        &write,
        &super::super::super::changes::DeleteChange {
            account_id: account,
            peer_account_id: peer,
            author_account_id: peer,
            target: bound_id(peer, 45),
            delete_delivery_id: DeliveryId::from_bytes([95; 16]),
            deleted_at_ms: DURING,
            admitted_at_ms: END + 1,
        },
    )
    .unwrap();
    write.commit().unwrap();
    learn(&store, account, peer);
    copied(
        &store,
        &device,
        account,
        peer,
        44,
        START - 1,
        LocalMessageDirection::Incoming,
    );
    copied(
        &store,
        &device,
        account,
        peer,
        45,
        START - 1,
        LocalMessageDirection::Incoming,
    );
    let page = archive.page_at(account, peer, None, 20, END + 2).unwrap();
    assert_eq!(page.messages.len(), 2);
    assert!(page.edits.is_empty());
    assert!(
        archive
            .reactions(account, peer, bound_id(peer, 44))
            .unwrap()
            .is_empty()
    );
    super::super::super::audit::audit(&store.database()).unwrap();
}
