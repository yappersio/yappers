use std::sync::{Arc, atomic::Ordering};

use hub_app::{
    AccountFriendControlError, FriendControlDelivery, FriendDeliveryPath, LocalHubCardError,
};
use hub_core::{
    friend::FriendDisplayName,
    friend_invite::{FriendInvite, FriendInviteError},
};
use hub_net::MailboxClientError;
use serde::Serialize;
use zeroize::Zeroizing;

use crate::network::DesktopFriendNetworkError;

use super::{
    AppSnapshot, DesktopState, DesktopStateError, StartupAccount, encode_id, now_ms,
    parse_request_id,
};

pub(super) const MAX_FRIEND_INVITE_INPUT_BYTES: usize = 4 * 1024;
pub(super) const MAX_DISPLAY_NAME_INPUT_BYTES: usize = hub_core::limits::DISPLAY_NAME_BYTES;

pub(super) fn normalize_friend_invite_input(input: &str) -> Zeroizing<String> {
    Zeroizing::new(
        input
            .chars()
            .filter(|character| !character.is_ascii_whitespace())
            .collect(),
    )
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FriendControlResponse {
    pub(super) snapshot: AppSnapshot,
    pub(super) request_id: String,
    pub(super) delivery_id: String,
    pub(super) packet_id: String,
    pub(super) delivery_path: FriendDeliveryPathSnapshot,
    pub(super) receipt_verified: bool,
    pub(super) outbox_pending: bool,
    pub(super) local_friend_invite_prepared: bool,
    pub(super) delivery_state_degraded: bool,
    pub(super) network_refresh_failed: bool,
}

impl FriendControlResponse {
    #[must_use]
    pub const fn revision(&self) -> u64 {
        self.snapshot.revision()
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum FriendDeliveryPathSnapshot {
    DirectReceipt,
    MailboxSubmitted,
    Deferred,
}

#[derive(Clone, Copy)]
struct FriendInviteOperationContext {
    session_id: u64,
    network_generation: u64,
    identity: hub_store::LocalIdentity,
}

#[cfg(test)]
#[derive(Clone, Default)]
pub(super) struct FriendInvitePublicationTestGate {
    entered: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
}

#[cfg(test)]
impl FriendInvitePublicationTestGate {
    pub(super) async fn wait_until_entered(&self) {
        self.entered.notified().await;
    }

    pub(super) fn release(&self) {
        self.release.notify_one();
    }

    async fn enter(&self) {
        self.entered.notify_one();
        self.release.notified().await;
    }
}

#[cfg(test)]
#[derive(Clone, Default)]
pub(super) struct FriendInvitePublicationTestGates {
    pub(super) before_network: Option<FriendInvitePublicationTestGate>,
    pub(super) before_commit: Option<FriendInvitePublicationTestGate>,
}

#[cfg(test)]
#[derive(Clone, Default)]
pub(super) struct FriendControlTestGate {
    entered: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
}

#[cfg(test)]
impl FriendControlTestGate {
    pub(super) async fn wait_until_entered(&self) {
        self.entered.notified().await;
    }

    pub(super) fn release(&self) {
        self.release.notify_one();
    }

    pub(super) async fn enter(&self) {
        self.entered.notify_one();
        self.release.notified().await;
    }
}

#[cfg(test)]
#[derive(Clone, Default)]
pub(super) struct FriendControlTestGates {
    pub(super) before_network: Option<FriendControlTestGate>,
    pub(super) before_commit: Option<FriendControlTestGate>,
}

impl DesktopState {
    pub async fn prepare_friend_invite(&self) -> Result<AppSnapshot, DesktopStateError> {
        self.prepare_friend_invite_inner(true)
            .await?
            .ok_or(DesktopStateError::FriendNetworkUnavailable)
    }

    pub(crate) async fn prepare_friend_invite_if_network_running(
        &self,
    ) -> Result<Option<AppSnapshot>, DesktopStateError> {
        self.prepare_friend_invite_inner(false).await
    }

    async fn prepare_friend_invite_inner(
        &self,
        allow_network_start: bool,
    ) -> Result<Option<AppSnapshot>, DesktopStateError> {
        let context = self.capture_friend_invite_operation_context().await?;
        let (result, configured, running, failure) = {
            let _network_owner = self.network_owner_transition.lock().await;
            if !self.friend_invite_operation_is_current(context) {
                return Err(DesktopStateError::FriendNetworkUnavailable);
            }
            self.ensure_embedded_mailbox().await?;
            if !self.friend_invite_operation_is_current(context) {
                return Err(DesktopStateError::FriendNetworkUnavailable);
            }
            #[cfg(test)]
            if let Some(gate) = self
                .friend_invite_publication_gates
                .lock()
                .await
                .before_network
                .clone()
            {
                gate.enter().await;
            }
            let mut network = self.network.lock().await;
            let now_ms = now_ms()?;
            let result = match (allow_network_start, network.running_identity()) {
                (false, None) => Ok(None),
                (_, Some(identity)) if identity == context.identity => {
                    if allow_network_start {
                        network
                            .prepare_friend_invite(Arc::clone(&self.app), now_ms)
                            .await
                            .map(Some)
                    } else {
                        network.prepare_friend_invite_if_running(now_ms).await
                    }
                }
                (true, None) => network
                    .prepare_friend_invite(Arc::clone(&self.app), now_ms)
                    .await
                    .map(Some),
                _ => return Err(DesktopStateError::FriendNetworkUnavailable),
            };
            let failure = match result.as_ref() {
                Ok(Some(report)) => report.network_refresh.failure(),
                Ok(None) => None,
                Err(error) => friend_network_failure(Some(error)),
            };
            if !matches!(&result, Ok(None)) && network.running_identity() != Some(context.identity)
            {
                return Err(DesktopStateError::FriendNetworkUnavailable);
            }
            (
                result,
                network.is_configured(),
                network.is_running(),
                failure,
            )
        };
        #[cfg(test)]
        if let Some(gate) = self
            .friend_invite_publication_gates
            .lock()
            .await
            .before_commit
            .clone()
        {
            gate.enter().await;
        }
        let _operation = self.operations.lock().await;
        if !self.friend_invite_operation_is_current(context) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        self.set_runtime_network_status_for_generation(
            context.network_generation,
            configured,
            running,
            failure,
        );
        let Some(report) = result.map_err(|error| {
            if let Ok(mut invite) = self.friend_invite.lock() {
                *invite = None;
            }
            self.revision.fetch_add(1, Ordering::AcqRel);
            friend_invite_preparation_error(&error)
        })?
        else {
            let cleared = self
                .friend_invite
                .lock()
                .map_err(|_| DesktopStateError::StateUnavailable)?
                .take()
                .is_some();
            if cleared {
                let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
                return self
                    .build_snapshot(StartupAccount::Ready(context.identity), revision)
                    .map(Some);
            }
            return Ok(None);
        };
        let encoded = report
            .friend_invite
            .encode()
            .map_err(|_| DesktopStateError::FriendInvitePreparation)?;
        *self
            .friend_invite
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)? = Some(encoded);
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        self.build_snapshot(StartupAccount::Ready(context.identity), revision)
            .map(Some)
    }

    async fn capture_friend_invite_operation_context(
        &self,
    ) -> Result<FriendInviteOperationContext, DesktopStateError> {
        let _operation = self.operations.lock().await;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        let StartupAccount::Ready(identity) = self.ready_account()? else {
            unreachable!("ready_account returned a non-ready account");
        };
        Ok(FriendInviteOperationContext {
            session_id: self.session_id,
            network_generation: self.network_generation_value.load(Ordering::Acquire),
            identity,
        })
    }

    fn friend_invite_operation_is_current(&self, context: FriendInviteOperationContext) -> bool {
        !self.shutting_down.load(Ordering::Acquire)
            && self.session_id == context.session_id
            && self.network_generation_is_current(context.network_generation)
            && self.account.lock().is_ok_and(|account| {
                matches!(*account, StartupAccount::Ready(identity) if identity == context.identity)
            })
    }

    pub async fn request_friend(
        &self,
        friend_invite: String,
        display_name: String,
    ) -> Result<FriendControlResponse, DesktopStateError> {
        let friend_invite = Zeroizing::new(friend_invite);
        if friend_invite.len() > MAX_FRIEND_INVITE_INPUT_BYTES {
            return Err(DesktopStateError::FriendInviteTooLong);
        }
        if display_name.len() > MAX_DISPLAY_NAME_INPUT_BYTES {
            return Err(DesktopStateError::DisplayNameTooLong);
        }
        let display_name = FriendDisplayName::new(display_name)
            .map_err(|_| DesktopStateError::InvalidDisplayName)?;
        let normalized_invite = normalize_friend_invite_input(&friend_invite);
        if normalized_invite.len() > hub_core::friend_invite::FRIEND_INVITE_VISIBLE_CHARS {
            return Err(DesktopStateError::FriendInviteTooLong);
        }
        let friend_invite = FriendInvite::parse(&normalized_invite).map_err(|error| {
            if matches!(error, FriendInviteError::InvalidPrefix)
                && normalized_invite
                    .as_bytes()
                    .get(..4)
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"hub1"))
            {
                DesktopStateError::LegacyFriendCodeUnsupported
            } else {
                DesktopStateError::InvalidFriendInvite
            }
        })?;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        let context = self.capture_friend_invite_operation_context().await?;
        let (result, configured, running, failure) = {
            let _network_owner = self.network_owner_transition.lock().await;
            if !self.friend_invite_operation_is_current(context) {
                return Err(DesktopStateError::FriendNetworkUnavailable);
            }
            self.ensure_embedded_mailbox_for_generation(context.network_generation)
                .await?;
            if !self.friend_invite_operation_is_current(context) {
                return Err(DesktopStateError::FriendNetworkUnavailable);
            }
            #[cfg(test)]
            let gate = {
                self.friend_control_gates
                    .lock()
                    .await
                    .before_network
                    .clone()
            };
            #[cfg(test)]
            if let Some(gate) = gate {
                gate.enter().await;
            }
            let mut network = self.network.lock().await;
            if !self.friend_invite_operation_is_current(context)
                || network
                    .running_identity()
                    .is_some_and(|identity| identity != context.identity)
            {
                return Err(DesktopStateError::FriendNetworkUnavailable);
            }
            let result = network
                .request_friend_invite(
                    Arc::clone(&self.app),
                    friend_invite,
                    display_name,
                    now_ms()?,
                )
                .await;
            let failure = result.as_ref().map_or_else(
                |error| friend_network_failure(Some(error)),
                |report| report.network_refresh.failure(),
            );
            if result.is_ok() && network.running_identity() != Some(context.identity) {
                return Err(DesktopStateError::FriendNetworkUnavailable);
            }
            (
                result,
                network.is_configured(),
                network.is_running(),
                failure,
            )
        };
        #[cfg(test)]
        let gate = { self.friend_control_gates.lock().await.before_commit.clone() };
        #[cfg(test)]
        if let Some(gate) = gate {
            gate.enter().await;
        }
        let _operation = self.operations.lock().await;
        if !self.friend_invite_operation_is_current(context) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        self.set_runtime_network_status_for_generation(
            context.network_generation,
            configured,
            running,
            failure,
        );
        let report = result.map_err(|error| self.map_friend_network_error(error))?;
        self.friend_control_response(
            StartupAccount::Ready(context.identity),
            report.delivery,
            report.local_friend_code_published,
            report.network_refresh.failure().is_some(),
        )
    }

    pub async fn accept_contact(
        &self,
        request_id: String,
    ) -> Result<FriendControlResponse, DesktopStateError> {
        let request_id = parse_request_id(&request_id)?;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        let context = self.capture_friend_invite_operation_context().await?;
        let (result, configured, running, failure) = {
            let _network_owner = self.network_owner_transition.lock().await;
            if !self.friend_invite_operation_is_current(context) {
                return Err(DesktopStateError::FriendNetworkUnavailable);
            }
            self.ensure_embedded_mailbox_for_generation(context.network_generation)
                .await?;
            if !self.friend_invite_operation_is_current(context) {
                return Err(DesktopStateError::FriendNetworkUnavailable);
            }
            #[cfg(test)]
            let gate = {
                self.friend_control_gates
                    .lock()
                    .await
                    .before_network
                    .clone()
            };
            #[cfg(test)]
            if let Some(gate) = gate {
                gate.enter().await;
            }
            let mut network = self.network.lock().await;
            if !self.friend_invite_operation_is_current(context)
                || network
                    .running_identity()
                    .is_some_and(|identity| identity != context.identity)
            {
                return Err(DesktopStateError::FriendNetworkUnavailable);
            }
            let result = network
                .accept_friend(Arc::clone(&self.app), request_id, now_ms()?)
                .await;
            let failure = result.as_ref().map_or_else(
                |error| friend_network_failure(Some(error)),
                |report| report.network_refresh.failure(),
            );
            if result.is_ok() && network.running_identity() != Some(context.identity) {
                return Err(DesktopStateError::FriendNetworkUnavailable);
            }
            (
                result,
                network.is_configured(),
                network.is_running(),
                failure,
            )
        };
        #[cfg(test)]
        let gate = { self.friend_control_gates.lock().await.before_commit.clone() };
        #[cfg(test)]
        if let Some(gate) = gate {
            gate.enter().await;
        }
        let _operation = self.operations.lock().await;
        if !self.friend_invite_operation_is_current(context) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        self.set_runtime_network_status_for_generation(
            context.network_generation,
            configured,
            running,
            failure,
        );
        let report = result.map_err(|error| self.map_friend_network_error(error))?;
        self.friend_control_response(
            StartupAccount::Ready(context.identity),
            report.delivery,
            report.local_friend_code_published,
            report.network_refresh.failure().is_some(),
        )
    }

    pub(super) fn ready_account(&self) -> Result<StartupAccount, DesktopStateError> {
        let account = *self
            .account
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        if matches!(account, StartupAccount::Ready(_)) {
            Ok(account)
        } else {
            Err(DesktopStateError::FriendNetworkUnavailable)
        }
    }

    fn map_friend_network_error(&self, error: DesktopFriendNetworkError) -> DesktopStateError {
        self.revision.fetch_add(1, Ordering::AcqRel);
        if matches!(error, DesktopFriendNetworkError::Unconfigured) {
            DesktopStateError::FriendNetworkUnavailable
        } else {
            DesktopStateError::FriendControl
        }
    }

    fn friend_control_response(
        &self,
        account: StartupAccount,
        delivery: FriendControlDelivery,
        local_friend_invite_prepared: bool,
        network_refresh_failed: bool,
    ) -> Result<FriendControlResponse, DesktopStateError> {
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        Ok(FriendControlResponse {
            snapshot: self.build_snapshot(account, revision)?,
            request_id: encode_id(delivery.request_id.as_bytes()),
            delivery_id: encode_id(delivery.delivery_id.as_bytes()),
            packet_id: encode_id(delivery.packet_id.as_bytes()),
            delivery_path: delivery.path.into(),
            receipt_verified: delivery.path == FriendDeliveryPath::DirectReceipt,
            outbox_pending: delivery.path != FriendDeliveryPath::DirectReceipt,
            local_friend_invite_prepared,
            delivery_state_degraded: delivery.delivery_state_degraded,
            network_refresh_failed,
        })
    }
}

fn friend_network_failure(
    error: Option<&DesktopFriendNetworkError>,
) -> Option<hub_app::AccountNetworkFailureClass> {
    match error {
        Some(DesktopFriendNetworkError::Supervisor(error)) => Some(error.failure_class()),
        Some(DesktopFriendNetworkError::Friend(
            AccountFriendControlError::OperationAndRefreshFailed { refresh, .. },
        )) => Some(refresh.failure_class()),
        Some(DesktopFriendNetworkError::Friend(AccountFriendControlError::Network(error))) => {
            Some(error.failure_class())
        }
        _ => None,
    }
}

fn friend_invite_preparation_error(error: &DesktopFriendNetworkError) -> DesktopStateError {
    match error {
        DesktopFriendNetworkError::Unconfigured => DesktopStateError::FriendNetworkUnavailable,
        DesktopFriendNetworkError::Friend(error) => account_friend_invite_error(error),
        DesktopFriendNetworkError::Supervisor(_) => DesktopStateError::FriendInvitePreparation,
    }
}

fn account_friend_invite_error(error: &AccountFriendControlError) -> DesktopStateError {
    match error {
        AccountFriendControlError::OperationAndRefreshFailed { operation, .. } => {
            account_friend_invite_error(operation)
        }
        AccountFriendControlError::LocalHubCard(LocalHubCardError::ResolverRejected(_)) => {
            DesktopStateError::FriendInviteRegistrationRejected
        }
        AccountFriendControlError::LocalHubCard(LocalHubCardError::MailboxClient(
            MailboxClientError::Connect(_)
            | MailboxClientError::Stream(_)
            | MailboxClientError::Frame(_)
            | MailboxClientError::Timeout,
        )) => DesktopStateError::FriendInviteServiceUnreachable,
        _ => DesktopStateError::FriendInvitePreparation,
    }
}

#[cfg(test)]
mod publication_error_tests {
    use super::*;

    #[test]
    fn mailbox_timeout_maps_to_service_unreachable() {
        let error = DesktopFriendNetworkError::Friend(
            LocalHubCardError::MailboxClient(MailboxClientError::Timeout).into(),
        );
        assert!(matches!(
            friend_invite_preparation_error(&error),
            DesktopStateError::FriendInviteServiceUnreachable
        ));
    }

    #[test]
    fn resolver_rejection_maps_to_publication_rejected() {
        let error = DesktopFriendNetworkError::Friend(
            LocalHubCardError::ResolverRejected(hub_core::wire::MailboxOutcome::RETRY_LATER).into(),
        );
        assert!(matches!(
            friend_invite_preparation_error(&error),
            DesktopStateError::FriendInviteRegistrationRejected
        ));
    }

    #[test]
    fn local_route_failure_remains_generic_publication_failure() {
        let error =
            DesktopFriendNetworkError::Friend(LocalHubCardError::LocalRouteUnavailable.into());
        assert!(matches!(
            friend_invite_preparation_error(&error),
            DesktopStateError::FriendInvitePreparation
        ));
    }

    #[test]
    fn compound_friend_failure_preserves_refresh_cause() {
        let error = DesktopFriendNetworkError::Friend(
            AccountFriendControlError::OperationAndRefreshFailed {
                operation: Box::new(AccountFriendControlError::Network(
                    hub_app::AccountNetworkSupervisorError::AuthorityUnstable,
                )),
                refresh: Box::new(hub_app::AccountNetworkSupervisorError::Stopped),
            },
        );

        assert_eq!(
            friend_network_failure(Some(&error)),
            Some(hub_app::AccountNetworkFailureClass::SupervisorStopped)
        );
    }
}

impl From<FriendDeliveryPath> for FriendDeliveryPathSnapshot {
    fn from(path: FriendDeliveryPath) -> Self {
        match path {
            FriendDeliveryPath::DirectReceipt => Self::DirectReceipt,
            FriendDeliveryPath::MailboxSubmitted => Self::MailboxSubmitted,
            FriendDeliveryPath::Deferred => Self::Deferred,
        }
    }
}
