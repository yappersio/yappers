use hub_core::sync::LockExt;
use std::sync::{Arc, atomic::Ordering};

use hub_app::{
    AcceptFriendRequestError, AccountFriendControlError, FriendControlDelivery,
    FriendControlOutboundError, FriendDeliveryPath, FriendRequestSources, LocalHubCardError,
    mailbox::{authority::AuthorityPublishError, fetch::FetchError},
};
use hub_core::{
    friend::FriendDisplayName,
    friend_invite::{FriendInvite, FriendInviteError},
};
use hub_net::protocols::mailbox::ClientError;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::network::DesktopFriendNetworkError;

#[cfg(test)]
use super::enter_network_operation_gate;
use super::{
    AppSnapshot, DesktopState, DesktopStateError, StartupAccount, encode_id, now_ms,
    parse_request_id,
};

pub(super) const MAX_FRIEND_INVITE_INPUT_BYTES: usize = 4 * 1024;

/// Reads the claimed account for preview/work selection; request import verifies its authority.
pub(super) fn friend_invite_account(
    invite: &FriendInvite,
) -> Result<hub_core::ids::AccountId, DesktopStateError> {
    invite
        .discovery()
        .map(|discovery| discovery.account_id)
        .map_err(|error| match error {
            hub_core::codec::CanonicalWireError::Unknown(_) => DesktopStateError::CodeUnsupported,
            _ => DesktopStateError::InvalidFriendInvite,
        })
}

/// Backlog item 7h: who may send this account a friend request, as Settings > Privacy shows
/// and sets it (`hub_app::FriendRequestSources`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FriendRequestSourcesDto {
    /// People who have my code.
    pub with_code: bool,
    /// Members of Spaces we share.
    pub from_spaces: bool,
}

impl From<FriendRequestSources> for FriendRequestSourcesDto {
    fn from(sources: FriendRequestSources) -> Self {
        Self {
            with_code: sources.with_code,
            from_spaces: sources.from_spaces,
        }
    }
}

impl From<FriendRequestSourcesDto> for FriendRequestSources {
    fn from(sources: FriendRequestSourcesDto) -> Self {
        Self {
            with_code: sources.with_code,
            from_spaces: sources.from_spaces,
        }
    }
}
pub(super) const MAX_DISPLAY_NAME_INPUT_BYTES: usize = hub_core::limits::DISPLAY_NAME_BYTES;

/// `display_name` as a friend request carries it, refused when too long
/// or invalid.
pub(super) fn parse_friend_display_name(
    display_name: String,
) -> Result<FriendDisplayName, DesktopStateError> {
    if display_name.len() > MAX_DISPLAY_NAME_INPUT_BYTES {
        return Err(DesktopStateError::DisplayNameTooLong);
    }
    FriendDisplayName::new(display_name).map_err(|_| DesktopStateError::InvalidDisplayName)
}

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
    pub(super) delivery_id: Option<String>,
    pub(super) packet_id: Option<String>,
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
    DirectDelivered,
    MailboxSubmitted,
    Deferred,
    DirectOnly,
    RetryLater,
}

#[cfg(test)]
#[derive(Clone, Default)]
pub(super) struct FriendInvitePublicationTestGate {
    entered: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
}

#[cfg(test)]
impl FriendInvitePublicationTestGate {
    #[cfg(windows)]
    pub(super) async fn wait_until_entered(&self) {
        self.entered.notified().await;
    }

    #[cfg(windows)]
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

impl DesktopState {
    /// Backlog item 7h: who may send this account a friend request.
    pub fn friend_request_sources(&self) -> FriendRequestSourcesDto {
        self.app.friend_request_sources().into()
    }

    /// Backlog item 7h: keeps `sources` as who may send this account a friend request; the
    /// next request received is held to it.
    pub fn set_friend_request_sources(
        &self,
        sources: FriendRequestSourcesDto,
    ) -> Result<FriendRequestSourcesDto, DesktopStateError> {
        self.app
            .set_friend_request_sources(sources.into())
            .map_err(|_| DesktopStateError::FriendRequestSettingUnavailable)?;
        Ok(self.friend_request_sources())
    }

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
        let context = self
            .capture_network_operation_context(DesktopStateError::FriendNetworkUnavailable)
            .await?;
        if allow_network_start {
            // SW-17: before any lock (see `open_network_content`).
            self.open_network_content().await;
        }
        let (result, configured, running, failure) = {
            let _network_owner = self.network_owner_transition.lock().await;
            if !self.network_operation_is_current(context) {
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
            let now_ms = now_ms();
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
        let _operation = self.operations.write().await;
        if !self.network_operation_is_current(context) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        if allow_network_start {
            self.set_runtime_network_status_for_generation(
                context.network_generation,
                configured,
                running,
                failure,
            );
        }
        let Some(report) = result.map_err(|error| {
            let cleared = self.friend_invite.lock_unpoisoned().take().is_some();
            if allow_network_start || cleared {
                self.revision.fetch_add(1, Ordering::AcqRel);
            }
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
                    .snapshot_for(StartupAccount::Ready(context.identity), revision)
                    .map(Some);
            }
            return Ok(None);
        };
        let encoded = report.friend_invite.encode();
        let mut cached = self
            .friend_invite
            .lock()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        if !allow_network_start && cached.as_ref() == Some(&encoded) {
            return Ok(None);
        }
        *cached = Some(encoded);
        drop(cached);
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        self.snapshot_for(StartupAccount::Ready(context.identity), revision)
            .map(Some)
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
        let display_name = parse_friend_display_name(display_name)?;
        let normalized_invite = normalize_friend_invite_input(&friend_invite);
        if normalized_invite.len() > hub_core::friend_invite::FRIEND_INVITE_VISIBLE_CHARS {
            return Err(DesktopStateError::FriendInviteTooLong);
        }
        let friend_invite =
            FriendInvite::parse(&normalized_invite).map_err(|error| match error {
                FriendInviteError::UnsupportedFamily(_)
                | FriendInviteError::Canonical(hub_core::codec::CanonicalWireError::Unknown(_)) => {
                    DesktopStateError::CodeUnsupported
                }
                _ => DesktopStateError::InvalidFriendInvite,
            })?;
        // A long invite carries no published difficulty: it asks no work.
        self.request_friend_with_invite(friend_invite, display_name, 0, None)
            .await
    }

    /// Sends a friend request to the account `friend_invite` names, as
    /// `request_friend` does once it parsed its text; plan slice FF1's short
    /// codes and Space members come here with the invite they resolved to
    /// and the work its code asks of a stranger (backlog item 7h), which is
    /// solved first, before any lock is taken: the webview shows the request
    /// as sending meanwhile.
    pub(super) async fn request_friend_with_invite(
        &self,
        friend_invite: FriendInvite,
        display_name: FriendDisplayName,
        work_bits: u8,
        peer_name: Option<String>,
    ) -> Result<FriendControlResponse, DesktopStateError> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        let context = self
            .capture_network_operation_context(DesktopStateError::FriendNetworkUnavailable)
            .await?;
        let peer = friend_invite_account(&friend_invite)?;
        let work = hub_app::solve_friend_request_work(
            context.identity.account_id(),
            peer,
            work_bits,
            now_ms(),
        )
        .await
        .map_err(|_| DesktopStateError::FriendNetworkUnavailable)?;
        // SW-17: before any lock (see `open_network_content`).
        self.open_network_content().await;
        let (result, configured, running, failure) = {
            let _network_owner = self.network_owner_transition.lock().await;
            if !self.network_operation_is_current(context) {
                return Err(DesktopStateError::FriendNetworkUnavailable);
            }
            if !self.network_operation_is_current(context) {
                return Err(DesktopStateError::FriendNetworkUnavailable);
            }
            #[cfg(test)]
            enter_network_operation_gate(&self.friend_control_gates, |gates| {
                gates.before_network.clone()
            })
            .await;
            let mut network = self.network.lock().await;
            if !self.network_operation_is_current(context)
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
                    work,
                    now_ms(),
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
        enter_network_operation_gate(&self.friend_control_gates, |gates| {
            gates.before_commit.clone()
        })
        .await;
        let _operation = self.operations.write().await;
        if !self.network_operation_is_current(context) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        self.set_runtime_network_status_for_generation(
            context.network_generation,
            configured,
            running,
            failure,
        );
        let report = result.map_err(|error| self.map_friend_network_error(error))?;
        if let Some(name) = peer_name
            && let Err(error) = self.app.store().remember_contact_last_known_name(
                context.identity.account_id(),
                peer,
                &name,
            )
        {
            tracing::warn!(?error, "could not retain the pending contact name");
        }
        self.friend_control_response(
            StartupAccount::Ready(context.identity),
            report.delivery,
            report.local_invite_prepared,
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
        let context = self
            .capture_network_operation_context(DesktopStateError::FriendNetworkUnavailable)
            .await?;
        // SW-17: before any lock (see `open_network_content`).
        self.open_network_content().await;
        let (result, configured, running, failure) = {
            let _network_owner = self.network_owner_transition.lock().await;
            if !self.network_operation_is_current(context) {
                return Err(DesktopStateError::FriendNetworkUnavailable);
            }
            if !self.network_operation_is_current(context) {
                return Err(DesktopStateError::FriendNetworkUnavailable);
            }
            #[cfg(test)]
            enter_network_operation_gate(&self.friend_control_gates, |gates| {
                gates.before_network.clone()
            })
            .await;
            let mut network = self.network.lock().await;
            if !self.network_operation_is_current(context)
                || network
                    .running_identity()
                    .is_some_and(|identity| identity != context.identity)
            {
                return Err(DesktopStateError::FriendNetworkUnavailable);
            }
            let result = network
                .accept_friend(Arc::clone(&self.app), request_id, now_ms())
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
        enter_network_operation_gate(&self.friend_control_gates, |gates| {
            gates.before_commit.clone()
        })
        .await;
        let _operation = self.operations.write().await;
        if !self.network_operation_is_current(context) {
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
            report.local_invite_prepared,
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
        // Test 0.0.1 #84: the cause must show in the owner's log archive. Display text only:
        // error kinds and short ids, never keys.
        let mut cause = error.to_string();
        let mut source = std::error::Error::source(&error);
        while let Some(next) = source {
            cause.push_str(": ");
            cause.push_str(&next.to_string());
            source = next.source();
        }
        tracing::warn!(%cause, "friend operation failed");
        let mapped = friend_control_error(&error);
        if !matches!(mapped, DesktopStateError::FriendRequestNotSynced) {
            self.revision.fetch_add(1, Ordering::AcqRel);
        }
        mapped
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
            snapshot: self.snapshot_for(account, revision)?,
            request_id: encode_id(delivery.request_id.as_bytes()),
            delivery_id: delivery.delivery_id.map(|id| encode_id(id.as_bytes())),
            packet_id: delivery.packet_id.map(|id| encode_id(id.as_bytes())),
            delivery_path: delivery.path.into(),
            receipt_verified: delivery.path == FriendDeliveryPath::DirectReceipt,
            // Test 0.0.1 #52: pending only while the request has reached neither the friend
            // nor a mailbox.
            outbox_pending: outbox_pending(delivery.path),
            local_friend_invite_prepared,
            delivery_state_degraded: delivery.delivery_state_degraded,
            network_refresh_failed,
        })
    }
}

/// Test 0.0.1 #84: a failed friend action answers with the cause that has its own remedy, so
/// the person reads what happened instead of one catch-all.
fn friend_control_error(error: &DesktopFriendNetworkError) -> DesktopStateError {
    match error {
        DesktopFriendNetworkError::Unconfigured => DesktopStateError::FriendNetworkUnavailable,
        DesktopFriendNetworkError::Supervisor(_) => DesktopStateError::FriendNetworkUnavailable,
        DesktopFriendNetworkError::Friend(error) => friend_control_friend_error(error),
    }
}

fn friend_control_friend_error(error: &AccountFriendControlError) -> DesktopStateError {
    match error {
        AccountFriendControlError::OperationAndRefreshFailed { operation, .. } => {
            friend_control_friend_error(operation)
        }
        AccountFriendControlError::Network(_) => DesktopStateError::FriendNetworkUnavailable,
        AccountFriendControlError::Outbound(outbound) => friend_control_outbound_error(outbound),
        _ => DesktopStateError::FriendControl,
    }
}

fn friend_control_outbound_error(error: &FriendControlOutboundError) -> DesktopStateError {
    match error {
        FriendControlOutboundError::PendingPeerCardNotSynced
        | FriendControlOutboundError::PendingRequestUnavailable
        | FriendControlOutboundError::AmbiguousPendingRequest => {
            DesktopStateError::FriendRequestNotSynced
        }
        FriendControlOutboundError::PeerHubCardUnavailable
        | FriendControlOutboundError::EndpointHints(_) => DesktopStateError::FriendRouteUnavailable,
        // The peer's current authority could not be imported. A foreground wait already
        // outlived local record-lane contention; what remains needs the peer reachable.
        FriendControlOutboundError::Discovery(error) => match error.as_ref() {
            hub_app::FriendCodeResolutionError::SelfCode => DesktopStateError::FriendControl,
            _ => DesktopStateError::FriendRouteUnavailable,
        },
        FriendControlOutboundError::Authoring(error) => match error.as_ref() {
            // The relationship store's representation bound (16,384 friends and requests), the
            // only count that refuses a friend: shown as its own "full" answer.
            AcceptFriendRequestError::Relationship(
                hub_store::RelationshipStoreError::PeerQuotaExceeded,
            ) => DesktopStateError::FriendLimitReached,
            AcceptFriendRequestError::PeerRouteUnavailable => {
                DesktopStateError::FriendRouteUnavailable
            }
            AcceptFriendRequestError::PendingRequestUnavailable => {
                DesktopStateError::FriendRequestNotSynced
            }
            AcceptFriendRequestError::AlreadyFriends => DesktopStateError::FriendAlreadyFriends,
            _ => DesktopStateError::FriendControl,
        },
        _ => DesktopStateError::FriendControl,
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
    tracing::debug!(%error, "friend invitation preparation failed");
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
        AccountFriendControlError::LocalHubCard(LocalHubCardError::Publication(error)) => {
            match error.as_ref() {
                AuthorityPublishError::Fetch(error) => match error.as_ref() {
                    FetchError::Client(ClientError::Refused { code, .. })
                        if matches!(
                            *code,
                            hub_core::mailbox::error::ErrorCode::RETRY_LATER
                                | hub_core::mailbox::error::ErrorCode::QUOTA
                        ) =>
                    {
                        DesktopStateError::FriendInviteServiceUnreachable
                    }
                    FetchError::Client(ClientError::Refused { .. }) => {
                        DesktopStateError::FriendInviteRegistrationRejected
                    }
                    FetchError::Deadline
                    | FetchError::Client(
                        ClientError::Connect(_)
                        | ClientError::Transport(_)
                        | ClientError::Io(_)
                        | ClientError::Frame(_)
                        | ClientError::Timeout
                        | ClientError::Progress,
                    ) => DesktopStateError::FriendInviteServiceUnreachable,
                    _ => DesktopStateError::FriendInvitePreparation,
                },
                _ => DesktopStateError::FriendInvitePreparation,
            }
        }
        _ => DesktopStateError::FriendInvitePreparation,
    }
}

impl From<FriendDeliveryPath> for FriendDeliveryPathSnapshot {
    fn from(path: FriendDeliveryPath) -> Self {
        match path {
            FriendDeliveryPath::DirectReceipt => Self::DirectReceipt,
            FriendDeliveryPath::DirectDelivered => Self::DirectDelivered,
            FriendDeliveryPath::MailboxSubmitted => Self::MailboxSubmitted,
            FriendDeliveryPath::Deferred => Self::Deferred,
            FriendDeliveryPath::DirectOnly => Self::DirectOnly,
            FriendDeliveryPath::RetryLater => Self::RetryLater,
        }
    }
}

/// Whether a friend control still waits on this device: it reached neither the friend nor a
/// mailbox (test 0.0.1 #52).
pub(super) const fn outbox_pending(path: FriendDeliveryPath) -> bool {
    matches!(
        path,
        FriendDeliveryPath::Deferred
            | FriendDeliveryPath::DirectOnly
            | FriendDeliveryPath::RetryLater
    )
}

#[cfg(test)]
mod publication_error_tests {
    use super::*;

    /// Report B: a request that reached neither the friend nor a mailbox
    /// says so in its response, so the person reads "queued", not "sent".
    #[test]
    fn a_direct_only_or_deferred_request_reads_as_queued() {
        for (path, wire) in [
            (FriendDeliveryPath::DirectOnly, "direct_only"),
            (FriendDeliveryPath::Deferred, "deferred"),
        ] {
            assert_eq!(
                serde_json::to_value(FriendDeliveryPathSnapshot::from(path)).unwrap(),
                wire
            );
            assert!(outbox_pending(path));
        }
        for path in [
            FriendDeliveryPath::DirectDelivered,
            FriendDeliveryPath::MailboxSubmitted,
        ] {
            assert!(!outbox_pending(path));
        }
    }

    /// Test 0.0.1 #84: each cause the person can act on gets its own code; only causes
    /// without a remedy stay the generic friend-control refusal.
    #[test]
    fn a_failed_friend_action_maps_its_cause_to_its_own_code() {
        for error in [
            FriendControlOutboundError::PendingPeerCardNotSynced,
            FriendControlOutboundError::PendingRequestUnavailable,
            FriendControlOutboundError::AmbiguousPendingRequest,
        ] {
            let error = DesktopFriendNetworkError::Friend(error.into());
            assert!(matches!(
                friend_control_error(&error),
                DesktopStateError::FriendRequestNotSynced
            ));
        }
        let wrapped = DesktopFriendNetworkError::Friend(
            AccountFriendControlError::OperationAndRefreshFailed {
                operation: Box::new(AccountFriendControlError::from(
                    FriendControlOutboundError::PendingRequestUnavailable,
                )),
                refresh: Box::new(hub_app::AccountNetworkSupervisorError::Stopped),
            },
        );
        assert!(matches!(
            friend_control_error(&wrapped),
            DesktopStateError::FriendRequestNotSynced
        ));

        for error in [
            FriendControlOutboundError::PeerHubCardUnavailable,
            FriendControlOutboundError::Authoring(Box::new(
                AcceptFriendRequestError::PeerRouteUnavailable,
            )),
        ] {
            let error = DesktopFriendNetworkError::Friend(error.into());
            assert!(matches!(
                friend_control_error(&error),
                DesktopStateError::FriendRouteUnavailable
            ));
        }

        let discovery = DesktopFriendNetworkError::Friend(
            FriendControlOutboundError::Discovery(Box::new(
                hub_app::FriendCodeResolutionError::NotFound,
            ))
            .into(),
        );
        assert!(matches!(
            friend_control_error(&discovery),
            DesktopStateError::FriendRouteUnavailable
        ));
        let own = DesktopFriendNetworkError::Friend(
            FriendControlOutboundError::Discovery(Box::new(
                hub_app::FriendCodeResolutionError::SelfCode,
            ))
            .into(),
        );
        assert!(matches!(
            friend_control_error(&own),
            DesktopStateError::FriendControl
        ));

        let limit = DesktopFriendNetworkError::Friend(
            FriendControlOutboundError::Authoring(Box::new(
                AcceptFriendRequestError::Relationship(
                    hub_store::RelationshipStoreError::PeerQuotaExceeded,
                ),
            ))
            .into(),
        );
        assert!(matches!(
            friend_control_error(&limit),
            DesktopStateError::FriendLimitReached
        ));

        let already = DesktopFriendNetworkError::Friend(
            FriendControlOutboundError::Authoring(Box::new(
                AcceptFriendRequestError::AlreadyFriends,
            ))
            .into(),
        );
        assert!(matches!(
            friend_control_error(&already),
            DesktopStateError::FriendAlreadyFriends
        ));

        let generic = DesktopFriendNetworkError::Friend(
            FriendControlOutboundError::LocalHubCardUnavailable.into(),
        );
        assert!(matches!(
            friend_control_error(&generic),
            DesktopStateError::FriendControl
        ));
        assert!(matches!(
            friend_control_error(&DesktopFriendNetworkError::Supervisor(
                hub_app::AccountNetworkSupervisorError::Stopped
            )),
            DesktopStateError::FriendNetworkUnavailable
        ));
    }

    #[test]
    fn mailbox_timeout_maps_to_service_unreachable() {
        let error = DesktopFriendNetworkError::Friend(
            LocalHubCardError::Publication(Box::new(AuthorityPublishError::from(
                FetchError::Client(ClientError::Timeout),
            )))
            .into(),
        );
        assert!(matches!(
            friend_invite_preparation_error(&error),
            DesktopStateError::FriendInviteServiceUnreachable
        ));
    }

    #[test]
    fn current_store_refusal_maps_to_publication_rejected() {
        let error = DesktopFriendNetworkError::Friend(
            LocalHubCardError::Publication(Box::new(AuthorityPublishError::from(
                FetchError::Client(ClientError::Refused {
                    code: hub_core::mailbox::error::ErrorCode::ADMISSION_DENIED,
                    retry_after_ms: 0,
                    current_revision: 0,
                    unsupported_kind: hub_core::mailbox::ops::FrameKind::NONE,
                }),
            )))
            .into(),
        );
        assert!(matches!(
            friend_invite_preparation_error(&error),
            DesktopStateError::FriendInviteRegistrationRejected
        ));
    }

    #[test]
    fn transient_mailbox_refusals_remain_retryable_service_failures() {
        for code in [
            hub_core::mailbox::error::ErrorCode::RETRY_LATER,
            hub_core::mailbox::error::ErrorCode::QUOTA,
        ] {
            let error = DesktopFriendNetworkError::Friend(
                LocalHubCardError::Publication(Box::new(AuthorityPublishError::from(
                    FetchError::Client(ClientError::Refused {
                        code,
                        retry_after_ms: 1000,
                        current_revision: 0,
                        unsupported_kind: hub_core::mailbox::ops::FrameKind::NONE,
                    }),
                )))
                .into(),
            );
            assert!(matches!(
                friend_invite_preparation_error(&error),
                DesktopStateError::FriendInviteServiceUnreachable
            ));
        }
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
