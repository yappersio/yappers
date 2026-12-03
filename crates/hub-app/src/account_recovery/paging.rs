//! Claimant fragments and shared ancestry have distinct commitments and MAC domains.
use super::*;
use hub_core::{
    bounded::BoundedVec, codec::encode_canonical_body, ids::GovernanceOpId, recovery::*,
};
use hub_crypto::*;
use hub_net::HubBiStream;
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct ExchangeBudget {
    pub(super) io: hub_net::AccountRecoveryPagedIo,
    sent: usize,
    received: usize,
}
impl ExchangeBudget {
    pub(super) fn new(connection: &HubConnection) -> Result<Self, AccountRecoveryError> {
        Ok(Self {
            io: hub_net::AccountRecoveryPagedIo::new(connection)?,
            sent: 0,
            received: 0,
        })
    }

    fn add(
        &mut self,
        sent: bool,
        value: &impl hub_core::codec::CanonicalBody,
    ) -> Result<(), AccountRecoveryError> {
        let bytes = encode_canonical_body(value)
            .map_err(|_| AccountRecoveryError::InvalidClaim)?
            .len()
            .checked_add(hub_core::frame::FRAME_HEADER_LEN)
            .ok_or(AccountRecoveryError::InvalidClaim)?;
        let total = if sent {
            &mut self.sent
        } else {
            &mut self.received
        };
        *total = total
            .checked_add(bytes)
            .filter(|total| *total <= hub_net::ACCOUNT_RECOVERY_PAGED_DIRECTION_BYTES)
            .ok_or(AccountRecoveryError::InvalidClaim)?;
        Ok(())
    }

    /// Refuses, before any page moves, a fragment of `declared` governance bytes that this
    /// exchange's direction can no longer hold.
    pub(super) fn admit_declared(
        &self,
        sent: bool,
        declared: u32,
    ) -> Result<(), AccountRecoveryError> {
        check_declared_fragment(if sent { self.sent } else { self.received }, declared)
    }
}

/// A fragment of `declared` bytes fits one direction of a paged recovery exchange that already
/// carried `used` bytes; otherwise [`AccountRecoveryError::HistoryTooLarge`], at once.
pub(super) fn check_declared_fragment(
    used: usize,
    declared: u32,
) -> Result<(), AccountRecoveryError> {
    let limit = hub_net::ACCOUNT_RECOVERY_PAGED_DIRECTION_BYTES.saturating_sub(used) as u64;
    if u64::from(declared) > limit {
        tracing::warn!(
            declared,
            limit,
            "account recovery history is too large to transfer"
        );
        return Err(AccountRecoveryError::HistoryTooLarge {
            declared: u64::from(declared),
            limit,
        });
    }
    Ok(())
}

pub(super) struct Fragment {
    pub(super) header: RecoveryClaimHeaderBody,
    pub(super) operations: Vec<GovernanceEnvelope>,
    authority_heads: Vec<GovernanceOpId>,
}

fn header(
    context: &AccountRecoveryContext,
    kind: RecoveryClaimKind,
    endpoint: IrohEndpointId,
    nonce: [u8; 32],
    operations: &[GovernanceEnvelope],
) -> Result<RecoveryClaimHeaderBody, AccountRecoveryError> {
    let (digest, bytes) =
        recovery_chain_commitment(operations).map_err(|_| AccountRecoveryError::InvalidClaim)?;
    Ok(RecoveryClaimHeaderBody {
        ext: Default::default(),
        version: WireVersion::new(),
        kind,
        account_id: context.account_id,
        topic_id: context.material.topic_id(),
        device_id: context.device_id,
        device_generation: context.device_generation,
        endpoint_id: endpoint,
        nonce,
        operation_count: operations.len() as u32,
        aggregate_bytes: bytes,
        chain_digest: digest,
    })
}

pub(super) async fn send_claim(
    stream: &mut HubBiStream,
    budget: &mut ExchangeBudget,
    context: &AccountRecoveryContext,
    kind: RecoveryClaimKind,
    endpoint: IrohEndpointId,
    nonce: [u8; 32],
) -> Result<(), AccountRecoveryError> {
    send_fragment(
        stream,
        budget,
        context,
        header(context, kind, endpoint, nonce, &context.governance)?,
        &context.governance,
        false,
    )
    .await
}

async fn send_fragment(
    stream: &mut HubBiStream,
    budget: &mut ExchangeBudget,
    context: &AccountRecoveryContext,
    mut body: RecoveryClaimHeaderBody,
    operations: &[GovernanceEnvelope],
    ancestry: bool,
) -> Result<(), AccountRecoveryError> {
    // Never start a transfer the exchange cannot finish: refuse before the first frame.
    budget.admit_declared(true, body.aggregate_bytes)?;
    if !ancestry {
        body.ext.authority_heads = Some(RecoveryAuthorityHeads::new(
            context.authority_heads.clone(),
        )?);
    }
    if ancestry {
        let proof = create_recovery_ancestry_header_proof(context.material.capability(), &body)?;
        let frame = RecoveryAncestryHeader {
            body: body.clone(),
            proof,
        };
        budget.add(true, &frame)?;
        budget.io.write(stream.send_mut(), &frame).await?;
    } else {
        let proof = create_recovery_claim_header_proof(context.material.capability(), &body)?;
        let frame = RecoveryClaimHeader {
            body: body.clone(),
            proof,
        };
        budget.add(true, &frame)?;
        budget.io.write(stream.send_mut(), &frame).await?;
    }
    let mut offset = 0;
    let mut index = 0;
    while offset < operations.len() {
        let mut page = Vec::new();
        let mut encoded = 0usize;
        while offset + page.len() < operations.len()
            && page.len() < MAX_RECOVERY_GOVERNANCE_ENVELOPES
        {
            let operation = &operations[offset + page.len()];
            let size = encode_canonical_body(operation)
                .map_err(|_| AccountRecoveryError::InvalidClaim)?
                .len();
            if encoded + size > ACCOUNT_RECOVERY_BODY_BYTES - 512 {
                break;
            }
            encoded += size;
            page.push(operation.clone());
        }
        if page.is_empty() {
            return Err(AccountRecoveryError::InvalidClaim);
        }
        offset += page.len();
        let page = RecoveryClaimPageBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: body.account_id,
            topic_id: body.topic_id,
            endpoint_id: body.endpoint_id,
            nonce: body.nonce,
            chain_digest: body.chain_digest,
            page_index: index,
            governance: RecoveryGovernanceEnvelopes::new(page)?,
            complete: offset == operations.len(),
        };
        if ancestry {
            let proof = create_recovery_ancestry_page_proof(context.material.capability(), &page)?;
            let frame = RecoveryAncestryPage { body: page, proof };
            budget.add(true, &frame)?;
            budget.io.write(stream.send_mut(), &frame).await?;
        } else {
            let proof = create_recovery_claim_page_proof(context.material.capability(), &page)?;
            let frame = RecoveryClaimPage { body: page, proof };
            budget.add(true, &frame)?;
            budget.io.write(stream.send_mut(), &frame).await?;
        }
        index += 1;
    }
    Ok(())
}

pub(super) async fn receive_claim(
    stream: &mut HubBiStream,
    budget: &mut ExchangeBudget,
    context: &AccountRecoveryContext,
    kind: RecoveryClaimKind,
    endpoint: IrohEndpointId,
    nonce: [u8; 32],
) -> Result<Fragment, AccountRecoveryError> {
    receive_fragment(stream, budget, context, kind, endpoint, nonce, false).await
}

async fn receive_fragment(
    stream: &mut HubBiStream,
    budget: &mut ExchangeBudget,
    context: &AccountRecoveryContext,
    kind: RecoveryClaimKind,
    endpoint: IrohEndpointId,
    nonce: [u8; 32],
    ancestry: bool,
) -> Result<Fragment, AccountRecoveryError> {
    let (header, authority_heads) = if ancestry {
        let header: RecoveryAncestryHeader = budget.io.read(stream.recv_mut()).await?;
        budget.add(false, &header)?;
        verify_recovery_ancestry_header_proof(
            context.material.capability(),
            &header.body,
            header.proof,
        )?;
        (header.body, Vec::new())
    } else {
        let header: RecoveryClaimHeader = budget.io.read(stream.recv_mut()).await?;
        budget.add(false, &header)?;
        verify_recovery_claim_header_proof(
            context.material.capability(),
            &header.body,
            header.proof,
        )?;
        // Advertised roots are authenticated hints, still subject to full authority validation.
        let heads = header
            .body
            .ext
            .authority_heads
            .clone()
            .map(|heads| heads.into_inner())
            .unwrap_or_default();
        (header.body, heads)
    };
    header
        .validate_shape()
        .map_err(|_| AccountRecoveryError::InvalidClaim)?;
    if header.kind != kind
        || header.account_id != context.account_id
        || header.topic_id != context.material.topic_id()
        || header.endpoint_id != endpoint
        || header.nonce != nonce
    {
        return Err(AccountRecoveryError::InvalidClaim);
    }
    // The header declares the fragment's size: refuse one this exchange cannot hold before any
    // page arrives, instead of failing after a long transfer.
    budget.admit_declared(false, header.aggregate_bytes)?;
    let mut operations = Vec::new();
    let mut bytes = 0usize;
    let mut index = 0;
    let mut last = None;
    loop {
        let page = if ancestry {
            let page: RecoveryAncestryPage = budget.io.read(stream.recv_mut()).await?;
            budget.add(false, &page)?;
            verify_recovery_ancestry_page_proof(
                context.material.capability(),
                &page.body,
                page.proof,
            )?;
            page.body
        } else {
            let page: RecoveryClaimPage = budget.io.read(stream.recv_mut()).await?;
            budget.add(false, &page)?;
            verify_recovery_claim_page_proof(
                context.material.capability(),
                &page.body,
                page.proof,
            )?;
            page.body
        };
        if page.account_id != header.account_id
            || page.topic_id != header.topic_id
            || page.endpoint_id != endpoint
            || page.nonce != nonce
            || page.chain_digest != header.chain_digest
            || page.page_index != index
        {
            return Err(AccountRecoveryError::InvalidClaim);
        }
        for operation in page.governance.into_inner() {
            let id = operation.unsigned.governance_op_id;
            if last.is_some_and(|last| last >= id)
                || (!ancestry
                    && !is_claimant_operation(
                        &operation,
                        header.device_id,
                        header.device_generation,
                    ))
            {
                return Err(AccountRecoveryError::InvalidClaim);
            }
            verify_governance_operation_crypto(context.account_id, &operation)?;
            bytes = bytes
                .checked_add(
                    encode_canonical_body(&operation)
                        .map_err(|_| AccountRecoveryError::InvalidClaim)?
                        .len(),
                )
                .filter(|bytes| *bytes <= header.aggregate_bytes as usize)
                .ok_or(AccountRecoveryError::InvalidClaim)?;
            operations.push(operation);
            if operations.len() > header.operation_count as usize {
                return Err(AccountRecoveryError::InvalidClaim);
            }
            last = Some(id);
        }
        index += 1;
        if page.complete {
            break;
        }
    }
    if operations.len() != header.operation_count as usize
        || bytes != header.aggregate_bytes as usize
        || recovery_chain_commitment(&operations).map_err(|_| AccountRecoveryError::InvalidClaim)?
            != (header.chain_digest, header.aggregate_bytes)
    {
        return Err(AccountRecoveryError::InvalidClaim);
    }
    Ok(Fragment {
        header,
        operations,
        authority_heads,
    })
}

fn missing(
    app: &HubApp,
    context: &AccountRecoveryContext,
    fragment: &Fragment,
) -> Result<Vec<GovernanceOpId>, AccountRecoveryError> {
    let local = load_current_governance(app.store(), context.account_id)?;
    let known = local
        .operations()
        .iter()
        .chain(fragment.operations.iter())
        .map(|op| op.unsigned.governance_op_id)
        .collect::<BTreeSet<_>>();
    Ok(fragment
        .operations
        .iter()
        .flat_map(|op| {
            op.closure_parents(|parent| known.contains(parent))
                .iter()
                .copied()
        })
        .chain(fragment.authority_heads.iter().copied())
        .filter(|id| !known.contains(id))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect())
}

pub(super) async fn request_ancestry(
    stream: &mut HubBiStream,
    budget: &mut ExchangeBudget,
    app: &HubApp,
    context: &AccountRecoveryContext,
    fragment: &mut Fragment,
    local_endpoint: IrohEndpointId,
    remote_endpoint: IrohEndpointId,
) -> Result<(), AccountRecoveryError> {
    loop {
        let requested = missing(app, context, fragment)?
            .into_iter()
            .take(64)
            .collect::<Vec<_>>();
        let request = RecoveryAncestryRequestBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: context.account_id,
            topic_id: context.material.topic_id(),
            endpoint_id: local_endpoint,
            nonce: fragment.header.nonce,
            requested: BoundedVec::new(requested.clone())?,
        };
        let proof =
            create_recovery_ancestry_request_proof(context.material.capability(), &request)?;

        let frame = RecoveryAncestryRequest {
            body: request,
            proof,
        };
        budget.add(true, &frame)?;
        budget.io.write(stream.send_mut(), &frame).await?;
        if !requested.is_empty() {
            let ancestry = receive_fragment(
                stream,
                budget,
                context,
                RecoveryClaimKind::RESPONSE,
                remote_endpoint,
                fragment.header.nonce,
                true,
            )
            .await?;
            let received = ancestry
                .operations
                .iter()
                .map(|op| op.unsigned.governance_op_id)
                .collect::<BTreeSet<_>>();
            if !requested.iter().all(|id| received.contains(id)) {
                return Err(AccountRecoveryError::InvalidClaim);
            }
            let mut union = fragment
                .operations
                .drain(..)
                .map(|op| (op.unsigned.governance_op_id, op))
                .collect::<BTreeMap<_, _>>();
            for operation in ancestry.operations {
                let id = operation.unsigned.governance_op_id;
                if let Some(existing) = union.get(&id) {
                    if encode_canonical_body(existing)
                        .map_err(|_| AccountRecoveryError::InvalidClaim)?
                        != encode_canonical_body(&operation)
                            .map_err(|_| AccountRecoveryError::InvalidClaim)?
                    {
                        return Err(AccountRecoveryError::InvalidClaim);
                    }
                } else {
                    union.insert(id, operation);
                }
            }
            fragment.operations = union.into_values().collect();
            recovery_chain_commitment(&fragment.operations)
                .map_err(|_| AccountRecoveryError::InvalidClaim)?;
        } else {
            return Ok(());
        }
    }
}

pub(super) async fn serve_ancestry(
    stream: &mut HubBiStream,
    budget: &mut ExchangeBudget,
    app: &HubApp,
    context: &AccountRecoveryContext,
    local_endpoint: IrohEndpointId,
    remote_endpoint: IrohEndpointId,
    nonce: [u8; 32],
) -> Result<(), AccountRecoveryError> {
    loop {
        let request: RecoveryAncestryRequest = budget.io.read(stream.recv_mut()).await?;
        budget.add(false, &request)?;
        verify_recovery_ancestry_request_proof(
            context.material.capability(),
            &request.body,
            request.proof,
        )?;
        if request.body.account_id != context.account_id
            || request.body.topic_id != context.material.topic_id()
            || request.body.endpoint_id != remote_endpoint
            || request.body.nonce != nonce
        {
            return Err(AccountRecoveryError::InvalidClaim);
        }
        if request.body.requested.is_empty() {
            return Ok(());
        }
        let local = load_current_governance(app.store(), context.account_id)?;
        let records = local
            .operations()
            .iter()
            .map(|op| (op.unsigned.governance_op_id, op))
            .collect::<BTreeMap<_, _>>();
        let mut needed = request.body.requested.into_inner();
        let mut selected = BTreeMap::new();
        while let Some(id) = needed.pop() {
            if selected.contains_key(&id) {
                continue;
            }
            let op = records.get(&id).ok_or(AccountRecoveryError::InvalidClaim)?;
            needed.extend(op.closure_parents(|parent| records.contains_key(parent)));
            selected.insert(id, (*op).clone());
            if selected.len() > MAX_RECOVERY_CHAIN_OPERATIONS {
                return Err(AccountRecoveryError::InvalidClaim);
            }
        }
        let records = selected.into_values().collect::<Vec<_>>();
        send_fragment(
            stream,
            budget,
            context,
            header(
                context,
                RecoveryClaimKind::RESPONSE,
                local_endpoint,
                nonce,
                &records,
            )?,
            &records,
            true,
        )
        .await?;
    }
}
