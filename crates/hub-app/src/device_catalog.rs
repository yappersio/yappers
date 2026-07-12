use std::sync::Arc;

use hub_core::{
    bounded::BoundedVec,
    device_catalog_v2::{
        CatalogIdBodyV2, CatalogPageUnsignedV2, CatalogPageV2, CatalogRequestUnsignedV2,
        CatalogRequestV2, PeerGovernanceSummariesV2, PeerGovernanceSummaryV2, derive_catalog_id,
    },
    ids::{AccountId, DeviceId, IrohEndpointId},
    manifest::ManifestProofBytesV1,
    wire::{CatalogRequestNonceV2, WireVersionV2},
};
use hub_crypto::{
    DeviceKeyBundle, EntropySource, verify_catalog_page_signature, verify_catalog_request_signature,
};
use hub_net::{
    AuthenticatedTransportPeer, DeviceCatalogClientV2, DeviceCatalogServiceError,
    DeviceCatalogServiceV2, IrohEndpoint, IrohEndpointAddr,
};

use crate::{HubApp, friend_ingress::validate_manifest_proof};

pub struct DeviceCatalogIngressV2 {
    app: Arc<HubApp>,
    local_device: Arc<DeviceKeyBundle>,
    local_manifest: hub_core::manifest::DeviceManifestV1,
}

impl DeviceCatalogIngressV2 {
    pub fn new(
        app: Arc<HubApp>,
        local_device: Arc<DeviceKeyBundle>,
        local_manifest_proof: ManifestProofBytesV1,
    ) -> Result<Self, DeviceCatalogError> {
        let local = validate_manifest_proof(&local_manifest_proof)?;
        require_device(&local.manifest, &local_device)?;
        Ok(Self {
            app,
            local_device,
            local_manifest: local.manifest,
        })
    }

    fn pages(
        &self,
        peer: AuthenticatedTransportPeer,
        request: &CatalogRequestV2,
    ) -> Result<Vec<CatalogPageV2>, DeviceCatalogError> {
        let unsigned = &request.unsigned;
        let (current_manifest, summaries) =
            current_manifest_and_summaries(&self.app, unsigned.account_id)?;
        if current_manifest.manifest_id != self.local_manifest.manifest_id
            || unsigned.account_id != current_manifest.id_body.account_id
            || unsigned.requester_manifest_id != current_manifest.manifest_id
            || unsigned.initiator_endpoint_id != peer.endpoint_id()
        {
            return Err(DeviceCatalogError::Unauthorized);
        }
        let requester = active_device(
            &current_manifest,
            unsigned.requester_device_id,
            unsigned.requester_device_generation,
        )?;
        let responder = active_device(
            &current_manifest,
            self.local_device.device_id(),
            self.local_device.generation(),
        )?;
        if requester.transport_binding.unsigned.iroh_endpoint_id != unsigned.initiator_endpoint_id
            || responder.transport_binding.unsigned.iroh_endpoint_id
                != unsigned.responder_endpoint_id
        {
            return Err(DeviceCatalogError::Unauthorized);
        }
        verify_catalog_request_signature(requester.signing_public_key, request)?;
        let descriptors = self
            .app
            .store()
            .documents()
            .catalog_descriptors(unsigned.account_id)?;
        let catalog_body = CatalogIdBodyV2 {
            version: WireVersionV2::new(),
            account_id: unsigned.account_id,
            descriptors: BoundedVec::new(descriptors.clone())?,
            peer_governance_summaries: summaries.clone(),
        };
        let catalog_id = derive_catalog_id(&catalog_body)?;
        let limit = usize::from(unsigned.limit);
        let page_count = descriptors.len().div_ceil(limit).max(1);
        let mut pages = Vec::with_capacity(page_count);
        for page_index in 0..page_count {
            let start = page_index * limit;
            let end = (start + limit).min(descriptors.len());
            let selected = descriptors[start..end].to_vec();
            let complete = page_index + 1 == page_count;
            let next_cursor = (!complete)
                .then(|| {
                    selected
                        .last()
                        .expect("nonfinal page is nonempty")
                        .derive_document_id()
                })
                .transpose()?;
            pages.push(self.local_device.sign_catalog_page(CatalogPageUnsignedV2 {
                version: WireVersionV2::new(),
                request_id: request.request_id,
                request_nonce: unsigned.request_nonce,
                account_id: unsigned.account_id,
                responder_device_id: self.local_device.device_id(),
                responder_device_generation: self.local_device.generation(),
                responder_manifest_id: current_manifest.manifest_id,
                initiator_endpoint_id: unsigned.initiator_endpoint_id,
                responder_endpoint_id: unsigned.responder_endpoint_id,
                catalog_id,
                page_index:
                    u32::try_from(page_index).map_err(|_| DeviceCatalogError::InvalidPagination)?,
                descriptors: BoundedVec::new(selected)?,
                peer_governance_summaries: if page_index == 0 {
                    summaries.clone()
                } else {
                    BoundedVec::new(Vec::new())?
                },
                next_cursor,
                complete,
            })?);
        }
        Ok(pages)
    }
}

impl std::fmt::Debug for DeviceCatalogIngressV2 {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DeviceCatalogIngressV2")
            .field("account_id", &self.local_manifest.id_body.account_id)
            .field("device_id", &self.local_device.device_id())
            .finish_non_exhaustive()
    }
}

impl DeviceCatalogServiceV2 for DeviceCatalogIngressV2 {
    async fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        request: CatalogRequestV2,
    ) -> Result<Vec<CatalogPageV2>, DeviceCatalogServiceError> {
        self.pages(peer, &request)
            .map_err(|_| DeviceCatalogServiceError::Rejected)
    }
}

pub struct DeviceCatalogUseCases<'app> {
    app: &'app HubApp,
    client: DeviceCatalogClientV2,
}

impl<'app> DeviceCatalogUseCases<'app> {
    pub(crate) fn new(app: &'app HubApp) -> Self {
        Self {
            app,
            client: DeviceCatalogClientV2::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn fetch<E: EntropySource>(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        local_device: &DeviceKeyBundle,
        local_manifest_proof: &ManifestProofBytesV1,
        responder_device_id: DeviceId,
        responder_device_generation: u32,
        entropy: &mut E,
    ) -> Result<FetchedDeviceCatalog, DeviceCatalogError> {
        let local = validate_manifest_proof(local_manifest_proof)?;
        let (current_manifest, summaries) =
            current_manifest_and_summaries(self.app, local.manifest.id_body.account_id)?;
        if current_manifest.manifest_id != local.manifest.manifest_id {
            return Err(DeviceCatalogError::Unauthorized);
        }
        require_device(&current_manifest, local_device)?;
        let requester = active_device(
            &current_manifest,
            local_device.device_id(),
            local_device.generation(),
        )?;
        let responder = active_device(
            &current_manifest,
            responder_device_id,
            responder_device_generation,
        )?;
        let destination_id = IrohEndpointId::from_bytes(*destination.id.as_bytes());
        if responder.transport_binding.unsigned.iroh_endpoint_id != destination_id {
            return Err(DeviceCatalogError::Unauthorized);
        }
        let mut nonce = [0_u8; 32];
        entropy.fill(&mut nonce)?;
        let request = local_device.sign_catalog_request(CatalogRequestUnsignedV2 {
            version: WireVersionV2::new(),
            account_id: current_manifest.id_body.account_id,
            requester_device_id: local_device.device_id(),
            requester_device_generation: local_device.generation(),
            requester_manifest_id: current_manifest.manifest_id,
            initiator_endpoint_id: requester.transport_binding.unsigned.iroh_endpoint_id,
            responder_endpoint_id: destination_id,
            request_nonce: CatalogRequestNonceV2::from_bytes(nonce),
            peer_governance_summaries: summaries,
            limit: 256,
        })?;
        let pages = self.client.fetch(endpoint, destination, &request).await?;
        let mut descriptors = Vec::new();
        let mut response_summaries = None;
        for page in &pages {
            if page.unsigned.responder_device_id != responder_device_id
                || page.unsigned.responder_device_generation != responder_device_generation
                || page.unsigned.responder_manifest_id != current_manifest.manifest_id
            {
                return Err(DeviceCatalogError::Unauthorized);
            }
            verify_catalog_page_signature(responder.signing_public_key, page)?;
            if page.unsigned.page_index == 0 {
                response_summaries = Some(page.unsigned.peer_governance_summaries.clone());
            }
            descriptors.extend(page.unsigned.descriptors.as_slice().iter().cloned());
        }
        let response_summaries = response_summaries.ok_or(DeviceCatalogError::InvalidPagination)?;
        let refresh_requirements = plan_refreshes(
            request.unsigned.peer_governance_summaries.as_slice(),
            response_summaries.as_slice(),
        );
        let catalog_body = CatalogIdBodyV2 {
            version: WireVersionV2::new(),
            account_id: current_manifest.id_body.account_id,
            descriptors: BoundedVec::new(descriptors.clone())?,
            peer_governance_summaries: response_summaries.clone(),
        };
        let catalog_id = derive_catalog_id(&catalog_body)?;
        if pages
            .iter()
            .any(|page| page.unsigned.catalog_id != catalog_id)
        {
            return Err(DeviceCatalogError::InvalidPagination);
        }
        Ok(FetchedDeviceCatalog {
            catalog_id,
            descriptors,
            peer_governance_summaries: response_summaries.into_inner(),
            refresh_requirements,
        })
    }
}

fn current_manifest_and_summaries(
    app: &HubApp,
    account_id: AccountId,
) -> Result<
    (
        hub_core::manifest::DeviceManifestV1,
        PeerGovernanceSummariesV2,
    ),
    DeviceCatalogError,
> {
    let checkpoint = app.rebuild_account_view_v2(account_id)?;
    let summaries = checkpoint
        .frontier
        .peer_governance
        .as_slice()
        .iter()
        .map(|frontier| PeerGovernanceSummaryV2 {
            version: WireVersionV2::new(),
            peer_account: frontier.peer_account,
            evidence_set_hash: frontier.evidence_set_hash,
            record_count: frontier.record_count,
            canonical_bytes: frontier.canonical_bytes,
        })
        .collect::<Vec<_>>();
    Ok((
        checkpoint.snapshot.id_body.manifest,
        BoundedVec::new(summaries)?,
    ))
}

fn require_device(
    manifest: &hub_core::manifest::DeviceManifestV1,
    device: &DeviceKeyBundle,
) -> Result<(), DeviceCatalogError> {
    let entry = active_device(manifest, device.device_id(), device.generation())?;
    if entry.signing_public_key != device.signing_key().public_key()
        || entry.encryption_public_key != device.encryption_key().public_key()
    {
        return Err(DeviceCatalogError::Unauthorized);
    }
    Ok(())
}

fn active_device(
    manifest: &hub_core::manifest::DeviceManifestV1,
    device_id: DeviceId,
    generation: u32,
) -> Result<&hub_core::manifest::ActiveDeviceEntryV1, DeviceCatalogError> {
    manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| entry.device_id == device_id && entry.device_generation == generation)
        .ok_or(DeviceCatalogError::Unauthorized)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchedDeviceCatalog {
    pub catalog_id: hub_core::ids::CatalogIdV2,
    pub descriptors: Vec<hub_core::document_v2::SyncDocumentDescriptorV2>,
    pub peer_governance_summaries: Vec<PeerGovernanceSummaryV2>,
    pub refresh_requirements: Vec<PeerGovernanceRefreshRequirement>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerGovernanceRefreshRequirement {
    pub peer_account: AccountId,
    pub local: Option<PeerGovernanceSummaryV2>,
    pub remote: Option<PeerGovernanceSummaryV2>,
}

fn plan_refreshes(
    local: &[PeerGovernanceSummaryV2],
    remote: &[PeerGovernanceSummaryV2],
) -> Vec<PeerGovernanceRefreshRequirement> {
    let mut peers = local
        .iter()
        .map(|summary| summary.peer_account)
        .chain(remote.iter().map(|summary| summary.peer_account))
        .collect::<Vec<_>>();
    peers.sort_unstable();
    peers.dedup();
    peers
        .into_iter()
        .filter_map(|peer_account| {
            let local = local
                .binary_search_by_key(&peer_account, |summary| summary.peer_account)
                .ok()
                .map(|index| local[index].clone());
            let remote = remote
                .binary_search_by_key(&peer_account, |summary| summary.peer_account)
                .ok()
                .map(|index| remote[index].clone());
            (local != remote).then_some(PeerGovernanceRefreshRequirement {
                peer_account,
                local,
                remote,
            })
        })
        .collect()
}

#[derive(Debug, thiserror::Error)]
pub enum DeviceCatalogError {
    #[error(transparent)]
    FriendIngress(#[from] crate::FriendIngressError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Limit(#[from] hub_core::bounded::LimitError),
    #[error(transparent)]
    Shape(#[from] hub_core::device_catalog_v2::DeviceCatalogV2ShapeError),
    #[error(transparent)]
    Descriptor(#[from] hub_core::document_v2::DocumentDescriptorV2Error),
    #[error(transparent)]
    Store(#[from] hub_store::DocumentStoreError),
    #[error(transparent)]
    AccountView(#[from] crate::RebuildAccountViewV2Error),
    #[error(transparent)]
    Network(#[from] hub_net::DeviceCatalogClientError),
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
    #[error("device catalog peer is not authorized by the current account manifest")]
    Unauthorized,
    #[error("device catalog pagination or final snapshot is invalid")]
    InvalidPagination,
}

#[cfg(test)]
mod tests {
    use hub_core::ids::PeerGovernanceEvidenceSetHashV1;

    use super::*;

    fn summary(peer: u8, hash: u8) -> PeerGovernanceSummaryV2 {
        PeerGovernanceSummaryV2 {
            version: WireVersionV2::new(),
            peer_account: AccountId::from_bytes([peer; 32]),
            evidence_set_hash: PeerGovernanceEvidenceSetHashV1::from_bytes([hash; 32]),
            record_count: 1,
            canonical_bytes: 100,
        }
    }

    #[test]
    fn unequal_and_one_sided_summaries_require_reciprocal_refresh() {
        let local = [summary(1, 10), summary(2, 20)];
        let remote = [summary(2, 21), summary(3, 30)];
        let plan = plan_refreshes(&local, &remote);
        assert_eq!(
            plan.iter()
                .map(|requirement| requirement.peer_account)
                .collect::<Vec<_>>(),
            vec![
                AccountId::from_bytes([1; 32]),
                AccountId::from_bytes([2; 32]),
                AccountId::from_bytes([3; 32]),
            ]
        );
        assert!(plan[0].remote.is_none());
        assert!(plan[1].local.is_some() && plan[1].remote.is_some());
        assert!(plan[2].local.is_none());
        assert!(plan_refreshes(&local, &local).is_empty());
    }
}
