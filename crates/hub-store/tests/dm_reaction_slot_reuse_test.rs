//! D1-01: each reactor's reactions on one DM are one latest-state set, so a sibling that missed
//! changes converges on the newest set it receives, in any order, with no withdrawal kept.
use std::collections::BTreeSet;

use hub_core::{
    channel_reaction::ChannelReactionEmoji,
    direct_message::DirectMessageReactionSet,
    dm_history::DmHistoryReaction,
    ids::{AccountId, DeliveryId, DeviceId, PacketId},
};
use hub_crypto::{DeviceKeyBundle, LocalMessageDirection, OsEntropy};
use hub_store::{CopiedArchiveMessage, MessageArchiveHistoryEntry, Store};

const ACCOUNT: AccountId = AccountId::from_bytes([1; 32]);
const PEER: AccountId = AccountId::from_bytes([2; 32]);
/// A1: the own reaction target, bound to the account by salt `[3; 16]`.
fn target_id() -> DeliveryId {
    hub_core::direct_message::dm_delivery_id(ACCOUNT, &[3; 16])
}
const EMOJI: [&str; 21] = [
    "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r", "s",
    "t", "u",
];

fn target(store: &Store, device: &DeviceKeyBundle) {
    store
        .message_archive()
        .admit_copied(
            device,
            ACCOUNT,
            CopiedArchiveMessage {
                sibling_device_id: DeviceId::from_bytes([9; 32]),
                sibling_device_generation: 1,
                peer_account_id: PEER,
                direction: LocalMessageDirection::Outgoing,
                delivery_id: target_id(),
                packet_id: PacketId::from_bytes([4; 32]),
                created_at_ms: 1_000,
                content_type: hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
                body: &hub_core::direct_message::DirectMessage::encode_text(
                    "reaction target",
                    None,
                    [3; 16],
                )
                .unwrap(),
            },
            2_000,
            &mut OsEntropy,
        )
        .unwrap();
}

/// The account's whole set `emojis` (ascending) at `revision`, sent as delivery `[marker; 16]`.
fn change(emojis: &[&str], revision: u64, marker: u8, at: u64) -> DmHistoryReaction {
    DmHistoryReaction {
        target: target_id(),
        reaction_delivery_id: DeliveryId::from_bytes([marker; 16]),
        reactor: ACCOUNT,
        emojis: DirectMessageReactionSet::new(
            emojis
                .iter()
                .map(|emoji| ChannelReactionEmoji::new((*emoji).to_owned()).unwrap())
                .collect(),
        )
        .unwrap(),
        revision,
        reacted_at_ms: at,
        ext: Default::default(),
    }
}

fn admit(store: &Store, device: &DeviceKeyBundle, change: &DmHistoryReaction) -> bool {
    store
        .message_archive()
        .admit_copied_reaction(device, ACCOUNT, PEER, change, 100_000, &mut OsEntropy)
        .unwrap()
}

fn held(store: &Store, device: &DeviceKeyBundle) -> BTreeSet<String> {
    let rows = store
        .message_archive()
        .reactions(ACCOUNT, PEER, target_id())
        .unwrap();
    assert!(rows.len() <= 1, "one row per reactor");
    rows.into_iter()
        .flat_map(|row| row.open(device).unwrap().emojis.as_slice().to_vec())
        .map(|emoji| emoji.as_str().to_owned())
        .collect()
}

fn fresh() -> (tempfile::TempDir, Store, DeviceKeyBundle) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(Some(dir.path())).unwrap();
    let key = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    (dir, store, key)
}

#[test]
fn reusing_a_removed_emoji_slot_converges_for_an_offline_sibling() {
    let (_first_dir, first, first_key) = fresh();
    let (sibling_dir, sibling, sibling_key) = fresh();
    target(&first, &first_key);
    target(&sibling, &sibling_key);
    for count in 1..=20 {
        let added = change(
            &EMOJI[..count],
            count as u64,
            10 + count as u8,
            3_000 + count as u64,
        );
        assert!(admit(&first, &first_key, &added));
        assert!(admit(&sibling, &sibling_key, &added));
    }
    let (_, followed_through) = first.message_archive().history_log().unwrap();

    // While the sibling is offline, the user removes one reaction and adds another.
    // The set never exceeds the product's twenty-emoji limit.
    assert!(admit(
        &first,
        &first_key,
        &change(&EMOJI[1..20], 21, 100, 4_000)
    ));
    assert!(admit(
        &first,
        &first_key,
        &change(&EMOJI[1..21], 22, 101, 5_000)
    ));
    let expected = held(&first, &first_key);
    assert_eq!(expected.len(), 20);
    assert!(!expected.contains(EMOJI[0]));
    assert!(expected.contains(EMOJI[20]));

    // Follow the real persisted history page, opening/resealing its encrypted state exactly
    // as the sibling history protocol does; no copied reaction reducer is used.
    let page = first
        .message_archive()
        .history_page_at(ACCOUNT, followed_through, 64, 1_000_000, 100_000)
        .unwrap();
    assert_eq!(page.next_seq, page.head_seq);
    for entry in page.entries {
        if let MessageArchiveHistoryEntry::Reaction { reaction, .. } = entry {
            let body = reaction.open(&first_key).unwrap();
            let copied = DmHistoryReaction {
                target: reaction.target(),
                reaction_delivery_id: reaction.delivery_id(),
                reactor: reaction.reactor(),
                emojis: body.emojis,
                revision: body.revision,
                reacted_at_ms: reaction.reacted_at_ms(),
                ext: body.ext,
            };
            let _ = admit(&sibling, &sibling_key, &copied);
        }
    }
    drop(sibling);
    let sibling = Store::open(Some(sibling_dir.path())).unwrap();
    assert_eq!(
        held(&sibling, &sibling_key),
        expected,
        "following the complete changed history must remove the old emoji and install its replacement, also after restart"
    );
}

/// A late add the reactor made before withdrawing it never brings the emoji back: the
/// withdrawal is a newer set, whatever its clock says.
#[test]
fn a_late_add_after_a_withdrawal_from_the_same_reactor_stays_withdrawn() {
    let (_dir, store, key) = fresh();
    target(&store, &key);
    assert!(admit(&store, &key, &change(&["a", "b"], 2, 11, 3_000)));
    assert!(admit(&store, &key, &change(&["b"], 3, 12, 2_000)));
    assert!(!admit(&store, &key, &change(&["a"], 1, 10, 9_000)));
    assert!(!admit(&store, &key, &change(&["a", "b"], 2, 11, 3_000)));
    assert_eq!(held(&store, &key), BTreeSet::from(["b".to_owned()]));
}

/// Both arrival orders end on the same set: a known target, and a target that arrives after
/// the sets (the pending settlement). Equal revisions fall to the greater delivery id.
#[test]
fn every_arrival_order_converges_on_the_newest_set() {
    let sets = [
        change(&["a", "b"], 5, 10, 1_500),
        change(&["b"], 6, 11, 1_400),
        change(&["c"], 7, 20, 1_600),
        change(&["d"], 7, 21, 1_300),
    ];
    let expected = BTreeSet::from(["d".to_owned()]);
    for target_first in [true, false] {
        for reversed in [false, true] {
            let (_dir, store, key) = fresh();
            if target_first {
                target(&store, &key);
            }
            let order: Vec<_> = if reversed {
                sets.iter().rev().collect()
            } else {
                sets.iter().collect()
            };
            for set in order {
                admit(&store, &key, set);
            }
            if !target_first {
                target(&store, &key);
            }
            assert_eq!(
                held(&store, &key),
                expected,
                "target first: {target_first}, reversed: {reversed}"
            );
        }
    }
}
