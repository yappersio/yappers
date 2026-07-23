use hub_core::{
    codec::encode_canonical_body,
    hub_card_governance_bootstrap::{
        HubCardGovernanceBootstrapAnchorUnsigned, HubCardGovernanceBootstrapPageEnvelopes,
        HubCardGovernanceBootstrapPageUnsigned, HubCardGovernanceBootstrapRequest,
        MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_BODY_BYTES,
        derive_hub_card_governance_bootstrap_aggregate_closure_byte_count,
        derive_hub_card_governance_bootstrap_evidence_set_hash,
    },
    wire::WireVersion,
};
use hub_net::{
    AuthenticatedTransportPeer, HubCardGovernanceBootstrapResponseBuilder,
    PreparedHubCardGovernanceBootstrapResponse,
};
use hub_viewbase::validate_complete_governance;

use super::{
    ManifestRefreshAccountGuard, ManifestRefreshIngress, ManifestRefreshNetworkError,
    active_device, ancestor_closure,
};
use crate::rebuild::load_governance;

const PUBLIC_PAGE_FIXED_MARGIN_BYTES: usize = 16 * 1024;

impl ManifestRefreshIngress {
    pub(super) fn prepare_public(
        &self,
        peer: AuthenticatedTransportPeer,
        request: &HubCardGovernanceBootstrapRequest,
    ) -> Result<PreparedHubCardGovernanceBootstrapResponse, ManifestRefreshNetworkError> {
        request.validate_shape()?;
        let unsigned = &request.unsigned;
        if unsigned.initiator_endpoint_id != peer.endpoint_id()
            || unsigned.responder_device_id != self.local_device.device_id()
            || unsigned.responder_device_generation != self.local_device.generation()
        {
            return Err(ManifestRefreshNetworkError::Unauthorized);
        }

        let _account_guard = ManifestRefreshAccountGuard::acquire(unsigned.account_id)?;
        let before = self
            .app
            .store()
            .governance()
            .persisted_frontier_token(unsigned.account_id)?;
        let loaded = load_governance(self.app.store(), unsigned.account_id)?;
        if loaded.frontier != before {
            return Err(ManifestRefreshNetworkError::ConcurrentMutation);
        }
        let complete = validate_complete_governance(unsigned.account_id, &loaded.operations)?;
        if complete.reduction().governance_heads != loaded.frontier {
            return Err(ManifestRefreshNetworkError::Unavailable);
        }
        let manifest = complete.authority_snapshot()?.manifest().clone();
        let responder = active_device(
            &manifest,
            self.local_device.device_id(),
            self.local_device.generation(),
        )?;
        if responder.signing_public_key != self.local_device.signing_key().public_key()
            || responder.encryption_public_key != self.local_device.encryption_key().public_key()
            || responder.transport_binding.unsigned.iroh_endpoint_id
                != unsigned.responder_endpoint_id
        {
            return Err(ManifestRefreshNetworkError::Unauthorized);
        }

        let candidate_card = self.route_card(&manifest, &responder.transport_binding)?;
        request.validate_for_card(&candidate_card)?;
        let operations = ancestor_closure(
            &loaded.operations,
            manifest.id_body.governance_heads.as_slice(),
        )?;
        let closure = validate_complete_governance(unsigned.account_id, &operations)?;
        if closure.authority_snapshot()?.manifest() != &manifest {
            return Err(ManifestRefreshNetworkError::Unavailable);
        }
        let evidence_set_hash = derive_hub_card_governance_bootstrap_evidence_set_hash(
            unsigned.account_id,
            &operations,
        )?;
        let operation_count = u32::try_from(operations.len())
            .map_err(|_| ManifestRefreshNetworkError::InvalidPagination)?;
        let aggregate_closure_byte_count =
            derive_hub_card_governance_bootstrap_aggregate_closure_byte_count(&operations)?;
        let anchor = self
            .local_device
            .sign_hub_card_governance_bootstrap_anchor(
                HubCardGovernanceBootstrapAnchorUnsigned {
                    version: WireVersion::new(),
                    request_id: request.request_id,
                    candidate_card_hash: unsigned.candidate_card_hash,
                    account_id: unsigned.account_id,
                    card_rotation_epoch: unsigned.card_rotation_epoch,
                    target_manifest_id: unsigned.target_manifest_id,
                    target_manifest_generation: unsigned.target_manifest_generation,
                    target_governance_heads: manifest.id_body.governance_heads.clone(),
                    responder_device_id: unsigned.responder_device_id,
                    responder_device_generation: unsigned.responder_device_generation,
                    initiator_endpoint_id: unsigned.initiator_endpoint_id,
                    responder_endpoint_id: unsigned.responder_endpoint_id,
                    purpose: unsigned.purpose,
                    request_nonce: unsigned.request_nonce,
                    limit: unsigned.limit,
                    evidence_set_hash,
                    operation_count,
                    aggregate_closure_byte_count,
                },
            )?;
        let response = paginate_public_response(
            request,
            candidate_card,
            &anchor,
            &operations,
            &self.local_device,
        )?;

        if self
            .app
            .store()
            .governance()
            .persisted_frontier_token(unsigned.account_id)?
            != before
        {
            return Err(ManifestRefreshNetworkError::ConcurrentMutation);
        }
        Ok(response)
    }
}

fn paginate_public_response(
    request: &HubCardGovernanceBootstrapRequest,
    candidate_card: hub_core::hub_card::HubCard,
    anchor: &hub_core::hub_card_governance_bootstrap::HubCardGovernanceBootstrapAnchor,
    operations: &[hub_core::governance::RootGovernanceEnvelope],
    local_device: &hub_crypto::DeviceKeyBundle,
) -> Result<PreparedHubCardGovernanceBootstrapResponse, ManifestRefreshNetworkError> {
    let envelope_budget = MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE_BODY_BYTES
        .checked_sub(PUBLIC_PAGE_FIXED_MARGIN_BYTES)
        .ok_or(ManifestRefreshNetworkError::Unavailable)?;
    let encoded_envelope_lengths = operations
        .iter()
        .map(|operation| encode_canonical_body(operation).map(|encoded| encoded.len()))
        .collect::<Result<Vec<_>, _>>()?;
    let mut builder =
        HubCardGovernanceBootstrapResponseBuilder::new(candidate_card, request, anchor.clone())?;
    let limit = usize::from(request.unsigned.limit);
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
        let anchor_unsigned = &anchor.unsigned;
        let page = local_device.sign_hub_card_governance_bootstrap_page(
            HubCardGovernanceBootstrapPageUnsigned {
                version: WireVersion::new(),
                request_id: anchor_unsigned.request_id,
                anchor_id: anchor.anchor_id,
                candidate_card_hash: anchor_unsigned.candidate_card_hash,
                account_id: anchor_unsigned.account_id,
                card_rotation_epoch: anchor_unsigned.card_rotation_epoch,
                target_manifest_id: anchor_unsigned.target_manifest_id,
                target_manifest_generation: anchor_unsigned.target_manifest_generation,
                target_governance_heads: anchor_unsigned.target_governance_heads.clone(),
                responder_device_id: anchor_unsigned.responder_device_id,
                responder_device_generation: anchor_unsigned.responder_device_generation,
                initiator_endpoint_id: anchor_unsigned.initiator_endpoint_id,
                responder_endpoint_id: anchor_unsigned.responder_endpoint_id,
                purpose: anchor_unsigned.purpose,
                request_nonce: anchor_unsigned.request_nonce,
                evidence_set_hash: anchor_unsigned.evidence_set_hash,
                operation_count: anchor_unsigned.operation_count,
                aggregate_closure_byte_count: anchor_unsigned.aggregate_closure_byte_count,
                page_index,
                next_cursor: (!complete).then(|| {
                    envelopes
                        .last()
                        .expect("non-empty public governance bootstrap page")
                        .unsigned
                        .governance_op_id
                }),
                envelopes: HubCardGovernanceBootstrapPageEnvelopes::new(envelopes)?,
                complete,
            },
        )?;
        builder.push(page)?;
        start = end;
        page_index = page_index
            .checked_add(1)
            .ok_or(ManifestRefreshNetworkError::InvalidPagination)?;
    }
    Ok(builder.finish(request)?)
}
