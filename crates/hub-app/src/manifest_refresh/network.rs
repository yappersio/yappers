//! Live manifest refresh uses the current shared account/governance authority.
//! Responder metadata carries the live-card epoch; mailbox policy has its own owner.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, OnceLock},
};

use hub_core::{
    codec::encode_canonical_body,
    governance::GovernanceEnvelope,
    hub_card::{HubCard, HubCardUnsigned},
    ids::{DeviceId, GovernanceOpId, IrohEndpointId},
    manifest::{ActiveDeviceEntry, DeviceManifest, DeviceRouteEnvelope},
    manifest_refresh::{
        MAX_MANIFEST_REFRESH_SELECTED_BODY_BYTES, ManifestRefreshBody,
        ManifestRefreshClosureIdBody, ManifestRefreshEvidenceEntry,
        ManifestRefreshEvidenceSetHashBody, ManifestRefreshPageEnvelopes,
        ManifestRefreshPageUnsigned, ManifestRefreshRequest, derive_manifest_refresh_closure_id,
        derive_manifest_refresh_envelope_digest, derive_manifest_refresh_evidence_set_hash,
        derive_manifest_refresh_route_hash,
    },
    view::ContactView,
    wire::{ContactState, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, verify_manifest_refresh_request_signature};
use hub_net::{
    AuthenticatedTransportPeer, ManifestRefreshResponseBuilder, ManifestRefreshService,
    ManifestRefreshServiceError, PreparedHubCardGovernanceBootstrapResponse,
    PreparedManifestRefreshResponse,
};
use hub_store::DeviceRouteSelector;
use hub_viewbase::{ManifestCatalog, validate_complete_governance};

use super::{AcceptedContactManifestRefreshError, SameAccountManifestRefreshError};
use crate::{HubApp, rebuild::load_governance};

const RESPONSE_PAGE_RECORDS: u16 = 512;
const RESPONSE_PAGE_FIXED_MARGIN_BYTES: usize = 16 * 1024;
const MAX_MANIFEST_REFRESH_BLOCKING_JOBS: usize = 4;

/// The blocking jobs of this process's own refreshes (the initiator side).
static MANIFEST_REFRESH_BLOCKING_JOBS: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();
/// The blocking jobs answering peers' refreshes, apart from the initiator's
/// own: a device busy refreshing from its peers still answers theirs.
static MANIFEST_REFRESH_RESPONDER_JOBS: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();
/// The guards below are per app (`app_key`): two apps of one process -- a
/// test's devices, which may share an account -- never refuse each other's
/// work.
static MANIFEST_REFRESH_ACTIVE_PEERS: OnceLock<Mutex<BTreeSet<(usize, IrohEndpointId)>>> =
    OnceLock::new();
static MANIFEST_REFRESH_ACTIVE_ACCOUNTS: OnceLock<
    Mutex<BTreeSet<(usize, hub_core::ids::AccountId)>>,
> = OnceLock::new();

/// The key the work guards scope an app's work by: its address, stable while
/// any guard holds the app.
fn app_key(app: &Arc<HubApp>) -> usize {
    Arc::as_ptr(app) as usize
}

/// The process-wide manifest-refresh work a swap must find finished.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ManifestRefreshProcessState {
    pub(crate) peers: usize,
    pub(crate) accounts: usize,
}

pub(crate) fn process_state(app: Option<&Arc<HubApp>>) -> ManifestRefreshProcessState {
    fn count<T>(active: Option<&'static Mutex<BTreeSet<(usize, T)>>>, key: Option<usize>) -> usize
    where
        T: Ord,
    {
        let Some(key) = key else {
            return 0;
        };
        active.map_or(0, |active| {
            active
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .iter()
                .filter(|(entry_key, _)| *entry_key == key)
                .count()
        })
    }
    let key = app.map(app_key);
    ManifestRefreshProcessState {
        peers: count(MANIFEST_REFRESH_ACTIVE_PEERS.get(), key),
        accounts: count(MANIFEST_REFRESH_ACTIVE_ACCOUNTS.get(), key),
    }
}

mod public_bootstrap;
mod use_cases;

pub use use_cases::ManifestRefreshUseCases;

/// Current live-card discovery epoch used by this manifest-refresh responder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestRefreshRoute {
    rotation_epoch: u32,
}

impl ManifestRefreshRoute {
    #[must_use]
    /// Selects an epoch; live endpoint routes are read from current validated publication.
    pub const fn new(rotation_epoch: u32) -> Self {
        Self { rotation_epoch }
    }
}

pub struct ManifestRefreshIngress {
    app: Arc<HubApp>,
    local_device: Arc<DeviceKeyBundle>,
    route: ManifestRefreshRoute,
}

impl ManifestRefreshIngress {
    #[must_use]
    pub fn new(
        app: Arc<HubApp>,
        local_device: Arc<DeviceKeyBundle>,
        route: ManifestRefreshRoute,
    ) -> Self {
        Self {
            app,
            local_device,
            route,
        }
    }

    /// A same-account requester naming a manifest this device does not hold is a sibling
    /// that is ahead; it cannot be answered until this device pulls, so it pulls now, as
    /// `DeviceCatalogIngress` does. Only a request a device of the current manifest signed,
    /// from its own endpoint, wakes at once; any other (a device paired after it, or anyone
    /// claiming the account) wakes at most once a minute (AP-2: a stranger repeating
    /// unverified requests woke a pull from every sibling every few seconds).
    fn wake_if_sibling_ahead(
        &self,
        peer: AuthenticatedTransportPeer,
        request: &ManifestRefreshRequest,
    ) {
        let unsigned = &request.unsigned;
        if unsigned.requester_account != unsigned.responder_account
            || unsigned.initiator_endpoint_id != peer.endpoint_id()
            || !matches!(
                self.app
                    .store()
                    .manifests()
                    .get_trusted(unsigned.requester_account, unsigned.requester_manifest_id),
                Ok(None)
            )
        {
            return;
        }
        let signed_by_sibling = self
            .app
            .store()
            .account_views()
            .current_view(unsigned.requester_account)
            .ok()
            .flatten()
            .is_some_and(|view| {
                active_device(
                    view.manifest(),
                    unsigned.requester_device_id,
                    unsigned.requester_device_generation,
                )
                .is_ok_and(|requester| {
                    requester.iroh_endpoint_id == unsigned.initiator_endpoint_id
                        && verify_manifest_refresh_request_signature(
                            requester.signing_public_key,
                            request,
                        )
                        .is_ok()
                })
            });
        if signed_by_sibling {
            self.app
                .wake_account_sync_from_sibling(unsigned.requester_account);
            self.app.wake_authority_refresh(unsigned.requester_account);
        } else {
            self.app
                .wake_account_sync_for_unverified_copy(unsigned.requester_account);
            self.app
                .wake_authority_refresh_for_unverified_copy(unsigned.requester_account);
        }
    }

    /// #181: an accepted contact asking from a device whose manifest this device does not
    /// hold -- a device it added, or the one a restore made -- cannot be answered until this
    /// device pulls that manifest, so it pulls it from that device now
    /// (`HubApp::hint_contact_device`).
    fn hint_if_unlisted_contact_device(
        &self,
        peer: AuthenticatedTransportPeer,
        request: &ManifestRefreshRequest,
        error: &ManifestRefreshNetworkError,
    ) {
        let unsigned = &request.unsigned;
        if unsigned.requester_account != unsigned.responder_account
            && matches!(
                error,
                ManifestRefreshNetworkError::RequesterAuthorityUnavailable { .. }
            )
        {
            self.app
                .hint_contact_device(crate::manifest_refresh_runtime::ContactDeviceHint {
                    local: unsigned.responder_account,
                    peer: unsigned.requester_account,
                    device_id: unsigned.requester_device_id,
                    device_generation: unsigned.requester_device_generation,
                    endpoint: peer.endpoint_id(),
                });
        }
    }

    fn prepare(
        &self,
        peer: AuthenticatedTransportPeer,
        request: &ManifestRefreshRequest,
    ) -> Result<PreparedManifestRefreshResponse, ManifestRefreshNetworkError> {
        request.validate_shape()?;
        let unsigned = &request.unsigned;
        if unsigned.initiator_endpoint_id != peer.endpoint_id()
            || unsigned.responder_device_id != self.local_device.device_id()
            || unsigned.responder_device_generation != self.local_device.generation()
        {
            return Err(ManifestRefreshNetworkError::Unauthorized);
        }

        let same_account = unsigned.requester_account == unsigned.responder_account;
        let contact_authority = if !same_account {
            require_accepted_contact(
                &self.app,
                unsigned.responder_account,
                unsigned.requester_account,
            )?;
            Some(self.catch_up_cached_requester_authority(request)?)
        } else {
            None
        };
        let accepted_view = if same_account {
            None
        } else {
            Some(require_accepted_contact(
                &self.app,
                unsigned.responder_account,
                unsigned.requester_account,
            )?)
        };
        let historical_manifest = if same_account {
            self.app
                .store()
                .manifests()
                .get_trusted(unsigned.requester_account, unsigned.requester_manifest_id)?
                .ok_or(ManifestRefreshNetworkError::Unauthorized)?
        } else {
            contact_authority
                .as_ref()
                .expect("cross-account authority was checked")
                .1
                .clone()
        };
        if historical_manifest.manifest_id != unsigned.requester_manifest_id {
            return Err(ManifestRefreshNetworkError::Unauthorized);
        }
        let historical_requester = active_device(
            &historical_manifest,
            unsigned.requester_device_id,
            unsigned.requester_device_generation,
        )?;
        if historical_requester.iroh_endpoint_id != unsigned.initiator_endpoint_id {
            return Err(ManifestRefreshNetworkError::Unauthorized);
        }
        verify_manifest_refresh_request_signature(
            historical_requester.signing_public_key,
            request,
        )?;
        let _account_guard = same_account
            .then(|| ManifestRefreshAccountGuard::acquire(&self.app, unsigned.requester_account))
            .transpose()?;
        if !same_account {
            let snapshot = self
                .app
                .store()
                .peer_governance()
                .snapshot(unsigned.responder_account, unsigned.requester_account)
                .map_err(|_| ManifestRefreshNetworkError::Unavailable)?
                .ok_or(ManifestRefreshNetworkError::Unauthorized)?;
            if snapshot.frontier.refresh_required {
                return Err(ManifestRefreshNetworkError::Unauthorized);
            }
            let governance =
                validate_complete_governance(unsigned.requester_account, &snapshot.operations)?;
            if governance.authority_snapshot()?.manifest() != &historical_manifest {
                return Err(ManifestRefreshNetworkError::Unauthorized);
            }
        }

        let before = self
            .app
            .store()
            .governance()
            .persisted_frontier_token(unsigned.responder_account)?;
        let loaded = load_governance(self.app.store(), unsigned.responder_account)?;
        if loaded.frontier != before {
            return Err(ManifestRefreshNetworkError::ConcurrentMutation);
        }
        let complete =
            validate_complete_governance(unsigned.responder_account, &loaded.operations)?;
        if complete.reduction().governance_heads != loaded.frontier {
            return Err(ManifestRefreshNetworkError::Unavailable);
        }
        let current_authority = complete.authority_snapshot()?;
        let current_manifest = current_authority.manifest().clone();
        let responder = active_device(
            &current_manifest,
            self.local_device.device_id(),
            self.local_device.generation(),
        )?;
        if same_account {
            validate_manifest_lineage(&historical_manifest, &current_manifest, &loaded.operations)?;
            let current_requester = active_device(
                &current_manifest,
                unsigned.requester_device_id,
                unsigned.requester_device_generation,
            )?;
            if historical_requester.signing_public_key != current_requester.signing_public_key
                || historical_requester.encryption_public_key
                    != current_requester.encryption_public_key
                || historical_requester.iroh_endpoint_id != current_requester.iroh_endpoint_id
                || current_requester.iroh_endpoint_id != unsigned.initiator_endpoint_id
            {
                return Err(ManifestRefreshNetworkError::Unauthorized);
            }
        }
        if responder.signing_public_key != self.local_device.signing_key().public_key()
            || responder.encryption_public_key != self.local_device.encryption_key().public_key()
            || responder.iroh_endpoint_id != unsigned.responder_endpoint_id
        {
            return Err(ManifestRefreshNetworkError::Unauthorized);
        }

        let selector = DeviceRouteSelector {
            account_id: current_manifest.id_body.account_id,
            device_id: responder.device_id,
            device_generation: responder.device_generation,
        };
        let (route, route_token) = self.app.store().device_routes().selected_with_token(
            &current_authority,
            selector,
            responder.iroh_endpoint_id,
            system_now_ms()?,
        )?;
        let route = Some(route);
        let route_token = Some(route_token);
        let route_card = self.route_card(&current_manifest, responder, route.clone())?;
        let closure = closure_body(&current_manifest, &loaded.operations, &route_card)?;
        let mailbox_ticket = if same_account {
            None
        } else {
            let account = unsigned.responder_account;
            let repo = self.app.store().mailbox();
            let ticket = (|| -> Result<_, crate::mailbox::tickets::TicketIssueError> {
                if !repo.discovery_publication_confirmed(account)? {
                    return Ok(None);
                }
                let catalog = self.app.mailbox_catalog()?;
                let before = repo.own_control_revision(account)?;
                let grants = crate::mailbox::tickets::prepare_reply_grants(
                    false,
                    self.app.store(),
                    account,
                    unsigned.requester_account,
                    &self.local_device,
                    |id| catalog.pin(id).map(|pin| pin.service_key()),
                );
                if before != repo.own_control_revision(account)? {
                    self.app.signal_mailbox_work(account);
                    self.app.notify_account_state_changed(account);
                }
                grants?;
                let certificate = repo
                    .preferred_device_certificate(account, self.local_device.device_id())?
                    .ok_or(hub_store::mailbox::MailboxError::PendingAuthority)?
                    .decode()?;
                let mut logical = [0; 16];
                hub_crypto::EntropySource::fill(&mut hub_crypto::OsEntropy, &mut logical)
                    .map_err(hub_store::mailbox::MailboxError::from)?;
                let exchange = crate::mailbox::tickets::compose_exchange(
                    self.app.store(),
                    account,
                    unsigned.requester_account,
                    hub_core::ids::DeliveryId::from_bytes(logical),
                    &self.local_device,
                    &certificate,
                    |id| catalog.pin(id).map(|pin| pin.service_key()),
                )?;
                Ok(Some(hub_core::codec::CanonicalBytes::from_value(
                    &exchange,
                )?))
            })();
            match ticket {
                Ok(ticket) => ticket,
                Err(error) => {
                    tracing::debug!(%error, "mailbox access is pending during authority refresh");
                    None
                }
            }
        };
        let response = paginate_response(
            request,
            &current_manifest,
            &loaded.operations,
            route_card,
            &self.local_device,
            derive_manifest_refresh_closure_id(&closure)?,
            mailbox_ticket,
        )?;
        if self
            .app
            .store()
            .governance()
            .persisted_frontier_token(unsigned.responder_account)?
            != before
        {
            return Err(ManifestRefreshNetworkError::ConcurrentMutation);
        }
        if let Some(expected) = accepted_view
            && require_accepted_contact(
                &self.app,
                unsigned.responder_account,
                unsigned.requester_account,
            )? != expected
        {
            return Err(ManifestRefreshNetworkError::ConcurrentMutation);
        }
        if let (Some(expected), Some(token)) = (route, route_token) {
            let rechecked = self.app.store().device_routes().recheck_token(
                &current_authority,
                &token,
                responder.iroh_endpoint_id,
                system_now_ms()?,
            )?;
            if rechecked != expected {
                return Err(ManifestRefreshNetworkError::ConcurrentMutation);
            }
        }
        Ok(response)
    }

    fn catch_up_cached_requester_authority(
        &self,
        request: &ManifestRefreshRequest,
    ) -> Result<(ManifestRefreshAccountGuard, DeviceManifest), ManifestRefreshNetworkError> {
        let unsigned = &request.unsigned;
        let peer = self
            .app
            .store()
            .peer_governance()
            .snapshot(unsigned.responder_account, unsigned.requester_account)?;
        let card_snapshot = self
            .app
            .store()
            .hub_cards()
            .current(unsigned.requester_account)?;
        if let Some(peer) = peer.as_ref() {
            let complete =
                validate_complete_governance(unsigned.requester_account, &peer.operations)?;
            let current = complete.authority_snapshot()?.manifest().clone();
            if !peer.frontier.refresh_required
                && current.manifest_id == unsigned.requester_manifest_id
            {
                if let Some(card) = card_snapshot.as_ref() {
                    if card.manifest_id() != current.manifest_id {
                        let known = peer
                            .operations
                            .iter()
                            .map(|operation| operation.unsigned.governance_op_id)
                            .collect::<BTreeSet<_>>();
                        if !card
                            .manifest()
                            .id_body
                            .governance_heads
                            .as_slice()
                            .iter()
                            .all(|head| known.contains(head))
                        {
                            return Err(
                                ManifestRefreshNetworkError::RequesterAuthorityUnavailable {
                                    requested: unsigned.requester_manifest_id,
                                    cached: Some(card.manifest_id()),
                                },
                            );
                        }
                        validate_manifest_lineage(card.manifest(), &current, &peer.operations)
                            .map_err(|_| {
                                hub_store::HubCardStoreError::Corrupt(
                                    "cached card is not a valid ancestor of current peer authority",
                                )
                            })?;
                    } else if card.manifest() != &current {
                        return Err(hub_store::HubCardStoreError::Corrupt(
                            "cached card manifest conflicts with current peer authority",
                        )
                        .into());
                    }
                }
                authenticate_requester(request, &current)?;
                let guard =
                    ManifestRefreshAccountGuard::acquire(&self.app, unsigned.requester_account)?;
                if let Some(card) = card_snapshot.as_ref()
                    && card.manifest_id() == current.manifest_id
                    && card
                        .cards()
                        .iter()
                        .all(|card| card.unsigned.inline_manifest_proof.is_none())
                    && self
                        .app
                        .store()
                        .hub_cards()
                        .cached_detached_governance_closure(card.cards().first().ok_or(
                            hub_store::HubCardStoreError::Corrupt("current card has no signer"),
                        )?)?
                        .is_none()
                {
                    return Err(ManifestRefreshNetworkError::RequesterAuthorityUnavailable {
                        requested: unsigned.requester_manifest_id,
                        cached: Some(card.manifest_id()),
                    });
                }
                return Ok((guard, current));
            }
            if let Some(card) = card_snapshot.as_ref()
                && card.manifest_id() == unsigned.requester_manifest_id
                && current.manifest_id != unsigned.requester_manifest_id
                && card
                    .manifest()
                    .id_body
                    .governance_heads
                    .as_slice()
                    .iter()
                    .all(|head| {
                        peer.operations
                            .iter()
                            .any(|operation| operation.unsigned.governance_op_id == *head)
                    })
            {
                // An old claimed manifest must not import historical authority
                // and temporarily authorize a device the current closure revoked.
                return Err(ManifestRefreshNetworkError::RequesterAuthorityUnavailable {
                    requested: unsigned.requester_manifest_id,
                    cached: Some(card.manifest_id()),
                });
            }
        }
        let card_snapshot =
            card_snapshot.ok_or(ManifestRefreshNetworkError::RequesterAuthorityUnavailable {
                requested: unsigned.requester_manifest_id,
                cached: None,
            })?;
        if card_snapshot.manifest_id() != unsigned.requester_manifest_id {
            return Err(ManifestRefreshNetworkError::RequesterAuthorityUnavailable {
                requested: unsigned.requester_manifest_id,
                cached: Some(card_snapshot.manifest_id()),
            });
        }
        authenticate_requester(request, card_snapshot.manifest())?;
        let guard = ManifestRefreshAccountGuard::acquire(&self.app, unsigned.requester_account)?;
        let card = card_snapshot
            .cards()
            .iter()
            .find(|card| card.unsigned.inline_manifest_proof.is_some())
            .or_else(|| card_snapshot.cards().first())
            .ok_or(ManifestRefreshNetworkError::RequesterAuthorityUnavailable {
                requested: unsigned.requester_manifest_id,
                cached: Some(card_snapshot.manifest_id()),
            })?;
        if card.unsigned.inline_manifest_proof.is_some() {
            self.app
                .import_inline_contact_hub_card(unsigned.responder_account, card)?;
        } else {
            let closure = self
                .app
                .store()
                .hub_cards()
                .cached_detached_governance_closure(card)?
                .ok_or(ManifestRefreshNetworkError::RequesterAuthorityUnavailable {
                    requested: unsigned.requester_manifest_id,
                    cached: Some(card_snapshot.manifest_id()),
                })?;
            let verified = hub_crypto::verify_hub_card(card, &closure)?;
            self.app
                .store()
                .hub_cards()
                .put_bootstrap_contact_validated(unsigned.responder_account, &closure, &verified)?;
        }
        self.app.rebuild_account_view(unsigned.responder_account)?;
        self.app
            .notify_account_state_changed(unsigned.responder_account);
        Ok((guard, card_snapshot.manifest().clone()))
    }

    fn route_card(
        &self,
        manifest: &DeviceManifest,
        responder: &ActiveDeviceEntry,
        route: Option<DeviceRouteEnvelope>,
    ) -> Result<HubCard, ManifestRefreshNetworkError> {
        Ok(self.local_device.sign_hub_card(HubCardUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: manifest.id_body.account_id,
            rotation_epoch: self.route.rotation_epoch,
            signer_device_id: self.local_device.device_id(),
            signer_device_generation: self.local_device.generation(),
            signer_public_key: self.local_device.signing_key().public_key(),
            iroh_endpoint_id: responder.iroh_endpoint_id,
            route,
            manifest_id: manifest.manifest_id,
            manifest_generation: manifest.id_body.generation,
            inline_manifest_proof: None,
        })?)
    }
}

fn authenticate_requester(
    request: &ManifestRefreshRequest,
    manifest: &DeviceManifest,
) -> Result<(), ManifestRefreshNetworkError> {
    let requester = active_device(
        manifest,
        request.unsigned.requester_device_id,
        request.unsigned.requester_device_generation,
    )?;
    if manifest.manifest_id != request.unsigned.requester_manifest_id
        || requester.iroh_endpoint_id != request.unsigned.initiator_endpoint_id
    {
        return Err(ManifestRefreshNetworkError::Unauthorized);
    }
    verify_manifest_refresh_request_signature(requester.signing_public_key, request)?;
    Ok(())
}

fn system_now_ms() -> Result<u64, ManifestRefreshNetworkError> {
    use hub_core::time::{ClockError, unix_now_ms};
    unix_now_ms().map_err(|ClockError::Overflow| ManifestRefreshNetworkError::ClockOverflow)
}

fn require_accepted_contact(
    app: &HubApp,
    local_account: hub_core::ids::AccountId,
    peer_account: hub_core::ids::AccountId,
) -> Result<ContactView, ManifestRefreshNetworkError> {
    let view = app.current_view(local_account)?;
    let contact = view
        .contact(peer_account)
        .cloned()
        .filter(|contact| contact.state == ContactState::ACCEPTED)
        .ok_or(ManifestRefreshNetworkError::Unauthorized)?;
    Ok(contact)
}

impl std::fmt::Debug for ManifestRefreshIngress {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ManifestRefreshIngress")
            .field("device_id", &self.local_device.device_id())
            .field("device_generation", &self.local_device.generation())
            .finish_non_exhaustive()
    }
}

impl ManifestRefreshService for ManifestRefreshIngress {
    async fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        request: ManifestRefreshRequest,
    ) -> Result<PreparedManifestRefreshResponse, ManifestRefreshServiceError> {
        let requester_account = request.unsigned.requester_account;
        let requester_manifest = request.unsigned.requester_manifest_id;
        let peer_guard =
            ManifestRefreshPeerGuard::acquire(&self.app, peer.endpoint_id()).map_err(|error| {
                tracing::debug!(
                    ?error,
                    "manifest refresh: the peer's last request still runs"
                );
                ManifestRefreshServiceError::Rejected
            })?;
        // Waits for a responder slot; the handler's deadline bounds the wait.
        let permit = acquire_manifest_refresh_responder_permit()
            .await
            .map_err(|_| ManifestRefreshServiceError::Rejected)?;
        let ingress = Self {
            app: Arc::clone(&self.app),
            local_device: Arc::clone(&self.local_device),
            route: self.route.clone(),
        };
        tokio::task::spawn_blocking(move || {
            let _peer_guard = peer_guard;
            let _permit = permit;
            let prepared = ingress.prepare(peer, &request);
            if let Err(error) = &prepared {
                ingress.wake_if_sibling_ahead(peer, &request);
                ingress.hint_if_unlisted_contact_device(peer, &request, error);
            }
            prepared
        })
        .await
        .map_err(|_| ManifestRefreshServiceError::Rejected)?
        .map_err(|error| {
            tracing::warn!(
                ?requester_account,
                ?requester_manifest,
                ?error,
                "manifest refresh requester authority rejected"
            );
            match error {
                ManifestRefreshNetworkError::Service(source) => source,
                _ => ManifestRefreshServiceError::Rejected,
            }
        })
    }

    async fn handle_public_hub_card_governance_bootstrap(
        &self,
        peer: AuthenticatedTransportPeer,
        request: hub_core::hub_card_governance_bootstrap::HubCardGovernanceBootstrapRequest,
    ) -> Result<PreparedHubCardGovernanceBootstrapResponse, ManifestRefreshServiceError> {
        let peer_guard =
            ManifestRefreshPeerGuard::acquire(&self.app, peer.endpoint_id()).map_err(|error| {
                tracing::debug!(
                    ?error,
                    "manifest refresh: the peer's last request still runs"
                );
                ManifestRefreshServiceError::Rejected
            })?;
        // Waits for a responder slot; the handler's deadline bounds the wait.
        let permit = acquire_manifest_refresh_responder_permit()
            .await
            .map_err(|_| ManifestRefreshServiceError::Rejected)?;
        let ingress = Self {
            app: Arc::clone(&self.app),
            local_device: Arc::clone(&self.local_device),
            route: self.route.clone(),
        };
        tokio::task::spawn_blocking(move || {
            let _peer_guard = peer_guard;
            let _permit = permit;
            ingress.prepare_public(peer, &request)
        })
        .await
        .map_err(|_| ManifestRefreshServiceError::Rejected)?
        .map_err(|error| match error {
            ManifestRefreshNetworkError::Service(source) => source,
            ManifestRefreshNetworkError::PublicResponse(source) => {
                ManifestRefreshServiceError::InvalidPublicResponse(source)
            }
            _ => ManifestRefreshServiceError::Rejected,
        })
    }
}

struct ManifestRefreshPeerGuard {
    key: (usize, IrohEndpointId),
}

impl ManifestRefreshPeerGuard {
    fn acquire(
        app: &Arc<HubApp>,
        endpoint_id: IrohEndpointId,
    ) -> Result<Self, ManifestRefreshNetworkError> {
        let key = (app_key(app), endpoint_id);
        let mut active = MANIFEST_REFRESH_ACTIVE_PEERS
            .get_or_init(|| Mutex::new(BTreeSet::new()))
            .lock()
            .map_err(|_| ManifestRefreshNetworkError::Unavailable)?;
        if !active.insert(key) {
            return Err(ManifestRefreshNetworkError::Unavailable);
        }
        Ok(Self { key })
    }
}

impl Drop for ManifestRefreshPeerGuard {
    fn drop(&mut self) {
        if let Ok(mut active) = MANIFEST_REFRESH_ACTIVE_PEERS
            .get_or_init(|| Mutex::new(BTreeSet::new()))
            .lock()
        {
            active.remove(&self.key);
        }
    }
}

/// A held responder guard, for the process-state test that another app's
/// light runtime must not fail this account's swap.
#[cfg(test)]
pub(crate) fn hold_peer_guard_for_test(
    app: &Arc<HubApp>,
    endpoint_id: IrohEndpointId,
) -> impl Drop {
    ManifestRefreshPeerGuard::acquire(app, endpoint_id).expect("the test guard is free")
}

struct ManifestRefreshAccountGuard {
    key: (usize, hub_core::ids::AccountId),
}

impl ManifestRefreshAccountGuard {
    fn acquire(
        app: &Arc<HubApp>,
        account_id: hub_core::ids::AccountId,
    ) -> Result<Self, ManifestRefreshNetworkError> {
        let key = (app_key(app), account_id);
        let mut active = MANIFEST_REFRESH_ACTIVE_ACCOUNTS
            .get_or_init(|| Mutex::new(BTreeSet::new()))
            .lock()
            .map_err(|_| ManifestRefreshNetworkError::Unavailable)?;
        if !active.insert(key) {
            return Err(ManifestRefreshNetworkError::Unavailable);
        }
        Ok(Self { key })
    }
}

impl Drop for ManifestRefreshAccountGuard {
    fn drop(&mut self) {
        if let Ok(mut active) = MANIFEST_REFRESH_ACTIVE_ACCOUNTS
            .get_or_init(|| Mutex::new(BTreeSet::new()))
            .lock()
        {
            active.remove(&self.key);
        }
    }
}

fn manifest_refresh_blocking_jobs() -> Arc<tokio::sync::Semaphore> {
    Arc::clone(MANIFEST_REFRESH_BLOCKING_JOBS.get_or_init(|| {
        Arc::new(tokio::sync::Semaphore::new(
            MAX_MANIFEST_REFRESH_BLOCKING_JOBS,
        ))
    }))
}

pub(crate) async fn acquire_manifest_refresh_blocking_permit()
-> Result<tokio::sync::OwnedSemaphorePermit, ManifestRefreshNetworkError> {
    manifest_refresh_blocking_jobs()
        .acquire_owned()
        .await
        .map_err(|_| ManifestRefreshNetworkError::Unavailable)
}

/// Waits until no refresh's blocking store job runs. A cancelled refresh drops only
/// its `spawn_blocking` handle; the job holds its permit until its write ends, so
/// taking every permit once waits that write out. The jobs are short store work.
pub(crate) async fn drain_manifest_refresh_blocking_jobs() {
    let jobs = manifest_refresh_blocking_jobs();
    let all = u32::try_from(MAX_MANIFEST_REFRESH_BLOCKING_JOBS).unwrap_or(u32::MAX);
    let _ = jobs.acquire_many(all).await;
}

async fn acquire_manifest_refresh_responder_permit()
-> Result<tokio::sync::OwnedSemaphorePermit, ManifestRefreshNetworkError> {
    Arc::clone(MANIFEST_REFRESH_RESPONDER_JOBS.get_or_init(|| {
        Arc::new(tokio::sync::Semaphore::new(
            MAX_MANIFEST_REFRESH_BLOCKING_JOBS,
        ))
    }))
    .acquire_owned()
    .await
    .map_err(|_| ManifestRefreshNetworkError::Unavailable)
}

fn validate_manifest_lineage(
    historical: &DeviceManifest,
    current: &DeviceManifest,
    operations: &[GovernanceEnvelope],
) -> Result<(), ManifestRefreshNetworkError> {
    if historical.id_body.account_id != current.id_body.account_id {
        return Err(ManifestRefreshNetworkError::Unauthorized);
    }
    let historical_closure =
        ancestor_closure(operations, historical.id_body.governance_heads.as_slice())?;
    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(historical, &historical_closure)?;
    catalog.validate_and_insert(current, operations)?;
    Ok(())
}

fn ancestor_closure(
    operations: &[GovernanceEnvelope],
    heads: &[GovernanceOpId],
) -> Result<Vec<GovernanceEnvelope>, ManifestRefreshNetworkError> {
    let by_id = operations
        .iter()
        .map(|operation| (operation.unsigned.governance_op_id, operation))
        .collect::<BTreeMap<_, _>>();
    let mut selected = heads.iter().copied().collect::<BTreeSet<_>>();
    let mut pending = selected.iter().copied().collect::<Vec<_>>();
    while let Some(operation_id) = pending.pop() {
        let operation = by_id
            .get(&operation_id)
            .ok_or(ManifestRefreshNetworkError::Unavailable)?;
        for parent in operation.closure_parents(|parent| by_id.contains_key(parent)) {
            if selected.insert(*parent) {
                pending.push(*parent);
            }
        }
    }
    Ok(selected
        .into_iter()
        .map(|operation_id| by_id[&operation_id].clone())
        .collect())
}

fn closure_body(
    manifest: &DeviceManifest,
    operations: &[GovernanceEnvelope],
    route_card: &HubCard,
) -> Result<ManifestRefreshClosureIdBody, ManifestRefreshNetworkError> {
    let evidence = ManifestRefreshEvidenceSetHashBody::new(
        manifest.id_body.account_id,
        operations
            .iter()
            .map(|operation| {
                Ok(ManifestRefreshEvidenceEntry {
                    governance_op_id: operation.unsigned.governance_op_id,
                    envelope_digest: derive_manifest_refresh_envelope_digest(operation)?,
                })
            })
            .collect::<Result<Vec<_>, ManifestRefreshNetworkError>>()?,
    )?;
    Ok(ManifestRefreshClosureIdBody {
        version: WireVersion::new(),
        responder_account: manifest.id_body.account_id,
        target_manifest_id: manifest.manifest_id,
        target_governance_heads: manifest.id_body.governance_heads.clone(),
        evidence_set_hash: derive_manifest_refresh_evidence_set_hash(&evidence)?,
        route_hash: derive_manifest_refresh_route_hash(route_card)?,
        record_count: u64::try_from(operations.len())
            .map_err(|_| ManifestRefreshNetworkError::InvalidPagination)?,
    })
}

fn paginate_response(
    request: &ManifestRefreshRequest,
    manifest: &DeviceManifest,
    operations: &[GovernanceEnvelope],
    route_card: HubCard,
    local_device: &DeviceKeyBundle,
    closure_id: hub_core::ids::ManifestRefreshClosureId,
    mailbox_ticket: Option<
        hub_core::codec::CanonicalBytes<hub_core::mailbox::request::TicketExchange, 2927>,
    >,
) -> Result<PreparedManifestRefreshResponse, ManifestRefreshNetworkError> {
    let limit = usize::from(request.unsigned.limit);
    let route_bytes = encode_canonical_body(&route_card)?.len();
    let envelope_budget = MAX_MANIFEST_REFRESH_SELECTED_BODY_BYTES
        .checked_sub(route_bytes)
        .and_then(|remaining| remaining.checked_sub(RESPONSE_PAGE_FIXED_MARGIN_BYTES))
        .ok_or(ManifestRefreshNetworkError::Unavailable)?;
    let encoded_envelope_lengths = operations
        .iter()
        .map(|operation| encode_canonical_body(operation).map(|encoded| encoded.len()))
        .collect::<Result<Vec<_>, _>>()?;
    let mut builder = ManifestRefreshResponseBuilder::new();
    let mut page_index = 0_u32;
    let mut start = 0_usize;
    while start < operations.len() {
        let maximum = start.saturating_add(limit).min(operations.len());
        let mut encoded_bytes = 0_usize;
        let mut end = start;
        while end < maximum {
            let next = encoded_bytes
                .checked_add(encoded_envelope_lengths[end])
                .ok_or(ManifestRefreshNetworkError::Unavailable)?;
            if next > envelope_budget {
                break;
            }
            encoded_bytes = next;
            end += 1;
        }
        if end == start {
            return Err(ManifestRefreshNetworkError::Unavailable);
        }
        let complete = end == operations.len();
        let envelopes = operations[start..end].to_vec();
        let page = local_device.sign_manifest_refresh_page(ManifestRefreshPageUnsigned {
            ext: hub_core::manifest_refresh::ManifestRefreshPageExtensions {
                mailbox_ticket: complete.then(|| mailbox_ticket.clone()).flatten(),
                ..Default::default()
            },
            version: WireVersion::new(),
            request_id: request.request_id,
            request_nonce: request.unsigned.request_nonce,
            requester_account: request.unsigned.requester_account,
            responder_account: request.unsigned.responder_account,
            target_manifest_id: manifest.manifest_id,
            target_governance_heads: manifest.id_body.governance_heads.clone(),
            responder_device_id: local_device.device_id(),
            responder_device_generation: local_device.generation(),
            initiator_endpoint_id: request.unsigned.initiator_endpoint_id,
            responder_endpoint_id: request.unsigned.responder_endpoint_id,
            closure_id,
            page_index,
            next_cursor: (!complete).then(|| {
                envelopes
                    .last()
                    .expect("non-empty manifest refresh page")
                    .unsigned
                    .governance_op_id
            }),
            envelopes: ManifestRefreshPageEnvelopes::new(envelopes)?,
            complete,
            route_card: complete.then(|| route_card.clone()),
        })?;
        ManifestRefreshBody::from_page(&page)
            .map_err(|_| ManifestRefreshNetworkError::Unavailable)?;
        builder.push(page)?;
        start = end;
        page_index = page_index
            .checked_add(1)
            .ok_or(ManifestRefreshNetworkError::InvalidPagination)?;
    }
    Ok(builder.finish(request)?)
}

fn active_device(
    manifest: &DeviceManifest,
    device_id: DeviceId,
    device_generation: u32,
) -> Result<&ActiveDeviceEntry, ManifestRefreshNetworkError> {
    manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == device_id && entry.device_generation == device_generation)
        .ok_or(ManifestRefreshNetworkError::Unauthorized)
}

#[derive(Debug, thiserror::Error)]
pub enum ManifestRefreshNetworkError {
    #[error("current recipient device candidates are unavailable: {0}")]
    RecipientCandidates(Box<crate::DeliveryRetryError>),
    #[error(
        "requester root authority is unavailable: requested {requested:?}, cached card {cached:?}"
    )]
    RequesterAuthorityUnavailable {
        requested: hub_core::ids::ManifestId,
        cached: Option<hub_core::ids::ManifestId>,
    },
    #[error("manifest-refresh peer is not authorized by the requested and current manifests")]
    Unauthorized,
    #[error("manifest-refresh governance or route evidence is unavailable")]
    Unavailable,
    #[error("manifest-refresh governance changed while preparing the response")]
    ConcurrentMutation,
    #[error("manifest-refresh pagination is invalid")]
    InvalidPagination,
    #[error("system clock is unavailable")]
    ClockUnavailable,
    #[error("system clock exceeds the supported range")]
    ClockOverflow,
    #[error(transparent)]
    Rebuild(#[from] crate::AccountRebuildError),
    #[error(transparent)]
    RebuildView(#[from] crate::RebuildAccountViewError),
    #[error(transparent)]
    GovernanceStore(#[from] hub_store::GovernanceStoreError),
    #[error(transparent)]
    DeviceRouteStore(#[from] hub_store::DeviceRouteStoreError),
    #[error(transparent)]
    ManifestStore(#[from] hub_store::ManifestStoreError),
    #[error(transparent)]
    CompleteGovernance(#[from] hub_viewbase::CompleteGovernanceError),
    #[error(transparent)]
    Manifest(#[from] hub_viewbase::ManifestError),
    #[error(transparent)]
    Catalog(#[from] hub_viewbase::ManifestCatalogError),
    #[error(transparent)]
    Shape(#[from] hub_core::manifest_refresh::ManifestRefreshShapeError),
    #[error(transparent)]
    Limit(#[from] hub_core::bounded::LimitError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
    #[error(transparent)]
    Service(#[from] ManifestRefreshServiceError),
    #[error(transparent)]
    PublicResponse(#[from] hub_net::HubCardGovernanceBootstrapResponseBuildError),
    #[error(transparent)]
    PublicShape(
        #[from] hub_core::hub_card_governance_bootstrap::HubCardGovernanceBootstrapShapeError,
    ),
    #[error(transparent)]
    Network(#[from] hub_net::ManifestRefreshClientError),
    #[error(transparent)]
    Adoption(#[from] SameAccountManifestRefreshError),
    #[error(transparent)]
    ContactAdoption(#[from] AcceptedContactManifestRefreshError),
    #[error(transparent)]
    HubCardStore(#[from] hub_store::HubCardStoreError),
    #[error(transparent)]
    PeerGovernanceStore(#[from] hub_store::PeerGovernanceStoreError),
    #[error(transparent)]
    HubCardImport(#[from] crate::ImportHubCardError),
    #[error(transparent)]
    AccountView(#[from] hub_store::AccountViewCheckpointStoreError),
    #[error("friend packet refresh failed: {0}")]
    FriendPacket(Box<crate::FriendPacketAuthoringError>),
}

impl ManifestRefreshNetworkError {
    /// An intervening account write invalidated the prepared proof. A new
    /// request must read current authority and use a new nonce.
    pub(crate) fn concurrent_write(&self) -> bool {
        use hub_store::{
            AcceptedContactManifestAdoptionError as Contact, ManifestStoreError as Manifest,
            SameAccountManifestAdoptionError as Own,
        };
        matches!(
            self,
            Self::ConcurrentMutation
                | Self::Adoption(SameAccountManifestRefreshError::Durable(
                    Own::PreparedStateChanged | Own::Manifest(Manifest::PreparedStateChanged)
                ))
                | Self::ContactAdoption(AcceptedContactManifestRefreshError::Durable(
                    Contact::AccountViewUnavailable
                        | Contact::PreparedStateChanged
                        | Contact::Manifest(Manifest::PreparedStateChanged)
                ))
        )
    }
}

#[cfg(test)]
#[path = "network/grant_publication_tests.rs"]
mod grant_publication_tests;

#[cfg(test)]
mod tests {
    use super::*;

    struct RequesterFixture {
        app: Arc<HubApp>,
        _directory: tempfile::TempDir,
        device: DeviceKeyBundle,
        revoked: DeviceKeyBundle,
        root: hub_crypto::RootSigningKey,
        request: ManifestRefreshRequest,
        closure: hub_viewbase::ValidatedGovernanceClosure,
        card: HubCard,
    }

    impl RequesterFixture {
        fn new() -> Self {
            Self::with_cached_new_authority(true)
        }

        fn with_cached_new_authority(cached_new: bool) -> Self {
            use hub_core::{
                governance::GovernanceRefs,
                manifest::{
                    GovernanceProofOperations, ManifestGovernanceProof, ManifestProofBytes,
                },
            };
            let directory = tempfile::tempdir().unwrap();
            let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
            let password = hub_crypto::VaultPassword::new("requester-proof-fixture");
            app.create_account(crate::InitialVaultProtector::Password(&password))
                .unwrap();
            let root = hub_crypto::AccountMnemonic::generate(&mut hub_crypto::OsEntropy)
                .unwrap()
                .derive_root_signing_key()
                .unwrap();
            let revoked = DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap();
            let device = DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap();
            let old_endpoint = IrohEndpointId::from_bytes(
                *iroh::SecretKey::from_bytes(&[171; 32]).public().as_bytes(),
            );
            let endpoint = IrohEndpointId::from_bytes(
                *iroh::SecretKey::from_bytes(&[172; 32]).public().as_bytes(),
            );
            let old = root
                .authorize_device(
                    &revoked,
                    old_endpoint,
                    GovernanceRefs::new(Vec::new()).unwrap(),
                    0,
                )
                .unwrap();
            let revoke = root
                .revoke_device(
                    revoked.device_id(),
                    revoked.generation(),
                    0,
                    None,
                    GovernanceRefs::new(vec![old.unsigned.governance_op_id]).unwrap(),
                    1,
                )
                .unwrap();
            let new = root
                .authorize_device(
                    &device,
                    endpoint,
                    GovernanceRefs::new(vec![revoke.unsigned.governance_op_id]).unwrap(),
                    2,
                )
                .unwrap();
            let closure = hub_viewbase::ValidatedGovernanceClosure::validate(
                root.account_id(),
                vec![old.clone(), revoke, new],
            )
            .unwrap();
            let proof = ManifestGovernanceProof {
                ext: Default::default(),
                version: WireVersion::new(),
                manifest: hub_core::codec::CanonicalBytes::from_value(
                    &(closure.manifest().clone()),
                )
                .expect("canonical manifest fixture"),
                governance_operations: GovernanceProofOperations::new(
                    closure.operations().to_vec(),
                )
                .unwrap(),
                checkpoint: None,
            };
            let card = device
                .sign_hub_card(HubCardUnsigned {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    account_id: root.account_id(),
                    rotation_epoch: 1,
                    signer_device_id: device.device_id(),
                    signer_device_generation: device.generation(),
                    signer_public_key: device.signing_key().public_key(),
                    iroh_endpoint_id: endpoint,
                    route: None,
                    manifest_id: closure.manifest().manifest_id,
                    manifest_generation: closure.manifest().id_body.generation,
                    inline_manifest_proof: Some(
                        ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap(),
                    ),
                })
                .unwrap();
            let local = app.store().local_identity().unwrap().unwrap().account_id();
            app.store()
                .peer_governance()
                .merge_verified_closure(local, root.account_id(), &[old])
                .unwrap();
            let (cached_card, cached_closure) = if cached_new {
                (card.clone(), closure.clone())
            } else {
                let snapshot = app
                    .store()
                    .peer_governance()
                    .snapshot(local, root.account_id())
                    .unwrap()
                    .unwrap();
                let historical = hub_viewbase::ValidatedGovernanceClosure::validate(
                    root.account_id(),
                    snapshot.operations,
                )
                .unwrap();
                let historical_proof = ManifestGovernanceProof {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    manifest: hub_core::codec::CanonicalBytes::from_value(
                        &(historical.manifest().clone()),
                    )
                    .expect("canonical manifest fixture"),
                    governance_operations: GovernanceProofOperations::new(
                        historical.operations().to_vec(),
                    )
                    .unwrap(),
                    checkpoint: None,
                };
                let mut historical_card = card.unsigned.clone();
                historical_card.signer_device_id = revoked.device_id();
                historical_card.signer_device_generation = revoked.generation();
                historical_card.signer_public_key = revoked.signing_key().public_key();
                historical_card.iroh_endpoint_id = old_endpoint;
                historical_card.manifest_id = historical.manifest().manifest_id;
                historical_card.manifest_generation = historical.manifest().id_body.generation;
                historical_card.inline_manifest_proof = Some(
                    ManifestProofBytes::new(encode_canonical_body(&historical_proof).unwrap())
                        .unwrap(),
                );
                (revoked.sign_hub_card(historical_card).unwrap(), historical)
            };
            let mut catalog = ManifestCatalog::new();
            catalog
                .validate_and_insert(cached_closure.manifest(), cached_closure.operations())
                .unwrap();
            let verified = hub_crypto::verify_hub_card(
                &cached_card,
                &hub_crypto::TestValidatedManifest(cached_closure.manifest()),
            )
            .unwrap();
            app.store()
                .hub_cards()
                .put(
                    &catalog
                        .validated_manifest(cached_closure.manifest().manifest_id)
                        .unwrap(),
                    &verified,
                )
                .unwrap();
            let request = device
                .sign_manifest_refresh_request(
                    hub_core::manifest_refresh::ManifestRefreshRequestUnsigned {
                        ext: Default::default(),
                        version: WireVersion::new(),
                        requester_account: root.account_id(),
                        requester_device_id: device.device_id(),
                        requester_device_generation: device.generation(),
                        requester_manifest_id: closure.manifest().manifest_id,
                        initiator_endpoint_id: endpoint,
                        responder_account: local,
                        responder_device_id: device.device_id(),
                        responder_device_generation: device.generation(),
                        responder_endpoint_id: old_endpoint,
                        request_nonce: hub_core::wire::ManifestRefreshRequestNonce::from_bytes(
                            [175; 32],
                        ),
                        limit: 512,
                    },
                )
                .unwrap();
            Self {
                app,
                _directory: directory,
                device,
                revoked,
                root,
                request,
                closure,
                card,
            }
        }

        fn ingress(&self) -> ManifestRefreshIngress {
            ManifestRefreshIngress::new(
                Arc::clone(&self.app),
                Arc::new(DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap()),
                ManifestRefreshRoute::new(1),
            )
        }

        fn assert_old_governance_kept(&self) {
            let peer = self
                .app
                .store()
                .peer_governance()
                .snapshot(
                    self.request.unsigned.responder_account,
                    self.request.unsigned.requester_account,
                )
                .unwrap()
                .unwrap();
            assert_eq!(peer.operations.len(), 1);
            assert!(!peer.frontier.refresh_required);
        }
    }

    #[test]
    fn cached_requester_authority_rejects_wrong_endpoint_and_signature_before_mutation() {
        let fixture = RequesterFixture::new();
        let mut unsigned = fixture.request.unsigned.clone();
        unsigned.initiator_endpoint_id = IrohEndpointId::from_bytes(
            *iroh::SecretKey::from_bytes(&[179; 32]).public().as_bytes(),
        );
        let wrong_endpoint = fixture
            .device
            .sign_manifest_refresh_request(unsigned)
            .unwrap();
        assert!(matches!(
            fixture
                .ingress()
                .catch_up_cached_requester_authority(&wrong_endpoint),
            Err(ManifestRefreshNetworkError::Unauthorized)
        ));
        let mut wrong_signature = fixture.request.clone();
        let mut signature = wrong_signature.requester_signature.into_bytes();
        signature[0] ^= 1;
        wrong_signature.requester_signature =
            hub_core::wire::Ed25519Signature::from_bytes(signature);
        assert!(matches!(
            fixture
                .ingress()
                .catch_up_cached_requester_authority(&wrong_signature),
            Err(ManifestRefreshNetworkError::Crypto(
                hub_crypto::CryptoError::InvalidSignature
            ))
        ));
        fixture.assert_old_governance_kept();
    }

    #[test]
    fn cached_requester_authority_never_reauthorizes_a_revoked_device() {
        let fixture = RequesterFixture::new();
        let mut unsigned = fixture.request.unsigned.clone();
        unsigned.requester_device_id = fixture.revoked.device_id();
        unsigned.requester_device_generation = fixture.revoked.generation();
        let revoked = fixture
            .revoked
            .sign_manifest_refresh_request(unsigned)
            .unwrap();
        assert!(matches!(
            fixture
                .ingress()
                .catch_up_cached_requester_authority(&revoked),
            Err(ManifestRefreshNetworkError::Unauthorized)
        ));
        fixture.assert_old_governance_kept();
    }

    #[test]
    fn a_revoked_requester_cannot_claim_an_old_manifest_to_bypass_current_authority() {
        for cached_new in [true, false] {
            let fixture = RequesterFixture::with_cached_new_authority(cached_new);
            let local = fixture.request.unsigned.responder_account;
            let peer = fixture.request.unsigned.requester_account;
            let old = fixture
                .app
                .store()
                .peer_governance()
                .snapshot(local, peer)
                .unwrap()
                .unwrap();
            let historical =
                hub_viewbase::ValidatedGovernanceClosure::validate(peer, old.operations).unwrap();
            let mut unsigned = fixture.request.unsigned.clone();
            unsigned.requester_device_id = fixture.revoked.device_id();
            unsigned.requester_device_generation = fixture.revoked.generation();
            unsigned.requester_manifest_id = historical.manifest().manifest_id;
            unsigned.initiator_endpoint_id = active_device(
                historical.manifest(),
                fixture.revoked.device_id(),
                fixture.revoked.generation(),
            )
            .unwrap()
            .iroh_endpoint_id;
            unsigned.responder_endpoint_id = IrohEndpointId::from_bytes(
                *iroh::SecretKey::from_bytes(&[181; 32]).public().as_bytes(),
            );
            let request = fixture
                .revoked
                .sign_manifest_refresh_request(unsigned)
                .unwrap();
            if !cached_new {
                fixture
                    .app
                    .store()
                    .peer_governance()
                    .merge_verified_closure(local, peer, fixture.closure.operations())
                    .unwrap();
            }
            let before = fixture
                .app
                .store()
                .peer_governance()
                .snapshot(local, peer)
                .unwrap();
            assert!(matches!(
                fixture
                    .ingress()
                    .catch_up_cached_requester_authority(&request),
                Err(ManifestRefreshNetworkError::RequesterAuthorityUnavailable { .. })
            ));
            assert_eq!(
                fixture
                    .app
                    .store()
                    .peer_governance()
                    .snapshot(local, peer)
                    .unwrap(),
                before
            );
        }
    }

    #[test]
    fn current_active_requester_can_use_a_proven_older_cached_card() {
        let fixture = RequesterFixture::with_cached_new_authority(false);
        let local = fixture.request.unsigned.responder_account;
        let peer = fixture.request.unsigned.requester_account;
        let cached = fixture
            .app
            .store()
            .hub_cards()
            .current(peer)
            .unwrap()
            .unwrap();
        assert_ne!(
            cached.manifest_id(),
            fixture.request.unsigned.requester_manifest_id
        );
        fixture
            .app
            .store()
            .peer_governance()
            .merge_verified_closure(local, peer, fixture.closure.operations())
            .unwrap();
        let before = fixture
            .app
            .store()
            .peer_governance()
            .snapshot(local, peer)
            .unwrap();
        let (_guard, manifest) = fixture
            .ingress()
            .catch_up_cached_requester_authority(&fixture.request)
            .unwrap();
        assert_eq!(manifest, *fixture.closure.manifest());
        assert_eq!(
            fixture
                .app
                .store()
                .hub_cards()
                .current(peer)
                .unwrap()
                .unwrap()
                .manifest_id(),
            cached.manifest_id()
        );
        assert_eq!(
            fixture
                .app
                .store()
                .peer_governance()
                .snapshot(local, peer)
                .unwrap(),
            before
        );
    }

    #[test]
    fn cached_detached_requester_proof_recovers_the_accepted_account_tuple() {
        let fixture = RequesterFixture::new();
        let mut unsigned = fixture.card.unsigned.clone();
        unsigned.rotation_epoch = 2;
        unsigned.inline_manifest_proof = None;
        let proofless = fixture.device.sign_hub_card(unsigned).unwrap();
        let verified = hub_crypto::verify_hub_card(
            &proofless,
            &hub_crypto::TestValidatedManifest(fixture.closure.manifest()),
        )
        .unwrap();
        fixture
            .app
            .store()
            .hub_cards()
            .put_bootstrap_contact_validated(
                hub_core::ids::AccountId::from_bytes([176; 32]),
                &fixture.closure,
                &verified,
            )
            .unwrap();
        let (_guard, manifest) = fixture
            .ingress()
            .catch_up_cached_requester_authority(&fixture.request)
            .unwrap();
        assert_eq!(manifest, *fixture.closure.manifest());
        let peer = fixture
            .app
            .store()
            .peer_governance()
            .snapshot(
                fixture.request.unsigned.responder_account,
                fixture.request.unsigned.requester_account,
            )
            .unwrap()
            .unwrap();
        assert_eq!(peer.operations.as_slice(), fixture.closure.operations());
        assert!(!peer.frontier.refresh_required);
        assert!(
            fixture
                .app
                .store()
                .account_views()
                .materialize_current_checkpoint(fixture.request.unsigned.responder_account)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn a_new_requester_manifest_without_cached_root_evidence_is_unavailable() {
        let fixture = RequesterFixture::new();
        let root = &fixture.root;
        let extra = DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap();
        let authorization = root
            .authorize_device(
                &extra,
                IrohEndpointId::from_bytes(
                    *iroh::SecretKey::from_bytes(&[180; 32]).public().as_bytes(),
                ),
                hub_core::governance::GovernanceRefs::new(
                    fixture
                        .closure
                        .manifest()
                        .id_body
                        .governance_heads
                        .as_slice()
                        .to_vec(),
                )
                .unwrap(),
                3,
            )
            .unwrap();
        let mut operations = fixture.closure.operations().to_vec();
        operations.push(authorization);
        // This valid newer proof is never written to a manifest, HubCard,
        // bootstrap, room authority or another peer-governance tuple.
        let absent =
            hub_viewbase::ValidatedGovernanceClosure::validate(root.account_id(), operations)
                .unwrap();
        let mut unsigned = fixture.request.unsigned.clone();
        unsigned.requester_manifest_id = absent.manifest().manifest_id;
        let request = fixture
            .device
            .sign_manifest_refresh_request(unsigned)
            .unwrap();
        assert!(
            fixture
                .app
                .store()
                .manifests()
                .get_trusted(root.account_id(), absent.manifest().manifest_id)
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            fixture
                .ingress()
                .catch_up_cached_requester_authority(&request),
            Err(ManifestRefreshNetworkError::RequesterAuthorityUnavailable { .. })
        ));
        fixture.assert_old_governance_kept();
    }

    /// AP-2: an unverified same-account request naming an unknown manifest -- signed by a
    /// device the current manifest does not hold, or forged -- wakes account sync at most once
    /// a minute; one signed by a current device from its endpoint is a sibling ahead and wakes
    /// every time; one from another endpoint than it names wakes nothing.
    #[tokio::test]
    async fn only_a_verified_sibling_wakes_account_sync_at_once() {
        use hub_core::{manifest_refresh::ManifestRefreshRequestUnsigned, wire::WireVersion};
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let password = hub_crypto::VaultPassword::new("ap2-wake");
        app.create_account(crate::InitialVaultProtector::Password(&password))
            .unwrap();
        let identity = app.store().local_identity().unwrap().unwrap();
        let account = identity.account_id();
        let endpoint = identity.iroh_endpoint_id();
        let unlocked = app.unlock_local_device_password(&password, 1_000).unwrap();
        let sibling = unlocked.signing_device();
        let stranger = DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap();
        let ingress = ManifestRefreshIngress::new(
            Arc::clone(&app),
            Arc::new(DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap()),
            ManifestRefreshRoute::new(1),
        );
        let request = |signer: &DeviceKeyBundle, nonce: u8| {
            signer
                .sign_manifest_refresh_request(ManifestRefreshRequestUnsigned {
                    ext: Default::default(),
                    version: WireVersion::new(),
                    requester_account: account,
                    requester_device_id: signer.device_id(),
                    requester_device_generation: signer.generation(),
                    requester_manifest_id: hub_core::ids::ManifestId::from_bytes([77; 32]),
                    initiator_endpoint_id: endpoint,
                    responder_account: account,
                    responder_device_id: hub_core::ids::DeviceId::from_bytes([6; 32]),
                    responder_device_generation: 1,
                    responder_endpoint_id: IrohEndpointId::from_bytes([6; 32]),
                    request_nonce: hub_core::wire::ManifestRefreshRequestNonce::from_bytes(
                        [nonce; 32],
                    ),
                    limit: 1,
                })
                .unwrap()
        };
        let wakes = app.subscribe_account_sync_wakes();
        let peer = AuthenticatedTransportPeer::from_endpoint_id(endpoint);

        ingress.wake_if_sibling_ahead(
            AuthenticatedTransportPeer::from_endpoint_id(IrohEndpointId::from_bytes([5; 32])),
            &request(sibling, 1),
        );
        assert_eq!(
            *wakes.borrow(),
            0,
            "another endpoint than named wakes nothing"
        );

        let mut forged = request(sibling, 3);
        forged.requester_signature = hub_core::wire::Ed25519Signature::from_bytes([9; 64]);
        for unverified in [request(&stranger, 2), forged, request(&stranger, 4)] {
            ingress.wake_if_sibling_ahead(peer, &unverified);
        }
        assert_eq!(*wakes.borrow(), 1, "unverified requests wake once a minute");

        for nonce in [5, 6] {
            ingress.wake_if_sibling_ahead(peer, &request(sibling, nonce));
        }
        assert_eq!(
            *wakes.borrow(),
            3,
            "a verified sibling ahead wakes every time"
        );
    }

    fn two_apps() -> (Arc<HubApp>, Arc<HubApp>, [tempfile::TempDir; 2]) {
        let directories = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let first = Arc::new(HubApp::open(Some(directories[0].path())).unwrap());
        let second = Arc::new(HubApp::open(Some(directories[1].path())).unwrap());
        (first, second, directories)
    }

    #[test]
    fn one_authenticated_peer_cannot_queue_duplicate_refresh_work() {
        let (app, other_app, _directories) = two_apps();
        let endpoint_id = IrohEndpointId::from_bytes([249; 32]);
        let first = ManifestRefreshPeerGuard::acquire(&app, endpoint_id).unwrap();
        assert!(ManifestRefreshPeerGuard::acquire(&app, endpoint_id).is_err());
        // Another app of the process answers the same peer on its own.
        let other = ManifestRefreshPeerGuard::acquire(&other_app, endpoint_id).unwrap();
        drop((first, other));
        assert!(ManifestRefreshPeerGuard::acquire(&app, endpoint_id).is_ok());
    }

    #[test]
    fn one_account_cannot_fill_workers_through_multiple_endpoints() {
        let (app, other_app, _directories) = two_apps();
        let account_id = hub_core::ids::AccountId::from_bytes([248; 32]);
        let first = ManifestRefreshAccountGuard::acquire(&app, account_id).unwrap();
        assert!(ManifestRefreshAccountGuard::acquire(&app, account_id).is_err());
        // Two devices of one account in one process never refuse each other.
        let other = ManifestRefreshAccountGuard::acquire(&other_app, account_id).unwrap();
        drop((first, other));
        assert!(ManifestRefreshAccountGuard::acquire(&app, account_id).is_ok());
    }
}
