mod artifact_authority;
pub mod bot_add;
mod connection_pool;
mod device_catalog;
mod friend_packet;
/// Independent root-authorized history protocol on the retained friend ALPN.
pub mod friend_recovery;
mod friend_request;
pub(crate) mod hub_link;
/// A mailbox host's link preview service and its client.
pub mod link_preview;
/// Current bounded mailbox service/client on the shared Hub transport.
pub mod mailbox;
mod manifest_refresh;
mod pairing;
mod pairing_dispatch;
mod pairing_recovery;
mod peer_governance;

pub use bot_add::{BotAddClientError, BotAddHandler, BotAddService, BotAddServiceError};
pub use connection_pool::{CONNECTION_IDLE_TIMEOUT, ConnectionPool, DialClass};
pub use device_catalog::{
    DeviceCatalogClient, DeviceCatalogClientError, DeviceCatalogHandler, DeviceCatalogService,
    DeviceCatalogServiceError, MAX_DEVICE_CATALOG_RESPONSE_BYTES,
};
pub use friend_packet::{
    FriendPacketClient, FriendPacketClientError, FriendPacketHandler, FriendPacketService,
    FriendPacketServiceError, FriendTypingSendError, FriendTypingSendOutcome, LiveNoticeKind,
};
pub use friend_request::{
    FriendControlBody, FriendReceipt, FriendRequestClient, FriendRequestClientError,
    FriendRequestHandler, FriendRequestService, FriendRequestServiceError, PreparedFriendReceipt,
};
pub use link_preview::{
    LinkPreviewClientError, LinkPreviewHandler, LinkPreviewProvider, fetch_link_preview,
};
pub use mailbox::{MailboxClient, MailboxHandler, MailboxService, MailboxSession};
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
    PairingComparisonAnswer, PairingComparisonPoll, PairingGovernanceProvider, PairingHandler,
    PairingInvitationService, PairingResponseDelivery, PairingService, PairingServiceError,
    PreparedPairingBootstrap, PreparedPairingResponse,
};
pub use pairing_dispatch::{PairingAccountHandler, PairingCombinedHandler};
pub use pairing_recovery::{
    PairingRecoveryClient, PairingRecoveryClientError, PairingRecoveryInstallSession,
    PairingRecoveryService, PairingRecoveryServiceError, PreparedPairingRecovery,
};
pub use peer_governance::{
    MAX_PEER_GOVERNANCE_RESPONSE_BYTES, PeerGovernanceClient, PeerGovernanceClientError,
    PeerGovernanceHandler, PeerGovernanceService, PeerGovernanceServiceError,
};
