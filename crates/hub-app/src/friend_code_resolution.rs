use std::{future::Future, time::Duration};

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
    FrameIoError, HubConnectError, IrohEndpoint, IrohEndpointAddr, MailboxClient,
    MailboxClientError, endpoint_addr_from_hints,
};
use iroh::endpoint::{ConnectionError, ReadError, ReadExactError, WriteError};

use crate::{DefaultMailboxRoute, HubApp, ImportHubCardError, ImportedHubCard, LocalDeviceNode};

const MAILBOX_TRANSPORT_ATTEMPTS: usize = 3;
const MAILBOX_TRANSPORT_RETRY_DELAY: Duration = Duration::from_millis(250);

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

// Keep both accounts, exact device route and current authority seal explicit at resolver admission.
#[allow(clippy::too_many_arguments)]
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
    } else {
        match published_card_with_proof(endpoint, card).await {
            Ok(Some(published)) => app.import_inline_contact_hub_card(local_account, &published)?,
            published => {
                let mailbox_error = published.err();
                match app.import_hub_card_via_bootstrap(endpoint, card).await {
                    Ok(imported) => imported,
                    Err(error) => {
                        if let Some(mailbox_error) = mailbox_error
                            && card.unsigned.route.is_none()
                        {
                            return Err(mailbox_error);
                        }
                        return Err(FriendCodeResolutionError::bootstrap_import(error));
                    }
                }
            }
        }
    };
    Ok(ResolvedFriendCode { imported })
}

/// Test round 1, T33: the card, with its inline proof, that the owner of
/// `card` -- a proofless invite card, cut down to fit in 2 KB -- published at
/// the mailbox `card` names (`HubApp::publish_local_hub_card_for_active_device`).
/// That mailbox answers while the owner is offline, so a request to an
/// account whose card outgrew an invite is still authored and queued
/// instead of needing the owner's device online for its governance. `None`
/// when the mailbox holds no matching card with a proof, or the invite's
/// mailbox hints do not parse; the caller then
/// fetches governance from the owner's device. Transient mailbox failures
/// have a bounded retry using the invite's address hints. If device bootstrap
/// also fails without a device route, the caller retains the mailbox error.
async fn published_card_with_proof(
    endpoint: &IrohEndpoint,
    card: &HubCard,
) -> Result<Option<HubCard>, FriendCodeResolutionError> {
    // Hints that do not parse name no mailbox to ask: that is no mailbox
    // failure, and the device bootstrap's own error is the one to report.
    let Ok(destination) = endpoint_addr_from_hints(
        card.unsigned.mailbox_service_endpoint_id,
        &card.unsigned.mailbox_service_direct_addresses,
        &card.unsigned.mailbox_service_relay_urls,
    ) else {
        return Ok(None);
    };
    let secret = card.unsigned.friend_submission_secret;
    let result =
        resolve_invite_mailbox_with_retry(destination, |destination, request_id| async move {
            MailboxClient::new()
                .resolve(
                    endpoint,
                    destination,
                    request_id,
                    &MailboxResolveRequest::any_current(secret),
                )
                .await
        })
        .await?;
    let Some(published) = result.card.as_deref() else {
        return Ok(None);
    };
    let matches = result.response.outcome == MailboxOutcome::FOUND
        && published.unsigned.account_id == card.unsigned.account_id
        && published.unsigned.friend_submission_secret == card.unsigned.friend_submission_secret
        && published.unsigned.manifest_generation >= card.unsigned.manifest_generation
        && published.unsigned.inline_manifest_proof.is_some()
        && result.response.manifest_proof.as_ref()
            == published.unsigned.inline_manifest_proof.as_ref();
    Ok(matches.then(|| published.clone()))
}

async fn resolve_invite_mailbox_with_retry<T, F, Fut>(
    destination: IrohEndpointAddr,
    mut resolve: F,
) -> Result<T, FriendCodeResolutionError>
where
    F: FnMut(IrohEndpointAddr, MailboxRequestId) -> Fut,
    Fut: Future<Output = Result<T, MailboxClientError>>,
{
    let mut request_ids = [MailboxRequestId::from_bytes([0; 16]); MAILBOX_TRANSPORT_ATTEMPTS];
    for request_id in &mut request_ids {
        let mut nonce = [0_u8; 16];
        OsEntropy.fill(&mut nonce)?;
        *request_id = MailboxRequestId::from_bytes(nonce);
    }
    let mut attempt = 0;
    retry_mailbox_transport(|| {
        let request_id = request_ids[attempt];
        attempt += 1;
        resolve(destination.clone(), request_id)
    })
    .await
    .map_err(FriendCodeResolutionError::Network)
}

/// Retries only transport failures. A caller constructs a mutation's signed
/// item and request id once, then resends those same values on every attempt.
pub(crate) async fn retry_mailbox_transport<T, F, Fut>(
    mut operation: F,
) -> Result<T, MailboxClientError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, MailboxClientError>>,
{
    for attempt in 0..MAILBOX_TRANSPORT_ATTEMPTS {
        match operation().await {
            Ok(result) => return Ok(result),
            Err(error) => {
                if !mailbox_transport_transient(&error) || attempt + 1 == MAILBOX_TRANSPORT_ATTEMPTS
                {
                    return Err(error);
                }
                tokio::time::sleep(MAILBOX_TRANSPORT_RETRY_DELAY * (attempt as u32 + 1)).await;
            }
        }
    }
    unreachable!("a bounded mailbox attempt returns its result")
}

fn mailbox_transport_transient(error: &MailboxClientError) -> bool {
    match error {
        MailboxClientError::Timeout
        | MailboxClientError::Connect(HubConnectError::Timeout)
        | MailboxClientError::Frame(FrameIoError::ReadTimeout | FrameIoError::WriteTimeout) => true,
        MailboxClientError::Frame(
            FrameIoError::ReadHeader(ReadExactError::ReadError(ReadError::ConnectionLost(error)))
            | FrameIoError::ReadBody(ReadExactError::ReadError(ReadError::ConnectionLost(error)))
            | FrameIoError::Write(WriteError::ConnectionLost(error)),
        ) => match error {
            ConnectionError::Reset | ConnectionError::TimedOut => true,
            ConnectionError::ApplicationClosed(close) => close.error_code.into_inner() == 0,
            _ => false,
        },
        _ => false,
    }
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

#[cfg(test)]
mod tests {
    use std::future::ready;

    use super::*;

    fn mailbox_destination() -> IrohEndpointAddr {
        IrohEndpointAddr::new(iroh::SecretKey::from_bytes(&[197; 32]).public())
            .with_ip_addr("127.0.0.1:43197".parse().unwrap())
            .with_relay_url("https://mailbox-relay.example.invalid".parse().unwrap())
    }

    /// R06: an invite whose mailbox hints do not parse has no mailbox to ask.
    /// That is no mailbox failure: the caller goes on to the owner's device,
    /// and its bootstrap error is the one the user sees.
    #[tokio::test]
    async fn malformed_invite_mailbox_hints_skip_the_mailbox_instead_of_failing_it() {
        use hub_core::{
            bounded::BoundedString,
            hub_card::HubCardUnsigned,
            ids::{MailboxInboxId, ManifestId},
            limits::DIRECT_ADDRESS_STRING_BYTES,
            manifest::{DirectAddresses, RelayUrls},
            wire::WireVersion,
        };
        use hub_crypto::DeviceKeyBundle;
        use hub_net::{EndpointConfig, EndpointMode, IrohSecretKey};

        let device = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
        let card = device
            .sign_hub_card(HubCardUnsigned {
                version: WireVersion::new(),
                account_id: AccountId::from_bytes([71; 32]),
                rotation_epoch: 1,
                signer_device_id: device.device_id(),
                signer_device_generation: device.generation(),
                signer_public_key: device.signing_key().public_key(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([72; 32]),
                route: None,
                manifest_id: ManifestId::from_bytes([73; 32]),
                manifest_generation: 1,
                inline_manifest_proof: None,
                mailbox_service_endpoint_id: IrohEndpointId::from_bytes(
                    *iroh::SecretKey::from_bytes(&[74; 32]).public().as_bytes(),
                ),
                mailbox_service_direct_addresses: DirectAddresses::new(vec![
                    BoundedString::<DIRECT_ADDRESS_STRING_BYTES>::new("not an address".to_owned())
                        .unwrap(),
                ])
                .unwrap(),
                mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                mailbox_inbox_id: MailboxInboxId::from_bytes([75; 32]),
                friend_submission_secret: FriendSubmissionSecret::from_bytes([76; 16]),
            })
            .unwrap();
        let endpoint = EndpointConfig::new(
            IrohSecretKey::from_bytes(&[77; 32]),
            EndpointMode::LocalOnly,
        )
        .bind()
        .await
        .unwrap();
        assert!(matches!(
            published_card_with_proof(&endpoint, &card).await,
            Ok(None)
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn invite_mailbox_retry_keeps_address_hints_and_uses_fresh_request_ids() {
        let destination = mailbox_destination();
        let mut requests = Vec::new();
        let started = tokio::time::Instant::now();
        let result =
            resolve_invite_mailbox_with_retry(destination.clone(), |address, request_id| {
                assert_eq!(address, destination);
                requests.push(request_id);
                ready(match requests.len() {
                    1 => Err(MailboxClientError::Connect(HubConnectError::Timeout)),
                    2 => Err(MailboxClientError::Frame(FrameIoError::ReadTimeout)),
                    _ => Ok(MailboxOutcome::FOUND),
                })
            })
            .await
            .unwrap();
        assert_eq!(result, MailboxOutcome::FOUND);
        assert_eq!(requests.len(), 3);
        assert!(
            requests
                .iter()
                .enumerate()
                .all(|(index, id)| { requests[index + 1..].iter().all(|other| id != other) })
        );
        assert_eq!(started.elapsed(), Duration::from_millis(750));
    }

    #[tokio::test(start_paused = true)]
    async fn invite_mailbox_retry_is_bounded_and_retains_the_last_mailbox_error() {
        let mut calls = 0;
        let started = tokio::time::Instant::now();
        let result = resolve_invite_mailbox_with_retry(mailbox_destination(), |_, _| {
            calls += 1;
            ready(Err::<(), _>(if calls < MAILBOX_TRANSPORT_ATTEMPTS {
                MailboxClientError::Connect(HubConnectError::Timeout)
            } else {
                MailboxClientError::Frame(FrameIoError::WriteTimeout)
            }))
        })
        .await;
        assert!(matches!(
            result,
            Err(FriendCodeResolutionError::Network(
                MailboxClientError::Frame(FrameIoError::WriteTimeout)
            ))
        ));
        assert_eq!(calls, MAILBOX_TRANSPORT_ATTEMPTS);
        assert_eq!(started.elapsed(), Duration::from_millis(750));
    }

    #[tokio::test(start_paused = true)]
    async fn invite_mailbox_retry_does_not_retry_invalid_responses_or_resolver_outcomes() {
        let mut calls = 0;
        let started = tokio::time::Instant::now();
        let result = resolve_invite_mailbox_with_retry(mailbox_destination(), |_, _| {
            calls += 1;
            ready(Err::<(), _>(MailboxClientError::InvalidResponse))
        })
        .await;
        assert!(matches!(
            result,
            Err(FriendCodeResolutionError::Network(
                MailboxClientError::InvalidResponse
            ))
        ));
        assert_eq!(calls, 1);
        let result = resolve_invite_mailbox_with_retry(mailbox_destination(), |_, _| {
            calls += 1;
            ready(Ok::<_, MailboxClientError>(MailboxOutcome::NOT_FOUND))
        })
        .await
        .unwrap();
        assert_eq!(result, MailboxOutcome::NOT_FOUND);
        assert_eq!(calls, 2);
        assert_eq!(started.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn invite_mailbox_retry_recovers_a_lost_connection() {
        let mut calls = 0;
        let result = resolve_invite_mailbox_with_retry(mailbox_destination(), |_, _| {
            calls += 1;
            ready(if calls == 1 {
                Err(MailboxClientError::Frame(FrameIoError::ReadHeader(
                    ReadExactError::ReadError(ReadError::ConnectionLost(ConnectionError::Reset)),
                )))
            } else {
                Ok(())
            })
        })
        .await;
        assert!(result.is_ok());
        assert_eq!(calls, 2);
    }

    #[tokio::test(start_paused = true)]
    async fn mailbox_transport_retry_resends_an_idempotent_submission_after_a_lost_reply() {
        let request_id = MailboxRequestId::from_bytes([198; 16]);
        let item_id = hub_core::ids::MailboxItemId::from_bytes([199; 32]);
        let mut queued = std::collections::BTreeSet::new();
        let mut request_ids = Vec::new();
        let started = tokio::time::Instant::now();
        let result = retry_mailbox_transport(|| {
            request_ids.push(request_id);
            // The first submission committed, but its reply was lost. The
            // exact retry acknowledges the same item instead of authoring one.
            ready(if queued.insert(item_id) {
                Err(MailboxClientError::Frame(FrameIoError::ReadHeader(
                    ReadExactError::ReadError(ReadError::ConnectionLost(ConnectionError::Reset)),
                )))
            } else {
                Ok(MailboxOutcome::ACCEPTED)
            })
        })
        .await
        .unwrap();
        assert_eq!(result, MailboxOutcome::ACCEPTED);
        assert_eq!(queued.len(), 1);
        assert_eq!(request_ids, vec![request_id, request_id]);
        assert_eq!(started.elapsed(), Duration::from_millis(250));
    }

    #[test]
    fn invite_mailbox_retry_does_not_treat_policy_closes_as_transient() {
        let closed = |code| {
            MailboxClientError::Frame(FrameIoError::ReadHeader(ReadExactError::ReadError(
                ReadError::ConnectionLost(ConnectionError::ApplicationClosed(
                    iroh::endpoint::ApplicationClose {
                        error_code: iroh::endpoint::VarInt::from_u32(code),
                        reason: Vec::new().into(),
                    },
                )),
            )))
        };
        assert!(mailbox_transport_transient(&closed(0)));
        assert!(!mailbox_transport_transient(&closed(1)));
        assert!(!mailbox_transport_transient(
            &MailboxClientError::InvalidRequest
        ));
    }
}
