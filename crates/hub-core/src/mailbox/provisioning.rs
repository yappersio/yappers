//! Certified allocation plans and root-authorized device rosters.

use crate::{
    bounded::BoundedVec,
    codec::CanonicalShapeError,
    ids::{AccountId, DeviceId},
    wire::Ed25519Signature,
};

use super::ids::AllocationId;
use super::ids::SlotId;
use super::ids::StoreId;
use super::mailbox_body;
use super::work::WorkProof;

/// Protocol ceiling for certified original retention, in whole days.
///
/// bound: object -- one time window or age; nothing accumulates.
pub const MAX_RETENTION_DAYS: u16 = 30;
/// Protocol retention ceiling used to bound advertised ticket allowances.
///
/// bound: object -- one time window or age; nothing accumulates.
pub const MAX_RETENTION_SECONDS: u32 = MAX_RETENTION_DAYS as u32 * 24 * 60 * 60;
/// Maximum original retention in corrected milliseconds.
///
/// bound: object -- one time window or age; nothing accumulates.
pub const MAX_RETENTION_MS: u64 = MAX_RETENTION_SECONDS as u64 * 1000;
use crate::codec::CanonicalBytes;

crate::codec::extensions! {
    /// Account-root proof binding a signup to this service and allocation.
    pub struct SignupAccountExtensions {
        /// Account root public key.
        1 => account: AccountId,
        /// Root signature over store, service key and allocation recovery keys.
        2 => account_signature: Ed25519Signature,
    }
}

crate::codec::extensions! {
    /// Service-certified allocation owner, independent of its friends' grants.
    pub struct AllocationOwnerExtensions {
        /// Authenticated account admitted at signup.
        1 => account: AccountId,
    }
}

crate::codec::extensions! {
    /// Root administration of an allocation's admission lifecycle.
    pub struct RosterAdministrationExtensions {
        /// Closed allocations keep their final reader access and refuse all new inbox writes.
        1 => closed: bool,
        /// Service authority bound by the account root's signup proof.
        3 => service_key: [u8;32],
        /// Account-root proof of ownership of this service's recovery keys.
        5 => account_signature: Ed25519Signature,
        /// Verification staging on a closed allocation; existing grants stay disabled.
        7 => provisional: bool,
        /// Signed routing needed by a returning device for its final read of a closed allocation.
        60 => introduction: CanonicalBytes<super::service::StoreIntroduction, 476>,
    }
}

impl std::fmt::Debug for CanonicalBytes<super::service::StoreIntroduction, 476> {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("StoreIntroduction([SIGNED])")
    }
}

mailbox_body! {
    /// Certified resource ceilings; their bytes reserve no storage by themselves.
    Plan, max = 98, ext = 64, {
        /// Maximum original message retention, in whole days.
        retention_days: u16,
        /// Maximum resident inbox item count.
        max_items: u32,
        /// Maximum charged resident inbox bytes.
        max_bytes: u64,
        /// Maximum active grant count, including authority-read grants.
        max_grants: u16,
        /// Combined current and candidate recovery-record byte ceiling.
        recovery_budget_bytes: u32,
        /// Combined current, candidate and retired authority byte ceiling.
        authority_budget_bytes: u32,
        /// Maximum retained authority snapshot count.
        authority_max_snapshots: u16,
    }; validate = validate_plan
}

impl Plan {
    /// Default service certificate ceiling for ordinary mailbox admission.
    pub const DEFAULT_CERTIFICATE: Self = Self {
        retention_days: MAX_RETENTION_DAYS,
        max_items: 10_000,
        max_bytes: 16 * 1024 * 1024,
        max_grants: super::grants::MAX_ACTIVE_GRANTS as u16,
        recovery_budget_bytes: 48 * 1024 * 1024,
        authority_budget_bytes: 8 * 1024 * 1024,
        authority_max_snapshots: 8,
        ext: crate::codec::OpaqueExtensions::empty(),
    };
}

mailbox_body! {
    /// Service-signed allocation binding and approved resource ceilings.
    AllocationCertificate, max = 355, ext = 64, ext_type=AllocationOwnerExtensions, {
        /// Stable identity of the admitting store.
        store_id: StoreId,
        /// Seed-derived allocation identity admitted by the service.
        allocation: AllocationId,
        /// Per-store recovery Ed25519 verification key.
        recovery_key: [u8; 32],
        /// Per-store recovery HPKE public key.
        recovery_encryption_key: [u8; 32],
        /// Exact canonical approved plan.
        plan: CanonicalBytes<Plan, 98>,
        /// Stable certificate identity returned again for unchanged admission.
        certificate_id: [u8; 16],
        /// Service signature under the allocation signing domain.
        signature: Ed25519Signature,
    }; signature = signature
}

mailbox_body! {
    /// Root-attested predicate for a pending device's activation proof.
    ActivationRule, max = 197, ext = 64, {
        /// Account whose governance authorizes the device.
        account: AccountId,
        /// Device that must sign DEVICE_ACTIVATED.
        device: DeviceId,
        /// Authorized device generation.
        generation: u32,
        /// Authorized device Ed25519 verification key.
        signing_key: [u8; 32],
        /// Exact pending AUTHORIZE operation identity.
        authorization_id: [u8; 32],
    }; validate = validate_activation_rule
}

crate::codec::extensions! {
    /// The device a slot belongs to, so a roster can drop a revoked device's slot: a slot key is
    /// derived from the device's secret, and nothing else ties the slot to its device. Ignorable
    /// fields: a reader that does not know them keeps the slot as it is.
    pub struct RosterSlotExtensions {
        /// The device that holds the slot key.
        2 => device: DeviceId,
        /// That device's generation.
        4 => device_generation: u32,
    }
}

mailbox_body! {
    /// One slot's verifier and optional root-free activation predicate.
    RosterSlot, max = 313, ext = 64, ext_type=RosterSlotExtensions, {
        /// Store-scoped identity derived from the slot key.
        slot: SlotId,
        /// Device-held slot verification key.
        slot_key: [u8; 32],
        /// Whether activation proof is required before active slot effects.
        pending: bool,
        /// Present exactly for pending authorization.
        activation_rule: Option<CanonicalBytes<ActivationRule, 197>>,
    }; validate = validate_roster_slot
}

impl RosterSlot {
    /// The device and generation the slot is bound to, when its signer named them.
    #[must_use]
    pub fn device(&self) -> Option<(DeviceId, u32)> {
        Some((self.ext.device?, self.ext.device_generation?))
    }

    /// The slot bound to `device` at `generation`.
    #[must_use]
    pub fn bound_to(mut self, device: DeviceId, generation: u32) -> Self {
        self.ext.device = Some(device);
        self.ext.device_generation = Some(generation);
        self
    }

    /// Whether the slot belongs to a device `revoked` names at its generation. A slot no signer
    /// bound is never judged revoked.
    pub fn is_revoked(&self, revoked: impl Fn(DeviceId, u32) -> bool) -> bool {
        self.device()
            .is_some_and(|(device, generation)| revoked(device, generation))
    }
}

mailbox_body! {
    /// Exact root-signed control image replayable by an active device.
    RootSlotRoster, max = 11368, ext = 640, ext_type=RosterAdministrationExtensions, {
        /// Stable store whose ledger fences roster replay.
        store_id: StoreId,
        /// Allocation controlled by this signed roster.
        allocation: AllocationId,
        /// Recovery verifier that signs the complete roster.
        recovery_key: [u8; 32],
        /// Recovery encryption key bound by the certificate.
        recovery_encryption_key: [u8; 32],
        /// Operating plan within the signed certificate's ceilings.
        plan: CanonicalBytes<Plan, 98>,
        /// Service authorization for the allocation and plan.
        certificate: CanonicalBytes<AllocationCertificate, 355>,
        /// Monotonic roster revision retained by the admission ledger.
        revision: u64,
        /// Outer encryption epoch advanced only through Reset.
        epoch: u32,
        /// Nonempty, distinct slots in ascending SlotId order.
        slots: BoundedVec<CanonicalBytes<RosterSlot, 313>, 32>,
        /// Recovery-key signature over the unsigned roster.
        signature: Ed25519Signature,
    }; signature = signature; validate = validate_roster
}

mailbox_body! {
    /// Describe admission request signed by its seed-derived recovery key.
    SignupRequest, max = 743, ext = 128, ext_type=SignupAccountExtensions, {
        /// Requested stable allocation identity.
        allocation: AllocationId,
        /// Recovery verifier whose possession the signature proves.
        recovery_key: [u8; 32],
        /// Public key used to seal recovery records.
        recovery_encryption_key: [u8; 32],
        /// Explicit requested plan; absent for ordinary admission.
        requested_plan: Option<CanonicalBytes<Plan, 98>>,
        /// Signup-purpose work proof, required only under pressure.
        work: Option<CanonicalBytes<WorkProof, 352>>,
        /// Signature binding the exporter and complete unsigned Describe.
        signature: Ed25519Signature,
    }; signature = signature
}

fn validate_plan(plan: &Plan) -> Result<(), CanonicalShapeError> {
    if !(1..=MAX_RETENTION_DAYS).contains(&plan.retention_days)
        || usize::from(plan.max_grants) > super::grants::MAX_ACTIVE_GRANTS
        || plan.recovery_budget_bytes > 256 * 1024 * 1024
        || plan.authority_budget_bytes > 256 * 1024 * 1024
        || plan.authority_max_snapshots > 32
    {
        return Err(CanonicalShapeError::new("plan exceeds protocol ceilings"));
    }
    Ok(())
}

fn validate_roster_slot(slot: &RosterSlot) -> Result<(), CanonicalShapeError> {
    if slot.slot.is_zero() || slot.slot_key == [0; 32] {
        return Err(CanonicalShapeError::new(
            "slot identity and verifier must be nonzero",
        ));
    }
    if slot.pending != slot.activation_rule.is_some() {
        return Err(CanonicalShapeError::new(
            "pending slot requires activation rule",
        ));
    }
    Ok(())
}

fn validate_activation_rule(rule: &ActivationRule) -> Result<(), CanonicalShapeError> {
    if rule.account.as_bytes() == &[0; 32]
        || rule.device.as_bytes() == &[0; 32]
        || rule.generation == 0
        || rule.signing_key == [0; 32]
        || rule.authorization_id == [0; 32]
    {
        return Err(CanonicalShapeError::new(
            "activation rule requires a nonzero certified device binding",
        ));
    }
    Ok(())
}

fn validate_roster(roster: &RootSlotRoster) -> Result<(), CanonicalShapeError> {
    if roster.slots.is_empty() {
        return Err(CanonicalShapeError::new("roster must contain a slot"));
    }
    let mut previous = None;
    for bytes in roster.slots.as_slice() {
        let slot = bytes.decode().map_err(super::validation::child_error)?;
        if previous.is_some_and(|id| id >= slot.slot) {
            return Err(CanonicalShapeError::new(
                "roster slots must be sorted and distinct",
            ));
        }
        previous = Some(slot.slot);
    }
    let certificate = roster
        .certificate
        .decode()
        .map_err(super::validation::child_error)?;
    if roster.store_id != certificate.store_id
        || roster.allocation != certificate.allocation
        || roster.recovery_key != certificate.recovery_key
        || roster.recovery_encryption_key != certificate.recovery_encryption_key
    {
        return Err(CanonicalShapeError::new(
            "roster and certificate binding differs",
        ));
    }
    let plan = roster
        .plan
        .decode()
        .map_err(super::validation::child_error)?;
    let ceiling = certificate
        .plan
        .decode()
        .map_err(super::validation::child_error)?;
    if plan.retention_days > ceiling.retention_days
        || plan.max_items > ceiling.max_items
        || plan.max_bytes > ceiling.max_bytes
        || plan.max_grants > ceiling.max_grants
        || plan.recovery_budget_bytes > ceiling.recovery_budget_bytes
        || plan.authority_budget_bytes > ceiling.authority_budget_bytes
        || plan.authority_max_snapshots > ceiling.authority_max_snapshots
    {
        return Err(CanonicalShapeError::new("roster plan exceeds certificate"));
    }
    Ok(())
}
