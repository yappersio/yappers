//! Iroh transport boundary for Hub protocols.
//!
//! Endpoint construction and ALPN handlers live behind typed Hub protocol
//! registration. Product authorization and state remain outside this crate.

mod authenticated_peer;
mod blob_gc;
mod blob_protocol;
pub mod blobs;
mod diagnostics;
pub mod endpoint;
pub mod frame_io;
pub mod live_audio;
pub mod protocols;
pub mod resources;
mod room_branding;
mod room_gossip;
pub mod router;
mod scoped_attachment_permit;
pub mod scoped_link;
mod space_blob_permit;
mod space_blob_request;
pub mod streams;

use hub_core::{
    ALPN_ACCOUNT_RECOVERY, ALPN_BYTE_STREAM, ALPN_DEVICE_CATALOG, ALPN_DEVICE_SYNC,
    ALPN_FRIEND_PACKET, ALPN_FRIEND_REQUEST, ALPN_LIVE_AUDIO, ALPN_MAILBOX, ALPN_MANIFEST_REFRESH,
    ALPN_PAIRING, ALPN_PEER_GOVERNANCE, ALPN_ROOM_BOOTSTRAP, ALPN_ROOM_JOIN, ALPN_ROOM_LIVE,
    ALPN_ROOM_SIBLING_BOOTSTRAP, ALPN_ROOM_SYNC, ALPN_ROOM_TERMINAL_GOVERNANCE,
    ALPN_ROOM_TERMINAL_GOVERNANCE_ACCEPTANCE, ALPN_SPACE_BLOB_PREFLIGHT, MVP_ALPNS,
};

pub type IrohEndpoint = iroh::Endpoint;
pub type IrohEndpointAddr = iroh::EndpointAddr;
pub type IrohEndpointId = iroh::EndpointId;
pub type IrohSecretKey = iroh::SecretKey;
pub type HubRouter = iroh::protocol::Router;
pub type EndpointBindError = iroh::endpoint::BindError;
pub type ProtocolAcceptError = iroh::protocol::AcceptError;

pub use authenticated_peer::AuthenticatedTransportPeer;
pub use blob_protocol::BlobProtocol;
pub use blobs::providers::{
    MAX_PROVIDER_CANDIDATES, ProviderCandidate, ProviderCandidateKey, ProviderHealth,
    ProviderHealthSnapshot, ProviderSelectionError,
};
pub use blobs::{
    BlobStoreError, CiphertextBlobLease, CiphertextBlobReader, CiphertextBlobStatus,
    CiphertextGcGuard, ContentPin, FilesystemBlobStore, MAX_CONTENT_PINS, MAX_ROOM_BRANDING_PINS,
    MAX_SCOPED_ATTACHMENT_PINS, MAX_SPACE_ATTACHMENT_PINS, PhysicalBlobHash, PhysicalBlobPin,
    PreparedRoomBrandingFetch, PreparedSpaceBlobFetch, RoomBrandingBlobLease,
    RoomBrandingBlobReader, RoomBrandingBlobStatus, RoomBrandingFetchPreparation, RoomBrandingPin,
    ScopedAttachmentPin, SpaceAttachmentPin, SpaceAttachmentPinInstall, SpaceBlobFetchPreparation,
    StoredCiphertextBlob, StoredRoomBrandingBlob, VerifiedRoomBrandingDownload,
    VerifiedSpaceBlobDownload,
};
pub use diagnostics::{
    HubTransportDiagnosticEvent, HubTransportDiagnosticEvents, HubTransportDiagnosticOutcome,
};
pub use endpoint::{
    EndpointConfig, EndpointHintError, EndpointMode, endpoint_addr_from_device_route,
    endpoint_addr_from_hints, endpoint_addr_from_id,
};
pub use frame_io::{
    AuthorityExchangeFrameBudget, FrameIoError, GenericFrameIoError,
    MailboxFetchResponseFrameBudget, OwnedFrame, read_frame, read_frame_generic, read_frame_or_eof,
    read_frame_with_authority_admission, read_frame_with_authority_exchange_admission,
    read_frame_with_authority_exchange_budget, read_frame_with_byte_budget, read_wire_body,
    write_frame, write_frame_generic, write_frame_until, write_wire_body,
};
pub use protocols::{
    DeviceCatalogClient, DeviceCatalogClientError, DeviceCatalogHandler, DeviceCatalogService,
    DeviceCatalogServiceError, FriendControlBody, FriendPacketClient, FriendPacketClientError,
    FriendPacketHandler, FriendPacketService, FriendPacketServiceError, FriendReceipt,
    FriendRequestClient, FriendRequestClientError, FriendRequestHandler, FriendRequestService,
    FriendRequestServiceError, HubCardGovernanceBootstrapResponse,
    HubCardGovernanceBootstrapResponseBuildError, HubCardGovernanceBootstrapResponseBuilder,
    MAX_DEVICE_CATALOG_RESPONSE_BYTES, MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_SESSION_BYTES,
    MAX_MAILBOX_FETCH_RESPONSE_BYTES, MAX_MANIFEST_REFRESH_FRAMED_RESPONSE_BYTES,
    MAX_MANIFEST_REFRESH_RESPONSE_BODY_BYTES, MAX_PEER_GOVERNANCE_RESPONSE_BYTES, MailboxClient,
    MailboxClientError, MailboxFetchFrame, MailboxFetchFrames, MailboxFetchItemBody,
    MailboxFetchResponseFrames, MailboxItemFrame, MailboxPeer, MailboxProtocolHandler,
    MailboxProtocolRequest, MailboxProtocolResponse, MailboxProtocolService,
    MailboxProtocolServiceError, ManifestRefreshClient, ManifestRefreshClientError,
    ManifestRefreshHandler, ManifestRefreshResponse, ManifestRefreshResponseBuilder,
    ManifestRefreshService, ManifestRefreshServiceError, PairingBootstrapDelivery,
    PairingBootstrapService, PairingClient, PairingClientError, PairingCombinedHandler,
    PairingGovernanceProvider, PairingHandler, PairingRecoveryClient, PairingRecoveryClientError,
    PairingRecoveryHandler, PairingRecoveryInstallSession, PairingRecoveryService,
    PairingRecoveryServiceError, PairingResponseDelivery, PairingService, PairingServiceError,
    PeerGovernanceClient, PeerGovernanceClientError, PeerGovernanceHandler, PeerGovernanceService,
    PeerGovernanceServiceError, PreparedFriendReceipt, PreparedHubCardGovernanceBootstrapResponse,
    PreparedManifestRefreshResponse, PreparedPairingBootstrap, PreparedPairingRecovery,
    PreparedPairingResponse, RoomBootstrapClient, RoomBootstrapClientError, RoomBootstrapHandler,
    RoomBootstrapInitiatorService, RoomBootstrapIoError, RoomBootstrapProtocolError,
    RoomBootstrapResponderService, RoomBootstrapServiceError, RoomBootstrapSession,
    RoomBootstrapSessionIo, RoomJoinClient, RoomJoinClientError, RoomJoinExporterError,
    RoomJoinHandler, RoomJoinIoError, RoomJoinProviderPreAuthIo, RoomJoinResponderService,
    RoomJoinServiceError, RoomJoinSession, RoomJoinSessionIo, RoomLiveClient, RoomLiveClientError,
    RoomLiveHandler, RoomLiveInitiatorService, RoomLiveIoError, RoomLiveProtocolError,
    RoomLiveResponderService, RoomLiveServiceError, RoomLiveSession, RoomLiveSessionBinding,
    RoomLiveSessionIdentity, RoomLiveSessionIo, RoomSiblingBootstrapClient,
    RoomSiblingBootstrapClientError, RoomSiblingBootstrapClientFrameStage,
    RoomSiblingBootstrapClientServiceStage, RoomSiblingBootstrapHandler,
    RoomSiblingBootstrapInitiatorService, RoomSiblingBootstrapIoError,
    RoomSiblingBootstrapProtocolError, RoomSiblingBootstrapResponderService,
    RoomSiblingBootstrapServiceError, RoomSiblingBootstrapSession, RoomSiblingBootstrapSessionIo,
    RoomSyncClient, RoomSyncClientError, RoomSyncHandler, RoomSyncInitiatorService,
    RoomSyncIoError, RoomSyncProtocolError, RoomSyncResponderService, RoomSyncServiceError,
    RoomSyncSession, RoomSyncSessionIo, RoomTerminalGovernanceAcceptanceClient,
    RoomTerminalGovernanceAcceptanceClientError, RoomTerminalGovernanceAcceptanceCompletionError,
    RoomTerminalGovernanceAcceptanceHandler, RoomTerminalGovernanceAcceptanceInitiatorService,
    RoomTerminalGovernanceAcceptanceIoError, RoomTerminalGovernanceAcceptanceProtocolError,
    RoomTerminalGovernanceAcceptanceResponderService, RoomTerminalGovernanceAcceptanceServiceError,
    RoomTerminalGovernanceAcceptanceSession, RoomTerminalGovernanceAcceptanceSessionIo,
    RoomTerminalGovernanceClient, RoomTerminalGovernanceClientError, RoomTerminalGovernanceHandler,
    RoomTerminalGovernanceInitiatorIoStage, RoomTerminalGovernanceInitiatorService,
    RoomTerminalGovernanceIoError, RoomTerminalGovernanceProtocolError,
    RoomTerminalGovernanceResponderService, RoomTerminalGovernanceServiceError,
    RoomTerminalGovernanceSession, RoomTerminalGovernanceSessionIo,
    SessionBoundContentProviderClaim, SessionBoundRoomBrandingProviderClaim,
    SessionBoundRoomDurabilityClaim, SessionBoundRoomLiveHeads, SessionBoundRoomLiveKeepalive,
    SessionBoundRoomLiveOperation, SessionBoundRoomLiveRecord, SessionBoundRoomPresence,
    SessionBoundRoomProviderHint, SessionBoundRoomTyping, SpaceBlobPreflightClient,
    SpaceBlobPreflightClientError, SpaceBlobPreflightHandler, SpaceBlobPreflightInitiatorService,
    SpaceBlobPreflightProtocolError, SpaceBlobPreflightResponderService,
    SpaceBlobPreflightServiceError, SpaceBlobPreflightSession, UnverifiedMailboxFetchFrame,
    UnverifiedMailboxFetchResult, UnverifiedMailboxResolveResult,
    reserve_fetch_complete_response_bytes, reserve_fetch_response_bytes,
    reserve_fetch_response_components,
};
pub use resources::{
    AUTHORITY_EXCHANGE_DIRECTION_BYTE_LIMIT, AUTHORITY_EXCHANGE_GLOBAL_HARD_MAX,
    AUTHORITY_EXCHANGE_SERVICE_ALLOWANCE, AUTHORITY_TRANSFER_HARD_MAX,
    AUTHORITY_TRANSFER_MIN_RATE_BYTES_PER_SECOND, AUTHORITY_TRANSFER_PAGE_ALLOWANCE,
    AuthorityExchangeDeadline, AuthorityExchangePolicy, AuthorityTransferPermit,
    AuthorityTransferResources, DEVICE_CATALOG_EXCHANGE_HARD_MAX,
    PEER_GOVERNANCE_EXCHANGE_HARD_MAX, PairingPreAuthorizationResources,
    PairingPreAuthorizationSessionPermit, ProtocolLimits, ProtocolResourceError, ProtocolRuntime,
    ROOM_JOIN_INBOUND_SESSIONS_PER_ACCOUNT, RoomJoinAccountSessionPermit, RoomJoinAccountSessions,
    manifest_authority_exchange_timeout,
};
pub use resources::{
    HubBiStream, HubConnectError, HubConnection, HubConnectionEvent, HubConnectionEvents,
    HubDialer, HubRecvStream, HubSendStream, HubStreamError, HubTransportObservation,
    HubTransportPath, wait_for_endpoint_addr_change,
};
pub use room_branding::{RoomAvatarValidationError, ValidatedRoomAvatar, validate_room_avatar};
pub use room_gossip::{
    ROOM_GOSSIP_DUPLICATE_WINDOW, ROOM_GOSSIP_MAX_ROUND, RoomGossipAction, RoomGossipAnnouncement,
    RoomGossipCore, RoomGossipTimer, RoomGossipTopicStats,
};
pub use router::{HubProtocol, HubProtocolHandler, HubRouterBuildError, HubRouterBuilder};
pub use scoped_attachment_permit::{
    SCOPED_ATTACHMENT_PERMIT_GLOBAL_LIMIT, SCOPED_ATTACHMENT_PERMIT_TTL_MS,
    ScopedAttachmentPermitAuthority, ScopedAttachmentPermitBook, ScopedAttachmentPermitError,
};
pub use scoped_link::{
    IrohScopedAcceptHandler, IrohScopedDialer, IrohScopedListener, MemoryNetwork,
    MemoryScopedDialer, MemoryScopedListener, ScopedDialer, ScopedLink, ScopedLinkClosed,
    ScopedLinkError, ScopedLinkFuture, ScopedListener, ScopedRecvStream, ScopedSendStream,
};
pub use space_blob_permit::{
    SPACE_BLOB_PERMIT_GLOBAL_LIMIT, SPACE_BLOB_PERMIT_TTL_MS, SpaceBlobPermitAuthority,
    SpaceBlobPermitBook, SpaceBlobPermitError,
};
pub use space_blob_request::{
    SpaceBlobRequestTranslationError, translate_space_blob_get, translate_space_blob_get_request,
};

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
        ALPN_DEVICE_CATALOG => Some("device-catalog"),
        ALPN_PEER_GOVERNANCE => Some("peer-governance"),
        ALPN_MANIFEST_REFRESH => Some("manifest-refresh"),
        ALPN_ROOM_LIVE => Some("room-live"),
        ALPN_ROOM_SYNC => Some("room-sync"),
        ALPN_ROOM_JOIN => Some("room-join"),
        ALPN_ROOM_BOOTSTRAP => Some("room-bootstrap"),
        ALPN_ROOM_SIBLING_BOOTSTRAP => Some("room-sibling-bootstrap"),
        ALPN_SPACE_BLOB_PREFLIGHT => Some("space-blob-preflight"),
        ALPN_ROOM_TERMINAL_GOVERNANCE => Some("room-terminal-governance"),
        ALPN_ROOM_TERMINAL_GOVERNANCE_ACCEPTANCE => Some("room-terminal-governance-acceptance"),
        ALPN_BYTE_STREAM => Some("byte-stream"),
        ALPN_LIVE_AUDIO => Some("live-audio"),
        ALPN_ACCOUNT_RECOVERY => Some("account-recovery"),
        _ => None,
    }
}
