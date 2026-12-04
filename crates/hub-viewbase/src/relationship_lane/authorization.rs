//! Shared manifest membership gate for signed lane events and request nodes.
//! No I/O: missing authority buffers; a proven wrong binding rejects (I15/I21).
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::*;
use hub_core::wire::Ed25519PublicKey;

pub(super) fn authorize_author(
    selector: RelationshipLaneSelector,
    anchor: ManifestId,
    generation: Option<&DeviceGenerationState>,
    accepted_governance: &BTreeSet<GovernanceOpId>,
    reduction: &GovernanceReduction,
    manifests: &ManifestCatalog,
) -> Result<Ed25519PublicKey, CopyFailure> {
    if generation.is_none() {
        return Err(CopyFailure::Buffered(
            RelationshipLaneBufferReason::GovernanceUnavailable,
        ));
    }
    let stored = manifests.manifest(anchor);
    let known = stored
        .filter(|manifest| !reduction.below_base(manifest.id_body.governance_heads.as_slice()));
    let Some(manifest) = known else {
        if reduction.base_checkpoint.is_none() {
            return Err(CopyFailure::Buffered(
                RelationshipLaneBufferReason::MissingManifest {
                    manifest_id: anchor,
                },
            ));
        }
        // A manifest below the base checkpoint (Blocker 2, option C): every holder checks the
        // author against the checkpoint's generation table, whatever older history it holds.
        // The generation's freezes still bound the event through the lane rules.
        return reduction
            .checkpoint_author(selector.device_id, selector.device_generation)
            .map(|author| author.entry.signing_public_key)
            .ok_or(if stored.is_some() {
                CopyFailure::Rejected(RelationshipLaneRejectionReason::UnauthorizedDeviceGeneration)
            } else {
                // An unheld manifest may be newer than this reader's governance: it waits.
                CopyFailure::Buffered(RelationshipLaneBufferReason::MissingManifest {
                    manifest_id: anchor,
                })
            });
    };
    if manifest.id_body.account_id != selector.event_account
        || manifest
            .id_body
            .governance_heads
            .as_slice()
            .iter()
            .any(|head| !accepted_governance.contains(head))
    {
        return Err(CopyFailure::Rejected(
            RelationshipLaneRejectionReason::ManifestOutsideGovernance,
        ));
    }
    let device = manifests
        .active_device(
            selector.event_account,
            anchor,
            selector.device_id,
            selector.device_generation,
        )
        .ok_or(CopyFailure::Rejected(
            RelationshipLaneRejectionReason::UnauthorizedDeviceGeneration,
        ))?;
    if generation
        .and_then(|state| state.authorization.as_ref())
        .is_some_and(|authorization| authorization.signing_public_key != device.signing_public_key)
    {
        return Err(CopyFailure::Rejected(
            RelationshipLaneRejectionReason::UnauthorizedDeviceGeneration,
        ));
    }
    Ok(device.signing_public_key)
}
