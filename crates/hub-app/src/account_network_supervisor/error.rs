use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountNetworkFailureClass {
    SupervisorStopped,
    CleanupAmbiguous,
    RestartCounterExhausted,
    AuthorityUnstable,
    MailboxRoute,
    RestartValidationStopFailed,
    AccountNotInitialized,
    ClockUnavailable,
    ClockOverflow,
    ChildShutdown,
    StartupCleanup,
    RelationshipPublicationStartupFatal,
    AuthorityChanged,
    AuthorityRestartRequired,
    Protocol,
    RebuildSyncedRelationshipDescriptorMismatch,
    RebuildSyncedRelationshipGovernanceMismatch,
    RebuildSyncedRelationshipPeerAuthorityMissing,
    RebuildPrepare,
    RebuildCandidateChanged,
    RebuildCandidateMismatch,
    RebuildStore,
    RebuildAuthority,
    ManifestAuthority,
    HubCard,
    DeviceRouteEnvelope,
    EndpointHints,
    DeliveryRetry,
    MailboxInbox,
    LocalMailboxRoute,
    MailboxPoll,
    ManifestRefresh,
    RoutePublication,
    AccountSync,
    InboxProcessing,
    RelationshipPublication,
    PairingRuntime,
    LocalAccountActivation,
}

impl AccountNetworkFailureClass {
    #[must_use]
    pub const fn as_code(self) -> &'static str {
        match self {
            Self::SupervisorStopped => "supervisor_stopped",
            Self::CleanupAmbiguous => "cleanup_ambiguous",
            Self::RestartCounterExhausted => "restart_counter_exhausted",
            Self::AuthorityUnstable => "authority_unstable",
            Self::MailboxRoute => "mailbox_route",
            Self::RestartValidationStopFailed => "restart_validation_stop_failed",
            Self::AccountNotInitialized => "account_not_initialized",
            Self::ClockUnavailable => "clock_unavailable",
            Self::ClockOverflow => "clock_overflow",
            Self::ChildShutdown => "child_shutdown",
            Self::StartupCleanup => "startup_cleanup",
            Self::RelationshipPublicationStartupFatal => "relationship_publication_startup_fatal",
            Self::AuthorityChanged => "authority_changed",
            Self::AuthorityRestartRequired => "authority_restart_required",
            Self::Protocol => "protocol",
            Self::RebuildSyncedRelationshipDescriptorMismatch => {
                "rebuild_synced_relationship_descriptor_mismatch"
            }
            Self::RebuildSyncedRelationshipGovernanceMismatch => {
                "rebuild_synced_relationship_governance_mismatch"
            }
            Self::RebuildSyncedRelationshipPeerAuthorityMissing => {
                "rebuild_synced_relationship_peer_authority_missing"
            }
            Self::RebuildPrepare => "rebuild_prepare",
            Self::RebuildCandidateChanged => "rebuild_candidate_changed",
            Self::RebuildCandidateMismatch => "rebuild_candidate_mismatch",
            Self::RebuildStore => "rebuild_store",
            Self::RebuildAuthority => "rebuild_authority",
            Self::ManifestAuthority => "manifest_authority",
            Self::HubCard => "hub_card",
            Self::DeviceRouteEnvelope => "device_route",
            Self::EndpointHints => "endpoint_hints",
            Self::DeliveryRetry => "delivery_retry",
            Self::MailboxInbox => "mailbox_inbox",
            Self::LocalMailboxRoute => "local_mailbox_route",
            Self::MailboxPoll => "mailbox_poll",
            Self::ManifestRefresh => "manifest_refresh",
            Self::RoutePublication => "route_publication",
            Self::AccountSync => "account_sync",
            Self::InboxProcessing => "inbox_processing",
            Self::RelationshipPublication => "relationship_publication",
            Self::PairingRuntime => "pairing_runtime",
            Self::LocalAccountActivation => "local_account_activation",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CleanupDisposition {
    ProvenClean,
    Ambiguous,
}

impl CleanupDisposition {
    #[must_use]
    pub const fn combine(self, other: Self) -> Self {
        if matches!(self, Self::Ambiguous) || matches!(other, Self::Ambiguous) {
            Self::Ambiguous
        } else {
            Self::ProvenClean
        }
    }
}

#[derive(Clone, Copy, Debug, thiserror::Error)]
pub enum AccountNetworkTransportReadinessError {
    #[error("account transport is closed")]
    Closed,
    #[error("account transport has no bound socket")]
    Unbound,
    #[error("account transport readiness deadline elapsed")]
    Timeout,
}

pub(super) fn classify_runtime_failure(
    error: &AccountNetworkRuntimeError,
) -> AccountNetworkFailureClass {
    match error {
        AccountNetworkRuntimeError::AccountNotInitialized => {
            AccountNetworkFailureClass::AccountNotInitialized
        }
        AccountNetworkRuntimeError::ClockUnavailable => {
            AccountNetworkFailureClass::ClockUnavailable
        }
        AccountNetworkRuntimeError::ClockOverflow => AccountNetworkFailureClass::ClockOverflow,
        AccountNetworkRuntimeError::Shutdown { .. } => AccountNetworkFailureClass::ChildShutdown,
        AccountNetworkRuntimeError::RelationshipPublicationStartupFatal { .. } => {
            AccountNetworkFailureClass::RelationshipPublicationStartupFatal
        }
        AccountNetworkRuntimeError::StartupCleanup { .. } => {
            AccountNetworkFailureClass::StartupCleanup
        }
        AccountNetworkRuntimeError::AuthorityChanged { .. } => {
            AccountNetworkFailureClass::AuthorityChanged
        }
        AccountNetworkRuntimeError::AuthorityRestartRequired { .. } => {
            AccountNetworkFailureClass::AuthorityRestartRequired
        }
        AccountNetworkRuntimeError::AccountRestore(_) => {
            AccountNetworkFailureClass::LocalAccountActivation
        }
        AccountNetworkRuntimeError::Protocol(_) => AccountNetworkFailureClass::Protocol,
        AccountNetworkRuntimeError::RebuildAccountView(error) => classify_rebuild_failure(error),
        AccountNetworkRuntimeError::ManifestAuthority(_) => {
            AccountNetworkFailureClass::ManifestAuthority
        }
        AccountNetworkRuntimeError::HubCard(_) => AccountNetworkFailureClass::HubCard,
        AccountNetworkRuntimeError::DeviceRouteEnvelope(_) => {
            AccountNetworkFailureClass::DeviceRouteEnvelope
        }
        AccountNetworkRuntimeError::EndpointHints(_) => AccountNetworkFailureClass::EndpointHints,
        AccountNetworkRuntimeError::DeliveryRetry(_) => AccountNetworkFailureClass::DeliveryRetry,
        AccountNetworkRuntimeError::MailboxInbox(_) => AccountNetworkFailureClass::MailboxInbox,
        AccountNetworkRuntimeError::LocalMailboxRoute(_) => {
            AccountNetworkFailureClass::LocalMailboxRoute
        }
        AccountNetworkRuntimeError::MailboxPoll(_) => AccountNetworkFailureClass::MailboxPoll,
        AccountNetworkRuntimeError::ManifestRefresh(_) => {
            AccountNetworkFailureClass::ManifestRefresh
        }
        AccountNetworkRuntimeError::RoutePublication(_) => {
            AccountNetworkFailureClass::RoutePublication
        }
        AccountNetworkRuntimeError::AccountSync(_) => AccountNetworkFailureClass::AccountSync,
        AccountNetworkRuntimeError::InboxProcessing(_) => {
            AccountNetworkFailureClass::InboxProcessing
        }
        AccountNetworkRuntimeError::RelationshipPublication(_) => {
            AccountNetworkFailureClass::RelationshipPublication
        }
        AccountNetworkRuntimeError::PairingRuntime(_) => AccountNetworkFailureClass::PairingRuntime,
        AccountNetworkRuntimeError::LocalAccountActivation(_) => {
            AccountNetworkFailureClass::LocalAccountActivation
        }
    }
}

pub(super) fn classify_primary_runtime_failure(
    error: &AccountNetworkRuntimeError,
) -> AccountNetworkFailureClass {
    match error {
        AccountNetworkRuntimeError::StartupCleanup { startup, .. } => {
            classify_primary_runtime_failure(startup)
        }
        _ => classify_runtime_failure(error),
    }
}

pub(super) fn runtime_cleanup_child(
    error: &AccountNetworkRuntimeError,
) -> Option<crate::AccountNetworkChildRuntime> {
    match error {
        AccountNetworkRuntimeError::Shutdown { child }
        | AccountNetworkRuntimeError::StartupCleanup { child, .. } => Some(*child),
        _ => None,
    }
}

pub(super) fn primary_runtime_detail(error: &AccountNetworkRuntimeError) -> Option<&'static str> {
    match error {
        AccountNetworkRuntimeError::StartupCleanup { startup, .. } => {
            primary_runtime_detail(startup)
        }
        AccountNetworkRuntimeError::RoutePublication(error) => Some(error.as_code()),
        _ => None,
    }
}

pub(super) fn classify_rebuild_failure(
    error: &crate::RebuildAccountViewError,
) -> AccountNetworkFailureClass {
    match error {
        crate::RebuildAccountViewError::Prepare(error) => match error.as_ref() {
            crate::AccountViewPublicationError::SyncedRelationshipDescriptorMismatch => {
                AccountNetworkFailureClass::RebuildSyncedRelationshipDescriptorMismatch
            }
            crate::AccountViewPublicationError::SyncedRelationshipGovernanceMismatch => {
                AccountNetworkFailureClass::RebuildSyncedRelationshipGovernanceMismatch
            }
            crate::AccountViewPublicationError::SyncedRelationshipPeerAuthorityMissing => {
                AccountNetworkFailureClass::RebuildSyncedRelationshipPeerAuthorityMissing
            }
            crate::AccountViewPublicationError::Store(_)
            | crate::AccountViewPublicationError::GovernanceStore(_)
            | crate::AccountViewPublicationError::Governance(_)
            | crate::AccountViewPublicationError::Manifest(_)
            | crate::AccountViewPublicationError::DocumentCatalog(_)
            | crate::AccountViewPublicationError::Source(_)
            | crate::AccountViewPublicationError::Account(_)
            | crate::AccountViewPublicationError::Document(_)
            | crate::AccountViewPublicationError::RelationshipDocument(_)
            | crate::AccountViewPublicationError::View(_)
            | crate::AccountViewPublicationError::Canonical(_)
            | crate::AccountViewPublicationError::Limit(_)
            | crate::AccountViewPublicationError::PeerGovernance(_)
            | crate::AccountViewPublicationError::RelationshipStoreShape(_)
            | crate::AccountViewPublicationError::RelationshipStoreBuild(_)
            | crate::AccountViewPublicationError::RelationshipPolicy(_)
            | crate::AccountViewPublicationError::Lane(_)
            | crate::AccountViewPublicationError::Direction(_)
            | crate::AccountViewPublicationError::Pair(_)
            | crate::AccountViewPublicationError::Private(_)
            | crate::AccountViewPublicationError::EvidenceMismatch => {
                AccountNetworkFailureClass::RebuildPrepare
            }
        },
        crate::RebuildAccountViewError::Store(
            hub_store::AccountViewCheckpointStoreError::CandidateChanged,
        ) => AccountNetworkFailureClass::RebuildCandidateChanged,
        crate::RebuildAccountViewError::Store(
            hub_store::AccountViewCheckpointStoreError::CandidateMismatch,
        ) => AccountNetworkFailureClass::RebuildCandidateMismatch,
        crate::RebuildAccountViewError::Store(
            hub_store::AccountViewCheckpointStoreError::Store(_)
            | hub_store::AccountViewCheckpointStoreError::Governance(_)
            | hub_store::AccountViewCheckpointStoreError::Source(_)
            | hub_store::AccountViewCheckpointStoreError::Manifest(_)
            | hub_store::AccountViewCheckpointStoreError::Document(_)
            | hub_store::AccountViewCheckpointStoreError::Relationship(_)
            | hub_store::AccountViewCheckpointStoreError::PairingCatchUp(_)
            | hub_store::AccountViewCheckpointStoreError::InvalidCheckpoint
            | hub_store::AccountViewCheckpointStoreError::InvalidPublication
            | hub_store::AccountViewCheckpointStoreError::UsageMismatch
            | hub_store::AccountViewCheckpointStoreError::PeerGovernance,
        ) => AccountNetworkFailureClass::RebuildStore,
        crate::RebuildAccountViewError::Authority(_) => {
            AccountNetworkFailureClass::RebuildAuthority
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AccountNetworkSupervisorError {
    #[error("account network supervisor is stopped")]
    Stopped,
    #[error("a previous network owner did not prove clean shutdown")]
    CleanupAmbiguous,
    #[error("account network supervisor restart counter is exhausted")]
    RestartCounterExhausted,
    #[error("account network authority did not stabilize during bounded restart")]
    AuthorityUnstable,
    #[error("preferred local mailbox route is unavailable: {0}")]
    MailboxRoute(LocalHubCardError),
    #[error("incoming live-audio session receiver is unavailable: {0}")]
    IncomingAudio(Box<AccountNetworkRuntimeError>),
    #[error("account network route refresh was deferred: {failure:?}")]
    RefreshDeferred { failure: AccountNetworkFailureClass },
    #[error("account network shutdown failed: {0}")]
    Shutdown(Box<AccountNetworkRuntimeError>),
    #[error("account network authority restart failed: {0}")]
    Restart(Box<AccountNetworkRuntimeError>),
    #[error("account network restart validation failed: {0}")]
    RestartValidation(Box<AccountNetworkRuntimeError>),
    #[error(
        "account network restart validation failed ({validation}) and shutdown also failed ({shutdown})"
    )]
    RestartValidationStopFailed {
        validation: Box<AccountNetworkRuntimeError>,
        shutdown: Box<AccountNetworkRuntimeError>,
    },
}

impl AccountNetworkSupervisorError {
    /// Swarm spam run 3: whether starting the network again later may
    /// succeed. A host retries a transient start failure after
    /// [`AccountNetworkSupervisor::start_retry_delay`], so a device never
    /// stays offline until the app restarts, and shows only a permanent one
    /// as an error: a stopped or revoked network, a previous owner that did
    /// not prove its shutdown clean (nothing starts again in this process),
    /// an exhausted restart counter, no account, or a clock past its range.
    #[must_use]
    pub fn is_transient(&self) -> bool {
        if matches!(self.cleanup_disposition(), CleanupDisposition::Ambiguous) {
            return false;
        }
        match self {
            Self::Stopped
            | Self::CleanupAmbiguous
            | Self::RestartCounterExhausted
            | Self::Shutdown(_)
            | Self::RestartValidationStopFailed { .. } => false,
            Self::Restart(error) | Self::RestartValidation(error) => !matches!(
                classify_primary_runtime_failure(error),
                AccountNetworkFailureClass::AccountNotInitialized
                    | AccountNetworkFailureClass::ClockOverflow
                    | AccountNetworkFailureClass::RelationshipPublicationStartupFatal
            ),
            Self::AuthorityUnstable
            | Self::MailboxRoute(_)
            | Self::IncomingAudio(_)
            | Self::RefreshDeferred { .. } => true,
        }
    }

    #[must_use]
    pub fn failure_class(&self) -> AccountNetworkFailureClass {
        match self {
            Self::Stopped => AccountNetworkFailureClass::SupervisorStopped,
            Self::CleanupAmbiguous => AccountNetworkFailureClass::CleanupAmbiguous,
            Self::RestartCounterExhausted => AccountNetworkFailureClass::RestartCounterExhausted,
            Self::AuthorityUnstable => AccountNetworkFailureClass::AuthorityUnstable,
            Self::MailboxRoute(_) => AccountNetworkFailureClass::MailboxRoute,
            Self::RefreshDeferred { failure } => *failure,
            Self::IncomingAudio(error)
            | Self::Shutdown(error)
            | Self::Restart(error)
            | Self::RestartValidation(error) => classify_runtime_failure(error),
            Self::RestartValidationStopFailed { .. } => {
                AccountNetworkFailureClass::RestartValidationStopFailed
            }
        }
    }

    #[must_use]
    pub fn cleanup_disposition(&self) -> CleanupDisposition {
        match self {
            Self::CleanupAmbiguous
            | Self::Shutdown(_)
            | Self::RestartValidationStopFailed { .. } => CleanupDisposition::Ambiguous,
            Self::IncomingAudio(error) | Self::Restart(error)
                if matches!(
                    classify_runtime_failure(error),
                    AccountNetworkFailureClass::ChildShutdown
                        | AccountNetworkFailureClass::StartupCleanup
                ) =>
            {
                CleanupDisposition::Ambiguous
            }
            Self::Stopped
            | Self::RestartCounterExhausted
            | Self::AuthorityUnstable
            | Self::MailboxRoute(_)
            | Self::IncomingAudio(_)
            | Self::RefreshDeferred { .. }
            | Self::Restart(_)
            | Self::RestartValidation(_) => CleanupDisposition::ProvenClean,
        }
    }

    #[must_use]
    pub fn primary_failure_class(&self) -> AccountNetworkFailureClass {
        match self {
            Self::Stopped => AccountNetworkFailureClass::SupervisorStopped,
            Self::CleanupAmbiguous => AccountNetworkFailureClass::CleanupAmbiguous,
            Self::RestartCounterExhausted => AccountNetworkFailureClass::RestartCounterExhausted,
            Self::AuthorityUnstable => AccountNetworkFailureClass::AuthorityUnstable,
            Self::MailboxRoute(_) => AccountNetworkFailureClass::MailboxRoute,
            Self::RefreshDeferred { failure } => *failure,
            Self::IncomingAudio(error)
            | Self::Shutdown(error)
            | Self::Restart(error)
            | Self::RestartValidation(error) => classify_primary_runtime_failure(error),
            Self::RestartValidationStopFailed { validation, .. } => {
                classify_primary_runtime_failure(validation)
            }
        }
    }

    #[must_use]
    pub fn primary_failure_code(&self) -> &'static str {
        match self {
            Self::IncomingAudio(error)
            | Self::Shutdown(error)
            | Self::Restart(error)
            | Self::RestartValidation(error) => primary_runtime_detail(error),
            Self::RestartValidationStopFailed { validation, .. } => {
                primary_runtime_detail(validation)
            }
            Self::Stopped
            | Self::CleanupAmbiguous
            | Self::RestartCounterExhausted
            | Self::AuthorityUnstable
            | Self::MailboxRoute(_)
            | Self::RefreshDeferred { .. } => None,
        }
        .unwrap_or_else(|| self.primary_failure_class().as_code())
    }

    #[must_use]
    pub fn cleanup_child_runtime(&self) -> Option<crate::AccountNetworkChildRuntime> {
        match self {
            Self::IncomingAudio(error)
            | Self::Shutdown(error)
            | Self::Restart(error)
            | Self::RestartValidation(error) => runtime_cleanup_child(error),
            Self::RestartValidationStopFailed { shutdown, .. } => runtime_cleanup_child(shutdown),
            Self::Stopped
            | Self::CleanupAmbiguous
            | Self::RestartCounterExhausted
            | Self::AuthorityUnstable
            | Self::MailboxRoute(_)
            | Self::RefreshDeferred { .. } => None,
        }
    }
}
