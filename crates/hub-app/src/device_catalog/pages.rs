//! Signing a catalog request and the responder's pages.

use super::*;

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

pub(super) fn sign_catalog_request_with_summary_budget(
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
