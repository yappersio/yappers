//! Iroh transport boundary for Hub protocols.
//!
//! Endpoint construction and ALPN handlers live behind typed Hub protocol
//! registration. Product authorization and state remain outside this crate.

mod authenticated_peer;
pub mod endpoint;
pub mod frame_io;
pub mod resources;
pub mod router;

use hub_core::{
    ALPN_DEVICE_SYNC, ALPN_FRIEND_PACKET, ALPN_FRIEND_REQUEST, ALPN_MAILBOX, ALPN_PAIRING,
    MVP_ALPNS,
};

pub type IrohEndpoint = iroh::Endpoint;
pub type IrohEndpointAddr = iroh::EndpointAddr;
pub type IrohSecretKey = iroh::SecretKey;
pub type ProtocolAcceptError = iroh::protocol::AcceptError;

pub use authenticated_peer::AuthenticatedTransportPeer;
pub use endpoint::{EndpointConfig, EndpointMode};
pub use frame_io::{
    FrameIoError, OwnedFrame, read_frame, read_v1_frame, write_frame, write_v1_frame,
};
pub use resources::{HubBiStream, HubConnectError, HubConnection, HubDialer, HubStreamError};
pub use resources::{ProtocolLimits, ProtocolResourceError, ProtocolRuntime};
pub use router::{HubProtocol, HubProtocolHandler, HubRouterBuildError, HubRouterBuilder};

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
