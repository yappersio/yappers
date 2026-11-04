//! Friend-code and friendship mutations through the active account network.

use hub_core::{
    friend::FriendDisplayName,
    friend_code::FriendCode,
    friend_invite::{FriendInvite, FriendInviteError},
    ids::FriendRequestId,
    request_work::RequestWork,
};
use hub_crypto::DeviceKeyBundle;

use crate::{
    AccountNetworkFailureClass, AccountNetworkRefresh, AccountNetworkSupervisor,
    AccountNetworkSupervisorError, CleanupDisposition, FriendCodeResolutionError,
    FriendControlDelivery, FriendControlOutboundError, LocalHubCardError,
    friend_code_resolution::{import_friend_invite_on_endpoint, resolve_friend_code_on_endpoint},
    friend_request_outbound::{send_friend_accept_on_endpoint, send_friend_request_on_endpoint},
};

mod publication;
use publication::{confirm_current, schedule};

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
    pub local_authority_published: bool,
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
    /// Confirms current authority publication before returning shareable discovery.
    pub async fn prepare_friend_invite(
        &mut self,
        now_ms: u64,
    ) -> Result<AccountFriendInviteReport, AccountFriendControlError> {
        let (app, identity, endpoint, device) = self.friend_operation_parts()?;
        confirm_current(&app, identity, &endpoint, &device, now_ms).await?;
        self.current_friend_invite().await
    }

    /// Reads only confirmed local discovery, without awaiting publication.
    pub async fn current_friend_invite(
        &mut self,
    ) -> Result<AccountFriendInviteReport, AccountFriendControlError> {
        let (app, identity, _endpoint, device) = self.friend_operation_parts()?;
        let name = app
            .short_codes()
            .local_label(identity.account_id())
            .unwrap_or_default();
        let operation = app
            .current_friend_invite(&device, &name)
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
        let (app, identity, endpoint, device) = self.friend_operation_parts()?;
        let operation = async {
            let peer =
                import_friend_invite_on_endpoint(&app, &endpoint, identity.account_id(), &invite)
                    .await?;
            publication::prepare_request(&app, identity, &endpoint, &device).await?;
            let local_authority_published = schedule(&app, identity, &device);
            let delivery = send_friend_request_on_endpoint(
                &app,
                &endpoint,
                std::sync::Arc::clone(&device),
                peer.imported().card(),
                display_name,
                work,
                now_ms,
            )
            .await
            .map_err(AccountFriendControlError::from)?;
            Ok::<_, AccountFriendControlError>((delivery, local_authority_published))
        }
        .await;
        let ((delivery, local_authority_published), network_refresh) =
            self.finish_friend_operation(operation).await?;
        Ok(AccountFriendControlReport {
            delivery,
            local_authority_published,
            network_refresh,
        })
    }

    pub async fn publish_friend_code(
        &mut self,
        now_ms: u64,
    ) -> Result<AccountFriendCodeReport, AccountFriendControlError> {
        let invite = self.prepare_friend_invite(now_ms).await?;
        let client = self
            .short_code_client()
            .map_err(|error| AccountFriendControlError::Lookup(Box::new(error)))?;
        let code = client
            .permanent_friend_code(&invite.friend_invite, now_ms)
            .await
            .map_err(|error| AccountFriendControlError::Lookup(Box::new(error)))?;
        let friend_code =
            FriendCode::parse(&code.encode()).map_err(AccountFriendControlError::Code)?;
        Ok(AccountFriendCodeReport {
            friend_code,
            network_refresh: invite.network_refresh,
        })
    }

    pub async fn request_friend(
        &mut self,
        code: FriendCode,
        display_name: FriendDisplayName,
        now_ms: u64,
    ) -> Result<AccountFriendControlReport, AccountFriendControlError> {
        let (app, identity, endpoint, device) = self.friend_operation_parts()?;
        let operation = async {
            let peer =
                resolve_friend_code_on_endpoint(&app, &endpoint, identity.account_id(), code)
                    .await?;
            publication::prepare_request(&app, identity, &endpoint, &device).await?;
            let local_authority_published = schedule(&app, identity, &device);
            let delivery = send_friend_request_on_endpoint(
                &app,
                &endpoint,
                std::sync::Arc::clone(&device),
                peer.imported().card(),
                display_name,
                None,
                now_ms,
            )
            .await
            .map_err(AccountFriendControlError::from)?;
            Ok::<_, AccountFriendControlError>((delivery, local_authority_published))
        }
        .await;
        let ((delivery, local_authority_published), network_refresh) =
            self.finish_friend_operation(operation).await?;
        Ok(AccountFriendControlReport {
            delivery,
            local_authority_published,
            network_refresh,
        })
    }

    pub async fn accept_friend(
        &mut self,
        request_id: FriendRequestId,
        now_ms: u64,
    ) -> Result<AccountFriendControlReport, AccountFriendControlError> {
        let (app, identity, endpoint, device) = self.friend_operation_parts()?;
        // The document node supplies the request; a sibling need not have a live card yet.
        crate::friend_request_outbound::pending_peer_account(
            &app,
            identity.account_id(),
            request_id,
        )?;
        let operation = async {
            let local_authority_published = schedule(&app, identity, &device);
            let delivery = send_friend_accept_on_endpoint(
                &app,
                identity,
                &endpoint,
                std::sync::Arc::clone(&device),
                request_id,
                now_ms,
            )
            .await
            .map_err(AccountFriendControlError::from)?;
            Ok::<_, AccountFriendControlError>((delivery, local_authority_published))
        }
        .await;
        let ((delivery, local_authority_published), network_refresh) =
            self.finish_friend_operation(operation).await?;
        Ok(AccountFriendControlReport {
            delivery,
            local_authority_published,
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
            hub_store::LocalIdentity,
            hub_net::IrohEndpoint,
            std::sync::Arc<DeviceKeyBundle>,
        ),
        AccountFriendControlError,
    > {
        let app = self.shared_app();
        let runtime = self.active_runtime()?;
        Ok((
            app,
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

#[derive(Debug, thiserror::Error)]
pub enum AccountFriendControlError {
    /// Current publisher-bound discovery lookup could not be published.
    #[error(transparent)]
    Lookup(Box<crate::AccountShortCodeError>),
    /// The current permanent-code value failed its exact public representation.
    #[error(transparent)]
    Code(hub_core::friend_code::FriendCodeError),
    /// Current mailbox setup or discovery could not establish shareable public access.
    #[error(transparent)]
    Discovery(#[from] crate::mailbox::codes::CodeError),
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
            Self::Lookup(error) => match error.as_ref() {
                crate::AccountShortCodeError::Network(error) => error.cleanup_disposition(),
                crate::AccountShortCodeError::Friend(error) => error.cleanup_disposition(),
                _ => CleanupDisposition::ProvenClean,
            },
            Self::Code(_)
            | Self::Discovery(_)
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
