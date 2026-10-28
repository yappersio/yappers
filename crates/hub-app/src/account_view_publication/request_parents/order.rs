//! Deterministic private-policy parent order over already authorized request directions.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use hub_core::ids::{AccountId, DeviceId, RelationshipEventId};
use hub_viewbase::RelationshipDirectionReduction;
use std::collections::BTreeMap;
#[cfg(test)]
mod tests;

/// A private parent selection cannot substitute a different pair or invent signed metadata.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum RequestParentOrderError {
    /// The two trusted directions do not describe the same account pair.
    #[error("request parent directions name different pairs")]
    Directions,
    /// A validated node has no matching exact signed request timestamp.
    #[error("request parent signed metadata is missing")]
    Timestamp,
}
/// Groups current authorized requested nodes newest-first per author, in stable author order.
/// Denied, buffered and unknown nodes cannot enter through trusted direction reductions.
pub(crate) fn group(
    local: &RelationshipDirectionReduction,
    peer: &RelationshipDirectionReduction,
    times: &BTreeMap<RelationshipEventId, u64>,
) -> Result<Vec<Vec<RelationshipEventId>>, RequestParentOrderError> {
    if local.event_account() == local.peer_account()
        || local.event_account() != peer.peer_account()
        || peer.event_account() != local.peer_account()
    {
        return Err(RequestParentOrderError::Directions);
    }
    let mut authors: BTreeMap<(AccountId, DeviceId, u32), Vec<(u64, RelationshipEventId)>> =
        BTreeMap::new();
    for node in local
        .accepted_requests()
        .iter()
        .chain(peer.accepted_requests())
    {
        let time = times
            .get(&node.event_id)
            .copied()
            .ok_or(RequestParentOrderError::Timestamp)?;
        authors
            .entry((
                node.event_account,
                node.author_device_id,
                node.author_device_generation,
            ))
            .or_default()
            .push((time, node.event_id));
    }
    Ok(authors
        .into_values()
        .map(|mut nodes| {
            nodes.sort_unstable_by(|left, right| right.cmp(left));
            nodes.into_iter().map(|(_, node)| node).collect()
        })
        .collect())
}
