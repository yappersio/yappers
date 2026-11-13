//! Shared governance input implementation.

use super::*;

#[derive(Clone)]
pub(super) enum Action<A = DeviceAuthorizedPayload> {
    Authorize(Box<A>),
    RevokeWithLanes(DeviceRevokedWithLanesPayload),
    Activate(DeviceActivatedPayload),
    /// An action this build does not read but may ignore: an accepted link that changes no
    /// device state.
    Ignorable,
}

type ActionCopy<'a, F> = (
    &'a <F as Family>::Envelope,
    GovernanceSemantics,
    Option<Action<<F as Family>::Authorization>>,
);

#[derive(Clone)]
pub(super) struct Node<'a, F: Family = Current> {
    pub(super) envelope: &'a F::Envelope,
    pub(super) action: Action<F::Authorization>,
    pub(super) digest: Option<[u8; 32]>,
}

#[derive(Clone, Copy)]
pub(super) struct Revocation {
    pub(super) governance_op_id: GovernanceOpId,
    pub(super) frozen_seq: u64,
    pub(super) frozen_head: Option<OperationId>,
    pub(super) relationship_lane_map_root: SparseMerkleRoot,
    pub(super) room_lane_map_root: Option<SparseMerkleRoot>,
}

#[derive(Clone)]
pub(super) enum DagStatus {
    Accepted,
    Buffered(Vec<GovernanceOpId>),
    Rejected(GovernanceRejectionReason),
}

pub(super) fn validate_and_dedupe<'a, F: Family>(
    account_id: AccountId,
    operations: impl IntoIterator<Item = &'a F::Envelope>,
    admission: GovernanceAdmission,
) -> (
    BTreeMap<GovernanceOpId, Node<'a, F>>,
    BTreeMap<GovernanceOpId, DagStatus>,
) {
    // Each copy's action payload is decoded once, here, and reused below.
    let mut grouped: BTreeMap<GovernanceOpId, Vec<ActionCopy<'a, F>>> = BTreeMap::new();
    for operation in operations {
        let semantics = F::semantics(operation);
        grouped.entry(F::id(operation)).or_default().push((
            operation,
            semantics,
            decode_action::<F>(operation, semantics),
        ));
    }

    // Select the authorization's key before deduplication. Otherwise an unrelated
    // key can sign the same activation body/id and win the first-copy choice,
    // making acceptance depend on arrival order even when the valid copy exists.
    let known_ids: BTreeSet<_> = grouped.keys().copied().collect();
    let authorization_bindings: BTreeMap<_, _> = grouped
        .iter()
        .filter_map(|(id, copies)| {
            copies.iter().find_map(|(operation, _, action)| {
                let Some(Action::Authorize(payload)) = action else {
                    return None;
                };
                if !matches!(
                    F::signer(operation),
                    hub_core::governance::GovernanceSigner::Root
                ) || F::body(operation).account_id != account_id
                    || F::body(operation).action_kind != GovernanceActionKind::AUTHORIZE.code()
                    || F::body(operation).action_schema_version != 2
                    || !F::integrity(operation)
                {
                    return None;
                }
                Some((*id, payload.as_ref()))
            })
        })
        .collect();
    let mut nodes = BTreeMap::new();
    let mut statuses = BTreeMap::new();
    for (id, copies) in &grouped {
        let id = *id;
        let mut valid = None;
        let mut saw_wrong_account = false;
        let mut saw_wrong_activation_key = false;
        let mut saw_needs_newer_app = false;
        for (operation, semantics, action) in copies {
            let operation: &'a F::Envelope = operation;
            if F::body(operation).account_id != account_id {
                saw_wrong_account = true;
                continue;
            }
            if *semantics == GovernanceSemantics::NeedsNewerApp {
                saw_needs_newer_app = true;
                continue;
            }
            // A device-signed ignorable action is bound to an active device by
            // `validate_ignorable_device_signers`, once its causal past is reduced.
            if let hub_core::governance::GovernanceSigner::Device { signing_public_key } =
                F::signer(operation)
                && !matches!(action, Some(Action::Ignorable))
            {
                let payload = match action {
                    Some(Action::Activate(payload)) => Some(payload),
                    _ => None,
                };
                if payload.is_none_or(|payload| {
                    known_ids.contains(&payload.authorization_op_id)
                        && authorization_bindings
                            .get(&payload.authorization_op_id)
                            .is_none_or(|authorization| {
                                authorization.signing_key() != signing_public_key
                                    || authorization.device_id() != payload.device_id
                                    || authorization.generation() != payload.device_generation
                            })
                }) {
                    saw_wrong_activation_key = true;
                    continue;
                }
            }
            if matches!(admission, GovernanceAdmission::VerifyCrypto) && {
                #[cfg(test)]
                record_signature_check();
                !F::verify(account_id, operation)
            } {
                continue;
            }
            if let Some(action) = action.clone() {
                let digest = if matches!(admission, GovernanceAdmission::VerifyCrypto) {
                    let Some(digest) = envelope_digest::<F>(operation) else {
                        continue;
                    };
                    Some(digest)
                } else {
                    None
                };
                valid = Some(Node {
                    envelope: operation,
                    action,
                    digest,
                });
                break;
            }
        }
        if let Some(node) = valid {
            nodes.insert(id, node);
        } else {
            let reason = if saw_wrong_account {
                GovernanceRejectionReason::WrongAccount
            } else if saw_needs_newer_app {
                GovernanceRejectionReason::NeedsNewerApp
            } else if saw_wrong_activation_key {
                GovernanceRejectionReason::InvalidActivation
            } else {
                GovernanceRejectionReason::InvalidCryptography
            };
            statuses.insert(id, DagStatus::Rejected(reason));
        }
    }
    (nodes, statuses)
}

pub(crate) fn complete_governance_envelope_digest(
    operation: &GovernanceEnvelope,
) -> Option<[u8; 32]> {
    envelope_digest::<Current>(operation)
}
pub(super) fn envelope_digest<F: Family>(operation: &F::Envelope) -> Option<[u8; 32]> {
    let bytes = encode_canonical_body(operation).ok()?;
    Some(blake3::derive_key(
        COMPLETE_GOVERNANCE_ENVELOPE_DIGEST_DOMAIN,
        &bytes,
    ))
}

/// The action this build reads from `operation`, or `None` when its payload is malformed or it
/// needs a newer app. Every known kind is matched explicitly; anything else is ignorable or none.
pub(super) fn decode_action<F: Family>(
    operation: &F::Envelope,
    semantics: GovernanceSemantics,
) -> Option<Action<F::Authorization>> {
    match semantics {
        GovernanceSemantics::Known => {}
        GovernanceSemantics::Ignorable => return Some(Action::Ignorable),
        GovernanceSemantics::NeedsNewerApp => return None,
    }
    let body = F::body(operation);
    match GovernanceActionKind::from_code(body.action_kind)? {
        GovernanceActionKind::AUTHORIZE => decode_canonical_body(body.action_payload)
            .ok()
            .map(Box::new)
            .map(Action::Authorize),
        GovernanceActionKind::REVOKE_WITH_LANES => decode_canonical_body(body.action_payload)
            .ok()
            .map(Action::RevokeWithLanes),
        GovernanceActionKind::DEVICE_ACTIVATED => decode_canonical_body(body.action_payload)
            .ok()
            .map(Action::Activate),
        _ => None,
    }
}

impl<F: Family> Node<'_, F> {
    pub(super) fn body(&self) -> Body<'_> {
        F::body(self.envelope)
    }
    pub(super) fn signer(&self) -> hub_core::governance::GovernanceSigner {
        F::signer(self.envelope)
    }
}

pub(super) fn node<'n, 'op, F: Family>(
    nodes: &'n BTreeMap<GovernanceOpId, Node<'op, F>>,
    id: &GovernanceOpId,
) -> Result<&'n Node<'op, F>, GovernanceReduceError> {
    nodes
        .get(id)
        .ok_or(GovernanceReduceError::InternalInvariant)
}
pub(super) fn ordered_ids<F: Family>(
    nodes: &BTreeMap<GovernanceOpId, Node<'_, F>>,
) -> Vec<GovernanceOpId> {
    let mut ordered = nodes
        .iter()
        .map(|(id, node)| (node.body().logical_height, *id))
        .collect::<Vec<_>>();
    ordered.sort_unstable();
    ordered.into_iter().map(|(_, id)| id).collect()
}
