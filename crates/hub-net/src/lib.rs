//! Iroh transport boundary for Hub protocols.
//!
//! Endpoint construction and ALPN handlers live behind typed Hub protocol
//! registration. Product authorization and state remain outside this crate.

mod authenticated_peer;
pub mod endpoint;
pub mod frame_io;
pub mod protocols;
pub mod resources;
pub mod router;

use hub_core::{
    ALPN_DEVICE_CATALOG_V2, ALPN_DEVICE_SYNC, ALPN_DEVICE_SYNC_V2, ALPN_FRIEND_PACKET,
    ALPN_FRIEND_PACKET_V2, ALPN_FRIEND_REQUEST, ALPN_FRIEND_REQUEST_V2, ALPN_MAILBOX, ALPN_PAIRING,
    ALPN_PEER_GOVERNANCE_V2, MVP_ALPNS, MVP_ALPNS_V2,
};

pub type IrohEndpoint = iroh::Endpoint;
pub type IrohEndpointAddr = iroh::EndpointAddr;
pub type IrohEndpointId = iroh::EndpointId;
pub type IrohSecretKey = iroh::SecretKey;
pub type ProtocolAcceptError = iroh::protocol::AcceptError;

pub use authenticated_peer::AuthenticatedTransportPeer;
pub use endpoint::{EndpointConfig, EndpointHintError, EndpointMode, endpoint_addr_from_hints};
pub use frame_io::{
    FrameIoError, OwnedFrame, OwnedFrameV2, read_frame, read_frame_v2, read_v1_frame, write_frame,
    write_v1_frame, write_v2_frame,
};
pub use protocols::{
    DeviceCatalogClientError, DeviceCatalogClientV2, DeviceCatalogHandlerV2,
    DeviceCatalogServiceError, DeviceCatalogServiceV2, FriendControlBodyV2,
    FriendPacketClientError, FriendPacketClientV2, FriendPacketHandlerV2, FriendPacketServiceError,
    FriendPacketServiceV2, FriendRequestClientError, FriendRequestClientV2, FriendRequestHandlerV2,
    FriendRequestServiceError, FriendRequestServiceV2, MailboxClientError, MailboxClientV1,
    MailboxFetchFrameV1, MailboxFetchFramesV1, MailboxItemFrameV1, MailboxPeerV1,
    MailboxProtocolHandlerV1, MailboxProtocolRequestV1, MailboxProtocolResponseV1,
    MailboxProtocolServiceError, MailboxProtocolServiceV1, PeerGovernanceClientError,
    PeerGovernanceClientV2, PeerGovernanceHandlerV2, PeerGovernanceServiceError,
    PeerGovernanceServiceV2, UnverifiedMailboxFetchResultV1, UnverifiedMailboxResolveResultV1,
};
pub use resources::{
    HubBiStream, HubConnectError, HubConnection, HubConnectionEvent, HubConnectionEvents,
    HubDialer, HubStreamError, wait_for_endpoint_addr_change,
};
pub use resources::{ProtocolLimits, ProtocolResourceError, ProtocolRuntime};
pub use router::{HubProtocol, HubProtocolHandler, HubRouterBuildError, HubRouterBuilder};

#[must_use]
pub fn hub_alpns() -> impl ExactSizeIterator<Item = &'static [u8]> {
    MVP_ALPNS.into_iter()
}

#[must_use]
pub fn hub_alpns_v2() -> impl ExactSizeIterator<Item = &'static [u8]> {
    MVP_ALPNS_V2.into_iter()
}

#[must_use]
pub fn alpn_label(alpn: &[u8]) -> Option<&'static str> {
    match alpn {
        ALPN_FRIEND_REQUEST => Some("friend-request"),
        ALPN_FRIEND_PACKET => Some("friend-packet"),
        ALPN_DEVICE_SYNC => Some("device-sync"),
        ALPN_PAIRING => Some("pairing"),
        ALPN_MAILBOX => Some("mailbox"),
        ALPN_FRIEND_REQUEST_V2 => Some("friend-request-v2"),
        ALPN_FRIEND_PACKET_V2 => Some("friend-packet-v2"),
        ALPN_DEVICE_SYNC_V2 => Some("device-sync-v2"),
        ALPN_DEVICE_CATALOG_V2 => Some("device-catalog-v2"),
        ALPN_PEER_GOVERNANCE_V2 => Some("peer-governance-v2"),
        _ => None,
    }
}
