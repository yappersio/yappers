//! Pure exact-byte grant convergence; no default policy or permission is synthesized.

use std::collections::{BTreeMap, BTreeSet};

use super::grants::GrantKind;
use super::grants::GrantState;
use super::grants::GrantUpdate;
use super::grants::StoreGrantState;
use super::grants::inspect_decision;
use super::ids::GrantId;
use super::ids::StoreId;
use crate::codec::CanonicalBytes;
use crate::{
    bounded::BoundedVec,
    codec::{CanonicalBody, CanonicalWireError, validate_nested_region},
};

use super::grants::{
    MAX_ACTIVE_GRANTS as MAX_ACTIVE, MAX_GRANT_DECISIONS as MAX_DECISIONS,
    MAX_RETIRED_GRANTS as MAX_RETIRED,
};

/// An exact grant merge cannot complete without changing or losing a policy decision.
#[derive(Debug, thiserror::Error)]
pub enum GrantMergeError {
    /// The incoming decisions were attributed to another store's namespace.
    #[error("grant decisions belong to a different store")]
    StoreMismatch,
    /// A canonical body or critical extension is invalid or not understood.
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    /// One input contains multiple decisions for the same kind and identifier.
    #[error("grant input repeats an identity")]
    DuplicateIdentity {
        /// Open grant-family code of the repeated decision.
        kind: GrantKind,
        /// Repeated grant identity within this store.
        id: GrantId,
    },
    /// Equal revisions contain different complete canonical decision bytes.
    #[error("equal grant revisions have different canonical bytes")]
    Conflict {
        /// Grant family in which the account must reconcile its decision.
        kind: GrantKind,
        /// Conflicting store-scoped grant identity.
        id: GrantId,
        /// Shared revision which cannot select either byte string as newer.
        revision: u32,
    },
    /// An opaque decision cannot be ordered or replaced by different bytes.
    #[error("opaque grant decision has different canonical bytes")]
    OpaqueConflict {
        /// Open grant family of the retained opaque decision.
        kind: GrantKind,
        /// Conflicting store-scoped identity.
        id: GrantId,
    },
    /// A current or merged ledger exceeds the specified separate state budgets.
    #[error("grant ledger exceeds active or retired capacity")]
    Capacity {
        /// Number of active decisions in the rejected ledger.
        active: usize,
        /// Number of retained revoked decisions in the rejected ledger.
        retired: usize,
    },
    /// Input work or total distinct decision count exceeds the collection ceiling.
    #[error("grant merge exceeds its bounded decision count")]
    DecisionLimit,
}

struct Decision<'a> {
    understood: Option<(u32, GrantState)>,
    bytes: &'a CanonicalBytes<GrantUpdate, 219>,
}

type Decisions<'a> = BTreeMap<(GrantKind, GrantId), Decision<'a>>;

/// Merges complete incoming decisions by `(kind, id)` and their inner revision.
///
/// Lower revisions retain current exact bytes; equal revisions must be identical.
/// Higher revisions retain the incoming exact bytes, including narrower budgets
/// and every even extension. Current container extensions are preserved unchanged:
/// this merges update bodies, not an independently versioned container policy.
/// Limits are checked on the final result, so revocation plus addition is order
/// independent. Inputs remain unchanged on conflict, Unknown or capacity refusal.
/// Unknown entry semantics count as retired and merge only on identical bytes.
/// The settled GC rule drops every understood revoked decision; a dropped contact
/// decision raises the revision floor.
pub fn merge_grant_updates(
    current: &StoreGrantState,
    source_store: StoreId,
    incoming: &[CanonicalBytes<GrantUpdate, 219>],
) -> Result<StoreGrantState, GrantMergeError> {
    merge_grant_updates_inner(
        current,
        source_store,
        incoming,
        super::grants::retained_in_ledger,
    )
}

/// Merges held registration decisions that are still waiting for their store's
/// acknowledgement. A revoked contact or WAKE decision stays in the owner's ledger
/// until its store acknowledges it and the owner retires it; a revoked provider
/// check leaves at once.
pub fn merge_pending_grant_updates(
    current: &StoreGrantState,
    source_store: StoreId,
    incoming: &[CanonicalBytes<GrantUpdate, 219>],
) -> Result<StoreGrantState, GrantMergeError> {
    merge_grant_updates_inner(
        current,
        source_store,
        incoming,
        super::grants::retained_pending_in_ledger,
    )
}

fn merge_grant_updates_inner(
    current: &StoreGrantState,
    source_store: StoreId,
    incoming: &[CanonicalBytes<GrantUpdate, 219>],
    retained: impl Fn(&CanonicalBytes<GrantUpdate, 219>) -> Result<bool, CanonicalWireError>,
) -> Result<StoreGrantState, GrantMergeError> {
    if current.store_id != source_store {
        return Err(GrantMergeError::StoreMismatch);
    }
    if incoming.len() > MAX_DECISIONS {
        return Err(GrantMergeError::DecisionLimit);
    }
    validate_nested_region(
        &current.ext,
        StoreGrantState::MAX_EXTENSION_BYTES,
        StoreGrantState::BODY_NAME,
    )?;
    let mut decisions = BTreeMap::new();
    for bytes in current.updates.as_slice() {
        let (identity, decision) = read_decision(bytes)?;
        if decisions.insert(identity, decision).is_some() {
            return Err(GrantMergeError::DuplicateIdentity {
                kind: identity.0,
                id: identity.1,
            });
        }
    }
    check_capacity(&decisions)?;
    let mut incoming_ids = BTreeSet::new();
    for bytes in incoming {
        let (identity, candidate) = read_decision(bytes)?;
        if !incoming_ids.insert(identity) {
            return Err(GrantMergeError::DuplicateIdentity {
                kind: identity.0,
                id: identity.1,
            });
        }
        if let Some(existing) = decisions.get(&identity) {
            if candidate.bytes.as_bytes() == existing.bytes.as_bytes() {
                continue;
            }
            let (Some((candidate_revision, _)), Some((existing_revision, _))) =
                (candidate.understood, existing.understood)
            else {
                return Err(GrantMergeError::OpaqueConflict {
                    kind: identity.0,
                    id: identity.1,
                });
            };
            if candidate_revision < existing_revision {
                continue;
            }
            if candidate_revision == existing_revision {
                return Err(GrantMergeError::Conflict {
                    kind: identity.0,
                    id: identity.1,
                    revision: candidate_revision,
                });
            }
        }
        decisions.insert(identity, candidate);
        if decisions.len() > MAX_DECISIONS {
            return Err(GrantMergeError::DecisionLimit);
        }
    }
    // The GC rule: a decision it drops leaves the ledger, as it leaves the store's grant
    // table, and a dropped revoked contact decision raises the revision floor to its
    // revision exactly as the store's apply does.
    let mut floor = super::grants::revision_floor(current);
    let mut kept = BTreeMap::new();
    for (identity, decision) in decisions {
        if retained(decision.bytes)? {
            kept.insert(identity, decision);
        } else if let Some(revision) = super::grants::floored(decision.bytes)? {
            floor = floor.max(revision);
        }
    }
    let decisions = kept;
    check_capacity(&decisions)?;
    let updates = decisions
        .into_values()
        .map(|decision| decision.bytes.clone())
        .collect();
    let mut ext = current.ext.clone();
    if floor != super::grants::revision_floor(current) {
        ext.revision_floor = Some(floor);
    }
    Ok(StoreGrantState {
        store_id: current.store_id,
        updates: BoundedVec::new(updates).map_err(|_| GrantMergeError::DecisionLimit)?,
        ext,
    })
}

fn read_decision(
    bytes: &CanonicalBytes<GrantUpdate, 219>,
) -> Result<((GrantKind, GrantId), Decision<'_>), CanonicalWireError> {
    let (update, understood) = inspect_decision(bytes)?;
    Ok(((update.kind, update.id), Decision { understood, bytes }))
}

fn check_capacity(decisions: &Decisions<'_>) -> Result<(), GrantMergeError> {
    let active = decisions
        .values()
        .filter(|decision| {
            decision
                .understood
                .is_some_and(|(_, state)| state == GrantState::ACTIVE)
        })
        .count();
    let retired = decisions.len() - active;
    if active > MAX_ACTIVE || retired > MAX_RETIRED {
        return Err(GrantMergeError::Capacity { active, retired });
    }
    Ok(())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod capacity_tests;

#[cfg(test)]
mod forward_tests;
