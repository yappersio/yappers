use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, OnceLock},
};

use hub_core::{
    codec::encode_canonical_body,
    governance::RootGovernanceEnvelope,
    hub_card::{HubCard, HubCardUnsigned},
    ids::{DeviceId, GovernanceOpId, IrohEndpointId},
    manifest::{ActiveDeviceEntry, DeviceManifest, DirectAddresses, RelayUrls, TransportBinding},
    manifest_refresh::{
        MAX_MANIFEST_REFRESH_SELECTED_BODY_BYTES, ManifestRefreshBody,
        ManifestRefreshClosureIdBody, ManifestRefreshEvidenceEntry,
        ManifestRefreshEvidenceSetHashBody, ManifestRefreshPageEnvelopes,
        ManifestRefreshPageUnsigned, ManifestRefreshRequest, derive_manifest_refresh_closure_id,
        derive_manifest_refresh_envelope_digest, derive_manifest_refresh_evidence_set_hash,
        derive_manifest_refresh_route_hash,
    },
    view::ContactView,
    wire::{ContactState, FriendSubmissionSecret, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, verify_manifest_refresh_request_signature};
use hub_net::{
    AuthenticatedTransportPeer, ManifestRefreshResponseBuilder, ManifestRefreshService,
    ManifestRefreshServiceError, PreparedHubCardGovernanceBootstrapResponse,
    PreparedManifestRefreshResponse,
};
use hub_store::{TransportBindingCommitToken, TransportBindingSelector};
use hub_viewbase::{ManifestCatalog, validate_complete_governance};

use super::{AcceptedContactManifestRefreshError, SameAccountManifestRefreshError};
use crate::{HubApp, rebuild::load_governance};

const RESPONSE_PAGE_RECORDS: u16 = 512;
const RESPONSE_PAGE_FIXED_MARGIN_BYTES: usize = 16 * 1024;
const MAX_MANIFEST_REFRESH_BLOCKING_JOBS: usize = 4;

static MANIFEST_REFRESH_BLOCKING_JOBS: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();
static MANIFEST_REFRESH_ACTIVE_PEERS: OnceLock<Mutex<BTreeSet<IrohEndpointId>>> = OnceLock::new();
static MANIFEST_REFRESH_ACTIVE_ACCOUNTS: OnceLock<Mutex<BTreeSet<hub_core::ids::AccountId>>> =
    OnceLock::new();

mod public_bootstrap;
mod use_cases;

pub use use_cases::{AcceptedContactDeliveryRefreshReport, ManifestRefreshUseCases};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestRefreshRoute {
    rotation_epoch: u32,
    mailbox_service_endpoint_id: IrohEndpointId,
    mailbox_service_direct_addresses: DirectAddresses,
    mailbox_service_relay_urls: RelayUrls,
    friend_submission_secret: FriendSubmissionSecret,
}

impl ManifestRefreshRoute {
    #[must_use]
    pub const fn new(
        rotation_epoch: u32,
        mailbox_service_endpoint_id: IrohEndpointId,
        mailbox_service_direct_addresses: DirectAddresses,
        mailbox_service_relay_urls: RelayUrls,
        friend_submission_secret: FriendSubmissionSecret,
    ) -> Self {
        Self {
            rotation_epoch,
            mailbox_service_endpoint_id,
            mailbox_service_direct_addresses,
            mailbox_service_relay_urls,
            friend_submission_secret,
        }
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
            self.app
                .store()
                .hub_cards()
                .current(unsigned.requester_account)?
                .ok_or(ManifestRefreshNetworkError::Unauthorized)?
                .manifest()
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
        if !same_account
            && historical_requester
                .transport_binding
                .unsigned
                .iroh_endpoint_id
                != unsigned.initiator_endpoint_id
        {
            return Err(ManifestRefreshNetworkError::Unauthorized);
        }
        verify_manifest_refresh_request_signature(
            historical_requester.signing_public_key,
            request,
        )?;
        let _account_guard = ManifestRefreshAccountGuard::acquire(unsigned.requester_account)?;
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
        let current_manifest = complete.authority_snapshot()?.manifest().clone();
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
            {
                return Err(ManifestRefreshNetworkError::Unauthorized);
            }
        }
        if responder.signing_public_key != self.local_device.signing_key().public_key()
            || responder.encryption_public_key != self.local_device.encryption_key().public_key()
            || (!same_account
                && responder.transport_binding.unsigned.iroh_endpoint_id
                    != unsigned.responder_endpoint_id)
        {
            return Err(ManifestRefreshNetworkError::Unauthorized);
        }

        let same_account_bindings = same_account
            .then(|| {
                let requester_selector = TransportBindingSelector {
                    account_id: unsigned.requester_account,
                    device_id: unsigned.requester_device_id,
                    device_generation: unsigned.requester_device_generation,
                };
                let responder_selector = TransportBindingSelector {
                    account_id: unsigned.responder_account,
                    device_id: unsigned.responder_device_id,
                    device_generation: unsigned.responder_device_generation,
                };
                Ok::<_, ManifestRefreshNetworkError>((
                    selected_binding_with_token(&self.app, requester_selector, peer.endpoint_id())?,
                    selected_binding_with_token(
                        &self.app,
                        responder_selector,
                        unsigned.responder_endpoint_id,
                    )?,
                ))
            })
            .transpose()?;
        let route_card = self.route_card(
            &current_manifest,
            same_account_bindings
                .as_ref()
                .map_or(&responder.transport_binding, |(_, responder)| &responder.0),
        )?;
        let closure = closure_body(&current_manifest, &loaded.operations, &route_card)?;
        let response = paginate_response(
            request,
            &current_manifest,
            &loaded.operations,
            route_card,
            &self.local_device,
            derive_manifest_refresh_closure_id(&closure)?,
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
        if let Some(((_, requester_token), (_, responder_token))) = same_account_bindings {
            recheck_binding_token(&self.app, &requester_token)?;
            recheck_binding_token(&self.app, &responder_token)?;
        }
        Ok(response)
    }

    fn route_card(
        &self,
        manifest: &DeviceManifest,
        responder_binding: &TransportBinding,
    ) -> Result<HubCard, ManifestRefreshNetworkError> {
        Ok(self.local_device.sign_hub_card(HubCardUnsigned {
            version: WireVersion::new(),
            account_id: manifest.id_body.account_id,
            rotation_epoch: self.route.rotation_epoch,
            signer_device_id: self.local_device.device_id(),
            signer_device_generation: self.local_device.generation(),
            signer_public_key: self.local_device.signing_key().public_key(),
            transport_binding: responder_binding.clone(),
            manifest_id: manifest.manifest_id,
            manifest_generation: manifest.id_body.generation,
            inline_manifest_proof: None,
            mailbox_service_endpoint_id: self.route.mailbox_service_endpoint_id,
            mailbox_service_direct_addresses: self.route.mailbox_service_direct_addresses.clone(),
            mailbox_service_relay_urls: self.route.mailbox_service_relay_urls.clone(),
            mailbox_inbox_id: manifest.id_body.mailbox_inbox_id,
            friend_submission_secret: self.route.friend_submission_secret,
        })?)
    }
}

fn selected_binding_with_token(
    app: &HubApp,
    selector: TransportBindingSelector,
    endpoint_id: IrohEndpointId,
) -> Result<(TransportBinding, TransportBindingCommitToken), ManifestRefreshNetworkError> {
    let bindings = app.store().transport_bindings();
    let selected = bindings
        .get(selector)
        .map_err(|_| ManifestRefreshNetworkError::Unauthorized)?
        .ok_or(ManifestRefreshNetworkError::Unauthorized)?;
    bindings
        .selected_with_token(
            selector,
            endpoint_id,
            selected.unsigned.addressing_generation,
        )
        .map_err(|_| ManifestRefreshNetworkError::Unauthorized)
}

fn recheck_binding_token(
    app: &HubApp,
    token: &TransportBindingCommitToken,
) -> Result<(), ManifestRefreshNetworkError> {
    app.store()
        .transport_bindings()
        .recheck_token(token)
        .map(|_| ())
        .map_err(|_| ManifestRefreshNetworkError::ConcurrentMutation)
}

fn require_accepted_contact(
    app: &HubApp,
    local_account: hub_core::ids::AccountId,
    peer_account: hub_core::ids::AccountId,
) -> Result<ContactView, ManifestRefreshNetworkError> {
    let checkpoint = app
        .store()
        .account_views()
        .load_current_checkpoint(local_account)
        .map_err(|_| ManifestRefreshNetworkError::Unavailable)?
        .ok_or(ManifestRefreshNetworkError::Unauthorized)?;
    let contact = checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .binary_search_by_key(&peer_account, |contact| contact.peer_account)
        .ok()
        .map(|index| checkpoint.snapshot.id_body.contacts.as_slice()[index].clone())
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
        let peer_guard = ManifestRefreshPeerGuard::acquire(peer.endpoint_id())
            .map_err(|_| ManifestRefreshServiceError::Rejected)?;
        let permit = try_acquire_manifest_refresh_blocking_permit()
            .map_err(|_| ManifestRefreshServiceError::Rejected)?;
        let ingress = Self {
            app: Arc::clone(&self.app),
            local_device: Arc::clone(&self.local_device),
            route: self.route.clone(),
        };
        tokio::task::spawn_blocking(move || {
            let _peer_guard = peer_guard;
            let _permit = permit;
            ingress.prepare(peer, &request)
        })
        .await
        .map_err(|_| ManifestRefreshServiceError::Rejected)?
        .map_err(|error| match error {
            ManifestRefreshNetworkError::Service(source) => source,
            _ => ManifestRefreshServiceError::Rejected,
        })
    }

    async fn handle_public_hub_card_governance_bootstrap(
        &self,
        peer: AuthenticatedTransportPeer,
        request: hub_core::hub_card_governance_bootstrap::HubCardGovernanceBootstrapRequest,
    ) -> Result<PreparedHubCardGovernanceBootstrapResponse, ManifestRefreshServiceError> {
        let peer_guard = ManifestRefreshPeerGuard::acquire(peer.endpoint_id())
            .map_err(|_| ManifestRefreshServiceError::Rejected)?;
        let permit = try_acquire_manifest_refresh_blocking_permit()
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
    endpoint_id: IrohEndpointId,
}

impl ManifestRefreshPeerGuard {
    fn acquire(endpoint_id: IrohEndpointId) -> Result<Self, ManifestRefreshNetworkError> {
        let mut active = MANIFEST_REFRESH_ACTIVE_PEERS
            .get_or_init(|| Mutex::new(BTreeSet::new()))
            .lock()
            .map_err(|_| ManifestRefreshNetworkError::Unavailable)?;
        if !active.insert(endpoint_id) {
            return Err(ManifestRefreshNetworkError::Unavailable);
        }
        Ok(Self { endpoint_id })
    }
}

impl Drop for ManifestRefreshPeerGuard {
    fn drop(&mut self) {
        if let Ok(mut active) = MANIFEST_REFRESH_ACTIVE_PEERS
            .get_or_init(|| Mutex::new(BTreeSet::new()))
            .lock()
        {
            active.remove(&self.endpoint_id);
        }
    }
}

struct ManifestRefreshAccountGuard {
    account_id: hub_core::ids::AccountId,
}

impl ManifestRefreshAccountGuard {
    fn acquire(account_id: hub_core::ids::AccountId) -> Result<Self, ManifestRefreshNetworkError> {
        let mut active = MANIFEST_REFRESH_ACTIVE_ACCOUNTS
            .get_or_init(|| Mutex::new(BTreeSet::new()))
            .lock()
            .map_err(|_| ManifestRefreshNetworkError::Unavailable)?;
        if !active.insert(account_id) {
            return Err(ManifestRefreshNetworkError::Unavailable);
        }
        Ok(Self { account_id })
    }
}

impl Drop for ManifestRefreshAccountGuard {
    fn drop(&mut self) {
        if let Ok(mut active) = MANIFEST_REFRESH_ACTIVE_ACCOUNTS
            .get_or_init(|| Mutex::new(BTreeSet::new()))
            .lock()
        {
            active.remove(&self.account_id);
        }
    }
}

async fn acquire_manifest_refresh_blocking_permit()
-> Result<tokio::sync::OwnedSemaphorePermit, ManifestRefreshNetworkError> {
    Arc::clone(MANIFEST_REFRESH_BLOCKING_JOBS.get_or_init(|| {
        Arc::new(tokio::sync::Semaphore::new(
            MAX_MANIFEST_REFRESH_BLOCKING_JOBS,
        ))
    }))
    .acquire_owned()
    .await
    .map_err(|_| ManifestRefreshNetworkError::Unavailable)
}

fn try_acquire_manifest_refresh_blocking_permit()
-> Result<tokio::sync::OwnedSemaphorePermit, ManifestRefreshNetworkError> {
    Arc::clone(MANIFEST_REFRESH_BLOCKING_JOBS.get_or_init(|| {
        Arc::new(tokio::sync::Semaphore::new(
            MAX_MANIFEST_REFRESH_BLOCKING_JOBS,
        ))
    }))
    .try_acquire_owned()
    .map_err(|_| ManifestRefreshNetworkError::Unavailable)
}

fn validate_manifest_lineage(
    historical: &DeviceManifest,
    current: &DeviceManifest,
    operations: &[RootGovernanceEnvelope],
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
    operations: &[RootGovernanceEnvelope],
    heads: &[GovernanceOpId],
) -> Result<Vec<RootGovernanceEnvelope>, ManifestRefreshNetworkError> {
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
        for parent in operation.unsigned.id_body.parents.as_slice() {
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
    operations: &[RootGovernanceEnvelope],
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
    operations: &[RootGovernanceEnvelope],
    route_card: HubCard,
    local_device: &DeviceKeyBundle,
    closure_id: hub_core::ids::ManifestRefreshClosureId,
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
    #[error("manifest-refresh peer is not authorized by the requested and current manifests")]
    Unauthorized,
    #[error("manifest-refresh governance or route evidence is unavailable")]
    Unavailable,
    #[error("manifest-refresh governance changed while preparing the response")]
    ConcurrentMutation,
    #[error("manifest-refresh pagination is invalid")]
    InvalidPagination,
    #[error(transparent)]
    Rebuild(#[from] crate::AccountRebuildError),
    #[error(transparent)]
    GovernanceStore(#[from] hub_store::GovernanceStoreError),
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
    AccountView(#[from] hub_store::AccountViewCheckpointStoreError),
    #[error("friend packet refresh failed: {0}")]
    FriendPacket(Box<crate::FriendPacketAuthoringError>),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_authenticated_peer_cannot_queue_duplicate_refresh_work() {
        let endpoint_id = IrohEndpointId::from_bytes([249; 32]);
        let first = ManifestRefreshPeerGuard::acquire(endpoint_id).unwrap();
        assert!(ManifestRefreshPeerGuard::acquire(endpoint_id).is_err());
        drop(first);
        assert!(ManifestRefreshPeerGuard::acquire(endpoint_id).is_ok());
    }

    #[test]
    fn one_account_cannot_fill_workers_through_multiple_endpoints() {
        let account_id = hub_core::ids::AccountId::from_bytes([248; 32]);
        let first = ManifestRefreshAccountGuard::acquire(account_id).unwrap();
        assert!(ManifestRefreshAccountGuard::acquire(account_id).is_err());
        drop(first);
        assert!(ManifestRefreshAccountGuard::acquire(account_id).is_ok());
    }
}
