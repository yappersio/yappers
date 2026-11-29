//! Root approves only verified device-held slots in current seed-matching rosters.
//! All returned material is signed before root is locked; this module does no I/O.

use super::*;
use hub_core::{
    governance::{DeviceAuthorizedPayload, GovernanceEnvelope},
    mailbox::{
        provisioning::{ActivationRule, RosterSlot},
        sync_types::MailboxSyncState,
        ticket::DeviceCertificate,
    },
    wire::GovernanceActionKind,
};
use hub_crypto::{
    RootSigningKey, VerifiedPairingAuthorizationProposal,
    mailbox::{MailboxRootSecrets, verify_roster},
};

#[cfg(test)]
mod tests;

/// A store remains pending without receiving a newly approved slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RootSlotSkip {
    /// The store no longer has a current local root-signed roster.
    MissingRoster,
    /// The full root seed does not derive this allocation or recovery verifier.
    ForeignAllocation,
    /// The store has no existing explicit trusted service authority.
    UntrustedStore,
    /// No verified proposal exists, including a store added after the challenge.
    NoProposal,
}

/// Public signed credentials and private current state; Debug intentionally absent.
pub(crate) struct RootPairingCredentials {
    /// Exact root-attested device binding for the selected authorization.
    pub(crate) certificate: CanonicalBytes<DeviceCertificate, 262>,
    /// Current owner image with only approved roster/certificate changes.
    pub(crate) state: Option<MailboxSyncState>,
    /// Bounded reasons only, without target IDs or allocation bytes for logs.
    pub(crate) skipped: Vec<RootSlotSkip>,
}

/// Signs a pending slot only after seed, current roster and possession checks.
/// Root derivation is supplied by its unlocked session; a joiner seed is never derived.
/// Every roster it signs and the certificate list drop what belongs to a device `revoked`
/// names (claim 6): only accepted revocation evidence drops anything, so lifetime device churn
/// never fills the 32-entry bounds while the devices still authorized keep theirs.
#[allow(clippy::too_many_arguments)]
pub(crate) fn approve(
    root: &RootSigningKey,
    proposal: &VerifiedPairingAuthorizationProposal,
    operation: &GovernanceEnvelope,
    pending: bool,
    mut current: Option<MailboxSyncState>,
    mut roots: impl FnMut(StoreId) -> Result<MailboxRootSecrets, CryptoError>,
    pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
    revoked: impl Fn(hub_core::ids::DeviceId, u32) -> bool,
) -> Result<RootPairingCredentials, CryptoError> {
    let proposed = proposal.proposal();
    let account = root.account_id();
    if proposed.requested_account_id != account
        || operation.unsigned.id_body.account_id != account
        || operation.unsigned.id_body.action_kind != GovernanceActionKind::AUTHORIZE
        || current
            .as_ref()
            .is_some_and(|state| state.account != account)
    {
        return Err(CryptoError::SelectorMismatch);
    }
    hub_crypto::verify_governance_operation_crypto(account, operation)?;
    let payload = hub_core::codec::decode_canonical_body::<DeviceAuthorizedPayload>(
        operation.unsigned.id_body.action_payload.as_slice(),
    )
    .map_err(canonical)?;
    if payload.device_id != proposed.initiator_device_id
        || payload.device_generation != proposed.proposed_device_generation
        || payload.signing_public_key != proposed.signing_public_key
        || payload.encryption_public_key != proposed.encryption_public_key
    {
        return Err(CryptoError::SelectorMismatch);
    }
    let mut certificate = DeviceCertificate {
        device_id: proposed.initiator_device_id,
        device_generation: proposed.proposed_device_generation,
        signing_key: proposed.signing_public_key.into_bytes(),
        encryption_key: proposed.encryption_public_key.into_bytes(),
        pending,
        authorization_id: operation.unsigned.governance_op_id.into_bytes(),
        root_signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    if let Some(state) = &current {
        for exact in state.certificates.as_slice() {
            let old = exact.decode().map_err(canonical)?;
            if old.device_id == certificate.device_id
                && old.device_generation == certificate.device_generation
            {
                if old.signing_key != certificate.signing_key
                    || old.encryption_key != certificate.encryption_key
                    || old.authorization_id != certificate.authorization_id
                {
                    return Err(CryptoError::SelectorMismatch);
                }
                certificate.ext = old.ext;
            }
        }
    }
    let certificate =
        CanonicalBytes::from_value(&root.sign_mailbox_device_certificate(certificate)?)
            .map_err(canonical)?;
    let mut skipped = Vec::new();
    let batch = proposed
        .ext
        .slot_proposals
        .as_ref()
        .map(|batch| batch.decode())
        .transpose()
        .map_err(canonical)?;
    let Some(state) = &mut current else {
        if let Some(batch) = &batch {
            skipped.resize(batch.proposals.len(), RootSlotSkip::MissingRoster);
        }
        return Ok(RootPairingCredentials {
            certificate,
            state: None,
            skipped,
        });
    };
    let mut rosters = state.rosters.as_slice().to_vec();
    let mut named = std::collections::BTreeSet::new();
    if let Some(batch) = batch {
        for exact in batch.proposals.as_slice() {
            let slot = exact.decode().map_err(canonical)?;
            named.insert(slot.store_id);
            let found = rosters.iter().position(|roster| {
                roster
                    .decode()
                    .is_ok_and(|roster| roster.store_id == slot.store_id)
            });
            let Some(index) = found else {
                skipped.push(RootSlotSkip::MissingRoster);
                continue;
            };
            let pin = pins(slot.store_id);
            let Some(pin) = pin else {
                skipped.push(RootSlotSkip::UntrustedStore);
                continue;
            };
            let mut roster = rosters
                .get(index)
                .ok_or(CryptoError::SelectorMismatch)?
                .decode()
                .map_err(canonical)?;
            if roster.ext.closed == Some(true) || roster.ext.provisional == Some(true) {
                continue;
            }
            let secrets = roots(slot.store_id)?;
            if secrets.allocation() != slot.allocation
                || roster.allocation != slot.allocation
                || roster.recovery_key != secrets.recovery_signing().public_key().into_bytes()
                || roster.recovery_encryption_key
                    != secrets.recovery_encryption().public_key().into_bytes()
            {
                skipped.push(RootSlotSkip::ForeignAllocation);
                continue;
            }
            verify_roster(&roster, pin, slot.store_id, slot.allocation)?;
            let mut entries = roster.slots.as_slice().to_vec();
            let held = entries.len();
            entries.retain(|entry| {
                entry
                    .decode()
                    .is_ok_and(|entry| entry.slot == slot.slot || !entry.is_revoked(&revoked))
            });
            let pruned = entries.len() != held;
            let existing = entries
                .iter()
                .position(|entry| entry.decode().is_ok_and(|entry| entry.slot == slot.slot));
            let mut entry = existing
                .and_then(|index| entries.get(index))
                .map(|entry| entry.decode())
                .transpose()
                .map_err(canonical)?
                .unwrap_or(RosterSlot {
                    slot: slot.slot,
                    slot_key: slot.slot_key,
                    pending,
                    activation_rule: None,
                    ext: Default::default(),
                })
                .bound_to(
                    proposed.initiator_device_id,
                    proposed.proposed_device_generation,
                );
            if entry.slot_key != slot.slot_key {
                return Err(CryptoError::SelectorMismatch);
            }
            entry.pending = pending;
            entry.activation_rule = if pending {
                Some(
                    CanonicalBytes::from_value(&ActivationRule {
                        account,
                        device: proposed.initiator_device_id,
                        generation: proposed.proposed_device_generation,
                        signing_key: proposed.signing_public_key.into_bytes(),
                        authorization_id: operation.unsigned.governance_op_id.into_bytes(),
                        ext: Default::default(),
                    })
                    .map_err(canonical)?,
                )
            } else {
                None
            };
            let exact = CanonicalBytes::from_value(&entry).map_err(canonical)?;
            let unchanged = existing
                .and_then(|index| entries.get(index))
                .is_some_and(|old| *old == exact);
            if unchanged && !pruned {
                continue;
            }
            if let Some(index) = existing {
                *entries
                    .get_mut(index)
                    .ok_or(CryptoError::SelectorMismatch)? = exact;
            } else {
                entries.push(exact);
            }
            let mut ordered = entries
                .into_iter()
                .map(|entry| entry.decode().map(|value| (value.slot, entry)))
                .collect::<Result<Vec<_>, _>>()
                .map_err(canonical)?;
            ordered.sort_by_key(|(slot, _)| *slot);
            roster.slots = BoundedVec::new(ordered.into_iter().map(|(_, entry)| entry).collect())
                .map_err(|_| CryptoError::InvalidProtocolBody)?;
            roster.revision = roster
                .revision
                .checked_add(1)
                .ok_or(CryptoError::InvalidProtocolBody)?;
            let signed = secrets
                .recovery_signing()
                .sign_root_slot_roster(pin, roster)?;
            *rosters
                .get_mut(index)
                .ok_or(CryptoError::SelectorMismatch)? =
                CanonicalBytes::from_value(&signed).map_err(canonical)?;
        }
    }
    for exact in &rosters {
        let roster = exact.decode().map_err(canonical)?;
        if roster.ext.closed == Some(true) || roster.ext.provisional == Some(true) {
            continue;
        }
        if !named.contains(&exact.decode().map_err(canonical)?.store_id) {
            skipped.push(RootSlotSkip::NoProposal);
        }
    }
    state.rosters = BoundedVec::new(rosters).map_err(|_| CryptoError::InvalidProtocolBody)?;
    let target = certificate.decode().map_err(canonical)?.device_id;
    let mut certificates = state
        .certificates
        .as_slice()
        .iter()
        .filter_map(|exact| match exact.decode() {
            Ok(value)
                if value.device_id == target
                    || revoked(value.device_id, value.device_generation) =>
            {
                None
            }
            _ => Some(exact.clone()),
        })
        .collect::<Vec<_>>();
    certificates.push(certificate.clone());
    state.certificates =
        BoundedVec::new(certificates).map_err(|_| CryptoError::InvalidProtocolBody)?;
    state.publisher_revision = state
        .publisher_revision
        .checked_add(1)
        .ok_or(CryptoError::InvalidProtocolBody)?;
    Ok(RootPairingCredentials {
        certificate,
        state: current,
        skipped,
    })
}
