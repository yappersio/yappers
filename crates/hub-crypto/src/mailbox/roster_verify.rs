//! Service admission and root/slot separation. No I/O. I07/I16: cryptographic
//! roster validity never replaces the durable admission revision/hash floor.

use hub_core::{
    mailbox::{
        ids::{AllocationId, StoreId},
        provisioning::{Plan, RootSlotRoster},
    },
    wire::{Ed25519PublicKey, X25519PublicKey},
};

use super::{PersistentDomain, slot_id, verify_persistent};
use crate::{CryptoError, provider};

/// Verifies service admission, root recovery signature, slot IDs and approved ceilings.
/// The store must separately check the durable allocation binding and roster floor.
pub fn verify_roster(
    roster: &RootSlotRoster,
    pinned_service: Ed25519PublicKey,
    expected_store: StoreId,
    expected_allocation: AllocationId,
) -> Result<(), CryptoError> {
    crate::canonical::understood_body(roster)?;
    if roster.store_id != expected_store || roster.allocation != expected_allocation {
        return Err(CryptoError::SigningIdentityMismatch);
    }
    let certificate = roster
        .certificate
        .decode()
        .map_err(crate::canonical::error)?;
    verify_persistent(
        pinned_service,
        PersistentDomain::Allocation,
        &[],
        &certificate
            .unsigned_bytes()
            .map_err(crate::canonical::error)?,
        certificate.signature,
    )?;
    verify_persistent(
        Ed25519PublicKey::from_bytes(certificate.recovery_key),
        PersistentDomain::SlotRoster,
        &[],
        &roster.unsigned_bytes().map_err(crate::canonical::error)?,
        roster.signature,
    )?;
    provider::validate_hpke_public_key(X25519PublicKey::from_bytes(
        certificate.recovery_encryption_key,
    ))?;
    let operating = roster.plan.decode().map_err(crate::canonical::error)?;
    let allowed = certificate.plan.decode().map_err(crate::canonical::error)?;
    if !within_plan(&operating, &allowed) {
        return Err(CryptoError::InvalidProtocolBody);
    }
    for bytes in roster.slots.as_slice() {
        let slot = bytes.decode().map_err(crate::canonical::error)?;
        if slot_id(Ed25519PublicKey::from_bytes(slot.slot_key), expected_store)? != slot.slot {
            return Err(CryptoError::SigningIdentityMismatch);
        }
    }
    Ok(())
}

fn within_plan(value: &Plan, limit: &Plan) -> bool {
    value.retention_days <= limit.retention_days
        && value.max_items <= limit.max_items
        && value.max_bytes <= limit.max_bytes
        && value.max_grants <= limit.max_grants
        && value.recovery_budget_bytes <= limit.recovery_budget_bytes
        && value.authority_budget_bytes <= limit.authority_budget_bytes
        && value.authority_max_snapshots <= limit.authority_max_snapshots
}
