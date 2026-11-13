//! Root-certified authorization and accepted activation frontiers, with no current-author permission.
use super::*;
use std::collections::BTreeSet;
pub(super) fn select(
    operations: &[GovernanceEnvelope],
    current: &CompleteGovernance,
    certificate: &DeviceCertificate,
) -> Result<Vec<GovernanceOpId>, RequestAnchorError> {
    if operations.len() > MAX_MANIFEST_GOVERNANCE_OPERATIONS {
        return Err(RequestAnchorError::GovernanceUnavailable);
    }
    let accepted: BTreeSet<_> = current
        .reduction()
        .accepted
        .iter()
        .map(|node| node.governance_op_id)
        .collect();
    let authorization = authorized(operations, &accepted, current, certificate)?;
    let body = &authorization.unsigned.id_body;
    let authorization_id = authorization.unsigned.governance_op_id;
    let mut candidates = if body.action_schema_version == 2 {
        activations(
            operations,
            &accepted,
            current,
            certificate,
            authorization_id,
        )
    } else {
        vec![authorization_id]
    };
    candidates.sort_unstable();
    candidates.truncate(4);
    if candidates.is_empty() {
        return Err(RequestAnchorError::MissingActivation);
    }
    Ok(candidates)
}

pub(super) fn authorized<'a>(
    operations: &'a [GovernanceEnvelope],
    accepted: &BTreeSet<GovernanceOpId>,
    current: &CompleteGovernance,
    certificate: &DeviceCertificate,
) -> Result<&'a GovernanceEnvelope, RequestAnchorError> {
    let authorization_id = GovernanceOpId::from_bytes(certificate.authorization_id);
    let Some(authorization) = operations.iter().find(|operation| {
        operation.unsigned.governance_op_id == authorization_id
            && accepted.contains(&authorization_id)
    }) else {
        return Err(RequestAnchorError::GovernanceUnavailable);
    };
    let body = &authorization.unsigned.id_body;
    if body.action_kind != GovernanceActionKind::AUTHORIZE {
        return Err(RequestAnchorError::Unauthorized);
    }
    let Ok(payload) =
        decode_canonical_body::<DeviceAuthorizedPayload>(body.action_payload.as_slice())
    else {
        return Err(RequestAnchorError::Unauthorized);
    };
    if payload.device_id != certificate.device_id
        || payload.device_generation != certificate.device_generation
        || payload.signing_public_key.as_bytes() != &certificate.signing_key
        || payload.encryption_public_key.as_bytes() != &certificate.encryption_key
    {
        return Err(RequestAnchorError::Unauthorized);
    }
    let generation = current
        .reduction()
        .devices
        .iter()
        .find(|device| device.device_id == certificate.device_id)
        .and_then(|device| {
            device
                .generations
                .iter()
                .find(|generation| generation.device_generation == certificate.device_generation)
        });
    if generation.is_none_or(|generation| {
        generation.conflicting_authorizations || !generation.conflict_resolved
    }) {
        return Err(RequestAnchorError::GovernanceUnavailable);
    }
    Ok(authorization)
}

fn activations(
    operations: &[GovernanceEnvelope],
    accepted: &BTreeSet<GovernanceOpId>,
    current: &CompleteGovernance,
    certificate: &DeviceCertificate,
    authorization: GovernanceOpId,
) -> Vec<GovernanceOpId> {
    let mut candidates = BTreeSet::new();
    for id in operations.iter().filter_map(|operation| {
        let body = &operation.unsigned.id_body;
        if !body.is_known_action(GovernanceActionKind::DEVICE_ACTIVATED)
            || !accepted.contains(&operation.unsigned.governance_op_id)
        {
            return None;
        }
        let activation: DeviceActivatedPayload =
            decode_canonical_body(body.action_payload.as_slice()).ok()?;
        (activation.account_id == current.reduction().account_id
            && activation.device_id == certificate.device_id
            && activation.device_generation == certificate.device_generation
            && activation.authorization_op_id == authorization)
            .then_some(operation.unsigned.governance_op_id)
    }) {
        candidates.insert(id);
        if candidates.len() > 4 {
            candidates.pop_last();
        }
    }
    candidates.into_iter().collect()
}
