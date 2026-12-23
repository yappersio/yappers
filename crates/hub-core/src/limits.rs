//! Frozen numeric limits for explicit wire protocol profiles.

use crate::message::MessageType;

pub const HEADER_BYTES: usize = 16;
pub const ABSOLUTE_FRAME_BODY_BYTES: usize = 1_048_576;
/// P-FORWARD-COMPAT D9: the format this build reads. It rises when a build learns a kind or a
/// field an older one parked as unknown, so the parked rows run again once at startup.
pub const FORMAT_LEVEL: u32 = 1;
/// The most fields one extension region holds, known and unknown together.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MAX_EXTENSION_ENTRIES: usize = 32;
/// The extension region cap of a governance action, an account operation, a writer action and a
/// DM history entry payload, its length prefix included. Like every body bound it may be
/// lowered but never raised after v1; a field that does not fit needs a new kind.
pub const SMALL_EXTENSION_BYTES: usize = 256;
/// The device manifest's extension region cap: room for a commitment to, or a
/// small set of, additional device keys.
pub const MANIFEST_EXTENSION_BYTES: usize = 4_096;
/// The extension region cap of a profile body.
pub const PROFILE_EXTENSION_BYTES: usize = 512;
/// Every live relationship plus the owner.
///
/// bound: live -- follows the live relationships; freed when a contact is removed.
pub const MAX_VISIBLE_PROFILE_ACCOUNTS: usize = MAX_RELATIONSHIP_PEERS + 1;
/// The extension region cap of a session frame and a DM content body.
pub const FRAME_EXTENSION_BYTES: usize = 1_024;
/// The extension region cap of a Space or group message payload
/// (`crate::channel_message_payload::ChannelMessagePayload`), its length prefix included: the
/// body most likely to gain optional fields, so it gets the largest region of any body. Bot
/// embeds and components ride in it too; a full message body still fits one channel object.
pub const CHANNEL_MESSAGE_EXTENSION_BYTES: usize = 10_240;
pub const PACKET_BODY_BYTES: usize = 1_048_576;
pub const FRIEND_REQUEST_BODY_BYTES: usize = 3_738;
/// Entries in one DM history page (P-MULTI-DEVICE-DM, D2).
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const DM_HISTORY_PAGE_ENTRIES: usize = 64;
/// One DM history page's encoded bound: a whole frame body.
pub const DM_HISTORY_PAGE_BODY_BYTES: usize = ABSOLUTE_FRAME_BODY_BYTES;
/// V1 byte + 16-byte log id + maximum u64 varint + the extension region.
pub const DM_HISTORY_HELLO_BODY_BYTES: usize = 27 + FRAME_EXTENSION_BYTES;
/// #182: one explicit DM-history request body: V1 (3) + request id (16) + days (5) + the
/// extension region.
pub const DM_HISTORY_SHARE_REQUEST_BYTES: usize = 3 + 16 + 5 + SMALL_EXTENSION_BYTES;
/// #182: the unsigned grant body: V1 (3) + grant id (16) + two account ids (32 each) + two
/// device ids ([`crate::ids::DeviceId::BYTE_LEN`] each) + two generations (5 each) + four u64
/// times (10 each) + the extension region.
pub const DM_HISTORY_SHARE_GRANT_UNSIGNED_BYTES: usize =
    3 + 16 + 2 * 32 + 2 * crate::ids::DeviceId::BYTE_LEN + 2 * 5 + 4 * 10 + SMALL_EXTENSION_BYTES;
/// #182: the signed grant: V1 (3) + the device signature (64) + the unsigned body.
pub const DM_HISTORY_SHARE_GRANT_BYTES: usize = 3 + 64 + DM_HISTORY_SHARE_GRANT_UNSIGNED_BYTES;
/// #182: the grant packet body: V1 (3) + the signed grant + the estimate (5) + the extension
/// region.
pub const DM_HISTORY_SHARE_GRANT_PACKET_BYTES: usize =
    3 + DM_HISTORY_SHARE_GRANT_BYTES + 5 + SMALL_EXTENSION_BYTES;
/// #182: one share payload's bound. The frame's own fields and its extension region stay
/// under the difference from [`ABSOLUTE_FRAME_BODY_BYTES`].
pub const DM_HISTORY_SHARE_PAYLOAD_BYTES: usize = ABSOLUTE_FRAME_BODY_BYTES - 2_048;
/// #182: one DM-history-share frame body is one whole frame body.
pub const DM_HISTORY_SHARE_FRAME_BYTES: usize = ABSOLUTE_FRAME_BODY_BYTES;
/// #182: the HELLO payload: V1 (3) + the signed grant + the extension region.
pub const DM_HISTORY_SHARE_HELLO_BYTES: usize =
    3 + DM_HISTORY_SHARE_GRANT_BYTES + SMALL_EXTENSION_BYTES;
/// #182: the WANT payload: the optional cursor (1 + [`DM_HISTORY_SHARE_CURSOR_BYTES`]) + the entry count (3) + the extension
/// region.
pub const DM_HISTORY_SHARE_WANT_BYTES: usize =
    1 + DM_HISTORY_SHARE_CURSOR_BYTES + 3 + SMALL_EXTENSION_BYTES;
/// #182: the PAGE payload: up to 64 entries and the frame's bounded payload.
pub const DM_HISTORY_SHARE_PAGE_BYTES: usize = DM_HISTORY_SHARE_PAYLOAD_BYTES;
/// #182: the CLOSE payload: the close code (3) + the extension region.
pub const DM_HISTORY_SHARE_CLOSE_BYTES: usize = 3 + SMALL_EXTENSION_BYTES;
/// #182: one cursor: a creation time and an archive sequence, each a `u64` encoded as a varint
/// of up to 10 bytes, then the optional app position (Yapps lane 2): its tag (1), the
/// instance (16) and a serial varint (10).
pub const DM_HISTORY_SHARE_CURSOR_BYTES: usize = 10 + 10 + 1 + 16 + 10;
/// #182: a SHARE_DECISION entry payload: the request id (16) + the decision (3) + the time (10)
/// + the extension region.
pub const DM_HISTORY_SHARE_DECISION_BYTES: usize = 16 + 3 + 10 + SMALL_EXTENSION_BYTES;
/// #182: one grant lives seven days from its issue time.
pub const DM_HISTORY_SHARE_GRANT_LIFETIME_MS: u64 = 7 * 24 * 60 * 60 * 1_000;
/// V1 byte + 16-byte log id + maximum u64 varint + one-byte entry count (at most 64) + the
/// extension region.
pub const DM_HISTORY_WANT_BODY_BYTES: usize = 28 + FRAME_EXTENSION_BYTES;
/// V1 byte + four fixed 32-byte selectors + maximum u64 varint.
pub const FRIEND_REQUEST_ATTEMPT_BODY_BYTES: usize = 139 + SMALL_EXTENSION_BYTES;
pub const FRIEND_REQUEST_CONTROL_UNSIGNED_BYTES: usize = 293 + 2 * SMALL_EXTENSION_BYTES;
pub const FRIEND_REQUEST_CONTROL_SIGNED_BYTES: usize = 358 + 2 * SMALL_EXTENSION_BYTES + 1;
pub const ROOM_TARGET_JOIN_REQUEST_UNSIGNED_BYTES: usize =
    208 + crate::limits::SMALL_EXTENSION_BYTES;
pub const ROOM_TARGET_JOIN_REQUEST_SIGNED_BYTES: usize =
    273 + crate::limits::SMALL_EXTENSION_BYTES + 1;
pub const ROOM_TARGET_JOIN_REQUEST_CLOCK_SKEW_MS: u64 = 120_000;
pub const ROOM_TARGET_INVITE_BODY_BYTES: usize = 75;
/// V1 byte + two fixed 32-byte selectors + the complete inline signed join request.
pub const ROOM_TARGET_INVITE_ACCEPTANCE_BODY_BYTES: usize = 338;
pub const ROOM_TARGET_INVITE_CANCELLATION_BODY_BYTES: usize = 33;
pub const ROOM_SCOPED_MESSAGE_ID_BODY_BYTES: usize = 129;
pub const CHANNEL_OBJECT_IDENTITY_BYTES: usize = 366;
pub const CHANNEL_OBJECT_COMMITMENT_BYTES: usize = 446;
/// Exact maximum inline plaintext one encrypted channel object may carry:
/// G10 keeps channel-object ciphertext transport inline-only (ADR 0055 owner
/// decision item 10, raised to 32 KiB before the protocol freeze so a
/// message of 16,000 text bytes, eight attachments, a reply and its full
/// extension region fits, see
/// `crate::channel_message_payload::CHANNEL_MESSAGE_BODY_BYTES`);
/// blob-carried channel objects are post-MVP. This is the single home for
/// that ceiling:
/// `hub-crypto`'s own `MAX_CHANNEL_OBJECT_PLAINTEXT_BYTES` and `hub-store`'s
/// own `MAX_CHANNEL_OBJECT_CIPHERTEXT_BYTES` both point back here instead of
/// each restating it (or the arithmetic built on it) a second time, and
/// `ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES` below is derived from it --
/// so anything the crypto layer will encrypt and the store will hold, the
/// wire can always carry.
pub const CHANNEL_OBJECT_PLAINTEXT_BYTES: usize = 32 * 1_024;
/// V1 byte + four fixed 32-byte selectors + two maximum u32 varints + 32-byte nonce +
/// optional 32-byte previous epoch id + 32-byte key commitment (deep red-team
/// finding 4: the id commits to the epoch it replaces and to its key).
pub const CHANNEL_KEY_EPOCH_ID_BODY_BYTES: usize = 236;
/// V1 byte + channel key epoch id body + reason byte (ADR 0055 plan slice S46a).
pub const CHANNEL_KEY_EPOCH_ANNOUNCEMENT_ACTION_BYTES: usize = 238;
/// Bounded audience-root context and channel binding extension region: the
/// room its control carrier leaves after the announcement's own bytes.
pub const CHANNEL_KEY_EPOCH_EXTENSION_BYTES: usize =
    ROOM_SCOPED_CONTROL_BODY_BYTES - CHANNEL_KEY_EPOCH_ANNOUNCEMENT_ACTION_BYTES;
const _: () = assert!(
    CHANNEL_KEY_EPOCH_ANNOUNCEMENT_ACTION_BYTES + CHANNEL_KEY_EPOCH_EXTENSION_BYTES
        <= ROOM_SCOPED_CONTROL_BODY_BYTES,
    "a channel key epoch announcement must fit its control carrier"
);
/// Decision: a targeted Space invite lives thirty days.
pub const ROOM_TARGET_INVITE_DEFAULT_LIFETIME_MS: u64 = 30 * 24 * 60 * 60 * 1_000;
pub const FRIEND_REQUEST_REJECTION_COOLDOWN_MS: u64 = 24 * 60 * 60 * 1_000;
pub const MEDIA_ADMISSION_LEASE_UNSIGNED_BYTES: usize = 254 + crate::limits::SMALL_EXTENSION_BYTES;
pub const MEDIA_ADMISSION_LEASE_SIGNED_BYTES: usize =
    319 + crate::limits::SMALL_EXTENSION_BYTES + 1;
pub const MEDIA_ADMISSION_LEASE_LIFETIME_MS: u64 = 60_000;
pub const MEDIA_ADMISSION_LEASE_RENEW_AFTER_MS: u64 = 30_000;
/// Signed selectors for one live-audio media-frame key grant (ADR 0055 3.7).
pub const MEDIA_KEY_GRANT_AAD_BYTES: usize = 286;
/// Selectors plus HPKE encapsulation and wrapped 32-byte key.
pub const MEDIA_KEY_GRANT_UNSIGNED_BYTES: usize = 367 + crate::limits::SMALL_EXTENSION_BYTES;
/// Unsigned envelope plus the device signature.
pub const MEDIA_KEY_GRANT_SIGNED_BYTES: usize = 432 + crate::limits::SMALL_EXTENSION_BYTES + 1;
/// Short lease: one key-rotation epoch (60 s) plus clock-skew/delivery slack.
pub const MEDIA_KEY_GRANT_LIFETIME_MS: u64 = 90_000;
/// Associated data authenticated with every encrypted live-audio media frame.
pub const MEDIA_FRAME_AAD_BYTES: usize = 163;
/// Sliding replay window width, in frames, per accepted media-frame key.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MEDIA_FRAME_REPLAY_WINDOW_FRAMES: usize = 256;
/// Ceiling for one encrypted live-audio media frame's ciphertext: the inner
/// `hub_audio` `MediaDatagram` wire encoding (48-byte header plus up to 1000
/// bytes of Opus payload) plus the 16-byte XChaCha20-Poly1305 tag.
pub const ENCRYPTED_MEDIA_FRAME_CIPHERTEXT_BYTES: usize = 1_064;
/// Ceiling for one length-delimited DM call signal body this build skips.
pub const CALL_SIGNAL_BODY_BYTES: usize = 1_024;
// Sealed friend decisions use the ordinary packet body ceiling.
pub const FRIEND_DECISION_BODY_BYTES: usize = 524_288;
pub const DEVICE_MANIFEST_BODY_BYTES: usize = 262_144;
pub const DEVICE_SYNC_CONTROL_BODY_BYTES: usize = 262_144 + 3 * FRAME_EXTENSION_BYTES;
pub const DEVICE_ROUTE_UNSIGNED_BODY_BYTES: usize = 8_192;
pub const DEVICE_ROUTE_ENVELOPE_VERSION_BYTES: usize = 1;
pub const DEVICE_ROUTE_ENVELOPE_SIGNATURE_BYTES: usize = 64;
pub const DEVICE_ROUTE_ENVELOPE_BODY_BYTES: usize = DEVICE_ROUTE_UNSIGNED_BODY_BYTES
    + DEVICE_ROUTE_ENVELOPE_VERSION_BYTES
    + DEVICE_ROUTE_ENVELOPE_SIGNATURE_BYTES;
pub const GOVERNANCE_SIGNED_OP_BODY_BYTES: usize = 131_072;
/// Bound class: reachability ceiling (never-brick L6). The most operations one account's root
/// governance may hold before a reader refuses it. Governance grows only with the account's own
/// device lifecycle (an authorization, its activation, a removal: about three operations per
/// pairing), and between two pairings an account can only remove its at most
/// [`ACTIVE_DEVICES`] devices. One million operations is about 333,000 pairings: nine a day for
/// a century, far past any real account. Nothing frees it and nothing needs to; below it a
/// reader verifies the whole closure at linear cost. Readers of the user's own governance and of
/// peers' share it, so no device refuses what another device accepts.
///
/// bound: history-pending:gov-checkpoint -- L6: root governance grows with every device add,
/// revoke and rotation for life; a ceiling far past real use only postpones the wall. The
/// governance checkpoint lane removes it.
pub const GOVERNANCE_OPERATIONS_CEILING: usize = 1_000_000;
/// Bound class: reachability ceiling, the byte companion of
/// [`GOVERNANCE_OPERATIONS_CEILING`]: 512 bytes for each of its operations. A real operation is
/// a few hundred bytes (an authorization about 450, a removal about 300).
///
/// bound: history-pending:gov-checkpoint -- L6: root governance grows with every device add,
/// revoke and rotation for life; a ceiling far past real use only postpones the wall. The
/// governance checkpoint lane removes it.
pub const GOVERNANCE_BYTES_CEILING: usize = 512 * GOVERNANCE_OPERATIONS_CEILING;
pub const HUB_CARD_NETWORK_BODY_BYTES: usize = 131_072;
pub const RECEIPT_BODY_BYTES: usize = 16_384;
pub const RECEIPT_CARRIER_BODY_BYTES: usize = 131_072;
pub const QR_HUB_CARD_PAYLOAD_BYTES: usize = 2_048;
pub const INLINE_PLAINTEXT_PAYLOAD_BYTES: usize = 262_144;
pub const PAYLOAD_CIPHERTEXT_BYTES: usize = 262_160;
pub const PAYLOAD_AEAD_TAG_BYTES: usize = 16;
/// A maximal account operation payload: version (1), kind (a `u16` varint, 3: the registry is
/// open), 32 causal parents (1 + 32 * 32), the body (a three-byte length and
/// `ACCOUNT_OPERATION_BODY_BYTES`) and the payload's own extension region
/// (`SMALL_EXTENSION_BYTES`) = 50,440. The domain payload of a signed operation
/// (`DomainOperationPayload`) holds one.
pub const SIGNED_OP_DOMAIN_PAYLOAD_BYTES: usize = 1
    + 3
    + 1
    + ACCOUNT_OPERATION_CAUSAL_REFS * 32
    + 3
    + ACCOUNT_OPERATION_BODY_BYTES
    + SMALL_EXTENSION_BYTES;
/// The account operation body budget, 48 KiB. The largest body is a full `SiblingWakeState`,
/// 41,734 bytes: version and flag (2), 512 wake channels (2 + 512 * 65), 256 muted Spaces
/// (2 + 256 * 32) and its extension region (256). The next are an `AccountCheckpoint` (20,558),
/// `SiblingWakeReads` (13,827) and a maximal `ProfileSet` (9,918). 7,418 bytes stay free.
pub const ACCOUNT_OPERATION_BODY_BYTES: usize = 49_152;
/// The governance action payload budget, raised before the freeze to leave room for a
/// commitment to, or a small set of, additional device keys. The largest current payload is a
/// `DeviceAuthorizedPayload`, 422 bytes: version (1), device id (32), generation (5), four keys
/// and ids (4 * 32) and its extension region (256); a `DeviceRevokedWithLanesPayload` is 402
/// and a `DeviceActivatedPayload` 390. The action's own region cap is now 2,048.
///
/// Every action except a governance checkpoint part is held to this budget, an unknown
/// ignorable one included; a checkpoint part has its own,
/// [`GOVERNANCE_CHECKPOINT_PART_BYTES`].
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const GOVERNANCE_ACTION_PAYLOAD_BYTES: usize = 8_192;
/// The payload budget of one `GovernanceCheckpointPayload` part, the only governance action
/// larger than [`GOVERNANCE_ACTION_PAYLOAD_BYTES`]: about 430 bytes per device generation, so
/// one part holds about 290 generations, leaving 4 KiB of the signed body for the envelope. A
/// larger table is split into a chain of parts, so this bounds one operation only.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const GOVERNANCE_CHECKPOINT_PART_BYTES: usize = GOVERNANCE_SIGNED_OP_BODY_BYTES - 4_096;
/// The most devices one governance checkpoint names; the action payload budget binds first.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const GOVERNANCE_CHECKPOINT_DEVICES: usize = 4_096;
/// The most generations of one device a governance checkpoint names; the action payload budget
/// binds first.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const GOVERNANCE_CHECKPOINT_GENERATIONS: usize = 4_096;
/// The most removals of one device generation a governance checkpoint names.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const GOVERNANCE_CHECKPOINT_FREEZES: usize = 256;
/// The private relationship policy budget. The largest is a `PrivateRelationshipPolicyPayload`,
/// 2,824 bytes: version (1), kind (3), 32 operation and 32 relationship parents (1 + 32 * 32
/// each), its policy body (2 + `PRIVATE_RELATIONSHIP_POLICY_BODY_BYTES`) and its extension
/// region (256). The lane and selector overflow witnesses are 2,183 and 1,287.
pub const RELATIONSHIP_POLICY_PAYLOAD_BYTES: usize = 4_096;
/// The stored relationship-lane body budget. The largest is a lane's event-set hash body,
/// 4,199 bytes: version (1), three ids (3 * 32), generation (5) and 64 entries (1 + 64 * 64);
/// a stored lane reduction is at most 2,252.
pub const RELATIONSHIP_STORE_BODY_BYTES: usize = 8_192;
pub const PROFILE_SMALL_AVATAR_BYTES: usize = 55_138;
/// Test round 1, T9: the most pixels a small profile photo may have a side
/// (`crate::profile_avatar`).
///
/// bound: object -- the size of one item; nothing accumulates.
pub const PROFILE_SMALL_AVATAR_MAX_DIMENSION: u32 = 512;
/// Exact maximum canonical `ProfileCard`: version (1), signature (64), then its unsigned body:
/// version (1), account and manifest ids (32 each), manifest generation (u32 varint, 5),
/// signer device id (32), its generation (5) and public key (32), profile revision (a u64 varint
/// of at most `MAX_JS_SAFE_INTEGER`, 8), display name (2 + 128), about and status
/// (1 + 2 + 4,096 each), issue time (10) and its extension region (`PROFILE_EXTENSION_BYTES`) =
/// 8,550 + 512 = 9,062. The unsigned body alone is 65 bytes less.
pub const PROFILE_CARD_BYTES: usize = 1
    + 64
    + 1
    + 32
    + 32
    + 5
    + 32
    + 5
    + 32
    + 8
    + (2 + DISPLAY_NAME_BYTES)
    + 2 * (1 + 2 + ABOUT_STATUS_BYTES)
    + 10
    + PROFILE_EXTENSION_BYTES;
/// C25: the longest built-in backdrop key a profile's banner may name
/// (`crate::domain::ProfileBannerKey`).
pub const PROFILE_BANNER_KEY_BYTES: usize = 40;
/// Device-local only. Sized so a full [`MAX_RELATIONSHIP_PEERS`] friend list (about 1.3 KiB a
/// friend with two devices a side, 2.3 KiB with twelve lane heads) fits: the count binds, never
/// the bytes.
///
/// bound: history-pending:unowned -- L10/L8: lane heads are live now (frozen lanes pruned, ADR
/// 0065), but the snapshot still carries every source selector (L8: removed device generations
/// are never retired from the source log; overlaps the governance checkpoint).
pub const ACCOUNT_VIEW_SNAPSHOT_BYTES: usize = 64 * 1024 * 1024;
pub const PEAK_FRAME_HEAP_BYTES: usize = 3_145_728;
pub const RELATIONSHIP_EVENT_BODY_BYTES: usize = 512;
pub const SIGNED_RELATIONSHIP_EVENT_BYTES: usize = 2_048 + SMALL_EXTENSION_BYTES + 1;
pub const RELATIONSHIP_LANE_PROOF_BYTES: usize = 98_304;
pub const SPARSE_MERKLE_OPENING_BYTES: usize = 20_480;
pub const RELATIONSHIP_FREEZE_OPENING_BYTES: usize = 21_504;
pub const FROZEN_RELATIONSHIP_LANE_PROOF_BYTES: usize = 196_608;
pub const RELATIONSHIP_LANE_PROOF_CARRIER_BYTES: usize = 196_608;
pub const RELATIONSHIP_DOCUMENT_RECORD_BYTES: usize = 9_728;
pub const RELATIONSHIP_STAGING_BYTES: usize = 524_288;
pub const PRIVATE_RELATIONSHIP_POLICY_BODY_BYTES: usize = 512;
/// L11: the incarnations one RETIRE names, so its list fits the 256-byte extension region
/// (1 + 6 * 32 bytes plus framing). A pair holding more ended incarnations retires them in more
/// than one RETIRE.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const RELATIONSHIP_RETIRED_INCARNATIONS: usize = 6;
pub const TRUSTED_RELATIONSHIP_LANE_HEAD_BYTES: usize = 256;
pub const RELATIONSHIP_EVENT_PROVENANCE_BYTES: usize = 2_048;
pub const CONTACT_VIEW_BYTES: usize = 4_096;
pub const DOCUMENT_DESCRIPTOR_BYTES: usize = 1_024;
/// bound: history-pending:unowned -- L18: the frontier carries every source selector (L8) and the
/// retired peers' documents (L11); no lane owns it yet.
pub const ACCOUNT_EVIDENCE_FRONTIER_BYTES: usize = 32 * 1024 * 1024;
/// bound: history-pending:unowned -- L18: the frontier carries every source selector (L8) and the
/// retired peers' documents (L11); no lane owns it yet.
pub const ACCOUNT_VIEW_CHECKPOINT_BYTES: usize = 128 * 1024 * 1024;

pub const DEVICE_CATALOG_BODY_BYTES: usize = 262_144;
pub const PEER_GOVERNANCE_BODY_BYTES: usize = 262_144;
pub const MANIFEST_REFRESH_BODY_BYTES: usize = 262_144;
pub const ROOM_CONTROL_BODY_BYTES: usize = 262_144;
pub const ROOM_NAME_BYTES: usize = 128;
pub const ROOM_OPERATION_BODY_BYTES: usize = 65_536;
pub const SIGNED_ROOM_OPERATION_BYTES: usize = 67_584;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_OPERATION_CAUSAL_PARENTS: usize = 32;
pub const ROOM_SCOPE_BODY_BYTES: usize = 160;
pub const ROOM_SCOPE_GENERATION_BODY_BYTES: usize = 80;
pub const ROOM_SCOPED_WRITER_LANE_BODY_BYTES: usize = 192;
/// Space scope (at most 39) + option tag (1) + channel scope (at most 71) +
/// grant reference (at most 36) = 147, rounded up.
pub const ROOM_SCOPED_AUTHORITY_BYTES: usize = 160;
pub const ROOM_SCOPED_CONTROL_BODY_BYTES: usize = 8 * 1024;
/// bound: object -- the bans one unban record names; chained unbans lift any number (SP-4).
pub const ROOM_SCOPED_OBSERVED_BANS: usize = 128;
/// Exact maximum canonical `OBSERVED_UNBAN` body: V1 byte + 32-byte subject +
/// two-byte Postcard varint length prefix (`ROOM_SCOPED_OBSERVED_BANS`, 128,
/// is the first count that needs a second varint byte) + that many 32-byte
/// ban ids = 1 + 32 + 2 + 128 * 32 = 4,131.
pub const ROOM_OBSERVED_UNBAN_ACTION_BYTES: usize = 1 + 32 + 2 + ROOM_SCOPED_OBSERVED_BANS * 32;
/// P-SPACE-AUTHZ: the most heads each part of an operation's anchor names,
/// the newest when its author holds more.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_SCOPED_ANCHOR_HEADS: usize = 4;
/// Exact maximum canonical `RoomScopedAnchor`: for each of its two parts a
/// one-byte Postcard varint length prefix and up to
/// `ROOM_SCOPED_ANCHOR_HEADS` 32-byte operation ids = 2 * (1 + 4 * 32) = 258.
pub const ROOM_SCOPED_ANCHOR_BYTES: usize = 2 * (1 + ROOM_SCOPED_ANCHOR_HEADS * 32);
/// The extension region of a governance action's wrapper (P-SPACE-AUTHZ):
/// its anchor in its entry's framing, with room for the small fields a later
/// build adds.
pub const ROOM_SCOPED_CONTROL_EXTENSION_BYTES: usize =
    ROOM_SCOPED_ANCHOR_BYTES + SMALL_EXTENSION_BYTES;
/// The most a canonical `RoomScopedControlAction` encodes to: its own body, the one-byte tag
/// prefix the wrapper adds and its extension region. A governance record is its header plus this
/// action, so the two bounds must leave room for each other inside one operation body (FC-23).
pub const ROOM_SCOPED_CONTROL_ACTION_BYTES: usize =
    ROOM_SCOPED_CONTROL_BODY_BYTES + 8 + ROOM_SCOPED_CONTROL_EXTENSION_BYTES;
/// Exact maximum canonical `ANCHORED` writer-lane action (P-SPACE-AUTHZ): V1
/// byte + one-byte Postcard varint action kind + a maximal anchor = 1 + 1 +
/// 258 = 260.
pub const ROOM_SCOPED_WRITER_ANCHORED_ACTION_BYTES: usize = 1 + 1 + ROOM_SCOPED_ANCHOR_BYTES;
/// Exact maximum canonical `DENIAL` body (ADR 0055 decision 28): V1
/// byte + closed denial kind byte + 32-byte subject + Option tag byte and
/// 32-byte membership incarnation = 1 + 1 + 32 + 33 = 67.
pub const ROOM_SCOPED_DENIAL_ACTION_BYTES: usize = 1 + 1 + 32 + 33;
/// ADR 0062 R3: the chain tops one `DEVICE_PAST_FIXED` names. A sibling authors one fix per
/// removed device and Space, so a removed device's chains past this many in one Space keep
/// nothing (an accepted residual of the ADR).
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_DEVICE_PAST_TOPS: usize = 100;
/// Space red team #2: the most fixes of one removed device's past that have effect, by lowest
/// operation id: 64 records of [`ROOM_DEVICE_PAST_TOPS`] tops each name 6,400 chains, more than a
/// device writes in. A further fix of the same device has no effect anywhere and adds no state.
///
/// bound: live -- per removed device; fixes past it have no effect (SP-22).
pub const ROOM_DEVICE_PAST_FIXES_PER_DEVICE: usize = 64;
/// Never-brick SP-1 (replaces Space red team #3's lifetime count): the most channel creations
/// one author device makes within [`ROOM_CHANNEL_CREATION_WINDOW_MS`] of signed time. A
/// creation with this many of the device's creations signed before it within the window has no
/// effect. Class: rate limit against a
/// creation flood (each channel's first key epoch costs its readers); time frees it. Room for
/// a whole imported template (`hub_app::discord_template::MAX_TEMPLATE_CHANNELS`, 500) at once,
/// and another device of the account has its own. A non-owner device's creations also count in
/// buckets of this size opened by its own Space-chain records (B1.3); GOV-05: only a record that
/// saw another account's record its own previous record had not opens one, so a quiet Space
/// allows one burst per sign of anyone else's activity, not one per hour the device backdates.
///
/// bound: stranger -- a rate per author device per hour of signed time, and a burst per sign of
/// another account's activity; time and others free it (SP-1/CNT-2).
pub const ROOM_CHANNEL_CREATION_BURST: usize = 512;
/// The signed-time window of [`ROOM_CHANNEL_CREATION_BURST`]: one hour.
pub const ROOM_CHANNEL_CREATION_WINDOW_MS: u64 = 3_600_000;
/// Exact maximum canonical `DEVICE_PAST_FIXED` body: the V1 byte, a 32-byte account, a 32-byte
/// device, a maximum u32 varint (5), a one-byte length prefix and that many tops of a 32-byte
/// scope id, a maximum u64 varint (10) and a 32-byte operation id.
pub const ROOM_DEVICE_PAST_FIXED_ACTION_BYTES: usize =
    1 + 32 + 32 + 5 + 1 + ROOM_DEVICE_PAST_TOPS * (32 + 10 + 32);
const _: () = assert!(
    ROOM_DEVICE_PAST_FIXED_ACTION_BYTES + SMALL_EXTENSION_BYTES <= ROOM_SCOPED_CONTROL_BODY_BYTES,
    "a device's past fix must fit the scoped control body budget"
);
const _: () = assert!(
    ROOM_SCOPED_DENIAL_ACTION_BYTES + SMALL_EXTENSION_BYTES <= ROOM_SCOPED_CONTROL_BODY_BYTES,
    "denial action must fit the scoped control body budget"
);
const _: () = assert!(
    ROOM_OBSERVED_UNBAN_ACTION_BYTES + SMALL_EXTENSION_BYTES <= ROOM_SCOPED_CONTROL_BODY_BYTES,
    "observed unban action must fit the scoped control body budget"
);
/// V1 + kind + required optional slot seeds (tag + 64 bytes), creator selectors, generation and nonce.
pub const ROOM_SCOPED_GENESIS_ID_BODY_BYTES: usize = 168;
/// V1 byte + kind byte + genesis id body + bounded Space name (two-byte
/// length prefix and `ROOM_NAME_BYTES`) + permission mask = 1 + 1 + 168 +
/// 130 + 10 = 310.
pub const ROOM_SPACE_CREATED_ACTION_BYTES: usize =
    1 + 1 + ROOM_SCOPED_GENESIS_ID_BODY_BYTES + 2 + ROOM_NAME_BYTES + ROOM_PERMISSIONS_MASK_BYTES;
/// V1 byte + kind byte + channel type byte + fixed channel id body (V1 byte,
/// 32-byte room, 32-byte nonce) + bounded channel name (one-byte length
/// prefix and `ROOM_CHANNEL_NAME_BYTES`) + the optional icon (Option tag,
/// one-byte length prefix and `ROOM_ICON_ID_BYTES`, test round 1, T10) =
/// 3 + 65 + 101 + 50 = 219.
pub const ROOM_CHANNEL_CREATED_ACTION_BYTES: usize =
    1 + 1 + 1 + (1 + 32 + 32) + (1 + ROOM_CHANNEL_NAME_BYTES) + (1 + 1 + ROOM_ICON_ID_BYTES);
/// The most compressed bytes one app-room bundle may pin (plan slice S1,
/// note 33 section 2.1): 10 MiB, checked before a bundle is signed and again
/// before any receiver unpacks it.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const CHANNEL_APP_BUNDLE_MAX_BYTES: u64 = 10 * 1024 * 1024;
/// Exact maximum canonical `CHANNEL_APP_SET` body: V1 byte + 32-byte bundle
/// hash + a maximal `u64` size varint (10) + a maximal `u32` state epoch
/// varint (5) + a one-byte ledger flag set + the bounded name (one-byte
/// length prefix and `ROOM_CHANNEL_NAME_BYTES`) + the optional icon hash
/// (Option tag and 32 bytes) = 1 + 32 + 10 + 5 + 1 + 101 + 33 = 183.
pub const ROOM_CHANNEL_APP_SET_ACTION_BYTES: usize =
    1 + 32 + 10 + 5 + 1 + (1 + ROOM_CHANNEL_NAME_BYTES) + (1 + 32);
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
/// S25a, decision 23): V1 byte + one closed `RoomScopedJoinPolicy` code
/// byte (`INVITE_ONLY`/`APPROVAL`/`OPEN` are 1/2/3, every one of them well
/// inside Postcard's one-byte varint range, same as every other closed-kind
/// byte counted elsewhere in this file) = 1 + 1 = 2. Every valid encoding is
/// exactly this size, not merely bounded by it.
pub const ROOM_SPACE_JOIN_POLICY_SET_ACTION_BYTES: usize = 2;
/// Exact canonical `SPACE_HISTORY_POLICY_SET` body (ADR 0055 plan slice
/// S35): V1 byte + one closed `RoomHistoryEntitlement` code byte
/// (`ALL_RETAINED`/`FROM_GRANT` are 1/2, one-byte Postcard varints like the
/// join policy's codes above) = 1 + 1 = 2. Every valid encoding is exactly
/// this size, not merely bounded by it.
pub const ROOM_SPACE_HISTORY_POLICY_SET_ACTION_BYTES: usize = 2;
/// P-KEY-BUNDLE: the most devices of one account a compact sealed key group holds, inline or
/// in a key bundle. An account with more devices gets several groups, this many devices each,
/// so every active device receives the key.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const KEY_GRANT_DEVICES_PER_ACCOUNT: usize = 5;
/// Exact maximum canonical compact key-grant AAD (P-KEY-BUNDLE): V1 byte + nine 32-byte ids
/// (epoch, grantor account, device and manifest, target account, device, manifest and
/// encryption key, recipient membership) + two u32 generations as at most five-byte varints =
/// 1 + 9 * 32 + 2 * 5 = 299.
pub const COMPACT_KEY_GRANT_AAD_BYTES: usize = 1 + 9 * 32 + 2 * 5;
/// Exact maximum canonical compact key grant for one device: its 32-byte id, a u32 generation
/// as an at most five-byte varint, the 32-byte HPKE encapsulation, the 48-byte wrapped key and
/// an optional 48-byte wrapped history key = 32 + 5 + 32 + 48 + 1 + 48 = 166.
pub const COMPACT_KEY_GRANT_DEVICE_BYTES: usize = 32 + 5 + 32 + 48 + 1 + 48;
/// Exact maximum canonical compact key-grant group: the target account, its membership
/// incarnation and its manifest (32 bytes each), a one-byte device count and
/// [`KEY_GRANT_DEVICES_PER_ACCOUNT`] maximal devices = 96 + 1 + 5 * 166 = 927.
pub const COMPACT_KEY_GRANT_GROUP_BYTES: usize =
    3 * 32 + 1 + KEY_GRANT_DEVICES_PER_ACCOUNT * COMPACT_KEY_GRANT_DEVICE_BYTES;
/// The most account groups one `KEYS_SEALED` carries (P-KEY-BUNDLE): a join or a reseal
/// seals one, an inline rotation up to this many per operation.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_SCOPED_KEYS_SEALED_GROUPS: usize = 64;
/// Exact maximum canonical `KEYS_SEALED` writer-lane action (P-KEY-BUNDLE D4): V1 byte +
/// one-byte Postcard varint action kind (6) + 32-byte epoch id + a one-byte group count and
/// [`ROOM_SCOPED_KEYS_SEALED_GROUPS`] maximal groups = 1 + 1 + 32 + 1 + 64 * 927 = 59,363.
pub const ROOM_SCOPED_WRITER_KEYS_SEALED_ACTION_BYTES: usize =
    1 + 1 + 32 + 1 + ROOM_SCOPED_KEYS_SEALED_GROUPS * COMPACT_KEY_GRANT_GROUP_BYTES;
const _: () = assert!(
    ROOM_SCOPED_WRITER_KEYS_SEALED_ACTION_BYTES + SMALL_EXTENSION_BYTES
        <= ROOM_OPERATION_BODY_BYTES,
    "a KEYS_SEALED action must fit one scoped operation's body"
);
/// P-KEY-BUNDLE: the most devices one key bundle chunk seals to.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const KEY_BUNDLE_CHUNK_DEVICES: usize = 128;
/// P-KEY-BUNDLE: the most chunks one key bundle holds, so 131,072 devices: 26,214 accounts at
/// five devices each, more at fewer.
///
/// bound: live -- live members or devices; freed when one leaves or is removed.
pub const MAX_KEY_BUNDLE_CHUNKS: usize = 1_024;
/// Exact maximum canonical key bundle chunk reference: its first and last device ids, its
/// device count (at most [`KEY_BUNDLE_CHUNK_DEVICES`], a two-byte varint), a u32 byte length as
/// an at most five-byte varint, and its 32-byte hash = 32 + 32 + 2 + 5 + 32 = 103.
pub const KEY_BUNDLE_CHUNK_REF_BYTES: usize = 32 + 32 + 2 + 5 + 32;
/// Exact maximum canonical key bundle header without its extension region: V1 byte + six
/// 32-byte ids (room, line, epoch, sealer account, device and manifest) + the sealer's u32
/// generation as an at most five-byte varint + the entry count (at most 1,024 * 128 = 131,072,
/// a three-byte varint) + a two-byte chunk count and [`MAX_KEY_BUNDLE_CHUNKS`] maximal
/// references = 1 + 192 + 5 + 3 + 2 + 1,024 * 103 = 105,675.
pub const KEY_BUNDLE_HEADER_BYTES: usize =
    1 + 6 * 32 + 5 + 3 + 2 + MAX_KEY_BUNDLE_CHUNKS * KEY_BUNDLE_CHUNK_REF_BYTES;
/// Exact maximum canonical key bundle chunk without its extension region: V1 byte + 32-byte
/// epoch id + a two-byte group count and [`KEY_BUNDLE_CHUNK_DEVICES`] groups of one maximal
/// device each = 1 + 32 + 2 + 128 * (96 + 1 + 166) = 33,699: what a device fetches beside the
/// header to read its own key.
pub const KEY_BUNDLE_CHUNK_BYTES: usize =
    1 + 32 + 2 + KEY_BUNDLE_CHUNK_DEVICES * (3 * 32 + 1 + COMPACT_KEY_GRANT_DEVICE_BYTES);
/// Exact maximum canonical `RoomPermissions` mask inside an action (ADR 0055
/// plan slice S33a): a maximum u64 Postcard varint. A mask keeps the bits a
/// newer build sets (P-FORWARD-COMPAT D8), so they count in full.
pub const ROOM_PERMISSIONS_MASK_BYTES: usize = 10;
/// The most live items one Space sticker pack lists. A flood and storage
/// bound on a shared asset (120 * 512 KiB = 60 MiB), not a cap on a member's
/// personal pack, which has none. The add path refuses the 121st.
///
/// bound: live -- a live set; removing an item frees its place.
pub const SPACE_EXPRESSIONS_MAX_ITEMS: usize = 120;
/// Bound on the id of an icon of the app's built-in set, kebab-case ASCII:
/// a role's badge or a channel's icon (test round 1, T10).
pub const ROOM_ICON_ID_BYTES: usize = 48;
/// Exact maximum canonical role look inside a `ROLE_DEFINED` or
/// `ROLE_UPDATED` body: the colour's Option tag and its RGB value (at most
/// `0xFFFFFF`, a four-byte Postcard varint) + the badge's Option tag, its
/// one-byte length prefix (`ROOM_ICON_ID_BYTES` being under 128) and at
/// most that many bytes + the hoist byte = (1 + 4) + (1 + 1 + 48) + 1 = 56.
pub const ROOM_ROLE_LOOK_BYTES: usize = (1 + 4) + (1 + 1 + ROOM_ICON_ID_BYTES) + 1;
const _: () = assert!(
    crate::room_scoped_control::RoomRoleColor::MAX_RGB >= 1 << 21
        && crate::room_scoped_control::RoomRoleColor::MAX_RGB < 1 << 28
        && ROOM_ICON_ID_BYTES < 128,
    "a role's colour must stay a four-byte Postcard varint and an icon id's length one byte"
);
/// Exact maximum canonical `ROLE_DEFINED` body (ADR 0055 plan slice S33a,
/// decision 30): V1 byte + a role name bounded like a channel's (a
/// one-byte Postcard varint length prefix, `ROOM_CHANNEL_NAME_BYTES` being
/// under 128, then at most that many bytes) + the permission mask + the
/// role's look (`ROOM_ROLE_LOOK_BYTES`) = 1 + 1 + 100 + 10 + 56 = 168.
pub const ROOM_ROLE_DEFINED_ACTION_BYTES: usize =
    1 + 1 + ROOM_CHANNEL_NAME_BYTES + ROOM_PERMISSIONS_MASK_BYTES + ROOM_ROLE_LOOK_BYTES;
/// Exact maximum canonical `ROLE_UPDATED` body: V1 byte + 32-byte role id +
/// the same bounded name, mask and look = 1 + 32 + 1 + 100 + 10 + 56 = 200.
pub const ROOM_ROLE_UPDATED_ACTION_BYTES: usize =
    1 + 32 + 1 + ROOM_CHANNEL_NAME_BYTES + ROOM_PERMISSIONS_MASK_BYTES + ROOM_ROLE_LOOK_BYTES;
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
/// Exact canonical `OWNERSHIP_OFFERED` body (ADR 0063): V1 byte + 32-byte
/// heir + 32-byte membership incarnation + 64-byte account root signature =
/// 129.
pub const ROOM_OWNERSHIP_OFFERED_ACTION_BYTES: usize = 1 + 32 + 32 + 64;
/// Exact canonical `OWNERSHIP_ACCEPTED` body (ADR 0063): V1 version, the
/// offer, the heir account's root signature, empty extension region.
pub const ROOM_OWNERSHIP_ACCEPTED_ACTION_BYTES: usize = 1 + 32 + 64;
const _: () = assert!(ROOM_OWNERSHIP_ACCEPTED_ACTION_BYTES <= ROOM_SCOPED_CONTROL_BODY_BYTES);
/// Exact canonical `OWNERSHIP_OFFER_CLOSED` body (ADR 0063): V1 version, the
/// offer, the closing account's root signature, empty extension region.
pub const ROOM_OWNERSHIP_OFFER_CLOSED_ACTION_BYTES: usize = 1 + 32 + 64;
const _: () = assert!(ROOM_OWNERSHIP_OFFER_CLOSED_ACTION_BYTES <= ROOM_SCOPED_CONTROL_BODY_BYTES);
/// Exact canonical [`crate::room_scoped_control::SpaceTitleRecordSigned`]:
/// V1 version, the author account and the digest of the whole id body.
pub const SPACE_TITLE_RECORD_SIGNED_BYTES: usize = 1 + 32 + 32;
const _: () = assert!(
    ROOM_OWNERSHIP_OFFERED_ACTION_BYTES <= ROOM_SCOPED_CONTROL_BODY_BYTES,
    "an ownership transfer must fit the scoped control body budget"
);
const _: () = assert!(
    ROOM_CHANNEL_NAME_BYTES < 128,
    "a role name's length prefix must stay one Postcard varint byte"
);
const _: () = assert!(
    ROOM_ROLE_UPDATED_ACTION_BYTES <= ROOM_SCOPED_CONTROL_BODY_BYTES,
    "the largest role action must fit the scoped control body budget"
);
// --- Soundboard: a Space's per-sound governance records (2026-11-18). ---
/// Live sounds one Space's pack holds; a flood bound, never a cap on what a
/// member may keep in other Spaces or in favourites.
///
/// bound: live -- a live set; removing an item frees its place.
pub const SPACE_SOUND_PACK_MAX: usize = 48;
/// Shortest accepted clip: an accidental tap is refused.
pub const SOUND_CLIP_MIN_MS: u16 = 100;
/// Longest accepted clip.
///
/// bound: object -- one time window or age; nothing accumulates.
pub const SOUND_CLIP_MAX_MS: u16 = 8_000;
/// Largest encoded Ogg Opus clip accepted.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const SOUND_CLIP_MAX_BYTES: u32 = 262_144;
/// "My sounds": the most sounds one person's library holds. A library is one account
/// record, so this is what keeps it inside [`ACCOUNT_OPERATION_BODY_BYTES`].
///
/// bound: live -- a live set; removing a sound frees its place.
pub const PERSONAL_SOUND_LIBRARY_MAX: usize = 128;
/// Exact maximum canonical `personal-sound-library-v1` body: V1 byte + the list's two-byte
/// length + each sound (clip reference, bounded name, optional emoji, ten-byte time) + the
/// extension region.
pub const PERSONAL_SOUND_LIBRARY_BODY_BYTES: usize = 1
    + 2
    + PERSONAL_SOUND_LIBRARY_MAX
        * (ROOM_SOUND_CLIP_REF_BYTES
            + (2 + ROOM_SOUND_NAME_BYTES)
            + (1 + 1 + ROOM_SOUND_EMOJI_BYTES)
            + 10)
    + SMALL_EXTENSION_BYTES;
const _: () = assert!(
    PERSONAL_SOUND_LIBRARY_BODY_BYTES <= ACCOUNT_OPERATION_BODY_BYTES,
    "a full personal sound library must fit one account operation"
);
/// Largest source file the upload path reads before decoding.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const SOUND_CLIP_MAX_SOURCE_BYTES: u64 = 33_554_432;
/// Longest sound display name in UTF-8 bytes.
pub const ROOM_SOUND_NAME_BYTES: usize = 128;
/// Longest sound emoji in UTF-8 bytes: one visible grapheme.
pub const ROOM_SOUND_EMOJI_BYTES: usize = 16;
/// Exact maximum canonical `RoomSoundClipRef`: V1 byte + open format code +
/// 32-byte blob hash + five-byte encoded-byte varint + three-byte duration
/// varint = 42.
pub const ROOM_SOUND_CLIP_REF_BYTES: usize = 1 + 1 + 32 + 5 + 3;
/// Exact maximum canonical `SPACE_SOUND_ADDED` body: V1 byte + bounded name
/// (two-byte length prefix, `ROOM_SOUND_NAME_BYTES` being 128) + optional
/// emoji (Option tag, one-byte prefix, 16 bytes) + the clip reference = 191.
pub const ROOM_SPACE_SOUND_ADDED_ACTION_BYTES: usize =
    1 + (2 + ROOM_SOUND_NAME_BYTES) + (1 + 1 + ROOM_SOUND_EMOJI_BYTES) + ROOM_SOUND_CLIP_REF_BYTES;
/// Exact maximum canonical `SPACE_SOUND_UPDATED` body: V1 byte + 32-byte
/// sound id + the same bounded name and emoji = 181.
pub const ROOM_SPACE_SOUND_UPDATED_ACTION_BYTES: usize =
    1 + 32 + (2 + ROOM_SOUND_NAME_BYTES) + (1 + 1 + ROOM_SOUND_EMOJI_BYTES);
/// Exact canonical `SPACE_SOUND_REMOVED` body: V1 byte + 32-byte sound id.
pub const ROOM_SPACE_SOUND_REMOVED_ACTION_BYTES: usize = 1 + 32;
/// Exact canonical `SPACE_PERSONAL_SOUNDS_SET` body: V1 byte + the one-byte
/// allowed flag.
pub const SPACE_PERSONAL_SOUNDS_SET_ACTION_BYTES: usize = 1 + 1;
const _: () = assert!(
    SPACE_PERSONAL_SOUNDS_SET_ACTION_BYTES + SMALL_EXTENSION_BYTES
        <= ROOM_SCOPED_CONTROL_BODY_BYTES,
    "the personal sounds setting must fit the scoped control body budget"
);
const _: () = assert!(
    ROOM_SOUND_NAME_BYTES == 128,
    "a sound name's length prefix must stay two Postcard varint bytes"
);
const _: () = assert!(
    ROOM_SOUND_EMOJI_BYTES < 128,
    "a sound emoji's length prefix must stay one Postcard varint byte"
);
const _: () = assert!(
    ROOM_SPACE_SOUND_ADDED_ACTION_BYTES + SMALL_EXTENSION_BYTES <= ROOM_SCOPED_CONTROL_BODY_BYTES,
    "a sound pack record must fit the scoped control body budget"
);
// --- Threads and forum channels (docs/design/threads.md). ---
/// The most characters a thread title holds.
pub const THREAD_TITLE_CHARS: usize = 100;
/// A thread title's byte bound: its characters at four bytes each.
pub const THREAD_TITLE_BYTES: usize = 4 * THREAD_TITLE_CHARS;
/// The most tags one forum post carries.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const THREAD_TAGS: usize = 5;
/// The most tags a forum channel defines.
///
/// bound: live -- a live set; removing an item frees its place.
pub const FORUM_TAGS: usize = 20;
/// The most characters a forum tag's name holds.
pub const FORUM_TAG_NAME_CHARS: usize = 20;
/// A forum tag name's byte bound.
pub const FORUM_TAG_NAME_BYTES: usize = 4 * FORUM_TAG_NAME_CHARS;
/// A forum tag emoji's byte bound: one grapheme.
pub const FORUM_TAG_EMOJI_BYTES: usize = 16;
/// Maximum canonical `THREAD_CREATED` body: V1 byte + 32-byte anchor + the
/// title (two-byte length prefix and its bytes) + the auto-archive code (a
/// `u16` varint, at most 3 bytes) + the tag count and at most five `u16`
/// varints = 1 + 32 + 402 + 3 + 16 = 454.
pub const ROOM_THREAD_CREATED_ACTION_BYTES: usize =
    1 + 32 + (2 + THREAD_TITLE_BYTES) + 3 + (1 + 3 * THREAD_TAGS);
/// Maximum canonical `THREAD_UPDATED` body: V1 byte + 32-byte thread id +
/// the optional title (Option tag, prefix, bytes) + three optional flags
/// (2 bytes each) + the optional auto-archive code (1 + 3) + the optional
/// tags (Option tag, count, five varints) = 1 + 32 + 403 + 6 + 4 + 17 = 463.
pub const ROOM_THREAD_UPDATED_ACTION_BYTES: usize =
    1 + 32 + (1 + 2 + THREAD_TITLE_BYTES) + 3 * 2 + (1 + 3) + (1 + 1 + 3 * THREAD_TAGS);
/// Maximum canonical `FORUM_TAGS_SET` body: V1 byte + the tag count + twenty
/// tags (a `u16` varint id, a one-byte-prefixed name, an optional
/// one-byte-prefixed emoji) + the require flag = 1 + 1 + 20 * 102 + 1 = 2,043.
pub const ROOM_FORUM_TAGS_SET_ACTION_BYTES: usize =
    1 + 1 + FORUM_TAGS * (3 + (1 + FORUM_TAG_NAME_BYTES) + (1 + 1 + FORUM_TAG_EMOJI_BYTES)) + 1;
const _: () = assert!(
    THREAD_TITLE_BYTES >= 128 && THREAD_TITLE_BYTES < 1 << 14 && FORUM_TAG_NAME_BYTES < 128,
    "a title's length prefix is two varint bytes and a tag name's one"
);
const _: () = assert!(
    ROOM_FORUM_TAGS_SET_ACTION_BYTES + SMALL_EXTENSION_BYTES <= ROOM_SCOPED_CONTROL_BODY_BYTES,
    "a forum tag list must fit the scoped control body budget"
);
/// Exact maximum canonical `CHANNEL_ACCESS_GRANTED` body (ADR 0055 plan slice
/// S34c, decision 32): V1 byte + the grantee's closed tag byte and its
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
/// Bound on a channel's topic (ADR 0055 plan slice S41a): free text beside
/// its name, a short paragraph that line feeds may split.
pub const ROOM_CHANNEL_TOPIC_BYTES: usize = 1_024;
/// Exact maximum canonical `CHANNEL_UPDATED` body (ADR 0055 plan slice
/// S41a): V1 byte + Option tag, one-byte Postcard varint length prefix and a
/// bounded channel name (`ROOM_CHANNEL_NAME_BYTES`, 100) + Option tag,
/// two-byte length prefix and a bounded topic (`ROOM_CHANNEL_TOPIC_BYTES`,
/// 1,024) + the icon change's Option tag and the new icon's Option tag,
/// one-byte length prefix and a bounded icon id (`ROOM_ICON_ID_BYTES`, 48;
/// test round 1, T10) = 1 + 102 + 1,027 + 51 = 1,181.
pub const ROOM_CHANNEL_UPDATED_ACTION_BYTES: usize = 1
    + (1 + 1 + ROOM_CHANNEL_NAME_BYTES)
    + (1 + 2 + ROOM_CHANNEL_TOPIC_BYTES)
    + (1 + 1 + 1 + ROOM_ICON_ID_BYTES);
/// Exact canonical `CHANNEL_ARCHIVED` body (ADR 0055 plan slice S41a): the
/// V1 byte alone = 1.
pub const ROOM_CHANNEL_ARCHIVED_ACTION_BYTES: usize = 1;
/// Exact maximum canonical `SPACE_UPDATED` body (ADR 0055 plan slice S41a):
/// V1 + required Option tags for independently optional name and description,
/// plus bounded UTF-8 strings and their two-byte length prefixes.
pub const ROOM_SPACE_UPDATED_ACTION_BYTES: usize = 1 + 1 + 2 + ROOM_NAME_BYTES + 1 + 2 + 1024;
/// Exact canonical `SPACE_ARCHIVED` body (ADR 0055 plan slice S41a): the V1
/// byte alone = 1.
pub const ROOM_SPACE_ARCHIVED_ACTION_BYTES: usize = 1;
/// Exact canonical `CREATION_BUCKET_OPENED` body (hostile audit review of land/c2, B1.3): the
/// V1 byte alone.
pub const ROOM_CREATION_BUCKET_OPENED_ACTION_BYTES: usize = 1;
/// Exact canonical `MESSAGE_PINNED` body (ADR 0055 plan slice S41a): V1
/// byte + the pinned message's 32-byte create operation = 33.
pub const ROOM_MESSAGE_PINNED_ACTION_BYTES: usize = 1 + 32;
/// Exact canonical `MESSAGE_UNPINNED` body (ADR 0055 plan slice S41a): V1
/// byte + the 32-byte pin it ends = 33.
pub const ROOM_MESSAGE_UNPINNED_ACTION_BYTES: usize = 1 + 32;
/// Exact canonical `LOSS_VOIDED` body (ADR 0066 section 7): V1 byte + the
/// 32-byte loss it voids = 33.
pub const ROOM_LOSS_VOIDED_ACTION_BYTES: usize = 1 + 32;
const _: () = assert!(
    ROOM_CHANNEL_TOPIC_BYTES >= 1 << 7
        && ROOM_CHANNEL_TOPIC_BYTES < 1 << 14
        && ROOM_NAME_BYTES >= 1 << 7
        && ROOM_NAME_BYTES < 1 << 14,
    "a full topic's and Space name's length prefix must be exactly two Postcard varint bytes"
);
const _: () = assert!(
    ROOM_CHANNEL_UPDATED_ACTION_BYTES + SMALL_EXTENSION_BYTES <= ROOM_SCOPED_CONTROL_BODY_BYTES,
    "the largest channel metadata action must fit the scoped control body budget"
);
// --- Test round 1, T34: the Space's word filter and its review queue. ---
/// Bound on one word-filter entry's text, in bytes.
pub const ROOM_WORD_FILTER_ENTRY_BYTES: usize = 64;
/// Entries one `WORD_FILTER_ENTRIES_SET` page carries at most.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_WORD_FILTER_PAGE_ENTRIES: usize = 100;
/// Pages a Space's word filter has: `ROOM_WORD_FILTER_PAGES *
/// ROOM_WORD_FILTER_PAGE_ENTRIES` = 1,000 entries in all.
///
/// bound: live -- a live set; removing an item frees its place.
pub const ROOM_WORD_FILTER_PAGES: usize = 10;
/// Built-in lists a `WORD_FILTER_SET` switches on at most: one each.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_WORD_FILTER_PRESETS: usize = 2;
/// The longest a held message waits for review before it is gone, in days.
/// A product limit, checked where the setting is written; readers accept any value.
///
/// bound: object -- one time window or age; nothing accumulates.
pub const ROOM_WORD_FILTER_MAX_HOLD_DAYS: u8 = 90;
/// Exact maximum canonical `WORD_FILTER_SET` body: V1 byte + a one-byte
/// length prefix and `ROOM_WORD_FILTER_PRESETS` presets, each a one-byte list
/// code and a one-byte action code + the one-byte hold retention: 7 bytes.
pub const ROOM_WORD_FILTER_SET_ACTION_BYTES: usize = 1 + 1 + ROOM_WORD_FILTER_PRESETS * 2 + 1;
/// Exact maximum canonical word-filter entry: a one-byte length prefix and
/// the bounded text, a one-byte match code and a one-byte action code = 1 +
/// 64 + 1 + 1 = 67.
pub const ROOM_WORD_FILTER_ENTRY_ENCODED_BYTES: usize = 1 + ROOM_WORD_FILTER_ENTRY_BYTES + 1 + 1;
/// Exact maximum canonical `WORD_FILTER_ENTRIES_SET` body: V1 byte + the
/// one-byte page + a one-byte length prefix and `ROOM_WORD_FILTER_PAGE_ENTRIES`
/// entries = 1 + 1 + 1 + 100 * 67 = 6,703.
pub const ROOM_WORD_FILTER_ENTRIES_SET_ACTION_BYTES: usize =
    1 + 1 + 1 + ROOM_WORD_FILTER_PAGE_ENTRIES * ROOM_WORD_FILTER_ENTRY_ENCODED_BYTES;
/// Exact canonical `MESSAGE_APPROVED` body: V1 byte + the approved
/// revision's 32-byte operation = 33.
pub const ROOM_MESSAGE_APPROVED_ACTION_BYTES: usize = 1 + 32;
/// Maximum canonical `GOVERNANCE_CHECKPOINT` body (P-SPACE-CHECKPOINTS
/// section 2): V1 byte + the rules version (a varint of at most 3 bytes) +
/// an optional previous checkpoint (1 + 32) + three commitments, each a
/// count (a varint of at most 5 bytes) and a 32-byte root = 1 + 3 + 33 +
/// 3 * 37 = 148, whatever the Space's size.
pub const ROOM_GOVERNANCE_CHECKPOINT_ACTION_BYTES: usize = 1 + 3 + 1 + 32 + 3 * (5 + 32);
/// A governance checkpoint is due once this many records of its scope lie
/// above the previous one (P-SPACE-CHECKPOINTS D6), counted from the
/// covered frontiers, never a clock.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const GOVERNANCE_CHECKPOINT_DUE_RECORDS: u64 = 256;
/// Or once this many bytes of their bodies do: 1 MiB.
pub const GOVERNANCE_CHECKPOINT_DUE_BYTES: u64 = 1 << 20;
/// Exact maximum canonical `CheckpointAttestationUnsigned`: V1 byte + 32-byte
/// room, checkpoint, state root, account and device + a five-byte device
/// generation = 166.
pub const CHECKPOINT_ATTESTATION_UNSIGNED_BYTES: usize = 1 + 5 * 32 + 5 + SMALL_EXTENSION_BYTES;
/// Exact maximum canonical `SignedCheckpointAttestation`: V1 byte + unsigned +
/// 64-byte device signature = 231.
pub const SIGNED_CHECKPOINT_ATTESTATION_BYTES: usize =
    1 + CHECKPOINT_ATTESTATION_UNSIGNED_BYTES + 64 + 1;
/// The most attestations a device keeps of one checkpoint, and sends at once.
///
/// bound: live -- a live set; removing an item frees its place.
pub const CHECKPOINT_ATTESTATIONS_KEPT: usize = 8;
const _: () = assert!(
    ROOM_WORD_FILTER_ENTRY_BYTES < 1 << 7
        && ROOM_WORD_FILTER_PAGE_ENTRIES < 1 << 7
        && ROOM_WORD_FILTER_PAGES <= u8::MAX as usize,
    "an entry's and a page's length prefixes must be one Postcard varint byte, a page a u8"
);
const _: () = assert!(
    ROOM_WORD_FILTER_ENTRIES_SET_ACTION_BYTES + SMALL_EXTENSION_BYTES
        <= ROOM_SCOPED_CONTROL_BODY_BYTES,
    "a full word-filter page must fit the scoped control body budget"
);
// --- AutoMod (2026-11-27): the link filter, mention limit and spam rules
// that extend the Space word filter. ---
/// Bound on one link-filter domain, in bytes: the DNS name maximum.
pub const ROOM_AUTOMOD_DOMAIN_BYTES: usize = 253;
/// Domains one `AUTOMOD_LINK_DOMAINS_SET` page carries at most. Twenty-five
/// full domains fit the scoped control body beside the page and version.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_AUTOMOD_DOMAIN_PAGE_ENTRIES: usize = 25;
/// Pages an AutoMod link-domain list has: `ROOM_AUTOMOD_DOMAIN_PAGES *
/// ROOM_AUTOMOD_DOMAIN_PAGE_ENTRIES` = 200 domains in all.
///
/// bound: live -- a live set; removing an item frees its place.
pub const ROOM_AUTOMOD_DOMAIN_PAGES: usize = 8;
/// Exempt roles an `AUTOMOD_SET` names at most.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_AUTOMOD_EXEMPT_ROLES: usize = 8;
/// The most distinct mentions one message may carry when the mention limit
/// is on: a product bound, checked where the setting is written.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_AUTOMOD_MAX_MENTIONS: u8 = 50;
/// The most repeated copies of one text the repeat rule counts.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_AUTOMOD_MAX_REPEAT_COUNT: u8 = 10;
/// The longest repeat window, in seconds.
///
/// bound: object -- one time window or age; nothing accumulates.
pub const ROOM_AUTOMOD_MAX_REPEAT_WINDOW_SECONDS: u16 = 300;
/// The most messages the rate rule counts in its fixed ten-second window.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_AUTOMOD_MAX_RATE_COUNT: u8 = 100;
/// The rate rule's fixed window: more than `rate_count` creates in ten
/// seconds hold the excess.
pub const ROOM_AUTOMOD_RATE_WINDOW_MS: u64 = 10_000;
/// Exact maximum canonical AutoMod entry: a two-byte length prefix and the
/// bounded domain = 2 + 253 = 255.
pub const ROOM_AUTOMOD_DOMAIN_ENCODED_BYTES: usize = 2 + ROOM_AUTOMOD_DOMAIN_BYTES;
/// Exact maximum canonical `AUTOMOD_LINK_DOMAINS_SET` body: V1 byte + the
/// one-byte page + a one-byte length prefix and
/// `ROOM_AUTOMOD_DOMAIN_PAGE_ENTRIES` domains = 1 + 1 + 1 + 25 * 255 = 6,378.
pub const ROOM_AUTOMOD_LINK_DOMAINS_SET_ACTION_BYTES: usize =
    1 + 1 + 1 + ROOM_AUTOMOD_DOMAIN_PAGE_ENTRIES * ROOM_AUTOMOD_DOMAIN_ENCODED_BYTES;
/// Exact maximum canonical `AUTOMOD_SET` body: V1 byte + link mode, link
/// action and the link-exempt role's Option tag (+ 32 bytes when present) +
/// mention limit and action + repeat count and its two-byte window + rate
/// count + a one-byte length prefix and `ROOM_AUTOMOD_EXEMPT_ROLES` roles.
pub const ROOM_AUTOMOD_SET_ACTION_BYTES: usize =
    1 + 1 + 1 + 1 + 32 + 1 + 1 + 1 + 2 + 1 + 1 + ROOM_AUTOMOD_EXEMPT_ROLES * 32;
const _: () = assert!(
    ROOM_AUTOMOD_DOMAIN_BYTES >= 1 << 7
        && ROOM_AUTOMOD_DOMAIN_BYTES < 1 << 14
        && ROOM_AUTOMOD_DOMAIN_PAGE_ENTRIES < 1 << 7
        && ROOM_AUTOMOD_DOMAIN_PAGES <= u8::MAX as usize,
    "a full domain's length prefix must be exactly two Postcard varint bytes, a page a u8"
);
const _: () = assert!(
    ROOM_AUTOMOD_LINK_DOMAINS_SET_ACTION_BYTES + SMALL_EXTENSION_BYTES
        <= ROOM_SCOPED_CONTROL_BODY_BYTES,
    "a full AutoMod domain page must fit the scoped control body budget"
);
const _: () = assert!(
    ROOM_AUTOMOD_SET_ACTION_BYTES + SMALL_EXTENSION_BYTES <= ROOM_SCOPED_CONTROL_BODY_BYTES,
    "the AutoMod settings must fit the scoped control body budget"
);
// --- ADR 0055 plan slice S46j: the governance record header (wire only), ---
// --- decision 91.                                                 ---
/// Bound on `GovernanceHeader.writes`: an acceptance alone already writes
/// two subjects (`MEMBER` and `INVITE`); three leaves room for a kind that
/// touches one more.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const GOVERNANCE_HEADER_WRITES: usize = 3;
/// Bound on `GovernanceHeader.reads`.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const GOVERNANCE_HEADER_READS: usize = 4;
/// Bound on `GovernanceHeader.authority`, `SubjectWrite.supersedes` and
/// `SubjectRead.seen`: all three are lists of named `RoomOperationId`s, each
/// bounded to eight.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const GOVERNANCE_NAMED_IDS: usize = 8;
const _: () = assert!(
    GOVERNANCE_NAMED_IDS < 128,
    "a named-id list's length prefix must stay one Postcard varint byte"
);
/// Exact maximum canonical `SubjectKey` (`room_scoped_governance.rs`): the
/// closed tag byte plus the largest variant, `Access { channel_id, grantee
/// }` -- a 32-byte channel id and the grantee's own tag byte and largest
/// payload, a member's 32-byte account and 32-byte membership incarnation =
/// 1 + 32 + 1 + 32 + 32 = 98.
pub const SUBJECT_KEY_BYTES: usize = 1 + 32 + 1 + 32 + 32;
/// Bound on an unknown subject's body (P-FORWARD-COMPAT slice 4): a subject
/// added later stays within `SUBJECT_KEY_BYTES` with its tag of up to three
/// varint bytes and a one-byte length prefix = 98 - 3 - 1 = 94.
pub const UNKNOWN_SUBJECT_BODY_BYTES: usize = SUBJECT_KEY_BYTES - 4;
/// Exact maximum canonical `SubjectWrite`/`SubjectRead` (design note 25, W2):
/// a `SubjectKey` plus a one-byte length prefix (`GOVERNANCE_NAMED_IDS`, 8,
/// stays inside the one-byte varint range) and that many 32-byte named ids =
/// 98 + 1 + 8 * 32 = 355. Both share this bound: `SubjectWrite.supersedes`
/// and `SubjectRead.seen` are both bounded to `GOVERNANCE_NAMED_IDS`; the
/// subject clock is no longer on the wire.
pub const SUBJECT_WRITE_BYTES: usize = SUBJECT_KEY_BYTES + 1 + GOVERNANCE_NAMED_IDS * 32;
pub const SUBJECT_READ_BYTES: usize = SUBJECT_WRITE_BYTES;
/// Exact maximum canonical `GovernanceHeader`: the three list prefixes, every
/// write and read at its own bound, the authority list, and the header's
/// extension-region bound = 1 + 3 * 355 + 1 + 4 * 355 + 1 + 8 * 32 + 256 =
/// 3,000.
///
/// The ceiling leaves room for the largest action, so a governance record's
/// header plus a maximum action always fits `ROOM_OPERATION_BODY_BYTES`.
pub const GOVERNANCE_HEADER_BODY_BYTES: usize = 1
    + GOVERNANCE_HEADER_WRITES * SUBJECT_WRITE_BYTES
    + 1
    + GOVERNANCE_HEADER_READS * SUBJECT_READ_BYTES
    + 1
    + GOVERNANCE_NAMED_IDS * 32
    + SMALL_EXTENSION_BYTES;
const _: () = assert!(
    SUBJECT_WRITE_BYTES < GOVERNANCE_HEADER_BODY_BYTES,
    "one fully populated subject must still fit a governance header on its own"
);
const _: () = assert!(
    GOVERNANCE_HEADER_BODY_BYTES + ROOM_SCOPED_CONTROL_ACTION_BYTES <= ROOM_OPERATION_BODY_BYTES,
    "a governance header and a maximum action must fit one operation body together"
);
/// Exact maximum canonical `RoomScopedChainRefIdBody`: V1 byte + the scope
/// body (`ROOM_SCOPE_BODY_BYTES`) + a 32-byte account + a 32-byte device +
/// a maximum u32 varint (5) generation = 1 + 160 + 32 + 32 + 5 = 230.
pub const ROOM_SCOPED_CHAIN_REF_ID_BODY_BYTES: usize = 1 + ROOM_SCOPE_BODY_BYTES + 32 + 32 + 5;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_SCOPE_FRONTIER_PAGE_HEADS: usize = 128;
/// bound: live -- concurrent heads; a merge retires them.
pub const ROOM_SCOPE_FRONTIER_PAGES: usize = 128;
/// Bound on one frontier set, not on retained predecessor history.
///
/// bound: live -- concurrent heads; a merge retires them.
pub const ROOM_SCOPE_FRONTIER_HEADS: usize = 16_384;
pub const ROOM_SCOPE_FRONTIER_PAGE_BYTES: usize = 4_160 + crate::limits::SMALL_EXTENSION_BYTES;
pub const ROOM_SCOPE_FRONTIER_MANIFEST_BYTES: usize = 4_160 + crate::limits::SMALL_EXTENSION_BYTES;
pub const ROOM_JOIN_CONTROL_BYTES: usize = 2_048;
pub const ROOM_DOCUMENT_ID_BODY_BYTES: usize = 256;
pub const ROOM_CHANNEL_NAME_BYTES: usize = 100;
pub const ROOM_METADATA_ACTION_BYTES: usize = 2_048;
pub const ROOM_AVATAR_ENCODED_BYTES: usize = 512 * 1_024;
pub const ROOM_AVATAR_DECODED_ALLOC_BYTES: usize = 8 * 1_024 * 1_024;
/// bound: object -- the size of one item; nothing accumulates.
pub const ROOM_AVATAR_MAX_DIMENSION: u16 = 1_024;
/// bound: object -- the size of one item; nothing accumulates.
pub const ROOM_AVATAR_MAX_PIXELS: u32 = 1_048_576;
/// Bound on one channel cover's or Space banner's encoded image (2026-11-29
/// covers). Class: latest-state, per subject -- one image per channel and
/// one per Space, freed by the next set or clear of that subject; never
/// accumulates with history.
pub const ROOM_COVER_ENCODED_BYTES: usize = 400 * 1_024;
/// Bound on a cover's longer side: the client crops to at most 1600x400.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const ROOM_COVER_MAX_DIMENSION: u16 = 1_600;
/// Bound on a cover's pixels: 1600x400.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const ROOM_COVER_MAX_PIXELS: u32 = 640_000;
/// The focal point's coordinate range: an integer percent of each side.
///
/// bound: object -- a value range of one field, not a count.
pub const ROOM_COVER_FOCAL_MAX: u8 = 100;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_ATTACHMENT_REFS: usize = 8;

/// Bound on the scopes one `RoomScopedHello` may request in a single Space
/// (space governance plus a handful of channel/writer scopes), not a
/// retained-membership limit.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_SCOPED_SESSION_REQUESTED_SCOPES: usize = 8;
pub const ROOM_SCOPED_SESSION_SCOPES_BYTES: usize =
    ROOM_SCOPE_BODY_BYTES * ROOM_SCOPED_SESSION_REQUESTED_SCOPES;
pub const ROOM_SCOPED_SESSION_HELLO_BYTES: usize =
    ROOM_SCOPED_SESSION_SCOPES_BYTES + 512 + crate::limits::FRAME_EXTENSION_BYTES;
pub const ROOM_SCOPED_SESSION_TRANSCRIPT_BYTES: usize = ROOM_SCOPED_SESSION_HELLO_BYTES * 2 + 64;
pub const ROOM_SCOPED_SESSION_PROOF_BYTES: usize = 192 + crate::limits::FRAME_EXTENSION_BYTES + 1;
pub const ROOM_SCOPED_SESSION_CONTROL_TTL_MS: u64 = 30_000;

/// ADR 0055 plan slice S25b2, decision 23: a join-link requester's
/// bounded, self-asserted display name (`JoinLinkRequest`), shown to the
/// member deciding whether to approve the request. Never authenticated --
/// this only bounds and shapes it.
pub const ROOM_SCOPED_JOIN_LINK_DISPLAY_NAME_BYTES: usize = 64;
/// A join-link requester's optional, self-asserted note to whoever decides the request
/// (`JoinLinkRequest`, field 2 of its extension region): its UTF-8 byte bound.
pub const ROOM_SCOPED_JOIN_LINK_NOTE_BYTES: usize = 1_024;
/// The extension region cap of a session frame: [`FRAME_EXTENSION_BYTES`] beside its largest
/// known fields, a join-link request's note -- field (1), value length (2), the note's own
/// length prefix (2) and `ROOM_SCOPED_JOIN_LINK_NOTE_BYTES` -- and its signed request (TH-36)
/// -- field (1), value length (2) and `ROOM_JOIN_LINK_REQUEST_BYTES`, which already names its
/// option tag and device activation -- so a full request still leaves a newer build the frame
/// cap = 1,024 + 1,029 + 13,846 = 15,899.
pub const ROOM_SCOPED_SESSION_FRAME_EXTENSION_BYTES: usize = FRAME_EXTENSION_BYTES
    + 1
    + 2
    + 2
    + ROOM_SCOPED_JOIN_LINK_NOTE_BYTES
    + 1
    + 2
    + ROOM_JOIN_LINK_REQUEST_BYTES;
/// The same note's character bound, checked with its shape.
pub const ROOM_SCOPED_JOIN_LINK_NOTE_CHARS: usize = 280;
/// The most characters (Unicode scalar values) in DM, Space or group text,
/// including replies, captions and edits. Checked where text is written; readers
/// enforce only the wire byte bound.
pub const MESSAGE_TEXT_CHARS: usize = 4_000;
/// 6e E1 (R-SPACE-3): the most join requests one `JoinRequestRelay` carries.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_SCOPED_SESSION_JOIN_REQUEST_RELAY_ENTRIES: usize = 16;
/// One relayed join request at its largest: the request as its requester signed it
/// (TH-36, [`ROOM_JOIN_LINK_REQUEST_BYTES`]) and the denial flag (1).
pub const ROOM_SCOPED_SESSION_JOIN_REQUEST_RELAY_ENTRY_BYTES: usize =
    ROOM_JOIN_LINK_REQUEST_BYTES + 1;
/// Exact maximum canonical `JoinRequestRelay` frame: V1 byte, tag byte, 32-byte topic, the
/// list's one-byte length and its entries, and the frame's extension region.
pub const ROOM_SCOPED_SESSION_JOIN_REQUEST_RELAY_FRAME_BYTES: usize = 1
    + 1
    + 32
    + 1
    + ROOM_SCOPED_SESSION_JOIN_REQUEST_RELAY_ENTRIES
        * ROOM_SCOPED_SESSION_JOIN_REQUEST_RELAY_ENTRY_BYTES
    + ROOM_SCOPED_SESSION_FRAME_EXTENSION_BYTES;
const _: () = assert!(
    ROOM_SCOPED_SESSION_JOIN_REQUEST_RELAY_ENTRIES < 1 << 7
        && ROOM_SCOPED_SESSION_JOIN_REQUEST_RELAY_FRAME_BYTES <= ROOM_SCOPED_SESSION_FRAME_BYTES,
    "a full join-request relay must fit one scoped frame"
);

/// Audit NET-02: the scoped authority contract -- the one set of bounds on
/// an account's root-governance closure that every scoped protocol moving
/// one applies at both ends (the S11a handshake's `AuthorityPage`s, the S27a
/// relay's `AuthorityResponsePage`s); `crate::room_scoped_authority` holds
/// the packing and the checks. A closure is exchangeable exactly when the
/// accepted-authority format admits it, the bounds
/// `ManifestAuthorityCommitment::validate_shape` holds every page's
/// commitment to: at most this many envelopes ...
///
/// Bound class: per-exchange bound on Space handshakes, kept at its pre-L6 size: a Space member
/// is cached only up to the room budget's per-peer bound (1,024 operations), far below it, and
/// the in-memory reception budget (`scoped_room::authority_budget`) is sized for it. Relationship
/// peers and the local account move their governance through peer-governance and manifest-refresh
/// pages, bounded by [`GOVERNANCE_OPERATIONS_CEILING`]. Raising it belongs to the Spaces lane.
///
/// bound: history-pending:gov-checkpoint -- L6: root governance grows with every device add,
/// revoke and rotation for life; a ceiling far past real use only postpones the wall. The
/// governance checkpoint lane removes it.
pub const ROOM_SCOPED_AUTHORITY_MAX_OPERATIONS: usize = 100_000;
/// ... of at most this many canonical bytes in all
/// (`derive_manifest_authority_aggregate_closure_byte_count`'s measure).
///
/// bound: history-pending:gov-checkpoint -- L6: root governance grows with every device add,
/// revoke and rotation for life; a ceiling far past real use only postpones the wall. The
/// governance checkpoint lane removes it.
pub const ROOM_SCOPED_AUTHORITY_MAX_CLOSURE_BYTES: usize = 64 * 1024 * 1024;
/// One authority page holds at most this many envelopes (owner
/// decision/gap G11) ...
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_SCOPED_SESSION_AUTHORITY_PAGE_ENVELOPES: usize = 512;
/// ... of at most this many canonical bytes together: the 512-envelope /
/// 262,000-byte governance-page convention peer-governance and
/// manifest-refresh pages already use (`MAX_PEER_GOVERNANCE_PAGE_ENVELOPES`/
/// `MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES`,
/// `MAX_MANIFEST_REFRESH_PAGE_ENVELOPES`/`MAX_MANIFEST_REFRESH_SELECTED_BODY_BYTES`).
pub const ROOM_SCOPED_SESSION_AUTHORITY_PAGE_ENVELOPE_BYTES: usize =
    crate::manifest_refresh::MAX_MANIFEST_REFRESH_SELECTED_BODY_BYTES;
const _: () = assert!(
    GOVERNANCE_SIGNED_OP_BODY_BYTES <= ROOM_SCOPED_SESSION_AUTHORITY_PAGE_ENVELOPE_BYTES,
    "any one governance envelope must fit an authority page, so every page progresses"
);
/// Worst-case canonical bytes of one `AuthorityPage` frame kind: its
/// envelope budget plus the commitment (at most about 1.2 KiB with
/// `GOVERNANCE_HEADS_PARENTS` heads), the envelope count, page index and
/// `last` flag.
pub const ROOM_SCOPED_SESSION_AUTHORITY_PAGE_BYTES: usize =
    ROOM_SCOPED_SESSION_AUTHORITY_PAGE_ENVELOPE_BYTES + 4_096;
/// The most pages one closure of `operation_count` envelopes and
/// `closure_bytes` canonical bytes spans when packed greedily by the two
/// page bounds above (`crate::room_scoped_authority::authority_page_lengths`).
/// A page closed by its envelope bound holds
/// [`ROOM_SCOPED_SESSION_AUTHORITY_PAGE_ENVELOPES`] envelopes, so there are
/// at most `operation_count / 512` of those. A page closed by its byte bound
/// left no room for the next page's first envelope, so it and the next page
/// together hold more than [`ROOM_SCOPED_SESSION_AUTHORITY_PAGE_ENVELOPE_BYTES`];
/// summed over every such page that counts each page at most twice, so
/// there are fewer than `2 * closure_bytes / 262,000` of those. One last
/// page ends the closure, and no page is empty.
#[must_use]
pub const fn room_scoped_authority_max_pages(operation_count: u32, closure_bytes: u32) -> u32 {
    if operation_count == 0 {
        return 0;
    }
    let envelope_closed =
        operation_count as u64 / ROOM_SCOPED_SESSION_AUTHORITY_PAGE_ENVELOPES as u64;
    let byte_closed = (2 * closure_bytes as u64).saturating_sub(1)
        / ROOM_SCOPED_SESSION_AUTHORITY_PAGE_ENVELOPE_BYTES as u64;
    let bound = envelope_closed + byte_closed + 1;
    if bound < operation_count as u64 {
        bound as u32
    } else {
        operation_count
    }
}
/// [`room_scoped_authority_max_pages`] of the largest closure the contract
/// admits: 708 pages.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_SCOPED_AUTHORITY_MAX_PAGES: u32 = room_scoped_authority_max_pages(
    ROOM_SCOPED_AUTHORITY_MAX_OPERATIONS as u32,
    ROOM_SCOPED_AUTHORITY_MAX_CLOSURE_BYTES as u32,
);
/// The slowest transfer one closure is given time for, the rate `hub-net`'s
/// own authority exchanges admit (`AUTHORITY_TRANSFER_MIN_RATE_BYTES_PER_SECOND`):
/// both ends of a scoped authority exchange allow a closure
/// [`room_scoped_authority_transfer_ms`] of its declared bytes on top of
/// their fixed deadlines, which covers its checking as well, far faster per
/// byte.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_SCOPED_AUTHORITY_MIN_RATE_BYTES_PER_SECOND: u64 = 128 * 1_024;
/// The time, in milliseconds, one closure of `closure_bytes` canonical bytes
/// takes at [`ROOM_SCOPED_AUTHORITY_MIN_RATE_BYTES_PER_SECOND`]: 512 s for
/// the largest the contract admits, well under a second for a real
/// account's few kilobytes.
#[must_use]
pub const fn room_scoped_authority_transfer_ms(closure_bytes: u32) -> u64 {
    (closure_bytes as u64 * 1_000).div_ceil(ROOM_SCOPED_AUTHORITY_MIN_RATE_BYTES_PER_SECOND)
}
/// ADR 0055 plan slice S27a: bound on how many `AuthorityRequest`s one
/// scoped sync session holds outstanding -- awaiting a response, a refusal
/// or a local retry timeout -- at once. At most one request per distinct
/// author account is ever in flight on one session
/// (`hub_app::scoped_room::sync`'s own module doc, "Account authority
/// relay"), so this doubles as the bound on distinct accounts one session
/// may be chasing authority for concurrently.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_SCOPED_SESSION_AUTHORITY_REQUESTS_PER_SESSION: usize = 16;

/// Canonical sorted head-page bound for one `Heads` frame; matches the
/// existing frontier per-page bound so one page always fits one wire record.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_SCOPED_SESSION_HEADS_PER_PAGE: usize = ROOM_SCOPE_FRONTIER_PAGE_HEADS;
/// `OpsPush` batches at most this many signed operations per frame (ADR 0055
/// "Scoped room session carriers").
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS: usize = 32;
/// `WantOps` names at most this many missing operation ids per frame.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_SCOPED_SESSION_WANT_OPERATIONS: usize = 64;
/// ADR 0055 plan slice M07e1 (decision 57): `OpsAdmitted` names at most
/// this many admitted operation ids per frame, like `WantOps`.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_SCOPED_SESSION_ADMITTED_OPERATIONS: usize = 64;

/// `Objects`/`OpsPush.objects` carry at most this many object pushes per frame.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_SCOPED_SESSION_OBJECTS_PER_BATCH: usize = 32;
/// Per-object inline wire ciphertext ceiling (ADR 0055 decision item
/// 10, 32 KiB inline). Deliberately not the round `32 * 1_024` of the
/// plaintext ceiling: `CHANNEL_OBJECT_PLAINTEXT_BYTES` bounds the *plaintext*
/// `hub_crypto::channel_object::encrypt_channel_object` accepts, and
/// encryption always makes the ciphertext larger than that -- the canonical
/// identity prefix it authenticates ahead of the payload, plus the
/// one-chunk content-container framing and AEAD tag that format always
/// adds. A flat plaintext-sized ceiling here once let a maximum-size plaintext
/// encrypt, commit to the store (whose own `MAX_CHANNEL_OBJECT_CIPHERTEXT_BYTES`
/// already accounted for that overhead), and then fail forever to be
/// pushed back out over the wire, wedging sync with any peer who still
/// needed that object. This must always cover the largest ciphertext the
/// store can ever durably hold, so it is derived with that exact same
/// formula instead of being restated as a number -- do not "tidy" it back
/// to `CHANNEL_OBJECT_PLAINTEXT_BYTES`.
pub const ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES: usize = CHANNEL_OBJECT_PLAINTEXT_BYTES
    + CHANNEL_OBJECT_IDENTITY_BYTES
    + crate::content::CONTENT_CONTAINER_PREFIX_BYTES
    + crate::content::CONTENT_AEAD_TAG_BYTES;

pub const ROOM_SCOPED_SESSION_OBJECT_PUSH_BYTES: usize =
    CHANNEL_OBJECT_COMMITMENT_BYTES + ROOM_SCOPED_SESSION_OBJECT_CIPHERTEXT_BYTES + 64;
pub const ROOM_SCOPED_SESSION_OBJECTS_BATCH_BYTES: usize =
    ROOM_SCOPED_SESSION_OBJECT_PUSH_BYTES * ROOM_SCOPED_SESSION_OBJECTS_PER_BATCH + 64;
pub const ROOM_SCOPED_SESSION_OPS_PUSH_OPS_BYTES: usize =
    SIGNED_ROOM_OPERATION_BYTES * ROOM_SCOPED_SESSION_OPS_PUSH_OPERATIONS + 64;
/// Dominant `RoomScopedFrameKind` variant: up to 32 maximum-size signed
/// operations plus their companion objects in one push (ADR 0055 plan slice
/// S27b2: a sealed channel epoch key travels as an ordinary operation now,
/// not a separate batch field). This is a worst-case safety ceiling,
/// comfortably inside `PEAK_FRAME_HEAP_BYTES`, not a typical single-message
/// push size.
pub const ROOM_SCOPED_SESSION_OPS_PUSH_BYTES: usize = ROOM_SCOPED_SESSION_OPS_PUSH_OPS_BYTES
    + ROOM_SCOPED_SESSION_OBJECTS_BATCH_BYTES
    + ROOM_SCOPED_SESSION_OPS_PUSH_EXTENSION_BYTES
    + 128;
/// P-RANGED-HISTORY D3: an `OpsPush` names at most this many writer-lane chains its responder
/// holds only from a floor above what was asked.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_SCOPED_SESSION_NOT_HELD_CHAINS: usize = 8;
/// One such chain: lane scope (32), device (32), five-byte generation and ten-byte position.
pub const ROOM_SCOPED_SESSION_NOT_HELD_ENTRY_BYTES: usize = 32 + 32 + 5 + 10;
/// An `OpsPush`'s whole extension region with every chain named: its length prefix (2), the
/// field's number (1) and value length (2), the list's length (1) and its entries = 638.
pub const ROOM_SCOPED_SESSION_OPS_PUSH_EXTENSION_BYTES: usize =
    2 + 1 + 2 + 1 + ROOM_SCOPED_SESSION_NOT_HELD_CHAINS * ROOM_SCOPED_SESSION_NOT_HELD_ENTRY_BYTES;
const _: () = assert!(
    ROOM_SCOPED_SESSION_OPS_PUSH_EXTENSION_BYTES <= ROOM_SCOPED_SESSION_FRAME_EXTENSION_BYTES,
    "an OpsPush's region must fit a frame's region cap"
);
/// P-RANGED-HISTORY D3 (2026-11-16, W5): a `HistoryPage` names at most this
/// many seeds (its `floors`), one per run. A page of short segments covers a
/// 30-day window of a busy Space in about half the round trips eight seeds
/// did; a `BoundedVec` bound cannot grow after the freeze.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_SCOPED_SESSION_HISTORY_PAGE_FLOORS: usize = 32;
/// One such floor as the page bound counts it: chain ref (32), position
/// (10, the sequence and operation with framing slack, as the bound always
/// counted it) and operation id (32): 74 bytes, W5's +24 x 74.
pub const ROOM_SCOPED_SESSION_HISTORY_FLOOR_BYTES: usize = 32 + 10 + 32;
/// `RoomScopedFrameKind` ceiling: `OpsPush` dominates every other variant
/// (`Heads`, `WantOps`, `Objects`, `JoinRequest`, `JoinAccepted`, `Close`,
/// `AuthorityPage`, whose own ceilings are all far smaller), plus slack for
/// the manual tag/padding framing shared by every variant.
/// RH1's final page includes full operation/object bounds, its own
/// region, and the page's seeds (W5: 32). No payload cap is guessed.
pub const ROOM_SCOPED_SESSION_HISTORY_PAGE_BYTES: usize = ROOM_SCOPED_SESSION_OPS_PUSH_OPS_BYTES
    + ROOM_SCOPED_SESSION_OBJECTS_BATCH_BYTES
    + ROOM_SCOPED_SESSION_FRAME_EXTENSION_BYTES
    + ROOM_SCOPED_SESSION_HISTORY_PAGE_FLOORS * ROOM_SCOPED_SESSION_HISTORY_FLOOR_BYTES
    + 128;
pub const ROOM_SCOPED_SESSION_FRAME_KIND_BYTES: usize =
    (if ROOM_SCOPED_SESSION_OPS_PUSH_BYTES > ROOM_SCOPED_SESSION_HISTORY_PAGE_BYTES {
        ROOM_SCOPED_SESSION_OPS_PUSH_BYTES
    } else {
        ROOM_SCOPED_SESSION_HISTORY_PAGE_BYTES
    }) + 256;
/// P-KEY-BUNDLE: the most parts one `KeyBundleFetch` asks for: the header and the asker's own
/// chunk, and room for a later build's wider ask.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_SCOPED_SESSION_KEY_BUNDLE_FETCH_PARTS: usize = 8;
/// P-KEY-BUNDLE: the most bytes one `KeyBundlePart` carries: a whole header, the largest part,
/// with its extension region.
pub const ROOM_SCOPED_SESSION_KEY_BUNDLE_PART_BYTES: usize =
    KEY_BUNDLE_HEADER_BYTES + SMALL_EXTENSION_BYTES;
const _: () = assert!(
    ROOM_SCOPED_SESSION_KEY_BUNDLE_PART_BYTES + 64 <= ROOM_SCOPED_SESSION_FRAME_KIND_BYTES,
    "a key bundle part must fit one scoped frame"
);
pub const ROOM_SCOPED_SESSION_FRAME_BYTES: usize = ROOM_SCOPED_SESSION_FRAME_KIND_BYTES + 64;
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
    ROOM_SCOPED_SESSION_AUTHORITY_PAGE_BYTES + 128;
const _: () = assert!(
    ROOM_SCOPED_SESSION_AUTHORITY_RESPONSE_PAGE_BYTES <= ROOM_SCOPED_SESSION_FRAME_KIND_BYTES,
    "room scoped authority response-page bound must fit inside the dominant frame-kind ceiling"
);

/// ADR 0055 plan slice M11b (decision 36): the highest delivery round a
/// gossip frame carries. PlumTree counts a push's hops from the device that
/// broadcast it, and the fan-out core (`hub_net::room_gossip`'s own
/// `ROOM_GOSSIP_MAX_ROUND`) clamps rounds to this same value, so a larger one
/// only comes from a peer that does not follow the protocol.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_SCOPED_SESSION_GOSSIP_MAX_ROUND: u16 = 1_024;
/// `GossipIHave` announces at most this many operations per frame (ADR 0055
/// plan slice M11b).
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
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
pub const ROOM_SCOPED_SESSION_GOSSIP_PUSH_BYTES: usize =
    ROOM_SCOPED_SESSION_OPS_PUSH_BYTES + 32 + ROOM_SCOPED_SESSION_GOSSIP_PUSH_ROUNDS_BYTES;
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

/// ADR 0055 plan slice M07e1 (decision 57): exact maximum canonical
/// `OpsAdmitted` frame: V1 byte + tag byte + a writer-lane scope body (V1
/// byte, kind byte, 32-byte room id and three option-tagged 32-byte
/// selectors = 133) + one-byte length prefix + 64 operation ids of 32 bytes =
/// 1 + 1 + 133 + 1 + 64 * 32 = 2,184.
pub const ROOM_SCOPED_SESSION_OPS_ADMITTED_FRAME_BYTES: usize =
    1 + 1 + (1 + 1 + 32 + 3 * 33) + 1 + ROOM_SCOPED_SESSION_ADMITTED_OPERATIONS * 32;
const _: () = assert!(
    ROOM_SCOPED_SESSION_ADMITTED_OPERATIONS < 1 << 7,
    "a full admitted-operation list's length prefix must be exactly one Postcard varint byte"
);
const _: () = assert!(
    ROOM_SCOPED_SESSION_OPS_ADMITTED_FRAME_BYTES <= ROOM_SCOPED_SESSION_FRAME_BYTES,
    "the ops-admitted frame must fit the scoped session frame budget"
);

/// Plan milestone M12 (ADR 0055 decision 43): the oldest a signed voice
/// state may be and still count as fresh. A participant repeats its state
/// every 30 seconds and a receiver expires it after 75 without one, so a
/// state older than this is a replay or a stale copy.
///
/// bound: object -- one time window or age; nothing accumulates.
pub const VOICE_STATE_MAX_AGE_MS: u64 = 90_000;
/// P-VOICE-FORWARDERS: the extension region cap of a voice state.
pub const VOICE_STATE_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;
/// Exact maximum canonical `VoiceStateUnsigned`: V1 byte + 32-byte room,
/// channel, account and device ids + five-byte device generation + 16-byte
/// join id + ten-byte sequence + flags byte + ten-byte creation time = 171,
/// then its extension region = 171 + 256 = 427.
pub const VOICE_STATE_UNSIGNED_BYTES: usize =
    1 + 4 * 32 + 5 + 16 + 10 + 1 + 10 + VOICE_STATE_EXTENSION_BYTES;
/// Exact maximum canonical `SignedVoiceState`: V1 byte + unsigned + 64-byte
/// device signature = 492. Inside it an empty region takes its one zero
/// length byte, which a full region's bound already covers.
pub const SIGNED_VOICE_STATE_BYTES: usize = 1 + VOICE_STATE_UNSIGNED_BYTES + 64;
/// `VoiceState` carries at most this many signed states per frame (plan
/// milestone M12).
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_SCOPED_SESSION_VOICE_STATES: usize = 16;
const _: () = assert!(
    ROOM_SCOPED_SESSION_VOICE_STATES < 1 << 7,
    "a full voice state list's length prefix must be exactly one Postcard varint byte"
);
/// Exact maximum canonical `VoiceState` frame: V1 byte + tag byte + 32-byte
/// topic + one-byte length prefix + 16 maximal signed states =
/// 1 + 1 + 32 + 1 + 16 * 492 = 7,907.
pub const ROOM_SCOPED_SESSION_VOICE_STATE_FRAME_BYTES: usize =
    1 + 1 + 32 + 1 + ROOM_SCOPED_SESSION_VOICE_STATES * SIGNED_VOICE_STATE_BYTES;
/// Exact canonical `VoiceStateRequest` frame: V1 byte + tag byte + 32-byte
/// topic = 34.
pub const ROOM_SCOPED_SESSION_VOICE_STATE_REQUEST_FRAME_BYTES: usize = 1 + 1 + 32;
const _: () = assert!(
    ROOM_SCOPED_SESSION_VOICE_STATE_FRAME_BYTES <= ROOM_SCOPED_SESSION_FRAME_BYTES
        && ROOM_SCOPED_SESSION_VOICE_STATE_REQUEST_FRAME_BYTES <= ROOM_SCOPED_SESSION_FRAME_BYTES,
    "every voice presence frame must fit the scoped session frame budget"
);

/// Plan slice S44a (ADR 0055 decision 77) and P-PRESENCE-SCALE D1: the
/// shortest interval at which a device whose status sharing is on renews its
/// presence state in a Space, the interval up to
/// [`PRESENCE_RENEWAL_MEMBERS`] members.
pub const PRESENCE_RENEWAL_MIN_MS: u64 = 60_000;
/// P-PRESENCE-SCALE D1: the longest renewal interval, whatever the Space's
/// size (10 minutes; the scale lab may tune it).
///
/// bound: object -- one time window or age; nothing accumulates.
pub const PRESENCE_RENEWAL_MAX_MS: u64 = 600_000;
/// P-PRESENCE-SCALE D1: above this many members a Space's renewal interval
/// grows in proportion, [`PRESENCE_RENEWAL_MIN_MS`] per this many members.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const PRESENCE_RENEWAL_MEMBERS: u64 = 100;
/// A device answers one `PresenceRequest` with at most this many states, a
/// page; a `PresenceRequestEnd` names where the next one starts.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const PRESENCE_SNAPSHOT_PAGE_STATES: usize = 1_024;
/// A device answers one peer's first `PresenceRequest` page at most once per
/// this interval; the pages after it follow on.
pub const PRESENCE_REQUEST_MIN_INTERVAL_MS: u64 = 60_000;
/// A device keeps an account's last-seen evidence at most 30 days (owner
/// decision 79).
pub const LAST_SEEN_RETENTION_MS: u64 = 30 * 24 * 60 * 60 * 1_000;
const _: () = assert!(
    PRESENCE_RENEWAL_MIN_MS < PRESENCE_RENEWAL_MAX_MS,
    "the renewal interval must be able to grow with a Space"
);
/// P-PRESENCE-SCALE D1: the extension region cap of a presence state.
pub const PRESENCE_STATE_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;
/// Activity status (2026-11-30): the most UTF-8 bytes an activity label may
/// hold in a presence state's extension region, the display name a matched
/// app or media title gives ("Counter-Strike 2"). Bound class: ephemeral
/// signed presence data. Nothing frees it because nothing stores it -- the
/// state expires with presence, and an over-long label is truncated locally
/// before signing or refused at shape validation.
pub const PRESENCE_ACTIVITY_LABEL_BYTES: usize = 96;
/// Exact maximum canonical `PresenceStateUnsigned`: V1 byte + 32-byte room,
/// account and device ids + five-byte device generation + 16-byte
/// incarnation + ten-byte sequence + flags byte + ten-byte creation time =
/// 139, then its extension region = 139 + 256 = 395.
pub const PRESENCE_STATE_UNSIGNED_BYTES: usize =
    1 + 3 * 32 + 5 + 16 + 10 + 1 + 10 + PRESENCE_STATE_EXTENSION_BYTES;
/// Exact maximum canonical `SignedPresenceState`: V1 byte + unsigned +
/// 64-byte device signature = 460. Inside it an empty region takes its one
/// zero length byte, which a full region's bound already covers.
pub const SIGNED_PRESENCE_STATE_BYTES: usize = 1 + PRESENCE_STATE_UNSIGNED_BYTES + 64;
/// `PresenceState` carries at most this many signed states per frame (plan
/// slice S44a).
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_SCOPED_SESSION_PRESENCE_STATES: usize = 32;
const _: () = assert!(
    ROOM_SCOPED_SESSION_PRESENCE_STATES < 1 << 7,
    "a full presence state list's length prefix must be exactly one Postcard varint byte"
);
/// Exact maximum canonical `PresenceState` frame: V1 byte + tag byte +
/// 32-byte topic + one-byte length prefix + 32 maximal signed states =
/// 1 + 1 + 32 + 1 + 32 * 460 = 14,755.
pub const ROOM_SCOPED_SESSION_PRESENCE_STATE_FRAME_BYTES: usize =
    1 + 1 + 32 + 1 + ROOM_SCOPED_SESSION_PRESENCE_STATES * SIGNED_PRESENCE_STATE_BYTES;
/// Exact maximum canonical `PresenceRequest` frame: V1 byte + tag byte +
/// 32-byte topic + `with_last_seen` byte + an optional 32-byte account
/// cursor (tag byte and id) = 68.
pub const ROOM_SCOPED_SESSION_PRESENCE_REQUEST_FRAME_BYTES: usize = 1 + 1 + 32 + 1 + 1 + 32;
/// P-PRESENCE-SCALE: exact maximum canonical `PresenceRequestEnd` frame: V1
/// byte + tag byte + 32-byte topic + an optional 32-byte account cursor = 67.
pub const ROOM_SCOPED_SESSION_PRESENCE_REQUEST_END_FRAME_BYTES: usize = 1 + 1 + 32 + 1 + 32;
/// P-PRESENCE-SCALE D1: exact maximum canonical `PresencePush` frame: V1
/// byte + tag byte + 32-byte topic + one-byte length prefix + 32 entries of a
/// maximal signed state and a two-byte round = 1 + 1 + 32 + 1 + 32 * 462 =
/// 14,819.
pub const ROOM_SCOPED_SESSION_PRESENCE_PUSH_FRAME_BYTES: usize = 1
    + 1
    + 32
    + 1
    + ROOM_SCOPED_SESSION_PRESENCE_STATES
        * (SIGNED_PRESENCE_STATE_BYTES + ROOM_SCOPED_SESSION_GOSSIP_ROUND_BYTES);
/// P-PRESENCE-SCALE D1: a `PresenceQuery` names at most this many accounts,
/// the member-list rows a screen shows.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_SCOPED_SESSION_PRESENCE_QUERY_ACCOUNTS: usize = 64;
const _: () = assert!(
    ROOM_SCOPED_SESSION_PRESENCE_QUERY_ACCOUNTS < 1 << 7,
    "a full presence query's length prefix must be exactly one Postcard varint byte"
);
/// Exact maximum canonical `PresenceQuery` frame: V1 byte + tag byte +
/// 32-byte topic + one-byte length prefix + 64 account ids = 2,083.
pub const ROOM_SCOPED_SESSION_PRESENCE_QUERY_FRAME_BYTES: usize =
    1 + 1 + 32 + 1 + ROOM_SCOPED_SESSION_PRESENCE_QUERY_ACCOUNTS * 32;
/// Exact maximum canonical `PresenceQueryAnswer` frame: V1 byte + tag byte +
/// 32-byte topic + five-byte online count + one-byte length prefix + 64
/// account ids = 2,088.
pub const ROOM_SCOPED_SESSION_PRESENCE_QUERY_ANSWER_FRAME_BYTES: usize =
    1 + 1 + 32 + 5 + 1 + ROOM_SCOPED_SESSION_PRESENCE_QUERY_ACCOUNTS * 32;

/// Plan slice S44a (ADR 0055 decision 82): a device repeats its typing
/// signal at most this often while its user types.
pub const TYPING_REPEAT_MS: u64 = 5_000;
/// A receiver shows a typing signal this long after its receipt, unless a
/// STOPPED signal ends it first.
pub const TYPING_DISPLAY_MS: u64 = 8_000;
/// The oldest a signed typing signal may be and still count as fresh.
///
/// bound: object -- one time window or age; nothing accumulates.
pub const TYPING_MAX_AGE_MS: u64 = 30_000;
/// A receiver accepts a typing signal (other than STOPPED) from one account
/// at most once per this interval; a dropped signal is not forwarded.
pub const TYPING_MIN_ACCEPT_INTERVAL_MS: u64 = 2_500;
/// A receiver holds at most this many typers per channel.
///
/// bound: live -- a live set; removing an item frees its place.
pub const TYPING_MAX_HELD_PER_CHANNEL: usize = 32;
const _: () = assert!(
    TYPING_MIN_ACCEPT_INTERVAL_MS < TYPING_REPEAT_MS
        && TYPING_REPEAT_MS < TYPING_DISPLAY_MS
        && TYPING_DISPLAY_MS < TYPING_MAX_AGE_MS,
    "a repeated typing signal must pass the rate limit and arrive before the last one expires"
);
/// Exact maximum canonical `TypingSignalUnsigned`: V1 byte + 32-byte room,
/// channel, account and device ids + five-byte device generation + flags
/// byte + ten-byte creation time = 145.
pub const TYPING_SIGNAL_UNSIGNED_BYTES: usize =
    1 + 4 * 32 + 5 + 1 + 10 + crate::limits::SMALL_EXTENSION_BYTES;
/// Exact maximum canonical `SignedTypingSignal`: V1 byte + unsigned + 64-byte
/// device signature = 210.
pub const SIGNED_TYPING_SIGNAL_BYTES: usize = 1 + TYPING_SIGNAL_UNSIGNED_BYTES + 64 + 1;
/// Exact maximum canonical `Typing` frame: V1 byte + tag byte + 32-byte
/// topic + one maximal signed signal = 244.
pub const ROOM_SCOPED_SESSION_TYPING_FRAME_BYTES: usize = 1 + 1 + 32 + SIGNED_TYPING_SIGNAL_BYTES;
/// P-PRESENCE-SCALE D2: a device tells its session peers the channel it
/// views again this often while it stays open.
pub const VIEWING_RENEWAL_MS: u64 = 60_000;
/// A receiver forgets a peer's viewing notice this long after it came, two
/// and a half renewals, unless a newer one replaced it first.
pub const VIEWING_EXPIRY_MS: u64 = 150_000;
const _: () = assert!(
    VIEWING_RENEWAL_MS < VIEWING_EXPIRY_MS,
    "a viewing notice must outlive its renewal"
);
/// Exact maximum canonical `Viewing` frame: V1 byte + tag byte + 32-byte
/// topic + an optional 32-byte channel id = 67.
pub const ROOM_SCOPED_SESSION_VIEWING_FRAME_BYTES: usize = 1 + 1 + 32 + 1 + 32;
/// Exact canonical `ViewersQuery` frame: V1 byte + tag byte + 32-byte topic
/// = 34.
pub const ROOM_SCOPED_SESSION_VIEWERS_QUERY_FRAME_BYTES: usize = 1 + 1 + 32;
/// P-PRESENCE-SCALE D2: a `Viewers` answer names at most this many accounts.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_SCOPED_SESSION_VIEWERS: usize = 16;
const _: () = assert!(
    ROOM_SCOPED_SESSION_VIEWERS < 1 << 7,
    "a full viewer list's length prefix must be exactly one Postcard varint byte"
);
/// Exact maximum canonical `Viewers` frame: V1 byte + tag byte + 32-byte
/// topic + one-byte length prefix + 16 account ids = 547.
pub const ROOM_SCOPED_SESSION_VIEWERS_FRAME_BYTES: usize =
    1 + 1 + 32 + 1 + ROOM_SCOPED_SESSION_VIEWERS * 32;
/// Yapps realtime: an `AppLivePeers` answer names at most this many accounts.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_SCOPED_SESSION_APP_LIVE_PEERS: usize = 16;
const _: () = assert!(
    ROOM_SCOPED_SESSION_APP_LIVE_PEERS < 1 << 7,
    "a full live peer list's length prefix must be exactly one Postcard varint byte"
);
/// Exact canonical `AppLive` frame: V1 byte + tag byte + 32-byte channel id +
/// 16-byte instance + 16-byte live id + flag byte = 67.
pub const ROOM_SCOPED_SESSION_APP_LIVE_FRAME_BYTES: usize = 1 + 1 + 32 + 16 + 16 + 1;
/// Exact canonical `AppLiveQuery` frame: V1 byte + tag byte + 32-byte channel
/// id + 16-byte instance = 50.
pub const ROOM_SCOPED_SESSION_APP_LIVE_QUERY_FRAME_BYTES: usize = 1 + 1 + 32 + 16;
/// Exact maximum canonical `AppLivePeers` frame: V1 byte + tag byte + 32-byte
/// channel id + 16-byte instance + one-byte length prefix + 16 account ids =
/// 563.
pub const ROOM_SCOPED_SESSION_APP_LIVE_PEERS_FRAME_BYTES: usize =
    1 + 1 + 32 + 16 + 1 + ROOM_SCOPED_SESSION_APP_LIVE_PEERS * 32;
/// Maximum canonical `AppLiveData` frame: V1 byte + tag byte + one maximal
/// app frame.
pub const ROOM_SCOPED_SESSION_APP_LIVE_DATA_FRAME_BYTES: usize =
    1 + 1 + crate::app_realtime::APP_REALTIME_FRAME_BYTES;
const _: () = assert!(
    ROOM_SCOPED_SESSION_APP_LIVE_FRAME_BYTES <= ROOM_SCOPED_SESSION_FRAME_BYTES
        && ROOM_SCOPED_SESSION_APP_LIVE_QUERY_FRAME_BYTES <= ROOM_SCOPED_SESSION_FRAME_BYTES
        && ROOM_SCOPED_SESSION_APP_LIVE_PEERS_FRAME_BYTES <= ROOM_SCOPED_SESSION_FRAME_BYTES
        && ROOM_SCOPED_SESSION_APP_LIVE_DATA_FRAME_BYTES <= ROOM_SCOPED_SESSION_FRAME_BYTES,
    "every app live frame must fit the scoped session frame budget"
);
/// P-PRESENCE-SCALE D4: exact canonical `MentionNotice` frame: V1 byte + tag
/// byte + 32-byte channel topic + 32-byte operation id = 66.
pub const ROOM_SCOPED_SESSION_MENTION_NOTICE_FRAME_BYTES: usize = 1 + 1 + 32 + 32;
/// P-PRESENCE-SCALE D4: a message's author notifies at most this many
/// mentioned accounts.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MENTION_NOTICE_ACCOUNTS: usize = 8;
/// P-PRESENCE-SCALE D4: and at most this many devices of each.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MENTION_NOTICE_DEVICES_PER_ACCOUNT: usize = 5;
/// P-ATTACHMENT-SWARM: an `ObjectHave` notice names at most this many
/// attachment content ids.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_SCOPED_SESSION_OBJECT_HAVE_OBJECTS: usize = 16;
const _: () = assert!(
    ROOM_SCOPED_SESSION_OBJECT_HAVE_OBJECTS < 1 << 7,
    "a full object list's length prefix must be exactly one Postcard varint byte"
);
/// Soundboard: a `SoundHave` notice names at most this many sounds.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_SCOPED_SESSION_SOUND_HAVE_SOUNDS: usize = 16;
const _: () = assert!(
    ROOM_SCOPED_SESSION_SOUND_HAVE_SOUNDS < 1 << 7,
    "a full sound list's length prefix must be exactly one Postcard varint byte"
);
/// Exact maximum canonical `SoundHave` frame: V1 byte + tag byte + 32-byte
/// Space topic + one-byte length prefix + 16 (32-byte sound id + 32-byte
/// content id) pairs = 1,059.
pub const ROOM_SCOPED_SESSION_SOUND_HAVE_FRAME_BYTES: usize =
    1 + 1 + 32 + 1 + ROOM_SCOPED_SESSION_SOUND_HAVE_SOUNDS * (32 + 32);
/// Exact maximum canonical `ObjectHave` frame: V1 byte + tag byte + 32-byte
/// channel topic + one-byte length prefix + 16 content ids = 547.
pub const ROOM_SCOPED_SESSION_OBJECT_HAVE_FRAME_BYTES: usize =
    1 + 1 + 32 + 1 + ROOM_SCOPED_SESSION_OBJECT_HAVE_OBJECTS * 32;
const _: () = assert!(
    ROOM_SCOPED_SESSION_PRESENCE_STATE_FRAME_BYTES <= ROOM_SCOPED_SESSION_FRAME_BYTES
        && ROOM_SCOPED_SESSION_PRESENCE_REQUEST_FRAME_BYTES <= ROOM_SCOPED_SESSION_FRAME_BYTES
        && ROOM_SCOPED_SESSION_PRESENCE_REQUEST_END_FRAME_BYTES <= ROOM_SCOPED_SESSION_FRAME_BYTES
        && ROOM_SCOPED_SESSION_PRESENCE_PUSH_FRAME_BYTES <= ROOM_SCOPED_SESSION_FRAME_BYTES
        && ROOM_SCOPED_SESSION_PRESENCE_QUERY_FRAME_BYTES <= ROOM_SCOPED_SESSION_FRAME_BYTES
        && ROOM_SCOPED_SESSION_PRESENCE_QUERY_ANSWER_FRAME_BYTES <= ROOM_SCOPED_SESSION_FRAME_BYTES
        && ROOM_SCOPED_SESSION_TYPING_FRAME_BYTES <= ROOM_SCOPED_SESSION_FRAME_BYTES
        && ROOM_SCOPED_SESSION_OBJECT_HAVE_FRAME_BYTES <= ROOM_SCOPED_SESSION_FRAME_BYTES
        && ROOM_SCOPED_SESSION_SOUND_HAVE_FRAME_BYTES <= ROOM_SCOPED_SESSION_FRAME_BYTES
        && ROOM_SCOPED_SESSION_VIEWING_FRAME_BYTES <= ROOM_SCOPED_SESSION_FRAME_BYTES
        && ROOM_SCOPED_SESSION_VIEWERS_QUERY_FRAME_BYTES <= ROOM_SCOPED_SESSION_FRAME_BYTES
        && ROOM_SCOPED_SESSION_VIEWERS_FRAME_BYTES <= ROOM_SCOPED_SESSION_FRAME_BYTES
        && ROOM_SCOPED_SESSION_MENTION_NOTICE_FRAME_BYTES <= ROOM_SCOPED_SESSION_FRAME_BYTES,
    "every presence, typing, viewing and mention frame must fit the scoped session frame budget"
);

/// P-PRESENCE-SCALE section 3: the extension region cap of a member profile
/// card, which carries its photo's hash.
pub const ROOM_MEMBER_PROFILE_CARD_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;
/// Exact maximum canonical `RoomMemberProfileCardUnsigned`: V1 byte + 32-byte
/// room, account and manifest ids + five-byte manifest generation + 32-byte
/// signer device id + five-byte signer generation + 32-byte signer key +
/// eight-byte profile revision (at most `MAX_JS_SAFE_INTEGER`) + display name
/// (two-byte length prefix and 128 bytes) + ten-byte issue time = 319, then
/// its extension region = 319 + 256 = 575.
pub const ROOM_MEMBER_PROFILE_CARD_UNSIGNED_BYTES: usize = 1
    + 3 * 32
    + 5
    + 32
    + 5
    + 32
    + 8
    + 2
    + DISPLAY_NAME_BYTES
    + 10
    + ROOM_MEMBER_PROFILE_CARD_EXTENSION_BYTES;
/// Exact maximum canonical `RoomMemberProfileCard`: V1 byte + unsigned +
/// 64-byte device signature = 640.
pub const ROOM_MEMBER_PROFILE_CARD_BYTES: usize = 1 + ROOM_MEMBER_PROFILE_CARD_UNSIGNED_BYTES + 64;
/// `MemberProfiles` carries at most this many cards per frame.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_SCOPED_SESSION_MEMBER_PROFILE_CARDS: usize = 8;
const _: () = assert!(
    ROOM_SCOPED_SESSION_MEMBER_PROFILE_CARDS < 1 << 7,
    "a full member profile card list's length prefix must be exactly one Postcard varint byte"
);
/// Exact maximum canonical `MemberProfiles` frame: V1 byte + tag byte +
/// 32-byte topic + one-byte length prefix + eight maximal cards =
/// 1 + 1 + 32 + 1 + 8 * 640 = 5,155.
pub const ROOM_SCOPED_SESSION_MEMBER_PROFILES_FRAME_BYTES: usize =
    1 + 1 + 32 + 1 + ROOM_SCOPED_SESSION_MEMBER_PROFILE_CARDS * ROOM_MEMBER_PROFILE_CARD_BYTES;
/// P-PRESENCE-SCALE section 3: a `MemberCardsRequest` names at most this
/// many accounts, the rows a screen shows.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_SCOPED_SESSION_MEMBER_CARDS_WANTED: usize = 64;
const _: () = assert!(
    ROOM_SCOPED_SESSION_MEMBER_CARDS_WANTED < 1 << 7,
    "a full wanted-card list's length prefix must be exactly one Postcard varint byte"
);
/// Exact maximum canonical `MemberCardsRequest` frame: V1 byte + tag byte +
/// 32-byte topic + one-byte length prefix + 64 entries of a 32-byte account
/// id, a five-byte manifest generation, a ten-byte held revision and the
/// ten-byte held invite seal time (#150) = 1 + 1 + 32 + 1 + 64 * 57 = 3,683.
pub const ROOM_SCOPED_SESSION_MEMBER_CARDS_REQUEST_FRAME_BYTES: usize =
    1 + 1 + 32 + 1 + ROOM_SCOPED_SESSION_MEMBER_CARDS_WANTED * (32 + 5 + 10 + 10);
const _: () = assert!(
    ROOM_SCOPED_SESSION_MEMBER_PROFILES_FRAME_BYTES <= ROOM_SCOPED_SESSION_FRAME_BYTES
        && ROOM_SCOPED_SESSION_MEMBER_CARDS_REQUEST_FRAME_BYTES <= ROOM_SCOPED_SESSION_FRAME_BYTES,
    "every member profile frame must fit the scoped session frame budget"
);
/// R-FRIEND-1: exact maximum canonical `MemberInviteResponse` frame: V1
/// byte + tag byte + 16-byte nonce + `Some` byte + two-byte length prefix +
/// a friend invite's largest HubCard = 1 + 1 + 16 + 1 + 2 + 2,048 = 2,069.
pub const ROOM_SCOPED_SESSION_MEMBER_INVITE_RESPONSE_FRAME_BYTES: usize =
    1 + 1 + 16 + 1 + 2 + QR_HUB_CARD_PAYLOAD_BYTES;
const _: () = assert!(
    QR_HUB_CARD_PAYLOAD_BYTES >= 1 << 7 && QR_HUB_CARD_PAYLOAD_BYTES < 1 << 14,
    "a full member invite's length prefix must be exactly two Postcard varint bytes"
);
const _: () = assert!(
    ROOM_SCOPED_SESSION_MEMBER_INVITE_RESPONSE_FRAME_BYTES <= ROOM_SCOPED_SESSION_FRAME_BYTES,
    "a member invite response must fit the scoped session frame budget"
);

/// ADR 0055 plan slice S46g (the S46 design's section 6.1): a `TopicPull`
/// asks for at most this many operations in one window, the size of a
/// room's pending buffer, so a window none of whose operations can be
/// admitted yet still fits it.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_SCOPED_SESSION_TOPIC_PULL_WINDOW: usize = 256;
/// One `TopicPull` names at most this many chain tips (one page of them).
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_SCOPED_SESSION_TOPIC_PULL_TIPS: usize = 512;
const _: () = assert!(
    ROOM_SCOPED_SESSION_TOPIC_PULL_TIPS >= 1 << 7 && ROOM_SCOPED_SESSION_TOPIC_PULL_TIPS < 1 << 14,
    "a full tip list's length prefix must be exactly a two-byte Postcard varint"
);
/// Exact maximum canonical `RoomScopedTopicPullTip`: 32-byte chain scope id +
/// 32-byte device id + five-byte generation + ten-byte sequence + 32-byte
/// operation id = 111.
pub const ROOM_SCOPED_SESSION_TOPIC_PULL_TIP_BYTES: usize = 32 + 32 + 5 + 10 + 32;
/// Exact maximum canonical `TopicPull` frame: V1 byte + tag byte + 32-byte
/// topic + part byte + two-byte length prefix and 512 maximal tips +
/// three-byte tips page + last-page flag byte + two-byte window +
/// continuation flag byte + an optional ten-byte `objects_from` + the absent
/// `objects_until`'s byte, which only an `OBJECTS` pull of at most 256 tips
/// carries = 1 + 1 + 32 + 1 + 2 + 512 * 111 + 3 + 1 + 2 + 1 + 11 + 1 =
/// 56,888.
pub const ROOM_SCOPED_SESSION_TOPIC_PULL_FRAME_BYTES: usize = 1
    + 1
    + 32
    + 1
    + 2
    + ROOM_SCOPED_SESSION_TOPIC_PULL_TIPS * ROOM_SCOPED_SESSION_TOPIC_PULL_TIP_BYTES
    + 3
    + 1
    + 2
    + 1
    + 11
    + 1;
/// Exact maximum canonical `TopicPullEnd` frame: V1 byte + tag byte +
/// 32-byte topic + two-byte sent count + complete flag byte = 37.
pub const ROOM_SCOPED_SESSION_TOPIC_PULL_END_FRAME_BYTES: usize = 1 + 1 + 32 + 2 + 1;
const _: () = assert!(
    ROOM_SCOPED_SESSION_TOPIC_PULL_FRAME_BYTES <= ROOM_SCOPED_SESSION_FRAME_BYTES
        && ROOM_SCOPED_SESSION_TOPIC_PULL_END_FRAME_BYTES <= ROOM_SCOPED_SESSION_FRAME_BYTES,
    "every topic pull frame must fit the scoped session frame budget"
);

/// Plan milestone M12 (ADR 0055 decisions 19 and 48): maximum canonical
/// `VoiceLinkHello` core: V1 byte + 32-byte room, channel, account and device
/// ids + five-byte device generation + 32-byte manifest id + 32-byte signing
/// key + 16-byte join id + 32-byte nonce + two ten-byte times = 266, plus the
/// 1,024-byte frame extension region.
pub const VOICE_LINK_HELLO_BYTES: usize =
    1 + 4 * 32 + 5 + 32 + 32 + 16 + 32 + 10 + 10 + crate::limits::FRAME_EXTENSION_BYTES;
/// Maximum canonical `VoiceLinkTranscript`: V1 byte + two hellos, each with
/// its own extension region.
pub const VOICE_LINK_TRANSCRIPT_BYTES: usize = 1 + 2 * VOICE_LINK_HELLO_BYTES;
/// Maximum canonical `VoiceLinkProofUnsigned` core: V1 byte + role byte +
/// 32-byte transcript digest + 32-byte exporter binding = 66, plus the
/// 1,024-byte frame extension region.
pub const VOICE_LINK_PROOF_UNSIGNED_BYTES: usize =
    1 + 1 + 32 + 32 + crate::limits::FRAME_EXTENSION_BYTES;
/// Maximum canonical `SignedVoiceLinkProof`: V1 byte + unsigned proof (with
/// its extension region) + 64-byte device signature.
pub const VOICE_LINK_PROOF_BYTES: usize = 1 + VOICE_LINK_PROOF_UNSIGNED_BYTES + 64 + 1;
/// Maximum canonical `VoiceLinkReady` core: V1 byte + 32-byte transcript
/// digest = 33, plus the 1,024-byte frame extension region.
pub const VOICE_LINK_READY_BYTES: usize = 1 + 32 + crate::limits::FRAME_EXTENSION_BYTES;
/// Soundboard: the extension region cap of a `SoundboardPlay`. Even fields
/// only, so an older reader keeps them. Field 2, a personal sound's reference
/// (clip reference, bounded name and emoji: at most 190 bytes with its entry
/// header), fits with room for later fields.
pub const SOUNDBOARD_PLAY_EXTENSION_BYTES: usize = 256;
/// The largest extension region a play is signed with. 0.0.2 reads at most
/// this much and closes the call's link on a longer one, so a longer personal
/// sound name is shortened before it is signed.
pub const SOUNDBOARD_PLAY_SENT_EXTENSION_BYTES: usize = 128;
const _: () = assert!(
    SOUNDBOARD_PLAY_SENT_EXTENSION_BYTES <= SOUNDBOARD_PLAY_EXTENSION_BYTES,
    "this build must read the plays it signs"
);
/// Exact maximum canonical `SoundboardPlayUnsigned` core: V1 byte + the scope
/// (code byte, a Space's 32-byte room and 32-byte channel, a direct call's
/// 16-byte session) + 32-byte sender account and device + five-byte device
/// generation + 16-byte run id + ten-byte sequence and creation time + the
/// pack reference (three-byte open code and 32-byte room) + the sound
/// reference (three-byte open code, three-byte default id, 32-byte Space
/// operation id) = 260, plus [`SOUNDBOARD_PLAY_EXTENSION_BYTES`]. The two
/// open registry codes are priced at a `u16`'s longest varint, so a future
/// code cannot overflow the bound.
pub const SOUNDBOARD_PLAY_UNSIGNED_BYTES: usize = 1
    + (1 + 32 + 32 + 16)
    + 32
    + 32
    + 5
    + 16
    + 10
    + 10
    + (3 + 32)
    + (3 + 3 + 32)
    + SOUNDBOARD_PLAY_EXTENSION_BYTES;
/// Exact maximum canonical `SoundboardPlay`: V1 byte + its unsigned body +
/// 64-byte device signature = 581.
pub const SOUNDBOARD_PLAY_BYTES: usize = 1 + SOUNDBOARD_PLAY_UNSIGNED_BYTES + 64;
/// Exact maximum canonical `VoiceLinkFrame`: V1 byte + tag byte + the largest
/// kind's body, a stream control carrying a maximal stream info = 1,085. A
/// video key carrying one maximal signed media key grant
/// (`MEDIA_KEY_GRANT_SIGNED_BYTES`, 689) is smaller.
pub const VOICE_LINK_FRAME_BYTES: usize = 1 + 1 + STREAM_CONTROL_BYTES;
/// P-VOICE-FORWARDERS: the extension region cap of a voice link frame. A
/// forward attachment's core (tag byte and ten-byte generation) beside it
/// stays inside [`VOICE_LINK_FRAME_BYTES`].
pub const VOICE_LINK_FRAME_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;
const _: () = assert!(
    1 + 1 + 10 + VOICE_LINK_FRAME_EXTENSION_BYTES <= VOICE_LINK_FRAME_BYTES,
    "a forward attachment with a full region must fit the voice link frame budget"
);
const _: () = assert!(
    1 + 1 + SOUNDBOARD_PLAY_BYTES <= VOICE_LINK_FRAME_BYTES,
    "a soundboard play must fit the voice link frame budget"
);
const _: () = assert!(
    VOICE_LINK_HELLO_BYTES <= AUDIO_SESSION_BODY_BYTES
        && VOICE_LINK_PROOF_BYTES <= AUDIO_SESSION_BODY_BYTES
        && VOICE_LINK_READY_BYTES <= AUDIO_SESSION_BODY_BYTES
        && VOICE_LINK_FRAME_BYTES <= AUDIO_SESSION_BODY_BYTES,
    "every voice link body must fit the live-audio frame budget it travels under"
);
/// Longest lifetime a `VoiceLinkHello` may state.
pub const VOICE_LINK_HELLO_TTL_MS: u64 = 30_000;
/// How often each side of a voice link rotates its outgoing media key, well
/// inside one grant's [`MEDIA_KEY_GRANT_LIFETIME_MS`].
pub const VOICE_LINK_KEY_ROTATION_MS: u64 = 60_000;
/// How often each side of a voice link sends a heartbeat.
pub const VOICE_LINK_HEARTBEAT_INTERVAL_MS: u64 = 5_000;
/// How long a voice link waits for any control frame before it counts the
/// peer gone: five missed heartbeats. Longer than the 15 s after which a dead
/// direct path gives way to the relay, so the link outlives the switch, and
/// shorter than the connection's own 30 s.
pub const VOICE_LINK_HEARTBEAT_TIMEOUT_MS: u64 = 5 * VOICE_LINK_HEARTBEAT_INTERVAL_MS;

/// T13 (`docs/design/screen-share.md`): exact maximum canonical
/// `StreamControl`: tag byte + track byte + the largest kind's body, a stream
/// info = 1 + 1 + 1,081 = 1,083. Its core is the generation's ten-byte varint,
/// the sound byte, a one-byte encoding count and three maximal `EncodingInfo`s
/// of 271 bytes each = 813; its own extension region is 256. A maximal
/// `EncodingInfo` is its 15-byte core (id, a three-byte codec, width, height,
/// fps, a three-byte bitrate and temporal layers) plus a 256-byte extension
/// region.
pub const STREAM_CONTROL_BYTES: usize = 1 + 1 + 10 + 1 + 1 + 3 * 271 + SMALL_EXTENSION_BYTES;
/// Drawing on a shared screen: the most points one stroke batch carries. A
/// maximal relayed batch (drawer, colour, generation, stroke id, width, end,
/// 64 three-byte-varint points and the sharer's 64-byte signature) stays
/// under 540 bytes, well inside [`STREAM_CONTROL_BYTES`].
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const DRAW_BATCH_MAX_POINTS: usize = 64;
/// Drawing: the widest line, in thousandths of the shared frame's height.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const DRAW_MAX_WIDTH: u8 = 32;
/// Drawing: the size of the palette the sharer gives each drawer a colour from.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const DRAW_PALETTE_COLORS: usize = 8;
/// Remote control: the most events one input batch carries, the excess
/// dropped. A move costs about ten canonical bytes, so a full batch of moves
/// stays far inside [`STREAM_CONTROL_BYTES`].
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const CONTROL_BATCH_MAX_EVENTS: usize = 32;
/// Remote control: the most UTF-8 bytes of text one event, and one batch,
/// carries.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const CONTROL_TEXT_MAX_BYTES: usize = 256;
/// Remote control: the most characters of text one second carries, and one
/// batch.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const CONTROL_TEXT_MAX_CHARS: usize = 200;
/// Remote control: the most pointer moves one second takes; later moves are
/// coalesced into the newest.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const CONTROL_MOVES_PER_SECOND: u16 = 120;
/// Remote control: the most button and key events one second takes.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const CONTROL_ACTIONS_PER_SECOND: u8 = 30;
/// Remote control: how long a request waits for the sharer's answer.
pub const CONTROL_REQUEST_EXPIRY_MS: u64 = 30_000;
/// Remote control: how long a controller waits after a decline, an expiry or
/// a revoke before it may ask again.
pub const CONTROL_ASK_AGAIN_MS: u64 = 10_000;
/// Remote control: control ends after this long without a remote event.
pub const CONTROL_IDLE_END_MS: u64 = 10 * 60 * 1_000;
/// Remote control: the most canonical bytes one batch may name. A maximal
/// batch of 32 pointer events is 32 * 13 + 20 = 436; text is held to
/// [`CONTROL_TEXT_MAX_BYTES`], so the whole stays under 720.
pub const CONTROL_BATCH_BYTES: usize = 720;
/// Drawing: the exact maximum canonical `DrawRelayOrigin` the sharer signs:
/// the one-byte version, room, channel and sharer device ids (32 bytes
/// each), the track byte, the drawer (two 32-byte ids), the colour byte, and
/// a maximal stroke batch (a ten-byte generation, a five-byte stroke id, the
/// width and end bytes, a one-byte count and 64 points of two three-byte
/// varints) = 1 + 96 + 1 + 64 + 1 + 402 = 565.
pub const DRAW_RELAY_ORIGIN_BYTES: usize =
    1 + 3 * 32 + 1 + 2 * 32 + 1 + (10 + 5 + 1 + 1 + 1 + 64 * 6);
/// T13: the most ciphertext one video frame carries on its stream, 2 MiB. A
/// bigger frame is dropped and forces a keyframe.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const VIDEO_FRAME_MAX_BYTES: usize = 2 * 1024 * 1024;
/// T13: the fixed header before a video frame's ciphertext on its stream:
/// four magic bytes, two-byte version and codec, the flags byte, the track
/// and encoding bytes, eight-byte share generation, four-byte key epoch,
/// eight-byte sequence and capture time, and the four-byte ciphertext length
/// = 43.
pub const VIDEO_FRAME_HEADER_BYTES: usize = 4 + 2 + 2 + 1 + 1 + 1 + 8 + 4 + 8 + 8 + 4;
/// T13: the most bytes of one canonical `VideoFrameOrigin`: V1 byte + 32-byte
/// room, channel and sharer device ids + five ten-byte integers (generation,
/// sequence, dependency, capture time and Unix capture time) + the track,
/// encoding and temporal bytes + the flags byte + a three-byte codec + the
/// 32-byte payload digest = 186, then the small extension region = 442.
pub const VIDEO_FRAME_ORIGIN_BYTES: usize =
    1 + 3 * 32 + 5 * 10 + 3 + 1 + 3 + 32 + SMALL_EXTENSION_BYTES;
/// T13: what a sealed video frame adds to its payload: the origin's two-byte
/// length, the origin, the sharer's 64-byte signature and the AEAD tag = 524.
pub const VIDEO_FRAME_ENVELOPE_BYTES: usize =
    2 + VIDEO_FRAME_ORIGIN_BYTES + 64 + PAYLOAD_AEAD_TAG_BYTES;
/// T13: the most bytes of one encoded video frame's payload.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const VIDEO_FRAME_PAYLOAD_MAX_BYTES: usize = VIDEO_FRAME_MAX_BYTES - VIDEO_FRAME_ENVELOPE_BYTES;
/// T13: the most unidirectional streams one voice link or live-audio
/// connection lets its peer hold open at once, one per frame of a share's
/// video or sound in flight. A stream's place comes back about a round trip
/// after it opens, so a 600 ms round trip at 50 sound and 60 video frames a
/// second holds about 66 at once; twice that leaves room for keyframes,
/// which hold theirs for several round trips. Every other protocol allows
/// none.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const STREAM_MAX_UNI_STREAMS: u32 = 128;
/// T13: the most stream data one voice link or live-audio connection
/// buffers unread, all its streams together, 48 MiB: sixteen 2 MiB keyframes
/// plus headroom, far above the bandwidth-delay product of a 6 Mbit/s share
/// at a 600 ms round trip (450 KB). Without it every one of
/// [`STREAM_MAX_UNI_STREAMS`] streams could fill its own window. Raised from
/// [`CONNECTION_RECEIVE_WINDOW_BYTES`] only once the connection's handshake
/// authenticated its peer.
pub const STREAM_CONNECTION_RECEIVE_WINDOW_BYTES: u32 = 48 * 1024 * 1024;
/// The most stream data any connection buffers unread, all its streams
/// together, until its protocol raises it after authenticating the peer
/// (BE-01): 16 MiB. One stream's own window is 1.25 MB, the bandwidth-delay
/// product of 100 Mbit/s at a 100 ms round trip, so a stream moves at most
/// 1.25 MB per round trip; 16 MiB is more than thirteen of them, past what
/// any protocol moves at once (a blob connection serves at most eight
/// streams), so it never slows a transfer: across streams it still allows
/// about 168 MB/s at 100 ms and 56 MB/s at 300 ms, far above any relay.
/// Without it the QUIC default leaves the connection itself unbounded.
pub const CONNECTION_RECEIVE_WINDOW_BYTES: u32 = 16 * 1024 * 1024;
/// T13: the most children one node of a screen share's relay tree feeds.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const STREAM_MAX_CHILDREN: u8 = 8;
/// T13: the most hops from a sharer to a viewer of its relay tree.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const STREAM_MAX_DEPTH: u8 = 4;
/// T13: the largest width or height a screen share announces.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const VIDEO_MAX_DIMENSION: u16 = 4_096;
/// T13: the highest frame rate a screen share announces.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const VIDEO_MAX_FPS: u8 = 60;

/// Transcript bound of `MessageType::RoomSync`, which the channel key-grant
/// signature and AAD domains bind.
pub const ROOM_SYNC_BODY_BYTES: usize = DEVICE_SYNC_CONTROL_BODY_BYTES;
pub const INLINE_HUB_CARD_BYTES: usize = 65_536;
/// Decision 2026-10-13: the most bytes a friend request's preview of its sender's photo may take
/// (`crate::profile_avatar::inspect_request_preview`), a thumbnail, so a request a stranger
/// leaves in an offline recipient's mailbox stays small. A contact gets the full photo by
/// reference once the request is accepted.
pub const FRIEND_SMALL_AVATAR_BYTES: usize = 4_096;
/// Decision 2026-10-13: the most pixels a friend request's preview may have a side.
///
/// bound: object -- the size of one item; nothing accumulates.
pub const FRIEND_SMALL_AVATAR_MAX_DIMENSION: u32 = 96;
pub const CONTENT_CONTROL_BODY_BYTES: usize = 65_536;
pub const CONTENT_FILE_NAME_BYTES: usize = 255;
pub const AUDIO_CONTROL_BODY_BYTES: usize = 8_192;
pub const AUDIO_CONTROL_TTL_MS: u64 = 120_000;
/// The longest signed call lifetime a reader accepts. This is the wire
/// ceiling, not the product cap: it is raised now, before the 0.0.2 tag, so a
/// later authoring change needs no compatibility path. A dead call ends much
/// sooner, on its link's liveness checks.
///
/// bound: object -- one time window or age; nothing accumulates.
pub const AUDIO_MAX_DURATION_MS: u64 = 7 * 24 * 60 * 60_000;
/// The longest DM call this build authors: decision 2026-10-24, a day.
/// Authoring and the UI use this; readers accept any signed lifetime up to
/// [`AUDIO_MAX_DURATION_MS`].
///
/// bound: object -- one time window or age; nothing accumulates.
pub const AUDIO_AUTHORING_MAX_DURATION_MS: u64 = 24 * 60 * 60_000;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const AUDIO_CHANNELS: u16 = 1;
pub const AUDIO_SAMPLE_RATE_HZ: u32 = 48_000;
pub const AUDIO_FRAME_DURATION_MS: u16 = 20;
pub const AUDIO_MIN_BITRATE_BPS: u32 = 16_000;
/// bound: object -- the size of one item; nothing accumulates.
pub const AUDIO_MAX_BITRATE_BPS: u32 = 96_000;
pub const AUDIO_SESSION_BODY_BYTES: usize = 8_192;
pub const AUDIO_RECEIVER_REPORT_INTERVAL_MIN_MS: u16 = 500;
/// bound: object -- one time window or age; nothing accumulates.
pub const AUDIO_RECEIVER_REPORT_INTERVAL_MAX_MS: u16 = 500;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const AUDIO_RECEIVER_REPORT_FRAMES: u16 = 25;
/// The most frames a receiver report says its playout holds: NetEq's 500 ms delay ceiling.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const AUDIO_JITTER_BUFFER_FRAMES: u16 = 25;
pub const AUDIO_RECEIVER_REPORT_JITTER_US: u32 = 1_000_000;

/// bound: live -- live members or devices; freed when one leaves or is removed.
pub const ACTIVE_DEVICES: usize = 32;
/// Per-account network work budget. All active manifest entries are eligible;
/// this limits simultaneous work, independently of the 32-entry wire capacity.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ACCOUNT_DEVICE_NETWORK_CONCURRENCY: usize = 5;
const _: () = assert!(ACCOUNT_DEVICE_NETWORK_CONCURRENCY < ACTIVE_DEVICES);
/// bound: live -- live members or devices; freed when one leaves or is removed.
pub const RECIPIENT_SLOTS: usize = ACTIVE_DEVICES;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const GOVERNANCE_HEADS_PARENTS: usize = 32;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ACCOUNT_OPERATION_CAUSAL_REFS: usize = 32;
/// ADR 0055 plan slice S37a, decision 61; decision 2026-11-23: bound on the live
/// incarnations one account's Space directory lists. Local admission refuses to create or join
/// past it with a clear error; sync is never refused. If an old or racing sibling nevertheless
/// pushes more, the reduction keeps the newest entries and reports the rest as overflow, which
/// the app surfaces to the user instead of hiding it.
///
/// bound: live -- follows the live Spaces and member devices; freed on leave.
pub const SPACE_DIRECTORY_ROOMS: usize = 1_024;
/// The most live members of a Space. Checked only by the device that adds a
/// member (the invite, link or request issuer); never a governance verdict,
/// so concurrent issuers may overshoot by a few.
///
/// bound: live -- live members or devices; freed when one leaves or is removed.
pub const MAX_SPACE_MEMBERS: usize = 5_000;
/// The most live members of a group. Checked only by the device that adds a
/// member (the invite, link or request issuer); never a governance verdict,
/// so concurrent issuers may overshoot by a few.
/// A group runs on the Space engine (audience keys, latest-state governance, no per-member
/// fan-out records), so a member costs what a Space member costs; 1,000 matches Signal.
///
/// bound: live -- live members or devices; freed when one leaves or is removed.
pub const MAX_GROUP_MEMBERS: usize = 1_000;
/// Bound on the member device endpoint hints one `SPACE_DIRECTORY_JOINED`
/// record carries (hints only, never authority).
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const SPACE_DIRECTORY_BOOTSTRAP_HINTS: usize = 4;
/// Exact maximum canonical `SPACE_DIRECTORY_JOINED` body: V1 byte + 32-byte
/// room + 32-byte membership incarnation + one-byte Postcard varint length
/// prefix + up to four (32-byte account, 32-byte endpoint) hints = 1 + 32 +
/// 32 + 1 + 4 * 64 = 322.
pub const SPACE_DIRECTORY_JOINED_BYTES: usize =
    1 + 32 + 32 + 1 + SPACE_DIRECTORY_BOOTSTRAP_HINTS * 64;
/// Exact canonical `SPACE_DIRECTORY_LEFT` body: V1 byte + 32-byte room +
/// 32-byte membership incarnation + one closed reason byte = 66.
pub const SPACE_DIRECTORY_LEFT_BYTES: usize = 1 + 32 + 32 + 1;
/// Exact maximum canonical `SpaceDirectoryView`: 32-byte room + 32-byte
/// membership incarnation + one-byte length prefix + up to four 64-byte
/// hints + maximum u64 varint = 32 + 32 + 1 + 4 * 64 + 10 = 331.
pub const SPACE_DIRECTORY_VIEW_BYTES: usize =
    32 + 32 + 1 + SPACE_DIRECTORY_BOOTSTRAP_HINTS * 64 + 10;
const _: () = assert!(
    SPACE_DIRECTORY_BOOTSTRAP_HINTS < 128
        && SPACE_DIRECTORY_JOINED_BYTES <= ACCOUNT_OPERATION_BODY_BYTES
        && SPACE_DIRECTORY_ROOMS * SPACE_DIRECTORY_VIEW_BYTES <= ACCOUNT_VIEW_SNAPSHOT_BYTES,
    "the Space directory must fit an account operation body and the account view"
);
/// P-ACCOUNT-LOG AL4: the most source selectors one `ACCOUNT_CHECKPOINT` covers, far above
/// the active devices of an account plus their recent generations.
///
/// bound: live -- selectors of active devices and of writers still covered; H22 retires revoked
/// selectors, so nothing grows with the devices ever paired.
pub const ACCOUNT_CHECKPOINT_COVERED_HEADS: usize = 512;
/// H22: the most retired selectors one `ACCOUNT_CHECKPOINT` lists in extension field 3. Covered
/// and retired heads share the checkpoint's one body bound ([`ACCOUNT_CHECKPOINT_BODY_BYTES`]).
///
/// bound: object -- the retirements one checkpoint lists; the rest wait for a later rotation (H22).
pub const ACCOUNT_CHECKPOINT_RETIRED_HEADS: usize = 512;
/// Rule G (AP-5): how far above a device's sticky account-core anchor generation a checkpoint may
/// open. Honest devices stay within it; a device beyond it stops applying newer checkpoints until
/// it is paired again.
///
/// bound: counter -- a generation distance, not a count; a device past it catches up by
/// CORE_GENERATION_CATCH_UP_PER_DAY for each day since its last raise (L17).
pub const CORE_GENERATION_WINDOW: u32 = 1_024;
/// Rule G catch-up (L17): for each whole day since a device last raised its anchor, a checkpoint
/// may open this many generations further above it. A device offline through any number of
/// rotations catches up once it is back, with no re-pair. A compromised sibling would need about
/// 179 years of one device's silence (2^32 / 65,536 per day = 65,536 days) to push that device's
/// generation near `u32::MAX`, which is what the window guards against; online devices raise
/// their anchor all the time, so for them the window stays about [`CORE_GENERATION_WINDOW`].
///
/// The allowance counts wall-clock days, not rotations: a device whose clock runs ahead earns
/// days early (bounded by the same arithmetic), and a device that only sat idle earns them too.
/// Both only widen what a valid checkpoint may open; every other checkpoint rule still holds.
///
/// bound: counter -- a generation distance per day; reaching u32::MAX takes 65,536 days (179 years).
pub const CORE_GENERATION_CATCH_UP_PER_DAY: u32 = 65_536;
/// Rule H (AP-5): the bytes of the bitmap marking covered-head indexes proof-only. One bit per
/// covered head, so it can mark every head a checkpoint may cover.
pub const ACCOUNT_CHECKPOINT_PROOF_ONLY_BITMAP_BYTES: usize =
    ACCOUNT_CHECKPOINT_COVERED_HEADS.div_ceil(8);
/// Exact maximum canonical `ACCOUNT_CHECKPOINT` core: V1 byte + optional previous checkpoint
/// (1 + 32) + two-byte length prefix + 512 covered heads of (32-byte device + u32 varint +
/// u64 varint + 32-byte operation = 79) + u64 varint count + 32-byte digest = 40,526. With the
/// 256-byte extension region that is 40,782 of the 49,152-byte account operation body.
pub const ACCOUNT_CHECKPOINT_BYTES: usize =
    1 + 33 + 2 + ACCOUNT_CHECKPOINT_COVERED_HEADS * (32 + 5 + 10 + 32) + 10 + 32;
/// The whole-body bound of one `ACCOUNT_CHECKPOINT`, unchanged by H22: 40,782 bytes. Its
/// extension region may use whatever the core leaves of it, so a checkpoint covering few
/// selectors can list many retired ones (H22), but the body never grows past this bound.
pub const ACCOUNT_CHECKPOINT_BODY_BYTES: usize = ACCOUNT_CHECKPOINT_BYTES + SMALL_EXTENSION_BYTES;
const _: () = assert!(
    ACCOUNT_CHECKPOINT_COVERED_HEADS < 16_384
        && ACCOUNT_CHECKPOINT_RETIRED_HEADS < 16_384
        && ACCOUNT_CHECKPOINT_BODY_BYTES <= ACCOUNT_OPERATION_BODY_BYTES,
    "an account checkpoint must fit an account operation body"
);
/// bound: history-pending:unowned -- L8: source selectors (device, generation) are never removed,
/// so every device and generation ever paired counts; no lane owns it yet.
pub const TRUSTED_SOURCE_HEADS: usize = 100_000;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ENDPOINT_DIRECT_ADDRESSES: usize = 8;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const RELAY_URLS: usize = 4;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const SYNC_OFFER_DOCUMENTS: usize = 256;
/// bound: live -- concurrent heads; a merge retires them.
pub const DOCUMENT_SYNC_HEADS: usize = 1_024;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const RELATIONSHIP_CAUSAL_PARENTS: usize = 32;
/// Events in one relationship lane (one device generation toward one peer). Fixed: a lane
/// proof carries the whole lane, so this is also the proof's size bound. A lane that fills
/// continues in a new lane epoch (ADR 0065), never by raising this number.
///
/// bound: object -- events in one lane epoch; a full epoch closes and the lane continues in the next
/// (ADR 0065), and pruning keeps only the newest two epochs.
pub const RELATIONSHIP_LANE_EVENTS: usize = 64;
/// bound: live -- L2: a revoked generation's lane heads toward the live incarnations of every
/// pair it wrote in; frozen lanes no longer add to it, and a retired incarnation's lanes are
/// deleted with it (L11).
pub const RELATIONSHIP_LANE_MAP_HEADS: usize = 10_000;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const SPARSE_MERKLE_SIBLINGS: usize = 256;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const RELATIONSHIP_FREEZE_OPENINGS: usize = 3;
/// bound: object -- records one relationship publication carries; nothing accumulates.
pub const RELATIONSHIP_DOCUMENT_RECORDS: usize = 67;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const RELATIONSHIP_STAGING_GOVERNANCE: usize = 512;
/// bound: object -- one lane epoch plus its overflow event; the lane continues in the next epoch.
pub const RELATIONSHIP_LANE_OVERFLOW_EVENTS: usize = 65;
/// bound: live -- live device generations writing toward the peer; a signed removal frees its place
/// (ADR 0065 / ADR 0013).
pub const RELATIONSHIP_SELECTOR_OVERFLOW_SELECTORS: usize = 33;
/// bound: live -- one head per live lane of a live pair; frozen lanes of removed generations
/// are pruned whole (ADR 0065) and retired pairs carry no heads.
pub const TRUSTED_RELATIONSHIP_LANE_HEADS: usize = MAX_RELATIONSHIP_PEERS * 64;
/// The most relationship peers -- friends and pending or ignored requests -- one account holds
/// at once. The store enforces it when it writes a relationship reservation, and it bounds every
/// reader of them: the account view's contacts and peer-governance frontiers and the device
/// catalog's peer summaries. Space members and other peers met without a relationship never count.
///
/// Decision 2026-11-22: a large circle never hits a wall. No action refuses a friend below this
/// representation bound (the old 3,000 soft cap is gone), and it sits over three times above the
/// largest comparable friend cap (5,000). Every per-friend cost is per peer row: one friend's
/// change reduces and writes that friend's row alone (`hub-store` account view rows).
///
/// bound: live -- the user's friend slots (accepted friends and own pending requests); a polite
/// refuse, freed when a friend is removed; strangers' requests have their own window (R1).
pub const MAX_RELATIONSHIP_PEERS: usize = 16_384;
/// Decision 2026-11-22: unanswered requests from others awaiting a local decision. A storage bound
/// on strangers' requests, never a rate; the oldest of the hottest source is forgotten for a
/// newcomer, and every one is forgotten when it expires.
///
/// bound: stranger -- strangers' requests; a polite refuse, freed when a request is answered or
/// expires.
pub const MAX_PENDING_INBOUND_REQUESTS: usize = 4_096;
/// Decision 2026-11-29 (never brick): the live relationship rows one account holds. Strangers
/// never take the user's own capacity: the [`MAX_RELATIONSHIP_PEERS`] friend slots (accepted
/// friends and the user's own pending requests) are the user's, and unanswered inbound requests
/// live only in their own [`MAX_PENDING_INBOUND_REQUESTS`] window beside them. A request takes
/// a friend slot only when it is accepted. Every row, contact, reservation and catalog bound
/// that counts live pairs uses this; the friend-slot refusal uses `MAX_RELATIONSHIP_PEERS`.
///
/// bound: live -- live relationship rows (friend slots plus the strangers' request window); freed
/// when a friend is removed or a request is answered, expires or is forgotten (R1).
pub const MAX_RELATIONSHIP_ROWS: usize = MAX_RELATIONSHIP_PEERS + MAX_PENDING_INBOUND_REQUESTS;
/// The most account documents (account core, notes, activity) one account holds beside its
/// relationship documents; a relationship reservation is refused once they exceed it.
///
/// bound: live -- account documents held now (current core generation, notes, activity); a
/// rotation detaches old core generations (A3/A11).
pub const ACCOUNT_DOCUMENTS_BESIDE_RELATIONSHIPS: usize = 512;
/// bound: live -- the account's documents and its live relationship rows' documents; a retired
/// pair's document is deleted with its last live incarnation (L11).
pub const ACCOUNT_DOCUMENT_FRONTIERS_: usize =
    ACCOUNT_DOCUMENTS_BESIDE_RELATIONSHIPS + MAX_RELATIONSHIP_ROWS;
pub const DISPLAY_NAME_BYTES: usize = 128;
pub const ABOUT_STATUS_BYTES: usize = 4_096;
pub const MANIFEST_PROOF_BYTES: usize = 65_536;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MANIFEST_PROOF_OPERATIONS: usize = 512;
pub const MANIFEST_AUTHORITY_CARRIER_BODY_BYTES: usize = MANIFEST_PROOF_BYTES + 16 * 1024;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ARTIFACT_AUTHORITY_EVIDENCE_SLOTS: usize = 2;
/// bound: history-pending:gov-checkpoint -- L6: root governance grows with every device add,
/// revoke and rotation for life; a ceiling far past real use only postpones the wall. The
/// governance checkpoint lane removes it.
pub const ARTIFACT_AUTHORITY_COMBINED_OPERATIONS: usize = 200_000;
pub const ARTIFACT_AUTHORITY_COMBINED_CLOSURE_BYTES: usize = 128 * 1024 * 1024;
pub const ARTIFACT_AUTHORITY_CARRIER_BODY_BYTES: usize = 262_144;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ARTIFACT_AUTHORITY_PAGE_OPERATIONS: usize = 512;
pub const ARTIFACT_AUTHORITY_PAGE_BODY_BYTES: usize = 262_000;
pub const ARTIFACT_AUTHORITY_SESSION_BYTES: usize = 256 * 1024 * 1024;
pub const CONTROL_PAYLOAD_BYTES: usize = 262_096 + 2 * FRAME_EXTENSION_BYTES;
pub const DEVICE_SYNC_RECORD_PAYLOAD_BYTES: usize = 262_000 + FRAME_EXTENSION_BYTES;
pub const AUTOMERGE_SYNC_MESSAGE_BYTES: usize = 261_900;
pub const CONTENT_TYPE_ASCII_BYTES: usize = 127;
pub const DIRECT_ADDRESS_STRING_BYTES: usize = 256;
pub const RELAY_URL_BYTES: usize = 512;
pub const ERROR_DETAIL_BYTES: usize = 1_024;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const PAIRING_DIRECT_ADDRESSES: usize = 1;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const PAIRING_RELAY_URLS: usize = 1;
pub const PAIRING_SESSION_OFFER_BYTES: usize = 992;
pub const PAIRING_INVITATION_BYTES: usize = 896 + crate::limits::SMALL_EXTENSION_BYTES;
pub const PAIRING_INVITATION_OFFER_BYTES: usize =
    PAIRING_SESSION_OFFER_BYTES + 8 + crate::limits::SMALL_EXTENSION_BYTES;
pub const PAIRING_INVITATION_ACCEPTED_BYTES: usize = 52 + crate::limits::SMALL_EXTENSION_BYTES;
/// Local policy: one X0 delivery attempt is retried for this long before the joiner gives up.
pub const PAIRING_INVITATION_DELIVERY_WINDOW_MS: u64 = 30_000;
/// Local policy: malformed X0 offers for one live code before it ends.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const PAIRING_INVITATION_OFFER_ATTEMPTS: u8 = 3;
pub const PAIRING_QR_PAYLOAD_BYTES: usize = 1_024 + crate::limits::SMALL_EXTENSION_BYTES;
pub const PAIRING_APPROVER_CHALLENGE_BYTES: usize = MANIFEST_PROOF_BYTES + 4_608 + 512;
pub const PAIRING_PRE_AUTHORIZATION_TRANSCRIPT_BYTES: usize =
    PAIRING_SESSION_OFFER_BYTES + PAIRING_APPROVER_CHALLENGE_BYTES + 16;
pub const PAIRING_CONFIRMATION_BYTES: usize = 96 + crate::limits::SMALL_EXTENSION_BYTES;
pub const PAIRING_COMPLETION_BYTES: usize = 64 + crate::limits::SMALL_EXTENSION_BYTES;
pub const PAIRING_AUTHORIZATION_REQUEST_BYTES: usize = 64 + crate::limits::SMALL_EXTENSION_BYTES;
/// T49 comparison bodies, each with the exact canonical body ceiling the codec pins.
pub const PAIRING_COMPARISON_COMMIT_BYTES: usize = 84 + PROFILE_CARD_BYTES + SMALL_EXTENSION_BYTES;
pub const PAIRING_COMPARISON_REVEAL_BYTES: usize = 84 + SMALL_EXTENSION_BYTES;
pub const PAIRING_COMPARISON_CONFIRM_BYTES: usize = 84 + SMALL_EXTENSION_BYTES;
pub const PAIRING_COMPARISON_PENDING_BYTES: usize = 52 + SMALL_EXTENSION_BYTES;
pub const PAIRING_COMPARISON_TTL_MS: u64 = 120_000;
pub const PAIRING_COMPARISON_POLL_WAIT_MS: u64 = 10_000;
/// Existing bounded proposal core, excluding its final E1024 extension region.
pub const PAIRING_AUTHORIZATION_PROPOSAL_CORE_BYTES: usize =
    8_192 + crate::limits::SMALL_EXTENSION_BYTES;
/// Current complete pairing proposal bound, including critical mailbox slot proposals.
pub const PAIRING_AUTHORIZATION_PROPOSAL_BYTES: usize =
    PAIRING_AUTHORIZATION_PROPOSAL_CORE_BYTES + 1_024;
pub const PAIRING_BOOTSTRAP_BUNDLE_BYTES: usize = 196_608;
pub const PAIRING_BOOTSTRAP_CIPHERTEXT_BYTES: usize = PAIRING_BOOTSTRAP_BUNDLE_BYTES + 16;
pub const PAIRING_BOOTSTRAP_ENVELOPE_BYTES: usize = 197_000;
pub const PAIRING_BOOTSTRAP_CONFIRMATION_BYTES: usize = 4096 + crate::limits::SMALL_EXTENSION_BYTES;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const PAIRING_BOOTSTRAP_GOVERNANCE_PAGE_RECORDS: usize = 512;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const PAIRING_BOOTSTRAP_CATALOG_PAGE_RECORDS: usize = 256;
pub const PAIRING_RECOVERY_CIPHERTEXT_BYTES: usize = 196_624;
pub const PAIRING_RECOVERY_REQUEST_UNSIGNED_BYTES: usize = 79_608;
pub const PAIRING_RECOVERY_REQUEST_BYTES: usize = 79_736;
pub const PAIRING_RECOVERY_BOOTSTRAP_METADATA_BYTES: usize = 512;
pub const PAIRING_RECOVERY_BOOTSTRAP_UNSIGNED_BYTES: usize = 197_192;
pub const PAIRING_RECOVERY_BOOTSTRAP_BYTES: usize = 197_256;
pub const PAIRING_RECOVERY_INSTALLED_UNSIGNED_BYTES: usize =
    4608 + crate::limits::SMALL_EXTENSION_BYTES;
pub const PAIRING_RECOVERY_INSTALLED_BYTES: usize = 4736 + crate::limits::SMALL_EXTENSION_BYTES + 1;
pub const PAIRING_QR_ZBASE32_CHARS: usize = (PAIRING_QR_PAYLOAD_BYTES * 8).div_ceil(5);
pub const PAIRING_QR_VISIBLE_CHARS: usize = 8 + PAIRING_QR_ZBASE32_CHARS;

pub const ALLOWED_CLOCK_SKEW_MS: u64 = 300_000;
/// The largest integer the app's webview reads exactly (2^53 - 1, `Number.MAX_SAFE_INTEGER`).
/// A peer-signed counter above it is malformed, so it can never break a page the UI decodes.
///
/// bound: counter -- the widest count the webview reads exactly; counters stay far below it.
pub const MAX_JS_SAFE_INTEGER: u64 = (1 << 53) - 1;
/// P-MODERATION-SCALE section 4: a message create is over the per-author
/// rate limit when its account's previous `SPACE_MESSAGE_RATE_LIMIT_CREATES`
/// creates in the same channel lie within `SPACE_MESSAGE_RATE_LIMIT_WINDOW_MS`
/// before it, by signed time.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const SPACE_MESSAGE_RATE_LIMIT_CREATES: usize = 5;
pub const SPACE_MESSAGE_RATE_LIMIT_WINDOW_MS: u64 = 5_000;
/// P-MODERATION-SCALE section 5: the longest slow-mode interval, 6 hours.
/// A product limit, checked where the setting is written; readers accept any value.
///
/// bound: object -- one time window or age; nothing accumulates.
pub const CHANNEL_SLOW_MODE_MAX_SECONDS: u32 = 21_600;
/// P-MODERATION-SCALE section 6: the longest new-member posting wait, a day;
/// the client offers 5, 10 and 30 minutes.
/// A product limit, checked where the setting is written; readers accept any value.
///
/// bound: object -- one time window or age; nothing accumulates.
pub const NEW_MEMBER_WAIT_MAX_MINUTES: u32 = 1_440;
/// Moderation pack (2026-11-27): the longest member timeout, a week, as in
/// comparable apps. Every member refuses a `MEMBER_TIMED_OUT` that ends
/// later than this after its own signed time plus the allowed clock skew.
///
/// bound: object -- one time window or age; nothing accumulates.
pub const MEMBER_TIMEOUT_MAX_MS: u64 = 7 * 24 * 60 * 60 * 1_000;
/// Moderation pack: the longest join-rate window, a day.
/// A product limit, checked where the setting is written; readers accept any value.
///
/// bound: object -- one time window or age; nothing accumulates.
pub const JOIN_RATE_MAX_MINUTES: u32 = 1_440;
/// Moderation pack: the most members one mass kick or ban names.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const MASS_MODERATION_MAX_MEMBERS: usize = 500;
/// P-MODERATION-SCALE section 3: the most pinned messages one prune keeps.
///
/// bound: live -- a live set; removing an item frees its place.
pub const ROOM_CONTENT_PRUNE_KEPT: usize = 64;
/// 6e E1: the most uses a join link may allow; a link without a limit names none.
/// A product limit, checked where the setting is written; readers accept any value.
///
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const ROOM_JOIN_LINK_MAX_USES: u16 = 100;
/// 6e E1: the most join links a Space keeps active; a device creates no more while that many
/// admit.
///
/// bound: live -- one per active join link; freed when the link ends.
pub const ROOM_JOIN_LINKS_ACTIVE: usize = 64;
/// 6e E1 (R-SPACE-2): an invite a link device mints for a requester online now lives 30
/// minutes -- twice `ALLOWED_CLOCK_SKEW_MS` plus room for the exchange -- so an abandoned
/// one expires soon. An approved request's invite keeps the default lifetime.
pub const ROOM_JOIN_LINK_INVITE_LIFETIME_MS: u64 = 30 * 60 * 1_000;
/// Version byte, a 32-byte key, an optional `u64` varint, an optional `u16` varint, a flag
/// and the extension region.
pub const ROOM_JOIN_LINK_CREATED_ACTION_BYTES: usize = 1 + 32 + 11 + 4 + 1 + SMALL_EXTENSION_BYTES;
/// Version byte, a 32-byte link id and the extension region.
pub const ROOM_JOIN_LINK_REVOKED_ACTION_BYTES: usize = 1 + 32 + SMALL_EXTENSION_BYTES;
/// Version byte, room id, link id and session transcript digest.
pub const ROOM_JOIN_LINK_POSSESSION_BYTES: usize =
    1 + 32 + 32 + 32 + crate::limits::SMALL_EXTENSION_BYTES;
/// TH-36: a join-link request's signed statement at its largest: version (1), room, account
/// and device (32 each), the device generation (5), the link (32), the time (10), an optional
/// display name (1 + 1 + 64), an optional note (1 + 2 + 1,024) and its extension region (256)
/// = 1,493.
pub const ROOM_JOIN_LINK_REQUEST_STATEMENT_BYTES: usize = 1
    + 32
    + 32
    + 32
    + 5
    + 32
    + 10
    + 1
    + 1
    + ROOM_SCOPED_JOIN_LINK_DISPLAY_NAME_BYTES
    + 1
    + 2
    + ROOM_SCOPED_JOIN_LINK_NOTE_BYTES
    + SMALL_EXTENSION_BYTES;
/// TH-36: the requester device's root-signed authorization a join-link request carries, at
/// its largest: an authorization envelope of about 1.3 KiB around a governance action payload
/// of at most 8 KiB.
pub const ROOM_JOIN_LINK_REQUEST_AUTHORIZATION_BYTES: usize = 10_240;
/// TH-36: the requester device's own `DEVICE_ACTIVATED` a join-link request carries beside a
/// pairing authorization, at its largest. A real one, with a full list of 32 parents, is about
/// 1.3 KiB.
pub const ROOM_JOIN_LINK_REQUEST_ACTIVATION_BYTES: usize = 2_048;
/// TH-36: a signed join-link request at its largest: its statement, the device's signature
/// (64), the device's authorization and the option tag and device activation.
pub const ROOM_JOIN_LINK_REQUEST_BYTES: usize = ROOM_JOIN_LINK_REQUEST_STATEMENT_BYTES
    + 64
    + ROOM_JOIN_LINK_REQUEST_AUTHORIZATION_BYTES
    + 1
    + ROOM_JOIN_LINK_REQUEST_ACTIVATION_BYTES;
pub const PAIRING_SESSION_CONTROL_TTL_MS: u64 = 300_000;
// Applies only after an authenticated authorization proposal durably stages identity;
// does not extend QR or initial unauthenticated pairing acceptance.
pub const PAIRING_AUTHORIZED_BOOTSTRAP_WAIT_TTL_MS: u64 = 600_000;
pub const RETRY_INITIAL_DELAY_MS: u64 = 1_000;
pub const RETRY_MAXIMUM_DELAY_MS: u64 = 300_000;
pub const RETRY_MULTIPLIER: u32 = 2;
pub const RETRY_JITTER_PERCENT: u8 = 20;
pub const SYNC_SESSION_TRANSFERRED_BYTES: u64 = 16_777_216;
/// bound: object -- bounds one record, page, frame or call; nothing accumulates.
pub const SYNC_SESSION_OPERATIONS_CHANGES: usize = 10_000;
pub const SYNC_SESSION_DURATION_MS: u64 = 60_000;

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
        MessageType::ManifestAuthority => MANIFEST_REFRESH_BODY_BYTES,
        MessageType::ArtifactAuthority => ARTIFACT_AUTHORITY_PAGE_BODY_BYTES,
        MessageType::Room => ROOM_CONTROL_BODY_BYTES,
        MessageType::RoomSync => ROOM_SYNC_BODY_BYTES,
        MessageType::Content => CONTENT_CONTROL_BODY_BYTES,
        MessageType::LiveAudio => AUDIO_SESSION_BODY_BYTES,
        MessageType::FriendDecision => FRIEND_DECISION_BODY_BYTES,
        MessageType::MailboxFrame => ABSOLUTE_FRAME_BODY_BYTES,
        MessageType::FriendRecoveryFrame => {
            crate::friend_recovery::FriendRecoveryFrame::STRUCTURAL_MAX_BYTES
        }
        MessageType::DeviceRoute => DEVICE_ROUTE_ENVELOPE_BODY_BYTES,
        MessageType::DeviceSync | MessageType::Pairing => DEVICE_SYNC_CONTROL_BODY_BYTES,
        MessageType::AccountRecovery => crate::recovery::ACCOUNT_RECOVERY_BODY_BYTES,
        MessageType::RoomJoin => ROOM_JOIN_CONTROL_BYTES,
        MessageType::RoomScoped => ROOM_SCOPED_SESSION_FRAME_BYTES,
        MessageType::DmHistoryHello => DM_HISTORY_HELLO_BODY_BYTES,
        MessageType::DmHistoryWant => DM_HISTORY_WANT_BODY_BYTES,
        MessageType::DmHistoryPage => DM_HISTORY_PAGE_BODY_BYTES,
        MessageType::DmHistoryShare => DM_HISTORY_SHARE_FRAME_BYTES,
        MessageType::ProfilePhotoRequest => crate::profile_photo::PROFILE_PHOTO_REQUEST_BODY_BYTES,
        MessageType::DmTyping => crate::dm_typing::DM_TYPING_BODY_BYTES,
        MessageType::DmAppRealtime => crate::app_realtime::APP_REALTIME_MESSAGE_BYTES,
        MessageType::DmPoke => crate::dm_poke::DM_POKE_BODY_BYTES,
        MessageType::BackupBuddyRequest | MessageType::BackupBuddyResponse => {
            crate::account_backup_buddy::BACKUP_BUDDY_CONTROL_BODY_BYTES
        }
        MessageType::BackupFileChunk => crate::account_backup_buddy::BACKUP_FILE_CHUNK_BODY_BYTES,
        MessageType::ProfilePhotoResponse => {
            crate::profile_photo::PROFILE_PHOTO_RESPONSE_BODY_BYTES
        }
        MessageType::StickerPackRequest => crate::sticker_pack::STICKER_PACK_REQUEST_BODY_BYTES,
        MessageType::StickerPackResponse => crate::sticker_pack::STICKER_PACK_RESPONSE_BODY_BYTES,
        MessageType::BotAddPreviewRequest => crate::bot_add::BOT_ADD_PREVIEW_REQUEST_BYTES,
        MessageType::BotAddPreviewResponse => crate::bot_add::BOT_ADD_PREVIEW_RESPONSE_BYTES,
        MessageType::BotAddRequest => crate::bot_add::BOT_ADD_REQUEST_BYTES,
        MessageType::BotAddResponse => crate::bot_add::BOT_ADD_RESPONSE_BYTES,
        MessageType::LinkPreviewRequest => crate::link_preview::LINK_PREVIEW_REQUEST_BODY_BYTES,
        MessageType::LinkPreviewResponse => crate::link_preview::LINK_PREVIEW_RESPONSE_BODY_BYTES,
    }
}
