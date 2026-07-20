use std::sync::Arc;

use hub_core::{
    bounded::BoundedVec,
    codec::encode_canonical_body,
    device_catalog::{
        CatalogEntry, CatalogIdBody, CatalogManifestRef, CatalogPage, CatalogPageUnsigned,
        CatalogRequest, CatalogRequestUnsigned, PeerGovernanceSummaries, PeerGovernanceSummary,
        derive_catalog_hub_card_ref, derive_catalog_id,
    },
    device_sync::SyncHeads,
    document::SyncDocumentDescriptor,
    hub_card::HubCard,
    ids::{AccountId, DeviceId, IrohEndpointId, ManifestId},
    manifest::ManifestProofBytes,
    wire::{CatalogRequestNonce, WireVersion},
};
use hub_crypto::{
    DeviceKeyBundle, EntropySource, verify_catalog_page_signature, verify_catalog_request_signature,
};
use hub_net::{
    AuthenticatedTransportPeer, DeviceCatalogClient, DeviceCatalogService,
    DeviceCatalogServiceError, IrohEndpoint, IrohEndpointAddr,
};
use hub_store::{PairingCatchUpEvidence, TransportBindingSelector};
use hub_viewbase::{ManifestCatalog, validate_complete_governance};

use crate::{HubApp, friend_ingress::validate_manifest_proof, sync::AccountDocumentDescriptor};

pub struct DeviceCatalogIngress {
    app: Arc<HubApp>,
    local_device: Arc<DeviceKeyBundle>,
    local_manifest: hub_core::manifest::DeviceManifest,
}

impl DeviceCatalogIngress {
    pub fn new(
        app: Arc<HubApp>,
        local_device: Arc<DeviceKeyBundle>,
        local_manifest_proof: ManifestProofBytes,
    ) -> Result<Self, DeviceCatalogError> {
        let local = validate_manifest_proof(&local_manifest_proof)?;
        require_device(&local.manifest, &local_device)?;
        Ok(Self {
            app,
            local_device,
            local_manifest: local.manifest,
        })
    }

    pub fn new_with_manifest(
        app: Arc<HubApp>,
        local_device: Arc<DeviceKeyBundle>,
        local_manifest: hub_core::manifest::DeviceManifest,
    ) -> Result<Self, DeviceCatalogError> {
        require_device(&local_manifest, &local_device)?;
        Ok(Self {
            app,
            local_device,
            local_manifest,
        })
    }

    fn pages(
        &self,
        peer: AuthenticatedTransportPeer,
        request: &CatalogRequest,
    ) -> Result<Vec<CatalogPage>, DeviceCatalogError> {
        let unsigned = &request.unsigned;
        let before = self
            .app
            .store()
            .governance()
            .persisted_frontier_token(unsigned.account_id)?;
        let (current_manifest, summaries, accepted_contacts) =
            current_manifest_summaries_and_contacts(&self.app, unsigned.account_id)?;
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
        let mut entries = self
            .app
            .store()
            .documents()
            .catalog_entries(unsigned.account_id)?
            .into_iter()
            .map(|entry| {
                Ok(CatalogEntry {
                    version: WireVersion::new(),
                    document_id: entry.document_id,
                    descriptor: entry.descriptor,
                    heads: SyncHeads::new(entry.heads)?,
                })
            })
            .collect::<Result<Vec<_>, DeviceCatalogError>>()?;
        if !entries.iter().any(|entry| {
            entry.descriptor.account.as_ref().is_some_and(|body| {
                body.document_kind == hub_core::wire::DocumentKind::ACCOUNT_CORE
            })
        }) {
            let core = AccountDocumentDescriptor::account_core(unsigned.account_id)
                .map_err(|_| DeviceCatalogError::InvalidAccountCore)?;
            entries.push(CatalogEntry {
                version: WireVersion::new(),
                document_id: core.document_id,
                descriptor: SyncDocumentDescriptor::account(core.body),
                heads: SyncHeads::new(Vec::new())?,
            });
            entries.sort_by_key(|entry| entry.document_id);
        }
        let historical_manifests = load_historical_manifests(
            &self.app,
            unsigned.account_id,
            current_manifest.manifest_id,
            summaries.as_slice(),
        )?;
        let hub_cards = load_peer_hub_cards(&self.app, summaries.as_slice(), &accepted_contacts)?;
        let catalog_body = CatalogIdBody {
            version: WireVersion::new(),
            account_id: unsigned.account_id,
            entries: BoundedVec::new(entries.clone())?,
            manifest_refs: BoundedVec::new(
                historical_manifests
                    .iter()
                    .map(|manifest| CatalogManifestRef {
                        account_id: manifest.id_body.account_id,
                        manifest_id: manifest.manifest_id,
                    })
                    .collect(),
            )?,
            hub_card_refs: BoundedVec::new(
                hub_cards
                    .iter()
                    .map(derive_catalog_hub_card_ref)
                    .collect::<Result<Vec<_>, _>>()?,
            )?,
            peer_governance_summaries: summaries.clone(),
        };
        let catalog_id = derive_catalog_id(&catalog_body)?;
        let pages = build_catalog_pages(
            request,
            &entries,
            &historical_manifests,
            &hub_cards,
            &summaries,
            catalog_id,
            current_manifest.manifest_id,
            &self.local_device,
        )?;
        ensure_governance_frontier(&self.app, unsigned.account_id, &before)?;
        Ok(pages)
    }
}

fn load_peer_hub_cards(
    app: &HubApp,
    summaries: &[PeerGovernanceSummary],
    accepted_contacts: &std::collections::BTreeSet<AccountId>,
) -> Result<Vec<HubCard>, DeviceCatalogError> {
    let mut cards = Vec::new();
    let mut canonical_bytes = 0_usize;
    for summary in summaries {
        if !accepted_contacts.contains(&summary.peer_account) {
            continue;
        }
        let Some(target_manifest_id) = summary.target_manifest_id else {
            continue;
        };
        let Some(snapshot) = app.store().hub_cards().current(summary.peer_account)? else {
            continue;
        };
        if snapshot.account_id() != summary.peer_account
            || snapshot.manifest_id() != target_manifest_id
        {
            continue;
        }
        let selected = snapshot
            .cards()
            .first()
            .filter(|card| card.unsigned.manifest_id == target_manifest_id)
            .cloned();
        let Some(card) = selected else {
            continue;
        };
        canonical_bytes = canonical_bytes
            .checked_add(encode_canonical_body(&card)?.len())
            .filter(|bytes| *bytes <= hub_core::device_catalog::MAX_CATALOG_HUB_CARD_BYTES)
            .ok_or(DeviceCatalogError::HubCardEvidenceLimit)?;
        cards.push(card);
    }
    cards.sort_by_key(|card| card.unsigned.account_id);
    if cards.len() > hub_core::device_catalog::MAX_CATALOG_HUB_CARDS {
        return Err(DeviceCatalogError::InvalidPagination);
    }
    Ok(cards)
}

fn load_historical_manifests(
    app: &HubApp,
    account_id: AccountId,
    current_manifest_id: ManifestId,
    summaries: &[PeerGovernanceSummary],
) -> Result<Vec<hub_core::manifest::DeviceManifest>, DeviceCatalogError> {
    let mut manifests = Vec::new();
    let targets = std::iter::once((account_id, current_manifest_id)).chain(
        summaries.iter().filter_map(|summary| {
            summary
                .target_manifest_id
                .map(|id| (summary.peer_account, id))
        }),
    );
    let mut canonical_bytes = 0_usize;
    for (target_account, current_id) in targets {
        let mut cursor = None;
        loop {
            let page = app.store().manifests().list_trusted_page(
                target_account,
                cursor,
                hub_store::MAX_MANIFEST_PAGE_RECORDS,
            )?;
            for manifest in page
                .manifests
                .into_iter()
                .filter(|manifest| manifest.manifest_id != current_id)
            {
                canonical_bytes = canonical_bytes
                    .checked_add(encode_canonical_body(&manifest)?.len())
                    .filter(|bytes| *bytes <= hub_core::device_catalog::MAX_CATALOG_MANIFEST_BYTES)
                    .ok_or(DeviceCatalogError::ManifestEvidenceLimit)?;
                manifests.push(manifest);
            }
            match page.next_manifest_id {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
    }
    manifests.sort_by_key(|manifest| (manifest.id_body.account_id, manifest.manifest_id));
    if manifests.len() > hub_core::device_catalog::MAX_CATALOG_MANIFESTS {
        return Err(DeviceCatalogError::InvalidPagination);
    }
    Ok(manifests)
}

impl std::fmt::Debug for DeviceCatalogIngress {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DeviceCatalogIngress")
            .field("account_id", &self.local_manifest.id_body.account_id)
            .field("device_id", &self.local_device.device_id())
            .finish_non_exhaustive()
    }
}

impl DeviceCatalogService for DeviceCatalogIngress {
    async fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        request: CatalogRequest,
    ) -> Result<Vec<CatalogPage>, DeviceCatalogServiceError> {
        self.pages(peer, &request)
            .map_err(|_| DeviceCatalogServiceError::Rejected)
    }
}

pub struct DeviceCatalogUseCases<'app> {
    app: &'app HubApp,
    client: DeviceCatalogClient,
}

impl<'app> DeviceCatalogUseCases<'app> {
    pub(crate) fn new(app: &'app HubApp) -> Self {
        Self {
            app,
            client: DeviceCatalogClient::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn fetch<E: EntropySource>(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        local_device: &DeviceKeyBundle,
        local_manifest_proof: &ManifestProofBytes,
        responder_device_id: DeviceId,
        responder_device_generation: u32,
        entropy: &mut E,
    ) -> Result<FetchedDeviceCatalog, DeviceCatalogError> {
        let local = validate_manifest_proof(local_manifest_proof)?;
        let account_id = local.manifest.id_body.account_id;
        let before = self
            .app
            .store()
            .governance()
            .persisted_frontier_token(account_id)?;
        let (current_manifest, summaries) = current_manifest_and_summaries(self.app, account_id)?;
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
        let request = local_device.sign_catalog_request(CatalogRequestUnsigned {
            version: WireVersion::new(),
            account_id: current_manifest.id_body.account_id,
            requester_device_id: local_device.device_id(),
            requester_device_generation: local_device.generation(),
            requester_manifest_id: current_manifest.manifest_id,
            initiator_endpoint_id: requester.transport_binding.unsigned.iroh_endpoint_id,
            responder_endpoint_id: destination_id,
            request_nonce: CatalogRequestNonce::from_bytes(nonce),
            peer_governance_summaries: summaries,
            limit: 256,
        })?;
        let pages = self.client.fetch(endpoint, destination, &request).await?;
        let mut entries = Vec::new();
        let mut manifests = Vec::new();
        let mut hub_cards = Vec::new();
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
            entries.extend(page.unsigned.entries.as_slice().iter().cloned());
            manifests.extend(page.unsigned.manifests.as_slice().iter().cloned());
            hub_cards.extend(page.unsigned.hub_cards.as_slice().iter().cloned());
        }
        let response_summaries = response_summaries.ok_or(DeviceCatalogError::InvalidPagination)?;
        let refresh_requirements = plan_refreshes(
            request.unsigned.peer_governance_summaries.as_slice(),
            response_summaries.as_slice(),
        );
        let catalog_body = CatalogIdBody {
            version: WireVersion::new(),
            account_id: current_manifest.id_body.account_id,
            entries: BoundedVec::new(entries.clone())?,
            manifest_refs: BoundedVec::new(
                manifests
                    .iter()
                    .map(|manifest| CatalogManifestRef {
                        account_id: manifest.id_body.account_id,
                        manifest_id: manifest.manifest_id,
                    })
                    .collect(),
            )?,
            hub_card_refs: BoundedVec::new(
                hub_cards
                    .iter()
                    .map(derive_catalog_hub_card_ref)
                    .collect::<Result<Vec<_>, _>>()?,
            )?,
            peer_governance_summaries: response_summaries.clone(),
        };
        let catalog_id = derive_catalog_id(&catalog_body)?;
        if pages
            .iter()
            .any(|page| page.unsigned.catalog_id != catalog_id)
        {
            return Err(DeviceCatalogError::InvalidPagination);
        }
        ensure_governance_frontier(self.app, account_id, &before)?;
        Ok(FetchedDeviceCatalog {
            catalog_id,
            entries,
            manifests,
            hub_cards,
            peer_governance_summaries: response_summaries.into_inner(),
            refresh_requirements,
            evidence: PairingCatchUpEvidence {
                version: WireVersion::new(),
                request,
                pages,
            },
        })
    }

    /// Persists the exact signed catalog snapshot used by pairing readiness.
    pub fn record_pairing_catch_up(
        &self,
        fetched: &FetchedDeviceCatalog,
    ) -> Result<(), DeviceCatalogError> {
        let request = &fetched.evidence.request.unsigned;
        let (manifest, _) = current_manifest_and_summaries(self.app, request.account_id)?;
        if manifest.manifest_id != request.requester_manifest_id {
            return Err(DeviceCatalogError::Unauthorized);
        }
        let requester = active_device(
            &manifest,
            request.requester_device_id,
            request.requester_device_generation,
        )?;
        let responder_page = fetched
            .evidence
            .pages
            .first()
            .ok_or(DeviceCatalogError::InvalidPagination)?;
        let responder = active_device(
            &manifest,
            responder_page.unsigned.responder_device_id,
            responder_page.unsigned.responder_device_generation,
        )?;
        let bindings = self.app.store().transport_bindings();
        let requester_token = bindings.commit_token(
            TransportBindingSelector {
                account_id: request.account_id,
                device_id: request.requester_device_id,
                device_generation: request.requester_device_generation,
            },
            request.initiator_endpoint_id,
            requester.transport_binding.unsigned.addressing_generation,
        )?;
        let responder_token = bindings.commit_token(
            TransportBindingSelector {
                account_id: request.account_id,
                device_id: responder.device_id,
                device_generation: responder.device_generation,
            },
            request.responder_endpoint_id,
            responder.transport_binding.unsigned.addressing_generation,
        )?;
        self.app.store().pairing_catch_up().record(
            &fetched.evidence,
            &requester_token,
            &responder_token,
        )?;
        Ok(())
    }

    pub fn install_historical_manifests(
        &self,
        fetched: &FetchedDeviceCatalog,
    ) -> Result<(), DeviceCatalogError> {
        let mut by_account = std::collections::BTreeMap::<AccountId, Vec<_>>::new();
        for manifest in fetched.manifests() {
            by_account
                .entry(manifest.id_body.account_id)
                .or_default()
                .push(manifest);
        }
        for (account_id, manifests) in by_account {
            let (operations, target_manifest_id) = if account_id == fetched.account_id() {
                let loaded = crate::rebuild::load_governance(self.app.store(), account_id)?;
                let governance = validate_complete_governance(account_id, &loaded.operations)?;
                if governance.reduction().governance_heads != loaded.frontier {
                    return Err(DeviceCatalogError::AuthorityChanged);
                }
                (loaded.operations, fetched.requester_manifest_id())
            } else {
                let snapshot = self
                    .app
                    .store()
                    .peer_governance()
                    .snapshot(fetched.account_id(), account_id)?
                    .filter(|snapshot| !snapshot.frontier.refresh_required)
                    .ok_or(DeviceCatalogError::InvalidPeerGovernanceTarget)?;
                let target = validate_complete_governance(account_id, &snapshot.operations)?
                    .authority_snapshot()?
                    .manifest()
                    .manifest_id;
                (snapshot.operations, target)
            };
            let current = validate_complete_governance(account_id, &operations)?
                .authority_snapshot()?
                .manifest()
                .clone();
            if current.manifest_id != target_manifest_id {
                return Err(DeviceCatalogError::AuthorityChanged);
            }
            let mut catalog = ManifestCatalog::new();
            catalog.validate_and_insert(&current, &operations)?;
            for manifest in manifests {
                if manifest.manifest_id == current.manifest_id {
                    return Err(DeviceCatalogError::Unauthorized);
                }
                catalog.validate_and_insert(manifest, &operations)?;
                let validated = catalog
                    .validated_manifest(manifest.manifest_id)
                    .ok_or(DeviceCatalogError::Unauthorized)?;
                self.app.store().manifests().put_trusted(&validated)?;
            }
        }
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
fn build_catalog_pages(
    request: &CatalogRequest,
    entries: &[CatalogEntry],
    manifests: &[hub_core::manifest::DeviceManifest],
    hub_cards: &[HubCard],
    summaries: &PeerGovernanceSummaries,
    catalog_id: hub_core::ids::CatalogId,
    manifest_id: hub_core::ids::ManifestId,
    local_device: &DeviceKeyBundle,
) -> Result<Vec<CatalogPage>, DeviceCatalogError> {
    if entries.is_empty() && manifests.is_empty() && hub_cards.is_empty() {
        return make_catalog_page(
            request,
            entries,
            manifests,
            hub_cards,
            summaries,
            catalog_id,
            manifest_id,
            local_device,
            0,
            true,
        )
        .ok_or(DeviceCatalogError::InvalidPagination)
        .map(|page| vec![page]);
    }

    let limit = usize::from(request.unsigned.limit);
    let mut pages = Vec::new();
    if !summaries.is_empty() {
        pages.push(
            make_catalog_page(
                request,
                &[],
                &[],
                &[],
                summaries,
                catalog_id,
                manifest_id,
                local_device,
                0,
                false,
            )
            .ok_or(DeviceCatalogError::InvalidPagination)?,
        );
    }
    let mut start = 0;
    while start < manifests.len() {
        let max_end = (start + limit).min(manifests.len());
        let mut low = start + 1;
        let mut high = max_end;
        let mut best = None;
        while low <= high {
            let end = low + (high - low) / 2;
            let page = make_catalog_page(
                request,
                &[],
                &manifests[start..end],
                &[],
                summaries,
                catalog_id,
                manifest_id,
                local_device,
                pages.len(),
                end == manifests.len() && hub_cards.is_empty() && entries.is_empty(),
            );
            if let Some(page) = page {
                best = Some((end, page));
                low = end + 1;
            } else {
                high = end - 1;
            }
        }
        let (end, page) = best.ok_or(DeviceCatalogError::InvalidPagination)?;
        pages.push(page);
        start = end;
    }

    start = 0;
    while start < hub_cards.len() {
        let max_end = (start + limit).min(hub_cards.len());
        let mut low = start + 1;
        let mut high = max_end;
        let mut best = None;
        while low <= high {
            let end = low + (high - low) / 2;
            let page = make_catalog_page(
                request,
                &[],
                &[],
                &hub_cards[start..end],
                summaries,
                catalog_id,
                manifest_id,
                local_device,
                pages.len(),
                end == hub_cards.len() && entries.is_empty(),
            );
            if let Some(page) = page {
                best = Some((end, page));
                low = end + 1;
            } else {
                high = end - 1;
            }
        }
        let (end, page) = best.ok_or(DeviceCatalogError::InvalidPagination)?;
        pages.push(page);
        start = end;
    }

    start = 0;
    while start < entries.len() {
        let max_end = (start + limit).min(entries.len());
        let mut low = start + 1;
        let mut high = max_end;
        let mut best = None;
        while low <= high {
            let end = low + (high - low) / 2;
            let page = make_catalog_page(
                request,
                &entries[start..end],
                &[],
                &[],
                summaries,
                catalog_id,
                manifest_id,
                local_device,
                pages.len(),
                end == entries.len(),
            );
            if let Some(page) = page {
                best = Some((end, page));
                low = end + 1;
            } else {
                high = end - 1;
            }
        }
        let (end, page) = best.ok_or(DeviceCatalogError::InvalidPagination)?;
        pages.push(page);
        start = end;
    }
    Ok(pages)
}

#[allow(clippy::too_many_arguments)]
fn make_catalog_page(
    request: &CatalogRequest,
    entries: &[CatalogEntry],
    manifests: &[hub_core::manifest::DeviceManifest],
    hub_cards: &[HubCard],
    summaries: &PeerGovernanceSummaries,
    catalog_id: hub_core::ids::CatalogId,
    manifest_id: hub_core::ids::ManifestId,
    local_device: &DeviceKeyBundle,
    page_index: usize,
    complete: bool,
) -> Option<CatalogPage> {
    let unsigned = CatalogPageUnsigned {
        version: WireVersion::new(),
        request_id: request.request_id,
        request_nonce: request.unsigned.request_nonce,
        account_id: request.unsigned.account_id,
        responder_device_id: local_device.device_id(),
        responder_device_generation: local_device.generation(),
        responder_manifest_id: manifest_id,
        initiator_endpoint_id: request.unsigned.initiator_endpoint_id,
        responder_endpoint_id: request.unsigned.responder_endpoint_id,
        catalog_id,
        page_index: u32::try_from(page_index).ok()?,
        entries: BoundedVec::new(entries.to_vec()).ok()?,
        manifests: BoundedVec::new(manifests.to_vec()).ok()?,
        hub_cards: BoundedVec::new(hub_cards.to_vec()).ok()?,
        peer_governance_summaries: if page_index == 0 {
            summaries.clone()
        } else {
            BoundedVec::new(Vec::new()).ok()?
        },
        next_cursor: (!complete)
            .then(|| entries.last().map(|entry| entry.document_id))
            .flatten(),
        next_manifest_cursor: (!complete)
            .then(|| {
                manifests.last().map(|manifest| CatalogManifestRef {
                    account_id: manifest.id_body.account_id,
                    manifest_id: manifest.manifest_id,
                })
            })
            .flatten(),
        next_hub_card_cursor: (!complete)
            .then(|| hub_cards.last().map(derive_catalog_hub_card_ref))
            .flatten()
            .transpose()
            .ok()?,
        complete,
    };
    let page = local_device.sign_catalog_page(unsigned).ok()?;
    encode_canonical_body(&page).ok()?;
    Some(page)
}

pub(crate) fn current_manifest_and_summaries(
    app: &HubApp,
    account_id: AccountId,
) -> Result<(hub_core::manifest::DeviceManifest, PeerGovernanceSummaries), DeviceCatalogError> {
    let (manifest, summaries, _) = current_manifest_summaries_and_contacts(app, account_id)?;
    Ok((manifest, summaries))
}

fn current_manifest_summaries_and_contacts(
    app: &HubApp,
    account_id: AccountId,
) -> Result<
    (
        hub_core::manifest::DeviceManifest,
        PeerGovernanceSummaries,
        std::collections::BTreeSet<AccountId>,
    ),
    DeviceCatalogError,
> {
    let prepared =
        crate::account_view_publication::prepare_rebuilt_account_view(app.store(), account_id)?;
    let checkpoint = prepared.checkpoint.checkpoint();
    let summaries = checkpoint
        .frontier
        .peer_governance
        .as_slice()
        .iter()
        .map(|frontier| peer_governance_summary(app, frontier))
        .collect::<Result<Vec<_>, _>>()?;
    let accepted = checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .filter(|contact| contact.state == hub_core::wire::ContactState::ACCEPTED)
        .map(|contact| contact.peer_account)
        .collect();
    Ok((
        checkpoint.snapshot.id_body.manifest.clone(),
        BoundedVec::new(summaries)?,
        accepted,
    ))
}

fn peer_governance_summary(
    app: &HubApp,
    frontier: &hub_core::peer_governance::PeerGovernanceFrontier,
) -> Result<PeerGovernanceSummary, DeviceCatalogError> {
    let (target_manifest_id, target_governance_op_ids) = if frontier.refresh_required {
        (None, hub_core::governance::GovernanceRefs::new(Vec::new())?)
    } else {
        let snapshot = app
            .store()
            .peer_governance()
            .snapshot(frontier.local_account, frontier.peer_account)?
            .filter(|snapshot| snapshot.frontier == *frontier)
            .ok_or(DeviceCatalogError::InvalidPeerGovernanceTarget)?;
        let authority = hub_viewbase::validate_complete_governance(
            frontier.peer_account,
            &snapshot.operations,
        )?
        .authority_snapshot()?;
        (
            Some(authority.manifest().manifest_id),
            authority.manifest().id_body.governance_heads.clone(),
        )
    };
    let summary = PeerGovernanceSummary {
        version: WireVersion::new(),
        peer_account: frontier.peer_account,
        target_manifest_id,
        target_governance_op_ids,
        evidence_set_hash: frontier.evidence_set_hash,
        record_count: frontier.record_count,
        canonical_bytes: frontier.canonical_bytes,
    };
    summary.validate_shape()?;
    Ok(summary)
}

fn ensure_governance_frontier(
    app: &HubApp,
    account_id: AccountId,
    expected: &[hub_core::ids::GovernanceOpId],
) -> Result<(), DeviceCatalogError> {
    if app
        .store()
        .governance()
        .persisted_frontier_token(account_id)?
        != expected
    {
        return Err(DeviceCatalogError::AuthorityChanged);
    }
    Ok(())
}

fn require_device(
    manifest: &hub_core::manifest::DeviceManifest,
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
    manifest: &hub_core::manifest::DeviceManifest,
    device_id: DeviceId,
    generation: u32,
) -> Result<&hub_core::manifest::ActiveDeviceEntry, DeviceCatalogError> {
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
    catalog_id: hub_core::ids::CatalogId,
    entries: Vec<CatalogEntry>,
    manifests: Vec<hub_core::manifest::DeviceManifest>,
    hub_cards: Vec<HubCard>,
    peer_governance_summaries: Vec<PeerGovernanceSummary>,
    refresh_requirements: Vec<PeerGovernanceRefreshRequirement>,
    evidence: PairingCatchUpEvidence,
}

impl FetchedDeviceCatalog {
    #[must_use]
    pub const fn account_id(&self) -> AccountId {
        self.evidence.request.unsigned.account_id
    }

    #[must_use]
    pub const fn catalog_id(&self) -> hub_core::ids::CatalogId {
        self.catalog_id
    }

    #[must_use]
    pub const fn requester_device_id(&self) -> DeviceId {
        self.evidence.request.unsigned.requester_device_id
    }

    #[must_use]
    pub const fn requester_device_generation(&self) -> u32 {
        self.evidence.request.unsigned.requester_device_generation
    }

    #[must_use]
    pub const fn requester_manifest_id(&self) -> hub_core::ids::ManifestId {
        self.evidence.request.unsigned.requester_manifest_id
    }

    #[must_use]
    pub const fn requester_endpoint_id(&self) -> IrohEndpointId {
        self.evidence.request.unsigned.initiator_endpoint_id
    }

    #[must_use]
    pub fn responder_device_id(&self) -> DeviceId {
        self.evidence
            .pages
            .first()
            .expect("validated fetched catalog has a page")
            .unsigned
            .responder_device_id
    }

    #[must_use]
    pub fn responder_device_generation(&self) -> u32 {
        self.evidence
            .pages
            .first()
            .expect("validated fetched catalog has a page")
            .unsigned
            .responder_device_generation
    }

    #[must_use]
    pub const fn responder_endpoint_id(&self) -> IrohEndpointId {
        self.evidence.request.unsigned.responder_endpoint_id
    }

    #[must_use]
    pub fn entries(&self) -> &[CatalogEntry] {
        &self.entries
    }

    #[must_use]
    pub fn manifests(&self) -> &[hub_core::manifest::DeviceManifest] {
        &self.manifests
    }

    #[must_use]
    pub fn hub_cards(&self) -> &[HubCard] {
        &self.hub_cards
    }

    #[must_use]
    pub fn peer_governance_summaries(&self) -> &[PeerGovernanceSummary] {
        &self.peer_governance_summaries
    }

    #[must_use]
    pub fn refresh_requirements(&self) -> &[PeerGovernanceRefreshRequirement] {
        &self.refresh_requirements
    }

    #[cfg(test)]
    pub(crate) const fn evidence(&self) -> &PairingCatchUpEvidence {
        &self.evidence
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerGovernanceRefreshRequirement {
    pub peer_account: AccountId,
    pub local: Option<PeerGovernanceSummary>,
    pub remote: Option<PeerGovernanceSummary>,
}

fn plan_refreshes(
    local: &[PeerGovernanceSummary],
    remote: &[PeerGovernanceSummary],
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
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error(transparent)]
    FriendIngress(#[from] crate::FriendIngressError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Limit(#[from] hub_core::bounded::LimitError),
    #[error(transparent)]
    Shape(#[from] hub_core::device_catalog::DeviceCatalogShapeError),
    #[error(transparent)]
    Descriptor(#[from] hub_core::document::DocumentDescriptorError),
    #[error(transparent)]
    Store(#[from] hub_store::DocumentStoreError),
    #[error(transparent)]
    AccountView(Box<crate::AccountViewPublicationError>),
    #[error(transparent)]
    GovernanceStore(#[from] hub_store::GovernanceStoreError),
    #[error(transparent)]
    Network(#[from] hub_net::DeviceCatalogClientError),
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
    #[error(transparent)]
    TransportBinding(#[from] hub_store::TransportBindingStoreError),
    #[error(transparent)]
    PairingCatchUp(#[from] hub_store::PairingCatchUpStoreError),
    #[error(transparent)]
    ManifestStore(#[from] hub_store::ManifestStoreError),
    #[error(transparent)]
    ManifestCatalog(#[from] hub_viewbase::ManifestCatalogError),
    #[error(transparent)]
    Rebuild(#[from] crate::AccountRebuildError),
    #[error(transparent)]
    PeerGovernanceStore(#[from] hub_store::PeerGovernanceStoreError),
    #[error(transparent)]
    CompleteGovernance(#[from] hub_viewbase::CompleteGovernanceError),
    #[error(transparent)]
    GovernanceManifest(#[from] hub_viewbase::ManifestError),
    #[error("device catalog authority changed during the operation")]
    AuthorityChanged,
    #[error("device catalog peer is not authorized by the current account manifest")]
    Unauthorized,
    #[error("device catalog pagination or final snapshot is invalid")]
    InvalidPagination,
    #[error("device catalog peer-governance target is unavailable or stale")]
    InvalidPeerGovernanceTarget,
    #[error("canonical account-core descriptor could not be constructed")]
    InvalidAccountCore,
    #[error("device catalog historical-manifest evidence exceeds its byte limit")]
    ManifestEvidenceLimit,
    #[error("device catalog HubCard evidence exceeds its byte limit")]
    HubCardEvidenceLimit,
    #[error(transparent)]
    HubCardStore(#[from] hub_store::HubCardStoreError),
}

impl DeviceCatalogError {
    #[must_use]
    pub fn source_is_unavailable(&self) -> bool {
        matches!(
            self,
            Self::Network(
                hub_net::DeviceCatalogClientError::Connect(_)
                    | hub_net::DeviceCatalogClientError::Timeout
            )
        )
    }
}

impl From<crate::AccountViewPublicationError> for DeviceCatalogError {
    fn from(error: crate::AccountViewPublicationError) -> Self {
        Self::AccountView(Box::new(error))
    }
}

#[cfg(test)]
mod tests {
    use hub_core::{
        codec::encode_canonical_body,
        governance::GovernanceRefs,
        hub_card::HubCardUnsigned,
        ids::{MailboxInboxId, PeerGovernanceEvidenceSetHash},
        manifest::{
            DirectAddresses, GovernanceProofOperations, ManifestGovernanceProof,
            ManifestProofBytes, RelayUrls, TransportBindingUnsigned,
        },
        wire::FriendSubmissionSecret,
    };
    use hub_crypto::{AccountMnemonic, EntropyError, EntropySource};

    use super::*;

    struct PatternEntropy(u8);

    impl EntropySource for PatternEntropy {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }

    fn summary(peer: u8, hash: u8) -> PeerGovernanceSummary {
        PeerGovernanceSummary {
            version: WireVersion::new(),
            peer_account: AccountId::from_bytes([peer; 32]),
            target_manifest_id: Some(hub_core::ids::ManifestId::from_bytes([hash; 32])),
            target_governance_op_ids: hub_core::governance::GovernanceRefs::new(vec![
                hub_core::ids::GovernanceOpId::from_bytes([hash; 32]),
            ])
            .unwrap(),
            evidence_set_hash: PeerGovernanceEvidenceSetHash::from_bytes([hash; 32]),
            record_count: 1,
            canonical_bytes: 100,
        }
    }

    fn test_manifest(mnemonic: &str, value: u8) -> hub_core::manifest::DeviceManifest {
        let root = AccountMnemonic::import(mnemonic)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(value)).unwrap();
        let binding = device
            .sign_transport_binding(TransportBindingUnsigned {
                version: WireVersion::new(),
                account_id: root.account_id(),
                device_id: device.device_id(),
                device_generation: device.generation(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([value.wrapping_add(1); 32]),
                addressing_generation: 1,
                direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            })
            .unwrap();
        let authorization = root
            .authorize_device(
                &device,
                binding,
                MailboxInboxId::from_bytes([value.wrapping_add(2); 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        hub_viewbase::validate_complete_governance(
            root.account_id(),
            std::slice::from_ref(&authorization),
        )
        .unwrap()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone()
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

    #[test]
    fn peer_hub_card_catalog_selects_accepted_contacts_only() {
        let root = AccountMnemonic::import(
            "legal winner thank year wave sausage worth useful legal winner thank yellow",
        )
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(100)).unwrap();
        let binding = device
            .sign_transport_binding(TransportBindingUnsigned {
                version: WireVersion::new(),
                account_id: root.account_id(),
                device_id: device.device_id(),
                device_generation: device.generation(),
                iroh_endpoint_id: IrohEndpointId::from_bytes([101; 32]),
                addressing_generation: 1,
                direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            })
            .unwrap();
        let authorization = root
            .authorize_device(
                &device,
                binding.clone(),
                MailboxInboxId::from_bytes([102; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let manifest =
            validate_complete_governance(root.account_id(), std::slice::from_ref(&authorization))
                .unwrap()
                .authority_snapshot()
                .unwrap()
                .manifest()
                .clone();
        let proof = ManifestGovernanceProof {
            version: WireVersion::new(),
            manifest: manifest.clone(),
            governance_operations: GovernanceProofOperations::new(vec![authorization]).unwrap(),
            checkpoint: None,
        };
        let card = device
            .sign_hub_card(HubCardUnsigned {
                version: WireVersion::new(),
                account_id: root.account_id(),
                rotation_epoch: 1,
                signer_device_id: device.device_id(),
                signer_device_generation: device.generation(),
                signer_public_key: device.signing_key().public_key(),
                transport_binding: binding,
                manifest_id: manifest.manifest_id,
                manifest_generation: manifest.id_body.generation,
                inline_manifest_proof: Some(
                    ManifestProofBytes::new(encode_canonical_body(&proof).unwrap()).unwrap(),
                ),
                mailbox_service_endpoint_id: IrohEndpointId::from_bytes([103; 32]),
                mailbox_service_direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                mailbox_service_relay_urls: RelayUrls::new(Vec::new()).unwrap(),
                mailbox_inbox_id: manifest.id_body.mailbox_inbox_id,
                friend_submission_secret: FriendSubmissionSecret::from_bytes([104; 16]),
            })
            .unwrap();
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        app.import_hub_card(&card).unwrap();
        let summary = PeerGovernanceSummary {
            peer_account: root.account_id(),
            target_manifest_id: Some(manifest.manifest_id),
            target_governance_op_ids: manifest.id_body.governance_heads.clone(),
            ..summary(105, 106)
        };

        assert!(
            load_peer_hub_cards(&app, std::slice::from_ref(&summary), &Default::default())
                .unwrap()
                .is_empty()
        );
        let accepted = std::collections::BTreeSet::from([root.account_id()]);
        assert_eq!(
            load_peer_hub_cards(&app, &[summary], &accepted).unwrap(),
            vec![card]
        );
    }

    #[test]
    fn peer_summary_derives_exact_target_and_hides_stale_target() {
        let root = AccountMnemonic::import(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        )
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(40)).unwrap();
        let endpoint_id = IrohEndpointId::from_bytes([41; 32]);
        let binding = device
            .sign_transport_binding(TransportBindingUnsigned {
                version: WireVersion::new(),
                account_id: root.account_id(),
                device_id: device.device_id(),
                device_generation: device.generation(),
                iroh_endpoint_id: endpoint_id,
                addressing_generation: 1,
                direct_addresses: DirectAddresses::new(Vec::new()).unwrap(),
                relay_urls: RelayUrls::new(Vec::new()).unwrap(),
            })
            .unwrap();
        let authorization = root
            .authorize_device(
                &device,
                binding,
                MailboxInboxId::from_bytes([42; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let manifest = hub_viewbase::validate_complete_governance(
            root.account_id(),
            std::slice::from_ref(&authorization),
        )
        .unwrap()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone();
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let frontier = app
            .store()
            .peer_governance()
            .merge_verified_closure(
                AccountId::from_bytes([43; 32]),
                root.account_id(),
                &[authorization],
            )
            .unwrap();

        let summary = peer_governance_summary(&app, &frontier).unwrap();
        assert_eq!(summary.target_manifest_id, Some(manifest.manifest_id));
        assert_eq!(
            summary.target_governance_op_ids,
            manifest.id_body.governance_heads
        );

        let stale = hub_core::peer_governance::PeerGovernanceFrontier {
            refresh_required: true,
            ..frontier
        };
        let summary = peer_governance_summary(&app, &stale).unwrap();
        assert_eq!(summary.target_manifest_id, None);
        assert!(summary.target_governance_op_ids.is_empty());
    }

    #[test]
    fn head_heavy_catalog_uses_byte_bounded_pages() {
        let account_id = AccountId::from_bytes([11; 32]);
        let scope_id = hub_core::governance::derive_scope_id(
            &hub_core::governance::ScopeIdBody::account(account_id),
        )
        .unwrap();
        let heads = (0_u16..1024)
            .map(|value| {
                let mut head = [0_u8; 32];
                head[..2].copy_from_slice(&value.to_be_bytes());
                head
            })
            .collect::<Vec<_>>();
        let mut entries = (0_u32..20)
            .map(|partition| {
                let descriptor = hub_core::document::SyncDocumentDescriptor::account(
                    hub_core::governance::DocumentIdBody {
                        version: WireVersion::new(),
                        scope_id,
                        document_kind: hub_core::wire::DocumentKind::NOTE,
                        partition,
                        generation: 1,
                    },
                );
                CatalogEntry {
                    version: WireVersion::new(),
                    document_id: descriptor.derive_document_id().unwrap(),
                    descriptor,
                    heads: SyncHeads::new(heads.clone()).unwrap(),
                }
            })
            .collect::<Vec<_>>();
        entries.sort_by_key(|entry| entry.document_id);
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
        let manifest_id = hub_core::ids::ManifestId::from_bytes([12; 32]);
        let request = device
            .sign_catalog_request(CatalogRequestUnsigned {
                version: WireVersion::new(),
                account_id,
                requester_device_id: device.device_id(),
                requester_device_generation: device.generation(),
                requester_manifest_id: manifest_id,
                initiator_endpoint_id: IrohEndpointId::from_bytes([13; 32]),
                responder_endpoint_id: IrohEndpointId::from_bytes([14; 32]),
                request_nonce: CatalogRequestNonce::from_bytes([15; 32]),
                peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
                limit: 256,
            })
            .unwrap();
        let summaries = BoundedVec::new(Vec::new()).unwrap();
        let catalog_id = derive_catalog_id(&CatalogIdBody {
            version: WireVersion::new(),
            account_id,
            entries: BoundedVec::new(entries.clone()).unwrap(),
            manifest_refs: BoundedVec::new(Vec::new()).unwrap(),
            hub_card_refs: BoundedVec::new(Vec::new()).unwrap(),
            peer_governance_summaries: summaries.clone(),
        })
        .unwrap();
        let pages = build_catalog_pages(
            &request,
            &entries,
            &[],
            &[],
            &summaries,
            catalog_id,
            manifest_id,
            &device,
        )
        .unwrap();
        assert!(pages.len() > 1);
        assert!(pages.iter().all(|page| encode_canonical_body(page).is_ok()));
        assert_eq!(
            pages
                .iter()
                .flat_map(|page| page.unsigned.entries.as_slice().iter().cloned())
                .collect::<Vec<_>>(),
            entries
        );
        assert!(pages.last().unwrap().unsigned.complete);
    }

    #[test]
    fn manifest_pagination_cursor_keeps_account_boundary() {
        let local = test_manifest(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
            60,
        );
        let peer = test_manifest(
            "legal winner thank year wave sausage worth useful legal winner thank yellow",
            70,
        );
        let mut manifests = vec![local.clone(), peer.clone()];
        manifests.sort_by_key(|manifest| (manifest.id_body.account_id, manifest.manifest_id));
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(80)).unwrap();
        let request = device
            .sign_catalog_request(CatalogRequestUnsigned {
                version: WireVersion::new(),
                account_id: local.id_body.account_id,
                requester_device_id: device.device_id(),
                requester_device_generation: device.generation(),
                requester_manifest_id: hub_core::ids::ManifestId::from_bytes([81; 32]),
                initiator_endpoint_id: IrohEndpointId::from_bytes([82; 32]),
                responder_endpoint_id: IrohEndpointId::from_bytes([83; 32]),
                request_nonce: CatalogRequestNonce::from_bytes([84; 32]),
                peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
                limit: 1,
            })
            .unwrap();
        let summaries = BoundedVec::new(vec![PeerGovernanceSummary {
            peer_account: peer.id_body.account_id,
            target_manifest_id: Some(peer.manifest_id),
            ..summary(90, 91)
        }])
        .unwrap();
        let references = manifests
            .iter()
            .map(|manifest| CatalogManifestRef {
                account_id: manifest.id_body.account_id,
                manifest_id: manifest.manifest_id,
            })
            .collect::<Vec<_>>();
        let catalog_id = derive_catalog_id(&CatalogIdBody {
            version: WireVersion::new(),
            account_id: local.id_body.account_id,
            entries: BoundedVec::new(Vec::new()).unwrap(),
            manifest_refs: BoundedVec::new(references.clone()).unwrap(),
            hub_card_refs: BoundedVec::new(Vec::new()).unwrap(),
            peer_governance_summaries: summaries.clone(),
        })
        .unwrap();
        let pages = build_catalog_pages(
            &request,
            &[],
            &manifests,
            &[],
            &summaries,
            catalog_id,
            hub_core::ids::ManifestId::from_bytes([81; 32]),
            &device,
        )
        .unwrap();
        assert_eq!(pages.len(), 3);
        assert!(pages[0].unsigned.manifests.is_empty());
        assert!(!pages[0].unsigned.complete);
        assert_eq!(pages[1].unsigned.next_manifest_cursor, Some(references[0]));
        assert!(pages[2].unsigned.complete);
        assert!(pages.iter().all(|page| encode_canonical_body(page).is_ok()));
    }
}
