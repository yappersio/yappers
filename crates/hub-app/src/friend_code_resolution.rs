use hub_core::{
    friend_code::FriendCode,
    friend_invite::FriendInvite,
    hub_card::HubCard,
    ids::{AccountId, DeviceId, IrohEndpointId, MailboxRequestId},
    mailbox::MailboxResolveRequest,
    wire::{FriendSubmissionSecret, MailboxOutcome},
};
use hub_crypto::{EntropyError, EntropySource, OsEntropy};
use hub_net::{
    IrohEndpoint, IrohEndpointAddr, MailboxClient, MailboxClientError, endpoint_addr_from_hints,
};

use crate::{DefaultMailboxRoute, HubApp, ImportHubCardError, ImportedHubCard, LocalDeviceNode};

#[derive(Clone, Debug)]
pub struct ResolvedFriendCode {
    imported: ImportedHubCard,
}

impl ResolvedFriendCode {
    #[must_use]
    pub const fn imported(&self) -> &ImportedHubCard {
        &self.imported
    }
}

pub async fn resolve_friend_code(
    app: &HubApp,
    node: &LocalDeviceNode,
    mailbox: &DefaultMailboxRoute,
    code: FriendCode,
) -> Result<ResolvedFriendCode, FriendCodeResolutionError> {
    resolve_friend_code_on_endpoint(
        app,
        node.endpoint(),
        mailbox,
        node.identity().account_id(),
        code,
    )
    .await
}

pub(crate) async fn resolve_friend_code_on_endpoint(
    app: &HubApp,
    endpoint: &IrohEndpoint,
    mailbox: &DefaultMailboxRoute,
    local_account: AccountId,
    code: FriendCode,
) -> Result<ResolvedFriendCode, FriendCodeResolutionError> {
    let mut request_id = [0_u8; 16];
    OsEntropy.fill(&mut request_id)?;
    let result = MailboxClient::new()
        .resolve(
            endpoint,
            mailbox.destination(),
            MailboxRequestId::from_bytes(request_id),
            &MailboxResolveRequest::any_current(code.secret()),
        )
        .await?;
    match result.response.outcome {
        MailboxOutcome::FOUND => {}
        MailboxOutcome::NOT_FOUND => return Err(FriendCodeResolutionError::NotFound),
        outcome => return Err(FriendCodeResolutionError::ResolverRejected(outcome)),
    }
    let card = result
        .card
        .as_deref()
        .ok_or(FriendCodeResolutionError::InvalidResolverResponse)?;
    if card.unsigned.friend_submission_secret != code.secret()
        || result.response.manifest_proof.as_ref() != card.unsigned.inline_manifest_proof.as_ref()
    {
        return Err(FriendCodeResolutionError::InvalidResolverResponse);
    }
    if local_account == card.unsigned.account_id {
        return Err(FriendCodeResolutionError::SelfCode);
    }
    let imported = if card.unsigned.inline_manifest_proof.is_some() {
        app.import_inline_contact_hub_card(local_account, card)?
    } else {
        app.import_hub_card_via_bootstrap(endpoint, card)
            .await
            .map_err(FriendCodeResolutionError::bootstrap_import)?
    };
    Ok(ResolvedFriendCode { imported })
}

pub(crate) async fn refresh_accepted_contact_from_resolver(
    app: &HubApp,
    endpoint: &IrohEndpoint,
    destination: IrohEndpointAddr,
    local_account: AccountId,
    peer_account: AccountId,
    secret: FriendSubmissionSecret,
    target_device_id: DeviceId,
    target_device_generation: u32,
    observed_now_ms: u64,
    local_authority: &hub_viewbase::GovernanceAuthoritySnapshot,
    local_route_token: &hub_store::DeviceRouteCommitToken,
    local_endpoint_id: IrohEndpointId,
) -> Result<
    crate::hub_card_bootstrap_import::AcceptedContactExactRouteResolution,
    AcceptedContactResolverError,
> {
    if local_account == peer_account {
        return Err(AcceptedContactResolverError::InvalidResolverResponse);
    }
    let mut request_id = [0_u8; 16];
    OsEntropy.fill(&mut request_id)?;
    let result = MailboxClient::new()
        .resolve(
            endpoint,
            destination,
            MailboxRequestId::from_bytes(request_id),
            &MailboxResolveRequest::exact_device(
                secret,
                target_device_id,
                target_device_generation,
            )
            .map_err(|_| AcceptedContactResolverError::InvalidResolverResponse)?,
        )
        .await?;
    match result.response.outcome {
        MailboxOutcome::FOUND => {}
        MailboxOutcome::NOT_FOUND => return Err(AcceptedContactResolverError::NotFound),
        outcome => return Err(AcceptedContactResolverError::ResolverRejected(outcome)),
    }
    let card = result
        .card
        .as_deref()
        .ok_or(AcceptedContactResolverError::InvalidResolverResponse)?;
    if card.unsigned.account_id != peer_account
        || card.unsigned.friend_submission_secret != secret
        || result.response.manifest_proof.as_ref() != card.unsigned.inline_manifest_proof.as_ref()
    {
        return Err(AcceptedContactResolverError::InvalidResolverResponse);
    }
    let route = result
        .route
        .as_deref()
        .ok_or(AcceptedContactResolverError::InvalidResolverResponse)?;
    if route.unsigned.account_id != peer_account
        || route.unsigned.device_id != target_device_id
        || route.unsigned.device_generation != target_device_generation
    {
        return Err(AcceptedContactResolverError::InvalidResolverResponse);
    }
    app.adopt_accepted_contact_hub_card_with_detached_route(
        endpoint,
        local_account,
        card,
        route,
        observed_now_ms,
        local_authority,
        local_route_token,
        local_endpoint_id,
    )
    .await
    .map_err(AcceptedContactResolverError::adoption)
}

pub(crate) async fn import_friend_invite_on_endpoint(
    app: &HubApp,
    endpoint: &IrohEndpoint,
    local_account: AccountId,
    invite: &FriendInvite,
) -> Result<ResolvedFriendCode, FriendCodeResolutionError> {
    let card = invite.card();
    if local_account == card.unsigned.account_id {
        return Err(FriendCodeResolutionError::SelfCode);
    }
    let imported = if card.unsigned.inline_manifest_proof.is_some() {
        app.import_inline_contact_hub_card(local_account, card)?
    } else if let Some(published) = published_card_with_proof(endpoint, card).await {
        app.import_inline_contact_hub_card(local_account, &published)?
    } else {
        app.import_hub_card_via_bootstrap(endpoint, card)
            .await
            .map_err(FriendCodeResolutionError::bootstrap_import)?
    };
    Ok(ResolvedFriendCode { imported })
}

/// Test round 1, T33: the card, with its inline proof, that the owner of
/// `card` -- a proofless invite card, cut down to fit in 2 KB -- published at
/// the mailbox `card` names (`HubApp::publish_local_hub_card_for_active_device`).
/// That mailbox answers while the owner is offline, so a request to an
/// account whose card outgrew an invite is still authored and queued
/// instead of needing the owner's device online for its governance. `None`
/// when the mailbox does not answer, holds no card under the invite's
/// submission secret, or holds one of another account, of an older manifest
/// or without a proof; the caller then fetches the governance from the
/// owner's device.
async fn published_card_with_proof(endpoint: &IrohEndpoint, card: &HubCard) -> Option<HubCard> {
    let destination = endpoint_addr_from_hints(
        card.unsigned.mailbox_service_endpoint_id,
        &card.unsigned.mailbox_service_direct_addresses,
        &card.unsigned.mailbox_service_relay_urls,
    )
    .ok()?;
    let mut request_id = [0_u8; 16];
    OsEntropy.fill(&mut request_id).ok()?;
    let result = match MailboxClient::new()
        .resolve(
            endpoint,
            destination,
            MailboxRequestId::from_bytes(request_id),
            &MailboxResolveRequest::any_current(card.unsigned.friend_submission_secret),
        )
        .await
    {
        Ok(result) => result,
        Err(error) => {
            tracing::debug!(?error, "friend invite: the card's mailbox did not answer");
            return None;
        }
    };
    let published = result.card.as_deref()?;
    let matches = result.response.outcome == MailboxOutcome::FOUND
        && published.unsigned.account_id == card.unsigned.account_id
        && published.unsigned.friend_submission_secret == card.unsigned.friend_submission_secret
        && published.unsigned.manifest_generation >= card.unsigned.manifest_generation
        && published.unsigned.inline_manifest_proof.is_some()
        && result.response.manifest_proof.as_ref()
            == published.unsigned.inline_manifest_proof.as_ref();
    matches.then(|| published.clone())
}

#[derive(Debug, thiserror::Error)]
pub enum FriendCodeResolutionError {
    #[error("friend code was not found")]
    NotFound,
    #[error("mailbox resolver returned outcome {0:?}")]
    ResolverRejected(MailboxOutcome),
    #[error("mailbox resolver response does not match the requested friend code")]
    InvalidResolverResponse,
    #[error("cannot add your own friend code")]
    SelfCode,
    #[error(transparent)]
    Entropy(#[from] EntropyError),
    #[error(transparent)]
    Network(#[from] MailboxClientError),
    #[error(transparent)]
    Store(#[from] hub_store::StoreError),
    #[error(transparent)]
    Import(#[from] ImportHubCardError),
    #[error("proofless HubCard governance bootstrap failed: {0}")]
    BootstrapImport(Box<crate::HubCardBootstrapImportError>),
}

impl FriendCodeResolutionError {
    fn bootstrap_import(error: crate::HubCardBootstrapImportError) -> Self {
        Self::BootstrapImport(Box::new(error))
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum AcceptedContactResolverError {
    #[error("accepted-contact resolver record was not found")]
    NotFound,
    #[error("accepted-contact resolver returned outcome {0:?}")]
    ResolverRejected(MailboxOutcome),
    #[error("accepted-contact resolver response is invalid")]
    InvalidResolverResponse,
    #[error(transparent)]
    Entropy(#[from] EntropyError),
    #[error(transparent)]
    Network(#[from] MailboxClientError),
    #[error("accepted-contact resolver adoption failed: {0}")]
    Adoption(Box<crate::hub_card_bootstrap_import::AcceptedContactHubCardAdoptionError>),
}

impl AcceptedContactResolverError {
    fn adoption(
        error: crate::hub_card_bootstrap_import::AcceptedContactHubCardAdoptionError,
    ) -> Self {
        Self::Adoption(Box::new(error))
    }
}
