//! Complete client-side root, ordering, commitment, card and route verification.
use hub_core::{
    friend_recovery::{RecoveryReadPage, RecoveryReadSnapshot},
    governance::GovernanceEnvelope,
    ids::GovernanceOpId,
    manifest_authority::ManifestAuthorityCommitment,
};

/// Fully root-verified complete history, never a partial snapshot.
pub struct FetchedRecoveryClosure {
    snapshot: RecoveryReadSnapshot,
    governance: Vec<GovernanceEnvelope>,
}
impl FetchedRecoveryClosure {
    /// Complete immutable snapshot whose card and routes passed verification.
    pub fn snapshot(&self) -> &RecoveryReadSnapshot {
        &self.snapshot
    }
    /// Every root-verified operation in strict ID order.
    pub fn governance(&self) -> &[GovernanceEnvelope] {
        &self.governance
    }
}
/// A stream-local read failure; no variant grants partial installation.
#[derive(Debug, thiserror::Error)]
pub enum RecoveryReadError {
    /// Remote refusal, unknown outcome or unavailable transport.
    #[error("recovery service is unavailable")]
    Unavailable,
    /// Authenticated friend holds no matching complete history.
    #[error("recovery history was not found")]
    HistoryNotFound,
    /// EOF, timeout or completion requirements were not satisfied.
    #[error("recovery history is incomplete or unsupported")]
    Incomplete,
    /// The selected immutable commitment differs.
    #[error("recovery snapshot changed")]
    SnapshotChanged,
    /// Proof, body, routing or root history validation failed.
    #[error("recovery proof or history is invalid")]
    InvalidHistory,
    /// A declared count, byte or page limit was exceeded.
    #[error("recovery read exceeded its bound")]
    Limit,
    /// The friend's snapshot declares a history larger than one read may hold. Refused before
    /// any page is read; ask a friend or own device that holds a newer governance checkpoint.
    #[error(
        "this account's history ({declared} bytes) is larger than one restore can read \
         ({limit} bytes); restore from a friend or device that synced more recently, which holds \
         a newer checkpoint of it"
    )]
    HistoryTooLarge {
        /// The closure bytes the snapshot declares.
        declared: u64,
        /// What this read still admits.
        limit: u64,
    },
}

/// Incremental verifier; only finish releases a complete root-verified closure.
pub(super) struct RecoveryClosureReader {
    snapshot: RecoveryReadSnapshot,
    operations: Vec<GovernanceEnvelope>,
    bytes: usize,
    next_page: u32,
    last: Option<GovernanceOpId>,
    complete: bool,
}
impl RecoveryClosureReader {
    /// Checks the selected snapshot before retaining any operation bytes.
    pub(super) fn new(snapshot: RecoveryReadSnapshot) -> Result<Self, RecoveryReadError> {
        snapshot
            .validate_shape()
            .map_err(|_| RecoveryReadError::InvalidHistory)?;
        Ok(Self {
            snapshot,
            operations: Vec::new(),
            bytes: 0,
            next_page: 0,
            last: None,
            complete: false,
        })
    }
    /// Verifies one ordered root-signed page against the exact selection and counts.
    pub(super) fn accept(&mut self, page: &RecoveryReadPage) -> Result<(), RecoveryReadError> {
        page.validate_shape()
            .map_err(|_| RecoveryReadError::InvalidHistory)?;
        if self.complete
            || page.page_index != self.next_page
            || page.request_id != self.snapshot.request_id
            || page.account_id != self.snapshot.account_id
            || page.nonce != self.snapshot.nonce
        {
            return Err(RecoveryReadError::InvalidHistory);
        }
        if page.commitment != self.snapshot.commitment {
            return Err(RecoveryReadError::SnapshotChanged);
        }
        for operation in page.envelopes.as_slice() {
            if self
                .last
                .is_some_and(|last| last >= operation.unsigned.governance_op_id)
            {
                return Err(RecoveryReadError::InvalidHistory);
            }
            if self.operations.len() >= self.snapshot.commitment.operation_count as usize {
                return Err(RecoveryReadError::Limit);
            }
            hub_crypto::verify_governance_operation_crypto(self.snapshot.account_id, operation)
                .map_err(|_| RecoveryReadError::InvalidHistory)?;
            self.bytes = self
                .bytes
                .checked_add(
                    hub_core::codec::encode_canonical_body(operation)
                        .map_err(|_| RecoveryReadError::InvalidHistory)?
                        .len(),
                )
                .filter(|bytes| {
                    *bytes <= self.snapshot.commitment.aggregate_closure_byte_count as usize
                })
                .ok_or(RecoveryReadError::Limit)?;
            self.last = Some(operation.unsigned.governance_op_id);
            self.operations.push(operation.clone());
        }
        self.next_page = self
            .next_page
            .checked_add(1)
            .ok_or(RecoveryReadError::Limit)?;
        self.complete = page.complete;
        Ok(())
    }
    /// Requires complete counts/bytes/commitment, then checks every card and route.
    pub(super) fn finish(self) -> Result<FetchedRecoveryClosure, RecoveryReadError> {
        if !self.complete
            || self.operations.len() != self.snapshot.commitment.operation_count as usize
            || self.bytes != self.snapshot.commitment.aggregate_closure_byte_count as usize
        {
            return Err(RecoveryReadError::Incomplete);
        }
        let commitment = ManifestAuthorityCommitment::from_manifest_and_envelopes(
            &self.snapshot.manifest,
            &self.operations,
        )
        .map_err(|_| RecoveryReadError::InvalidHistory)?;
        if commitment != self.snapshot.commitment {
            return Err(RecoveryReadError::InvalidHistory);
        }
        hub_crypto::check_hub_card(&self.snapshot.card, &self.snapshot.manifest)
            .map_err(|_| RecoveryReadError::InvalidHistory)?;
        for route in self.snapshot.routes.as_slice() {
            let signer = self
                .snapshot
                .manifest
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .find(|device| {
                    device.device_id == route.unsigned.device_id
                        && device.device_generation == route.unsigned.device_generation
                })
                .ok_or(RecoveryReadError::InvalidHistory)?;
            if route.unsigned.account_id != self.snapshot.account_id {
                return Err(RecoveryReadError::InvalidHistory);
            }
            hub_crypto::verify_device_route_signature(signer.signing_public_key, route)
                .map_err(|_| RecoveryReadError::InvalidHistory)?;
        }
        Ok(FetchedRecoveryClosure {
            snapshot: self.snapshot,
            governance: self.operations,
        })
    }
}
