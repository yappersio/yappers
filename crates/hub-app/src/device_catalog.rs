use std::{collections::BTreeSet, sync::Arc};

use hub_core::{
    bounded::BoundedVec,
    codec::encode_canonical_body,
    device_catalog::{
        CatalogEntry, CatalogIdBody, CatalogManifestRef, CatalogPage, CatalogPageUnsigned,
        CatalogRequest, CatalogRequestUnsigned, MAX_CATALOG_SELECTED_BODY_BYTES,
        PeerGovernanceSummaries, PeerGovernanceSummary, assemble_catalog_peer_governance_summaries,
        derive_catalog_hub_card_ref, derive_catalog_id,
    },
    device_sync::SyncHeads,
    document::SyncDocumentDescriptor,
    hub_card::HubCard,
    ids::{AccountId, DeviceId, GovernanceOpId, IrohEndpointId, ManifestId},
    manifest::ManifestProofBytes,
    manifest_authority::{
        ManifestAuthorityCarrier, ManifestAuthorityPage, ManifestAuthoritySubject,
    },
    wire::{CatalogRequestNonce, WireVersion},
};
use hub_crypto::{
    DeviceKeyBundle, EntropySource, verify_catalog_page_signature,
    verify_catalog_request_signature, verify_manifest_authority_binding_signature,
};
use hub_net::{
    AuthenticatedTransportPeer, DeviceCatalogClient, DeviceCatalogService,
    DeviceCatalogServiceError, IrohEndpoint, IrohEndpointAddr,
};
use hub_store::PairingCatchUpEvidence;
use hub_viewbase::{ManifestCatalog, validate_complete_governance};

use crate::{HubApp, friend_ingress::validate_manifest_proof, sync::AccountDocumentDescriptor};

mod contact_profiles;
pub(crate) use contact_profiles::adopt_cards as adopt_catalog_profile_cards;
#[cfg(test)]
pub(crate) use contact_profiles::cards_for as catalog_profile_cards_for;
mod summary_targets;

use summary_targets::SummaryTarget;
pub(crate) use summary_targets::SummaryTargetCache;

/// Whether `entry` is an account-core document of some generation.
pub(crate) fn is_account_core(entry: &CatalogEntry) -> bool {
    entry
        .descriptor
        .account
        .as_ref()
        .is_some_and(|body| body.document_kind == hub_core::wire::DocumentKind::ACCOUNT_CORE)
}

/// The account-core entries of `entries`, newest generation first.
pub(crate) fn core_entries_newest_first<'entry>(
    entries: impl IntoIterator<Item = &'entry CatalogEntry>,
) -> Vec<(u32, &'entry CatalogEntry)> {
    let mut cores: Vec<_> = entries
        .into_iter()
        .filter(|entry| is_account_core(entry))
        .filter_map(|entry| Some((entry.descriptor.account.as_ref()?.generation, entry)))
        .collect();
    cores.sort_by_key(|(generation, _)| std::cmp::Reverse(*generation));
    cores
}

/// P-ACCOUNT-LOG AL6: the account-core generations siblings sync, newest first: the newest two
/// that `entries` lists, and `target`, the generation this device applies and writes to. A
/// revocation that freezes the newest checkpoints out sends a device back to an older
/// generation, and its writes land there, so that one is offered and fetched as well. An older
/// generation is detached only once no revocation can send a device back to it.
pub(crate) fn synced_core_entries<'entry>(
    entries: impl IntoIterator<Item = &'entry CatalogEntry>,
    target: u32,
) -> Vec<&'entry CatalogEntry> {
    core_entries_newest_first(entries)
        .into_iter()
        .enumerate()
        .filter(|(index, (generation, _))| *index < 2 || *generation == target)
        .map(|(_, (_, entry))| entry)
        .collect()
}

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

    /// The request-only checks, before any per-contact work: account, endpoint, the requester's
    /// manifest, the authority carrier and the request signature. Returns the current manifest.
    fn authorize(
        &self,
        peer: AuthenticatedTransportPeer,
        request: &CatalogRequest,
        manifest_authority: &ManifestAuthorityCarrier,
        authority_pages: &[ManifestAuthorityPage],
    ) -> Result<hub_core::account_view::AccountViewCheckpoint, DeviceCatalogError> {
        let unsigned = &request.unsigned;
        if unsigned.account_id != self.local_manifest.id_body.account_id
            || unsigned.initiator_endpoint_id != peer.endpoint_id()
        {
            return Err(DeviceCatalogError::Unauthorized);
        }
        let checkpoint = current_checkpoint_or_rebuild(&self.app, unsigned.account_id)?;
        let current_manifest = &checkpoint.snapshot.id_body.manifest;
        if unsigned.account_id != current_manifest.id_body.account_id {
            return Err(DeviceCatalogError::Unauthorized);
        }
        // A sibling one pairing or revocation ahead of this device or behind it
        // (`wake_if_sibling_ahead`).
        if unsigned.requester_manifest_id != current_manifest.manifest_id {
            return Err(DeviceCatalogError::RequesterManifestNotCurrent);
        }
        // Pairing may activate after this ingress was constructed. Its account
        // binding stays fixed; fresh complete governance must still authorize the
        // exact local keys and the requester's exact active manifest.
        require_device(current_manifest, &self.local_device)?;
        validate_request_authority(
            request,
            manifest_authority,
            authority_pages,
            current_manifest,
        )?;
        let requester = active_device(
            current_manifest,
            unsigned.requester_device_id,
            unsigned.requester_device_generation,
        )?;
        let responder = active_device(
            current_manifest,
            self.local_device.device_id(),
            self.local_device.generation(),
        )?;
        if requester.iroh_endpoint_id != unsigned.initiator_endpoint_id
            || responder.iroh_endpoint_id != unsigned.responder_endpoint_id
        {
            return Err(DeviceCatalogError::Unauthorized);
        }
        verify_catalog_request_signature(requester.signing_public_key, request)?;
        Ok(checkpoint)
    }

    fn pages(
        &self,
        peer: AuthenticatedTransportPeer,
        request: &CatalogRequest,
        manifest_authority: &ManifestAuthorityCarrier,
        authority_pages: &[ManifestAuthorityPage],
    ) -> Result<Vec<CatalogPage>, DeviceCatalogError> {
        let unsigned = &request.unsigned;
        let before = self
            .app
            .store()
            .governance()
            .persisted_frontier_token(unsigned.account_id)?;
        let checkpoint = self.authorize(peer, request, manifest_authority, authority_pages)?;
        let (current_manifest, summaries) =
            manifest_and_summaries_from_checkpoint(&self.app, &checkpoint)?;
        let accepted_contacts = accepted_contacts(&checkpoint);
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
        // A third account-core generation waits only for its detach, unless this device writes
        // to it; siblings never fetch it otherwise.
        let target = self
            .app
            .account_core_target_generation(unsigned.account_id)?;
        let synced_cores = synced_core_entries(&entries, target)
            .into_iter()
            .map(|entry| entry.document_id)
            .collect::<BTreeSet<_>>();
        entries
            .retain(|entry| !is_account_core(entry) || synced_cores.contains(&entry.document_id));
        if synced_cores.is_empty() {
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
        // R-SYNC-3: the cards that fit one catalog exchange, in account order; a sibling learns
        // the rest from the contacts themselves.
        let Some(bytes) = canonical_bytes
            .checked_add(encode_canonical_body(&card)?.len())
            .filter(|bytes| *bytes <= hub_core::device_catalog::MAX_CATALOG_HUB_CARD_BYTES)
        else {
            break;
        };
        canonical_bytes = bytes;
        cards.push(card);
        if cards.len() == hub_core::device_catalog::MAX_CATALOG_HUB_CARDS {
            break;
        }
    }
    cards.sort_by_key(|card| card.unsigned.account_id);
    Ok(cards)
}

/// The account's own trusted manifests but its current one (R-SYNC-3), in manifest order, as
/// many as one catalog exchange carries. A catalog ships none of a peer's: the sibling derives
/// each relationship peer's history from the governance it refreshes
/// ([`DeviceCatalog::install_historical_manifests`]). The store may hold more of one
/// account than a catalog carries; the rest stay out rather than failing the catalog.
fn load_historical_manifests(
    app: &HubApp,
    account_id: AccountId,
    current_manifest_id: ManifestId,
) -> Result<Vec<hub_core::manifest::DeviceManifest>, DeviceCatalogError> {
    let mut manifests = Vec::new();
    let mut cursor = None;
    loop {
        let page = app.store().manifests().list_trusted_page(
            account_id,
            cursor,
            hub_store::MAX_MANIFEST_PAGE_RECORDS,
        )?;
        manifests.extend(
            page.manifests
                .into_iter()
                .filter(|manifest| manifest.manifest_id != current_manifest_id),
        );
        match page.next_manifest_id {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    manifests.sort_by_key(|manifest| manifest.manifest_id);
    let mut canonical_bytes = 0_usize;
    let mut carried = Vec::new();
    for manifest in manifests {
        let Some(bytes) = canonical_bytes
            .checked_add(encode_canonical_body(&manifest)?.len())
            .filter(|bytes| *bytes <= hub_core::device_catalog::MAX_CATALOG_MANIFEST_BYTES)
        else {
            break;
        };
        canonical_bytes = bytes;
        carried.push(manifest);
        if carried.len() == hub_core::device_catalog::MAX_CATALOG_MANIFESTS {
            break;
        }
    }
    Ok(carried)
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
    async fn contact_profile_cards(
        &self,
        request: &CatalogRequest,
        known: &hub_core::device_catalog::CatalogProfileRevisions,
    ) -> Vec<hub_core::bounded::BoundedBytes<{ hub_core::limits::PROFILE_CARD_BYTES }>> {
        crate::run_store_work(|| {
            contact_profiles::cards_for(&self.app, request.unsigned.account_id, known)
        })
        .unwrap_or_else(|error| {
            tracing::debug!(?error, "device catalog: contact profile cards unavailable");
            Vec::new()
        })
    }

    async fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        request: CatalogRequest,
        manifest_authority: ManifestAuthorityCarrier,
        authority_pages: Vec<ManifestAuthorityPage>,
    ) -> Result<Vec<CatalogPage>, DeviceCatalogServiceError> {
        // LOW-5 (TH-32): the request's work runs within the protocol's work permits.
        let _work = self
            .app
            .responder_work
            .admit(crate::responder_work::ResponderProtocol::DeviceCatalog)
            .await
            .ok_or(DeviceCatalogServiceError::Rejected)?;
        // The checks and the page build read the store: off the async worker.
        let pages = crate::run_store_work(|| {
            self.pages(peer, &request, &manifest_authority, &authority_pages)
                .map_err(|error| match error {
                    DeviceCatalogError::RequesterManifestNotCurrent => {
                        self.wake_if_sibling_ahead(&request);
                        DeviceCatalogServiceError::ManifestNotCurrent
                    }
                    error => {
                        tracing::debug!(%error, "device catalog: request refused");
                        DeviceCatalogServiceError::Rejected
                    }
                })
        })?;
        // SW-17: the requester signed with its device key: it holds its credentials.
        self.app.note_sibling_contact(
            request.unsigned.account_id,
            (
                self.local_device.device_id(),
                self.local_device.generation(),
            ),
            (
                request.unsigned.requester_device_id,
                request.unsigned.requester_device_generation,
            ),
        );
        Ok(pages)
    }
}

impl DeviceCatalogIngress {
    /// A sibling's catalog request is refused unless both devices hold the same manifest. One
    /// that names a manifest this device does not know comes from a sibling that is ahead --
    /// it saw a device paired or revoked that this device has not -- and every push it tries
    /// is refused the same way until this device pulls; so this device pulls now
    /// (`HubApp::wake_account_sync_from_sibling`). A sibling that is behind names a manifest
    /// this device holds, and refreshes from it on its own. Only a request a device of the
    /// current manifest signed wakes at once; any other (a device paired after it, or anyone
    /// claiming the account) wakes at most once a minute.
    fn wake_if_sibling_ahead(&self, request: &CatalogRequest) {
        let unsigned = &request.unsigned;
        if unsigned.account_id != self.local_manifest.id_body.account_id
            || !matches!(
                self.app
                    .store()
                    .manifests()
                    .get_trusted(unsigned.account_id, unsigned.requester_manifest_id),
                Ok(None)
            )
        {
            return;
        }
        let signed_by_sibling = self
            .app
            .store()
            .account_views()
            .load_current_checkpoint(unsigned.account_id)
            .ok()
            .flatten()
            .is_some_and(|checkpoint| {
                active_device(
                    &checkpoint.snapshot.id_body.manifest,
                    unsigned.requester_device_id,
                    unsigned.requester_device_generation,
                )
                .is_ok_and(|requester| {
                    requester.iroh_endpoint_id == unsigned.initiator_endpoint_id
                        && verify_catalog_request_signature(requester.signing_public_key, request)
                            .is_ok()
                })
            });
        if signed_by_sibling {
            self.app.wake_account_sync_from_sibling(unsigned.account_id);
        } else {
            self.app
                .wake_account_sync_for_unverified_copy(unsigned.account_id);
        }
    }
}

fn validate_request_authority(
    request: &CatalogRequest,
    carrier: &ManifestAuthorityCarrier,
    pages: &[ManifestAuthorityPage],
    current_manifest: &hub_core::manifest::DeviceManifest,
) -> Result<(), DeviceCatalogError> {
    let binding = &carrier.binding.unsigned;
    if binding.subject != ManifestAuthoritySubject::Catalog(request.request_id)
        || binding.signer_device_id != request.unsigned.requester_device_id
        || binding.signer_device_generation != request.unsigned.requester_device_generation
        || binding.commitment.account_id != request.unsigned.account_id
        || binding.commitment.target_manifest_id != request.unsigned.requester_manifest_id
    {
        return Err(DeviceCatalogError::Unauthorized);
    }
    if binding.commitment.target_manifest_generation != current_manifest.id_body.generation
        || binding.commitment.target_governance_heads != current_manifest.id_body.governance_heads
    {
        return Err(DeviceCatalogError::Unauthorized);
    }
    let signer = active_device(
        current_manifest,
        binding.signer_device_id,
        binding.signer_device_generation,
    )?;
    verify_manifest_authority_binding_signature(signer.signing_public_key, &carrier.binding)?;
    if carrier.requires_pages() == pages.is_empty() {
        return Err(DeviceCatalogError::Unauthorized);
    }
    Ok(())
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
        let authority = crate::CurrentManifestAuthority::from_manifest_and_operations(
            local.manifest,
            local.proof.governance_operations.into_inner(),
        )?;
        self.fetch_with_authority(
            endpoint,
            destination,
            local_device,
            &authority,
            responder_device_id,
            responder_device_generation,
            entropy,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn fetch_with_authority<E: EntropySource>(
        &self,
        endpoint: &IrohEndpoint,
        destination: IrohEndpointAddr,
        local_device: &DeviceKeyBundle,
        local_authority: &crate::CurrentManifestAuthority,
        responder_device_id: DeviceId,
        responder_device_generation: u32,
        entropy: &mut E,
    ) -> Result<FetchedDeviceCatalog, DeviceCatalogError> {
        let account_id = local_authority.manifest().id_body.account_id;
        let before = self
            .app
            .store()
            .governance()
            .persisted_frontier_token(account_id)?;
        ensure_governance_frontier(
            self.app,
            account_id,
            local_authority
                .governance()
                .reduction()
                .governance_heads
                .as_slice(),
        )?;
        let current_manifest = local_authority.manifest();
        let summaries = initial_peer_governance_summaries(self.app, local_authority)?;
        require_device(current_manifest, local_device)?;
        let requester = active_device(
            current_manifest,
            local_device.device_id(),
            local_device.generation(),
        )?;
        let responder = active_device(
            current_manifest,
            responder_device_id,
            responder_device_generation,
        )?;
        let destination_id = IrohEndpointId::from_bytes(*destination.id.as_bytes());
        if responder.iroh_endpoint_id != destination_id {
            return Err(DeviceCatalogError::Unauthorized);
        }
        let mut nonce = [0_u8; 32];
        entropy.fill(&mut nonce)?;
        let request = sign_catalog_request_with_summary_budget(
            local_device,
            CatalogRequestUnsigned {
                version: WireVersion::new(),
                account_id: current_manifest.id_body.account_id,
                requester_device_id: local_device.device_id(),
                requester_device_generation: local_device.generation(),
                requester_manifest_id: current_manifest.manifest_id,
                initiator_endpoint_id: requester.iroh_endpoint_id,
                responder_endpoint_id: destination_id,
                request_nonce: CatalogRequestNonce::from_bytes(nonce),
                peer_governance_summaries: summaries.clone(),
                limit: 256,
            },
            MAX_CATALOG_SELECTED_BODY_BYTES,
        )?;
        let authority = local_authority.for_catalog_request(local_device, request.request_id)?;
        let known_profiles = contact_profiles::known_revisions(self.app, account_id);
        let (pages, profile_cards) = self
            .client
            .fetch_with_profiles(
                endpoint,
                destination,
                &request,
                &authority.carrier,
                &authority.pages,
                known_profiles,
            )
            .await?;
        let mut entries = Vec::new();
        let mut manifests = Vec::new();
        let mut hub_cards = Vec::new();
        if !pages.last().is_some_and(|page| page.unsigned.complete) {
            return Err(DeviceCatalogError::InvalidPagination);
        }
        let response_summaries = assemble_catalog_peer_governance_summaries(account_id, &pages)
            .map_err(|_| DeviceCatalogError::InvalidPagination)?;
        for page in &pages {
            if page.unsigned.responder_device_id != responder_device_id
                || page.unsigned.responder_device_generation != responder_device_generation
                || page.unsigned.responder_manifest_id != current_manifest.manifest_id
            {
                return Err(DeviceCatalogError::Unauthorized);
            }
            verify_catalog_page_signature(responder.signing_public_key, page)?;
            entries.extend(page.unsigned.entries.as_slice().iter().cloned());
            manifests.extend(page.unsigned.manifests.as_slice().iter().cloned());
            hub_cards.extend(page.unsigned.hub_cards.as_slice().iter().cloned());
        }
        let refresh_requirements = retain_remote_ahead(
            plan_refreshes(summaries.as_slice(), response_summaries.as_slice()),
            |peer_account, targets| {
                Ok(local_holds_peer_target(
                    self.app,
                    account_id,
                    peer_account,
                    targets,
                )?)
            },
        )?;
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
            profile_cards: contact_profiles::decode_cards(profile_cards),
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
        session_id: hub_core::ids::PairingSessionId,
        fetched: &FetchedDeviceCatalog,
        local_authority: &crate::CurrentManifestAuthority,
    ) -> Result<(), DeviceCatalogError> {
        let request = &fetched.evidence.request.unsigned;
        require_unchanged_authority(
            self.app,
            local_authority,
            request.account_id,
            request.requester_manifest_id,
        )?;
        let manifest = local_authority.manifest();
        let requester = active_device(
            manifest,
            request.requester_device_id,
            request.requester_device_generation,
        )?;
        let responder_page = fetched
            .evidence
            .pages
            .first()
            .ok_or(DeviceCatalogError::InvalidPagination)?;
        let responder = active_device(
            manifest,
            responder_page.unsigned.responder_device_id,
            responder_page.unsigned.responder_device_generation,
        )?;
        if requester.iroh_endpoint_id != request.initiator_endpoint_id
            || responder.iroh_endpoint_id != request.responder_endpoint_id
        {
            return Err(DeviceCatalogError::Unauthorized);
        }
        self.app
            .store()
            .pairing_catch_up()
            .record(session_id, &fetched.evidence)?;
        Ok(())
    }

    pub fn install_historical_manifests(
        &self,
        fetched: &FetchedDeviceCatalog,
        local_authority: &crate::CurrentManifestAuthority,
    ) -> Result<(), DeviceCatalogError> {
        require_unchanged_authority(
            self.app,
            local_authority,
            fetched.account_id(),
            fetched.requester_manifest_id(),
        )?;
        install_local_historical_manifests(self.app, local_authority, fetched.manifests())?;
        // R-SYNC-3: a catalog ships no peer's manifests. Each relationship peer's earlier
        // manifests are a pure function of its governance, which this pass refreshed, so they
        // are derived here and trusted under the current one.
        // One peer whose closure is missing, stale or invalid here is skipped: the others
        // still install, and a later pass retries it. Only a store fault stops the pass.
        for summary in fetched.peer_governance_summaries() {
            if summary.target_manifest_id.is_none() {
                continue;
            }
            let Some(snapshot) = self
                .app
                .store()
                .peer_governance()
                .snapshot(fetched.account_id(), summary.peer_account)?
                .filter(|snapshot| !snapshot.frontier.refresh_required)
            else {
                tracing::debug!(
                    peer = ?summary.peer_account,
                    "device catalog: no current closure for a peer's manifest history"
                );
                continue;
            };
            let hash = snapshot.frontier.evidence_set_hash;
            if self.app.summary_targets.history_installed(hash) {
                continue;
            }
            match install_peer_history(self.app, summary.peer_account, &snapshot.operations) {
                Ok(()) => self.app.summary_targets.mark_history_installed(hash),
                Err(error @ DeviceCatalogError::ManifestStore(_)) => return Err(error),
                Err(error) => tracing::debug!(
                    peer = ?summary.peer_account,
                    %error,
                    "device catalog: a peer's manifest history was not installed"
                ),
            }
        }
        Ok(())
    }
}

/// Derives and trusts the earlier manifests of the peer whose stored closure is `operations`.
fn install_peer_history(
    app: &HubApp,
    peer: AccountId,
    operations: &[hub_core::governance::GovernanceEnvelope],
) -> Result<(), DeviceCatalogError> {
    let governance = validate_complete_governance(peer, operations)?;
    let current = governance.authority_snapshot()?.manifest().clone();
    let history = hub_viewbase::historical_manifests(&governance, operations);
    install_historical_manifest_group(app, &current, operations, &history)
}

fn install_local_historical_manifests(
    app: &HubApp,
    local_authority: &crate::CurrentManifestAuthority,
    manifests: &[hub_core::manifest::DeviceManifest],
) -> Result<(), DeviceCatalogError> {
    let anchor_manifest_id = local_authority.manifest().manifest_id;
    let mut catalog = local_authority.catalog().clone();
    for manifest in manifests {
        if manifest.manifest_id == anchor_manifest_id {
            return Err(DeviceCatalogError::Unauthorized);
        }
        catalog.validate_and_insert_from_trusted_anchor(manifest, anchor_manifest_id)?;
        let validated = catalog
            .validated_manifest(manifest.manifest_id)
            .ok_or(DeviceCatalogError::Unauthorized)?;
        app.store().manifests().put_trusted(&validated)?;
    }
    Ok(())
}

fn install_historical_manifest_group(
    app: &HubApp,
    current: &hub_core::manifest::DeviceManifest,
    operations: &[hub_core::governance::GovernanceEnvelope],
    manifests: &[hub_core::manifest::DeviceManifest],
) -> Result<(), DeviceCatalogError> {
    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(current, operations)?;
    for manifest in manifests {
        if manifest.manifest_id == current.manifest_id {
            return Err(DeviceCatalogError::Unauthorized);
        }
        catalog.validate_and_insert_from_trusted_anchor(manifest, current.manifest_id)?;
        let validated = catalog
            .validated_manifest(manifest.manifest_id)
            .ok_or(DeviceCatalogError::Unauthorized)?;
        app.store().manifests().put_trusted(&validated)?;
    }
    Ok(())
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
    build_catalog_pages_with_budget(
        request,
        entries,
        manifests,
        hub_cards,
        summaries,
        catalog_id,
        manifest_id,
        local_device,
        MAX_CATALOG_SELECTED_BODY_BYTES,
    )
}

fn sign_catalog_request_with_summary_budget(
    device: &DeviceKeyBundle,
    mut unsigned: CatalogRequestUnsigned,
    byte_budget: usize,
) -> Result<CatalogRequest, DeviceCatalogError> {
    if byte_budget > MAX_CATALOG_SELECTED_BODY_BYTES {
        return Err(DeviceCatalogError::InvalidPagination);
    }
    // CatalogRequest adds its v1 version (1 byte), fixed request id (32), and
    // signature (64) to the unsigned encoding. Size before signing so a future
    // oversized list cannot fail at the canonical signing boundary.
    let bytes = postcard::experimental::serialized_size(&unsigned)
        .map_err(|_| DeviceCatalogError::InvalidPagination)?;
    if bytes
        .checked_add(1 + 32 + 64)
        .is_none_or(|size| size > byte_budget)
    {
        unsigned.peer_governance_summaries = BoundedVec::new(Vec::new())?;
    }
    let request = device.sign_catalog_request(unsigned)?;
    if encode_canonical_body(&request)?.len() > byte_budget {
        return Err(DeviceCatalogError::InvalidPagination);
    }
    Ok(request)
}

#[allow(clippy::too_many_arguments)]
fn build_catalog_pages_with_budget(
    request: &CatalogRequest,
    entries: &[CatalogEntry],
    manifests: &[hub_core::manifest::DeviceManifest],
    hub_cards: &[HubCard],
    summaries: &PeerGovernanceSummaries,
    catalog_id: hub_core::ids::CatalogId,
    manifest_id: hub_core::ids::ManifestId,
    local_device: &DeviceKeyBundle,
    byte_budget: usize,
) -> Result<Vec<CatalogPage>, DeviceCatalogError> {
    if byte_budget > MAX_CATALOG_SELECTED_BODY_BYTES {
        return Err(DeviceCatalogError::InvalidPagination);
    }
    let data_empty = entries.is_empty() && manifests.is_empty() && hub_cards.is_empty();
    let empty_summaries = BoundedVec::new(Vec::new())?;
    if data_empty && summaries.is_empty() {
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
            byte_budget,
        )
        .ok_or(DeviceCatalogError::InvalidPagination)
        .map(|page| vec![page]);
    }

    let limit = usize::from(request.unsigned.limit);
    let mut pages = Vec::new();
    let mut summary_start = 0;
    while summary_start < summaries.len() {
        let mut low = summary_start + 1;
        let mut high = summaries.len();
        let mut best = None;
        while low <= high {
            let end = low + (high - low) / 2;
            let chunk = BoundedVec::new(summaries.as_slice()[summary_start..end].to_vec())?;
            if let Some(page) = make_catalog_page(
                request,
                &[],
                &[],
                &[],
                &chunk,
                catalog_id,
                manifest_id,
                local_device,
                pages.len(),
                data_empty && end == summaries.len(),
                byte_budget,
            ) {
                best = Some((end, page));
                low = end + 1;
            } else {
                high = end - 1;
            }
        }
        let (end, page) = best.ok_or(DeviceCatalogError::InvalidPagination)?;
        pages.push(page);
        summary_start = end;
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
                &empty_summaries,
                catalog_id,
                manifest_id,
                local_device,
                pages.len(),
                end == manifests.len() && hub_cards.is_empty() && entries.is_empty(),
                byte_budget,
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
                &empty_summaries,
                catalog_id,
                manifest_id,
                local_device,
                pages.len(),
                end == hub_cards.len() && entries.is_empty(),
                byte_budget,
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
                &empty_summaries,
                catalog_id,
                manifest_id,
                local_device,
                pages.len(),
                end == entries.len(),
                byte_budget,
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
    byte_budget: usize,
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
        peer_governance_summaries: summaries.clone(),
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
    if encode_canonical_body(&page).ok()?.len() > byte_budget {
        return None;
    }
    Some(page)
}

pub(crate) fn manifest_and_summaries_from_prepared(
    app: &HubApp,
    prepared: &crate::account_view_publication::PreparedAccountViewPublication,
) -> Result<(hub_core::manifest::DeviceManifest, PeerGovernanceSummaries), DeviceCatalogError> {
    manifest_and_summaries_from_checkpoint(app, prepared.checkpoint.checkpoint())
}

fn initial_peer_governance_summaries(
    app: &HubApp,
    authority: &crate::CurrentManifestAuthority,
) -> Result<PeerGovernanceSummaries, DeviceCatalogError> {
    let Some(checkpoint) = app
        .store()
        .account_views()
        .load_current_checkpoint(authority.manifest().id_body.account_id)?
    else {
        let Some(prepared) =
            crate::account_view_publication::prepare_checkpoint_candidate_with_peer_governance(
                app.store(),
                authority.manifest().id_body.account_id,
            )?
        else {
            return Ok(BoundedVec::new(Vec::new())?);
        };
        let (manifest, summaries) = manifest_and_summaries_from_prepared(app, &prepared)?;
        if manifest != *authority.manifest() {
            return Err(DeviceCatalogError::AuthorityChanged);
        }
        return Ok(summaries);
    };
    if checkpoint.snapshot.id_body.manifest != *authority.manifest() {
        return Err(DeviceCatalogError::AuthorityChanged);
    }
    manifest_and_summaries_from_checkpoint(app, &checkpoint).map(|(_, summaries)| summaries)
}

fn current_checkpoint_or_rebuild(
    app: &HubApp,
    account_id: AccountId,
) -> Result<hub_core::account_view::AccountViewCheckpoint, DeviceCatalogError> {
    if let Some(checkpoint) = app
        .store()
        .account_views()
        .load_current_checkpoint(account_id)?
    {
        return Ok(checkpoint);
    }
    Ok(app.rebuild_account_view(account_id)?)
}

pub(crate) fn manifest_and_summaries_from_checkpoint(
    app: &HubApp,
    checkpoint: &hub_core::account_view::AccountViewCheckpoint,
) -> Result<(hub_core::manifest::DeviceManifest, PeerGovernanceSummaries), DeviceCatalogError> {
    let summaries = checkpoint
        .frontier
        .peer_governance
        .as_slice()
        .iter()
        .map(|frontier| peer_governance_summary(app, frontier))
        .collect::<Result<Vec<_>, _>>()?;
    Ok((
        checkpoint.snapshot.id_body.manifest.clone(),
        BoundedVec::new(summaries)?,
    ))
}

fn accepted_contacts(
    checkpoint: &hub_core::account_view::AccountViewCheckpoint,
) -> BTreeSet<AccountId> {
    checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .filter(|contact| contact.state == hub_core::wire::ContactState::ACCEPTED)
        .map(|contact| contact.peer_account)
        .collect()
}

fn peer_governance_summary(
    app: &HubApp,
    frontier: &hub_core::peer_governance::PeerGovernanceFrontier,
) -> Result<PeerGovernanceSummary, DeviceCatalogError> {
    let target = if frontier.refresh_required {
        None
    } else {
        // A closure that does not validate here, or that moved since the checkpoint, is
        // summarized as one this device must refresh; only a store fault fails the catalog.
        match app
            .summary_targets
            .target(frontier.evidence_set_hash, || summary_target(app, frontier))
        {
            Ok(target) => Some(target),
            Err(error @ DeviceCatalogError::PeerGovernanceStore(_)) => return Err(error),
            Err(error) => {
                tracing::debug!(
                    peer = ?frontier.peer_account,
                    %error,
                    "device catalog: a peer's summary target is unavailable"
                );
                None
            }
        }
    };
    let (target_manifest_id, target_governance_op_ids) = match target {
        Some(target) => (Some(target.manifest_id), target.governance_heads),
        None => (None, hub_core::governance::GovernanceRefs::new(Vec::new())?),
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

/// What `frontier`'s stored closure reduces to, validated in full; the summary cache keeps it.
fn summary_target(
    app: &HubApp,
    frontier: &hub_core::peer_governance::PeerGovernanceFrontier,
) -> Result<SummaryTarget, DeviceCatalogError> {
    let snapshot = app
        .store()
        .peer_governance()
        .snapshot(frontier.local_account, frontier.peer_account)?
        .filter(|snapshot| snapshot.frontier == *frontier)
        .ok_or(DeviceCatalogError::InvalidPeerGovernanceTarget)?;
    let authority =
        hub_viewbase::validate_complete_governance(frontier.peer_account, &snapshot.operations)?
            .authority_snapshot()?;
    Ok(SummaryTarget {
        manifest_id: authority.manifest().manifest_id,
        governance_heads: authority.manifest().id_body.governance_heads.clone(),
    })
}

/// The fetch was made under `local_authority`, which is still this account's: same account and
/// manifest, and no governance stored since.
fn require_unchanged_authority(
    app: &HubApp,
    local_authority: &crate::CurrentManifestAuthority,
    account_id: AccountId,
    manifest_id: ManifestId,
) -> Result<(), DeviceCatalogError> {
    if local_authority.manifest().id_body.account_id != account_id
        || local_authority.manifest().manifest_id != manifest_id
    {
        return Err(DeviceCatalogError::AuthorityChanged);
    }
    ensure_governance_frontier(
        app,
        account_id,
        local_authority
            .governance()
            .reduction()
            .governance_heads
            .as_slice(),
    )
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
    /// Test round #13: contacts' signed profile cards the sibling sent, not yet verified here.
    profile_cards: Vec<hub_core::profile_card::ProfileCard>,
    peer_governance_summaries: Vec<PeerGovernanceSummary>,
    refresh_requirements: Vec<PeerGovernanceRefreshRequirement>,
    evidence: PairingCatchUpEvidence,
}

impl FetchedDeviceCatalog {
    #[must_use]
    pub fn profile_cards(&self) -> &[hub_core::profile_card::ProfileCard] {
        &self.profile_cards
    }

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

/// Drops each requirement whose remote target this device already holds. That sibling is
/// behind for the peer, and fetching its older closure could only fail; it pulls from this
/// side on its own pass.
fn retain_remote_ahead(
    requirements: Vec<PeerGovernanceRefreshRequirement>,
    mut holds: impl FnMut(AccountId, &[GovernanceOpId]) -> Result<bool, DeviceCatalogError>,
) -> Result<Vec<PeerGovernanceRefreshRequirement>, DeviceCatalogError> {
    let mut retained = Vec::with_capacity(requirements.len());
    for requirement in requirements {
        if let Some(remote) = requirement.remote.as_ref()
            && remote.target_manifest_id.is_some()
            && holds(
                requirement.peer_account,
                remote.target_governance_op_ids.as_slice(),
            )?
        {
            continue;
        }
        retained.push(requirement);
    }
    Ok(retained)
}

/// Whether this device's settled closure for `peer_account` already holds every target
/// operation. A closure is complete, so holding the heads means holding their history.
pub(crate) fn local_holds_peer_target(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
    targets: &[GovernanceOpId],
) -> Result<bool, hub_store::PeerGovernanceStoreError> {
    let Some(snapshot) = app
        .store()
        .peer_governance()
        .snapshot(local_account, peer_account)?
    else {
        return Ok(false);
    };
    if snapshot.frontier.refresh_required {
        return Ok(false);
    }
    let held = snapshot
        .operations
        .iter()
        .map(|operation| operation.unsigned.governance_op_id)
        .collect::<BTreeSet<_>>();
    Ok(holds_every_target(&held, targets))
}

pub(crate) fn holds_every_target(
    held: &BTreeSet<GovernanceOpId>,
    targets: &[GovernanceOpId],
) -> bool {
    !targets.is_empty() && targets.iter().all(|target| held.contains(target))
}

#[derive(Debug, thiserror::Error)]
pub enum DeviceCatalogError {
    #[error(transparent)]
    ManifestAuthority(#[from] crate::ManifestAuthorityError),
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
    AccountViewCheckpoint(#[from] hub_store::AccountViewCheckpointStoreError),
    #[error(transparent)]
    GovernanceStore(#[from] hub_store::GovernanceStoreError),
    #[error(transparent)]
    Network(#[from] hub_net::DeviceCatalogClientError),
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
    #[error(transparent)]
    PairingCatchUp(Box<hub_store::PairingCatchUpStoreError>),
    #[error(transparent)]
    ManifestStore(#[from] hub_store::ManifestStoreError),
    #[error(transparent)]
    ManifestCatalog(#[from] hub_viewbase::ManifestCatalogError),
    #[error(transparent)]
    Rebuild(#[from] crate::AccountRebuildError),
    #[error(transparent)]
    RebuildAccountView(#[from] crate::RebuildAccountViewError),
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
    #[error("device catalog requester's account manifest is not this device's current one")]
    RequesterManifestNotCurrent,
    #[error("device catalog pagination or final snapshot is invalid")]
    InvalidPagination,
    #[error("device catalog peer-governance target is unavailable or stale")]
    InvalidPeerGovernanceTarget,
    #[error("canonical account-core descriptor could not be constructed")]
    InvalidAccountCore,
    #[error(transparent)]
    HubCardStore(#[from] hub_store::HubCardStoreError),
}

impl From<hub_store::PairingCatchUpStoreError> for DeviceCatalogError {
    fn from(error: hub_store::PairingCatchUpStoreError) -> Self {
        Self::PairingCatchUp(Box::new(error))
    }
}

impl DeviceCatalogError {
    /// The stable diagnostic code of this error, as account sync reports it.
    #[must_use]
    pub fn as_code(&self) -> &'static str {
        use hub_net::DeviceCatalogClientError;

        match self {
            Self::Network(DeviceCatalogClientError::Connect(_)) => "network_connect",
            Self::Network(DeviceCatalogClientError::Stream(_)) => "network_stream",
            Self::Network(DeviceCatalogClientError::Frame(_)) => "network_frame",
            Self::Network(DeviceCatalogClientError::Resource(_)) => "network_resource",
            Self::Network(DeviceCatalogClientError::Body(_)) => "network_body",
            Self::Network(DeviceCatalogClientError::InvalidAuthority) => {
                "network_invalid_authority"
            }
            Self::Network(DeviceCatalogClientError::Timeout) => "network_timeout",
            Self::Network(DeviceCatalogClientError::InvalidPagination) => {
                "network_invalid_pagination"
            }
            Self::AuthorityChanged => "authority_changed",
            Self::Unauthorized => "unauthorized",
            Self::RequesterManifestNotCurrent => "manifest_not_current",
            Self::InvalidPagination => "invalid_pagination",
            Self::InvalidPeerGovernanceTarget => "invalid_peer_governance_target",
            Self::InvalidAccountCore => "invalid_account_core",
            Self::Store(_) => "document_store",
            Self::AccountView(_) => "account_view",
            Self::AccountViewCheckpoint(_) => "account_view_checkpoint",
            Self::GovernanceStore(_) => "governance_store",
            Self::PairingCatchUp(_) => "pairing_catch_up",
            Self::ManifestStore(_) => "manifest_store",
            Self::PeerGovernanceStore(_) => "peer_governance_store",
            Self::ManifestAuthority(_)
            | Self::Canonical(_)
            | Self::FriendIngress(_)
            | Self::Crypto(_)
            | Self::Limit(_)
            | Self::Shape(_)
            | Self::Descriptor(_)
            | Self::Entropy(_)
            | Self::ManifestCatalog(_)
            | Self::Rebuild(_)
            | Self::RebuildAccountView(_)
            | Self::CompleteGovernance(_)
            | Self::GovernanceManifest(_)
            | Self::HubCardStore(_) => "local_validation",
        }
    }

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

    /// Whether a reachable source declined the exchange or answered nothing this device can
    /// use: it ends a request it does not admit -- one under another manifest than its own
    /// current one, as when either side's governance moved on -- without an answer, or its
    /// answer does not match this device's manifest. Nothing of its answer is kept; another
    /// source, or the same one once governance converged, may still answer.
    #[must_use]
    pub fn source_declined(&self) -> bool {
        match self {
            Self::Network(
                hub_net::DeviceCatalogClientError::Connect(_)
                | hub_net::DeviceCatalogClientError::Timeout,
            ) => false,
            Self::Network(_) | Self::Unauthorized | Self::InvalidPagination => true,
            _ => false,
        }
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
        ids::{MailboxInboxId, ManifestAuthorityEvidenceSetHash, PeerGovernanceEvidenceSetHash},
        manifest::{
            DirectAddresses, GovernanceProofOperations, ManifestGovernanceProof,
            ManifestProofBytes, RelayUrls,
        },
        manifest_authority::{
            ManifestAuthorityBindingUnsigned, ManifestAuthorityCarrier,
            ManifestAuthorityCommitment, ManifestAuthoritySubject,
        },
        wire::FriendSubmissionSecret,
    };
    use hub_crypto::{AccountMnemonic, EntropyError, EntropySource};

    use super::*;
    use crate::{AccountInitializationOutcome, InitialVaultProtector};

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

    #[test]
    fn summary_pages_split_by_bytes_and_request_fallback_keeps_local_planning() {
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(20)).unwrap();
        let account = AccountId::from_bytes([11; 32]);
        let manifest = ManifestId::from_bytes([12; 32]);
        let summaries =
            BoundedVec::new((20..36).map(|peer| summary(peer, peer)).collect()).unwrap();
        let unsigned = CatalogRequestUnsigned {
            version: WireVersion::new(),
            account_id: account,
            requester_device_id: device.device_id(),
            requester_device_generation: 1,
            requester_manifest_id: manifest,
            initiator_endpoint_id: IrohEndpointId::from_bytes([13; 32]),
            responder_endpoint_id: IrohEndpointId::from_bytes([14; 32]),
            request_nonce: CatalogRequestNonce::from_bytes([15; 32]),
            peer_governance_summaries: summaries.clone(),
            limit: 256,
        };
        let default_request = sign_catalog_request_with_summary_budget(
            &device,
            unsigned.clone(),
            MAX_CATALOG_SELECTED_BODY_BYTES,
        )
        .unwrap();
        assert_eq!(
            default_request.unsigned.peer_governance_summaries,
            summaries
        );
        let request = sign_catalog_request_with_summary_budget(&device, unsigned, 1500).unwrap();
        assert!(request.unsigned.peer_governance_summaries.is_empty());
        assert!(encode_canonical_body(&request).unwrap().len() <= 1500);
        let catalog_id = derive_catalog_id(&CatalogIdBody {
            version: WireVersion::new(),
            account_id: account,
            entries: BoundedVec::new(vec![]).unwrap(),
            manifest_refs: BoundedVec::new(vec![]).unwrap(),
            hub_card_refs: BoundedVec::new(vec![]).unwrap(),
            peer_governance_summaries: summaries.clone(),
        })
        .unwrap();
        let pages = build_catalog_pages_with_budget(
            &request,
            &[],
            &[],
            &[],
            &summaries,
            catalog_id,
            manifest,
            &device,
            1500,
        )
        .unwrap();
        assert!(pages.len() > 1);
        for (index, page) in pages.iter().enumerate() {
            assert_eq!(page.unsigned.page_index, index as u32);
            assert_eq!(page.unsigned.complete, index + 1 == pages.len());
            assert!(!page.unsigned.peer_governance_summaries.is_empty());
            assert!(encode_canonical_body(page).unwrap().len() <= 1500);
            verify_catalog_page_signature(device.signing_key().public_key(), page).unwrap();
        }
        let assembled = assemble_catalog_peer_governance_summaries(account, &pages).unwrap();
        assert_eq!(assembled, summaries);
        assert!(
            plan_refreshes(summaries.as_slice(), assembled.as_slice()).is_empty(),
            "identical remote targets need no refresh when the full local list is retained"
        );
        assert_eq!(
            plan_refreshes(
                request.unsigned.peer_governance_summaries.as_slice(),
                assembled.as_slice()
            )
            .len(),
            16,
            "using the truncated wire list as local evidence would refresh every target"
        );
        let default = build_catalog_pages(
            &request,
            &[],
            &[],
            &[],
            &summaries,
            catalog_id,
            manifest,
            &device,
        )
        .unwrap();
        assert_eq!(default.len(), 1);
        assert!(
            build_catalog_pages_with_budget(
                &request,
                &[],
                &[],
                &[],
                &summaries,
                catalog_id,
                manifest,
                &device,
                MAX_CATALOG_SELECTED_BODY_BYTES + 1
            )
            .is_err()
        );
    }

    fn test_manifest(mnemonic: &str, value: u8) -> hub_core::manifest::DeviceManifest {
        let root = AccountMnemonic::import(mnemonic)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut PatternEntropy(value)).unwrap();
        let authorization = root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes([value.wrapping_add(1); 32]),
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

    /// R-SYNC-4/R-SYNC-5: a peer met without a relationship -- a Space member's closure the
    /// session handshake persists -- stays out of the account evidence, so the stored
    /// checkpoint stays current and the catalog summarizes no such peer.
    #[test]
    fn non_relationship_peer_closure_keeps_checkpoint_current() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        let password = hub_crypto::VaultPassword::new("device-catalog-checkpoint-test");
        let AccountInitializationOutcome::Ready(initialized) = app
            .create_seeded_account_fixture(
                "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
                InitialVaultProtector::Password(&password),
            )
            .unwrap()
        else {
            panic!("fresh store must create account");
        };
        let account_id = initialized.identity().account_id();
        let initial = app
            .store()
            .account_views()
            .load_current_checkpoint(account_id)
            .unwrap()
            .unwrap();

        let peer_root = AccountMnemonic::import(
            "legal winner thank year wave sausage worth useful legal winner thank yellow",
        )
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
        let peer_device = DeviceKeyBundle::generate(1, &mut PatternEntropy(151)).unwrap();
        let peer_authorization = peer_root
            .authorize_device(
                &peer_device,
                IrohEndpointId::from_bytes([152; 32]),
                MailboxInboxId::from_bytes([153; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        app.store()
            .peer_governance()
            .merge_verified_closure(account_id, peer_root.account_id(), &[peer_authorization])
            .unwrap();

        assert_eq!(
            app.store()
                .account_views()
                .load_current_checkpoint(account_id)
                .unwrap(),
            Some(initial.clone())
        );
        assert_eq!(
            current_checkpoint_or_rebuild(&app, account_id).unwrap(),
            initial
        );
        let authority = app.current_manifest_authority(account_id).unwrap();
        assert!(
            initial_peer_governance_summaries(&app, &authority)
                .unwrap()
                .is_empty()
        );
        let (manifest, summaries) = manifest_and_summaries_from_checkpoint(&app, &initial).unwrap();
        assert_eq!(manifest, initial.snapshot.id_body.manifest);
        assert!(summaries.is_empty());
    }

    #[test]
    fn catalog_authority_subject_and_signer_fail_closed_before_proof_use() {
        let manifest = test_manifest(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
            11,
        );
        let requester = DeviceKeyBundle::generate(1, &mut PatternEntropy(21)).unwrap();
        let other = DeviceKeyBundle::generate(1, &mut PatternEntropy(31)).unwrap();
        let unsigned = CatalogRequestUnsigned {
            version: WireVersion::new(),
            account_id: manifest.id_body.account_id,
            requester_device_id: requester.device_id(),
            requester_device_generation: requester.generation(),
            requester_manifest_id: manifest.manifest_id,
            initiator_endpoint_id: IrohEndpointId::from_bytes([41; 32]),
            responder_endpoint_id: IrohEndpointId::from_bytes([42; 32]),
            request_nonce: hub_core::wire::CatalogRequestNonce::from_bytes([43; 32]),
            peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
            limit: 1,
        };
        let request = CatalogRequest {
            version: WireVersion::new(),
            request_id: hub_core::device_catalog::derive_catalog_request_id(&unsigned).unwrap(),
            unsigned,
            device_signature: hub_core::wire::Ed25519Signature::from_bytes([44; 64]),
        };
        let commitment = ManifestAuthorityCommitment {
            version: WireVersion::new(),
            account_id: manifest.id_body.account_id,
            target_manifest_id: manifest.manifest_id,
            target_manifest_generation: manifest.id_body.generation,
            target_governance_heads: manifest.id_body.governance_heads.clone(),
            evidence_set_hash: ManifestAuthorityEvidenceSetHash::from_bytes([45; 32]),
            operation_count: 1,
            aggregate_closure_byte_count: 1,
        };
        let wrong_subject = requester
            .sign_manifest_authority_binding(ManifestAuthorityBindingUnsigned {
                version: WireVersion::new(),
                subject: ManifestAuthoritySubject::Catalog(
                    hub_core::ids::CatalogRequestId::from_bytes([46; 32]),
                ),
                signer_device_id: requester.device_id(),
                signer_device_generation: requester.generation(),
                commitment: commitment.clone(),
            })
            .unwrap();
        let wrong_signer = other
            .sign_manifest_authority_binding(ManifestAuthorityBindingUnsigned {
                version: WireVersion::new(),
                subject: ManifestAuthoritySubject::Catalog(request.request_id),
                signer_device_id: other.device_id(),
                signer_device_generation: other.generation(),
                commitment,
            })
            .unwrap();
        for binding in [wrong_subject, wrong_signer] {
            let carrier = ManifestAuthorityCarrier {
                version: WireVersion::new(),
                binding,
                inline_manifest_proof: None,
            };
            assert!(matches!(
                validate_request_authority(&request, &carrier, &[], &manifest),
                Err(DeviceCatalogError::Unauthorized)
            ));
        }
    }

    /// App-content #1/#2: a request is checked before any page work, and only a request naming
    /// an unknown manifest wakes account sync: at once when a current device signed it, else
    /// at most once a minute.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn catalog_requests_are_authorized_first_and_only_a_signed_ahead_sibling_wakes_at_once() {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        let password = hub_crypto::VaultPassword::new("device-catalog-wake-test");
        let AccountInitializationOutcome::Ready(initialized) = app
            .create_seeded_account_fixture(
                "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
                InitialVaultProtector::Password(&password),
            )
            .unwrap()
        else {
            panic!("fresh store must create account");
        };
        let account_id = initialized.identity().account_id();
        let device = app
            .unlock_local_device_password(&password, 1)
            .unwrap()
            .into_shared_signing_device();
        let manifest = app
            .store()
            .account_views()
            .load_current_checkpoint(account_id)
            .unwrap()
            .unwrap()
            .snapshot
            .id_body
            .manifest;
        let endpoint = active_device(&manifest, device.device_id(), device.generation())
            .unwrap()
            .iroh_endpoint_id;
        let ingress = DeviceCatalogIngress::new_with_manifest(
            Arc::clone(&app),
            Arc::clone(&device),
            manifest.clone(),
        )
        .unwrap();
        let stranger = DeviceKeyBundle::generate(1, &mut PatternEntropy(90)).unwrap();
        let request = |signer: &DeviceKeyBundle, manifest_id: ManifestId, nonce: u8| {
            let unsigned = CatalogRequestUnsigned {
                version: WireVersion::new(),
                account_id,
                requester_device_id: signer.device_id(),
                requester_device_generation: signer.generation(),
                requester_manifest_id: manifest_id,
                initiator_endpoint_id: endpoint,
                responder_endpoint_id: endpoint,
                request_nonce: CatalogRequestNonce::from_bytes([nonce; 32]),
                peer_governance_summaries: BoundedVec::new(Vec::new()).unwrap(),
                limit: 1,
            };
            signer.sign_catalog_request(unsigned).unwrap()
        };
        let carrier = |request: &CatalogRequest| ManifestAuthorityCarrier {
            version: WireVersion::new(),
            binding: device
                .sign_manifest_authority_binding(ManifestAuthorityBindingUnsigned {
                    version: WireVersion::new(),
                    subject: ManifestAuthoritySubject::Catalog(request.request_id),
                    signer_device_id: device.device_id(),
                    signer_device_generation: device.generation(),
                    commitment: ManifestAuthorityCommitment {
                        version: WireVersion::new(),
                        account_id,
                        target_manifest_id: manifest.manifest_id,
                        target_manifest_generation: manifest.id_body.generation,
                        target_governance_heads: manifest.id_body.governance_heads.clone(),
                        evidence_set_hash: ManifestAuthorityEvidenceSetHash::from_bytes([7; 32]),
                        operation_count: 1,
                        aggregate_closure_byte_count: 1,
                    },
                })
                .unwrap(),
            inline_manifest_proof: None,
        };
        let wakes = app.subscribe_account_sync_wakes();
        let send = |peer: IrohEndpointId, request: CatalogRequest| {
            let carrier = carrier(&request);
            let ingress = &ingress;
            async move {
                ingress
                    .handle(
                        AuthenticatedTransportPeer::from_endpoint_id(peer),
                        request,
                        carrier,
                        Vec::new(),
                    )
                    .await
            }
        };
        let unknown = ManifestId::from_bytes([77; 32]);

        // Another endpoint than the request names: refused before anything else, no wake.
        let refused = send(
            IrohEndpointId::from_bytes([5; 32]),
            request(&device, unknown, 1),
        )
        .await;
        assert!(matches!(refused, Err(DeviceCatalogServiceError::Rejected)));
        assert_eq!(*wakes.borrow(), 0);
        assert_eq!(app.summary_targets.builds(), 0);

        // Unknown manifest, signed by a device this manifest does not hold, or not signed by
        // the device it names: one wake for both.
        let mut forged = request(&device, unknown, 3);
        forged.device_signature = hub_core::wire::Ed25519Signature::from_bytes([9; 64]);
        for unverified in [request(&stranger, unknown, 2), forged] {
            assert!(matches!(
                send(endpoint, unverified).await,
                Err(DeviceCatalogServiceError::ManifestNotCurrent)
            ));
        }
        assert_eq!(*wakes.borrow(), 1);

        // Unknown manifest signed by a current device: a sibling ahead, woken for every request.
        for nonce in [4, 5] {
            assert!(matches!(
                send(endpoint, request(&device, unknown, nonce)).await,
                Err(DeviceCatalogServiceError::ManifestNotCurrent)
            ));
        }
        assert_eq!(*wakes.borrow(), 3);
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
    fn offline_sibling_ahead_side_plans_no_refresh_for_held_targets() {
        // This device is ahead for peer 1 and behind for peer 2; it alone knows peer 3, and
        // the sibling's peer-4 closure is mid-refresh.
        let mut refreshing = summary(4, 40);
        refreshing.target_manifest_id = None;
        let local = [summary(1, 11), summary(2, 20), summary(3, 30)];
        let remote = [summary(1, 10), summary(2, 21), refreshing];
        let held = std::collections::BTreeMap::from([
            (
                AccountId::from_bytes([1; 32]),
                BTreeSet::from([
                    GovernanceOpId::from_bytes([10; 32]),
                    GovernanceOpId::from_bytes([11; 32]),
                ]),
            ),
            (
                AccountId::from_bytes([2; 32]),
                BTreeSet::from([GovernanceOpId::from_bytes([20; 32])]),
            ),
        ]);
        let mut asked = Vec::new();

        let plan = retain_remote_ahead(plan_refreshes(&local, &remote), |peer, targets| {
            asked.push(peer);
            Ok(held
                .get(&peer)
                .is_some_and(|held| holds_every_target(held, targets)))
        })
        .unwrap();

        assert_eq!(
            plan.iter()
                .map(|requirement| requirement.peer_account)
                .collect::<Vec<_>>(),
            vec![
                AccountId::from_bytes([2; 32]),
                AccountId::from_bytes([3; 32]),
                AccountId::from_bytes([4; 32]),
            ],
            "the side that is ahead never pulls the older target"
        );
        assert_eq!(
            asked,
            vec![
                AccountId::from_bytes([1; 32]),
                AccountId::from_bytes([2; 32])
            ]
        );
        assert!(!holds_every_target(&BTreeSet::new(), &[]));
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
        let authorization = root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes([101; 32]),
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
                iroh_endpoint_id: IrohEndpointId::from_bytes([101; 32]),
                route: None,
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
        let authorization = root
            .authorize_device(
                &device,
                endpoint_id,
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
        // R-SYNC-3: the same closure validates once; later serves read the cached target.
        assert_eq!(peer_governance_summary(&app, &frontier).unwrap(), summary);
        assert_eq!(app.summary_targets.builds(), 1);

        let stale = hub_core::peer_governance::PeerGovernanceFrontier {
            refresh_required: true,
            ..frontier
        };
        let summary = peer_governance_summary(&app, &stale).unwrap();
        assert_eq!(summary.target_manifest_id, None);
        assert!(summary.target_governance_op_ids.is_empty());

        // App-content #7: a closure that moved since the checkpoint named it no longer
        // fails the catalog; it is summarized as one this device must refresh.
        let moved = hub_core::peer_governance::PeerGovernanceFrontier {
            evidence_set_hash: PeerGovernanceEvidenceSetHash::from_bytes([44; 32]),
            ..frontier.clone()
        };
        let summary = peer_governance_summary(&app, &moved).unwrap();
        assert_eq!(summary.target_manifest_id, None);
        assert!(summary.target_governance_op_ids.is_empty());

        // An installed closure's history is not installed again; an uncached one is not marked.
        assert!(
            !app.summary_targets
                .history_installed(frontier.evidence_set_hash)
        );
        app.summary_targets
            .mark_history_installed(frontier.evidence_set_hash);
        assert!(
            app.summary_targets
                .history_installed(frontier.evidence_set_hash)
        );
        app.summary_targets
            .mark_history_installed(moved.evidence_set_hash);
        assert!(
            !app.summary_targets
                .history_installed(moved.evidence_set_hash)
        );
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
    fn manifest_pagination_cursor_follows_own_manifests() {
        let local = test_manifest(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
            60,
        );
        let earlier = test_manifest(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
            70,
        );
        let peer = test_manifest(
            "legal winner thank year wave sausage worth useful legal winner thank yellow",
            75,
        );
        let mut manifests = vec![local.clone(), earlier];
        manifests.sort_by_key(|manifest| manifest.manifest_id);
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

        // R-SYNC-3: a peer's manifest no longer fits any page.
        let mut with_peer = manifests;
        with_peer.push(peer);
        with_peer.sort_by_key(|manifest| (manifest.id_body.account_id, manifest.manifest_id));
        assert!(matches!(
            build_catalog_pages(
                &request,
                &[],
                &with_peer,
                &[],
                &summaries,
                catalog_id,
                hub_core::ids::ManifestId::from_bytes([81; 32]),
                &device,
            ),
            Err(DeviceCatalogError::InvalidPagination)
        ));
    }
}
