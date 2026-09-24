//! Shared protocol vocabulary that is already approved by the foundation.
//!
//! Signed and persisted wire types intentionally begin in Phase 01. Phase 00
//! keeps only stable crate boundaries and protocol names.

pub mod account_governance;
pub mod account_view;
pub mod audio;
pub mod audio_media;
pub mod audio_session;
pub mod bounded;
pub mod channel_epoch_key_grant;
pub mod channel_key_epoch;
pub mod channel_message_payload;
pub mod channel_object;
pub mod channel_object_grant;
pub mod channel_publication;
pub mod channel_tombstone;
pub mod codec;
pub mod content;
pub mod content_provider;
pub mod control;
pub mod device_catalog;
pub mod device_route_state;
pub mod device_sync;
pub mod document;
pub mod domain;
pub mod domains;
pub mod fractional_index;
pub mod frame;
pub mod friend;
pub mod friend_code;
pub mod friend_invite;
pub mod friend_request_attempt;
pub mod friend_request_control;
pub mod governance;
pub mod hub_card;
pub mod hub_card_governance_bootstrap;
pub mod ids;
pub mod limits;
pub mod mailbox;
mod mailbox_resolver_governance;
pub mod manifest;
pub mod manifest_authority;
pub mod manifest_authority_closure;
pub mod manifest_refresh;
pub mod media_admission;
pub mod message;
pub mod packet;
pub mod pairing;
pub mod pairing_bootstrap;
pub mod pairing_code;
pub mod pairing_recovery;
pub mod peer_governance;
pub mod peer_governance_exchange;
pub mod profile_card;
pub mod receipt;
pub mod recovery;
pub mod relationship;
pub mod relationship_policy;
pub mod relationship_proof;
pub mod relationship_publication;
pub mod relationship_smt;
pub mod relationship_store;
pub mod room;
pub mod room_approval_join;
pub mod room_attachment;
pub mod room_attachment_descriptor;
pub mod room_bootstrap;
pub mod room_branding_provider;
pub mod room_category;
pub mod room_channel;
pub mod room_core_change;
pub mod room_core_checkpoint;
pub mod room_core_generation;
pub mod room_cutoff;
pub mod room_document;
pub mod room_durability;
pub mod room_governance;
pub mod room_governance_evidence;
pub mod room_join;
pub mod room_join_session;
pub mod room_lifecycle;
pub mod room_live;
pub mod room_member_profile_card;
pub mod room_message;
pub mod room_metadata;
pub mod room_metadata_acceptance;
pub mod room_open_join;
pub mod room_operation;
pub mod room_permissions;
pub mod room_retention;
pub mod room_retention_evidence;
pub mod room_scope;
pub mod room_scope_frontier;
pub mod room_scoped_checkpoint;
pub mod room_scoped_control;
pub mod room_scoped_document;
pub mod room_scoped_document_change;
pub mod room_scoped_operation;
pub mod room_scoped_recovery;
pub mod room_scoped_session;
pub mod room_scoped_support;
pub mod room_scoped_support_fetch;
pub mod room_scoped_writer;
pub mod room_scoped_writer_transition;
pub mod room_session;
pub mod room_sibling_bootstrap;
pub mod room_sibling_completion;
pub mod room_sibling_session;
pub mod room_sync;
pub mod room_target_join;
pub mod room_terminal_governance;
pub mod sender_authority;
pub mod space_attachment_grant;
pub mod space_blob_get;
pub mod space_blob_preflight;
pub mod space_mailbox;
pub mod space_mailbox_wire;
pub mod sparse_merkle;
pub mod stream;
pub mod stream_resume;
pub mod stream_session;
mod validation;
pub mod view;
pub mod wire;

pub const CRATE_ROLE: &str = "protocol vocabulary and domain boundaries";

pub const ALPN_FRIEND_REQUEST: &[u8] = b"/hub/friend-request/1";
pub const ALPN_FRIEND_PACKET: &[u8] = b"/hub/friend-packet/1";
pub const ALPN_DEVICE_SYNC: &[u8] = b"/hub/device-sync/1";
pub const ALPN_PAIRING: &[u8] = b"/hub/pairing/1";
pub const ALPN_MAILBOX: &[u8] = b"/hub/mailbox/1";
pub const ALPN_ACCOUNT_RECOVERY: &[u8] = b"/hub/account-recovery/1";

pub const ALPN_DEVICE_CATALOG: &[u8] = b"/hub/device-catalog/1";
pub const ALPN_PEER_GOVERNANCE: &[u8] = b"/hub/peer-governance/1";
pub const ALPN_MANIFEST_REFRESH: &[u8] = b"/hub/manifest-refresh/1";
pub const ALPN_ROOM_LIVE: &[u8] = b"/hub/room-live/1";
pub const ALPN_ROOM_SYNC: &[u8] = b"/hub/room-sync/1";
pub const ALPN_ROOM_JOIN: &[u8] = b"/hub/room-join/1";
pub const ALPN_ROOM_BOOTSTRAP: &[u8] = b"/hub/room-bootstrap/1";
pub const ALPN_ROOM_SIBLING_BOOTSTRAP: &[u8] = b"/hub/room-sibling-bootstrap/1";
pub const ALPN_ROOM_TERMINAL_GOVERNANCE: &[u8] = b"/hub/room-terminal-governance/1";
pub const ALPN_ROOM_TERMINAL_GOVERNANCE_ACCEPTANCE: &[u8] =
    b"/hub/room-terminal-governance-acceptance/1";
pub const ALPN_SPACE_BLOB_PREFLIGHT: &[u8] = b"/hub/space-blob-preflight/1";
pub const ALPN_BYTE_STREAM: &[u8] = b"/hub/byte-stream/1";
pub const ALPN_LIVE_AUDIO: &[u8] = b"/hub/live-audio/1";
pub const ALPN_ROOM_SCOPED_SESSION: &[u8] = b"/hub/room-scoped/1";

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
