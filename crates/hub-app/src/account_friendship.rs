//! Friend-code and friendship mutations through the active account network.

use hub_core::{
    friend::FriendDisplayName,
    friend_code::FriendCode,
    friend_invite::{FriendInvite, FriendInviteError},
    hub_card::{HubCard, HubCardUnsigned},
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
        now_ms: u64,
    ) -> Result<AccountFriendInviteReport, AccountFriendControlError> {
        let app = self.shared_app();
        let mailbox = self.mailbox_route()?;
        let (identity, endpoint, device) = {
            let runtime = self.active_runtime()?;
            (
                runtime.identity(),
                runtime.endpoint().clone(),
                runtime.signing_device(),
            )
        };
        let mut entropy = OsEntropy;
        let operation = async {
            let prepared = app.prepare_local_hub_card_for_active_device(
                identity,
                &endpoint,
                &device,
                &mailbox,
                now_ms,
                &mut entropy,
            )?;
            app.publish_local_hub_card_for_active_device(
                identity, &endpoint, &device, &mailbox, &prepared, now_ms,
            )
            .await?;
            friend_invite_of_card(prepared.card(), &device)
        }
        .await;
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
        let app = self.shared_app();
        let mailbox = self.mailbox_route()?;
        let (identity, endpoint, device) = {
            let runtime = self.active_runtime()?;
            (
                runtime.identity(),
                runtime.endpoint().clone(),
                runtime.signing_device(),
            )
        };
        let mut entropy = OsEntropy;
        let operation = async {
            let peer =
                import_friend_invite_on_endpoint(&app, &endpoint, identity.account_id(), &invite)
                    .await?;
            let local = app.prepare_local_hub_card_for_active_device(
                identity,
                &endpoint,
                &device,
                &mailbox,
                now_ms,
                &mut entropy,
            )?;
            let local_friend_code_published = app
                .publish_local_hub_card_for_active_device(
                    identity, &endpoint, &device, &mailbox, &local, now_ms,
                )
                .await
                .is_ok();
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
        let app = self.shared_app();
        let mailbox = self.mailbox_route()?;
        let (identity, endpoint, device) = {
            let runtime = self.active_runtime()?;
            (
                runtime.identity(),
                runtime.endpoint().clone(),
                runtime.signing_device(),
            )
        };
        let mut entropy = OsEntropy;
        let operation = async {
            let prepared = app.prepare_local_hub_card_for_active_device(
                identity,
                &endpoint,
                &device,
                &mailbox,
                now_ms,
                &mut entropy,
            )?;
            app.publish_local_hub_card_for_active_device(
                identity, &endpoint, &device, &mailbox, &prepared, now_ms,
            )
            .await?;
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
        let app = self.shared_app();
        let mailbox = self.mailbox_route()?;
        let (identity, endpoint, device) = {
            let runtime = self.active_runtime()?;
            (
                runtime.identity(),
                runtime.endpoint().clone(),
                runtime.signing_device(),
            )
        };
        let mut entropy = OsEntropy;
        let operation = async {
            let peer = resolve_friend_code_on_endpoint(
                &app,
                &endpoint,
                &mailbox,
                identity.account_id(),
                code,
            )
            .await?;
            let local = app.prepare_local_hub_card_for_active_device(
                identity,
                &endpoint,
                &device,
                &mailbox,
                now_ms,
                &mut entropy,
            )?;
            let local_friend_code_published = app
                .publish_local_hub_card_for_active_device(
                    identity, &endpoint, &device, &mailbox, &local, now_ms,
                )
                .await
                .is_ok();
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
        let app = self.shared_app();
        let mailbox = self.mailbox_route()?;
        let (identity, endpoint, device) = {
            let runtime = self.active_runtime()?;
            (
                runtime.identity(),
                runtime.endpoint().clone(),
                runtime.signing_device(),
            )
        };
        let mut entropy = OsEntropy;
        let operation = async {
            let local = app.prepare_local_hub_card_for_active_device(
                identity,
                &endpoint,
                &device,
                &mailbox,
                now_ms,
                &mut entropy,
            )?;
            let local_friend_code_published = app
                .publish_local_hub_card_for_active_device(
                    identity, &endpoint, &device, &mailbox, &local, now_ms,
                )
                .await
                .is_ok();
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
pub(crate) fn friend_invite_of_card(
    card: &HubCard,
    device: &DeviceKeyBundle,
) -> Result<FriendInvite, AccountFriendControlError> {
    match FriendInvite::new(card.clone()) {
        Ok(invite) => Ok(invite),
        Err(FriendInviteError::CardTooLarge) => {
            let proofless = device.sign_hub_card(HubCardUnsigned {
                route: None,
                inline_manifest_proof: None,
                ..card.unsigned.clone()
            })?;
            Ok(FriendInvite::new(proofless)?)
        }
        Err(error) => Err(error.into()),
    }
}

/// The friend invite the friend codes stand for (`crate::short_codes`): of
/// `card` without its device route, signed by `device`. The route lives ten
/// minutes and is renewed every few while a code lives a day, so in a code
/// it would soon be stale and, followed, would publish the code again at
/// every renewal; a request through the code dials the device by its
/// endpoint id and falls back to the mailbox the card names. Without the
/// route a one-device account's code takes two records instead of three. A
/// card still too large goes without its proof too, as
/// [`friend_invite_of_card`] makes it.
pub(crate) fn code_invite_of_card(
    card: &HubCard,
    device: &DeviceKeyBundle,
) -> Result<FriendInvite, AccountFriendControlError> {
    if card.unsigned.route.is_none() {
        return friend_invite_of_card(card, device);
    }
    let routeless = device.sign_hub_card(HubCardUnsigned {
        route: None,
        ..card.unsigned.clone()
    })?;
    friend_invite_of_card(&routeless, device)
}

#[derive(Debug, thiserror::Error)]
pub enum AccountFriendControlError {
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
            Self::LocalHubCard(_)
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
