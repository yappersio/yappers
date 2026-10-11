//! Store schema 70: the content index of the unlimited-channel-history design
//! (the S46 design's section 3.3, "Store tables (schema 70, clean reset)",
//! content half only). ADR 0055 plan slice S46c declared the tables and their
//! key encodings; slice S46d opens them to the index writer outside this
//! crate: [`RoomScopedIndexTable`] names each table it reads and writes, a
//! [`RoomScopedIndexDelta`] carries its puts and deletes into an admission
//! batch's own transaction or into [`Store::commit_room_scoped_index`] alone,
//! and [`Store::room_scoped_index_get`] / [`Store::room_scoped_index_range`]
//! read rows back. Values are opaque bytes here: the writer owns their
//! encoding. Slice S46f (schema 72) adds the per-device tables of the decrypt
//! worker -- its queue, the reaction cache (re-keyed), winners and chips, and
//! the attachment references -- which the same writer reads and writes, and
//! slice S46g the per-device list of publications stored without their
//! channel objects, which admission writes beside them.
//!
//! **Governance tables (schema 73).** Plan slice S46m adds the subject
//! model's six governance tables (the design's section 3.3, revision 4):
//! every governance record this device stores ([`GOV_RECORDS`]), its chain
//! position ([`GOV_POSITIONS`]), each subject's heads ([`GOV_SUBJECTS`]),
//! who names whom ([`GOV_DEPENDENTS`]), each loss's and channel record's
//! derived frontier ([`GOV_FRONTIERS`]) and each governance chain's tip
//! ([`GOV_CHAINS`]). Admission writes them in its own transaction beside the
//! records; nothing is ever dropped from them in the MVP. Where the design
//! keys a table by operation or chain alone, the room or topic comes first
//! here, so a room's records and a topic's chains are each one range.
//!
//! Keys are fixed-width, integers big-endian, ids 32 bytes (matching every
//! existing scoped table's convention, see `room_scoped_admission`'s own key
//! helpers). A *topic* is a channel authority scope id or the Space scope id
//! (`RoomScopeId`). A *lane scope* is a writer lane's own `RoomScopeId`,
//! which already encodes its channel, account and incarnation, and a *lane
//! chain* is lane scope ++ device ++ device generation (68 bytes). An
//! incarnation, a touch's target and a seal are carried as the
//! `RoomOperationId` of the operation that establishes them -- the founding
//! acceptance, the touched create, the seal operation itself -- since that is
//! exactly how the design's own text identifies each of them.

use std::collections::BTreeMap;

use hub_core::ids::{
    AccountId, ChainRef, ChannelKeyEpochId, DeviceId, RoomChannelId, RoomId, RoomMessageId,
    RoomOperationId, RoomScopeId,
};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata, TableDefinition};

use crate::{
    Store, StoreError,
    room_scoped_admission::{
        RoomScopedAdmissionError, commit_deferred_write, commit_durable_write,
        configure_deferred_write, configure_durable_write,
    },
};

/// One lane chain component's length: lane scope(32) ++ device(32) ++
/// generation(4).
pub const LANE_CHAIN_KEY_BYTES: usize = 68;

type IndexRows = Vec<(Vec<u8>, Vec<u8>)>;

/// `lane scope(32) ++ device(32) ++ generation(4, big-endian)`: the lane
/// chain component shared by every table keyed in part by a writer-lane
/// chain.
pub fn lane_chain_key(
    lane_scope: RoomScopeId,
    device: DeviceId,
    generation: u32,
) -> [u8; LANE_CHAIN_KEY_BYTES] {
    let mut key = [0_u8; LANE_CHAIN_KEY_BYTES];
    key[..32].copy_from_slice(lane_scope.as_bytes());
    key[32..64].copy_from_slice(device.as_bytes());
    key[64..].copy_from_slice(&generation.to_be_bytes());
    key
}

// ---------------------------------------------------------------------
// Shared tables (content): a function of the stored operations and
// governance (design doc section 3.3).
// ---------------------------------------------------------------------

pub(crate) const CHAIN_POSITIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_chain_positions");
/// One [`CHAIN_POSITIONS`] key's length: lane chain(68) ++ seq(8) ++ op(32).
/// Written for every stored lane operation; read for chain ranges, WantOps,
/// pulls and rebuild.
pub const CHAIN_POSITIONS_KEY_BYTES: usize = LANE_CHAIN_KEY_BYTES + 8 + 32;
/// `lane chain(68) ++ seq(8, big-endian) ++ op(32)`.
pub fn chain_positions_key(
    lane_scope: RoomScopeId,
    device: DeviceId,
    generation: u32,
    seq: u64,
    op: RoomOperationId,
) -> [u8; CHAIN_POSITIONS_KEY_BYTES] {
    let mut key = [0_u8; CHAIN_POSITIONS_KEY_BYTES];
    key[..LANE_CHAIN_KEY_BYTES].copy_from_slice(&lane_chain_key(lane_scope, device, generation));
    key[LANE_CHAIN_KEY_BYTES..LANE_CHAIN_KEY_BYTES + 8].copy_from_slice(&seq.to_be_bytes());
    key[LANE_CHAIN_KEY_BYTES + 8..].copy_from_slice(op.as_bytes());
    key
}

/// P-SPACE-AUTHZ (schema 84): each writer lane chain's `ANCHORED`
/// operations, keyed as [`chain_positions_key`] keys a position: lane
/// chain(68) ++ seq(8) ++ op(32), its anchor the value. Written when one is
/// stored; read by its lane chain prefix when the chain's profile is judged.
pub(crate) const LANE_ANCHORS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_lane_anchors");

pub(crate) const CONTENT: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_content");
/// One [`CONTENT`] key's length: the content operation's own id.
pub const CONTENT_KEY_BYTES: usize = 32;
/// `op(32)`.
pub fn content_key(op: RoomOperationId) -> [u8; CONTENT_KEY_BYTES] {
    *op.as_bytes()
}

pub(crate) const CHAINS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("room_scoped_chains");
/// One [`CHAINS`] key's length: the lane chain alone.
pub const CHAINS_KEY_BYTES: usize = LANE_CHAIN_KEY_BYTES;
/// `lane chain(68)`. Written when a chain's first operation is stored, and
/// on fallout; read by admission, fallout and overlays.
pub fn chains_key(
    lane_scope: RoomScopeId,
    device: DeviceId,
    generation: u32,
) -> [u8; CHAINS_KEY_BYTES] {
    lane_chain_key(lane_scope, device, generation)
}

pub(crate) const HELD_CHAINS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_held_chains");
/// One [`HELD_CHAINS`] key's length: room(32) ++ topic(32) ++ chain(68).
pub const HELD_CHAINS_KEY_BYTES: usize = 32 + 32 + LANE_CHAIN_KEY_BYTES;
/// `room(32) ++ topic(32) ++ lane chain(68)`. Written on profile changes;
/// read when loading the held-range overlay at open.
pub fn held_chains_key(
    room: RoomId,
    topic: RoomScopeId,
    lane_scope: RoomScopeId,
    device: DeviceId,
    generation: u32,
) -> [u8; HELD_CHAINS_KEY_BYTES] {
    let mut key = [0_u8; HELD_CHAINS_KEY_BYTES];
    key[..32].copy_from_slice(room.as_bytes());
    key[32..64].copy_from_slice(topic.as_bytes());
    key[64..].copy_from_slice(&lane_chain_key(lane_scope, device, generation));
    key
}

pub(crate) const LANES: TableDefinition<&[u8], &[u8]> = TableDefinition::new("room_scoped_lanes");
/// One [`LANES`] key's length: topic(32) ++ account(32) ++ incarnation(32).
pub const LANES_KEY_BYTES: usize = 32 + 32 + 32;
/// `topic(32) ++ account(32) ++ incarnation(32, the founding acceptance's
/// operation id)`. Written for a lane's first operation; read for lane
/// enumeration (replaces the known-scope registry's former read cap, design
/// doc section 2.6 class C3).
pub fn lanes_key(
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
pub const TIMELINE_KEY_BYTES: usize = 32 + 8 + 32;
/// `topic(32) ++ created_at_ms(8, big-endian) ++ op(32)`. Written for a
/// create that is Effective or Held(EpochUnknown); read for pages, badges
/// and search.
pub fn timeline_key(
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
pub const MESSAGES_KEY_BYTES: usize = 32;
/// `create op(32)`. Written for creates and their touches; read for pages
/// and read marks.
pub fn messages_key(create_op: RoomOperationId) -> [u8; MESSAGES_KEY_BYTES] {
    *create_op.as_bytes()
}

pub(crate) const TOUCHES: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_touches");
/// One [`TOUCHES`] key's length: target(32) ++ kind(1) ++ created_at(8) ++
/// op(32).
pub const TOUCHES_KEY_BYTES: usize = 32 + 1 + 8 + 32;
/// `target(32, the touched create's operation id) ++ kind(1) ++
/// created_at_ms(8, big-endian) ++ op(32)`. Written for edits, tombstones
/// and reactions; read for per-message lists.
pub fn touches_key(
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
pub const CHAIN_TOUCHES_KEY_BYTES: usize = LANE_CHAIN_KEY_BYTES + 8 + 32;
/// `lane chain(68) ++ seq(8, big-endian) ++ op(32)`. Written for touching
/// operations; read for fallout over a chain range.
pub fn chain_touches_key(
    lane_scope: RoomScopeId,
    device: DeviceId,
    generation: u32,
    seq: u64,
    op: RoomOperationId,
) -> [u8; CHAIN_TOUCHES_KEY_BYTES] {
    let mut key = [0_u8; CHAIN_TOUCHES_KEY_BYTES];
    key[..LANE_CHAIN_KEY_BYTES].copy_from_slice(&lane_chain_key(lane_scope, device, generation));
    key[LANE_CHAIN_KEY_BYTES..LANE_CHAIN_KEY_BYTES + 8].copy_from_slice(&seq.to_be_bytes());
    key[LANE_CHAIN_KEY_BYTES + 8..].copy_from_slice(op.as_bytes());
    key
}

pub(crate) const MESSAGE_IDS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_message_ids");
/// One [`MESSAGE_IDS`] key's length: topic(32) ++ message_id(32) ++
/// created_at(8) ++ op(32).
pub const MESSAGE_IDS_KEY_BYTES: usize = 32 + 32 + 8 + 32;
/// `topic(32) ++ message_id(32, the message's own id) ++ created_at_ms(8,
/// big-endian) ++ op(32)`. Written for creates; read for reactions and pins
/// by id.
pub fn message_ids_key(
    topic: RoomScopeId,
    message_id: RoomMessageId,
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
pub const EPOCH_CONTENT_KEY_BYTES: usize = 32 + 32;
/// `epoch(32) ++ op(32)`. Written for publications, reactions and seals;
/// read for epoch release and flips.
pub fn epoch_content_key(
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
pub const KEY_GRANTS_KEY_BYTES: usize = 32 + 32 + 32 + 2;
/// `epoch(32) ++ device(32) ++ seal op(32) ++ index(2, big-endian)`.
/// Written for seals; read for key resolution in operation-id order.
pub fn key_grants_key(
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

/// P-SPACE-SCALE R-SPACE-1 C (schema 89): one empty row per sealed key that
/// carries its epoch's history key, keyed like [`KEY_GRANTS`] by
/// [`key_grants_key`]: whose devices read the epoch's whole history.
pub(crate) const KEY_HISTORY_GRANTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_key_history_grants");
/// One [`SEAL_RECIPIENTS`] key's length: incarnation(32) ++ seal op(32).
pub const SEAL_RECIPIENTS_KEY_BYTES: usize = 32 + 32;
/// `incarnation(32, the founding acceptance's operation id) ++ seal
/// op(32)`. Written for seals; read for incarnation flips and per-grant
/// waiting.
pub fn seal_recipients_key(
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
pub const FINGERPRINTS_KEY_BYTES: usize = 32 + 32 + 32;
/// `room(32) ++ topic(32) ++ account(32)`. Written for fallout planning;
/// read for change detection.
pub fn fingerprints_key(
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

/// `scope ++ rev`: every commit writes it; cache stamps read it. The value
/// is a plain `u64`, unlike every byte-blob table above, matching
/// `schema::ROOM_SCOPED_ADMISSION_REVISION`'s own convention for a single
/// counter value.
pub(crate) const SCOPE_REVISION: TableDefinition<&[u8], u64> =
    TableDefinition::new("room_scoped_scope_revision");
/// One [`SCOPE_REVISION`] key's length: the scope id alone.
pub const SCOPE_REVISION_KEY_BYTES: usize = 32;
/// `scope(32)`.
pub fn scope_revision_key(scope: RoomScopeId) -> [u8; SCOPE_REVISION_KEY_BYTES] {
    *scope.as_bytes()
}

pub(crate) const FALLOUT: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_fallout");
/// One [`FALLOUT`] key's length: room(32) ++ topic(32) ++ seqno(8).
pub const FALLOUT_KEY_BYTES: usize = 32 + 32 + 8;
/// `room(32) ++ topic(32) ++ seqno(8, big-endian)`. Written for fallout;
/// read to drain, and to build the overlay at open.
pub fn fallout_key(room: RoomId, topic: RoomScopeId, seqno: u64) -> [u8; FALLOUT_KEY_BYTES] {
    let mut key = [0_u8; FALLOUT_KEY_BYTES];
    key[..32].copy_from_slice(room.as_bytes());
    key[32..64].copy_from_slice(topic.as_bytes());
    key[64..].copy_from_slice(&seqno.to_be_bytes());
    key
}

pub(crate) const INDEX_META: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_index_meta");
/// One [`INDEX_META`] key's length: the room id alone.
pub const INDEX_META_KEY_BYTES: usize = 32;
/// `room(32)`. Written by fallout and rebuild; read at open.
pub fn index_meta_key(room: RoomId) -> [u8; INDEX_META_KEY_BYTES] {
    *room.as_bytes()
}

// ---------------------------------------------------------------------
// Per-device tables (design doc section 3.3): what this device alone
// concluded, never derived from another device's rows.
// ---------------------------------------------------------------------

pub(crate) const LOSS_SNAPSHOTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_loss_snapshots");
/// One [`LOSS_SNAPSHOTS`] key's length: room(32) ++ loss(32) ++ topic(32) ++
/// subject(32) ++ lane chain(68).
pub const LOSS_SNAPSHOTS_KEY_BYTES: usize = 32 + 32 + 32 + 32 + LANE_CHAIN_KEY_BYTES;
/// `room(32) ++ loss(32, the losing operation's id) ++ topic(32) ++
/// subject(32) ++ lane chain(68)`. Written when a loss is applied; read, by
/// its room ++ loss prefix, when the loss is revisited.
pub fn loss_snapshots_key(
    room: RoomId,
    loss: RoomOperationId,
    topic: RoomScopeId,
    subject: AccountId,
    lane_scope: RoomScopeId,
    device: DeviceId,
    generation: u32,
) -> [u8; LOSS_SNAPSHOTS_KEY_BYTES] {
    let mut key = [0_u8; LOSS_SNAPSHOTS_KEY_BYTES];
    key[..32].copy_from_slice(room.as_bytes());
    key[32..64].copy_from_slice(loss.as_bytes());
    key[64..96].copy_from_slice(topic.as_bytes());
    key[96..128].copy_from_slice(subject.as_bytes());
    key[128..].copy_from_slice(&lane_chain_key(lane_scope, device, generation));
    key
}

pub(crate) const REFUSALS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_refusals");
/// One [`REFUSALS`] key's length: the lane chain alone.
pub const REFUSALS_KEY_BYTES: usize = LANE_CHAIN_KEY_BYTES;
/// `lane chain(68)`. Written when this device refuses a lane chain; read by
/// admission.
pub fn refusals_key(
    lane_scope: RoomScopeId,
    device: DeviceId,
    generation: u32,
) -> [u8; REFUSALS_KEY_BYTES] {
    lane_chain_key(lane_scope, device, generation)
}

pub(crate) const LATE_UNREAD: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_late_unread");
/// One [`LATE_UNREAD`] key's length: account(32) ++ room(32) ++ channel(32) ++
/// rev(8).
pub const LATE_UNREAD_KEY_BYTES: usize = 32 + 32 + 32 + 8;
/// `account(32) ++ room(32) ++ channel(32) ++ rev(8, big-endian)` (design
/// section 3.7, M8, ADR 0055 plan slice S46e): a create stored sorting before
/// this device's local read marker for its channel goes here, at most 100 per
/// channel with the oldest dropped. `rev` is a per-(account, room, channel)
/// counter this table's own writer assigns in insertion order -- never
/// `created_at_ms` or an operation id, which the value already carries.
/// Written by admission and rebuild when a late create is stored; read by
/// unread badges and cleared by mark-read.
pub fn late_unread_key(
    account: AccountId,
    room: RoomId,
    channel: RoomChannelId,
    rev: u64,
) -> [u8; LATE_UNREAD_KEY_BYTES] {
    let mut key = [0_u8; LATE_UNREAD_KEY_BYTES];
    key[..32].copy_from_slice(account.as_bytes());
    key[32..64].copy_from_slice(room.as_bytes());
    key[64..96].copy_from_slice(channel.as_bytes());
    key[96..].copy_from_slice(&rev.to_be_bytes());
    key
}
/// The first and last possible [`LATE_UNREAD`] keys of one (account, room,
/// channel), spanning every `rev`.
pub fn late_unread_range(
    account: AccountId,
    room: RoomId,
    channel: RoomChannelId,
) -> ([u8; LATE_UNREAD_KEY_BYTES], [u8; LATE_UNREAD_KEY_BYTES]) {
    (
        late_unread_key(account, room, channel, 0),
        late_unread_key(account, room, channel, u64::MAX),
    )
}

// ---------------------------------------------------------------------
// Per-device derived views (ADR 0055 plan slice S46f, design doc sections
// 3.3 and 3.7): what this device's decrypt worker derived from content it
// decrypted, never another device's.
// ---------------------------------------------------------------------

pub(crate) const DECRYPT_QUEUE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_decrypt_queue");
/// One [`DECRYPT_QUEUE`] key's length: room(32) ++ state(1) ++ epoch(32) ++
/// op(32).
pub const DECRYPT_QUEUE_KEY_BYTES: usize = 32 + 1 + 32 + 32;
/// `room(32) ++ state(1) ++ epoch(32) ++ op(32)`. The state leads the epoch
/// so the worker seeks the content it can work on without reading what
/// waits for a key. Written when content becomes shown and by the worker;
/// read by the worker.
pub fn decrypt_queue_key(
    room: RoomId,
    state: u8,
    epoch: ChannelKeyEpochId,
    op: RoomOperationId,
) -> [u8; DECRYPT_QUEUE_KEY_BYTES] {
    let mut key = [0_u8; DECRYPT_QUEUE_KEY_BYTES];
    key[..32].copy_from_slice(room.as_bytes());
    key[32] = state;
    key[33..65].copy_from_slice(epoch.as_bytes());
    key[65..].copy_from_slice(op.as_bytes());
    key
}

/// The length of the emoji hash the reaction tables key an emoji by.
pub const EMOJI_HASH_BYTES: usize = 16;

pub(crate) const REACTION_CACHE: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_reaction_cache");
/// One [`REACTION_CACHE`] key's length: topic(32) ++ target(32) ++
/// account(32) ++ emoji hash(16) ++ created_at(8) ++ op(32).
pub const REACTION_CACHE_KEY_BYTES: usize = 32 + 32 + 32 + EMOJI_HASH_BYTES + 8 + 32;
/// `topic(32) ++ target(32, the create reacted to) ++ account(32) ++ emoji
/// hash(16) ++ created_at_ms(8, big-endian) ++ op(32)`: one decrypted
/// reaction. One account's reactions with one emoji to one message ascend
/// by `(created_at_ms, op)`. Written by the worker; read when a reaction
/// leaves.
pub fn reaction_cache_key(
    topic: RoomScopeId,
    target: RoomOperationId,
    account: AccountId,
    emoji_hash: [u8; EMOJI_HASH_BYTES],
    created_at_ms: u64,
    op: RoomOperationId,
) -> [u8; REACTION_CACHE_KEY_BYTES] {
    let mut key = [0_u8; REACTION_CACHE_KEY_BYTES];
    key[..32].copy_from_slice(topic.as_bytes());
    key[32..64].copy_from_slice(target.as_bytes());
    key[64..96].copy_from_slice(account.as_bytes());
    key[96..112].copy_from_slice(&emoji_hash);
    key[112..120].copy_from_slice(&created_at_ms.to_be_bytes());
    key[120..].copy_from_slice(op.as_bytes());
    key
}

pub(crate) const REACTION_WINNERS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_reaction_winners");
/// One [`REACTION_WINNERS`] key's length: topic(32) ++ target(32) ++ emoji
/// hash(16) ++ account(32).
pub const REACTION_WINNERS_KEY_BYTES: usize = 32 + 32 + EMOJI_HASH_BYTES + 32;
/// `topic(32) ++ target(32) ++ emoji hash(16) ++ account(32)`: each
/// (account, emoji) pair's deciding reaction to one message. Written by the
/// worker; read for chips, reactors and a toggle.
pub fn reaction_winners_key(
    topic: RoomScopeId,
    target: RoomOperationId,
    emoji_hash: [u8; EMOJI_HASH_BYTES],
    account: AccountId,
) -> [u8; REACTION_WINNERS_KEY_BYTES] {
    let mut key = [0_u8; REACTION_WINNERS_KEY_BYTES];
    key[..32].copy_from_slice(topic.as_bytes());
    key[32..64].copy_from_slice(target.as_bytes());
    key[64..80].copy_from_slice(&emoji_hash);
    key[80..].copy_from_slice(account.as_bytes());
    key
}

pub(crate) const REACTION_CHIPS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_reaction_chips");
/// One [`REACTION_CHIPS`] key's length: topic(32) ++ target(32) ++ emoji
/// hash(16).
pub const REACTION_CHIPS_KEY_BYTES: usize = 32 + 32 + EMOJI_HASH_BYTES;
/// `topic(32) ++ target(32) ++ emoji hash(16)`: one emoji's chip on one
/// message. Written by the worker; read for pages.
pub fn reaction_chips_key(
    topic: RoomScopeId,
    target: RoomOperationId,
    emoji_hash: [u8; EMOJI_HASH_BYTES],
) -> [u8; REACTION_CHIPS_KEY_BYTES] {
    let mut key = [0_u8; REACTION_CHIPS_KEY_BYTES];
    key[..32].copy_from_slice(topic.as_bytes());
    key[32..64].copy_from_slice(target.as_bytes());
    key[64..].copy_from_slice(&emoji_hash);
    key
}

pub(crate) const ATTACHMENT_REFS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_attachment_refs");
/// One [`ATTACHMENT_REFS`] key's length: topic(32) ++ origin(32) ++
/// create(32).
pub const ATTACHMENT_REFS_KEY_BYTES: usize = 32 + 32 + 32;
/// `topic(32) ++ origin(32, the attachment origin's operation id) ++
/// create(32)`: a message whose current revision references an attachment.
/// Written by the worker; read for attachment liveness.
pub fn attachment_refs_key(
    topic: RoomScopeId,
    origin: RoomOperationId,
    create: RoomOperationId,
) -> [u8; ATTACHMENT_REFS_KEY_BYTES] {
    let mut key = [0_u8; ATTACHMENT_REFS_KEY_BYTES];
    key[..32].copy_from_slice(topic.as_bytes());
    key[32..64].copy_from_slice(origin.as_bytes());
    key[64..].copy_from_slice(create.as_bytes());
    key
}

pub(crate) const MESSAGE_PAYLOAD_REFS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_message_payload_refs");
/// One [`MESSAGE_PAYLOAD_REFS`] key's length: the create's own id.
pub const MESSAGE_PAYLOAD_REFS_KEY_BYTES: usize = 32;
/// `create(32)`: the attachment origins its current revision references.
/// Written by the worker; read when its revision or standing changes.
pub fn message_payload_refs_key(create: RoomOperationId) -> [u8; MESSAGE_PAYLOAD_REFS_KEY_BYTES] {
    *create.as_bytes()
}

pub(crate) const MENTIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_mentions");
/// One [`MENTIONS`] key's length: topic(32) ++ created_at(8) ++ create(32).
pub const MENTIONS_KEY_BYTES: usize = 32 + 8 + 32;
/// `topic(32) ++ created_at_ms(8, big-endian) ++ create(32)` (P2.1, ADR 0057
/// D10): a message whose current revision mentions this device's local
/// account, found once as the worker decrypts it. A channel's rows ascend
/// by the create's timeline position. Written by the worker; read for
/// mention counts.
pub fn mentions_key(
    topic: RoomScopeId,
    created_at_ms: u64,
    create: RoomOperationId,
) -> [u8; MENTIONS_KEY_BYTES] {
    let mut key = [0_u8; MENTIONS_KEY_BYTES];
    key[..32].copy_from_slice(topic.as_bytes());
    key[32..40].copy_from_slice(&created_at_ms.to_be_bytes());
    key[40..].copy_from_slice(create.as_bytes());
    key
}

pub(crate) const UNREAD_COUNTERS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_unread_counters");
/// One [`UNREAD_COUNTERS`] key's length: account(32) ++ topic(32).
pub const UNREAD_COUNTERS_KEY_BYTES: usize = 32 + 32;
/// `account(32) ++ topic(32)` (P2.1, ADR 0057 D10): one local account's
/// unread count of one channel, with the read marker and history it counts
/// from. Written by the content index as creates are stored; read for
/// unread badges.
pub fn unread_counters_key(
    account: AccountId,
    topic: RoomScopeId,
) -> [u8; UNREAD_COUNTERS_KEY_BYTES] {
    let mut key = [0_u8; UNREAD_COUNTERS_KEY_BYTES];
    key[..32].copy_from_slice(account.as_bytes());
    key[32..].copy_from_slice(topic.as_bytes());
    key
}

// ---------------------------------------------------------------------
// Objects held without (ADR 0055 plan slice S46g, the design's O3 and its
// erratum E7): per device, the publications it stores without their
// channel objects.
// ---------------------------------------------------------------------

pub(crate) const OBJECTLESS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_objectless");
/// One [`OBJECTLESS`] key's length: room(32) ++ topic(32) ++ created_at(8)
/// ++ op(32).
pub const OBJECTLESS_KEY_BYTES: usize = 32 + 32 + 8 + 32;
/// `room(32) ++ topic(32) ++ created_at_ms(8, big-endian) ++ op(32)`: a
/// publication this device stores without its channel object -- one
/// created before the history it reads began, or whose object never came.
/// A topic's rows ascend by creation time. Written by the admission that
/// stores the publication and removed by the one that stores its object;
/// read when this device's history widens.
pub fn objectless_key(
    room: RoomId,
    topic: RoomScopeId,
    created_at_ms: u64,
    op: RoomOperationId,
) -> [u8; OBJECTLESS_KEY_BYTES] {
    let mut key = [0_u8; OBJECTLESS_KEY_BYTES];
    key[..32].copy_from_slice(room.as_bytes());
    key[32..64].copy_from_slice(topic.as_bytes());
    key[64..72].copy_from_slice(&created_at_ms.to_be_bytes());
    key[72..].copy_from_slice(op.as_bytes());
    key
}

// ---------------------------------------------------------------------
// Governance tables (ADR 0055 plan slice S46m, schema 73, the design's
// section 3.3): a function of the stored governance records.
// ---------------------------------------------------------------------

pub(crate) const GOV_RECORDS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_gov_records");
/// One [`GOV_RECORDS`] key's length: room(32) ++ op(32).
pub const GOV_RECORDS_KEY_BYTES: usize = 32 + 32;
/// `room(32) ++ op(32)`: one stored governance record, its scope, chain,
/// position, standing, subjects and, since P-SPACE-CHECKPOINTS SC4b, the
/// newest losses in its causal past, which its stub keeps once it is pruned
/// (a row written before ends with its subjects). Written by the admission or
/// authored commit that stores it and whenever its standing moves; read
/// when a room's governance is rebuilt at open.
pub fn gov_records_key(room: RoomId, op: RoomOperationId) -> [u8; GOV_RECORDS_KEY_BYTES] {
    let mut key = [0_u8; GOV_RECORDS_KEY_BYTES];
    key[..32].copy_from_slice(room.as_bytes());
    key[32..].copy_from_slice(op.as_bytes());
    key
}

pub(crate) const GOV_POSITIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_gov_positions");
/// One [`GOV_POSITIONS`] key's length: topic(32) ++ chain(32) ++ seq(8) ++
/// op(32).
pub const GOV_POSITIONS_KEY_BYTES: usize = 32 + 32 + 8 + 32;
/// `topic(32) ++ chain ref(32) ++ seq(8, big-endian) ++ op(32)`: a
/// governance record's place on its device chain, its value the room
/// revision and position it was stored at. Read by a topic pull's
/// Authority part, chain by chain above the tips it names.
pub fn gov_positions_key(
    topic: RoomScopeId,
    chain: ChainRef,
    seq: u64,
    op: RoomOperationId,
) -> [u8; GOV_POSITIONS_KEY_BYTES] {
    let mut key = [0_u8; GOV_POSITIONS_KEY_BYTES];
    key[..32].copy_from_slice(topic.as_bytes());
    key[32..64].copy_from_slice(chain.as_bytes());
    key[64..72].copy_from_slice(&seq.to_be_bytes());
    key[72..].copy_from_slice(op.as_bytes());
    key
}

pub(crate) const GOV_SUBJECTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_gov_subjects");
/// One [`GOV_SUBJECTS`] key's length: topic(32) ++ subject digest(32).
pub const GOV_SUBJECTS_KEY_BYTES: usize = 32 + 32;
/// `topic(32) ++ subject digest(32)`: one subject's heads, the digest of
/// what they merge to and their joined clock. The digest is the writer's
/// fixed-width name for the subject key.
pub fn gov_subjects_key(topic: RoomScopeId, subject: [u8; 32]) -> [u8; GOV_SUBJECTS_KEY_BYTES] {
    let mut key = [0_u8; GOV_SUBJECTS_KEY_BYTES];
    key[..32].copy_from_slice(topic.as_bytes());
    key[32..].copy_from_slice(&subject);
    key
}

pub(crate) const GOV_DEPENDENTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_gov_dependents");
/// One [`GOV_DEPENDENTS`] key's length: named op(32) ++ dependent op(32).
pub const GOV_DEPENDENTS_KEY_BYTES: usize = 32 + 32;
/// `named op(32) ++ dependent op(32)`: a stored record naming another, its
/// value how it names it.
pub fn gov_dependents_key(
    named: RoomOperationId,
    dependent: RoomOperationId,
) -> [u8; GOV_DEPENDENTS_KEY_BYTES] {
    let mut key = [0_u8; GOV_DEPENDENTS_KEY_BYTES];
    key[..32].copy_from_slice(named.as_bytes());
    key[32..].copy_from_slice(dependent.as_bytes());
    key
}

pub(crate) const GOV_FRONTIERS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_gov_frontiers");
/// One [`GOV_FRONTIERS`] key's length: loss or record op(32) ++ chain(32).
pub const GOV_FRONTIERS_KEY_BYTES: usize = 32 + 32;
/// `loss or record op(32) ++ chain ref(32)`: the chain's highest sequence
/// and maximal operations in the loss's or channel record's derived
/// frontier.
pub fn gov_frontiers_key(op: RoomOperationId, chain: ChainRef) -> [u8; GOV_FRONTIERS_KEY_BYTES] {
    let mut key = [0_u8; GOV_FRONTIERS_KEY_BYTES];
    key[..32].copy_from_slice(op.as_bytes());
    key[32..].copy_from_slice(chain.as_bytes());
    key
}

/// P-SPACE-CHECKPOINTS (schema 90): each stored governance checkpoint's
/// recomputation, verified once, so a restart reads it instead of
/// recomputing the checkpoint's whole covered past.
pub(crate) const GOV_CHECKPOINTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_gov_checkpoints");
/// One [`GOV_CHECKPOINTS`] key's length: room(32) ++ checkpoint op(32).
pub const GOV_CHECKPOINTS_KEY_BYTES: usize = 32 + 32;
/// `room(32) ++ checkpoint op(32)`: a room's checkpoints share its prefix,
/// so a load reads them in one range.
pub fn gov_checkpoints_key(
    room_id: RoomId,
    checkpoint: RoomOperationId,
) -> [u8; GOV_CHECKPOINTS_KEY_BYTES] {
    let mut key = [0_u8; GOV_CHECKPOINTS_KEY_BYTES];
    key[..32].copy_from_slice(room_id.as_bytes());
    key[32..].copy_from_slice(checkpoint.as_bytes());
    key
}

/// Schema 100: optional local member-count summaries. Values are the room evaluator's
/// bounded, checksummed cache encoding; they never replace checkpoint digest rows.
pub(crate) const GOV_MEMBER_COUNTS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_gov_member_counts");
pub const GOV_MEMBER_COUNTS_KEY_BYTES: usize = 64;
/// Codec v1 is fixed-width; unsupported/corrupt cache rows are simply ignored.
pub const GOV_MEMBER_COUNT_CACHE_BYTES: usize = 73;
/// Global optional-cache budget. Exhaustion skips cache writes, never signed admission.
pub const GOV_MEMBER_COUNT_CACHE_MAX_ROWS: usize = 65_536;
pub const GOV_MEMBER_COUNT_CACHE_PAGE_ROWS: usize = 512;
pub fn gov_member_counts_key(
    room: RoomId,
    op: RoomOperationId,
) -> [u8; GOV_MEMBER_COUNTS_KEY_BYTES] {
    gov_records_key(room, op)
}

/// The existing stub encoding starts with its canonical scope body. Reading that
/// bounded prefix lets removal find the count key without walking other stubs.
fn stub_member_count_key(key: &[u8], value: &[u8]) -> Option<[u8; GOV_MEMBER_COUNTS_KEY_BYTES]> {
    if key.len() != GOV_STUBS_KEY_BYTES {
        return None;
    }
    let length = usize::from(u16::from_be_bytes(value.get(..2)?.try_into().ok()?));
    let scope: hub_core::room_scope::RoomScopeIdBody =
        hub_core::codec::decode_canonical_body(value.get(2..2 + length)?).ok()?;
    if hub_core::room_scope::derive_room_scope_id(&scope)
        .ok()?
        .as_bytes()
        != &key[..32]
    {
        return None;
    }
    Some(gov_member_counts_key(
        scope.room_id,
        RoomOperationId::from_bytes(key[32..].try_into().ok()?),
    ))
}

/// P-SPACE-CHECKPOINTS (schema 91): the signed attestations of governance
/// checkpoints this device keeps -- its own and up to eight in all per
/// checkpoint -- to send its session peers and serve joiners.
pub(crate) const GOV_ATTESTATIONS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_gov_attestations");
/// One [`GOV_ATTESTATIONS`] key's length: room(32) ++ checkpoint op(32) ++
/// account(32) ++ device(32).
pub const GOV_ATTESTATIONS_KEY_BYTES: usize = 4 * 32;
/// `room(32) ++ checkpoint op(32) ++ account(32) ++ device(32)`: one
/// checkpoint's attestations share its prefix, ascending by attester.
pub fn gov_attestations_key(
    room_id: RoomId,
    checkpoint: RoomOperationId,
    account_id: AccountId,
    device_id: DeviceId,
) -> [u8; GOV_ATTESTATIONS_KEY_BYTES] {
    let mut key = [0_u8; GOV_ATTESTATIONS_KEY_BYTES];
    key[..32].copy_from_slice(room_id.as_bytes());
    key[32..64].copy_from_slice(checkpoint.as_bytes());
    key[64..96].copy_from_slice(account_id.as_bytes());
    key[96..].copy_from_slice(device_id.as_bytes());
    key
}

/// P-SPACE-CHECKPOINTS SC4b (schema 94): the stub of every governance
/// record pruned below a final checkpoint, keyed like the durable operations
/// table, so a closure walk meeting its absence finds why
/// ([`crate::room_scoped_held_from`]). Value: `hub_room::GovernanceStub`'s
/// bytes -- the record's device chain, sequence and depth and the newest
/// losses in its causal past, which answer an anchor resting on it.
pub(crate) const GOV_STUBS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_gov_stubs");
/// One [`GOV_STUBS`] key's length: scope(32) ++ op(32).
pub const GOV_STUBS_KEY_BYTES: usize = 32 + 32;
/// `scope(32) ++ op(32)`.
pub fn gov_stubs_key(
    scope_id: RoomScopeId,
    operation_id: RoomOperationId,
) -> [u8; GOV_STUBS_KEY_BYTES] {
    let mut key = [0_u8; GOV_STUBS_KEY_BYTES];
    key[..32].copy_from_slice(scope_id.as_bytes());
    key[32..].copy_from_slice(operation_id.as_bytes());
    key
}

pub(crate) const GOV_CHAINS: TableDefinition<&[u8], &[u8]> =
    TableDefinition::new("room_scoped_gov_chains");
/// One [`GOV_CHAINS`] key's length: the chain ref alone.
pub const GOV_CHAINS_KEY_BYTES: usize = 32;
/// `chain ref(32)`: a governance chain's tip sequence and fork floor.
pub fn gov_chains_key(chain: ChainRef) -> [u8; GOV_CHAINS_KEY_BYTES] {
    *chain.as_bytes()
}

/// One table of the content index an index writer outside this crate reads
/// and writes (ADR 0055 plan slice S46d).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RoomScopedIndexTable {
    ChainPositions,
    /// P-SPACE-AUTHZ (schema 84): [`LANE_ANCHORS`].
    LaneAnchors,
    Content,
    Chains,
    HeldChains,
    Lanes,
    Timeline,
    Messages,
    Touches,
    ChainTouches,
    MessageIds,
    EpochContent,
    /// ADR 0055 plan slice S46a: [`KEY_GRANTS`] and [`SEAL_RECIPIENTS`].
    KeyGrants,
    SealRecipients,
    /// P-SPACE-SCALE R-SPACE-1 C (schema 89): [`KEY_HISTORY_GRANTS`].
    KeyHistoryGrants,
    Fingerprints,
    Fallout,
    IndexMeta,
    LossSnapshots,
    Refusals,
    /// ADR 0055 plan slice S46e (design section 3.7, M8): [`LATE_UNREAD`].
    LateUnread,
    DecryptQueue,
    ReactionCache,
    ReactionWinners,
    ReactionChips,
    AttachmentRefs,
    MessagePayloadRefs,
    /// P2.1 (schema 88): [`MENTIONS`] and [`UNREAD_COUNTERS`].
    Mentions,
    UnreadCounters,
    Objectless,
    /// ADR 0055 plan slice S46m (schema 73): [`GOV_RECORDS`].
    GovRecords,
    GovPositions,
    GovSubjects,
    GovDependents,
    GovFrontiers,
    GovChains,
    /// P-SPACE-CHECKPOINTS (schema 90): [`GOV_CHECKPOINTS`].
    GovCheckpoints,
    /// Optional derived count summaries, schema 100.
    GovMemberCounts,
    /// P-SPACE-CHECKPOINTS (schema 91): [`GOV_ATTESTATIONS`].
    GovAttestations,
    /// P-SPACE-CHECKPOINTS SC4b (schema 94): [`GOV_STUBS`].
    GovStubs,
}

impl RoomScopedIndexTable {
    pub(crate) fn definition(self) -> TableDefinition<'static, &'static [u8], &'static [u8]> {
        match self {
            Self::ChainPositions => CHAIN_POSITIONS,
            Self::LaneAnchors => LANE_ANCHORS,
            Self::Content => CONTENT,
            Self::Chains => CHAINS,
            Self::HeldChains => HELD_CHAINS,
            Self::Lanes => LANES,
            Self::Timeline => TIMELINE,
            Self::Messages => MESSAGES,
            Self::Touches => TOUCHES,
            Self::ChainTouches => CHAIN_TOUCHES,
            Self::MessageIds => MESSAGE_IDS,
            Self::EpochContent => EPOCH_CONTENT,
            Self::KeyGrants => KEY_GRANTS,
            Self::SealRecipients => SEAL_RECIPIENTS,
            Self::KeyHistoryGrants => KEY_HISTORY_GRANTS,
            Self::Fingerprints => FINGERPRINTS,
            Self::Fallout => FALLOUT,
            Self::IndexMeta => INDEX_META,
            Self::LossSnapshots => LOSS_SNAPSHOTS,
            Self::Refusals => REFUSALS,
            Self::LateUnread => LATE_UNREAD,
            Self::DecryptQueue => DECRYPT_QUEUE,
            Self::ReactionCache => REACTION_CACHE,
            Self::ReactionWinners => REACTION_WINNERS,
            Self::ReactionChips => REACTION_CHIPS,
            Self::AttachmentRefs => ATTACHMENT_REFS,
            Self::MessagePayloadRefs => MESSAGE_PAYLOAD_REFS,
            Self::Mentions => MENTIONS,
            Self::UnreadCounters => UNREAD_COUNTERS,
            Self::Objectless => OBJECTLESS,
            Self::GovRecords => GOV_RECORDS,
            Self::GovPositions => GOV_POSITIONS,
            Self::GovSubjects => GOV_SUBJECTS,
            Self::GovDependents => GOV_DEPENDENTS,
            Self::GovFrontiers => GOV_FRONTIERS,
            Self::GovChains => GOV_CHAINS,
            Self::GovCheckpoints => GOV_CHECKPOINTS,
            Self::GovMemberCounts => GOV_MEMBER_COUNTS,
            Self::GovAttestations => GOV_ATTESTATIONS,
            Self::GovStubs => GOV_STUBS,
        }
    }
}

/// Puts and deletes of index rows, applied together (ADR 0055 plan slice
/// S46d). A later write of one (table, key) replaces an earlier one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoomScopedIndexDelta {
    room_context: Option<RoomId>,
    /// By table, then key: the value for a put, `None` for a delete. A
    /// table is present only once it has a write, so an empty delta has no
    /// tables at all.
    tables: BTreeMap<RoomScopedIndexTable, BTreeMap<Vec<u8>, Option<Vec<u8>>>>,
}

impl RoomScopedIndexDelta {
    /// Caller supplies the unchanged room context of its index batch.
    /// Mixed or unannotated deltas retain conservative global invalidation.
    pub fn for_room(room: RoomId) -> Self {
        Self {
            room_context: Some(room),
            ..Self::default()
        }
    }

    pub fn room_context(&self) -> Option<RoomId> {
        self.room_context
    }

    pub fn put(&mut self, table: RoomScopedIndexTable, key: &[u8], value: &[u8]) {
        self.tables
            .entry(table)
            .or_default()
            .insert(key.to_vec(), Some(value.to_vec()));
    }

    pub fn delete(&mut self, table: RoomScopedIndexTable, key: &[u8]) {
        self.tables
            .entry(table)
            .or_default()
            .insert(key.to_vec(), None);
    }

    /// `Some(Some(value))` for a put, `Some(None)` for a delete, `None` for a
    /// key this delta does not write.
    pub fn written(&self, table: RoomScopedIndexTable, key: &[u8]) -> Option<Option<&[u8]>> {
        self.tables.get(&table)?.get(key).map(Option::as_deref)
    }

    /// How many rows it writes (puts and deletes).
    pub fn len(&self) -> usize {
        self.tables.values().map(BTreeMap::len).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.tables.is_empty()
    }

    /// Every write of `other`, each replacing this delta's write of the same
    /// row.
    pub fn extend(&mut self, other: RoomScopedIndexDelta) {
        if !other.is_empty() {
            self.room_context = if self.is_empty() {
                other.room_context
            } else if self.room_context == other.room_context {
                self.room_context
            } else {
                None
            };
        }
        for (table, rows) in other.tables {
            self.tables.entry(table).or_default().extend(rows);
        }
    }

    /// Every write in (table, key) order: the value for a put, `None` for a
    /// delete.
    pub fn writes(
        &self,
    ) -> impl Iterator<Item = (RoomScopedIndexTable, &[u8], Option<&[u8]>)> + '_ {
        self.tables.iter().flat_map(|(table, rows)| {
            rows.iter()
                .map(move |(key, value)| (*table, key.as_slice(), value.as_deref()))
        })
    }
}

/// Applies every write of `delta` inside `write`, opening each table it
/// touches once, without committing or aborting the transaction: shared by
/// the admission transaction and [`Store::commit_room_scoped_index`].
pub(crate) fn apply_index_delta_in_write(
    write: &redb::WriteTransaction,
    delta: &RoomScopedIndexDelta,
) -> Result<(), RoomScopedAdmissionError> {
    if !delta.is_empty() {
        crate::mirror_bookkeeping::custody_guard::note_index_write_in_write(
            write,
            delta.room_context(),
        )?;
        crate::mirror_bookkeeping::governance_fence::note_governance_index_write_in_write(
            write, delta,
        )?;
    }
    // A bounded batch may replace a retained record with its stub. Only that
    // same-write replacement keeps the derived summary when the record goes.
    let stubbed: std::collections::BTreeSet<&[u8]> = delta
        .tables
        .get(&RoomScopedIndexTable::GovStubs)
        .into_iter()
        .flat_map(|rows| rows.iter())
        .filter_map(|(key, value)| (value.is_some() && key.len() == 64).then(|| &key[32..]))
        .collect();
    for (table, rows) in &delta.tables {
        let mut open = write
            .open_table(table.definition())
            .map_err(StoreError::from)?;
        for (key, value) in rows {
            match value {
                Some(value) => {
                    if *table == RoomScopedIndexTable::GovMemberCounts {
                        if key.len() != GOV_MEMBER_COUNTS_KEY_BYTES
                            || value.len() != GOV_MEMBER_COUNT_CACHE_BYTES
                        {
                            continue;
                        }
                        let existing = open
                            .get(key.as_slice())
                            .map_err(StoreError::from)?
                            .is_some();
                        let records = write.open_table(GOV_RECORDS).map_err(StoreError::from)?;
                        let retained_record = records
                            .get(key.as_slice())
                            .map_err(StoreError::from)?
                            .is_some();
                        if !retained_record && !stubbed.contains(&key[32..]) && !existing {
                            continue;
                        }
                        if !existing
                            && open.len().map_err(StoreError::from)?
                                >= GOV_MEMBER_COUNT_CACHE_MAX_ROWS as u64
                        {
                            continue;
                        }
                    }
                    open.insert(key.as_slice(), value.as_slice())
                        .map_err(StoreError::from)?;
                }
                None => {
                    let stub_count_key = if *table == RoomScopedIndexTable::GovStubs {
                        open.get(key.as_slice())
                            .map_err(StoreError::from)?
                            .and_then(|old| stub_member_count_key(key, old.value()))
                    } else {
                        None
                    };
                    open.remove(key.as_slice()).map_err(StoreError::from)?;
                    if *table == RoomScopedIndexTable::GovRecords
                        && key.len() == 64
                        && !stubbed.contains(&key[32..])
                    {
                        write
                            .open_table(GOV_MEMBER_COUNTS)
                            .map_err(StoreError::from)?
                            .remove(key.as_slice())
                            .map_err(StoreError::from)?;
                    }
                    if let Some(count_key) = stub_count_key {
                        write
                            .open_table(GOV_MEMBER_COUNTS)
                            .map_err(StoreError::from)?
                            .remove(count_key.as_slice())
                            .map_err(StoreError::from)?;
                    }
                }
            }
        }
    }
    Ok(())
}

impl Store {
    /// Optional count-cache candidates for one room. Scan and response are bounded;
    /// malformed keys and oversized values are skipped before allocating their bytes.
    /// The room evaluator still verifies each candidate's checksum, cap and dependencies.
    pub fn room_scoped_member_count_cache_page(
        &self,
        room_id: RoomId,
        after: Option<RoomOperationId>,
        scan_budget: usize,
    ) -> Result<
        (
            Vec<(RoomOperationId, Vec<u8>)>,
            Option<RoomOperationId>,
            usize,
        ),
        RoomScopedAdmissionError,
    > {
        let limit = scan_budget.min(GOV_MEMBER_COUNT_CACHE_PAGE_ROWS);
        if limit == 0 {
            return Ok((Vec::new(), None, 0));
        }
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let rows = read
            .open_table(GOV_MEMBER_COUNTS)
            .map_err(StoreError::from)?;
        let start = gov_member_counts_key(room_id, RoomOperationId::from_bytes([0; 32]));
        let end = gov_member_counts_key(room_id, RoomOperationId::from_bytes([u8::MAX; 32]));
        let mut candidates = Vec::new();
        let after_key = after.map(|op| gov_member_counts_key(room_id, op));
        let lower = after_key
            .as_ref()
            .map_or(std::ops::Bound::Included(start.as_slice()), |key| {
                std::ops::Bound::Excluded(key.as_slice())
            });
        let mut scanned = 0;
        let mut cursor = None;
        for entry in rows
            .range::<&[u8]>((lower, std::ops::Bound::Included(end.as_slice())))
            .map_err(StoreError::from)?
            .take(limit)
        {
            let (key, value) = entry.map_err(StoreError::from)?;
            scanned += 1;
            // A malformed key cannot force an allocation of its untrusted length.
            if let Some(bytes) = key.value().get(32..64) {
                if let Ok(op) = bytes.try_into() {
                    cursor = Some(RoomOperationId::from_bytes(op));
                }
            }
            if key.value().len() != GOV_MEMBER_COUNTS_KEY_BYTES
                || value.value().len() != GOV_MEMBER_COUNT_CACHE_BYTES
            {
                continue;
            }
            let Ok(op) = key.value()[32..].try_into() else {
                continue;
            };
            candidates.push((RoomOperationId::from_bytes(op), value.value().to_vec()));
        }
        Ok((
            candidates,
            (scanned == limit).then_some(cursor).flatten(),
            scanned,
        ))
    }
    /// One index row.
    pub fn room_scoped_index_get(
        &self,
        table: RoomScopedIndexTable,
        key: &[u8],
    ) -> Result<Option<Vec<u8>>, RoomScopedAdmissionError> {
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let rows = read
            .open_table(table.definition())
            .map_err(StoreError::from)?;
        Ok(rows
            .get(key)
            .map_err(StoreError::from)?
            .map(|value| value.value().to_vec()))
    }

    /// A raw prefix page with at most65 rows and a cumulative authority-input
    /// byte budget. Check raw key/value lengths before allocating either copy.
    /// The caller includes its lookahead in `limit`; oversized/corrupt metadata
    /// is an error, never a false exhausted prefix.
    pub fn room_scoped_index_prefix_bounded(
        &self,
        table: RoomScopedIndexTable,
        prefix: &[u8],
        limit: usize,
        byte_budget: usize,
    ) -> Result<IndexRows, RoomScopedAdmissionError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let limit = limit.min(65);
        let byte_budget = byte_budget
            .min(hub_core::peer_governance_exchange::MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES);
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let rows = read
            .open_table(table.definition())
            .map_err(StoreError::from)?;
        let mut found = Vec::new();
        let mut used = 0usize;
        for entry in rows.range(prefix..).map_err(StoreError::from)?.take(limit) {
            let (key, value) = entry.map_err(StoreError::from)?;
            if !key.value().starts_with(prefix) {
                break;
            }
            used = key
                .value()
                .len()
                .checked_add(value.value().len())
                .and_then(|bytes| used.checked_add(bytes))
                .filter(|bytes| *bytes <= byte_budget)
                .ok_or(StoreError::Corrupt(
                    "scoped index prefix exceeds read budget",
                ))?;
            found.push((key.value().to_vec(), value.value().to_vec()));
        }
        Ok(found)
    }

    /// Immutable-source presence lookahead for a derived index initialization.
    /// Missing local revision/metadata never substitutes for this source check.
    pub fn room_scoped_has_original(
        &self,
        scope: RoomScopeId,
    ) -> Result<bool, RoomScopedAdmissionError> {
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let table = read
            .open_table(crate::schema::ROOM_SCOPED_DURABLE_OPERATIONS)
            .map_err(StoreError::from)?;
        let mut start = scope.as_bytes().to_vec();
        start.extend([0; 32]);
        let mut end = scope.as_bytes().to_vec();
        end.extend([255; 32]);
        Ok(table
            .range::<&[u8]>(start.as_slice()..=end.as_slice())
            .map_err(StoreError::from)?
            .next()
            .transpose()
            .map_err(StoreError::from)?
            .is_some())
    }

    /// Every row of `table` whose key k has start <= k <= end (byte order),
    /// ascending, at most `limit` of them.
    pub fn room_scoped_index_range(
        &self,
        table: RoomScopedIndexTable,
        start: &[u8],
        end: &[u8],
        limit: usize,
    ) -> Result<IndexRows, RoomScopedAdmissionError> {
        if limit == 0 || start > end {
            return Ok(Vec::new());
        }
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let rows = read
            .open_table(table.definition())
            .map_err(StoreError::from)?;
        let mut found = Vec::new();
        for entry in rows.range(start..=end).map_err(StoreError::from)? {
            let (key, value) = entry.map_err(StoreError::from)?;
            found.push((key.value().to_vec(), value.value().to_vec()));
            if found.len() == limit {
                break;
            }
        }
        Ok(found)
    }

    /// An inclusive raw range with both row and cumulative key/value byte
    /// limits. Check mapped lengths before copying; exhaustion is never
    /// confused with an oversized persisted row. The caller owns its exclusive
    /// cursor and advances it only after committing a successfully read page.
    pub fn room_scoped_index_range_bounded(
        &self,
        table: RoomScopedIndexTable,
        start: &[u8],
        end: &[u8],
        limit: usize,
        byte_budget: usize,
    ) -> Result<IndexRows, RoomScopedAdmissionError> {
        if limit == 0 || start > end {
            return Ok(Vec::new());
        }
        let limit = limit.min(65);
        let byte_budget = byte_budget
            .min(hub_core::peer_governance_exchange::MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES);
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let rows = read
            .open_table(table.definition())
            .map_err(StoreError::from)?;
        let mut found = Vec::new();
        let mut used = 0usize;
        for entry in rows
            .range(start..=end)
            .map_err(StoreError::from)?
            .take(limit)
        {
            let (key, value) = entry.map_err(StoreError::from)?;
            used = key
                .value()
                .len()
                .checked_add(value.value().len())
                .and_then(|bytes| used.checked_add(bytes))
                .filter(|bytes| *bytes <= byte_budget)
                .ok_or(StoreError::Corrupt(
                    "scoped index range exceeds raw byte budget",
                ))?;
            found.push((key.value().to_vec(), value.value().to_vec()));
        }
        Ok(found)
    }

    /// Every row of `table` whose key k has start <= k <= end (byte order),
    /// **descending**, at most `limit` of them (ADR 0055 plan slice S46e,
    /// design section 7): the page and unread-badge reads that scan a
    /// channel's timeline newest first from a cursor, without reading
    /// everything older than it just to find the tail.
    pub fn room_scoped_index_range_reverse(
        &self,
        table: RoomScopedIndexTable,
        start: &[u8],
        end: &[u8],
        limit: usize,
    ) -> Result<IndexRows, RoomScopedAdmissionError> {
        if limit == 0 || start > end {
            return Ok(Vec::new());
        }
        let read = self.database().begin_read().map_err(StoreError::from)?;
        let rows = read
            .open_table(table.definition())
            .map_err(StoreError::from)?;
        let mut found = Vec::new();
        for entry in rows.range(start..=end).map_err(StoreError::from)?.rev() {
            let (key, value) = entry.map_err(StoreError::from)?;
            found.push((key.value().to_vec(), value.value().to_vec()));
            if found.len() == limit {
                break;
            }
        }
        Ok(found)
    }

    /// Applies `delta` alone in one immediately durable write transaction
    /// (the index writer's drain and rebuild transactions); an empty delta
    /// writes nothing.
    pub fn commit_room_scoped_index(
        &self,
        delta: &RoomScopedIndexDelta,
    ) -> Result<(), RoomScopedAdmissionError> {
        if delta.is_empty() {
            return Ok(());
        }
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        configure_durable_write(&mut write)?;
        match apply_index_delta_in_write(&write, delta) {
            Ok(()) => {
                commit_durable_write(self, write)?;
                self.note_mirror_source_change(delta.room_context());
                Ok(())
            }
            Err(error) => {
                write.abort().map_err(StoreError::from)?;
                Err(error)
            }
        }
    }

    /// Ancillary read-hint deletion derived under an account revision. Only
    /// that account's LateUnread deletes in this delta's room are allowed.
    /// A CAS miss writes nothing and asks the app to defer its observation.
    pub fn commit_room_scoped_read_hint_delta_if_evidence_current(
        &self,
        account: AccountId,
        evidence_revision: crate::RoomScopedReadHintEvidence,
        delta: &RoomScopedIndexDelta,
    ) -> Result<bool, RoomScopedAdmissionError> {
        for (table, rows) in &delta.tables {
            if *table != RoomScopedIndexTable::LateUnread
                || rows.iter().any(|(key, value)| {
                    key.len() != LATE_UNREAD_KEY_BYTES
                        || value.is_some()
                        || key[..32] != *account.as_bytes()
                        || delta
                            .room_context
                            .is_none_or(|room| key[32..64] != *room.as_bytes())
                })
            {
                return Err(StoreError::Corrupt("read hint delta has invalid placement").into());
            }
        }
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        configure_durable_write(&mut write)?;
        if !crate::room_scoped_read_marker::read_hint_evidence_matches_in_write(
            &write,
            account,
            evidence_revision,
        )? {
            write.abort().map_err(StoreError::from)?;
            return Ok(false);
        }
        if delta.is_empty() {
            write.abort().map_err(StoreError::from)?;
            return Ok(true);
        }
        apply_index_delta_in_write(&write, delta)?;
        commit_durable_write(self, write)?;
        self.note_mirror_source_change(delta.room_context());
        Ok(true)
    }

    /// [`Self::commit_room_scoped_index`] without waiting for the disk, as
    /// a relayed admission commits (ADR 0055 plan slice P1): every later
    /// read sees `delta` at once, and it reaches the disk with the next
    /// immediately durable commit to this store or the relayed flusher's
    /// (plan slice PB-B), which counts it as a relayed commit. For rows a
    /// crash may lose because they are derived again -- the decrypt
    /// worker's, whose queue rows a lost commit removed come back with it,
    /// in commit order.
    pub fn commit_room_scoped_index_deferred(
        &self,
        delta: &RoomScopedIndexDelta,
    ) -> Result<(), RoomScopedAdmissionError> {
        if delta.is_empty() {
            return Ok(());
        }
        let mut write = self.database().begin_write().map_err(StoreError::from)?;
        configure_deferred_write(&mut write)?;
        match apply_index_delta_in_write(&write, delta) {
            Ok(()) => {
                commit_deferred_write(self, write)?;
                self.note_mirror_source_change(delta.room_context());
                Ok(())
            }
            Err(error) => {
                write.abort().map_err(StoreError::from)?;
                Err(error)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use redb::TableHandle;

    const ROOM: RoomId = RoomId::from_bytes([1; 32]);
    const TOPIC: RoomScopeId = RoomScopeId::from_bytes([2; 32]);
    const LANE: RoomScopeId = RoomScopeId::from_bytes([9; 32]);
    const DEVICE: DeviceId = DeviceId::from_bytes([3; 32]);
    const GENERATION: u32 = 7;
    const ACCOUNT: AccountId = AccountId::from_bytes([4; 32]);
    const OP: RoomOperationId = RoomOperationId::from_bytes([5; 32]);
    const OP2: RoomOperationId = RoomOperationId::from_bytes([6; 32]);
    const MESSAGE: RoomMessageId = RoomMessageId::from_bytes([10; 32]);
    const EPOCH: ChannelKeyEpochId = ChannelKeyEpochId::from_bytes([8; 32]);
    const CHANNEL: RoomChannelId = RoomChannelId::from_bytes([11; 32]);

    #[test]
    fn read_hint_deletes_are_revision_bound_and_restricted_to_owned_late_rows() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let key = late_unread_key(ACCOUNT, ROOM, CHANNEL, 1);
        let mut initial = RoomScopedIndexDelta::for_room(ROOM);
        initial.put(RoomScopedIndexTable::LateUnread, &key, OP.as_bytes());
        store.commit_room_scoped_index(&initial).unwrap();
        let before = store.room_scoped_read_hint_evidence(ACCOUNT).unwrap();
        let mut clear = RoomScopedIndexDelta::for_room(ROOM);
        clear.delete(RoomScopedIndexTable::LateUnread, &key);
        let write = store.database().begin_write().unwrap();
        crate::account_evidence::touch_in_write(&write, ACCOUNT).unwrap();
        write.commit().unwrap();
        assert!(
            !store
                .commit_room_scoped_read_hint_delta_if_evidence_current(ACCOUNT, before, &clear)
                .unwrap()
        );
        assert_eq!(
            store
                .room_scoped_index_get(RoomScopedIndexTable::LateUnread, &key)
                .unwrap(),
            Some(OP.as_bytes().to_vec())
        );
        let current = store.room_scoped_read_hint_evidence(ACCOUNT).unwrap();
        for (table, key, value) in [
            (
                RoomScopedIndexTable::Messages,
                messages_key(OP).to_vec(),
                None,
            ),
            (
                RoomScopedIndexTable::LateUnread,
                late_unread_key(AccountId::from_bytes([90; 32]), ROOM, CHANNEL, 1).to_vec(),
                None,
            ),
            (
                RoomScopedIndexTable::LateUnread,
                late_unread_key(ACCOUNT, RoomId::from_bytes([91; 32]), CHANNEL, 1).to_vec(),
                None,
            ),
            (
                RoomScopedIndexTable::LateUnread,
                key.to_vec(),
                Some(OP.as_bytes().to_vec()),
            ),
        ] {
            let mut invalid = RoomScopedIndexDelta::for_room(ROOM);
            match value {
                Some(value) => invalid.put(table, &key, &value),
                None => invalid.delete(table, &key),
            }
            assert!(
                store
                    .commit_room_scoped_read_hint_delta_if_evidence_current(
                        ACCOUNT, current, &invalid
                    )
                    .is_err()
            );
        }
        assert!(
            store
                .commit_room_scoped_read_hint_delta_if_evidence_current(ACCOUNT, current, &clear)
                .unwrap()
        );
        assert_eq!(
            store
                .room_scoped_index_get(RoomScopedIndexTable::LateUnread, &key)
                .unwrap(),
            None
        );
    }

    #[test]
    fn schema_99_upgrade_adds_empty_count_cache_and_preserves_real_pin_rows() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let content = hub_core::ids::ContentId::from_bytes([71; 32]);
        let hash = hub_core::ids::CiphertextBlobHash::from_bytes([72; 32]);
        store
            .content_pins()
            .add_reference(
                content,
                hash,
                100,
                crate::ContentPinReference {
                    owner_id: crate::ContentPinOwnerId::from_bytes([73; 16]),
                    reason: crate::ContentPinReason::User,
                    created_at_ms: 10,
                    expires_at_ms: None,
                    retain_until_ms: 10,
                },
                20,
            )
            .unwrap();
        let before = store.content_pins().get(content).unwrap();
        let path = store.database_path();
        drop(store);
        let database = redb::Database::open(path).unwrap();
        let write = database.begin_write().unwrap();
        crate::schema_init::rewind_in_write(&write, 99);
        write.commit().unwrap();
        drop(database);
        let store = Store::open(Some(dir.path())).unwrap();
        assert_eq!(
            store.schema_version().unwrap(),
            crate::CURRENT_SCHEMA_VERSION
        );
        assert_eq!(store.content_pins().get(content).unwrap(), before);
        assert!(
            store
                .room_scoped_member_count_cache_page(ROOM, None, usize::MAX)
                .unwrap()
                .0
                .is_empty()
        );
    }

    #[test]
    fn optional_count_cache_skips_orphans_bad_shapes_and_reads_bounded_pages() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let mut delta = RoomScopedIndexDelta::default();
        delta.put(
            RoomScopedIndexTable::GovMemberCounts,
            &gov_member_counts_key(ROOM, OP),
            &[0; 73],
        );
        delta.put(
            RoomScopedIndexTable::GovStubs,
            b"short",
            b"malformed optional stub",
        );
        store.commit_room_scoped_index(&delta).unwrap();
        assert!(
            store
                .room_scoped_member_count_cache_page(ROOM, None, 512)
                .unwrap()
                .0
                .is_empty()
        );
        let mut delta = RoomScopedIndexDelta::default();
        for index in 0..600_u32 {
            let mut bytes = [0; 32];
            bytes[..4].copy_from_slice(&index.to_be_bytes());
            let op = RoomOperationId::from_bytes(bytes);
            let key = gov_records_key(ROOM, op);
            delta.put(RoomScopedIndexTable::GovRecords, &key, b"retained");
            delta.put(RoomScopedIndexTable::GovMemberCounts, &key, &[0; 73]);
        }
        delta.put(
            RoomScopedIndexTable::GovRecords,
            &gov_records_key(ROOM, OP),
            b"retained",
        );
        delta.put(
            RoomScopedIndexTable::GovMemberCounts,
            &gov_member_counts_key(ROOM, OP),
            &[0; 74],
        );
        store.commit_room_scoped_index(&delta).unwrap();
        let (first, cursor, scanned) = store
            .room_scoped_member_count_cache_page(ROOM, None, usize::MAX)
            .unwrap();
        assert_eq!((first.len(), scanned), (512, 512));
        let (last, next, scanned) = store
            .room_scoped_member_count_cache_page(ROOM, cursor, 512)
            .unwrap();
        assert_eq!((last.len(), scanned), (88, 88));
        assert!(next.is_none());
    }

    #[test]
    fn removing_a_governance_record_atomically_removes_only_its_count_cache() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let key = gov_records_key(ROOM, OP);
        let mut delta = RoomScopedIndexDelta::default();
        delta.put(RoomScopedIndexTable::GovRecords, &key, b"retained");
        delta.put(RoomScopedIndexTable::GovMemberCounts, &key, &[0; 73]);
        delta.put(
            RoomScopedIndexTable::Content,
            &content_key(OP),
            b"message retained",
        );
        store.commit_room_scoped_index(&delta).unwrap();
        let scope_body = hub_core::room_scope::RoomScopeIdBody {
            version: hub_core::wire::WireVersion::new(),
            kind: hub_core::room_scope::RoomScopeKind::SPACE_GOVERNANCE,
            room_id: ROOM,
            channel_id: None,
            subject_account_id: None,
            authority_grant_id: None,
        };
        let scope = hub_core::room_scope::derive_room_scope_id(&scope_body).unwrap();
        let scope_bytes = hub_core::codec::encode_canonical_body(&scope_body).unwrap();
        let mut stub = (scope_bytes.len() as u16).to_be_bytes().to_vec();
        stub.extend_from_slice(&scope_bytes);
        stub.extend_from_slice(ACCOUNT.as_bytes());
        stub.extend_from_slice(DEVICE.as_bytes());
        stub.extend_from_slice(&GENERATION.to_be_bytes());
        stub.extend_from_slice(&1_u64.to_be_bytes());
        stub.extend_from_slice(&1_u32.to_be_bytes());
        let mut prune = RoomScopedIndexDelta::default();
        prune.delete(RoomScopedIndexTable::GovRecords, &key);
        prune.put(
            RoomScopedIndexTable::GovStubs,
            &gov_stubs_key(scope, OP),
            &stub,
        );
        store.commit_room_scoped_index(&prune).unwrap();
        assert_eq!(
            store
                .room_scoped_index_get(RoomScopedIndexTable::GovMemberCounts, &key)
                .unwrap(),
            Some(vec![0; 73])
        );
        let mut remove = RoomScopedIndexDelta::default();
        remove.delete(RoomScopedIndexTable::GovStubs, &gov_stubs_key(scope, OP));
        store.commit_room_scoped_index(&remove).unwrap();
        assert!(
            store
                .room_scoped_index_get(RoomScopedIndexTable::GovMemberCounts, &key)
                .unwrap()
                .is_none()
        );
        let mut record_again = RoomScopedIndexDelta::default();
        record_again.put(RoomScopedIndexTable::GovRecords, &key, b"retained");
        record_again.put(RoomScopedIndexTable::GovMemberCounts, &key, &[0; 73]);
        store.commit_room_scoped_index(&record_again).unwrap();
        let mut remove_record = RoomScopedIndexDelta::default();
        remove_record.delete(RoomScopedIndexTable::GovRecords, &key);
        store.commit_room_scoped_index(&remove_record).unwrap();
        assert!(
            store
                .room_scoped_index_get(RoomScopedIndexTable::GovMemberCounts, &key)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            store
                .room_scoped_index_get(RoomScopedIndexTable::Content, &content_key(OP))
                .unwrap(),
            Some(b"message retained".to_vec())
        );
    }

    #[test]
    fn malformed_optional_count_rows_do_not_prevent_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let path = store.database_path();
        drop(store);
        let database = redb::Database::open(path).unwrap();
        let write = database.begin_write().unwrap();
        {
            let mut cache = write.open_table(GOV_MEMBER_COUNTS).unwrap();
            cache
                .insert(
                    gov_member_counts_key(ROOM, OP).as_slice(),
                    &[0_u8; 1_024][..],
                )
                .unwrap();
            cache
                .insert(gov_member_counts_key(ROOM, OP2).as_slice(), &[0_u8; 72][..])
                .unwrap();
        }
        write.commit().unwrap();
        drop(database);
        let store = Store::open(Some(dir.path())).unwrap();
        assert_eq!(
            store.schema_version().unwrap(),
            crate::CURRENT_SCHEMA_VERSION
        );
        assert!(
            store
                .room_scoped_member_count_cache_page(ROOM, None, 512)
                .unwrap()
                .0
                .is_empty()
        );
    }

    #[test]
    fn malformed_count_cache_cursor_is_bounded_and_reopens_as_a_miss() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let path = store.database_path();
        drop(store);
        let database = redb::Database::open(path).unwrap();
        let write = database.begin_write().unwrap();
        {
            let mut table = write.open_table(GOV_MEMBER_COUNTS).unwrap();
            let mut malformed_key = gov_member_counts_key(ROOM, OP).to_vec();
            malformed_key.extend_from_slice(&[1; 1_024]);
            table
                .insert(malformed_key.as_slice(), &[0_u8; 73][..])
                .unwrap();
            table
                .insert(gov_member_counts_key(ROOM, OP2).as_slice(), &[0_u8; 73][..])
                .unwrap();
        }
        write.commit().unwrap();
        drop(database);
        let store = Store::open(Some(dir.path())).unwrap();
        let (rows, cursor, scanned) = store
            .room_scoped_member_count_cache_page(ROOM, None, 1)
            .unwrap();
        assert!(rows.is_empty());
        assert_eq!((cursor, scanned), (Some(OP), 1));
        let (rows, next, scanned) = store
            .room_scoped_member_count_cache_page(ROOM, cursor, 1)
            .unwrap();
        assert!(rows.is_empty());
        assert_eq!(
            (next, scanned),
            (cursor, 1),
            "the loader's unchanged-cursor guard terminates this malformed page"
        );
        let (rows, _, scanned) = store
            .room_scoped_member_count_cache_page(ROOM, None, 512)
            .unwrap();
        assert_eq!(scanned, 2);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, OP2);
    }

    #[test]
    fn an_exhausted_count_cache_budget_does_not_refuse_governance_storage() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let write = store.database().begin_write().unwrap();
        {
            let mut cache = write.open_table(GOV_MEMBER_COUNTS).unwrap();
            for index in 0..GOV_MEMBER_COUNT_CACHE_MAX_ROWS as u32 {
                let mut key = [0_u8; 64];
                key[60..].copy_from_slice(&index.to_be_bytes());
                cache.insert(key.as_slice(), &[0_u8; 73][..]).unwrap();
            }
        }
        write.commit().unwrap();
        let key = gov_records_key(ROOM, OP);
        let mut delta = RoomScopedIndexDelta::default();
        delta.put(
            RoomScopedIndexTable::GovRecords,
            &key,
            b"new governance still stored",
        );
        delta.put(RoomScopedIndexTable::GovMemberCounts, &key, &[0; 73]);
        store.commit_room_scoped_index(&delta).unwrap();
        assert_eq!(
            store
                .room_scoped_index_get(RoomScopedIndexTable::GovRecords, &key)
                .unwrap(),
            Some(b"new governance still stored".to_vec())
        );
        assert!(
            store
                .room_scoped_index_get(RoomScopedIndexTable::GovMemberCounts, &key)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            store
                .database()
                .begin_read()
                .unwrap()
                .open_table(GOV_MEMBER_COUNTS)
                .unwrap()
                .len()
                .unwrap(),
            GOV_MEMBER_COUNT_CACHE_MAX_ROWS as u64
        );
    }

    /// Every fixed-width key builder produces exactly the byte length its
    /// design-doc table row states (design doc section 3.3).
    #[test]
    fn fixed_width_keys_match_their_documented_length() {
        assert_eq!(lane_chain_key(LANE, DEVICE, GENERATION).len(), 68);
        assert_eq!(
            chain_positions_key(LANE, DEVICE, GENERATION, 1, OP).len(),
            108
        );
        assert_eq!(content_key(OP).len(), 32);
        assert_eq!(chains_key(LANE, DEVICE, GENERATION).len(), 68);
        assert_eq!(
            held_chains_key(ROOM, TOPIC, LANE, DEVICE, GENERATION).len(),
            132
        );
        assert_eq!(lanes_key(TOPIC, ACCOUNT, OP).len(), 96);
        assert_eq!(timeline_key(TOPIC, 1, OP).len(), 72);
        assert_eq!(messages_key(OP).len(), 32);
        assert_eq!(touches_key(OP, 1, 1, OP2).len(), 73);
        assert_eq!(
            chain_touches_key(LANE, DEVICE, GENERATION, 1, OP).len(),
            108
        );
        assert_eq!(message_ids_key(TOPIC, MESSAGE, 1, OP2).len(), 104);
        assert_eq!(epoch_content_key(EPOCH, OP).len(), 64);
        assert_eq!(key_grants_key(EPOCH, DEVICE, OP, 0).len(), 98);
        assert_eq!(seal_recipients_key(OP, OP2).len(), 64);
        assert_eq!(fingerprints_key(ROOM, TOPIC, ACCOUNT).len(), 96);
        assert_eq!(scope_revision_key(TOPIC).len(), 32);
        assert_eq!(fallout_key(ROOM, TOPIC, 1).len(), 72);
        assert_eq!(index_meta_key(ROOM).len(), 32);
        assert_eq!(
            loss_snapshots_key(ROOM, OP, TOPIC, ACCOUNT, LANE, DEVICE, GENERATION).len(),
            196
        );
        assert_eq!(refusals_key(LANE, DEVICE, GENERATION).len(), 68);
        assert_eq!(late_unread_key(ACCOUNT, ROOM, CHANNEL, 1).len(), 104);
        assert_eq!(decrypt_queue_key(ROOM, 1, EPOCH, OP).len(), 97);
        let hash = [7; EMOJI_HASH_BYTES];
        assert_eq!(
            reaction_cache_key(TOPIC, OP, ACCOUNT, hash, 1, OP2).len(),
            152
        );
        assert_eq!(reaction_winners_key(TOPIC, OP, hash, ACCOUNT).len(), 112);
        assert_eq!(reaction_chips_key(TOPIC, OP, hash).len(), 80);
        assert_eq!(attachment_refs_key(TOPIC, OP, OP2).len(), 96);
        assert_eq!(message_payload_refs_key(OP).len(), 32);
        assert_eq!(objectless_key(ROOM, TOPIC, 1, OP).len(), 104);
        let chain = ChainRef::from_bytes([13; 32]);
        assert_eq!(gov_records_key(ROOM, OP).len(), 64);
        assert_eq!(gov_positions_key(TOPIC, chain, 1, OP).len(), 104);
        assert_eq!(gov_subjects_key(TOPIC, [14; 32]).len(), 64);
        assert_eq!(gov_dependents_key(OP, OP2).len(), 64);
        assert_eq!(gov_frontiers_key(OP, chain).len(), 64);
        assert_eq!(gov_chains_key(chain).len(), 32);
        assert_eq!(gov_checkpoints_key(ROOM, OP).len(), 64);
        assert_eq!(gov_attestations_key(ROOM, OP, ACCOUNT, DEVICE).len(), 128);
        assert_eq!(gov_stubs_key(TOPIC, OP).len(), 64);
    }

    /// ADR 0055 plan slice S46m: a room's governance records share its
    /// prefix, and one topic's chain positions ascend by sequence within
    /// the chain's prefix, so a rebuild and an Authority pull each read one
    /// range.
    #[test]
    fn governance_keys_order_within_their_room_and_chain_prefixes() {
        let record = gov_records_key(ROOM, OP);
        assert!(record.starts_with(ROOM.as_bytes()));
        let other_room = gov_records_key(RoomId::from_bytes([2; 32]), OP);
        assert!(!other_room.starts_with(ROOM.as_bytes()));
        let chain = ChainRef::from_bytes([13; 32]);
        let mut prefix = Vec::new();
        prefix.extend_from_slice(TOPIC.as_bytes());
        prefix.extend_from_slice(chain.as_bytes());
        let low = gov_positions_key(TOPIC, chain, 1, OP2);
        let high = gov_positions_key(TOPIC, chain, 2, OP);
        assert!(low < high);
        assert!(low.starts_with(prefix.as_slice()));
        assert!(high.starts_with(prefix.as_slice()));
        let other_chain = gov_positions_key(TOPIC, ChainRef::from_bytes([14; 32]), 1, OP);
        assert!(!other_chain.starts_with(prefix.as_slice()));
    }

    /// ADR 0055 plan slice S46f: the decrypt queue's rows of one room and
    /// state share their prefix, so the worker reads the content it can
    /// work on without the content that waits for a key; one account's
    /// reactions with one emoji to one message ascend by creation time.
    #[test]
    fn derived_keys_order_by_state_and_by_creation_time() {
        let queued = decrypt_queue_key(ROOM, 0, EPOCH, OP2);
        let waiting = decrypt_queue_key(ROOM, 1, EPOCH, OP);
        assert!(queued < waiting);
        assert_eq!(queued[..33], decrypt_queue_key(ROOM, 0, EPOCH, OP)[..33]);
        let hash = [7; EMOJI_HASH_BYTES];
        let earlier = reaction_cache_key(TOPIC, OP, ACCOUNT, hash, 10, OP2);
        let later = reaction_cache_key(TOPIC, OP, ACCOUNT, hash, 20, OP);
        assert!(earlier < later);
        assert_eq!(earlier[..112], later[..112]);
    }

    /// A held chain's key ends with the lane chain it holds, after its room
    /// and topic.
    #[test]
    fn held_chains_key_ends_with_its_lane_chain() {
        let key = held_chains_key(ROOM, TOPIC, LANE, DEVICE, GENERATION);
        assert_eq!(&key[..32], ROOM.as_bytes());
        assert_eq!(&key[32..64], TOPIC.as_bytes());
        assert_eq!(&key[64..], lane_chain_key(LANE, DEVICE, GENERATION));
    }

    /// [`CHAIN_POSITIONS`] keys are read back in `author_seq` order by a
    /// plain byte-range scan: increasing sequence must strictly increase
    /// the key, and every key for one chain must share that chain's exact
    /// byte prefix so a scan can be bounded to it (design doc section 3.3's
    /// "chain ranges, WantOps, pulls, rebuild").
    #[test]
    fn chain_positions_key_orders_by_sequence_within_its_chain_prefix() {
        let prefix = lane_chain_key(LANE, DEVICE, GENERATION);
        let low = chain_positions_key(LANE, DEVICE, GENERATION, 1, OP);
        let high = chain_positions_key(LANE, DEVICE, GENERATION, 2, OP);
        assert!(low < high);
        assert!(low.starts_with(&prefix));
        assert!(high.starts_with(&prefix));

        // A different chain's key never falls inside this chain's range,
        // however its `seq`/`op` compare, because the chain prefix itself
        // already differs.
        let other_chain = chain_positions_key(LANE, DEVICE, GENERATION + 1, 0, OP);
        assert!(!other_chain.starts_with(&prefix));
    }

    /// [`TIMELINE`] keys are read back in `created_at_ms` order within one
    /// topic, and one topic's rows share its exact byte prefix (design doc
    /// section 3.3's "pages, badges, search").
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
    /// `created_at_ms` order within that message (design doc section 3.3's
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

    /// [`LATE_UNREAD`] keys of one (account, room, channel) ascend by `rev`,
    /// sharing that triple's exact byte prefix, and [`late_unread_range`]
    /// spans exactly that prefix's own keys (ADR 0055 plan slice S46e, design
    /// section 3.7, M8's "at most 100 per channel, oldest dropped").
    #[test]
    fn late_unread_key_orders_by_rev_within_its_account_room_channel_prefix() {
        let mut prefix = Vec::new();
        prefix.extend_from_slice(ACCOUNT.as_bytes());
        prefix.extend_from_slice(ROOM.as_bytes());
        prefix.extend_from_slice(CHANNEL.as_bytes());
        let low = late_unread_key(ACCOUNT, ROOM, CHANNEL, 1);
        let high = late_unread_key(ACCOUNT, ROOM, CHANNEL, 2);
        assert!(low < high);
        assert!(low.starts_with(prefix.as_slice()));
        assert!(high.starts_with(prefix.as_slice()));

        let other_channel = RoomChannelId::from_bytes([12; 32]);
        let other = late_unread_key(ACCOUNT, ROOM, other_channel, 1);
        assert!(!other.starts_with(prefix.as_slice()));

        let (start, end) = late_unread_range(ACCOUNT, ROOM, CHANNEL);
        assert!(start <= low && low <= end);
        assert!(start <= high && high <= end);
        assert!(start.starts_with(prefix.as_slice()));
        assert!(end.starts_with(prefix.as_slice()));
    }

    /// P2.1: [`MENTIONS`] keys share a timeline key's layout, so a channel's
    /// mentions past a read marker are one range read from the marker's
    /// timeline position; [`UNREAD_COUNTERS`] keys are one per account and
    /// topic.
    #[test]
    fn mentions_keys_order_like_the_timeline_and_counters_key_by_account_and_topic() {
        let earlier = mentions_key(TOPIC, 10, OP2);
        let later = mentions_key(TOPIC, 11, OP);
        assert!(earlier < later);
        assert_eq!(earlier, timeline_key(TOPIC, 10, OP2));
        assert!(earlier.starts_with(TOPIC.as_bytes()));
        let counter = unread_counters_key(ACCOUNT, TOPIC);
        assert!(counter.starts_with(ACCOUNT.as_bytes()));
        assert!(counter.ends_with(TOPIC.as_bytes()));
    }

    /// [`CHAIN_TOUCHES`] keys are read back over a chain's sequence range
    /// (design doc section 3.3's "fallout over a chain range").
    #[test]
    fn chain_touches_key_orders_by_sequence_within_its_chain_prefix() {
        let prefix = lane_chain_key(LANE, DEVICE, GENERATION);
        let low = chain_touches_key(LANE, DEVICE, GENERATION, 1, OP);
        let high = chain_touches_key(LANE, DEVICE, GENERATION, 5, OP);
        assert!(low < high);
        assert!(low.starts_with(&prefix));
        assert!(high.starts_with(&prefix));
    }

    /// [`FALLOUT`] tasks drain in `seqno` order within one (room, topic)
    /// (design doc section 3.3's "drain; overlays at open").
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
    /// section 3.3's "key resolution in op-id order").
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

    /// [`LOSS_SNAPSHOTS`] rows of one loss share its room ++ loss prefix and
    /// order by topic, then subject, then lane chain within it; another
    /// loss's rows fall outside that prefix.
    #[test]
    fn loss_snapshots_key_orders_within_its_room_and_loss_prefix() {
        let mut prefix = Vec::new();
        prefix.extend_from_slice(ROOM.as_bytes());
        prefix.extend_from_slice(OP.as_bytes());
        let other_topic = RoomScopeId::from_bytes([3; 32]);
        let other_account = AccountId::from_bytes([5; 32]);
        let first = loss_snapshots_key(ROOM, OP, TOPIC, ACCOUNT, LANE, DEVICE, GENERATION);
        let later_chain =
            loss_snapshots_key(ROOM, OP, TOPIC, ACCOUNT, LANE, DEVICE, GENERATION + 1);
        let later_subject =
            loss_snapshots_key(ROOM, OP, TOPIC, other_account, LANE, DEVICE, GENERATION);
        let later_topic =
            loss_snapshots_key(ROOM, OP, other_topic, ACCOUNT, LANE, DEVICE, GENERATION);
        assert!(first < later_chain);
        assert!(later_chain < later_subject);
        assert!(later_subject < later_topic);
        for key in [first, later_chain, later_subject, later_topic] {
            assert!(key.starts_with(prefix.as_slice()));
        }
        let other_loss = loss_snapshots_key(ROOM, OP2, TOPIC, ACCOUNT, LANE, DEVICE, GENERATION);
        assert!(!other_loss.starts_with(prefix.as_slice()));
    }

    /// Every table constant's own name round-trips through redb's table
    /// naming (guards against a copy-paste duplicate among the tables
    /// this module declares).
    #[test]
    fn table_names_are_unique() {
        let names: Vec<String> = vec![
            CHAIN_POSITIONS.name().to_owned(),
            LANE_ANCHORS.name().to_owned(),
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
            KEY_HISTORY_GRANTS.name().to_owned(),
            FINGERPRINTS.name().to_owned(),
            SCOPE_REVISION.name().to_owned(),
            FALLOUT.name().to_owned(),
            INDEX_META.name().to_owned(),
            LOSS_SNAPSHOTS.name().to_owned(),
            REFUSALS.name().to_owned(),
            LATE_UNREAD.name().to_owned(),
            DECRYPT_QUEUE.name().to_owned(),
            REACTION_CACHE.name().to_owned(),
            REACTION_WINNERS.name().to_owned(),
            REACTION_CHIPS.name().to_owned(),
            ATTACHMENT_REFS.name().to_owned(),
            MESSAGE_PAYLOAD_REFS.name().to_owned(),
            MENTIONS.name().to_owned(),
            UNREAD_COUNTERS.name().to_owned(),
            OBJECTLESS.name().to_owned(),
            GOV_RECORDS.name().to_owned(),
            GOV_POSITIONS.name().to_owned(),
            GOV_SUBJECTS.name().to_owned(),
            GOV_DEPENDENTS.name().to_owned(),
            GOV_FRONTIERS.name().to_owned(),
            GOV_CHAINS.name().to_owned(),
            GOV_CHECKPOINTS.name().to_owned(),
            GOV_MEMBER_COUNTS.name().to_owned(),
            GOV_ATTESTATIONS.name().to_owned(),
            GOV_STUBS.name().to_owned(),
        ];
        let unique: std::collections::BTreeSet<_> = names.iter().collect();
        assert_eq!(unique.len(), names.len());
    }

    /// `written` reports a put's value, a delete, and nothing for an
    /// unwritten row; `extend` replaces a row both deltas write with the
    /// extending delta's write and keeps every other row of both.
    #[test]
    fn delta_extend_replaces_shared_rows_and_written_reports_each_write() {
        let mut delta = RoomScopedIndexDelta::default();
        assert!(delta.is_empty());
        delta.put(RoomScopedIndexTable::Content, b"a", b"1");
        delta.put(RoomScopedIndexTable::Content, b"b", b"2");
        delta.delete(RoomScopedIndexTable::Timeline, b"a");
        assert_eq!(delta.len(), 3);
        assert_eq!(
            delta.written(RoomScopedIndexTable::Content, b"a"),
            Some(Some(b"1".as_slice()))
        );
        assert_eq!(
            delta.written(RoomScopedIndexTable::Timeline, b"a"),
            Some(None)
        );
        assert_eq!(delta.written(RoomScopedIndexTable::Timeline, b"b"), None);
        assert_eq!(delta.written(RoomScopedIndexTable::Messages, b"a"), None);

        let mut later = RoomScopedIndexDelta::default();
        later.delete(RoomScopedIndexTable::Content, b"a");
        later.put(RoomScopedIndexTable::Timeline, b"a", b"3");
        later.put(RoomScopedIndexTable::Refusals, b"c", b"4");
        delta.extend(later);

        assert_eq!(delta.len(), 4);
        assert_eq!(
            delta.written(RoomScopedIndexTable::Content, b"a"),
            Some(None)
        );
        assert_eq!(
            delta.written(RoomScopedIndexTable::Content, b"b"),
            Some(Some(b"2".as_slice()))
        );
        assert_eq!(
            delta.written(RoomScopedIndexTable::Timeline, b"a"),
            Some(Some(b"3".as_slice()))
        );
        let writes: Vec<_> = delta.writes().collect();
        assert_eq!(
            writes,
            vec![
                (RoomScopedIndexTable::Content, b"a".as_slice(), None),
                (
                    RoomScopedIndexTable::Content,
                    b"b".as_slice(),
                    Some(b"2".as_slice())
                ),
                (
                    RoomScopedIndexTable::Timeline,
                    b"a".as_slice(),
                    Some(b"3".as_slice())
                ),
                (
                    RoomScopedIndexTable::Refusals,
                    b"c".as_slice(),
                    Some(b"4".as_slice())
                ),
            ]
        );
    }

    /// A committed delta reads back row by row and by range, survives a
    /// reopen, and a later delete removes its row; an empty delta commits
    /// nothing.
    #[test]
    fn committed_index_rows_read_back_and_a_delete_removes_one() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        store
            .commit_room_scoped_index(&RoomScopedIndexDelta::default())
            .unwrap();

        let mut delta = RoomScopedIndexDelta::default();
        delta.put(RoomScopedIndexTable::Content, &content_key(OP), b"first");
        delta.put(RoomScopedIndexTable::Content, &content_key(OP2), b"second");
        delta.put(RoomScopedIndexTable::LossSnapshots, b"loss", b"snapshot");
        store.commit_room_scoped_index(&delta).unwrap();

        assert_eq!(
            store
                .room_scoped_index_get(RoomScopedIndexTable::Content, &content_key(OP))
                .unwrap(),
            Some(b"first".to_vec())
        );
        assert_eq!(
            store
                .room_scoped_index_get(RoomScopedIndexTable::Timeline, &content_key(OP))
                .unwrap(),
            None,
            "a row lives only in the table it was put in"
        );
        drop(store);

        let store = Store::open(Some(dir.path())).unwrap();
        let content = RoomScopedIndexTable::Content;
        assert_eq!(
            store
                .room_scoped_index_range(content, &[0; 32], &[u8::MAX; 32], 8)
                .unwrap(),
            vec![
                (content_key(OP).to_vec(), b"first".to_vec()),
                (content_key(OP2).to_vec(), b"second".to_vec()),
            ]
        );

        let mut removal = RoomScopedIndexDelta::default();
        removal.delete(RoomScopedIndexTable::Content, &content_key(OP));
        store.commit_room_scoped_index(&removal).unwrap();
        assert_eq!(
            store
                .room_scoped_index_get(RoomScopedIndexTable::Content, &content_key(OP))
                .unwrap(),
            None
        );
        assert_eq!(
            store
                .room_scoped_index_get(RoomScopedIndexTable::LossSnapshots, b"loss")
                .unwrap(),
            Some(b"snapshot".to_vec())
        );
    }

    /// A range reads only keys within its inclusive bounds, ascending, and
    /// stops at its limit; inverted bounds or a zero limit read nothing.
    #[test]
    fn index_range_honours_its_bounds_and_limit() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let mut delta = RoomScopedIndexDelta::default();
        for created_at_ms in 1..=5_u64 {
            delta.put(
                RoomScopedIndexTable::Timeline,
                &timeline_key(TOPIC, created_at_ms, OP),
                &created_at_ms.to_be_bytes(),
            );
        }
        let other_topic = RoomScopeId::from_bytes([3; 32]);
        delta.put(
            RoomScopedIndexTable::Timeline,
            &timeline_key(other_topic, 3, OP),
            b"elsewhere",
        );
        store.commit_room_scoped_index(&delta).unwrap();

        let values = |rows: Vec<(Vec<u8>, Vec<u8>)>| -> Vec<u64> {
            rows.into_iter()
                .map(|(_, value)| u64::from_be_bytes(value.try_into().unwrap()))
                .collect()
        };
        let start = timeline_key(TOPIC, 2, OP);
        let end = timeline_key(TOPIC, 4, OP);
        let within = store
            .room_scoped_index_range(RoomScopedIndexTable::Timeline, &start, &end, 8)
            .unwrap();
        assert_eq!(values(within), vec![2, 3, 4]);

        let limited = store
            .room_scoped_index_range(RoomScopedIndexTable::Timeline, &start, &end, 2)
            .unwrap();
        assert_eq!(values(limited), vec![2, 3]);

        let mut topic_start = [0_u8; TIMELINE_KEY_BYTES];
        topic_start[..32].copy_from_slice(TOPIC.as_bytes());
        let mut topic_end = [u8::MAX; TIMELINE_KEY_BYTES];
        topic_end[..32].copy_from_slice(TOPIC.as_bytes());
        let topic = store
            .room_scoped_index_range(RoomScopedIndexTable::Timeline, &topic_start, &topic_end, 8)
            .unwrap();
        assert_eq!(values(topic), vec![1, 2, 3, 4, 5]);

        assert!(
            store
                .room_scoped_index_range(RoomScopedIndexTable::Timeline, &end, &start, 8)
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .room_scoped_index_range(RoomScopedIndexTable::Timeline, &start, &end, 0)
                .unwrap()
                .is_empty()
        );
    }

    /// [`Store::room_scoped_index_range_reverse`] reads the same inclusive
    /// bounds as [`Store::room_scoped_index_range`] but descending, and its
    /// `limit` keeps the *newest* rows rather than the oldest (ADR 0055 plan
    /// slice S46e, design section 7's page and unread-badge scans);
    /// inverted bounds or a zero limit read nothing, matching the forward
    /// method.
    #[test]
    fn index_range_reverse_reads_newest_first_and_honours_its_bounds_and_limit() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let mut delta = RoomScopedIndexDelta::default();
        for created_at_ms in 1..=5_u64 {
            delta.put(
                RoomScopedIndexTable::Timeline,
                &timeline_key(TOPIC, created_at_ms, OP),
                &created_at_ms.to_be_bytes(),
            );
        }
        store.commit_room_scoped_index(&delta).unwrap();

        let values = |rows: Vec<(Vec<u8>, Vec<u8>)>| -> Vec<u64> {
            rows.into_iter()
                .map(|(_, value)| u64::from_be_bytes(value.try_into().unwrap()))
                .collect()
        };
        let start = timeline_key(TOPIC, 2, OP);
        let end = timeline_key(TOPIC, 4, OP);
        let within = store
            .room_scoped_index_range_reverse(RoomScopedIndexTable::Timeline, &start, &end, 8)
            .unwrap();
        assert_eq!(values(within), vec![4, 3, 2]);

        let limited = store
            .room_scoped_index_range_reverse(RoomScopedIndexTable::Timeline, &start, &end, 2)
            .unwrap();
        assert_eq!(values(limited), vec![4, 3], "limit keeps the newest rows");

        assert!(
            store
                .room_scoped_index_range_reverse(RoomScopedIndexTable::Timeline, &end, &start, 8)
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .room_scoped_index_range_reverse(RoomScopedIndexTable::Timeline, &start, &end, 0)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn bounded_upgrade_range_refuses_oversized_rows_and_cumulative_pages_without_consuming_cursor()
    {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let room = RoomId::from_bytes([0x6f; 32]);
        let key = |suffix: &[u8]| {
            let mut key = room.as_bytes().to_vec();
            key.extend(suffix);
            key
        };
        let mut delta = RoomScopedIndexDelta::for_room(room);
        // A short key and a longer key sharing it must both survive exclusive
        // pagination; an oversized next row cannot turn into false exhaustion.
        delta.put(RoomScopedIndexTable::IndexMeta, &key(&[0]), &[1; 12]);
        delta.put(RoomScopedIndexTable::IndexMeta, &key(&[0, 0]), &[2; 12]);
        delta.put(
            RoomScopedIndexTable::IndexMeta,
            &key(&[0, 0, 1]),
            &[3; 4096],
        );
        store.commit_room_scoped_index(&delta).unwrap();
        let read = |start: &[u8], limit, budget| {
            store.room_scoped_index_range_bounded(
                RoomScopedIndexTable::IndexMeta,
                start,
                &key(&[0, 0, 255]),
                limit,
                budget,
            )
        };
        let first = read(&key(&[0]), 1, 45).unwrap();
        assert_eq!(first, vec![(key(&[0]), vec![1; 12])]);
        let cursor = key(&[0, 0]); // after the complete first key
        assert_eq!(
            read(&cursor, 1, 46).unwrap(),
            vec![(cursor.clone(), vec![2; 12])]
        );
        assert!(
            read(&key(&[0]), 2, 90).is_err(),
            "cumulative 45+46 bytes cannot fit 90"
        );
        assert_eq!(
            read(&key(&[0]), 2, 91).unwrap().len(),
            2,
            "row limit excludes the oversized suffix before copying it"
        );
        assert!(
            read(&key(&[0, 0, 1]), 1, 4130).is_err(),
            "key plus raw value exceeds the cap"
        );
        assert!(
            read(&cursor, 8, 4176).is_err(),
            "a failed page preserves its whole cursor"
        );
        assert_eq!(
            store
                .room_scoped_index_get(RoomScopedIndexTable::IndexMeta, &key(&[0, 0, 1]))
                .unwrap(),
            Some(vec![3; 4096])
        );
        let retried = read(&cursor, 8, 4177).unwrap();
        assert_eq!(
            retried
                .iter()
                .map(|(key, _)| key.clone())
                .collect::<Vec<_>>(),
            vec![cursor, key(&[0, 0, 1])]
        );
        assert!(read(&key(&[1]), 8, 8192).unwrap().is_empty());
    }
}
