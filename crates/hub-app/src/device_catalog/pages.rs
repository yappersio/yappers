//! Signing a catalog request and the responder's pages.

use super::*;

/// The parts one catalog id commits to, built from a checkpoint once for both the responder's
/// pages and this device's own id (P-1).
pub(super) struct CatalogParts {
    pub(super) current_manifest: hub_core::manifest::DeviceManifest,
    pub(super) entries: Vec<CatalogEntry>,
    pub(super) historical_manifests: Vec<hub_core::manifest::DeviceManifest>,
    pub(super) hub_cards: Vec<HubCard>,
    pub(super) summaries: PeerGovernanceSummaries,
    pub(super) catalog_id: hub_core::ids::CatalogId,
}

pub(super) fn catalog_parts(
    app: &HubApp,
    checkpoint: &hub_core::account_view::AccountViewCheckpoint,
) -> Result<CatalogParts, DeviceCatalogError> {
    let account_id = checkpoint.account_id;
    let (current_manifest, summaries) = manifest_and_summaries_from_checkpoint(app, checkpoint)?;
    let accepted_contacts = accepted_contacts(checkpoint);
    let mut entries = live_catalog_entries(app, account_id)?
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
    let target = app.account_core_target_generation(account_id)?;
    let synced_cores = synced_core_entries(&entries, target)
        .into_iter()
        .map(|entry| entry.document_id)
        .collect::<BTreeSet<_>>();
    entries.retain(|entry| !is_account_core(entry) || synced_cores.contains(&entry.document_id));
    if synced_cores.is_empty() {
        let core = AccountDocumentDescriptor::account_core(account_id)
            .map_err(|_| DeviceCatalogError::InvalidAccountCore)?;
        entries.push(CatalogEntry {
            version: WireVersion::new(),
            document_id: core.document_id,
            descriptor: SyncDocumentDescriptor::account(core.body),
            heads: SyncHeads::new(Vec::new())?,
        });
        entries.sort_by_key(|entry| entry.document_id);
    }
    let historical_manifests =
        load_historical_manifests(app, account_id, current_manifest.manifest_id)?;
    let pending = pending_inbound_contacts(checkpoint);
    let hub_cards = load_peer_hub_cards(app, summaries.as_slice(), &accepted_contacts, &pending)?;
    let catalog_body = CatalogIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id,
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
    Ok(CatalogParts {
        current_manifest,
        entries,
        historical_manifests,
        hub_cards,
        summaries,
        catalog_id,
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_catalog_pages(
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

#[allow(clippy::too_many_arguments)]
pub(super) fn build_catalog_pages_with_budget(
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
pub(super) fn make_catalog_page(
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
        ext: Default::default(),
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
