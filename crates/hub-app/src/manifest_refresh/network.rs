use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, OnceLock},
};

use hub_core::{
    codec::encode_canonical_body,
    governance::RootGovernanceEnvelope,
    hub_card::{HubCard, HubCardUnsigned},
    ids::{DeviceId, GovernanceOpId, IrohEndpointId},
    manifest::{ActiveDeviceEntry, DeviceManifest, DirectAddresses, RelayUrls},
    manifest_refresh::{
        MAX_MANIFEST_REFRESH_SELECTED_BODY_BYTES, ManifestRefreshBody,
        ManifestRefreshClosureIdBody, ManifestRefreshEvidenceEntry,
        ManifestRefreshEvidenceSetHashBody, ManifestRefreshPageEnvelopes,
        ManifestRefreshPageUnsigned, ManifestRefreshRequest, derive_manifest_refresh_closure_id,
        derive_manifest_refresh_envelope_digest, derive_manifest_refresh_evidence_set_hash,
        derive_manifest_refresh_route_hash,
    },
    wire::{FriendSubmissionSecret, WireVersion},
};
use hub_crypto::{DeviceKeyBundle, verify_manifest_refresh_request_signature};
use hub_net::{
    AuthenticatedTransportPeer, ManifestRefreshResponseBuilder, ManifestRefreshService,
    ManifestRefreshServiceError, PreparedManifestRefreshResponse,
};
use hub_viewbase::{ManifestCatalog, validate_complete_governance};

use super::SameAccountManifestRefreshError;
use crate::{HubApp, rebuild::load_governance};

const RESPONSE_PAGE_RECORDS: u16 = 512;
const RESPONSE_PAGE_FIXED_MARGIN_BYTES: usize = 16 * 1024;
const MAX_MANIFEST_REFRESH_BLOCKING_JOBS: usize = 4;

static MANIFEST_REFRESH_BLOCKING_JOBS: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();

mod use_cases;

pub use use_cases::ManifestRefreshUseCases;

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
        if unsigned.requester_account != unsigned.responder_account
            || unsigned.initiator_endpoint_id != peer.endpoint_id()
            || unsigned.responder_device_id != self.local_device.device_id()
            || unsigned.responder_device_generation != self.local_device.generation()
        {
            return Err(ManifestRefreshNetworkError::Unauthorized);
        }

        let historical_manifest = self
            .app
            .store()
            .manifests()
            .get_trusted(unsigned.requester_account, unsigned.requester_manifest_id)?
            .ok_or(ManifestRefreshNetworkError::Unauthorized)?;
        let historical_requester = active_device(
            &historical_manifest,
            unsigned.requester_device_id,
            unsigned.requester_device_generation,
        )?;
        if historical_requester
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
        validate_manifest_lineage(&historical_manifest, &current_manifest, &loaded.operations)?;

        let current_requester = active_device(
            &current_manifest,
            unsigned.requester_device_id,
            unsigned.requester_device_generation,
        )?;
        let responder = active_device(
            &current_manifest,
            self.local_device.device_id(),
            self.local_device.generation(),
        )?;
        if historical_requester.signing_public_key != current_requester.signing_public_key
            || historical_requester.encryption_public_key != current_requester.encryption_public_key
            || current_requester
                .transport_binding
                .unsigned
                .iroh_endpoint_id
                != unsigned.initiator_endpoint_id
            || responder.signing_public_key != self.local_device.signing_key().public_key()
            || responder.encryption_public_key != self.local_device.encryption_key().public_key()
            || responder.transport_binding.unsigned.iroh_endpoint_id
                != unsigned.responder_endpoint_id
        {
            return Err(ManifestRefreshNetworkError::Unauthorized);
        }

        let route_card = self.route_card(&current_manifest, responder)?;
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
        Ok(response)
    }

    fn route_card(
        &self,
        manifest: &DeviceManifest,
        responder: &ActiveDeviceEntry,
    ) -> Result<HubCard, ManifestRefreshNetworkError> {
        Ok(self.local_device.sign_hub_card(HubCardUnsigned {
            version: WireVersion::new(),
            account_id: manifest.id_body.account_id,
            rotation_epoch: self.route.rotation_epoch,
            signer_device_id: self.local_device.device_id(),
            signer_device_generation: self.local_device.generation(),
            signer_public_key: self.local_device.signing_key().public_key(),
            transport_binding: responder.transport_binding.clone(),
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
        let permit = acquire_manifest_refresh_blocking_permit()
            .await
            .map_err(|_| ManifestRefreshServiceError::Rejected)?;
        let ingress = Self {
            app: Arc::clone(&self.app),
            local_device: Arc::clone(&self.local_device),
            route: self.route.clone(),
        };
        tokio::task::spawn_blocking(move || {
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
    Network(#[from] hub_net::ManifestRefreshClientError),
    #[error(transparent)]
    Adoption(#[from] SameAccountManifestRefreshError),
}
