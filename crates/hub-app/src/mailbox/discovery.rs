//! Foreground invitation imports verify discovery before dialing pinned configured
//! services. Complete latest authority is required before a live card is installed;
//! partial encrypted records survive the finite turn without granting membership.

use super::{
    acquisition::{
        AcquisitionError, AcquisitionFamily, AcquisitionMode, AcquisitionRequest, AcquisitionState,
        PinnedRecordSource,
    },
    codes::{CodeError, verify_discovery},
    fetch::FetchError,
    resources::store_turn_deadline,
};
use hub_core::{
    codec::{CanonicalBytes, CanonicalWireError, decode_canonical_body},
    friend_invite::FriendInvite,
    hub_card::HubCard,
    ids::AccountId,
    mailbox::{
        authority::{AuthorityLocator, AuthorityRoute},
        requests::Describe,
    },
};
use hub_crypto::{EntropySource, OsEntropy};
use hub_net::{
    IrohEndpoint, IrohEndpointAddr, mailbox_catalog::MailboxCatalog,
    mailbox_probe::verify_probe_description, protocols::mailbox::ClientError,
};
use std::sync::Arc;
use tokio::time::{Instant, timeout_at};
#[cfg(test)]
mod tests;

/// Application-owned resources borrowed by one explicit foreground importer.
pub(crate) struct DiscoveryContext<'a> {
    /// Existing durable account store; no transaction crosses an await.
    pub(crate) store: Arc<hub_store::Store>,
    /// Explicit installed service trust, independently of carried discovery.
    pub(crate) catalog: &'a MailboxCatalog,
    /// Shared application-wide two-fetch/per-contact admission.
    pub(crate) acquisition: &'a super::acquisition::AcquisitionCoordinator,
    /// Shared account transport and bounded blocking work.
    pub(crate) resources: &'a super::resources::AccountResourceRegistry,
}

/// A scoped invitation failure never turns partial evidence into contact authority.
#[derive(Debug, thiserror::Error)]
pub enum DiscoveryImportError {
    /// A further explicit foreground opportunity must resume retained encrypted pages.
    #[error("friend authority acquisition is pending")]
    Pending,
    /// Root binding or configured discovery verification failed.
    #[error(transparent)]
    Discovery(#[from] CodeError),
    /// Record acquisition failed while retaining its durable candidate.
    #[error(transparent)]
    Acquisition(#[from] Box<AcquisitionError>),
    /// One account resource or finite turn allowance is unavailable.
    #[error(transparent)]
    Fetch(#[from] FetchError),
    /// Current canonical bytes are malformed or unsupported.
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    /// Local current-control staging or installation failed.
    #[error(transparent)]
    Repository(#[from] hub_store::mailbox::MailboxError),
    /// The complete account DAG does not establish the card's authority.
    #[error(transparent)]
    Governance(#[from] hub_viewbase::ValidatedGovernanceClosureError),
    /// Card signature or exact current manifest binding failed.
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    /// Live contact routing could not be durably installed.
    #[error(transparent)]
    Card(#[from] hub_store::HubCardStoreError),
    /// A bounded blocking verification job could not complete.
    #[error("friend authority verification job failed")]
    Blocking,
}
impl From<AcquisitionError> for DiscoveryImportError {
    fn from(error: AcquisitionError) -> Self {
        Self::Acquisition(Box::new(error))
    }
}

/// Imports only complete latest authority from at most two configured services.
/// Each invocation is a finite foreground turn, with no retry timer or device fallback.
pub(crate) async fn import(
    context: DiscoveryContext<'_>,
    endpoint: &IrohEndpoint,
    local: AccountId,
    invite: &FriendInvite,
    now_ms: u64,
) -> Result<
    (
        hub_crypto::CryptographicallyVerifiedHubCard,
        hub_store::HubCardPutOutcome,
    ),
    DiscoveryImportError,
> {
    let catalog = context.catalog;
    let exact = CanonicalBytes::from_bytes(invite.discovery_bytes().to_vec())?;
    let verified = verify_discovery(local, exact, |id| {
        catalog.pin(id).map(|pin| pin.service_key())
    })?;
    let discovery = verified.discovery()?;
    let access = hub_crypto::mailbox::verify_peer_mailbox_access(
        discovery.account_id,
        &discovery.mailbox()?.bootstrap.decode()?,
        &discovery.mailbox()?.authority.decode()?,
    )?;
    let scoped = catalog
        .with_peer_access(&access)
        .map_err(|_| FetchError::Identity)?;
    let catalog = &scoped;
    let peer = discovery.account_id;
    // Hold the application-wide two-fetch/per-contact admission from before dial
    // through every blocking verification job, including cancellation.
    let began = Instant::now();
    let deadline = began + super::fetch::MAX_FETCH_TIME;
    let lease = context
        .acquisition
        .enter_until(local, peer, deadline)
        .await?;
    let resources = context.resources.get(local)?;
    let locator = discovery.mailbox()?.authority.decode()?;
    let attempt = attempt_id(local, verified.exact().as_bytes());
    let sources = sources(
        &resources.client,
        endpoint,
        catalog,
        &locator,
        now_ms,
        began,
        store_turn_deadline(deadline, 2)?,
    )
    .await;
    if sources.is_empty() {
        return Err(DiscoveryImportError::Pending);
    }
    let turn = timeout_at(
        deadline,
        context.acquisition.opportunity_admitted(
            Arc::clone(&context.store),
            AcquisitionRequest {
                account: local,
                peer,
                attempt,
                resume: None,
                family: AcquisitionFamily::LatestAuthority(locator),
                mode: AcquisitionMode::Automatic,
            },
            &sources,
            advanced(now_ms, began),
            &mut OsEntropy,
            lease.clone(),
        ),
    )
    .await
    .map_err(|_| FetchError::Deadline)??;
    let AcquisitionState::Latest(latest) = turn.state else {
        return Err(DiscoveryImportError::Pending);
    };
    let store = context.store;
    let permit = timeout_at(deadline, Arc::clone(&resources.setup).acquire_owned())
        .await
        .map_err(|_| FetchError::Deadline)?
        .map_err(|_| FetchError::Poisoned)?;
    let request_discovery = verified.exact().clone();
    let pins = discovery
        .mailbox()?
        .authority
        .decode()?
        .routes
        .as_slice()
        .iter()
        .map(|route| {
            let intro = route.decode()?.store.decode()?;
            Ok((
                intro.store_id,
                access
                    .pin(intro.store_id)
                    .ok_or(CanonicalWireError::NonCanonical)?,
            ))
        })
        .collect::<Result<Vec<_>, CanonicalWireError>>()?;
    let imported = timeout_at(
        deadline,
        tokio::task::spawn_blocking(move || {
            let (_permit, _lease) = (permit, lease);
            let result = install_discovery(&store, local, *latest, &request_discovery, |id| {
                pins.iter()
                    .find(|(store, _)| *store == id)
                    .map(|(_, key)| *key)
            });
            store.mailbox().discard_record_turn(local, turn.job)?;
            result
        }),
    )
    .await
    .map_err(|_| FetchError::Deadline)?
    .map_err(|_| DiscoveryImportError::Blocking)??;
    Ok(imported)
}

pub(super) async fn sources(
    client: &hub_net::protocols::mailbox::MailboxClient,
    endpoint: &IrohEndpoint,
    catalog: &MailboxCatalog,
    locator: &AuthorityLocator,
    now: u64,
    began: Instant,
    deadline: Instant,
) -> Vec<PinnedRecordSource> {
    let mut sources = Vec::new();
    for (index, exact) in locator.routes.as_slice().iter().enumerate() {
        let Ok(route) = exact.decode() else { continue };
        let Ok(intro) = route.store.decode() else {
            continue;
        };
        let Some(configured) = catalog.route(intro.store_id) else {
            continue;
        };
        let Ok(turn_end) =
            store_turn_deadline(deadline, locator.routes.len().saturating_sub(index))
        else {
            break;
        };
        for candidate in configured.endpoints() {
            let mut destination = IrohEndpointAddr::new(*candidate);
            for relay in configured.trusted_relays() {
                destination = destination.with_relay_url(relay.clone());
            }
            let _trust = hub_net::trust_relays_for_attempt(
                endpoint.id(),
                *candidate,
                configured.trusted_relays().iter().cloned(),
            );
            let result = timeout_at(turn_end, async {
                let session = client.connect(endpoint, destination).await?;
                let mut id = [0; 16];
                OsEntropy
                    .fill(&mut id)
                    .map_err(|_| ClientError::RequestIdentity)?;
                let reply = session
                    .describe(
                        id,
                        &Describe {
                            signup: None,
                            ext: Default::default(),
                        },
                    )
                    .await?;
                let fresh = verify_probe_description(
                    configured.pin(),
                    *session.binding().remote_endpoint(),
                    &reply,
                    advanced(now, began),
                )
                .map_err(|_| ClientError::Authentication)?;
                let route = AuthorityRoute {
                    store: CanonicalBytes::from_value(fresh.introduction())?,
                    ..route.clone()
                };
                PinnedRecordSource::authority(
                    session,
                    route,
                    configured.pin().service_key(),
                    advanced(now, began),
                )
                .map_err(|_| ClientError::Authentication)
            })
            .await;
            if let Ok(Ok(source)) = result {
                sources.push(source);
                break;
            }
        }
    }
    sources
}

fn advanced(now: u64, began: Instant) -> u64 {
    now.saturating_add(u64::try_from(began.elapsed().as_millis()).unwrap_or(u64::MAX))
}

// Stable local bookkeeping lets a new process rediscover an existing candidate
// after reading its head, without a second persisted continuation format.
fn attempt_id(account: AccountId, discovery: &[u8]) -> [u8; 16] {
    let mut hash = blake3::Hasher::new();
    hash.update(account.as_bytes());
    hash.update(discovery);
    let mut id = [0; 16];
    for (out, byte) in id.iter_mut().zip(hash.finalize().as_bytes()) {
        *out = *byte;
    }
    id
}

fn install(
    store: &hub_store::Store,
    local: AccountId,
    latest: super::authority::LatestAuthority,
) -> Result<
    (
        hub_crypto::CryptographicallyVerifiedHubCard,
        hub_store::HubCardPutOutcome,
    ),
    DiscoveryImportError,
> {
    let card: HubCard = decode_canonical_body(latest.start().card.as_slice())?;
    let peer = latest.authority().account();
    let prepared = store
        .mailbox()
        .prepare_control_authority(local, latest.into_authority())?;
    let closure = hub_viewbase::ValidatedGovernanceClosure::validate(
        peer,
        prepared.authority().operations().iter().cloned(),
    )?;
    store.mailbox().install_control_authority(prepared)?;
    let mut verified = hub_crypto::verify_hub_card(&card, closure.manifest())?;
    // A canonical authority snapshot can outlive its transport route. Keep a newer
    // signed card only when this same complete latest governance verifies it too.
    if let Some(current) = store.hub_cards().current(peer)?
        && let Some(newer) = current.cards().iter().find(|stored| {
            stored.unsigned.signer_device_id == card.unsigned.signer_device_id
                && stored.unsigned.signer_device_generation
                    == card.unsigned.signer_device_generation
                && stored.unsigned.rotation_epoch >= card.unsigned.rotation_epoch
                && stored
                    .unsigned
                    .route
                    .as_ref()
                    .map(|r| r.unsigned.route_generation)
                    > card
                        .unsigned
                        .route
                        .as_ref()
                        .map(|r| r.unsigned.route_generation)
        })
        && let Ok(newer) = hub_crypto::verify_hub_card(newer, closure.manifest())
    {
        verified = newer;
    }
    let mut outcome = store
        .hub_cards()
        .put_bootstrap_contact_validated(local, &closure, &verified);
    if matches!(
        &outcome,
        Err(hub_store::HubCardStoreError::PreparedStateChanged)
    ) {
        outcome = store
            .hub_cards()
            .put_bootstrap_contact_validated(local, &closure, &verified);
    }
    let outcome = outcome?;
    Ok((verified, outcome))
}

fn install_discovery(
    store: &hub_store::Store,
    local: AccountId,
    latest: super::authority::LatestAuthority,
    exact: &CanonicalBytes<hub_core::mailbox::request::FriendDiscovery, 2302>,
    pins: impl Fn(hub_core::mailbox::ids::StoreId) -> Option<hub_core::wire::Ed25519PublicKey>,
) -> Result<
    (
        hub_crypto::CryptographicallyVerifiedHubCard,
        hub_store::HubCardPutOutcome,
    ),
    DiscoveryImportError,
> {
    let discovery = verify_discovery(local, exact.clone(), &pins)?.discovery()?;
    if discovery.account_id != latest.authority().account() {
        return Err(CodeError::Binding.into());
    }
    let imported = install(store, local, latest)?;
    store
        .mailbox()
        .cache_request_discovery(local, exact, pins)?;
    Ok(imported)
}
