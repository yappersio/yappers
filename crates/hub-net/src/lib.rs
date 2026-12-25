//! Iroh transport boundary for Hub protocols.
//!
//! Endpoint construction and ALPN handlers live behind typed Hub protocol
//! registration. Product authorization and state remain outside this crate.

mod address_policy;
#[cfg(any(target_os = "android", test))]
mod android_dns;
mod authenticated_peer;
#[cfg(target_os = "android")]
pub use android_dns::set_android_dns;

mod blob_gc;
mod blob_pool;
mod blob_protocol;
pub mod blobs;
mod connection_observer;
pub mod dht;
mod diagnostics;
pub mod endpoint;
mod frame_budget;
pub mod frame_io;
pub use frame_budget::FrameByteBudget;
pub mod live_audio;
#[cfg(any(test, feature = "swarm-hooks"))]
pub mod local_pkarr;
/// Explicit installed mailbox pins and their verified configured service entries.
pub mod mailbox_catalog;
/// Signed current mailbox discovery verified against configured service pins.
pub mod mailbox_probe;
pub mod peer_protocol;
pub mod protocols;
pub mod push;
mod recovery_paged_io;
mod relay_budget;
mod relay_date;
pub mod relays;
pub use relay_budget::{
    RELAY_BLOB_CALL_SHARE_PERCENT, RELAY_BLOB_IDLE_BYTES_PER_SECOND,
    RELAY_BLOB_MIN_BYTES_PER_SECOND, RELAY_BLOB_SHARE_PERCENT, RELAY_CLIENT_BYTES_PER_SECOND,
    RelayAudioSessionClaim, RelayBudget, RelayBudgetClaim, RelayPriority,
};
mod request_work;
pub mod resources;
mod room_branding;
mod room_gossip;
pub mod router;
mod scoped_attachment_permit;
pub mod scoped_link;
pub mod short_code_registry;
mod space_blob_request;
#[cfg(feature = "swarm-hooks")]
pub mod swarm_hooks;
pub mod voice_link;

use hub_core::{
    ALPN_ACCOUNT_BACKUP, ALPN_ACCOUNT_RECOVERY_PAGED, ALPN_BOT_ADD, ALPN_DEVICE_CATALOG,
    ALPN_DEVICE_SYNC, ALPN_DM_HISTORY, ALPN_FRIEND_PACKET, ALPN_FRIEND_REQUEST, ALPN_LINK_PREVIEW,
    ALPN_LIVE_AUDIO, ALPN_MAILBOX, ALPN_MANIFEST_REFRESH, ALPN_PAIRING, ALPN_PEER_GOVERNANCE,
    ALPN_PROFILE_PHOTO, ALPN_VOICE_LINK, MVP_ALPNS,
};

pub type IrohEndpoint = iroh::Endpoint;
pub type IrohEndpointAddr = iroh::EndpointAddr;
pub type IrohEndpointId = iroh::EndpointId;
pub type IrohRelayUrl = iroh::RelayUrl;
pub type IrohSecretKey = iroh::SecretKey;
pub type HubRouter = iroh::protocol::Router;
pub type EndpointBindError = iroh::endpoint::BindError;
pub type ProtocolAcceptError = iroh::protocol::AcceptError;

pub use address_policy::{
    is_public_address, may_dial_unasked, runs_in_privacy_mode, shareable_addr,
    without_private_addresses,
};
pub use authenticated_peer::AuthenticatedTransportPeer;
pub use blob_pool::{
    BLOB_POOL_IDLE, BLOB_POOL_MAX_CONNECTIONS, BlobConnectionPool, PooledBlobConnection,
};
#[cfg(any(test, feature = "test-support"))]
pub use blob_protocol::BlobStreamLimits;
pub use blob_protocol::{BlobProtocol, MAX_CONCURRENT_BLOB_STREAMS};
pub use blobs::providers::{
    MAX_PROVIDER_CANDIDATES, ProviderCandidate, ProviderCandidateKey, ProviderHealth,
    ProviderHealthSnapshot, ProviderSelectionError,
};
pub use blobs::{
    BlobFetchInterruption, BlobStoreError, CheckedCiphertext, CiphertextBlobLease,
    CiphertextBlobReader, CiphertextBlobStatus, CiphertextGcGuard, CiphertextImport,
    CiphertextInventory, CiphertextSink, ContentPin, ContentPinMutationObserver,
    FilesystemBlobStore, PhysicalBlobHash, PhysicalBlobPin, PlannedSpaceBlobSpan,
    PreparedSpaceBlobFetch, PreparedSpaceBlobRange, SPACE_BLOB_GET_IDLE_TIMEOUT,
    ScopedAttachmentPin, SpaceAttachmentPinInstall, SpaceBlobFetchPreparation,
    SpaceBlobRangesPreparation, SpaceBlobSpanPreparation, StoredCiphertextBlob,
    VerifiedSpaceBlobDownload,
};
pub use connection_observer::{
    ConnectedEndpointObservation, ConnectionPurpose, ConnectionPurposeKind, DirectPathClass,
    EndpointConnectionSnapshot, clear_endpoint_purpose, direct_live_connections,
    endpoint_connection_snapshot, endpoint_purpose, live_connections, live_peers, relay_host_label,
    tag_endpoint_purpose, tag_unverified_endpoint_purpose,
};
#[cfg(feature = "swarm-hooks")]
pub use connection_observer::{
    EndpointConnectionRoute, endpoint_connection_route, endpoint_connection_route_to,
};
pub use connection_observer::{EndpointHomeRelay, endpoint_home_relays};
pub use diagnostics::{
    HubTransportDiagnosticEvent, HubTransportDiagnosticEvents, HubTransportDiagnosticOutcome,
};
pub use endpoint::{
    ADDRESS_RECORD_REPUBLISH_EVERY, EndpointConfig, EndpointHintError, EndpointMode,
    EndpointNotReachable, LanBinding, PrivateLanWatch, blob_fetch_transport_config,
    endpoint_addr_from_device_route, endpoint_addr_from_hints, endpoint_addr_from_id,
    is_private_lan_address, wait_until_reachable, wait_until_reachable_or_last_resort,
};
pub use frame_io::{
    AuthorityExchangeFrameBudget, FrameIoError, GenericFrameIoError, OwnedFrame,
    PEER_UNSUPPORTED_CODE, read_frame, read_frame_generic, read_frame_or_eof,
    read_frame_with_authority_exchange_admission, read_frame_with_authority_exchange_budget,
    read_frame_with_byte_budget, read_wire_body, write_frame, write_frame_generic,
    write_frame_until, write_wire_body,
};
/// A handle of a connection that does not keep it open.
pub use iroh::endpoint::WeakConnectionHandle;
pub use mailbox_probe::{
    ProbeError as MailboxProbeError, ProbeOutcome, ProbeRequest, probe_mailbox,
};
pub use peer_protocol::{
    AlpnConnectError, PEER_LACKS_PROTOCOL_CAPACITY, PEER_LACKS_PROTOCOL_CONFIRM_SPACING,
    PEER_LACKS_PROTOCOL_CONFIRM_WINDOW, PEER_LACKS_PROTOCOL_FIRST_BLOCK,
    PEER_LACKS_PROTOCOL_MAX_BLOCK, PeerLacksProtocol, connect_alpn, connect_alpn_with_transport,
    forget_local_endpoint, note_peer_refused_protocol, note_peer_speaks_protocol,
    peer_lacks_protocol,
};
pub use protocols::friend_recovery;
/// Bounded mailbox transport and connection-bound reader sessions.
pub use protocols::mailbox;
pub use protocols::{
    BotAddClientError, BotAddHandler, BotAddService, BotAddServiceError, CONNECTION_IDLE_TIMEOUT,
    ConnectionPool, DeviceCatalogClient, DeviceCatalogClientError, DeviceCatalogHandler,
    DeviceCatalogService, DeviceCatalogServiceError, DialClass, FriendControlBody,
    FriendPacketClient, FriendPacketClientError, FriendPacketHandler, FriendPacketService,
    FriendPacketServiceError, FriendReceipt, FriendRequestClient, FriendRequestClientError,
    FriendRequestHandler, FriendRequestService, FriendRequestServiceError, FriendTypingSendError,
    FriendTypingSendOutcome, HubCardGovernanceBootstrapResponse,
    HubCardGovernanceBootstrapResponseBuildError, HubCardGovernanceBootstrapResponseBuilder,
    LinkPreviewClientError, LinkPreviewHandler, LinkPreviewProvider, LiveNoticeKind,
    MAX_DEVICE_CATALOG_RESPONSE_BYTES, MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_SESSION_BYTES,
    MAX_MANIFEST_REFRESH_FRAMED_RESPONSE_BYTES, MAX_MANIFEST_REFRESH_RESPONSE_BODY_BYTES,
    MAX_PEER_GOVERNANCE_RESPONSE_BYTES, MailboxClient, MailboxHandler, MailboxService,
    MailboxSession, ManifestRefreshClient, ManifestRefreshClientError, ManifestRefreshHandler,
    ManifestRefreshResponse, ManifestRefreshResponseBuilder, ManifestRefreshService,
    ManifestRefreshServiceError, PairingAccountHandler, PairingBootstrapDelivery,
    PairingBootstrapService, PairingClient, PairingClientError, PairingCombinedHandler,
    PairingComparisonAnswer, PairingComparisonPoll, PairingGovernanceProvider, PairingHandler,
    PairingInvitationService, PairingRecoveryClient, PairingRecoveryClientError,
    PairingRecoveryInstallSession, PairingRecoveryService, PairingRecoveryServiceError,
    PairingResponseDelivery, PairingService, PairingServiceError, PeerGovernanceClient,
    PeerGovernanceClientError, PeerGovernanceHandler, PeerGovernanceService,
    PeerGovernanceServiceError, PreparedFriendReceipt, PreparedHubCardGovernanceBootstrapResponse,
    PreparedManifestRefreshResponse, PreparedPairingBootstrap, PreparedPairingRecovery,
    PreparedPairingResponse,
};
pub use recovery_paged_io::{ACCOUNT_RECOVERY_PAGED_DIRECTION_BYTES, AccountRecoveryPagedIo};
pub use relay_date::relay_clock_offset;
pub use relays::{
    AttemptRelayTrust, BUNDLED_RELAY_URLS, CustomRelays, CustomRelaysError, LastResortTask,
    LastResortTimings, MAX_CUSTOM_RELAYS, RelayChoice, RelayConnection, RelayFallbackTask,
    RelayFallbackTimings, RelayLivenessTask, RelayLivenessTimings, RelayProbeError, RelayReading,
    RelayRouteStatus, RelayStatusPublisher, RelayStatusUpdate, avoid_dead_custom_relays,
    avoid_dead_relays, default_relay_map, is_chosen_relay, last_resort_allowed,
    last_resort_relay_map, names_only_untrusted_relays, probe_relay, read_relay_states,
    spawn_last_resort, spawn_relay_fallback, spawn_relay_liveness, trust_own_device_relays,
    trust_relay_choice, trust_relays_for_attempt,
};
pub use request_work::solve_request_work;
pub use resources::{
    AUTHORITY_EXCHANGE_DIRECTION_BYTE_LIMIT, AUTHORITY_EXCHANGE_GLOBAL_HARD_MAX,
    AUTHORITY_EXCHANGE_SERVICE_ALLOWANCE, AUTHORITY_TRANSFER_HARD_MAX,
    AUTHORITY_TRANSFER_MIN_RATE_BYTES_PER_SECOND, AUTHORITY_TRANSFER_PAGE_ALLOWANCE,
    AuthorityExchangeDeadline, AuthorityExchangePolicy, AuthorityTransferPermit,
    AuthorityTransferResources, ConnectionStreams, DEVICE_CATALOG_EXCHANGE_HARD_MAX,
    PEER_GOVERNANCE_EXCHANGE_HARD_MAX, PairingPreAuthorizationResources,
    PairingPreAuthorizationSessionPermit, PeerStanding, ProtocolLimits, ProtocolResourceError,
    ProtocolRuntime, SourceAddress, StrangerConnections, StreamPermit,
    manifest_authority_exchange_timeout,
};
pub use resources::{
    HubBiStream, HubConnectError, HubConnection, HubConnectionEvent, HubConnectionEvents,
    HubDialer, HubRecvStream, HubSendStream, HubStreamError, HubTransportObservation,
    HubTransportPath, wait_for_endpoint_addr_change,
};
pub use room_branding::{
    RoomAvatarValidationError, ValidatedRoomAvatar, validate_room_avatar, validate_room_cover,
};
pub use room_gossip::{
    ROOM_GOSSIP_DISPATCH_TIMEOUT, ROOM_GOSSIP_DUPLICATE_WINDOW, ROOM_GOSSIP_GRAFT_RETRY,
    ROOM_GOSSIP_GRAFT_TIMEOUT, ROOM_GOSSIP_MAX_ROUND, RoomGossipAction, RoomGossipAnnouncement,
    RoomGossipCore, RoomGossipTimer, RoomGossipTopicStats,
    forget_process_state as forget_room_gossip_state, room_gossip_layout_broken,
};
pub use router::{
    HandshakeAdmissionPolicy, HubProtocol, HubProtocolHandler, HubRouterBuildError,
    HubRouterBuilder, KnownPeerEndpoints, KnownPeerGroup,
};
pub use scoped_attachment_permit::{
    SCOPED_ATTACHMENT_PERMIT_GLOBAL_LIMIT, SCOPED_ATTACHMENT_PERMIT_TTL_MS,
    ScopedAttachmentPermitAuthority, ScopedAttachmentPermitBook, ScopedAttachmentPermitError,
};
pub use scoped_link::{
    IrohScopedAcceptHandler, IrohScopedDialer, IrohScopedListener, MemoryNetwork,
    MemoryScopedDialer, MemoryScopedListener, ScopedControlledRecv, ScopedControlledRecvStream,
    ScopedControlledSend, ScopedControlledSendStream, ScopedDialer, ScopedLink, ScopedLinkClosed,
    ScopedLinkError, ScopedLinkFuture, ScopedLinkTransport, ScopedListener, ScopedRecvStream,
    ScopedSendStream, ScopedStreamReset, scoped_stream_reset_code,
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
        ALPN_DM_HISTORY => Some("dm-history"),
        ALPN_PROFILE_PHOTO => Some("profile-photo"),
        ALPN_ACCOUNT_BACKUP => Some("account-backup"),
        ALPN_PAIRING => Some("pairing"),
        ALPN_MAILBOX => Some("mailbox"),
        ALPN_DEVICE_CATALOG => Some("device-catalog"),
        ALPN_PEER_GOVERNANCE => Some("peer-governance"),
        ALPN_MANIFEST_REFRESH => Some("manifest-refresh"),
        ALPN_LIVE_AUDIO => Some("live-audio"),
        ALPN_ACCOUNT_RECOVERY_PAGED => Some("account-recovery-paged"),
        ALPN_BOT_ADD => Some("bot-add"),
        ALPN_LINK_PREVIEW => Some("link-preview"),
        ALPN_VOICE_LINK => Some("voice-link"),
        _ => None,
    }
}

#[cfg(feature = "swarm-hooks")]
pub mod swarm_inbound;

#[cfg(any(test, feature = "test-support"))]
pub use blobs::BlobReconciliationMetrics;
