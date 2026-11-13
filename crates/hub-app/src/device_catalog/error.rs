//! The device catalog's error and its diagnostic codes.

#[derive(Debug, thiserror::Error)]
pub enum DeviceCatalogError {
    #[error(transparent)]
    ProfileCache(#[from] hub_store::ProfileCacheStoreError),
    #[error(transparent)]
    BackupTrust(#[from] hub_store::BackupBuddyStoreError),
    #[error(transparent)]
    ManifestAuthority(#[from] crate::ManifestAuthorityError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error(transparent)]
    FriendIngress(#[from] crate::FriendIngressError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Limit(#[from] hub_core::bounded::LimitError),
    #[error(transparent)]
    Shape(#[from] hub_core::device_catalog::DeviceCatalogShapeError),
    #[error(transparent)]
    Descriptor(#[from] hub_core::document::DocumentDescriptorError),
    #[error(transparent)]
    Store(#[from] hub_store::DocumentStoreError),
    #[error(transparent)]
    AccountView(Box<crate::AccountViewPublicationError>),
    #[error(transparent)]
    AccountViewCheckpoint(#[from] hub_store::AccountViewCheckpointStoreError),
    #[error(transparent)]
    GovernanceStore(#[from] hub_store::GovernanceStoreError),
    #[error(transparent)]
    Network(#[from] hub_net::DeviceCatalogClientError),
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
    #[error(transparent)]
    PairingCatchUp(Box<hub_store::PairingCatchUpStoreError>),
    #[error(transparent)]
    ManifestStore(#[from] hub_store::ManifestStoreError),
    #[error(transparent)]
    ManifestCatalog(#[from] hub_viewbase::ManifestCatalogError),
    #[error(transparent)]
    Rebuild(#[from] crate::AccountRebuildError),
    #[error(transparent)]
    RebuildAccountView(#[from] crate::RebuildAccountViewError),
    #[error(transparent)]
    PeerGovernanceStore(#[from] hub_store::PeerGovernanceStoreError),
    #[error(transparent)]
    CompleteGovernance(#[from] hub_viewbase::CompleteGovernanceError),
    #[error(transparent)]
    GovernanceManifest(#[from] hub_viewbase::ManifestError),
    #[error("device catalog authority changed during the operation")]
    AuthorityChanged,
    #[error("device catalog peer is not authorized by the current account manifest")]
    Unauthorized,
    #[error("device catalog requester's account manifest is not this device's current one")]
    RequesterManifestNotCurrent,
    #[error("device catalog pagination or final snapshot is invalid")]
    InvalidPagination,
    #[error("device catalog peer-governance target is unavailable or stale")]
    InvalidPeerGovernanceTarget,
    #[error("canonical account-core descriptor could not be constructed")]
    InvalidAccountCore,
    #[error(transparent)]
    HubCardStore(#[from] hub_store::HubCardStoreError),
    #[error(transparent)]
    RelationshipStore(#[from] hub_store::RelationshipStoreError),
}

impl From<hub_store::PairingCatchUpStoreError> for DeviceCatalogError {
    fn from(error: hub_store::PairingCatchUpStoreError) -> Self {
        Self::PairingCatchUp(Box::new(error))
    }
}

impl DeviceCatalogError {
    /// The stable diagnostic code of this error, as account sync reports it.
    #[must_use]
    pub fn as_code(&self) -> &'static str {
        use hub_net::DeviceCatalogClientError;

        match self {
            Self::Network(DeviceCatalogClientError::Connect(_)) => "network_connect",
            Self::Network(DeviceCatalogClientError::Stream(_)) => "network_stream",
            Self::Network(DeviceCatalogClientError::Frame(_)) => "network_frame",
            Self::Network(DeviceCatalogClientError::Resource(_)) => "network_resource",
            Self::Network(DeviceCatalogClientError::Body(_)) => "network_body",
            Self::Network(DeviceCatalogClientError::InvalidAuthority) => {
                "network_invalid_authority"
            }
            Self::Network(DeviceCatalogClientError::Timeout) => "network_timeout",
            Self::Network(DeviceCatalogClientError::InvalidPagination) => {
                "network_invalid_pagination"
            }
            Self::AuthorityChanged => "authority_changed",
            Self::Unauthorized => "unauthorized",
            Self::RequesterManifestNotCurrent => "manifest_not_current",
            Self::InvalidPagination => "invalid_pagination",
            Self::InvalidPeerGovernanceTarget => "invalid_peer_governance_target",
            Self::InvalidAccountCore => "invalid_account_core",
            Self::Store(_) => "document_store",
            Self::RelationshipStore(_) => "relationship_store",
            Self::ProfileCache(_) => "profile_cache",
            Self::BackupTrust(_) => "backup_trust_store",
            Self::AccountView(_) => "account_view",
            Self::AccountViewCheckpoint(_) => "account_view_checkpoint",
            Self::GovernanceStore(_) => "governance_store",
            Self::PairingCatchUp(_) => "pairing_catch_up",
            Self::ManifestStore(_) => "manifest_store",
            Self::PeerGovernanceStore(_) => "peer_governance_store",
            Self::ManifestAuthority(_)
            | Self::Canonical(_)
            | Self::FriendIngress(_)
            | Self::Crypto(_)
            | Self::Limit(_)
            | Self::Shape(_)
            | Self::Descriptor(_)
            | Self::Entropy(_)
            | Self::ManifestCatalog(_)
            | Self::Rebuild(_)
            | Self::RebuildAccountView(_)
            | Self::CompleteGovernance(_)
            | Self::GovernanceManifest(_)
            | Self::HubCardStore(_) => "local_validation",
        }
    }

    #[must_use]
    pub fn source_is_unavailable(&self) -> bool {
        matches!(
            self,
            Self::Network(
                hub_net::DeviceCatalogClientError::Connect(_)
                    | hub_net::DeviceCatalogClientError::Timeout
            )
        )
    }

    /// Whether a reachable source declined the exchange or answered nothing this device can
    /// use: it ends a request it does not admit -- one under another manifest than its own
    /// current one, as when either side's governance moved on -- without an answer, or its
    /// answer does not match this device's manifest. Nothing of its answer is kept; another
    /// source, or the same one once governance converged, may still answer.
    #[must_use]
    pub fn source_declined(&self) -> bool {
        match self {
            Self::Network(
                hub_net::DeviceCatalogClientError::Connect(_)
                | hub_net::DeviceCatalogClientError::Timeout,
            ) => false,
            Self::Network(_) | Self::Unauthorized | Self::InvalidPagination => true,
            _ => false,
        }
    }
}

impl From<crate::AccountViewPublicationError> for DeviceCatalogError {
    fn from(error: crate::AccountViewPublicationError) -> Self {
        Self::AccountView(Box::new(error))
    }
}
