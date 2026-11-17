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

mod backup_trust;
pub(crate) use backup_trust::adopt as adopt_catalog_backup_trust;
mod contact_profiles;
pub(crate) use contact_profiles::adopt_cards as adopt_catalog_profile_cards;
#[cfg(test)]
pub(crate) use contact_profiles::cards_for as catalog_profile_cards_for;
mod error;
mod pages;
mod summaries;
mod summary_targets;

pub use error::DeviceCatalogError;
use pages::*;
pub use summaries::PeerGovernanceRefreshRequirement;
use summaries::*;
pub(crate) use summaries::{
    holds_every_target, local_holds_peer_target, manifest_and_summaries_from_checkpoint,
    manifest_and_summaries_from_prepared,
};

use summary_targets::SummaryTarget;
pub(crate) use summary_targets::SummaryTargetCache;

/// Whether this build knows the kind of `entry`'s document. A relationship document has no
/// document kind.
fn is_known_document(entry: &CatalogEntry) -> bool {
    entry
        .descriptor
        .account
        .as_ref()
        .is_none_or(|body| body.document_kind.is_known())
}

/// Whether `entry` is an account-core document of some generation.
pub(crate) fn is_account_core(entry: &CatalogEntry) -> bool {
    entry
        .descriptor
        .account
        .as_ref()
        .is_some_and(|body| body.document_kind == hub_core::wire::DocumentKind::ACCOUNT_CORE)
}

/// Drops every relationship document whose peer account is in `retired`. Account documents
/// stay.
pub(crate) fn retain_live(
    entries: Vec<hub_store::DocumentCatalogEntry>,
    retired: &BTreeSet<AccountId>,
) -> Vec<hub_store::DocumentCatalogEntry> {
    entries
        .into_iter()
        .filter(|entry| {
            entry
                .descriptor
                .relationship
                .as_ref()
                .is_none_or(|relationship| !retired.contains(&relationship.peer_account))
        })
        .collect()
}

/// The documents a catalog lists: every account document, and each relationship
/// document whose reservation is not retired (R-1).
pub(crate) fn live_catalog_entries(
    app: &HubApp,
    account: AccountId,
) -> Result<Vec<hub_store::DocumentCatalogEntry>, DeviceCatalogError> {
    let entries = app.store().documents().catalog_entries(account)?;
    let retired: BTreeSet<AccountId> = app
        .store()
        .relationships()
        .retired_peers(account)?
        .into_iter()
        .collect();
    Ok(retain_live(entries, &retired))
}

/// The catalog id this device's catalog pages carry, from the same parts a responder builds.
pub(crate) fn local_catalog_id(
    app: &HubApp,
    account: AccountId,
) -> Result<hub_core::ids::CatalogId, DeviceCatalogError> {
    let checkpoint = current_checkpoint_or_rebuild(app, account)?;
    Ok(catalog_parts(app, &checkpoint)?.catalog_id)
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
        let parts = catalog_parts(&self.app, &checkpoint)?;
        // P-1: a requester that already holds this catalog id gets one data-empty page with that
        // id; anything else gets the full catalog. The id is recomputed for every request.
        let mut pages = if request.unsigned.ext.known_catalog_id == Some(parts.catalog_id) {
            let empty_summaries = BoundedVec::new(Vec::new())?;
            vec![
                make_catalog_page(
                    request,
                    &[],
                    &[],
                    &[],
                    &empty_summaries,
                    parts.catalog_id,
                    parts.current_manifest.manifest_id,
                    &self.local_device,
                    0,
                    true,
                    MAX_CATALOG_SELECTED_BODY_BYTES,
                )
                .ok_or(DeviceCatalogError::InvalidPagination)?,
            ]
        } else {
            build_catalog_pages(
                request,
                &parts.entries,
                &parts.historical_manifests,
                &parts.hub_cards,
                &parts.summaries,
                parts.catalog_id,
                parts.current_manifest.manifest_id,
                &self.local_device,
            )?
        };
        backup_trust::append_pages(
            &self.app,
            unsigned.account_id,
            &self.local_device,
            &mut pages,
        )?;
        ensure_governance_frontier(&self.app, unsigned.account_id, &before)?;
        Ok(pages)
    }
}

fn pending_first<'a>(
    summaries: &'a [PeerGovernanceSummary],
    pending: &'a BTreeSet<AccountId>,
) -> impl Iterator<Item = &'a PeerGovernanceSummary> {
    summaries
        .iter()
        .filter(move |s| pending.contains(&s.peer_account))
        .chain(
            summaries
                .iter()
                .filter(move |s| !pending.contains(&s.peer_account)),
        )
}

fn load_peer_hub_cards(
    app: &HubApp,
    summaries: &[PeerGovernanceSummary],
    accepted_contacts: &std::collections::BTreeSet<AccountId>,
    pending: &BTreeSet<AccountId>,
) -> Result<Vec<HubCard>, DeviceCatalogError> {
    let mut cards = Vec::new();
    let mut canonical_bytes = 0_usize;
    // Select inbound pending cards before accepted cards, then canonicalize the result.
    for summary in pending_first(summaries, pending) {
        if !accepted_contacts.contains(&summary.peer_account)
            && !pending.contains(&summary.peer_account)
        {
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
        // The wire allows 4,096 cards; this build sends at most
        // `CATALOG_HUB_CARDS_PER_EXCHANGE` (512) so a full pass does not grow.
        let Some(bytes) = canonical_bytes
            .checked_add(encode_canonical_body(&card)?.len())
            .filter(|bytes| *bytes <= hub_core::device_catalog::MAX_CATALOG_HUB_CARD_BYTES)
        else {
            break;
        };
        canonical_bytes = bytes;
        cards.push(card);
        if cards.len() == hub_core::device_catalog::CATALOG_HUB_CARDS_PER_EXCHANGE {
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
            self.app.wake_authority_refresh(unsigned.account_id);
        } else {
            self.app
                .wake_account_sync_for_unverified_copy(unsigned.account_id);
            self.app
                .wake_authority_refresh_for_unverified_copy(unsigned.account_id);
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
            None,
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
        known_catalog_id: Option<hub_core::ids::CatalogId>,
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
        let request = local_device.sign_catalog_request(CatalogRequestUnsigned {
            ext: hub_core::device_catalog::CatalogRequestExtensions {
                known_catalog_id,
                ..Default::default()
            },
            version: WireVersion::new(),
            account_id: current_manifest.id_body.account_id,
            requester_device_id: local_device.device_id(),
            requester_device_generation: local_device.generation(),
            requester_manifest_id: current_manifest.manifest_id,
            initiator_endpoint_id: requester.iroh_endpoint_id,
            responder_endpoint_id: destination_id,
            request_nonce: CatalogRequestNonce::from_bytes(nonce),
            limit: 256,
        })?;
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
        // P-1: when this device sent a known id and every page carries no data and that same
        // id, the catalog is unchanged; a page with any data (or another id) is a full catalog.
        if let Some(known) = request.unsigned.ext.known_catalog_id {
            let unchanged = pages.iter().all(|page| {
                page.unsigned.catalog_id == known
                    && page.unsigned.entries.is_empty()
                    && page.unsigned.manifests.is_empty()
                    && page.unsigned.hub_cards.is_empty()
                    && page.unsigned.peer_governance_summaries.is_empty()
            });
            if unchanged {
                ensure_governance_frontier(self.app, account_id, &before)?;
                return Ok(FetchedDeviceCatalog {
                    catalog_id: known,
                    entries: Vec::new(),
                    manifests: Vec::new(),
                    hub_cards: Vec::new(),
                    profile_cards: contact_profiles::decode_cards(profile_cards),
                    peer_governance_summaries: Vec::new(),
                    refresh_requirements: Vec::new(),
                    evidence: PairingCatchUpEvidence {
                        version: WireVersion::new(),
                        request,
                        pages,
                    },
                    unchanged: true,
                });
            }
        }
        let response_summaries = assemble_catalog_peer_governance_summaries(account_id, &pages)
            .map_err(|_| DeviceCatalogError::InvalidPagination)?;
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
            ext: Default::default(),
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
        // A newer sibling's document of a kind this build does not know is skipped, never the
        // whole catalog: the signed pages and the catalog id above still cover it.
        entries.retain(is_known_document);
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
            unchanged: false,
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
    /// P-1: the responder answered the known catalog id with one data-empty page.
    unchanged: bool,
}

impl FetchedDeviceCatalog {
    /// P-1: the responder answered the known catalog id with one data-empty page.
    #[must_use]
    pub(crate) const fn unchanged(&self) -> bool {
        self.unchanged
    }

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

#[cfg(test)]
mod tests;
