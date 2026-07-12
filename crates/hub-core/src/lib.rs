//! Shared protocol vocabulary that is already approved by the foundation.
//!
//! Signed and persisted wire types intentionally begin in Phase 01. Phase 00
//! keeps only stable crate boundaries and protocol names.

pub mod bounded;
pub mod codec;
pub mod control;
pub mod device_catalog_v2;
pub mod device_sync;
pub mod device_sync_v2;
pub mod document_v2;
pub mod domain;
pub mod domains;
pub mod frame;
pub mod friend;
pub mod friend_code;
pub mod friend_v2;
pub mod governance;
pub mod hub_card;
pub mod ids;
pub mod limits;
pub mod mailbox;
pub mod manifest;
pub mod message;
pub mod packet;
pub mod peer_governance;
pub mod peer_governance_v2;
pub mod receipt;
pub mod relationship;
pub mod relationship_policy;
pub mod relationship_proof;
pub mod relationship_publication;
pub mod relationship_smt;
pub mod relationship_store;
pub mod view;
pub mod view_v2;
pub mod wire;

pub const CRATE_ROLE: &str = "protocol vocabulary and domain boundaries";

pub const ALPN_FRIEND_REQUEST: &[u8] = b"/hub/friend-request/1";
pub const ALPN_FRIEND_PACKET: &[u8] = b"/hub/friend-packet/1";
pub const ALPN_DEVICE_SYNC: &[u8] = b"/hub/device-sync/1";
pub const ALPN_PAIRING: &[u8] = b"/hub/pairing/1";
pub const ALPN_MAILBOX: &[u8] = b"/hub/mailbox/1";

pub const MVP_ALPNS: [&[u8]; 5] = [
    ALPN_FRIEND_REQUEST,
    ALPN_FRIEND_PACKET,
    ALPN_DEVICE_SYNC,
    ALPN_PAIRING,
    ALPN_MAILBOX,
];

pub const ALPN_FRIEND_REQUEST_V2: &[u8] = b"/hub/friend-request/2";
pub const ALPN_FRIEND_PACKET_V2: &[u8] = b"/hub/friend-packet/2";
pub const ALPN_DEVICE_SYNC_V2: &[u8] = b"/hub/device-sync/2";
pub const ALPN_DEVICE_CATALOG_V2: &[u8] = b"/hub/device-catalog/2";
pub const ALPN_PEER_GOVERNANCE_V2: &[u8] = b"/hub/peer-governance/2";

pub const MVP_ALPNS_V2: [&[u8]; 5] = [
    ALPN_FRIEND_REQUEST_V2,
    ALPN_FRIEND_PACKET_V2,
    ALPN_DEVICE_SYNC_V2,
    ALPN_DEVICE_CATALOG_V2,
    ALPN_PEER_GOVERNANCE_V2,
];
