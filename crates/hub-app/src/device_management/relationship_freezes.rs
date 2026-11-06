//! Device removal commits both its own lane cutoffs and observed acceptor prefixes for its requests.
//! The account evidence and document revision guards remain owned by the revoke transaction.
use super::*;
use hub_core::{account_view::AccountViewCheckpoint, wire::ContactState};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn prepare(
    app: &HubApp,
    checkpoint: &AccountViewCheckpoint,
    target: DeviceId,
    generation: u32,
) -> Result<Vec<PreparedRelationshipFreeze>, DeviceManagementError> {
    let account = checkpoint.account_id;
    let heads = checkpoint.snapshot.id_body.relationship_heads.as_slice();
    let key = |head: &hub_core::view::TrustedRelationshipLaneHead| {
        (
            head.event_account,
            head.peer_account,
            head.device_id,
            head.device_generation,
        )
    };
    let mut selected = heads
        .iter()
        .filter(|head| {
            head.event_account == account
                && head.device_id == target
                && head.device_generation == generation
        })
        .map(key)
        .collect::<BTreeSet<_>>();
    for contact in checkpoint.snapshot.id_body.contacts.as_slice() {
        if contact.state != ContactState::ACCEPTED {
            continue;
        }
        let Some(requested) = contact
            .requested
            .as_ref()
            .filter(|node| node.event_account == account)
        else {
            continue;
        };
        let request = app
            .store()
            .relationships()
            .requested_node(account, contact.peer_account, requested.event_id)?
            .ok_or(DeviceManagementError::StaleAccountView)?
            .decode()
            .map_err(|_| DeviceManagementError::StaleAccountView)?;
        let certificate =
            hub_crypto::mailbox::verify_live_request_signature(&request, request.recipient)
                .map_err(|_| DeviceManagementError::StaleAccountView)?;
        if certificate.device_id != target || certificate.device_generation != generation {
            continue;
        }
        let accepted = contact
            .accepted
            .as_ref()
            .ok_or(DeviceManagementError::StaleAccountView)?;
        let event = app
            .store()
            .relationships()
            .load_event(account, accepted.event_id)?
            .ok_or(DeviceManagementError::StaleAccountView)?;
        let body = &event.unsigned.id_body;
        selected.insert((
            body.account_id,
            body.peer_account,
            body.author_device_id,
            body.author_device_generation,
        ));
    }
    let heads = heads
        .iter()
        .filter(|head| selected.contains(&key(head)))
        .map(|head| RelationshipLaneHead {
            version: WireVersion::new(),
            account_id: head.event_account,
            peer_account: head.peer_account,
            device_id: head.device_id,
            device_generation: head.device_generation,
            lane_seq: head.lane_seq,
            event_id: head.event_id,
        })
        .collect();
    bind(checkpoint, heads)
}

/// Binds each of `heads` to the relationship document it is published in, at the revision
/// `checkpoint` holds.
pub(super) fn bind(
    checkpoint: &AccountViewCheckpoint,
    heads: Vec<RelationshipLaneHead>,
) -> Result<Vec<PreparedRelationshipFreeze>, DeviceManagementError> {
    let account = checkpoint.account_id;
    let documents = checkpoint
        .frontier
        .documents
        .as_slice()
        .iter()
        .filter_map(|frontier| {
            let descriptor = frontier.descriptor.relationship.as_ref()?;
            Some((descriptor.peer_account, (descriptor, frontier.revision)))
        })
        .collect::<BTreeMap<_, _>>();
    heads
        .into_iter()
        .map(|lane_head| {
            let peer = if lane_head.account_id == account {
                lane_head.peer_account
            } else {
                lane_head.account_id
            };
            let (descriptor, expected_revision) = documents
                .get(&peer)
                .ok_or(DeviceManagementError::StaleAccountView)?;
            Ok(PreparedRelationshipFreeze {
                lane_head,
                descriptor: RelationshipDocumentDescriptor::new((*descriptor).clone())?,
                expected_revision: *expected_revision,
            })
        })
        .collect()
}
