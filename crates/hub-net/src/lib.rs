//! Iroh transport boundary for Hub protocols.
//!
//! Endpoint construction and ALPN handlers begin in Phase 06. Keeping the
//! endpoint type and approved protocol names here proves dependency and crate
//! compatibility without pretending the transport is implemented.

use hub_core::{
    ALPN_DEVICE_SYNC, ALPN_FRIEND_PACKET, ALPN_FRIEND_REQUEST, ALPN_MAILBOX, ALPN_PAIRING,
    MVP_ALPNS,
};

pub type IrohEndpoint = iroh::Endpoint;

#[must_use]
pub fn hub_alpns() -> impl ExactSizeIterator<Item = &'static [u8]> {
    MVP_ALPNS.into_iter()
}

#[must_use]
pub fn alpn_label(alpn: &[u8]) -> Option<&'static str> {
    match alpn {
        ALPN_FRIEND_REQUEST => Some("friend-request"),
        ALPN_FRIEND_PACKET => Some("friend-packet"),
        ALPN_DEVICE_SYNC => Some("device-sync"),
        ALPN_PAIRING => Some("pairing"),
        ALPN_MAILBOX => Some("mailbox"),
        _ => None,
    }
}
