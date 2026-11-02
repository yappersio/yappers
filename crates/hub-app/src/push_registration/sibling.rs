//! Content-free own-sibling hints address only exact cached root-approved slots.
//! Space payloads and membership never enter mailbox storage or this request.
use super::{PushAttemptError, registration, transport::PushNetwork};
use crate::mailbox::{connections::AccountMailboxConnections, resources::store_turn_deadline};
use hub_core::{
    ids::DeviceId,
    mailbox::ids::{SlotId, StoreId},
};
use hub_crypto::{EntropySource, OsEntropy};
use std::sync::Arc;
use tokio::time::timeout_at;

pub(super) async fn wake(
    network: &PushNetwork,
    target: (DeviceId, u32),
) -> Result<(), PushAttemptError> {
    if target == (network.device.device_id(), network.device.generation()) {
        return Err(PushAttemptError::Retry);
    }
    let resources = network
        .app
        .mailbox_resources
        .get(network.account_id)
        .map_err(|_| PushAttemptError::Retry)?;
    let mut opportunity = resources
        .fetch
        .begin_wait()
        .await
        .map_err(|_| PushAttemptError::Retry)?;
    let stores = registration::selected(network, &resources, &opportunity).await?;
    let catalog = network
        .app
        .mailbox_catalog()
        .map_err(|_| PushAttemptError::Retry)?;
    let connections = AccountMailboxConnections::with_account_resources(
        network.account_id,
        network.app.shared_store(),
        Arc::clone(&network.device),
        catalog,
        &resources,
        false,
    );
    let mut accepted = false;
    for (index, service) in stores.iter().copied().enumerate() {
        let until = store_turn_deadline(opportunity.deadline(), stores.len().saturating_sub(index))
            .map_err(|_| PushAttemptError::Retry)?;
        let app = Arc::clone(&network.app);
        let account = network.account_id;
        let permit = timeout_at(until, Arc::clone(&resources.setup).acquire_owned())
            .await
            .map_err(|_| PushAttemptError::Retry)?
            .map_err(|_| PushAttemptError::Retry)?;
        let lease = opportunity.lease();
        let slots = timeout_at(
            until,
            tokio::task::spawn_blocking(move || {
                let (_permit, _lease) = (permit, lease);
                targets(app.store(), account, target, service)
            }),
        )
        .await
        .map_err(|_| PushAttemptError::Retry)?
        .map_err(|_| PushAttemptError::Retry)??;
        if slots.is_empty() {
            continue;
        }
        let result = timeout_at(until, async {
            let now = network
                .app
                .message_clock()
                .now_ms(super::transport::wall_ms());
            let connection = connections
                .connect_configured_slot(
                    until,
                    &mut opportunity,
                    &network.endpoint,
                    service,
                    None,
                    now,
                    &mut OsEntropy,
                )
                .await
                .map_err(|_| PushAttemptError::Retry)?;
            let mut id = [0; 16];
            OsEntropy
                .fill(&mut id)
                .map_err(|_| PushAttemptError::Retry)?;
            registration::outcome(
                connection
                    .wake_siblings(&mut opportunity, id, &slots)
                    .await
                    .map(|reply| reply.state),
            )
        })
        .await;
        accepted |= matches!(result, Ok(Ok(())));
    }
    if accepted {
        Ok(())
    } else {
        Err(PushAttemptError::Retry)
    }
}

fn targets(
    store: &hub_store::Store,
    account: hub_core::ids::AccountId,
    target: (DeviceId, u32),
    service: StoreId,
) -> Result<Vec<SlotId>, PushAttemptError> {
    let current = store
        .mailbox()
        .control_authority_snapshot(account, account, target.0, target.1)
        .map_err(|_| PushAttemptError::Retry)?
        .ok_or(PushAttemptError::Retry)?;
    if !current.active() {
        return Ok(Vec::new());
    }
    let row = store
        .mailbox()
        .store_control(account, service)
        .map_err(|_| PushAttemptError::Retry)?
        .ok_or(PushAttemptError::Retry)?;
    let roster = row.roster.decode().map_err(|_| PushAttemptError::Retry)?;
    let mut slots = Vec::new();
    for exact in roster.slots.as_slice() {
        let entry = exact.decode().map_err(|_| PushAttemptError::Retry)?;
        if let Some(rule) = entry.activation_rule {
            let rule = rule.decode().map_err(|_| PushAttemptError::Retry)?;
            if rule.account == account && rule.device == target.0 && rule.generation == target.1 {
                slots.push(entry.slot);
            }
        }
    }
    // Immediate/later-enrolled slots require their retained accepted proposal
    // mapping. Unknown mapping remains pending; never guess or broadcast it.
    let authority = store
        .mailbox()
        .load_control_authority(account, account)
        .map_err(|_| PushAttemptError::Retry)?
        .ok_or(PushAttemptError::Retry)?;
    let manifest = authority.manifest().map_err(|_| PushAttemptError::Retry)?;
    let context = hub_crypto::mailbox::SlotProposalContext::enrollment(
        &roster
            .certificate
            .decode()
            .map_err(|_| PushAttemptError::Retry)?,
    )
    .map_err(|_| PushAttemptError::Retry)?;
    for row in store
        .mailbox()
        .approved_slot_proposals(account)
        .map_err(|_| PushAttemptError::Retry)?
    {
        if row.store != service || row.context != *context.digest() {
            continue;
        }
        for exact in row.proposals.as_slice() {
            let batch = exact.decode().map_err(|_| PushAttemptError::Retry)?;
            if (batch.device, batch.generation) != target {
                continue;
            }
            let verified =
                hub_crypto::mailbox::verify_slot_proposal_batch(&batch, &context, manifest)
                    .map_err(|_| PushAttemptError::Retry)?;
            for proof in verified.batch().proposals.as_slice() {
                let proof = proof.decode().map_err(|_| PushAttemptError::Retry)?;
                if roster.slots.as_slice().iter().any(|exact| {
                    exact.decode().is_ok_and(|slot| {
                        !slot.pending && slot.slot == proof.slot && slot.slot_key == proof.slot_key
                    })
                }) {
                    slots.push(proof.slot);
                }
            }
        }
    }
    slots.sort_unstable();
    slots.dedup();
    Ok(slots)
}
