//! Shared protocol vocabulary that is already approved by the foundation.
//!
//! Signed and persisted wire types intentionally begin in Phase 01. Phase 00
//! keeps only stable crate boundaries and protocol names.

#[cfg(test)]
extern crate self as hub_core;
#[cfg(test)]
#[path = "../tests/support/region_growth.rs"]
mod region_growth;

pub mod account_backup;
pub mod account_backup_buddy;
#[cfg(test)]
mod account_format_vectors;
pub mod account_governance;
pub mod account_state_export;
pub mod account_view;
pub mod app_realtime;
pub mod audience_key;
pub mod audio;
pub mod audio_media;
pub mod audio_session;
pub mod bot_add;
pub mod bot_commands;
pub mod bot_host_value;
pub mod bot_interaction;
pub mod bot_messages;
pub mod bot_owner;
pub mod bounded;
pub mod channel_epoch_key_grant;
pub mod channel_key_epoch;
pub mod channel_message_payload;
pub mod channel_object;
pub mod channel_object_grant;
pub mod channel_publication;
pub mod channel_reaction;
pub mod channel_tombstone;
pub mod codec;
pub mod content;
pub mod control;
pub mod device_catalog;
pub mod device_route_state;
pub mod device_sync;
pub mod direct_message;
pub mod display_text;
pub mod dm_history;
/// #182: a friend's approved copy of one DM conversation.
pub mod dm_history_share;
pub mod dm_poke;
pub mod dm_typing;
pub mod document;
pub mod domain;
pub mod domains;
pub mod fractional_index;
pub mod frame;
pub mod friend;
pub mod friend_code;
pub mod friend_invite;
/// Independent root-authorized friend-assisted history framing and bodies.
pub mod friend_recovery;
pub mod friend_request_attempt;
pub mod friend_request_control;
pub mod giphy;
pub mod governance;
pub mod governance_checkpoint;
pub mod hub_card;
pub mod hub_card_governance_bootstrap;
pub mod ids;
pub mod key_bundle;
pub mod limits;
pub mod link_preview;
pub mod mailbox;
pub mod manifest;
pub mod manifest_authority;
pub mod manifest_authority_closure;
pub mod manifest_refresh;
pub mod media_admission;
pub mod message;
pub mod message_clock;
pub mod packet;
pub mod pairing;
pub mod pairing_bootstrap;
pub mod pairing_code;
pub mod pairing_recovery;
pub mod peer_governance;
pub mod peer_governance_exchange;
pub mod personal_sounds;
pub mod presence_state;
pub mod profile_avatar;
pub mod profile_card;
pub mod profile_photo;
pub mod push;
pub mod read_receipts;
pub mod receipt;
pub mod recovery;
pub mod relationship;
pub mod relationship_freeze_evidence;
pub mod relationship_policy;
pub mod relationship_proof;
pub mod relationship_publication;
pub mod relationship_smt;
pub mod relationship_store;
pub mod reporting;
pub mod request_fairness;
pub mod request_work;
pub mod restore_locator;
pub mod ring_holds;
pub mod room;
pub mod room_app_controls;
pub mod room_category;
pub mod room_channel;
pub mod room_document;
pub mod room_join_link;
pub mod room_join_preview;
pub mod room_member_profile_card;
pub mod room_metadata;
pub mod room_moderation_controls;
pub mod room_onboarding;
pub mod room_operation;
pub mod room_permission_controls;
pub mod room_permissions;
pub mod room_scope;
pub mod room_scope_frontier;
pub mod room_scoped_authority;
pub mod room_scoped_control;
pub mod room_scoped_governance;
pub mod room_scoped_operation;
pub mod room_scoped_poll;
pub mod room_scoped_reaction;
pub mod room_scoped_session;
pub mod room_scoped_support;
pub mod room_scoped_writer;
pub mod room_target_join;
pub mod scoped_link;
pub mod scoped_link_extension;
pub mod sender_authority;
pub mod sibling_locator;
pub mod sibling_wake;
pub mod soundboard;
pub mod space_blob_get;
pub mod space_infrastructure;
pub mod space_recovery;
pub mod space_wake;
pub mod sparse_merkle;
pub mod sticker;
pub mod sticker_pack;
pub mod sync;
pub mod time;
pub mod typing_signal;
mod validation;
pub mod video_media;
pub mod video_poster;
pub mod view;
pub mod voice_bundle;
pub mod voice_link;
pub mod voice_state;
pub mod webxdc;
pub mod webxdc_realtime;
pub mod webxdc_records;
pub mod wire;

pub use limits::FORMAT_LEVEL;

pub const ALPN_FRIEND_REQUEST: &[u8] = b"/hub/friend-request/1";
pub const ALPN_FRIEND_PACKET: &[u8] = b"/hub/friend-packet/1";
pub const ALPN_DEVICE_SYNC: &[u8] = b"/hub/device-sync/1";
pub const ALPN_PAIRING: &[u8] = b"/hub/pairing/1";
pub const ALPN_MAILBOX: &[u8] = b"/hub/mailbox/1";
pub const ALPN_ACCOUNT_RECOVERY_PAGED: &[u8] = b"/hub/account-recovery/1";
pub const ALPN_FRIEND_RECOVERY: &[u8] = b"/hub/friend-recovery/1";
pub const ALPN_RESTORE_RENDEZVOUS: &[u8] = b"/hub/restore-rendezvous/1";

pub const ALPN_DEVICE_CATALOG: &[u8] = b"/hub/device-catalog/1";
pub const ALPN_PEER_GOVERNANCE: &[u8] = b"/hub/peer-governance/1";
pub const ALPN_MANIFEST_REFRESH: &[u8] = b"/hub/manifest-refresh/1";
pub const ALPN_LIVE_AUDIO: &[u8] = b"/hub/live-audio/1";
pub const ALPN_ROOM_SCOPED_SESSION: &[u8] = b"/hub/room-scoped/1";
/// Test round 1, T8: a link holder's Space join preview (`room_join_preview`).
pub const ALPN_ROOM_SCOPED_PREVIEW: &[u8] = b"/hub/room-scoped-preview/1";
pub const ALPN_VOICE_LINK: &[u8] = b"/hub/voice-link/1";
/// P-MULTI-DEVICE-DM, D2: the DM history log session between current siblings (`dm_history`).
pub const ALPN_DM_HISTORY: &[u8] = b"/hub/dm-history/1";
/// #182: an approved DM-history share from one of a friend's devices (`dm_history_share`).
pub const ALPN_DM_HISTORY_SHARE: &[u8] = b"/hub/dm-history-share/1";
pub const ALPN_PROFILE_PHOTO: &[u8] = b"/hub/profile-photo/1";
/// Stickers: public sticker pack items (manifests and stickers) by hash.
pub const ALPN_STICKER_PACK: &[u8] = b"/hub/sticker-pack/1";
pub const ALPN_ACCOUNT_BACKUP: &[u8] = b"/hub/account-backup/1";
/// Bots: one preview or add request, and its answer, to the bot's endpoint.
pub const ALPN_BOT_ADD: &[u8] = b"/hub/bot-add/1";
/// Link previews: one url asked of a mailbox host's preview service, and its answer
/// (`link_preview`).
pub const ALPN_LINK_PREVIEW: &[u8] = b"/hub/link-preview/1";

/// ALPNs of retired protocols: never registered, so a connection naming one fails its handshake,
/// and never reused. The dormant byte stream, then the legacy room protocols.
pub const RESERVED_ALPNS: [&[u8]; 9] = [
    b"/hub/byte-stream/1",
    b"/hub/room-live/1",
    b"/hub/room-sync/1",
    b"/hub/room-join/1",
    b"/hub/room-bootstrap/1",
    b"/hub/room-sibling-bootstrap/1",
    b"/hub/room-terminal-governance/1",
    b"/hub/room-terminal-governance-acceptance/1",
    b"/hub/space-blob-preflight/1",
];

pub const MVP_ALPNS: [&[u8]; 8] = [
    ALPN_FRIEND_REQUEST,
    ALPN_FRIEND_PACKET,
    ALPN_DEVICE_SYNC,
    ALPN_PAIRING,
    ALPN_MAILBOX,
    ALPN_DEVICE_CATALOG,
    ALPN_PEER_GOVERNANCE,
    ALPN_MANIFEST_REFRESH,
];

#[cfg(test)]
#[path = "../tests/support/mailbox_request.rs"]
pub(crate) mod mailbox_request_fixture;
