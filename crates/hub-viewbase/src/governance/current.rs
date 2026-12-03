//! Inbox-free authority witness backed by the same bounded governance reducer.

use super::*;
use hub_core::codec::CanonicalWireError;
use hub_core::{
    governance::{
        DeviceAuthorizedPayload as CurrentAuthorization, GovernanceEnvelope as CurrentEnvelope,
    },
    manifest::DeviceManifest as CurrentManifest,
};

/// Validation failures preserve unknown canonical evidence instead of treating it as permission.
#[derive(Debug, thiserror::Error)]
pub enum MailboxAuthorityError {
    /// A current-family body is malformed or contains unknown critical semantics.
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    /// The shared graph budget or its validated references failed.
    #[error(transparent)]
    Reduction(#[from] GovernanceReduceError),
    /// Exact governance bytes exceed the existing 64 MiB authority closure bound.
    #[error("mailbox governance exceeds the bounded closure byte budget")]
    ByteLimit,
    /// An operation identity was repeated or supplied with inconsistent exact bytes.
    #[error("mailbox governance contains a repeated operation identity")]
    DuplicateIdentity,
    /// The complete source did not include every causal parent.
    #[error("mailbox governance has missing causal evidence")]
    Incomplete,
    /// An operation holds an action or signer this build cannot read and may not ignore: the
    /// account needs a newer app, and its authority stays at what this build last accepted.
    #[error("mailbox governance needs a newer app")]
    NeedsNewerApp,
    /// Some supplied operation failed signature, signer or causal authority validation.
    #[error("mailbox governance contains a rejected operation")]
    Rejected,
    /// A supplied manifest disagrees with the known projection of its complete governance.
    #[error("mailbox manifest does not match complete governance")]
    ManifestMismatch,
    /// Authority sources for different accounts cannot be combined.
    #[error("mailbox authority accounts differ")]
    AccountMismatch,
}

struct CurrentAuthority {
    account: AccountId,
    operations: Vec<CurrentEnvelope>,
    reduction: SemanticReduction<CurrentAuthorization>,
    manifest: Result<CurrentManifest, ManifestError>,
    fingerprint: [u8; 32],
}

/// Complete verified governance, including revocations even when no active manifest remains.
/// Absence of a certified sender from this witness is not evidence of revocation.
#[derive(Clone)]
pub struct ValidatedMailboxAuthority(Arc<CurrentAuthority>);

impl std::fmt::Debug for ValidatedMailboxAuthority {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("ValidatedMailboxAuthority")
            .field("account", &self.account())
            .field("operations", &self.0.operations.len())
            .finish_non_exhaustive()
    }
}

impl ValidatedMailboxAuthority {
    /// Verifies exact current-format bytes before passing their semantics to the shared DAG.
    pub fn validate(
        account: AccountId,
        operations: Vec<CurrentEnvelope>,
    ) -> Result<Self, MailboxAuthorityError> {
        Self::admit(account, operations, GovernanceAdmission::VerifyCrypto)
    }

    /// Reuses the existing authority owner's closed signature validation for a complete peer closure.
    pub fn from_verified_closure(
        closure: &crate::ValidatedGovernanceClosure,
    ) -> Result<Self, MailboxAuthorityError> {
        Self::admit(
            closure.account_id(),
            closure.operations().to_vec(),
            GovernanceAdmission::TrustedCatalog,
        )?
        .with_manifest(closure.manifest().clone())
    }

    fn admit(
        account: AccountId,
        mut operations: Vec<CurrentEnvelope>,
        admission: GovernanceAdmission,
    ) -> Result<Self, MailboxAuthorityError> {
        enforce_governance_operation_limit(operations.len())?;
        operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
        let mut previous = None;
        let mut bytes = 0_usize;
        let mut fingerprint = blake3::Hasher::new();
        fingerprint.update(account.as_bytes());
        if operations
            .iter()
            .any(|operation| operation.semantics() == GovernanceSemantics::NeedsNewerApp)
        {
            return Err(MailboxAuthorityError::NeedsNewerApp);
        }
        for operation in &operations {
            let id = operation.unsigned.governance_op_id;
            if previous == Some(id) {
                return Err(MailboxAuthorityError::DuplicateIdentity);
            }
            previous = Some(id);
            let canonical = encode_canonical_body(operation)?;
            // Public callers can construct future-critical values directly; a
            // closed witness requires known canonical semantics, not just a signature.
            let _: CurrentEnvelope = decode_canonical_body(&canonical)?;
            bytes = bytes
                .checked_add(canonical.len())
                .ok_or(MailboxAuthorityError::ByteLimit)?;
            if bytes > hub_core::hub_card_governance_bootstrap::MAX_HUB_CARD_GOVERNANCE_BOOTSTRAP_AGGREGATE_CLOSURE_BYTES {
                return Err(MailboxAuthorityError::ByteLimit);
            }
            fingerprint.update(
                &u32::try_from(canonical.len())
                    .map_err(|_| MailboxAuthorityError::ByteLimit)?
                    .to_be_bytes(),
            );
            fingerprint.update(&canonical);
        }
        let (nodes, statuses) =
            validate_and_dedupe::<Current>(account, operations.iter(), admission);
        let reduction = reduce_semantic_governance::<Current>(account, &nodes, statuses)?;
        if !reduction.buffered.is_empty() {
            return Err(MailboxAuthorityError::Incomplete);
        }
        if !reduction.rejected.is_empty() {
            return Err(MailboxAuthorityError::Rejected);
        }
        let manifest = derive_manifest(
            account,
            reduction.accepted_count,
            &reduction.governance_heads,
            &reduction.devices,
        );
        let fingerprint = *fingerprint.finalize().as_bytes();
        drop(nodes);
        Ok(Self(Arc::new(CurrentAuthority {
            account,
            operations,
            reduction,
            manifest,
            fingerprint,
        })))
    }

    /// Accepts future ignorable manifest fields only when every known authority field agrees.
    pub fn with_manifest(self, manifest: CurrentManifest) -> Result<Self, MailboxAuthorityError> {
        let manifest: CurrentManifest = decode_canonical_body(&encode_canonical_body(&manifest)?)?;
        manifest
            .validate_integrity()
            .map_err(|_| MailboxAuthorityError::ManifestMismatch)?;
        let expected = self
            .manifest()
            .map_err(|_| MailboxAuthorityError::ManifestMismatch)?;
        let a = &expected.id_body;
        let b = &manifest.id_body;
        if a.account_id != b.account_id
            || a.generation != b.generation
            || a.governance_heads != b.governance_heads
            || a.active_devices != b.active_devices
        {
            return Err(MailboxAuthorityError::ManifestMismatch);
        }
        Ok(Self(Arc::new(CurrentAuthority {
            account: self.0.account,
            operations: self.0.operations.clone(),
            reduction: self.0.reduction.clone(),
            manifest: Ok(manifest),
            fingerprint: self.0.fingerprint,
        })))
    }

    /// Account authenticated by every accepted governance operation.
    pub fn account(&self) -> AccountId {
        self.0.account
    }
    /// Current active manifest; conflicts and loss of every active device stay explicit.
    pub fn manifest(&self) -> Result<&CurrentManifest, ManifestError> {
        self.0.manifest.as_ref().map_err(Clone::clone)
    }
    /// Exact accepted current-format operations for durable evidence retention and union.
    pub fn operations(&self) -> &[CurrentEnvelope] {
        &self.0.operations
    }
    /// Current accepted frontier for non-regression guards.
    pub fn governance_heads(&self) -> &[GovernanceOpId] {
        &self.0.reduction.governance_heads
    }
    /// Commitment to the exact sorted complete operation set for local compare-and-swap.
    pub fn fingerprint(&self) -> [u8; 32] {
        self.0.fingerprint
    }
    /// Number of accepted operations, independent of wall-clock recency.
    pub fn generation(&self) -> usize {
        self.0.operations.len()
    }
    /// Whether an earlier trusted frontier is contained in this complete source.
    pub fn contains(&self, operation: GovernanceOpId) -> bool {
        self.0
            .operations
            .binary_search_by_key(&operation, |value| value.unsigned.governance_op_id)
            .is_ok()
    }
    /// Explicit accepted revocation floors; an uncached or newer generation is not revoked.
    pub fn revocation_floors(&self) -> impl Iterator<Item = (DeviceId, u32)> + '_ {
        self.0.reduction.devices.iter().filter_map(|device| {
            device
                .generations
                .iter()
                .filter(|generation| !generation.freezes.is_empty())
                .map(|generation| generation.device_generation)
                .max()
                .map(|generation| (device.device_id, generation))
        })
    }
    /// Rejects only generations covered by accepted revocation evidence, never cache absence.
    pub fn known_revoked(&self, device: DeviceId, generation: u32) -> bool {
        self.revocation_floors()
            .any(|(known, floor)| known == device && generation <= floor)
    }
    /// Unions separately authenticated evidence; no timestamp decides which authority wins.
    pub fn union(&self, other: &Self) -> Result<Self, MailboxAuthorityError> {
        if self.account() != other.account() {
            return Err(MailboxAuthorityError::AccountMismatch);
        }
        let mut operations = BTreeMap::new();
        for operation in self.operations().iter().chain(other.operations()) {
            match operations.entry(operation.unsigned.governance_op_id) {
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(operation);
                }
                // Finding #5: a re-signed copy (same body, same signer) is the same operation;
                // this authority's copy is kept. Another body under one id stays an error.
                std::collections::btree_map::Entry::Occupied(entry)
                    if !same_governance_operation(entry.get(), operation) =>
                {
                    return Err(MailboxAuthorityError::DuplicateIdentity);
                }
                std::collections::btree_map::Entry::Occupied(_) => {}
            }
        }
        Self::validate(self.account(), operations.into_values().cloned().collect())
    }
}

#[cfg(test)]
#[path = "current/tests.rs"]
mod tests;
