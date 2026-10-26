mod artifact_authority;
mod connection_pool;
mod device_catalog;
mod friend_packet;
mod friend_request;
mod mailbox;
/// Current mailbox adapters, compiled separately until product integration.
pub mod mailbox_next;
mod manifest_refresh;
mod pairing;
mod pairing_dispatch;
mod pairing_recovery;
mod peer_governance;

pub use connection_pool::ConnectionPool;
pub use device_catalog::{
    DeviceCatalogClient, DeviceCatalogClientError, DeviceCatalogHandler, DeviceCatalogService,
    DeviceCatalogServiceError, MAX_DEVICE_CATALOG_RESPONSE_BYTES,
};
pub use friend_packet::{
    FriendPacketClient, FriendPacketClientError, FriendPacketHandler, FriendPacketService,
    FriendPacketServiceError, FriendTypingSendError, FriendTypingSendOutcome,
};
pub use friend_request::{
    FriendControlBody, FriendReceipt, FriendRequestClient, FriendRequestClientError,
    FriendRequestHandler, FriendRequestService, FriendRequestServiceError, PreparedFriendReceipt,
};
pub use mailbox::{
    FetchedRecoveryClosure, MAX_MAILBOX_FETCH_RESPONSE_BYTES, MailboxClient, MailboxClientError,
    MailboxFetchFrame, MailboxFetchFrames, MailboxFetchItemBody, MailboxFetchResponseFrames,
    MailboxItemFrame, MailboxPeer, MailboxProtocolHandler, MailboxProtocolRequest,
    MailboxProtocolResponse, MailboxProtocolService, MailboxProtocolServiceError,
    RecoveryReadError, RecoveryReadPageSource, RecoveryReadPages, UnverifiedMailboxFetchFrame,
    UnverifiedMailboxFetchResult, UnverifiedMailboxResolveResult,
    reserve_fetch_complete_response_bytes, reserve_fetch_response_bytes,
    reserve_fetch_response_components,
};
pub use manifest_refresh::{
    HubCardGovernanceBootstrapResponse, HubCardGovernanceBootstrapResponseBuildError,
    HubCardGovernanceBootstrapResponseBuilder, MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_SESSION_BYTES,
    MAX_MANIFEST_REFRESH_FRAMED_RESPONSE_BYTES, MAX_MANIFEST_REFRESH_RESPONSE_BODY_BYTES,
    ManifestRefreshClient, ManifestRefreshClientError, ManifestRefreshHandler,
    ManifestRefreshResponse, ManifestRefreshResponseBuilder, ManifestRefreshService,
    ManifestRefreshServiceError, PreparedHubCardGovernanceBootstrapResponse,
    PreparedManifestRefreshResponse,
};
pub use pairing::{
    PairingBootstrapDelivery, PairingBootstrapService, PairingClient, PairingClientError,
    PairingGovernanceProvider, PairingHandler, PairingResponseDelivery, PairingService,
    PairingServiceError, PreparedPairingBootstrap, PreparedPairingResponse,
};
pub use pairing_dispatch::{PairingCombinedHandler, PairingRecoveryHandler};
pub use pairing_recovery::{
    PairingRecoveryClient, PairingRecoveryClientError, PairingRecoveryInstallSession,
    PairingRecoveryService, PairingRecoveryServiceError, PreparedPairingRecovery,
};
pub use peer_governance::{
    MAX_PEER_GOVERNANCE_RESPONSE_BYTES, PeerGovernanceClient, PeerGovernanceClientError,
    PeerGovernanceHandler, PeerGovernanceService, PeerGovernanceServiceError,
};
