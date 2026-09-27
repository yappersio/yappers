//! Store schema 70 (ADR 0055 plan slice S46c, additive): the content table
//! shapes of the unlimited-channel-history design (the S46 design's §3.3,
//! "Store tables (schema 70, clean reset)", content half only). This module
//! only declares the tables and their key encodings -- no admission,
//! authoring, read or fallout path writes or reads them yet. S46d (the
//! index writer) and later slices fill them; until then they stay empty and
//! unreferenced outside this module's own tests.
//!
//! **Governance tables deferred.** §3.3's governance tables
//! (`room_scoped_gov_records`, `_gov_subjects`, `_gov_dependents`,
//! `_gov_statements`, `_gov_chains`, `_gov_trie`) are out of scope for this
//! slice by orchestrator decision: compaction and authored statements move
//! to after the MVP, and a later governance slice will define their tables
//! against whatever shape that redesign settles on.
//!
//! Keys are fixed-width unless noted, integers big-endian, ids 32 bytes
//! (matching every existing scoped table's convention, see
//! `room_scoped_admission`'s own key helpers). A *topic* is a channel
//! authority scope id or the Space scope id (`RoomScopeId`). A *lane chain*
//! is topic ‖ device ‖ device generation (68 bytes). Every id that the
//! design names but that has no dedicated hub-core type yet (an
//! incarnation, a touch's target, a message id, a seal's operation id) is
//! carried here as the `RoomOperationId` of the operation that establishes
//! it -- the founding acceptance for an incarnation, the touched create for
//! a target or message id, the seal operation itself -- since that is
//! exactly how the design's own text identifies each of them.

use hub_core::ids::{AccountId, ChannelKeyEpochId, DeviceId, RoomId, RoomOperationId, RoomScopeId};
use redb::TableDefinition;

/// One [`CHAINS`]/[`CHAIN_POSITIONS`]/[`HELD_CHAINS`]/[`CHAIN_TOUCHES`] lane
/// chain component's length: topic(32) ++ device(32) ++ generation(4).
pub(crate) const LANE_CHAIN_KEY_BYTES: usize = 68;

/// `topic(32) ++ device(32) ++ generation(4, big-endian)`: the lane chain
/// component shared by every table keyed in part by a writer-lane chain.
pub(crate) fn lane_chain_key(
    topic: RoomScopeId,
    device: DeviceId,
    generation: u32,
) -> [u8; LANE_CHAIN_KEY_BYTES] {
    let mut key = [0_u8; LANE_CHAIN_KEY_BYTES];
    key[..32].copy_from_slice(topic.as_bytes());
    key[32..64].copy_from_slice(device.as_bytes());
    key[64..].copy_from_slice(&generation.to_be_bytes());
    key
}

// ---------------------------------------------------------------------
// Shared tables (content): a function of the stored operations and
// governance (design doc §3.3).
// ---------------------------------------------------------------------

pub(crate) const CHAIN_POSITIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_chain_positions");
/// One [`CHAIN_POSITIONS`] key's length: lane chain(68) ++ seq(8) ++ op(32).
/// Written for every stored lane operation; read for chain ranges, WantOps,
/// pulls and rebuild.
pub(crate) const CHAIN_POSITIONS_KEY_BYTES: usize = LANE_CHAIN_KEY_BYTES + 8 + 32;
/// `lane chain(68) ++ seq(8, big-endian) ++ op(32)`.
pub(crate) fn chain_positions_key(
    topic: RoomScopeId,
    device: DeviceId,
    generation: u32,
    seq: u64,
    op: RoomOperationId,
) -> [u8; CHAIN_POSITIONS_KEY_BYTES] {
    let mut key = [0_u8; CHAIN_POSITIONS_KEY_BYTES];
    key[..LANE_CHAIN_KEY_BYTES].copy_from_slice(&lane_chain_key(topic, device, generation));
    key[LANE_CHAIN_KEY_BYTES..LANE_CHAIN_KEY_BYTES + 8].copy_from_slice(&seq.to_be_bytes());
    key[LANE_CHAIN_KEY_BYTES + 8..].copy_from_slice(op.as_bytes());
    key
}

pub(crate) const CONTENT: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_content");
/// One [`CONTENT`] key's length: the content operation's own id.
pub(crate) const CONTENT_KEY_BYTES: usize = 32;
/// `op(32)`.
pub(crate) fn content_key(op: RoomOperationId) -> [u8; CONTENT_KEY_BYTES] {
    *op.as_bytes()
}

pub(crate) const CHAINS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("room_scoped_chains");
/// One [`CHAINS`] key's length: the lane chain alone.
pub(crate) const CHAINS_KEY_BYTES: usize = LANE_CHAIN_KEY_BYTES;
/// `lane chain(68)`. Written when a chain's first operation is stored, and
/// on fallout; read by admission, fallout and overlays.
pub(crate) fn chains_key(
    topic: RoomScopeId,
    device: DeviceId,
    generation: u32,
) -> [u8; CHAINS_KEY_BYTES] {
    lane_chain_key(topic, device, generation)
}

pub(crate) const HELD_CHAINS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_held_chains");
/// One [`HELD_CHAINS`] key's length: room(32) ++ topic(32) ++ chain(68).
pub(crate) const HELD_CHAINS_KEY_BYTES: usize = 32 + 32 + LANE_CHAIN_KEY_BYTES;
/// `room(32) ++ topic(32) ++ lane chain(68)`. Written on profile changes;
/// read when loading the held-range overlay at open.
pub(crate) fn held_chains_key(
    room: RoomId,
    topic: RoomScopeId,
    device: DeviceId,
    generation: u32,
) -> [u8; HELD_CHAINS_KEY_BYTES] {
    let mut key = [0_u8; HELD_CHAINS_KEY_BYTES];
    key[..32].copy_from_slice(room.as_bytes());
    key[32..64].copy_from_slice(topic.as_bytes());
    key[64..].copy_from_slice(&lane_chain_key(topic, device, generation));
    key
}

pub(crate) const LANES: TableDefinition<&[u8], &[u8]> = TableDefinition::new("room_scoped_lanes");
/// One [`LANES`] key's length: topic(32) ++ account(32) ++ incarnation(32).
pub(crate) const LANES_KEY_BYTES: usize = 32 + 32 + 32;
/// `topic(32) ++ account(32) ++ incarnation(32, the founding acceptance's
/// operation id)`. Written for a lane's first operation; read for lane
/// enumeration (replaces the known-scope registry's former read cap, design
/// doc §2.6 class C3).
pub(crate) fn lanes_key(
    topic: RoomScopeId,
    account: AccountId,
    incarnation: RoomOperationId,
) -> [u8; LANES_KEY_BYTES] {
    let mut key = [0_u8; LANES_KEY_BYTES];
    key[..32].copy_from_slice(topic.as_bytes());
    key[32..64].copy_from_slice(account.as_bytes());
    key[64..].copy_from_slice(incarnation.as_bytes());
    key
}

pub(crate) const TIMELINE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_timeline");
/// One [`TIMELINE`] key's length: topic(32) ++ created_at(8) ++ op(32).
pub(crate) const TIMELINE_KEY_BYTES: usize = 32 + 8 + 32;
/// `topic(32) ++ created_at_ms(8, big-endian) ++ op(32)`. Written for a
/// create that is Effective or Held(EpochUnknown); read for pages, badges
/// and search.
pub(crate) fn timeline_key(
    topic: RoomScopeId,
    created_at_ms: u64,
    op: RoomOperationId,
) -> [u8; TIMELINE_KEY_BYTES] {
    let mut key = [0_u8; TIMELINE_KEY_BYTES];
    key[..32].copy_from_slice(topic.as_bytes());
    key[32..40].copy_from_slice(&created_at_ms.to_be_bytes());
    key[40..].copy_from_slice(op.as_bytes());
    key
}

pub(crate) const MESSAGES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_messages");
/// One [`MESSAGES`] key's length: the create operation's own id.
pub(crate) const MESSAGES_KEY_BYTES: usize = 32;
/// `create op(32)`. Written for creates and their touches; read for pages
/// and read marks.
pub(crate) fn messages_key(create_op: RoomOperationId) -> [u8; MESSAGES_KEY_BYTES] {
    *create_op.as_bytes()
}

pub(crate) const TOUCHES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_touches");
/// One [`TOUCHES`] key's length: target(32) ++ kind(1) ++ created_at(8) ++
/// op(32).
pub(crate) const TOUCHES_KEY_BYTES: usize = 32 + 1 + 8 + 32;
/// `target(32, the touched create's operation id) ++ kind(1) ++
/// created_at_ms(8, big-endian) ++ op(32)`. Written for edits, tombstones
/// and reactions; read for per-message lists.
pub(crate) fn touches_key(
    target: RoomOperationId,
    kind: u8,
    created_at_ms: u64,
    op: RoomOperationId,
) -> [u8; TOUCHES_KEY_BYTES] {
    let mut key = [0_u8; TOUCHES_KEY_BYTES];
    key[..32].copy_from_slice(target.as_bytes());
    key[32] = kind;
    key[33..41].copy_from_slice(&created_at_ms.to_be_bytes());
    key[41..].copy_from_slice(op.as_bytes());
    key
}

pub(crate) const CHAIN_TOUCHES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_chain_touches");
/// One [`CHAIN_TOUCHES`] key's length: lane chain(68) ++ seq(8) ++ op(32).
pub(crate) const CHAIN_TOUCHES_KEY_BYTES: usize = LANE_CHAIN_KEY_BYTES + 8 + 32;
/// `lane chain(68) ++ seq(8, big-endian) ++ op(32)`. Written for touching
/// operations; read for fallout over a chain range.
pub(crate) fn chain_touches_key(
    topic: RoomScopeId,
    device: DeviceId,
    generation: u32,
    seq: u64,
    op: RoomOperationId,
) -> [u8; CHAIN_TOUCHES_KEY_BYTES] {
    let mut key = [0_u8; CHAIN_TOUCHES_KEY_BYTES];
    key[..LANE_CHAIN_KEY_BYTES].copy_from_slice(&lane_chain_key(topic, device, generation));
    key[LANE_CHAIN_KEY_BYTES..LANE_CHAIN_KEY_BYTES + 8].copy_from_slice(&seq.to_be_bytes());
    key[LANE_CHAIN_KEY_BYTES + 8..].copy_from_slice(op.as_bytes());
    key
}

pub(crate) const MESSAGE_IDS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_message_ids");
/// One [`MESSAGE_IDS`] key's length: topic(32) ++ message_id(32) ++
/// created_at(8) ++ op(32).
pub(crate) const MESSAGE_IDS_KEY_BYTES: usize = 32 + 32 + 8 + 32;
/// `topic(32) ++ message_id(32, the create's operation id) ++
/// created_at_ms(8, big-endian) ++ op(32)`. Written for creates; read for
/// reactions and pins by id.
pub(crate) fn message_ids_key(
    topic: RoomScopeId,
    message_id: RoomOperationId,
    created_at_ms: u64,
    op: RoomOperationId,
) -> [u8; MESSAGE_IDS_KEY_BYTES] {
    let mut key = [0_u8; MESSAGE_IDS_KEY_BYTES];
    key[..32].copy_from_slice(topic.as_bytes());
    key[32..64].copy_from_slice(message_id.as_bytes());
    key[64..72].copy_from_slice(&created_at_ms.to_be_bytes());
    key[72..].copy_from_slice(op.as_bytes());
    key
}

pub(crate) const EPOCH_CONTENT: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_epoch_content");
/// One [`EPOCH_CONTENT`] key's length: epoch(32) ++ op(32).
pub(crate) const EPOCH_CONTENT_KEY_BYTES: usize = 32 + 32;
/// `epoch(32) ++ op(32)`. Written for publications, reactions and seals;
/// read for epoch release and flips.
pub(crate) fn epoch_content_key(
    epoch: ChannelKeyEpochId,
    op: RoomOperationId,
) -> [u8; EPOCH_CONTENT_KEY_BYTES] {
    let mut key = [0_u8; EPOCH_CONTENT_KEY_BYTES];
    key[..32].copy_from_slice(epoch.as_bytes());
    key[32..].copy_from_slice(op.as_bytes());
    key
}

pub(crate) const KEY_GRANTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_key_grants");
/// One [`KEY_GRANTS`] key's length: epoch(32) ++ device(32) ++ seal
/// op(32) ++ index(2).
pub(crate) const KEY_GRANTS_KEY_BYTES: usize = 32 + 32 + 32 + 2;
/// `epoch(32) ++ device(32) ++ seal op(32) ++ index(2, big-endian)`.
/// Written for seals; read for key resolution in operation-id order.
pub(crate) fn key_grants_key(
    epoch: ChannelKeyEpochId,
    device: DeviceId,
    seal_op: RoomOperationId,
    index: u16,
) -> [u8; KEY_GRANTS_KEY_BYTES] {
    let mut key = [0_u8; KEY_GRANTS_KEY_BYTES];
    key[..32].copy_from_slice(epoch.as_bytes());
    key[32..64].copy_from_slice(device.as_bytes());
    key[64..96].copy_from_slice(seal_op.as_bytes());
    key[96..].copy_from_slice(&index.to_be_bytes());
    key
}

pub(crate) const SEAL_RECIPIENTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_seal_recipients");
/// One [`SEAL_RECIPIENTS`] key's length: incarnation(32) ++ seal op(32).
pub(crate) const SEAL_RECIPIENTS_KEY_BYTES: usize = 32 + 32;
/// `incarnation(32, the founding acceptance's operation id) ++ seal
/// op(32)`. Written for seals; read for incarnation flips and per-grant
/// waiting.
pub(crate) fn seal_recipients_key(
    incarnation: RoomOperationId,
    seal_op: RoomOperationId,
) -> [u8; SEAL_RECIPIENTS_KEY_BYTES] {
    let mut key = [0_u8; SEAL_RECIPIENTS_KEY_BYTES];
    key[..32].copy_from_slice(incarnation.as_bytes());
    key[32..].copy_from_slice(seal_op.as_bytes());
    key
}

pub(crate) const FINGERPRINTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_fingerprints");
/// One [`FINGERPRINTS`] key's length: room(32) ++ topic(32) ++
/// account(32).
pub(crate) const FINGERPRINTS_KEY_BYTES: usize = 32 + 32 + 32;
/// `room(32) ++ topic(32) ++ account(32)`. Written for fallout planning;
/// read for change detection.
pub(crate) fn fingerprints_key(
    room: RoomId,
    topic: RoomScopeId,
    account: AccountId,
) -> [u8; FINGERPRINTS_KEY_BYTES] {
    let mut key = [0_u8; FINGERPRINTS_KEY_BYTES];
    key[..32].copy_from_slice(room.as_bytes());
    key[32..64].copy_from_slice(topic.as_bytes());
    key[64..].copy_from_slice(account.as_bytes());
    key
}

/// `scope ‖ rev`: every commit writes it; cache stamps read it. The value
/// is a plain `u64`, unlike every byte-blob table above, matching
/// `schema::ROOM_SCOPED_ADMISSION_REVISION`'s own convention for a single
/// counter value.
pub(crate) const SCOPE_REVISION: TableDefinition<&[u8], u64> =
    TableDefinition::new("room_scoped_scope_revision");
/// One [`SCOPE_REVISION`] key's length: the scope id alone.
pub(crate) const SCOPE_REVISION_KEY_BYTES: usize = 32;
/// `scope(32)`.
pub(crate) fn scope_revision_key(scope: RoomScopeId) -> [u8; SCOPE_REVISION_KEY_BYTES] {
    *scope.as_bytes()
}

pub(crate) const FALLOUT: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_fallout");
/// One [`FALLOUT`] key's length: room(32) ++ topic(32) ++ seqno(8).
pub(crate) const FALLOUT_KEY_BYTES: usize = 32 + 32 + 8;
/// `room(32) ++ topic(32) ++ seqno(8, big-endian)`. Written for fallout;
/// read to drain, and to build the overlay at open.
pub(crate) fn fallout_key(room: RoomId, topic: RoomScopeId, seqno: u64) -> [u8; FALLOUT_KEY_BYTES] {
    let mut key = [0_u8; FALLOUT_KEY_BYTES];
    key[..32].copy_from_slice(room.as_bytes());
    key[32..64].copy_from_slice(topic.as_bytes());
    key[64..].copy_from_slice(&seqno.to_be_bytes());
    key
}

pub(crate) const INDEX_META: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_index_meta");
/// One [`INDEX_META`] key's length: the room id alone.
pub(crate) const INDEX_META_KEY_BYTES: usize = 32;
/// `room(32)`. Written by fallout and rebuild; read at open.
pub(crate) fn index_meta_key(room: RoomId) -> [u8; INDEX_META_KEY_BYTES] {
    *room.as_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use redb::TableHandle;

    const ROOM: RoomId = RoomId::from_bytes([1; 32]);
    const TOPIC: RoomScopeId = RoomScopeId::from_bytes([2; 32]);
    const DEVICE: DeviceId = DeviceId::from_bytes([3; 32]);
    const GENERATION: u32 = 7;
    const ACCOUNT: AccountId = AccountId::from_bytes([4; 32]);
    const OP: RoomOperationId = RoomOperationId::from_bytes([5; 32]);
    const OP2: RoomOperationId = RoomOperationId::from_bytes([6; 32]);
    const EPOCH: ChannelKeyEpochId = ChannelKeyEpochId::from_bytes([8; 32]);

    /// Every fixed-width key builder produces exactly the byte length its
    /// design-doc table row states (design doc §3.3).
    #[test]
    fn fixed_width_keys_match_their_documented_length() {
        assert_eq!(lane_chain_key(TOPIC, DEVICE, GENERATION).len(), 68);
        assert_eq!(
            chain_positions_key(TOPIC, DEVICE, GENERATION, 1, OP).len(),
            108
        );
        assert_eq!(content_key(OP).len(), 32);
        assert_eq!(chains_key(TOPIC, DEVICE, GENERATION).len(), 68);
        assert_eq!(held_chains_key(ROOM, TOPIC, DEVICE, GENERATION).len(), 132);
        assert_eq!(lanes_key(TOPIC, ACCOUNT, OP).len(), 96);
        assert_eq!(timeline_key(TOPIC, 1, OP).len(), 72);
        assert_eq!(messages_key(OP).len(), 32);
        assert_eq!(touches_key(OP, 1, 1, OP2).len(), 73);
        assert_eq!(
            chain_touches_key(TOPIC, DEVICE, GENERATION, 1, OP).len(),
            108
        );
        assert_eq!(message_ids_key(TOPIC, OP, 1, OP2).len(), 104);
        assert_eq!(epoch_content_key(EPOCH, OP).len(), 64);
        assert_eq!(key_grants_key(EPOCH, DEVICE, OP, 0).len(), 98);
        assert_eq!(seal_recipients_key(OP, OP2).len(), 64);
        assert_eq!(fingerprints_key(ROOM, TOPIC, ACCOUNT).len(), 96);
        assert_eq!(scope_revision_key(TOPIC).len(), 32);
        assert_eq!(fallout_key(ROOM, TOPIC, 1).len(), 72);
        assert_eq!(index_meta_key(ROOM).len(), 32);
    }

    /// [`CHAIN_POSITIONS`] keys are read back in `author_seq` order by a
    /// plain byte-range scan: increasing sequence must strictly increase
    /// the key, and every key for one chain must share that chain's exact
    /// byte prefix so a scan can be bounded to it (design doc §3.3's
    /// "chain ranges, WantOps, pulls, rebuild").
    #[test]
    fn chain_positions_key_orders_by_sequence_within_its_chain_prefix() {
        let prefix = lane_chain_key(TOPIC, DEVICE, GENERATION);
        let low = chain_positions_key(TOPIC, DEVICE, GENERATION, 1, OP);
        let high = chain_positions_key(TOPIC, DEVICE, GENERATION, 2, OP);
        assert!(low < high);
        assert!(low.starts_with(&prefix));
        assert!(high.starts_with(&prefix));

        // A different chain's key never falls inside this chain's range,
        // however its `seq`/`op` compare, because the chain prefix itself
        // already differs.
        let other_chain = chain_positions_key(TOPIC, DEVICE, GENERATION + 1, 0, OP);
        assert!(!other_chain.starts_with(&prefix));
    }

    /// [`TIMELINE`] keys are read back in `created_at_ms` order within one
    /// topic, and one topic's rows share its exact byte prefix (design doc
    /// §3.3's "pages, badges, search").
    #[test]
    fn timeline_key_orders_by_created_at_within_its_topic_prefix() {
        let earlier = timeline_key(TOPIC, 10, OP);
        let later = timeline_key(TOPIC, 20, OP);
        assert!(earlier < later);
        assert!(earlier.starts_with(TOPIC.as_bytes()));

        // Two creates at the same instant order by operation id, never
        // colliding as long as their ids differ.
        let same_instant_low = timeline_key(TOPIC, 10, OP);
        let same_instant_high = timeline_key(TOPIC, 10, OP2);
        assert!(same_instant_low < same_instant_high);
    }

    /// [`TOUCHES`] keys are read back per message (by `target` prefix), in
    /// `created_at_ms` order within that message (design doc §3.3's
    /// "per-message lists").
    #[test]
    fn touches_key_orders_by_created_at_within_its_target_prefix() {
        let prefix = OP.as_bytes();
        let earlier = touches_key(OP, 1, 10, OP2);
        let later = touches_key(OP, 1, 20, OP2);
        assert!(earlier < later);
        assert!(earlier.starts_with(prefix));
        assert!(later.starts_with(prefix));

        let other_target = touches_key(OP2, 1, 10, OP2);
        assert!(!other_target.starts_with(prefix));
    }

    /// [`CHAIN_TOUCHES`] keys are read back over a chain's sequence range
    /// (design doc §3.3's "fallout over a chain range").
    #[test]
    fn chain_touches_key_orders_by_sequence_within_its_chain_prefix() {
        let prefix = lane_chain_key(TOPIC, DEVICE, GENERATION);
        let low = chain_touches_key(TOPIC, DEVICE, GENERATION, 1, OP);
        let high = chain_touches_key(TOPIC, DEVICE, GENERATION, 5, OP);
        assert!(low < high);
        assert!(low.starts_with(&prefix));
        assert!(high.starts_with(&prefix));
    }

    /// [`FALLOUT`] tasks drain in `seqno` order within one (room, topic)
    /// (design doc §3.3's "drain; overlays at open").
    #[test]
    fn fallout_key_orders_by_seqno_within_its_room_topic_prefix() {
        let mut prefix = Vec::new();
        prefix.extend_from_slice(ROOM.as_bytes());
        prefix.extend_from_slice(TOPIC.as_bytes());
        let low = fallout_key(ROOM, TOPIC, 1);
        let high = fallout_key(ROOM, TOPIC, 2);
        assert!(low < high);
        assert!(low.starts_with(prefix.as_slice()));
    }

    /// [`KEY_GRANTS`] resolves in operation-id order at a fixed `index`,
    /// and distinct indices of the same seal never collide (design doc
    /// §3.3's "key resolution in op-id order").
    #[test]
    fn key_grants_key_orders_by_seal_op_then_index() {
        let low = key_grants_key(EPOCH, DEVICE, OP, 0);
        let high = key_grants_key(EPOCH, DEVICE, OP2, 0);
        assert!(OP.as_bytes() < OP2.as_bytes());
        assert!(low < high);
        let first = key_grants_key(EPOCH, DEVICE, OP, 0);
        let second = key_grants_key(EPOCH, DEVICE, OP, 1);
        assert!(first < second);
    }

    /// Every table constant's own name round-trips through redb's table
    /// naming (guards against a copy-paste duplicate among the 17 tables
    /// this module adds).
    #[test]
    fn table_names_are_unique() {
        let names: Vec<String> = vec![
            CHAIN_POSITIONS.name().to_owned(),
            CONTENT.name().to_owned(),
            CHAINS.name().to_owned(),
            HELD_CHAINS.name().to_owned(),
            LANES.name().to_owned(),
            TIMELINE.name().to_owned(),
            MESSAGES.name().to_owned(),
            TOUCHES.name().to_owned(),
            CHAIN_TOUCHES.name().to_owned(),
            MESSAGE_IDS.name().to_owned(),
            EPOCH_CONTENT.name().to_owned(),
            KEY_GRANTS.name().to_owned(),
            SEAL_RECIPIENTS.name().to_owned(),
            FINGERPRINTS.name().to_owned(),
            SCOPE_REVISION.name().to_owned(),
            FALLOUT.name().to_owned(),
            INDEX_META.name().to_owned(),
        ];
        let unique: std::collections::BTreeSet<_> = names.iter().collect();
        assert_eq!(unique.len(), names.len());
    }
}
