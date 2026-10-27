//! Friend-code and friendship mutations through the active account network.

use std::time::Duration;

use hub_core::{
    friend::FriendDisplayName,
    friend_code::FriendCode,
    friend_invite::{FriendInvite, FriendInviteError},
    ids::FriendRequestId,
    request_work::RequestWork,
};
use hub_crypto::{DeviceKeyBundle, OsEntropy};

use crate::{
    AccountNetworkFailureClass, AccountNetworkRefresh, AccountNetworkSupervisor,
    AccountNetworkSupervisorError, CleanupDisposition, FriendCodeResolutionError,
    FriendControlDelivery, FriendControlOutboundError, LocalHubCardError,
    friend_code_resolution::{import_friend_invite_on_endpoint, resolve_friend_code_on_endpoint},
    friend_request_outbound::{send_friend_accept_on_endpoint, send_friend_request_on_endpoint},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountFriendCodeReport {
    pub friend_code: FriendCode,
    pub network_refresh: AccountNetworkRefreshOutcome,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountFriendInviteReport {
    pub friend_invite: FriendInvite,
    pub network_refresh: AccountNetworkRefreshOutcome,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccountFriendControlReport {
    pub delivery: FriendControlDelivery,
    pub local_friend_code_published: bool,
    pub network_refresh: AccountNetworkRefreshOutcome,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountNetworkRefreshOutcome {
    Refreshed(AccountNetworkRefresh),
    Failed {
        failure: AccountNetworkFailureClass,
        cleanup: CleanupDisposition,
    },
}

impl AccountNetworkRefreshOutcome {
    #[must_use]
    pub const fn failure(self) -> Option<AccountNetworkFailureClass> {
        match self {
            Self::Refreshed(_) => None,
            Self::Failed { failure, .. } => Some(failure),
        }
    }

    #[must_use]
    pub const fn cleanup_disposition(self) -> CleanupDisposition {
        match self {
            Self::Refreshed(_) => CleanupDisposition::ProvenClean,
            Self::Failed { cleanup, .. } => cleanup,
        }
    }
}

impl AccountNetworkSupervisor {
    pub async fn prepare_friend_invite(
        &mut self,
        _now_ms: u64,
    ) -> Result<AccountFriendInviteReport, AccountFriendControlError> {
        let app = self.shared_app();
        let runtime = self.active_runtime()?;
        let name = app
            .short_codes()
            .local_label(runtime.identity().account_id())
            .unwrap_or_default();
        let operation = app
            .current_friend_invite(&runtime.signing_device(), &name)
            .map_err(AccountFriendControlError::from);
        let (friend_invite, network_refresh) = self.finish_friend_operation(operation).await?;
        Ok(AccountFriendInviteReport {
            friend_invite,
            network_refresh,
        })
    }

    /// Sends a friend request to the account `invite` names, carrying `work` when its friend
    /// code asked work of strangers (backlog item 7h, `crate::solve_friend_request_work`).
    pub async fn request_friend_invite(
        &mut self,
        invite: FriendInvite,
        display_name: FriendDisplayName,
        work: Option<RequestWork>,
        now_ms: u64,
    ) -> Result<AccountFriendControlReport, AccountFriendControlError> {
        let (app, mailbox, identity, endpoint, device) = self.friend_operation_parts()?;
        let operation = async {
            let peer =
                import_friend_invite_on_endpoint(&app, &endpoint, identity.account_id(), &invite)
                    .await?;
            let (_, published) =
                local_card_bounded(&app, identity, &endpoint, &device, &mailbox, now_ms)?;
            // The card goes first, within its bound: a peer that answers at once fetches it.
            let local_friend_code_published = published.await;
            let delivery = send_friend_request_on_endpoint(
                &app,
                &endpoint,
                &device,
                peer.imported().card(),
                display_name,
                work,
                now_ms,
            )
            .await
            .map_err(AccountFriendControlError::from)?;
            Ok::<_, AccountFriendControlError>((delivery, local_friend_code_published))
        }
        .await;
        let ((delivery, local_friend_code_published), network_refresh) =
            self.finish_friend_operation(operation).await?;
        Ok(AccountFriendControlReport {
            delivery,
            local_friend_code_published,
            network_refresh,
        })
    }

    pub async fn publish_friend_code(
        &mut self,
        now_ms: u64,
    ) -> Result<AccountFriendCodeReport, AccountFriendControlError> {
        let (app, mailbox, identity, endpoint, device) = self.friend_operation_parts()?;
        let operation = async {
            let (prepared, published) =
                local_card(&app, identity, &endpoint, &device, &mailbox, now_ms).await?;
            published?;
            Ok::<_, AccountFriendControlError>(prepared.friend_code())
        }
        .await;
        let (friend_code, network_refresh) = self.finish_friend_operation(operation).await?;
        Ok(AccountFriendCodeReport {
            friend_code,
            network_refresh,
        })
    }

    pub async fn request_friend(
        &mut self,
        code: FriendCode,
        display_name: FriendDisplayName,
        now_ms: u64,
    ) -> Result<AccountFriendControlReport, AccountFriendControlError> {
        let (app, mailbox, identity, endpoint, device) = self.friend_operation_parts()?;
        let operation = async {
            let peer = resolve_friend_code_on_endpoint(
                &app,
                &endpoint,
                &mailbox,
                identity.account_id(),
                code,
            )
            .await?;
            let (_, published) =
                local_card_bounded(&app, identity, &endpoint, &device, &mailbox, now_ms)?;
            // The card goes first, within its bound: a peer that answers at once fetches it.
            let local_friend_code_published = published.await;
            let delivery = send_friend_request_on_endpoint(
                &app,
                &endpoint,
                &device,
                peer.imported().card(),
                display_name,
                None,
                now_ms,
            )
            .await
            .map_err(AccountFriendControlError::from)?;
            Ok::<_, AccountFriendControlError>((delivery, local_friend_code_published))
        }
        .await;
        let ((delivery, local_friend_code_published), network_refresh) =
            self.finish_friend_operation(operation).await?;
        Ok(AccountFriendControlReport {
            delivery,
            local_friend_code_published,
            network_refresh,
        })
    }

    pub async fn accept_friend(
        &mut self,
        request_id: FriendRequestId,
        now_ms: u64,
    ) -> Result<AccountFriendControlReport, AccountFriendControlError> {
        let (app, mailbox, identity, endpoint, device) = self.friend_operation_parts()?;
        // A missing sibling card must fail before publication or any refresh side effects.
        crate::friend_request_outbound::pending_peer_card(&app, identity.account_id(), request_id)?;
        let operation = async {
            let (_, published) =
                local_card_bounded(&app, identity, &endpoint, &device, &mailbox, now_ms)?;
            // The card goes first, within its bound: the requester fetches it on the accept.
            let local_friend_code_published = published.await;
            let delivery = send_friend_accept_on_endpoint(
                &app, identity, &endpoint, &device, request_id, now_ms,
            )
            .await
            .map_err(AccountFriendControlError::from)?;
            Ok::<_, AccountFriendControlError>((delivery, local_friend_code_published))
        }
        .await;
        let ((delivery, local_friend_code_published), network_refresh) =
            self.finish_friend_operation(operation).await?;
        Ok(AccountFriendControlReport {
            delivery,
            local_friend_code_published,
            network_refresh,
        })
    }

    /// What every friend operation takes from the active account network.
    #[allow(clippy::type_complexity)]
    fn friend_operation_parts(
        &self,
    ) -> Result<
        (
            std::sync::Arc<crate::HubApp>,
            crate::DefaultMailboxRoute,
            hub_store::LocalIdentity,
            hub_net::IrohEndpoint,
            std::sync::Arc<DeviceKeyBundle>,
        ),
        AccountFriendControlError,
    > {
        let app = self.shared_app();
        let mailbox = self.mailbox_route()?;
        let runtime = self.active_runtime()?;
        Ok((
            app,
            mailbox,
            runtime.identity(),
            runtime.endpoint().clone(),
            runtime.signing_device(),
        ))
    }

    async fn finish_friend_operation<T>(
        &mut self,
        operation: Result<T, AccountFriendControlError>,
    ) -> Result<(T, AccountNetworkRefreshOutcome), AccountFriendControlError> {
        let refresh = Box::pin(self.refresh_after_mutation()).await;
        match (operation, refresh) {
            (Ok(value), Ok(AccountNetworkRefresh::Deferred { failure })) => Ok((
                value,
                AccountNetworkRefreshOutcome::Failed {
                    failure,
                    cleanup: CleanupDisposition::ProvenClean,
                },
            )),
            (Ok(value), Ok(refresh)) => {
                Ok((value, AccountNetworkRefreshOutcome::Refreshed(refresh)))
            }
            (Ok(value), Err(error)) => Ok((
                value,
                AccountNetworkRefreshOutcome::Failed {
                    failure: error.failure_class(),
                    cleanup: error.cleanup_disposition(),
                },
            )),
            (Err(operation), Ok(_)) => Err(operation),
            (Err(operation), Err(refresh)) => {
                Err(AccountFriendControlError::OperationAndRefreshFailed {
                    operation: Box::new(operation),
                    refresh: Box::new(refresh),
                })
            }
        }
    }
}

/// The friend invite `card`, the account's current HubCard, makes: the card
/// itself when it fits one, else the same card without its inline manifest
/// proof and its device route, signed again by `device`, its signer (test
/// round 1, T33). A sender of such an invite fetches the full card from the
/// mailbox the card names, which answers while the owner is offline, else
/// the governance from the device (`crate::friend_code_resolution`). The
/// device answers that only for the very card it signs for its bootstrap,
/// which names no route (`crate::manifest_refresh`'s public bootstrap), so
/// the invite names none either; the device is then dialed by its endpoint
/// id. Signing is deterministic, so the same card always makes the same
/// invite.
/// This device's local HubCard, prepared, and how publishing it went.
async fn local_card(
    app: &crate::HubApp,
    identity: hub_store::LocalIdentity,
    endpoint: &hub_net::IrohEndpoint,
    device: &DeviceKeyBundle,
    mailbox: &crate::DefaultMailboxRoute,
    now_ms: u64,
) -> Result<
    (
        crate::PreparedLocalHubCard,
        Result<crate::PublishedLocalHubCard, LocalHubCardError>,
    ),
    LocalHubCardError,
> {
    let prepared = app.prepare_local_hub_card_for_active_device(
        identity,
        endpoint,
        device,
        mailbox,
        now_ms,
        &mut OsEntropy,
    )?;
    let published = app
        .publish_local_hub_card_for_active_device(
            identity, endpoint, device, mailbox, &prepared, now_ms,
        )
        .await;
    Ok((prepared, published))
}

/// How long a friend operation waits for its card to reach the mailbox. Past it the
/// publish goes on in the background, within its own bounded attempts
/// (`crate::friend_code_resolution::retry_mailbox_transport`), and the operation goes on:
/// a mailbox that is down costs a friend request no more than this.
const CARD_PUBLISH_WAIT: Duration = Duration::from_secs(3);

/// This device's local HubCard, prepared, with its publish to the mailbox running as its
/// own task, so it finishes even when nobody waits for it.
fn local_card_publishing(
    app: &std::sync::Arc<crate::HubApp>,
    identity: hub_store::LocalIdentity,
    endpoint: &hub_net::IrohEndpoint,
    device: &std::sync::Arc<DeviceKeyBundle>,
    mailbox: &crate::DefaultMailboxRoute,
    now_ms: u64,
) -> Result<(crate::PreparedLocalHubCard, CardPublish), LocalHubCardError> {
    let prepared = app.prepare_local_hub_card_for_active_device(
        identity,
        endpoint,
        device,
        mailbox,
        now_ms,
        &mut OsEntropy,
    )?;
    let (app, endpoint, device, mailbox, card) = (
        std::sync::Arc::clone(app),
        endpoint.clone(),
        std::sync::Arc::clone(device),
        mailbox.clone(),
        prepared.clone(),
    );
    let publish = tokio::spawn(async move {
        let published = app
            .publish_local_hub_card_for_active_device(
                identity, &endpoint, &device, &mailbox, &card, now_ms,
            )
            .await;
        if let Err(error) = &published {
            tracing::warn!(%error, "friend operation: the card was not published to the mailbox");
        }
        published.is_ok()
    });
    Ok((prepared, CardPublish(publish)))
}

/// This device's card on its way to the mailbox ([`local_card_publishing`]).
struct CardPublish(tokio::task::JoinHandle<bool>);

impl CardPublish {
    /// Whether the publish ended well within `wait`; past it, it goes on in the background.
    async fn within(self, wait: Duration) -> bool {
        matches!(tokio::time::timeout(wait, self.0).await, Ok(Ok(true)))
    }
}

/// This device's local HubCard, prepared, and whether publishing it to the mailbox ended
/// well within [`CARD_PUBLISH_WAIT`]; past it the publish goes on in the background.
fn local_card_bounded(
    app: &std::sync::Arc<crate::HubApp>,
    identity: hub_store::LocalIdentity,
    endpoint: &hub_net::IrohEndpoint,
    device: &std::sync::Arc<DeviceKeyBundle>,
    mailbox: &crate::DefaultMailboxRoute,
    now_ms: u64,
) -> Result<
    (
        crate::PreparedLocalHubCard,
        impl Future<Output = bool> + use<>,
    ),
    LocalHubCardError,
> {
    let (prepared, publish) =
        local_card_publishing(app, identity, endpoint, device, mailbox, now_ms)?;
    Ok((prepared, publish.within(CARD_PUBLISH_WAIT)))
}

#[derive(Debug, thiserror::Error)]
pub enum AccountFriendControlError {
    /// Current mailbox setup or discovery could not establish shareable public access.
    #[error(transparent)]
    Discovery(#[from] crate::mailbox_next::codes::CodeError),
    #[error("friend operation failed ({operation}) and account network refresh failed ({refresh})")]
    OperationAndRefreshFailed {
        operation: Box<AccountFriendControlError>,
        refresh: Box<AccountNetworkSupervisorError>,
    },
    #[error(transparent)]
    Network(#[from] AccountNetworkSupervisorError),
    #[error(transparent)]
    LocalHubCard(#[from] LocalHubCardError),
    #[error(transparent)]
    FriendInvite(#[from] FriendInviteError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Resolution(#[from] FriendCodeResolutionError),
    #[error(transparent)]
    Outbound(Box<FriendControlOutboundError>),
}

impl From<FriendControlOutboundError> for AccountFriendControlError {
    fn from(error: FriendControlOutboundError) -> Self {
        Self::Outbound(Box::new(error))
    }
}

impl AccountFriendControlError {
    #[must_use]
    pub fn cleanup_disposition(&self) -> CleanupDisposition {
        match self {
            Self::OperationAndRefreshFailed { operation, refresh } => operation
                .cleanup_disposition()
                .combine(refresh.cleanup_disposition()),
            Self::Network(error) => error.cleanup_disposition(),
            Self::Discovery(_)
            | Self::LocalHubCard(_)
            | Self::FriendInvite(_)
            | Self::Crypto(_)
            | Self::Resolution(_)
            | Self::Outbound(_) => CleanupDisposition::ProvenClean,
        }
    }
}

#[cfg(test)]
mod cleanup_tests {
    use super::*;
    use crate::{AccountNetworkChildRuntime, AccountNetworkRuntimeError};

    #[test]
    fn friend_error_keeps_nested_refresh_cleanup_ambiguity() {
        let error = AccountFriendControlError::OperationAndRefreshFailed {
            operation: Box::new(AccountFriendControlError::Network(
                AccountNetworkSupervisorError::Stopped,
            )),
            refresh: Box::new(AccountNetworkSupervisorError::Shutdown(Box::new(
                AccountNetworkRuntimeError::Shutdown {
                    child: AccountNetworkChildRuntime::ProtocolServer,
                },
            ))),
        };

        assert_eq!(error.cleanup_disposition(), CleanupDisposition::Ambiguous);
    }
}
