//! D1-01: an offline sibling receives a removal before its emoji slot is reused.
use std::collections::BTreeSet;

use hub_core::{
    channel_reaction::ChannelReactionEmoji,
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

fn change(emoji: &str, present: bool, marker: u8, at: u64) -> DmHistoryReaction {
    DmHistoryReaction {
        target: target_id(),
        reaction_delivery_id: DeliveryId::from_bytes([marker; 16]),
        reactor: ACCOUNT,
        emoji: ChannelReactionEmoji::new(emoji.to_owned()).unwrap(),
        present,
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

fn present(store: &Store, device: &DeviceKeyBundle) -> BTreeSet<String> {
    store
        .message_archive()
        .reactions(ACCOUNT, PEER, target_id())
        .unwrap()
        .into_iter()
        .map(|row| row.open(device).unwrap())
        .filter(|body| body.present)
        .map(|body| body.emoji.as_str().to_owned())
        .collect()
}

#[test]
fn reusing_a_removed_emoji_slot_converges_for_an_offline_sibling() {
    let first_dir = tempfile::tempdir().unwrap();
    let sibling_dir = tempfile::tempdir().unwrap();
    let first = Store::open(Some(first_dir.path())).unwrap();
    let sibling = Store::open(Some(sibling_dir.path())).unwrap();
    let first_key = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let sibling_key = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    target(&first, &first_key);
    target(&sibling, &sibling_key);
    for (index, emoji) in EMOJI[..20].iter().enumerate() {
        let added = change(emoji, true, 10 + index as u8, 3_000 + index as u64);
        assert!(admit(&first, &first_key, &added));
        assert!(admit(&sibling, &sibling_key, &added));
    }
    let (_, followed_through) = first.message_archive().history_log().unwrap();

    // While the sibling is offline, the user removes one reaction and adds another.
    // The active set never exceeds the product's twenty-emoji limit.
    assert!(admit(
        &first,
        &first_key,
        &change(EMOJI[0], false, 100, 4_000)
    ));
    assert!(admit(
        &first,
        &first_key,
        &change(EMOJI[20], true, 101, 5_000)
    ));
    let expected = present(&first, &first_key);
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
                emoji: body.emoji,
                present: body.present,
                reacted_at_ms: reaction.reacted_at_ms(),
                ext: body.ext,
            };
            let _ = admit(&sibling, &sibling_key, &copied);
        }
    }
    drop(sibling);
    let sibling = Store::open(Some(sibling_dir.path())).unwrap();
    assert_eq!(
        present(&sibling, &sibling_key),
        expected,
        "following the complete changed history must remove the old emoji and install its replacement, also after restart"
    );
}
