//! Peer-governance summaries: building them and planning refreshes from them.

use super::*;

pub(crate) fn manifest_and_summaries_from_prepared(
    app: &HubApp,
    prepared: &crate::account_view_publication::PreparedAccountViewPublication,
) -> Result<(hub_core::manifest::DeviceManifest, PeerGovernanceSummaries), DeviceCatalogError> {
    manifest_and_summaries_from_checkpoint(app, prepared.checkpoint.checkpoint())
}

pub(super) fn initial_peer_governance_summaries(
    app: &HubApp,
    authority: &crate::CurrentManifestAuthority,
) -> Result<PeerGovernanceSummaries, DeviceCatalogError> {
    let Some(view) = app
        .store()
        .account_views()
        .current_view(authority.manifest().id_body.account_id)?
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
    if view.manifest() != authority.manifest() {
        return Err(DeviceCatalogError::AuthorityChanged);
    }
    manifest_and_summaries_from_view(app, &view).map(|(_, summaries)| summaries)
}

pub(super) fn current_view_or_rebuild(
    app: &HubApp,
    account_id: AccountId,
) -> Result<Arc<hub_store::CurrentAccountView>, DeviceCatalogError> {
    if let Some(view) = app.store().account_views().current_view(account_id)? {
        return Ok(Arc::new(view));
    }
    Ok(crate::account_view_publication::retry_view_publication(
        || app.current_view(account_id),
    )?)
}

pub(crate) fn manifest_and_summaries_from_view(
    app: &HubApp,
    view: &hub_store::CurrentAccountView,
) -> Result<(hub_core::manifest::DeviceManifest, PeerGovernanceSummaries), DeviceCatalogError> {
    // R-1: a retired peer's document is no longer listed, so its governance summary is not
    // either.
    let retired: BTreeSet<AccountId> = app
        .store()
        .relationships()
        .retired_peers(view.account_id())?
        .into_iter()
        .collect();
    let summaries = view
        .peers()
        .keys()
        .filter(|peer| !retired.contains(peer))
        .map(|peer| {
            let frontier = view
                .peer_governance(*peer)?
                .ok_or(DeviceCatalogError::InvalidPeerGovernanceTarget)?;
            peer_governance_summary(app, &frontier)
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok((view.manifest().clone(), BoundedVec::new(summaries)?))
}

pub(crate) fn manifest_and_summaries_from_checkpoint(
    app: &HubApp,
    checkpoint: &hub_core::account_view::AccountViewCheckpoint,
) -> Result<(hub_core::manifest::DeviceManifest, PeerGovernanceSummaries), DeviceCatalogError> {
    // R-1: a retired peer's document is no longer listed, so its governance summary is not
    // either.
    let retired: BTreeSet<AccountId> = app
        .store()
        .relationships()
        .retired_peers(checkpoint.account_id)?
        .into_iter()
        .collect();
    let summaries = checkpoint
        .frontier
        .peer_governance
        .as_slice()
        .iter()
        .filter(|frontier| !retired.contains(&frontier.peer_account))
        .map(|frontier| peer_governance_summary(app, frontier))
        .collect::<Result<Vec<_>, _>>()?;
    Ok((
        checkpoint.snapshot.id_body.manifest.clone(),
        BoundedVec::new(summaries)?,
    ))
}

pub(super) fn accepted_contacts(view: &hub_store::CurrentAccountView) -> BTreeSet<AccountId> {
    view.accepted_contacts().collect()
}

pub(super) fn pending_inbound_contacts(
    view: &hub_store::CurrentAccountView,
) -> BTreeSet<AccountId> {
    view.contacts()
        .filter(|contact| contact.is_pending_inbound())
        .map(|contact| contact.peer_account)
        .collect()
}

pub(super) fn peer_governance_summary(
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
pub(super) fn summary_target(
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerGovernanceRefreshRequirement {
    pub peer_account: AccountId,
    pub local: Option<PeerGovernanceSummary>,
    pub remote: Option<PeerGovernanceSummary>,
}

pub(super) fn plan_refreshes(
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
pub(super) fn retain_remote_ahead(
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
