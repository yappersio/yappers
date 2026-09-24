//! Frozen numeric limits for explicit wire protocol profiles.

use crate::message::MessageType;

pub const HEADER_BYTES: usize = 16;
pub const ABSOLUTE_FRAME_BODY_BYTES: usize = 1_048_576;
pub const PACKET_BODY_BYTES: usize = 1_048_576;
pub const FRIEND_REQUEST_BODY_BYTES: usize = 524_288;
/// V1 byte + four fixed 32-byte selectors + maximum u64 varint.
pub const FRIEND_REQUEST_ATTEMPT_BODY_BYTES: usize = 139;
pub const FRIEND_REQUEST_CONTROL_UNSIGNED_BYTES: usize = 293;
pub const FRIEND_REQUEST_CONTROL_SIGNED_BYTES: usize = 358;
pub const ROOM_TARGET_JOIN_REQUEST_UNSIGNED_BYTES: usize = 208;
pub const ROOM_TARGET_JOIN_REQUEST_SIGNED_BYTES: usize = 273;
pub const ROOM_TARGET_JOIN_REQUEST_CLOCK_SKEW_MS: u64 = 120_000;
pub const ROOM_TARGET_INVITE_BODY_BYTES: usize = 75;
/// V1 byte + two fixed 32-byte selectors + the complete inline signed join request.
pub const ROOM_TARGET_INVITE_ACCEPTANCE_BODY_BYTES: usize = 338;
pub const ROOM_TARGET_INVITE_CANCELLATION_BODY_BYTES: usize = 33;
pub const ROOM_SCOPED_MESSAGE_ID_BODY_BYTES: usize = 129;
pub const CHANNEL_OBJECT_IDENTITY_BYTES: usize = 366;
pub const CHANNEL_OBJECT_COMMITMENT_BYTES: usize = 446;
/// Exact maximum inline plaintext one encrypted channel object may carry:
/// G10 keeps channel-object ciphertext transport inline-only for the MVP
/// (ADR 0055 owner decision item 10, "Up to 16 KiB inline"); blob-carried
/// channel objects are post-MVP. This is the single home for that ceiling:
/// `hub-crypto`'s own `MAX_CHANNEL_OBJECT_PLAINTEXT_BYTES` and `hub-store`'s
/// own `MAX_CHANNEL_OBJECT_CIPHERTEXT_BYTES` both point back here instead of
/// each restating it (or the arithmetic built on it) a second time, and
/// `ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES` below is derived from it --
/// so anything the crypto layer will encrypt and the store will hold, the
/// wire can always carry.
pub const CHANNEL_OBJECT_PLAINTEXT_BYTES: usize = 16 * 1_024;
/// V1 byte + four fixed 32-byte selectors + two maximum u32 varints + 32-byte nonce.
pub const CHANNEL_KEY_EPOCH_ID_BODY_BYTES: usize = 171;
/// V1 byte + channel key epoch id body + reason byte + optional 32-byte previous epoch id.
pub const CHANNEL_KEY_EPOCH_ANNOUNCEMENT_ACTION_BYTES: usize = 206;
pub const ROOM_TARGET_INVITE_DEFAULT_LIFETIME_MS: u64 = 7 * 24 * 60 * 60 * 1_000;
pub const FRIEND_REQUEST_REJECTION_COOLDOWN_MS: u64 = 24 * 60 * 60 * 1_000;
pub const MEDIA_ADMISSION_LEASE_UNSIGNED_BYTES: usize = 254;
pub const MEDIA_ADMISSION_LEASE_SIGNED_BYTES: usize = 319;
pub const MEDIA_ADMISSION_LEASE_LIFETIME_MS: u64 = 60_000;
pub const MEDIA_ADMISSION_LEASE_RENEW_AFTER_MS: u64 = 30_000;
/// Signed selectors for one live-audio media-frame key grant (ADR 0055 3.7).
pub const MEDIA_KEY_GRANT_AAD_BYTES: usize = 286;
/// Selectors plus HPKE encapsulation and wrapped 32-byte key.
pub const MEDIA_KEY_GRANT_UNSIGNED_BYTES: usize = 367;
/// Unsigned envelope plus the device signature.
pub const MEDIA_KEY_GRANT_SIGNED_BYTES: usize = 432;
/// Short lease: one key-rotation epoch (60 s) plus clock-skew/delivery slack.
pub const MEDIA_KEY_GRANT_LIFETIME_MS: u64 = 90_000;
/// Associated data authenticated with every encrypted live-audio media frame.
pub const MEDIA_FRAME_AAD_BYTES: usize = 163;
/// Sliding replay window width, in frames, per accepted media-frame key.
pub const MEDIA_FRAME_REPLAY_WINDOW_FRAMES: usize = 256;
/// Ceiling for one encrypted live-audio media frame's ciphertext: the inner
/// `hub_audio` `MediaDatagram` wire encoding (48-byte header plus up to 1000
/// bytes of Opus payload) plus the 16-byte XChaCha20-Poly1305 tag.
pub const ENCRYPTED_MEDIA_FRAME_CIPHERTEXT_BYTES: usize = 1_064;
// Friend request and decision bodies have identical outer constituents.
pub const FRIEND_DECISION_BODY_BYTES: usize = FRIEND_REQUEST_BODY_BYTES;
pub const DEVICE_MANIFEST_BODY_BYTES: usize = 262_144;
pub const DEVICE_SYNC_CONTROL_BODY_BYTES: usize = 262_144;
pub const DEVICE_ROUTE_UNSIGNED_BODY_BYTES: usize = 8_192;
pub const DEVICE_ROUTE_ENVELOPE_VERSION_BYTES: usize = 1;
pub const DEVICE_ROUTE_ENVELOPE_SIGNATURE_BYTES: usize = 64;
pub const DEVICE_ROUTE_ENVELOPE_BODY_BYTES: usize = DEVICE_ROUTE_UNSIGNED_BODY_BYTES
    + DEVICE_ROUTE_ENVELOPE_VERSION_BYTES
    + DEVICE_ROUTE_ENVELOPE_SIGNATURE_BYTES;
pub const DEVICE_ROUTE_FRAME_BYTES: usize = HEADER_BYTES + DEVICE_ROUTE_ENVELOPE_BODY_BYTES;
pub const GOVERNANCE_SIGNED_OP_BODY_BYTES: usize = 131_072;
pub const HUB_CARD_NETWORK_BODY_BYTES: usize = 131_072;
pub const RECEIPT_BODY_BYTES: usize = 16_384;
pub const RECEIPT_CARRIER_BODY_BYTES: usize = 131_072;
pub const QR_HUB_CARD_PAYLOAD_BYTES: usize = 2_048;
pub const INLINE_PLAINTEXT_PAYLOAD_BYTES: usize = 262_144;
pub const PAYLOAD_CIPHERTEXT_BYTES: usize = 262_160;
pub const PAYLOAD_AEAD_TAG_BYTES: usize = 16;
pub const SIGNED_OP_DOMAIN_PAYLOAD_BYTES: usize = 65_536;
pub const ACCOUNT_OPERATION_BODY_BYTES: usize = 64_506;
pub const PROFILE_SMALL_AVATAR_BYTES: usize = 55_138;
pub const PROFILE_CARD_BYTES: usize = 64 * 1024;
pub const ROOM_MEMBER_PROFILE_CARD_BYTES: usize = 64 * 1024;
pub const ACCOUNT_VIEW_SNAPSHOT_BYTES: usize = 16_777_216;
pub const CANONICAL_DECODER_STATIC_NESTING: usize = 8;
pub const PEAK_FRAME_HEAP_BYTES: usize = 3_145_728;
pub const RELATIONSHIP_EVENT_BODY_BYTES: usize = 512;
pub const SIGNED_RELATIONSHIP_EVENT_BYTES: usize = 2_048;
pub const RELATIONSHIP_LANE_PROOF_BYTES: usize = 98_304;
pub const SPARSE_MERKLE_OPENING_BYTES: usize = 20_480;
pub const RELATIONSHIP_FREEZE_OPENING_BYTES: usize = 21_504;
pub const FROZEN_RELATIONSHIP_LANE_PROOF_BYTES: usize = 196_608;
pub const RELATIONSHIP_LANE_PROOF_CARRIER_BYTES: usize = 196_608;
pub const RELATIONSHIP_DOCUMENT_RECORD_BYTES: usize = 9_728;
pub const RELATIONSHIP_STAGING_BYTES: usize = 524_288;
pub const PRIVATE_RELATIONSHIP_POLICY_BODY_BYTES: usize = 512;
pub const TRUSTED_RELATIONSHIP_LANE_HEAD_BYTES: usize = 256;
pub const RELATIONSHIP_EVENT_PROVENANCE_BYTES: usize = 2_048;
pub const CONTACT_VIEW_BYTES: usize = 4_096;
pub const DOCUMENT_DESCRIPTOR_BYTES: usize = 1_024;
pub const ACCOUNT_EVIDENCE_FRONTIER_BYTES: usize = 8_388_608;
pub const ACCOUNT_VIEW_CHECKPOINT_BYTES: usize = 33_554_432;

pub const DEVICE_CATALOG_BODY_BYTES: usize = 262_144;
pub const PEER_GOVERNANCE_BODY_BYTES: usize = 262_144;
pub const MANIFEST_REFRESH_BODY_BYTES: usize = 262_144;
pub const ROOM_CONTROL_BODY_BYTES: usize = 262_144;
pub const ROOM_GENESIS_BODY_BYTES: usize = 2_048;
pub const ROOM_NAME_BYTES: usize = 128;
pub const ROOM_FREEZE_OPENING_BYTES: usize = 21_504;
pub const ROOM_LANE_MAP_HEADS: usize = 10_000;
pub const ROOM_OPERATION_BODY_BYTES: usize = 65_536;
pub const SIGNED_ROOM_OPERATION_BYTES: usize = 67_584;
pub const ROOM_OPERATION_CAUSAL_PARENTS: usize = 32;
pub const ROOM_AUTHOR_LANE_OPERATIONS: usize = 10_000;
pub const ROOM_AUTHOR_LANE_BYTES: usize = 67_108_864;
pub const ROOM_GOVERNANCE_ACTION_BYTES: usize = 512;
pub const ROOM_GOVERNANCE_ACTION_BODY_BYTES: usize = 480;
pub const ROOM_GOVERNANCE_EVIDENCE_RECORDS: usize = 16_384;
pub const ROOM_GOVERNANCE_EVIDENCE_CATALOG_BYTES: usize = 2 * 1024 * 1024;
pub const ROOM_CORE_GENERATION_DESCRIPTOR_BYTES: usize = 4 * 1024;
pub const ROOM_CORE_CONTROL_ACTION_BYTES: usize = ROOM_CORE_GENERATION_DESCRIPTOR_BYTES + 256;
pub const ROOM_CORE_GENERATION_HEADS: usize = 128;
pub const ROOM_SCOPE_BODY_BYTES: usize = 160;
pub const ROOM_SCOPE_GENERATION_BODY_BYTES: usize = 80;
pub const ROOM_SCOPED_WRITER_LANE_BODY_BYTES: usize = 192;
pub const ROOM_SCOPE_PROOF_REF_BYTES: usize = 144;
pub const ROOM_SCOPED_AUTHORITY_BYTES: usize = 280;
pub const ROOM_SCOPED_CONTROL_BODY_BYTES: usize = 8 * 1024;
pub const ROOM_SCOPED_OBSERVED_BANS: usize = 128;
/// Exact maximum canonical `OBSERVED_UNBAN` body: V1 byte + 32-byte subject +
/// two-byte Postcard varint length prefix (`ROOM_SCOPED_OBSERVED_BANS`, 128,
/// is the first count that needs a second varint byte) + that many 32-byte
/// ban ids = 1 + 32 + 2 + 128 * 32 = 4,131.
pub const ROOM_OBSERVED_UNBAN_ACTION_BYTES: usize = 1 + 32 + 2 + ROOM_SCOPED_OBSERVED_BANS * 32;
/// ADR 0055 owner decision 28: bound on the chain cutoffs one denial or one
/// channel's revocation cutoff record lists -- two chains for every active
/// device of the subject: its chain in the enclosing scope and, in a channel,
/// its writer lane under one membership incarnation (owner decision 31).
pub const ROOM_SCOPED_CHAIN_CUTOFFS: usize = 2 * ACTIVE_DEVICES;
/// Exact maximum canonical `RoomScopedChainCutoff` (ADR 0055 owner decision
/// 28): Option tag byte + 32-byte writer lane membership incarnation id +
/// 32-byte device id + maximum u32 varint (5) + maximum u64 varint (10) = 80.
pub const ROOM_SCOPED_CHAIN_CUTOFF_BYTES: usize = 1 + 32 + 32 + 5 + 10;
/// Exact maximum canonical `DENIAL` body (ADR 0055 owner decision 28): V1
/// byte + closed denial kind byte + 32-byte subject + Option tag byte and
/// 32-byte membership incarnation + one-byte Postcard varint length prefix
/// (`ROOM_SCOPED_CHAIN_CUTOFFS`, 64, stays inside the one-byte varint range),
/// then that many maximal chain cutoffs = 1 + 1 + 32 + 33 + 1 + 64 * 80 =
/// 5,188.
pub const ROOM_SCOPED_DENIAL_ACTION_BYTES: usize =
    1 + 1 + 32 + 33 + 1 + ROOM_SCOPED_CHAIN_CUTOFFS * ROOM_SCOPED_CHAIN_CUTOFF_BYTES;
/// Exact maximum canonical `REVOCATION_CUTOFF` body, a channel's cutoff
/// record of one Space revocation for one subject (ADR 0055 owner decisions
/// 28 and 33): V1 byte + 32-byte revocation id + 32-byte subject + one-byte
/// length prefix + that many maximal chain cutoffs = 1 + 32 + 32 + 1 + 64 * 80
/// = 5,186.
pub const ROOM_REVOCATION_CUTOFF_ACTION_BYTES: usize =
    1 + 32 + 32 + 1 + ROOM_SCOPED_CHAIN_CUTOFFS * ROOM_SCOPED_CHAIN_CUTOFF_BYTES;
const _: () = assert!(
    ROOM_SCOPED_CHAIN_CUTOFFS < 128,
    "a chain cutoff list's length prefix must stay one Postcard varint byte"
);
const _: () = assert!(
    ROOM_SCOPED_DENIAL_ACTION_BYTES <= ROOM_SCOPED_CONTROL_BODY_BYTES,
    "denial action must fit the scoped control body budget"
);
const _: () = assert!(
    ROOM_REVOCATION_CUTOFF_ACTION_BYTES <= ROOM_SCOPED_CONTROL_BODY_BYTES,
    "revocation cutoff record must fit the scoped control body budget"
);
const _: () = assert!(
    ROOM_OBSERVED_UNBAN_ACTION_BYTES <= ROOM_SCOPED_CONTROL_BODY_BYTES,
    "observed unban action must fit the scoped control body budget"
);
/// V1 byte + two fixed 32-byte selectors + maximum u32 varint + 32-byte nonce.
pub const ROOM_SCOPED_GENESIS_ID_BODY_BYTES: usize = 102;
/// V1 byte + kind byte + genesis id body + bounded Space name + permission mask.
pub const ROOM_SPACE_CREATED_ACTION_BYTES: usize = 237;
/// V1 byte + kind byte + fixed channel id body + bounded channel name.
pub const ROOM_CHANNEL_CREATED_ACTION_BYTES: usize = 168;
/// Bytewise-compared fractional-index key bound (ADR 0055 plan slice S20,
/// `hub_core::fractional_index`): generous enough that repeated subdivision
/// practically never reaches it (this many printable-ASCII "digit"
/// positions, each roughly halving the remaining gap), while still keeping
/// every action that carries one small.
pub const ROOM_SCOPED_ORDER_KEY_BYTES: usize = 32;
/// V1 byte + kind byte + category id body + bounded category name + order key.
pub const ROOM_CATEGORY_CREATED_ACTION_BYTES: usize = 201;
/// V1 byte + category id + optional bounded name + optional order key.
pub const ROOM_CATEGORY_UPDATED_ACTION_BYTES: usize = 169;
/// V1 byte + category id.
pub const ROOM_CATEGORY_ARCHIVED_ACTION_BYTES: usize = 33;
/// V1 byte + optional category id + order key.
pub const ROOM_CHANNEL_PLACEMENT_SET_ACTION_BYTES: usize = 67;
/// Exact maximum canonical `SPACE_AVATAR_SET` body (ADR 0055 plan slice
/// S24a): V1 byte + Option tag byte + a maximal `RoomScopedSpaceAvatar` (V1
/// byte + maximal image reference [V1 byte + 32-byte branding id + 32-byte
/// blob hash + 3-byte varint for `encoded_bytes` up to
/// `ROOM_AVATAR_ENCODED_BYTES` (524,288) + 1-byte media type + two 2-byte
/// varints for pixel dimensions up to `ROOM_AVATAR_MAX_DIMENSION` (1,024) =
/// 73] + 32-byte content key + 32-byte ciphertext blob hash + 3-byte varint
/// for `ciphertext_bytes` up to the content container's ciphertext size for
/// `ROOM_AVATAR_ENCODED_BYTES` plaintext bytes (one chunk: 188-byte prefix +
/// 524,288 plaintext bytes + one 16-byte AEAD tag = 524,492) = 141):
/// 1 + 1 + 141 = 143.
pub const ROOM_SPACE_AVATAR_SET_ACTION_BYTES: usize = 143;
/// Exact maximum canonical `SPACE_JOIN_POLICY_SET` body (ADR 0055 plan slice
/// S25a, owner decision 23): V1 byte + one closed `RoomScopedJoinPolicy` code
/// byte (`INVITE_ONLY`/`APPROVAL`/`OPEN` are 1/2/3, every one of them well
/// inside Postcard's one-byte varint range, same as every other closed-kind
/// byte counted elsewhere in this file) = 1 + 1 = 2. Every valid encoding is
/// exactly this size, not merely bounded by it.
pub const ROOM_SPACE_JOIN_POLICY_SET_ACTION_BYTES: usize = 2;
/// ADR 0055 plan slice S27b1, owner decision 26: bound on the number of
/// sealed channel epoch key grants one `CHANNEL_KEY_EPOCH_SEALED` operation
/// carries for a single epoch (the ADR's own "carries up to 16 sealed grants
/// for one epoch"). This is one scoped operation's own body, bounded by
/// `ROOM_SCOPED_CONTROL_BODY_BYTES` (8 KiB); a channel with more than 16
/// currently authorized devices for one epoch simply sees more than one
/// `CHANNEL_KEY_EPOCH_SEALED` operation (ADR 0055 plan slice S27b2:
/// `hub_app::scoped_room::authoring::group_and_chunk_epoch_key_grants`).
pub const ROOM_CHANNEL_KEY_EPOCH_SEALED_GRANTS: usize = 16;
/// Exact maximum canonical `CHANNEL_KEY_EPOCH_SEALED` body (ADR 0055 plan
/// slice S27b1, owner decision 26): V1 byte + 32-byte epoch id + one-byte
/// Postcard varint length prefix (`ROOM_CHANNEL_KEY_EPOCH_SEALED_GRANTS`, 16,
/// is well inside Postcard's one-byte varint range, same as every other
/// closed-kind/count byte counted elsewhere in this file) for up to that
/// many maximal `ChannelEpochKeyGrant`s (`CHANNEL_EPOCH_KEY_GRANT_BYTES`, 455
/// each) = 1 + 32 + 1 + 16 * 455 = 7,314.
pub const ROOM_CHANNEL_KEY_EPOCH_SEALED_ACTION_BYTES: usize = 1
    + 32
    + 1
    + ROOM_CHANNEL_KEY_EPOCH_SEALED_GRANTS
        * crate::channel_epoch_key_grant::CHANNEL_EPOCH_KEY_GRANT_BYTES;
const _: () = assert!(
    ROOM_CHANNEL_KEY_EPOCH_SEALED_ACTION_BYTES <= ROOM_SCOPED_CONTROL_BODY_BYTES,
    "channel key epoch sealed action must fit the scoped control body budget"
);
/// Exact maximum canonical `RoomPermissions` mask inside an action (ADR 0055
/// plan slice S33a): `ALL_ASSIGNABLE` (0x0fff) is a two-byte Postcard varint,
/// and a mask with any other bit fails to decode.
pub const ROOM_PERMISSIONS_MASK_BYTES: usize = 2;
const _: () = assert!(
    crate::room_permissions::RoomPermissions::ALL_ASSIGNABLE.bits() >= 1 << 7
        && crate::room_permissions::RoomPermissions::ALL_ASSIGNABLE.bits() < 1 << 14,
    "a full permission mask must be exactly a two-byte Postcard varint"
);
/// Exact maximum canonical `ROLE_DEFINED` body (ADR 0055 plan slice S33a,
/// owner decision 30): V1 byte + a role name bounded like a channel's (a
/// one-byte Postcard varint length prefix, `ROOM_CHANNEL_NAME_BYTES` being
/// under 128, then at most that many bytes) + the permission mask =
/// 1 + 1 + 100 + 2 = 104.
pub const ROOM_ROLE_DEFINED_ACTION_BYTES: usize =
    1 + 1 + ROOM_CHANNEL_NAME_BYTES + ROOM_PERMISSIONS_MASK_BYTES;
/// Exact maximum canonical `ROLE_UPDATED` body: V1 byte + 32-byte role id +
/// the same bounded name and mask = 1 + 32 + 1 + 100 + 2 = 136.
pub const ROOM_ROLE_UPDATED_ACTION_BYTES: usize =
    1 + 32 + 1 + ROOM_CHANNEL_NAME_BYTES + ROOM_PERMISSIONS_MASK_BYTES;
/// Exact canonical `ROLE_DELETED` body: V1 byte + 32-byte role id = 33.
pub const ROOM_ROLE_DELETED_ACTION_BYTES: usize = 1 + 32;
/// Exact canonical `ROLE_ASSIGNED` body: V1 byte + 32-byte role id +
/// 32-byte subject + 32-byte membership incarnation = 97.
pub const ROOM_ROLE_ASSIGNED_ACTION_BYTES: usize = 1 + 32 + 32 + 32;
/// Exact canonical `ROLE_UNASSIGNED` body: V1 byte + 32-byte assignment = 33.
pub const ROOM_ROLE_UNASSIGNED_ACTION_BYTES: usize = 1 + 32;
/// Exact canonical `ADMIN_APPOINTED` body: V1 byte + 32-byte subject +
/// 32-byte membership incarnation = 65.
pub const ROOM_ADMIN_APPOINTED_ACTION_BYTES: usize = 1 + 32 + 32;
/// Exact canonical `ADMIN_REMOVED` body: V1 byte + 32-byte appointment = 33.
pub const ROOM_ADMIN_REMOVED_ACTION_BYTES: usize = 1 + 32;
const _: () = assert!(
    ROOM_CHANNEL_NAME_BYTES < 128,
    "a role name's length prefix must stay one Postcard varint byte"
);
const _: () = assert!(
    ROOM_ROLE_UPDATED_ACTION_BYTES <= ROOM_SCOPED_CONTROL_BODY_BYTES,
    "the largest role action must fit the scoped control body budget"
);
/// Exact maximum canonical `CHANNEL_ACCESS_GRANTED` body (ADR 0055 plan slice
/// S34c, owner decision 32): V1 byte + the grantee's closed tag byte and its
/// largest payload, a member's 32-byte account and 32-byte membership
/// incarnation (a role's 32-byte id and everyone's empty payload are
/// smaller), then the closed history entitlement byte and the closed access
/// mode byte = 1 + 1 + 32 + 32 + 1 + 1 = 68.
pub const ROOM_CHANNEL_ACCESS_GRANTED_ACTION_BYTES: usize = 1 + 1 + 32 + 32 + 1 + 1;
/// Exact canonical `CHANNEL_ACCESS_REVOKED` body (ADR 0055 plan slice S34c):
/// V1 byte + the 32-byte grant it revokes = 33.
pub const ROOM_CHANNEL_ACCESS_REVOKED_ACTION_BYTES: usize = 1 + 32;
const _: () = assert!(
    crate::room_scoped_control::RoomChannelAccessMode::READ_ONLY.code() < 1 << 7
        && crate::room_permissions::RoomHistoryEntitlement::FROM_GRANT.code() < 1 << 7,
    "a grant's closed history entitlement and access mode must stay one Postcard varint byte"
);
const _: () = assert!(
    ROOM_CHANNEL_ACCESS_GRANTED_ACTION_BYTES <= ROOM_SCOPED_CONTROL_BODY_BYTES
        && ROOM_CHANNEL_ACCESS_REVOKED_ACTION_BYTES <= ROOM_SCOPED_CONTROL_BODY_BYTES,
    "channel access actions must fit the scoped control body budget"
);
/// Exact canonical `SPACE_MAILBOX_ROUTE` body (plan milestone M07): V1 byte +
/// the 32-byte mailbox server endpoint + the 32-byte inbox + the 32-byte
/// Space intake secret = 97.
pub const ROOM_SPACE_MAILBOX_ROUTE_ACTION_BYTES: usize = 1 + 32 + 32 + 32;
const _: () = assert!(
    ROOM_SPACE_MAILBOX_ROUTE_ACTION_BYTES <= ROOM_SCOPED_CONTROL_BODY_BYTES,
    "the Space mailbox route must fit the scoped control body budget"
);
pub const ROOM_SCOPE_FRONTIER_PAGE_HEADS: usize = 128;
pub const ROOM_SCOPE_FRONTIER_PAGES: usize = 128;
/// Bound on one frontier set, not on retained predecessor history.
pub const ROOM_SCOPE_FRONTIER_HEADS: usize = 16_384;
pub const ROOM_SCOPE_FRONTIER_PAGE_BYTES: usize = 4_160;
pub const ROOM_SCOPE_FRONTIER_MANIFEST_BYTES: usize = 4_160;
pub const MAX_UNRESOLVED_SCOPE_GENERATION_BRANCHES: usize = 8;
pub const ROOM_CORE_GENERATION_OPERATIONS: usize = 16_384;
pub const ROOM_CORE_GENERATION_LANES: usize = 1_024;
pub const ROOM_CORE_CHECKPOINT_CATALOG_PAGES: usize = 162;
pub const ROOM_CORE_CHECKPOINT_CATALOG_RECORDS: usize = 20_736;
pub const ROOM_CORE_CHECKPOINT_CATALOG_BYTES: usize = 64 * 1024 * 1024;
pub const ROOM_CORE_CHECKPOINT_PAGE_RECORDS: usize = 128;
pub const ROOM_CORE_CHECKPOINT_PAGE_BYTES: usize = 262_000;
pub const ROOM_CORE_CHECKPOINT_RECORD_BODY_BYTES: usize = 4 * 1024;
pub const ROOM_CORE_AUTHORITY_BINDING_HEADS: usize = 32;
pub const ROOM_CORE_CHANGE_ACTOR_BODY_BYTES: usize = 256;
pub const ROOM_CORE_ORDINARY_CHANGE_DEPENDENCIES: usize = 34;
pub const ROOM_CORE_CHECKPOINT_CHANGE_DEPENDENCIES: usize = 128;
pub const ROOM_CORE_INCOMING_CHANGE_BYTES: usize = 16 * 1024 * 1024;
pub const ROOM_APPROVAL_JOIN_LINK_LIFETIME_MS: u64 = 30 * 24 * 60 * 60_000;
pub const ROOM_JOIN_CONTROL_BYTES: usize = 2_048;
pub const ROOM_APPROVAL_JOIN_DESCRIPTOR_BYTES: usize = 8 * 1_024;
pub const ROOM_APPROVAL_JOIN_ENDPOINT_HINTS: usize = 8;
pub const ROOM_APPROVAL_JOIN_REQUEST_LIFETIME_MS: u64 = 7 * 24 * 60 * 60_000;
pub const ROOM_APPROVAL_JOIN_RECORDS_PER_SESSION: usize = 64;
pub const ROOM_APPROVAL_JOIN_BYTES_PER_SESSION: usize = 4 * 1_024 * 1_024;
pub const ROOM_APPROVAL_JOIN_INBOUND_SESSIONS_PER_ENDPOINT: usize = 2;
pub const ROOM_APPROVAL_JOIN_INBOUND_SESSIONS_PER_ACCOUNT: usize = 4;
pub const ROOM_APPROVAL_JOIN_INBOUND_SESSIONS_GLOBAL: usize = 64;
pub const ROOM_APPROVAL_JOIN_ACTIVE_REQUESTS_PER_ROOM: usize = 1_024;
pub const ROOM_APPROVAL_JOIN_ACTIVE_REQUESTS_PER_LINK: usize = 512;
pub const ROOM_APPROVAL_JOIN_ACTIVE_REQUESTS_PER_REQUESTER_TUPLE: usize = 1;
pub const ROOM_APPROVAL_JOIN_AGGREGATE_RECORDS: usize = 10_000;
pub const ROOM_APPROVAL_JOIN_AGGREGATE_BYTES: usize = 32 * 1_024 * 1_024;
/// Requester-local stable approval attempts retained until explicit dismissal or bootstrap.
pub const ROOM_APPROVAL_JOIN_ATTEMPT_RECORDS: usize = 1_024;
pub const ROOM_APPROVAL_JOIN_ATTEMPT_BYTES: usize = 8 * 1_024 * 1_024;
pub const ROOM_APPROVAL_JOIN_PAGE_RECORDS: usize = 100;
pub const ROOM_APPROVAL_JOIN_ANTI_ENTROPY_RECORDS_PER_SESSION: usize = 1_000;
pub const ROOM_APPROVAL_JOIN_ANTI_ENTROPY_BYTES_PER_SESSION: usize = 4 * 1_024 * 1_024;
pub const ROOM_APPROVAL_JOIN_RATE_WINDOW_MS: u64 = 60_000;
pub const ROOM_APPROVAL_JOIN_NEW_REQUESTS_PER_ENDPOINT_WINDOW: usize = 8;
pub const ROOM_APPROVAL_JOIN_NEW_REQUESTS_PER_ACCOUNT_WINDOW: usize = 4;
pub const ROOM_APPROVAL_JOIN_NEW_REQUESTS_PER_ROOM_WINDOW: usize = 64;
pub const ROOM_APPROVAL_JOIN_RECORD_BODY_BYTES: usize = 8 * 1_024;
pub const ROOM_JOIN_SESSION_HELLO_BYTES: usize = ROOM_JOIN_CONTROL_BYTES;
pub const ROOM_JOIN_SESSION_TRANSCRIPT_BYTES: usize = ROOM_JOIN_CONTROL_BYTES
    .checked_mul(2)
    .expect("room join transcript byte budget overflowed")
    .checked_add(64)
    .expect("room join transcript byte budget overflowed");
pub const ROOM_OPEN_JOIN_CORE_HEADS_BODY_BYTES: usize = DOCUMENT_SYNC_HEADS * 40 + 256;
pub const ROOM_OPEN_JOIN_CHALLENGE_BYTES: usize = ROOM_JOIN_CONTROL_BYTES;
pub const ROOM_OPEN_JOIN_REQUEST_BYTES: usize = ROOM_JOIN_CONTROL_BYTES;
pub const ROOM_BAN_LANE_CUTOFFS: usize = 128;
pub const ROOM_DOCUMENT_ID_BODY_BYTES: usize = 256;
pub const ROOM_CHANNEL_NAME_BYTES: usize = 100;
pub const ROOM_CHANNEL_TOPIC_BYTES: usize = 1_024;
pub const ROOM_CHANNEL_ACTION_BYTES: usize = 4_096;
pub const ROOM_METADATA_ACTION_BYTES: usize = 2_048;
/// Maximum metadata operations represented by one room-core acceptance baseline.
pub const ROOM_METADATA_ACCEPTANCE_OPERATION_IDS: usize = 16_384;
/// Maximum canonical bytes for the exact metadata operation-id digest input.
pub const ROOM_METADATA_OPERATION_SET_BODY_BYTES: usize =
    ROOM_METADATA_ACCEPTANCE_OPERATION_IDS * 32 + 1_024;
/// Maximum canonical bytes for one signed room metadata acceptance receipt.
///
/// The receipt carries the exact bounded room-core frontier, so this must cover
/// all `DOCUMENT_SYNC_HEADS` fixed 32-byte values plus fixed receipt fields.
pub const ROOM_METADATA_ACCEPTANCE_RECEIPT_BYTES: usize = DOCUMENT_SYNC_HEADS * 40 + 2_048;
/// Maximum accepted room-governance frontier ids in one terminal acceptance receipt.
pub const ROOM_TERMINAL_GOVERNANCE_HEADS: usize = DOCUMENT_SYNC_HEADS;
/// Maximum exact causal operation ids committed by one terminal acceptance receipt.
pub const ROOM_TERMINAL_GOVERNANCE_CLOSURE_OPERATION_IDS: usize =
    ROOM_METADATA_ACCEPTANCE_OPERATION_IDS;
/// Maximum canonical bytes for one signed terminal room-governance acceptance receipt.
pub const ROOM_TERMINAL_GOVERNANCE_ACCEPTANCE_RECEIPT_BYTES: usize =
    DOCUMENT_SYNC_HEADS * 80 + 2_048;
/// Maximum canonical bytes for an exact terminal-governance acceptance acknowledgement.
pub const ROOM_TERMINAL_GOVERNANCE_ACCEPTANCE_ACK_BYTES: usize = 1_024;
pub const ROOM_AVATAR_ENCODED_BYTES: usize = 512 * 1_024;
pub const ROOM_AVATAR_DECODED_ALLOC_BYTES: usize = 8 * 1_024 * 1_024;
pub const ROOM_AVATAR_MAX_DIMENSION: u16 = 1_024;
pub const ROOM_AVATAR_MAX_PIXELS: u32 = 1_048_576;
pub const ROOM_SEGMENT_INDEX_ACTION_BYTES: usize = 49_152;
pub const ROOM_RETENTION_SEGMENTS: usize = 16;
pub const ROOM_RETENTION_LANE_HEADS: usize = 1_024;
pub const ROOM_RETENTION_LANE_CATALOG_BYTES: usize = 262_144;
pub const ROOM_RETENTION_CHECKPOINT_BYTES: usize = ROOM_SEGMENT_INDEX_ACTION_BYTES;
pub const ROOM_RETENTION_WITNESS_OPERATIONS: usize = ROOM_RETENTION_LANE_HEADS;
pub const ROOM_RETENTION_WITNESS_BYTES: usize =
    ROOM_RETENTION_WITNESS_OPERATIONS * SIGNED_ROOM_OPERATION_BYTES;
pub const ROOM_ACTIVE_SEGMENT_MAX_AGE_MS: u64 = 7 * 24 * 60 * 60_000;
pub const ROOM_MESSAGE_ID_BODY_BYTES: usize = 128;
pub const ROOM_MESSAGE_TEXT_BYTES: usize = 16_384;
pub const ROOM_MESSAGE_MENTION_ACCOUNT_IDS: usize = 32;
pub const ROOM_ATTACHMENT_REF_BYTES: usize = 1_024;
pub const ROOM_ATTACHMENT_REFERENCE_BODY_BYTES: usize = 512;
pub const ROOM_ATTACHMENT_REFS: usize = 8;
pub const ROOM_REACTION_BYTES: usize = 128;
pub const ROOM_MESSAGE_ACTION_BYTES: usize = 32_768;
const ROOM_SESSION_HEADS_BYTES: usize = DOCUMENT_SYNC_HEADS
    .checked_mul(32)
    .expect("room session heads byte budget overflowed");
const ROOM_SESSION_DIRECT_ADDRESS_BYTES: usize = ENDPOINT_DIRECT_ADDRESSES
    .checked_mul(DIRECT_ADDRESS_STRING_BYTES)
    .expect("room session direct-address byte budget overflowed");
const ROOM_SESSION_RELAY_URL_BYTES: usize = RELAY_URLS
    .checked_mul(RELAY_URL_BYTES)
    .expect("room session relay-url byte budget overflowed");
pub const ROOM_SYNC_INVENTORY_SCOPE_BYTES: usize = 256;
/// Exact maximum canonical bytes for one typed terminal-session scope.
///
/// Four fixed 32-byte ids plus the maximum five-byte Postcard `u32` encoding.
pub const ROOM_TERMINAL_SESSION_SCOPE_BYTES: usize = 4 * 32 + 5;
pub const ROOM_SESSION_AUTHORITY_SUBJECT_BYTES: usize = ROOM_SESSION_HEADS_BYTES
    .checked_add(ROOM_JOIN_CONTROL_BYTES)
    .expect("room session subject/scope byte budget overflowed")
    .checked_add(ROOM_SESSION_DIRECT_ADDRESS_BYTES)
    .expect("room session subject/scope byte budget overflowed")
    .checked_add(ROOM_SESSION_RELAY_URL_BYTES)
    .expect("room session subject/scope byte budget overflowed")
    .checked_add(ROOM_SYNC_INVENTORY_SCOPE_BYTES)
    .expect("room session inventory-scope byte budget overflowed")
    .checked_add(ROOM_TERMINAL_SESSION_SCOPE_BYTES + 1)
    .expect("room terminal-session scope byte budget overflowed")
    .checked_add(512)
    .expect("room session subject/scope byte budget overflowed");
pub const ROOM_SESSION_HELLO_BYTES: usize = MANIFEST_AUTHORITY_CARRIER_BODY_BYTES
    .checked_add(ROOM_SESSION_AUTHORITY_SUBJECT_BYTES)
    .expect("room session hello byte budget overflowed");
pub const ROOM_SESSION_TRANSCRIPT_BYTES: usize = ROOM_SESSION_HELLO_BYTES
    .checked_mul(2)
    .expect("room session transcript byte budget overflowed")
    .checked_add(64)
    .expect("room session transcript byte budget overflowed");
pub const ROOM_SESSION_PROOF_BYTES: usize = 192;
pub const ROOM_SESSION_CONTROL_TTL_MS: u64 = 30_000;
pub const ROOM_SESSION_CLOCK_SKEW_MS: u64 = 5_000;

/// Bound on the scopes one `RoomScopedHello` may request in a single Space
/// (space governance plus a handful of channel/writer scopes), not a
/// retained-membership limit.
pub const ROOM_SCOPED_SESSION_REQUESTED_SCOPES: usize = 8;
pub const ROOM_SCOPED_SESSION_SCOPES_BYTES: usize = ROOM_SCOPE_BODY_BYTES
    .checked_mul(ROOM_SCOPED_SESSION_REQUESTED_SCOPES)
    .expect("room scoped session requested-scopes byte budget overflowed");
pub const ROOM_SCOPED_SESSION_HELLO_BYTES: usize = ROOM_SCOPED_SESSION_SCOPES_BYTES
    .checked_add(512)
    .expect("room scoped session hello byte budget overflowed");
pub const ROOM_SCOPED_SESSION_TRANSCRIPT_BYTES: usize = ROOM_SCOPED_SESSION_HELLO_BYTES
    .checked_mul(2)
    .expect("room scoped session transcript byte budget overflowed")
    .checked_add(64)
    .expect("room scoped session transcript byte budget overflowed");
pub const ROOM_SCOPED_SESSION_PROOF_BYTES: usize = 192;
pub const ROOM_SCOPED_SESSION_CONTROL_TTL_MS: u64 = 30_000;

/// ADR 0055 plan slice S25b2, owner decision 23: a join-link requester's
/// bounded, self-asserted display name (`JoinLinkRequest`), shown to the
/// member deciding whether to approve the request. Never authenticated --
/// this only bounds and shapes it.
pub const ROOM_SCOPED_JOIN_LINK_DISPLAY_NAME_BYTES: usize = 64;

/// `AuthorityPage` bounds one page of the S11a peer account-authority
/// exchange (owner decision/gap G11): root-governance envelopes for one
/// exchanged account. Reuses the existing 512-envelope/262,000-byte
/// governance-page convention already established for peer-governance and
/// manifest-refresh pages (`MAX_PEER_GOVERNANCE_PAGE_ENVELOPES`/
/// `MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES`,
/// `MAX_MANIFEST_REFRESH_PAGE_ENVELOPES`/`MAX_MANIFEST_REFRESH_SELECTED_BODY_BYTES`)
/// rather than inventing a new page-size convention.
pub const ROOM_SCOPED_SESSION_AUTHORITY_PAGE_ENVELOPES: usize = 512;
pub const ROOM_SCOPED_SESSION_AUTHORITY_PAGE_BYTES: usize = 262_000_usize
    .checked_add(1_024)
    .expect("room scoped authority-page byte budget overflowed");

/// ADR 0055 plan slice S27a: bound on the number of `AuthorityResponsePage`
/// frames one relayed account-authority response may span, independent of
/// each page's own bounded envelope count -- the in-session relay's own
/// analogue of the S11a handshake's page-count ceiling
/// (`hub_app::scoped_room::session`'s own `SCOPED_SESSION_MAX_AUTHORITY_PAGES`),
/// reused here since a relayed authority's governance closure is exactly as
/// large as a handshake-exchanged one.
pub const ROOM_SCOPED_SESSION_AUTHORITY_RELAY_PAGES: u32 = 64;
/// ADR 0055 plan slice S27a: bound on how many `AuthorityRequest`s one
/// scoped sync session holds outstanding -- awaiting a response, a refusal
/// or a local retry timeout -- at once. At most one request per distinct
/// author account is ever in flight on one session
/// (`hub_app::scoped_room::sync`'s own module doc, "Account authority
/// relay"), so this doubles as the bound on distinct accounts one session
/// may be chasing authority for concurrently.
pub const ROOM_SCOPED_SESSION_AUTHORITY_REQUESTS_PER_SESSION: usize = 16;

/// Canonical sorted head-page bound for one `Heads` frame; matches the
/// existing frontier per-page bound so one page always fits one wire record.
pub const ROOM_SCOPED_SESSION_HEADS_PER_PAGE: usize = ROOM_SCOPE_FRONTIER_PAGE_HEADS;
/// `OpsPush` batches at most this many signed operations per frame (ADR 0055
/// "Scoped room session carriers").
pub const ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS: usize = 32;
/// `WantOps` names at most this many missing operation ids per frame.
pub const ROOM_SCOPED_SESSION_WANT_OPERATIONS: usize = 64;
/// `ObjectFetch` names at most this many object ids per frame.
pub const ROOM_SCOPED_SESSION_OBJECT_FETCH_IDS: usize = 64;
/// `Objects`/`OpsPush.objects` carry at most this many object pushes per frame.
pub const ROOM_SCOPED_SESSION_OBJECTS_PER_BATCH: usize = 32;
/// Per-object inline wire ciphertext ceiling (ADR 0055 owner decision item
/// 10: "Up to 16 KiB inline"). Deliberately not the round `16 * 1_024` that
/// decision states: `CHANNEL_OBJECT_PLAINTEXT_BYTES` bounds the *plaintext*
/// `hub_crypto::channel_object::encrypt_channel_object` accepts, and
/// encryption always makes the ciphertext larger than that -- the canonical
/// identity prefix it authenticates ahead of the payload, plus the
/// one-chunk content-container framing and AEAD tag that format always
/// adds. A flat `16 * 1_024` here once let a maximum-size plaintext
/// encrypt, commit to the store (whose own `MAX_CHANNEL_OBJECT_CIPHERTEXT_BYTES`
/// already accounted for that overhead), and then fail forever to be
/// pushed back out over the wire, wedging sync with any peer who still
/// needed that object. This must always cover the largest ciphertext the
/// store can ever durably hold, so it is derived with that exact same
/// formula instead of being restated as a number -- do not "tidy" it back
/// to `16 * 1_024`.
pub const ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES: usize = CHANNEL_OBJECT_PLAINTEXT_BYTES
    .checked_add(CHANNEL_OBJECT_IDENTITY_BYTES)
    .expect("room scoped object ciphertext byte budget overflowed")
    .checked_add(crate::content::CONTENT_CONTAINER_PREFIX_BYTES)
    .expect("room scoped object ciphertext byte budget overflowed")
    .checked_add(crate::content::CONTENT_AEAD_TAG_BYTES)
    .expect("room scoped object ciphertext byte budget overflowed");

pub const ROOM_SCOPED_SESSION_OBJECT_PUSH_BYTES: usize = CHANNEL_OBJECT_COMMITMENT_BYTES
    .checked_add(ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES)
    .expect("room scoped object-push byte budget overflowed")
    .checked_add(64)
    .expect("room scoped object-push byte budget overflowed");
pub const ROOM_SCOPED_SESSION_OBJECTS_BATCH_BYTES: usize = ROOM_SCOPED_SESSION_OBJECT_PUSH_BYTES
    .checked_mul(ROOM_SCOPED_SESSION_OBJECTS_PER_BATCH)
    .expect("room scoped objects-batch byte budget overflowed")
    .checked_add(64)
    .expect("room scoped objects-batch byte budget overflowed");
pub const ROOM_SCOPED_SESSION_OPS_PUSH_OPS_BYTES: usize = SIGNED_ROOM_OPERATION_BYTES
    .checked_mul(ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS)
    .expect("room scoped ops-push operations byte budget overflowed")
    .checked_add(64)
    .expect("room scoped ops-push operations byte budget overflowed");
/// Dominant `RoomScopedFrameKind` variant: up to 32 maximum-size signed
/// operations plus their companion objects in one push (ADR 0055 plan slice
/// S27b2: a sealed channel epoch key travels as an ordinary operation now,
/// not a separate batch field). This is a worst-case safety ceiling,
/// comfortably inside `PEAK_FRAME_HEAP_BYTES`, not a typical single-message
/// push size.
pub const ROOM_SCOPED_SESSION_OPS_PUSH_BYTES: usize = ROOM_SCOPED_SESSION_OPS_PUSH_OPS_BYTES
    .checked_add(ROOM_SCOPED_SESSION_OBJECTS_BATCH_BYTES)
    .expect("room scoped ops-push byte budget overflowed")
    .checked_add(128)
    .expect("room scoped ops-push byte budget overflowed");
/// `RoomScopedFrameKind` ceiling: `OpsPush` dominates every other variant
/// (`Heads`, `WantOps`, `ObjectFetch`, `Objects`, `JoinRequest`,
/// `JoinAccepted`, `Close`, `AuthorityPage`, and the support-fetch wrappers,
/// whose own ceilings are all far smaller), plus slack for the manual
/// tag/padding framing shared by every variant.
pub const ROOM_SCOPED_SESSION_FRAME_KIND_BYTES: usize = ROOM_SCOPED_SESSION_OPS_PUSH_BYTES
    .checked_add(256)
    .expect("room scoped frame-kind byte budget overflowed");
pub const ROOM_SCOPED_SESSION_FRAME_BYTES: usize = ROOM_SCOPED_SESSION_FRAME_KIND_BYTES
    .checked_add(64)
    .expect("room scoped frame byte budget overflowed");
const _: () = assert!(
    ROOM_SCOPED_SESSION_AUTHORITY_PAGE_BYTES <= ROOM_SCOPED_SESSION_FRAME_KIND_BYTES,
    "room scoped authority-page bound must fit inside the dominant frame-kind ceiling"
);
/// ADR 0055 plan slice S27a: worst-case canonical bytes for one
/// `AuthorityResponsePage` frame's own payload -- the same per-page bound
/// `AuthorityPage` already uses (`ROOM_SCOPED_SESSION_AUTHORITY_PAGE_BYTES`),
/// plus its own extra `account_id`/`nonce` correlation pair and framing
/// slack.
pub const ROOM_SCOPED_SESSION_AUTHORITY_RESPONSE_PAGE_BYTES: usize =
    ROOM_SCOPED_SESSION_AUTHORITY_PAGE_BYTES
        .checked_add(128)
        .expect("room scoped authority response-page byte budget overflowed");
const _: () = assert!(
    ROOM_SCOPED_SESSION_AUTHORITY_RESPONSE_PAGE_BYTES <= ROOM_SCOPED_SESSION_FRAME_KIND_BYTES,
    "room scoped authority response-page bound must fit inside the dominant frame-kind ceiling"
);

/// ADR 0055 plan slice M11b (owner decision 36): the highest delivery round a
/// gossip frame carries. PlumTree counts a push's hops from the device that
/// broadcast it, and the fan-out core (`hub_net::room_gossip`'s own
/// `ROOM_GOSSIP_MAX_ROUND`) clamps rounds to this same value, so a larger one
/// only comes from a peer that does not follow the protocol.
pub const ROOM_SCOPED_SESSION_GOSSIP_MAX_ROUND: u16 = 1_024;
/// `GossipIHave` announces at most this many operations per frame (ADR 0055
/// plan slice M11b).
pub const ROOM_SCOPED_SESSION_GOSSIP_ANNOUNCEMENTS: usize = 256;
/// Canonical bytes of the largest valid round, a two-byte Postcard varint.
const ROOM_SCOPED_SESSION_GOSSIP_ROUND_BYTES: usize = 2;
/// One announcement: a 32-byte operation id and a round.
const ROOM_SCOPED_SESSION_GOSSIP_ANNOUNCEMENT_BYTES: usize =
    32 + ROOM_SCOPED_SESSION_GOSSIP_ROUND_BYTES;
/// One round per pushed operation.
const ROOM_SCOPED_SESSION_GOSSIP_PUSH_ROUNDS_BYTES: usize =
    ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS * ROOM_SCOPED_SESSION_GOSSIP_ROUND_BYTES;
const _: () = assert!(
    ROOM_SCOPED_SESSION_GOSSIP_MAX_ROUND >= 1 << 7
        && ROOM_SCOPED_SESSION_GOSSIP_MAX_ROUND < 1 << 14,
    "the largest valid gossip round must be exactly a two-byte Postcard varint"
);
const _: () = assert!(
    ROOM_SCOPED_SESSION_GOSSIP_ANNOUNCEMENTS >= 1 << 7
        && ROOM_SCOPED_SESSION_GOSSIP_ANNOUNCEMENTS < 1 << 14,
    "a full announcement list's length prefix must be exactly a two-byte Postcard varint"
);
/// `GossipPush` frame-kind ceiling: `OpsPush`'s own (at most 32 operations and
/// 32 companion objects) plus a 32-byte topic and one round per operation, 96
/// bytes more than `OpsPush`, inside the frame-kind ceiling's 256 bytes of
/// framing slack.
pub const ROOM_SCOPED_SESSION_GOSSIP_PUSH_BYTES: usize = ROOM_SCOPED_SESSION_OPS_PUSH_BYTES
    .checked_add(32 + ROOM_SCOPED_SESSION_GOSSIP_PUSH_ROUNDS_BYTES)
    .expect("room scoped gossip-push byte budget overflowed");
const _: () = assert!(
    ROOM_SCOPED_SESSION_GOSSIP_PUSH_BYTES <= ROOM_SCOPED_SESSION_FRAME_KIND_BYTES,
    "room scoped gossip push must fit inside the frame-kind ceiling"
);
/// Exact maximum canonical `GossipIHave` frame: V1 byte + tag byte + 32-byte
/// topic + two-byte length prefix + 256 announcements of a 32-byte operation
/// id and a two-byte round = 1 + 1 + 32 + 2 + 256 * 34 = 8,740.
pub const ROOM_SCOPED_SESSION_GOSSIP_IHAVE_FRAME_BYTES: usize = 1
    + 1
    + 32
    + 2
    + ROOM_SCOPED_SESSION_GOSSIP_ANNOUNCEMENTS * ROOM_SCOPED_SESSION_GOSSIP_ANNOUNCEMENT_BYTES;
/// Exact maximum canonical `GossipGraft` frame: V1 byte + tag byte + 32-byte
/// topic + Option tag byte and 32-byte operation id + two-byte round = 69.
pub const ROOM_SCOPED_SESSION_GOSSIP_GRAFT_FRAME_BYTES: usize =
    1 + 1 + 32 + 1 + 32 + ROOM_SCOPED_SESSION_GOSSIP_ROUND_BYTES;
/// Exact canonical `GossipPrune` frame: V1 byte + tag byte + 32-byte topic = 34.
pub const ROOM_SCOPED_SESSION_GOSSIP_PRUNE_FRAME_BYTES: usize = 1 + 1 + 32;
/// Exact canonical `HeadsDigest` frame: V1 byte + tag byte + 32-byte topic +
/// 32-byte digest + request flag byte = 67.
pub const ROOM_SCOPED_SESSION_HEADS_DIGEST_FRAME_BYTES: usize = 1 + 1 + 32 + 32 + 1;
const _: () = assert!(
    ROOM_SCOPED_SESSION_GOSSIP_IHAVE_FRAME_BYTES <= ROOM_SCOPED_SESSION_FRAME_BYTES
        && ROOM_SCOPED_SESSION_GOSSIP_GRAFT_FRAME_BYTES <= ROOM_SCOPED_SESSION_FRAME_BYTES
        && ROOM_SCOPED_SESSION_GOSSIP_PRUNE_FRAME_BYTES <= ROOM_SCOPED_SESSION_FRAME_BYTES
        && ROOM_SCOPED_SESSION_HEADS_DIGEST_FRAME_BYTES <= ROOM_SCOPED_SESSION_FRAME_BYTES,
    "every fixed-shape gossip frame must fit the scoped session frame budget"
);

pub const SPACE_BLOB_PREFLIGHT_AUTHORITY_SUBJECT_BYTES: usize =
    ROOM_SESSION_AUTHORITY_SUBJECT_BYTES
        .checked_add(crate::space_blob_get::SPACE_BLOB_GET_INTENT_BYTES)
        .expect("Space Blob preflight subject byte budget overflowed")
        .checked_add(256)
        .expect("Space Blob preflight subject byte budget overflowed");
pub const SPACE_BLOB_PREFLIGHT_HELLO_BYTES: usize = MANIFEST_AUTHORITY_CARRIER_BODY_BYTES
    .checked_add(SPACE_BLOB_PREFLIGHT_AUTHORITY_SUBJECT_BYTES)
    .expect("Space Blob preflight hello byte budget overflowed");
pub const SPACE_BLOB_PREFLIGHT_TRANSCRIPT_BYTES: usize = SPACE_BLOB_PREFLIGHT_HELLO_BYTES
    .checked_mul(2)
    .expect("Space Blob preflight transcript byte budget overflowed")
    .checked_add(crate::space_blob_get::SPACE_BLOB_GET_INTENT_BYTES)
    .expect("Space Blob preflight transcript byte budget overflowed")
    .checked_add(64)
    .expect("Space Blob preflight transcript byte budget overflowed");
pub const SPACE_BLOB_PREFLIGHT_PROOF_BYTES: usize = 192;
pub const SPACE_BLOB_PREFLIGHT_CONTROL_TTL_MS: u64 = 15_000;
pub const SPACE_BLOB_PREFLIGHT_CLOCK_SKEW_MS: u64 = 5_000;
pub const ROOM_LIVE_PAYLOAD_BYTES: usize = 24 * 1_024;
pub const ROOM_LIVE_BODY_BYTES: usize = ROOM_LIVE_PAYLOAD_BYTES + 64;
pub const ROOM_LIVE_HEADS: usize = 64;
pub const ROOM_LIVE_INBOUND_SESSIONS_PER_ENDPOINT: usize = 4;
pub const ROOM_LIVE_INBOUND_SESSIONS_PER_ACCOUNT: usize = 16;
pub const ROOM_LIVE_INBOUND_RATE_WINDOW_MS: u64 = 1_000;
pub const ROOM_LIVE_INBOUND_RECORDS_PER_WINDOW: usize = 256;
pub const ROOM_LIVE_INBOUND_BYTES_PER_WINDOW: usize = 2 * 1_024 * 1_024;
pub const ROOM_LIVE_INBOUND_SESSION_RECORDS: usize = 65_536;
pub const ROOM_LIVE_INBOUND_SESSION_BYTES: usize = 512 * 1_024 * 1_024;
pub const ROOM_LIVE_EPHEMERAL_TTL_MS: u64 = 15_000;
pub const ROOM_LIVE_PROVIDER_HINT_TTL_MS: u64 = 5 * 60_000;
pub const ROOM_BRANDING_PROVIDER_CLAIM_BYTES: usize = ROOM_LIVE_PAYLOAD_BYTES;
pub const ROOM_BRANDING_PROVIDER_CLAIM_TTL_MS: u64 = 24 * 60 * 60_000;
pub const ROOM_BRANDING_PROVIDER_CLAIM_REFRESH_MS: u64 = 6 * 60 * 60_000;
pub const ROOM_BRANDING_PROVIDER_CANDIDATES: usize = 8;
pub const ROOM_DURABILITY_CHECKPOINT_BODY_BYTES: usize = ROOM_SEGMENT_INDEX_ACTION_BYTES;
pub const ROOM_DURABILITY_CLAIM_BYTES: usize = 2_048;
pub const ROOM_DURABILITY_CLAIM_TTL_MS: u64 = 30 * 24 * 60 * 60_000;
/// Allows one maximum canonical room-core catalog page plus its room/checkpoint binding.
pub const ROOM_SYNC_PAYLOAD_BYTES: usize = ROOM_CORE_CHECKPOINT_PAGE_BYTES + 70;
const _: () = assert!(
    ROOM_SYNC_PAYLOAD_BYTES >= ROOM_CORE_CHECKPOINT_PAGE_BYTES + 70,
    "room-sync payload must fit one catalog page plus version/room/generation/checkpoint fields"
);
pub const ROOM_SYNC_BODY_BYTES: usize = DEVICE_SYNC_CONTROL_BODY_BYTES;
const _: () = assert!(
    ROOM_SYNC_BODY_BYTES >= ROOM_SYNC_PAYLOAD_BYTES + 17,
    "room-sync body must fit max payload plus record version/sequence/kind/length fields"
);
pub const ROOM_BOOTSTRAP_PAYLOAD_BYTES: usize = ROOM_SYNC_PAYLOAD_BYTES;
pub const ROOM_BOOTSTRAP_BODY_BYTES: usize = ROOM_SYNC_BODY_BYTES;
pub const ROOM_BOOTSTRAP_METADATA_LANE_HEADS: usize = 128;
pub const ROOM_BOOTSTRAP_METADATA_OPERATION_IDS: usize = 1_024;
pub const ROOM_RETENTION_CATALOG_CHUNK_LANES: usize = 128;
pub const ROOM_RETENTION_CATALOG_CHUNKS: usize = 8;
pub const ROOM_RETENTION_WITNESS_RECORD_OPERATIONS: usize = 3;
pub const ROOM_RETENTION_WITNESS_RECORDS: usize = 342;
pub const ROOM_RETENTION_AUTHORITY_RECORDS: usize = 2_048;
pub const ROOM_RETENTION_AUTHORITY_BYTES: usize = 256 * 1024 * 1024;
pub const ROOM_SYNC_AUTHORITY_EVIDENCE_OPENINGS: usize = 3;
pub const ROOM_SYNC_AUTHORITY_EVIDENCE_GENESIS_OPENINGS: usize = 3;
pub const ROOM_SYNC_AUTHORITY_EVIDENCE_MANIFESTS: usize = 3;
pub const ROOM_SYNC_AUTHORITY_EVIDENCE_BYTES: usize = ROOM_SYNC_BODY_BYTES;
pub const ROOM_SYNC_AUTHORITY_RECOVERY_RECORDS: usize = ACTIVE_DEVICES;
pub const ROOM_SYNC_AUTHORITY_RECOVERY_BYTES: usize =
    ROOM_SYNC_AUTHORITY_EVIDENCE_BYTES * ROOM_SYNC_AUTHORITY_RECOVERY_RECORDS;
pub const ROOM_SYNC_FORWARD_OPERATIONS: usize =
    ROOM_SYNC_AUTHORITY_RECOVERY_RECORDS * ROOM_SYNC_AUTHORITY_EVIDENCE_OPENINGS;
pub const ROOM_SYNC_RECOVERY_TARGET_BYTES: usize = 512;
// One target-sized allowance covers plan fields and sequence framing.
const ROOM_SYNC_RECOVERY_PLAN_TARGET_BUDGET_BYTES: usize = ROOM_SYNC_RECOVERY_TARGET_BYTES
    .checked_mul(ROOM_SYNC_FORWARD_OPERATIONS + 1)
    .expect("room-sync recovery-plan target byte budget overflowed");
pub const ROOM_SYNC_RECOVERY_PLAN_BYTES: usize =
    if ROOM_SYNC_RECOVERY_PLAN_TARGET_BUDGET_BYTES < ROOM_SYNC_PAYLOAD_BYTES {
        ROOM_SYNC_RECOVERY_PLAN_TARGET_BUDGET_BYTES
    } else {
        ROOM_SYNC_PAYLOAD_BYTES
    };
pub const ROOM_AUTHORITY_TRANSFER_AUTHORS: usize = 1_024;
pub const ROOM_AUTHORITY_TRANSFER_OPERATIONS: usize = 100_000;
pub const ROOM_AUTHORITY_TRANSFER_CANONICAL_GOVERNANCE_BYTES: usize = 64 * 1024 * 1024;
pub const ROOM_AUTHORITY_TRANSFER_FRAMED_BYTES: usize = 128 * 1024 * 1024;
pub const ROOM_AUTHORITY_TRANSFER_PAGE_OPERATIONS: usize = 512;
pub const ROOM_AUTHORITY_TRANSFER_PAGE_BODY_BYTES: usize = 262_000;
pub const ROOM_AUTHORITY_TRANSFER_START_BYTES: usize = 128;
pub const ROOM_AUTHORITY_TRANSFER_AUTHOR_BYTES: usize = 4 * 1024;
pub const ROOM_AUTHORITY_TRANSFER_DONE_BYTES: usize = 128;
pub const ROOM_AUTHORITY_TRANSFER_MINIMUM_BYTES_PER_SECOND: u64 = 1_024 * 1_024;
pub const ROOM_AUTHORITY_TRANSFER_TIMEOUT_MS: u64 = ROOM_SYNC_HANDSHAKE_TIMEOUT_MS
    + (ROOM_AUTHORITY_TRANSFER_FRAMED_BYTES as u64
        / ROOM_AUTHORITY_TRANSFER_MINIMUM_BYTES_PER_SECOND)
        * 1_000;
pub const ROOM_SYNC_INVENTORY_PAGE_DOCUMENTS: usize = 32;
pub const ROOM_SYNC_SESSION_DOCUMENTS: usize = 256;
pub const ROOM_SYNC_DOCUMENT_HEADS: usize = DOCUMENT_SYNC_HEADS;
pub const ROOM_SIBLING_BOOTSTRAP_COMPLETION_BYTES: usize = 4 * 1024;
pub const ROOM_SYNC_MEMBER_PROFILE_REQUESTS: usize = 1_024;
pub const ROOM_SYNC_MEMBER_PROFILE_REQUEST_BYTES: usize = 256;
pub const ROOM_SYNC_MEMBER_PROFILE_RESPONSE_BYTES: usize = ROOM_MEMBER_PROFILE_CARD_BYTES + 256;
pub const ROOM_SYNC_ATTACHMENT_REQUEST_BYTES: usize = 1_024;
pub const ROOM_SYNC_ATTACHMENT_PAGE_BYTES: usize = 64 * 1_024;
pub const ROOM_SYNC_SESSION_RECORDS: usize = 20_000;
pub const ROOM_SYNC_HANDSHAKE_TIMEOUT_MS: u64 = 30_000;
pub const ROOM_BOOTSTRAP_HANDSHAKE_TIMEOUT_MS: u64 = 30_000;
pub const ROOM_SYNC_NEGOTIATION_TIMEOUT_MS: u64 = 30_000;
pub const ROOM_SYNC_PEER_STATE_BYTES: usize = 256 * 1024;
pub const INLINE_HUB_CARD_BYTES: usize = 65_536;
pub const FRIEND_SMALL_AVATAR_BYTES: usize = 32_768;
pub const CONTENT_AAD_BODY_BYTES: usize = 256;
pub const CONTENT_CONTROL_BODY_BYTES: usize = 65_536;
pub const CONTENT_FILE_NAME_BYTES: usize = 255;
pub const CONTENT_METADATA_PLAINTEXT_BYTES: usize = 1_024;
pub const CONTENT_METADATA_CIPHERTEXT_BYTES: usize =
    CONTENT_METADATA_PLAINTEXT_BYTES + PAYLOAD_AEAD_TAG_BYTES;
pub const CONTENT_PROVIDER_HINTS: usize = 8;
pub const CONTENT_PROVIDER_CLAIM_TTL_MS: u64 = 24 * 60 * 60_000;
pub const CONTENT_PROVIDER_CLAIM_REFRESH_MS: u64 = 6 * 60 * 60_000;
pub const STREAM_CONTROL_BODY_BYTES: usize = 8_192;
pub const STREAM_RESUME_CAPABILITY_BODY_BYTES: usize = 2_048;
pub const STREAM_SESSION_HELLO_BODY_BYTES: usize = 1_024;
pub const STREAM_SESSION_HELLO_TRANSCRIPT_BODY_BYTES: usize = 2_048;
pub const STREAM_SESSION_TRANSCRIPT_BODY_BYTES: usize = 2_112;
pub const STREAM_SESSION_PROOF_BODY_BYTES: usize = 256;
pub const STREAM_SESSION_CONTROL_BODY_BYTES: usize = 2_048;
pub const STREAM_SESSION_RECORD_PAYLOAD_BYTES: usize = 4_096;
pub const STREAM_SESSION_RECORD_BODY_BYTES: usize = 4_128;
pub const STREAM_SESSION_RESUME_LANES: usize = 2;
pub const STREAM_FEATURE_ID_BYTES: usize = 64;
pub const STREAM_CONTROL_TTL_MS: u64 = 600_000;
pub const STREAM_RESUME_CAPABILITY_TTL_MS: u64 = 600_000;
pub const STREAM_MAX_DURATION_MS: u64 = 1_800_000;
pub const STREAM_MAX_BYTES_PER_LANE: u64 = 1_073_741_824;
pub const STREAM_DATA_FRAME_PAYLOAD_BYTES: usize = 65_536;
pub const STREAM_FEATURE_QUEUE_BYTES: usize = 262_144;
pub const AUDIO_CONTROL_BODY_BYTES: usize = 8_192;
pub const AUDIO_CONTROL_TTL_MS: u64 = 120_000;
pub const AUDIO_MAX_DURATION_MS: u64 = 2 * 60 * 60_000;
pub const AUDIO_CHANNELS: u16 = 1;
pub const AUDIO_SAMPLE_RATE_HZ: u32 = 48_000;
pub const AUDIO_FRAME_DURATION_MS: u16 = 20;
pub const AUDIO_MIN_BITRATE_BPS: u32 = 16_000;
pub const AUDIO_MAX_BITRATE_BPS: u32 = 48_000;
pub const AUDIO_SESSION_BODY_BYTES: usize = 8_192;
pub const AUDIO_RECEIVER_REPORT_INTERVAL_MIN_MS: u16 = 500;
pub const AUDIO_RECEIVER_REPORT_INTERVAL_MAX_MS: u16 = 500;
pub const AUDIO_RECEIVER_REPORT_FRAMES: u16 = 25;
pub const AUDIO_JITTER_BUFFER_FRAMES: u16 = 8;
pub const AUDIO_RECEIVER_REPORT_JITTER_US: u32 = 1_000_000;

pub const ACTIVE_DEVICES: usize = 32;
pub const RECIPIENT_SLOTS: usize = ACTIVE_DEVICES;
pub const CONTENT_KEY_SLOTS: usize = ACTIVE_DEVICES;
pub const GOVERNANCE_HEADS_PARENTS: usize = 32;
pub const ACCOUNT_OPERATION_CAUSAL_REFS: usize = 32;
pub const ROOM_MEMBERSHIP_FRONTIER_TIPS: usize = 64;
pub const ROOM_MEMBERSHIP_ACCOUNT_TIPS: usize = 1_024;
pub const ROOM_MEMBERSHIP_CANONICAL_TIP_BYTES: usize = 256 * 1_024;
pub const TRUSTED_SOURCE_HEADS: usize = 100_000;
pub const CONTACT_VIEWS: usize = 10_000;
pub const ACTIVITY_VIEWS: usize = 1_000;
pub const ROOM_MEMBERSHIP_VIEWS: usize = 1_024;
pub const ENDPOINT_DIRECT_ADDRESSES: usize = 8;
pub const RELAY_URLS: usize = 4;
pub const SYNC_OFFER_DOCUMENTS: usize = 256;
pub const DOCUMENT_SYNC_HEADS: usize = 1_024;
pub const BATCH_OPERATIONS_CHANGES: usize = 512;
pub const GENERIC_COLLECTION_ITEMS: usize = 512;
pub const RELATIONSHIP_CAUSAL_PARENTS: usize = 32;
pub const RELATIONSHIP_LANE_EVENTS: usize = 64;
pub const RELATIONSHIP_LANE_MAP_HEADS: usize = 10_000;
pub const SPARSE_MERKLE_SIBLINGS: usize = 256;
pub const RELATIONSHIP_FREEZE_OPENINGS: usize = 3;
pub const RELATIONSHIP_DOCUMENT_RECORDS: usize = 67;
pub const RELATIONSHIP_STAGING_GOVERNANCE: usize = 512;
pub const RELATIONSHIP_LANE_OVERFLOW_EVENTS: usize = 65;
pub const RELATIONSHIP_SELECTOR_OVERFLOW_SELECTORS: usize = 33;
pub const TRUSTED_RELATIONSHIP_LANE_HEADS: usize = 32_768;
pub const RELATIONSHIP_CONTACT_VIEWS: usize = 512;
pub const ACCOUNT_DOCUMENT_FRONTIERS_: usize = 1_024;
pub const ACCOUNT_PEER_GOVERNANCE_FRONTIERS_: usize = 512;
pub const DISPLAY_NAME_BYTES: usize = 128;
pub const ABOUT_STATUS_BYTES: usize = 4_096;
pub const SMALL_AVATAR_BYTES: usize = 65_536;
pub const MANIFEST_PROOF_BYTES: usize = 65_536;
pub const MANIFEST_PROOF_OPERATIONS: usize = 512;
pub const MANIFEST_AUTHORITY_CARRIER_BODY_BYTES: usize = MANIFEST_PROOF_BYTES + 16 * 1024;
pub const ARTIFACT_AUTHORITY_EVIDENCE_SLOTS: usize = 2;
pub const ARTIFACT_AUTHORITY_COMBINED_OPERATIONS: usize = 200_000;
pub const ARTIFACT_AUTHORITY_COMBINED_CLOSURE_BYTES: usize = 128 * 1024 * 1024;
pub const ARTIFACT_AUTHORITY_CARRIER_BODY_BYTES: usize = 262_144;
pub const ARTIFACT_AUTHORITY_PAGE_OPERATIONS: usize = 512;
pub const ARTIFACT_AUTHORITY_PAGE_BODY_BYTES: usize = 262_000;
pub const ARTIFACT_AUTHORITY_SESSION_BYTES: usize = 256 * 1024 * 1024;
pub const MAILBOX_SUBMIT_BODY_BYTES: usize = 262_144;
pub const MAILBOX_FETCH_ITEM_BODY_BYTES: usize = 262_144;
pub const MAILBOX_RESOLVE_REQUEST_BODY_BYTES: usize = 64;
pub const MAILBOX_RECORD_BODY_BYTES: usize = 262_167;
pub const MAILBOX_COMMAND_BODY_BYTES: usize = 262_173;
pub const CONTROL_PAYLOAD_BYTES: usize = 262_096;
pub const DEVICE_SYNC_RECORD_PAYLOAD_BYTES: usize = 262_000;
pub const AUTOMERGE_SYNC_MESSAGE_BYTES: usize = 261_900;
pub const CONTENT_TYPE_ASCII_BYTES: usize = 127;
pub const DIRECT_ADDRESS_STRING_BYTES: usize = 256;
pub const RELAY_URL_BYTES: usize = 512;
pub const ERROR_DETAIL_BYTES: usize = 1_024;
pub const PAIRING_DIRECT_ADDRESSES: usize = 1;
pub const PAIRING_RELAY_URLS: usize = 1;
pub const PAIRING_SESSION_OFFER_BYTES: usize = 992;
pub const PAIRING_QR_PAYLOAD_BYTES: usize = 1_024;
pub const PAIRING_APPROVER_CHALLENGE_BYTES: usize = MANIFEST_PROOF_BYTES + 4_608;
pub const PAIRING_PRE_AUTHORIZATION_TRANSCRIPT_BYTES: usize =
    PAIRING_SESSION_OFFER_BYTES + PAIRING_APPROVER_CHALLENGE_BYTES + 16;
pub const PAIRING_CONFIRMATION_BYTES: usize = 96;
pub const PAIRING_COMPLETION_BYTES: usize = 64;
pub const PAIRING_AUTHORIZATION_REQUEST_BYTES: usize = 64;
pub const PAIRING_AUTHORIZATION_PROPOSAL_BYTES: usize = 8_192;
pub const PAIRING_BOOTSTRAP_BUNDLE_BYTES: usize = 196_608;
pub const PAIRING_BOOTSTRAP_CIPHERTEXT_BYTES: usize = PAIRING_BOOTSTRAP_BUNDLE_BYTES + 16;
pub const PAIRING_BOOTSTRAP_ENVELOPE_BYTES: usize = 197_000;
pub const PAIRING_BOOTSTRAP_CONFIRMATION_BYTES: usize = 192;
pub const PAIRING_BOOTSTRAP_GOVERNANCE_PAGE_RECORDS: usize = 512;
pub const PAIRING_BOOTSTRAP_CATALOG_PAGE_RECORDS: usize = 256;
pub const PAIRING_RECOVERY_CIPHERTEXT_BYTES: usize = 196_624;
pub const PAIRING_RECOVERY_REQUEST_UNSIGNED_BYTES: usize = 75_000;
pub const PAIRING_RECOVERY_REQUEST_BYTES: usize = 75_128;
pub const PAIRING_RECOVERY_BOOTSTRAP_METADATA_BYTES: usize = 512;
pub const PAIRING_RECOVERY_BOOTSTRAP_UNSIGNED_BYTES: usize = 197_192;
pub const PAIRING_RECOVERY_BOOTSTRAP_BYTES: usize = 197_256;
pub const PAIRING_RECOVERY_INSTALLED_UNSIGNED_BYTES: usize = 512;
pub const PAIRING_RECOVERY_INSTALLED_BYTES: usize = 640;
pub const PAIRING_QR_ZBASE32_CHARS: usize = 1_639;
pub const PAIRING_QR_VISIBLE_CHARS: usize = 1_647;

pub const ALLOWED_CLOCK_SKEW_MS: u64 = 300_000;
pub const DEFAULT_MAILBOX_COPY_TTL_MS: u64 = 604_800_000;
pub const PAIRING_SESSION_CONTROL_TTL_MS: u64 = 300_000;
// Applies only after an authenticated authorization proposal durably stages identity;
// does not extend QR or initial unauthenticated pairing acceptance.
pub const PAIRING_AUTHORIZED_BOOTSTRAP_WAIT_TTL_MS: u64 = 600_000;
pub const RETRY_INITIAL_DELAY_MS: u64 = 1_000;
pub const RETRY_MAXIMUM_DELAY_MS: u64 = 300_000;
pub const RETRY_MULTIPLIER: u32 = 2;
pub const RETRY_JITTER_PERCENT: u8 = 20;
pub const MAILBOX_QUEUED_ITEMS_PER_ACCOUNT: usize = 256;
pub const MAILBOX_QUEUED_CIPHERTEXT_BYTES_PER_ACCOUNT: u64 = 67_108_864;
pub const SYNC_SESSION_TRANSFERRED_BYTES: u64 = 16_777_216;
pub const SYNC_SESSION_OPERATIONS_CHANGES: usize = 10_000;
pub const SYNC_SESSION_DURATION_MS: u64 = 60_000;

pub const FRIEND_CODE_BINARY_BYTES: usize = 19;
pub const FRIEND_CODE_SECRET_BYTES: usize = 16;
pub const FRIEND_CODE_CHECKSUM_BYTES: usize = 2;
pub const FRIEND_CODE_ZBASE32_CHARS: usize = 31;
pub const FRIEND_CODE_VISIBLE_CHARS: usize = 43;

/// Maximum canonical body size accepted for a registered message type.
#[must_use]
pub const fn max_body_bytes(message_type: MessageType) -> usize {
    match message_type {
        MessageType::RootGovernance | MessageType::DeviceOperation => {
            GOVERNANCE_SIGNED_OP_BODY_BYTES
        }
        MessageType::DeviceManifest => DEVICE_MANIFEST_BODY_BYTES,
        MessageType::HubCard => HUB_CARD_NETWORK_BODY_BYTES,
        MessageType::FriendRequest => FRIEND_REQUEST_BODY_BYTES,
        MessageType::Packet => PACKET_BODY_BYTES,
        MessageType::Receipt => RECEIPT_CARRIER_BODY_BYTES,
        MessageType::DeviceCatalog => crate::device_catalog::MAX_DEVICE_CATALOG_WIRE_BODY_BYTES,
        MessageType::PeerGovernance => {
            crate::peer_governance_exchange::MAX_PEER_GOVERNANCE_WIRE_BODY_BYTES
        }
        MessageType::ManifestRefresh => MANIFEST_REFRESH_BODY_BYTES,
        MessageType::MailboxResolverGovernance | MessageType::ManifestAuthority => {
            MANIFEST_REFRESH_BODY_BYTES
        }
        MessageType::ArtifactAuthority => ARTIFACT_AUTHORITY_PAGE_BODY_BYTES,
        MessageType::Room => ROOM_CONTROL_BODY_BYTES,
        MessageType::RoomSession => ROOM_SESSION_HELLO_BYTES,
        MessageType::RoomLive => ROOM_LIVE_BODY_BYTES,
        MessageType::RoomSync => ROOM_SYNC_BODY_BYTES,
        MessageType::RoomBootstrap => ROOM_BOOTSTRAP_BODY_BYTES,
        MessageType::Content => CONTENT_CONTROL_BODY_BYTES,
        MessageType::ByteStream => STREAM_SESSION_RECORD_BODY_BYTES,
        MessageType::LiveAudio => AUDIO_SESSION_BODY_BYTES,
        MessageType::FriendDecision => FRIEND_DECISION_BODY_BYTES,
        MessageType::MailboxCommand => MAILBOX_COMMAND_BODY_BYTES,
        MessageType::DeviceRoute => DEVICE_ROUTE_ENVELOPE_BODY_BYTES,
        MessageType::DeviceSync | MessageType::Pairing => DEVICE_SYNC_CONTROL_BODY_BYTES,
        MessageType::AccountRecovery => crate::recovery::ACCOUNT_RECOVERY_BODY_BYTES,
        MessageType::RoomSiblingSession => ROOM_SESSION_HELLO_BYTES,
        MessageType::RoomSiblingBootstrap => ROOM_BOOTSTRAP_BODY_BYTES,
        MessageType::RoomJoin => ROOM_JOIN_CONTROL_BYTES,
        MessageType::RoomTerminalGovernance => ROOM_TERMINAL_GOVERNANCE_ACCEPTANCE_RECEIPT_BYTES,
        MessageType::SpaceBlobPreflight => SPACE_BLOB_PREFLIGHT_HELLO_BYTES,
        MessageType::RoomScoped => ROOM_SCOPED_SESSION_FRAME_BYTES,
    }
}
