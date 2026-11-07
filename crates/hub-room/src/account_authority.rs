use std::collections::BTreeMap;

use hub_core::{
    codec::decode_canonical_body,
    governance::{DeviceRevokedWithLanesPayload, GovernanceActionKind, GovernanceEnvelope},
    ids::{AccountId, DeviceId, RoomId},
    manifest::DeviceManifest,
    manifest_authority::ManifestAuthorityCommitment,
};
use hub_viewbase::{
    CompleteGovernance, MAX_TRUSTED_MANIFESTS, ManifestCatalog, validate_complete_governance,
};

/// Validated room-scoped account authority assembled from one complete transfer.
#[derive(Debug)]
pub struct AcceptedRoomAccountAuthority {
    room_id: RoomId,
    account_id: AccountId,
    commitment: ManifestAuthorityCommitment,
    governance_envelopes: Vec<GovernanceEnvelope>,
    governance: CompleteGovernance,
    manifests: ManifestCatalog,
    current_manifest: DeviceManifest,
    historical_manifests: Vec<DeviceManifest>,
    /// ADR 0062: each removed device generation and the earliest instant the account's accepted
    /// governance removed it at.
    removals: BTreeMap<(DeviceId, u32), u64>,
}

impl AcceptedRoomAccountAuthority {
    pub fn new(
        room_id: RoomId,
        account_id: AccountId,
        commitment: ManifestAuthorityCommitment,
        governance_envelopes: Vec<GovernanceEnvelope>,
        historical_manifests: Vec<DeviceManifest>,
    ) -> Result<Self, RoomAccountAuthorityError> {
        if is_zero(room_id.as_bytes()) || is_zero(account_id.as_bytes()) {
            return Err(RoomAccountAuthorityError::InvalidScope);
        }
        let max_historical_manifests = MAX_TRUSTED_MANIFESTS - 1;
        if historical_manifests.len() > max_historical_manifests {
            return Err(RoomAccountAuthorityError::HistoricalManifestLimitExceeded {
                actual: historical_manifests.len(),
                limit: max_historical_manifests,
            });
        }
        if commitment.account_id != account_id {
            return Err(RoomAccountAuthorityError::AccountMismatch);
        }
        commitment
            .validate_envelopes(&governance_envelopes)
            .map_err(|_| RoomAccountAuthorityError::InvalidCommitment)?;

        let governance = validate_complete_governance(account_id, &governance_envelopes)
            .map_err(|_| RoomAccountAuthorityError::InvalidGovernance)?;
        if !governance.reduction().rejected.is_empty() {
            return Err(RoomAccountAuthorityError::RejectedGovernance);
        }
        let current_manifest = governance
            .authority_snapshot()
            .map_err(|_| RoomAccountAuthorityError::InvalidGovernance)?
            .manifest()
            .clone();
        if current_manifest.id_body.account_id != account_id
            || current_manifest.manifest_id != commitment.target_manifest_id
            || current_manifest.id_body.generation != commitment.target_manifest_generation
            || current_manifest.id_body.governance_heads != commitment.target_governance_heads
        {
            return Err(RoomAccountAuthorityError::CommitmentTargetMismatch);
        }

        let mut historical_by_id = BTreeMap::new();
        for manifest in &historical_manifests {
            if manifest.manifest_id == current_manifest.manifest_id {
                return Err(RoomAccountAuthorityError::DuplicateHistoricalManifest);
            }
            if let Some(previous) = historical_by_id.insert(manifest.manifest_id, manifest) {
                return Err(if previous == manifest {
                    RoomAccountAuthorityError::DuplicateHistoricalManifest
                } else {
                    RoomAccountAuthorityError::ConflictingHistoricalManifest
                });
            }
        }

        let mut manifests = ManifestCatalog::new();
        manifests
            .seed_from_complete_governance(&current_manifest, &governance_envelopes, &governance)
            .map_err(|_| RoomAccountAuthorityError::InvalidCurrentManifest)?;
        let anchor = manifests
            .trusted_manifest_anchor(current_manifest.manifest_id)
            .map_err(|_| RoomAccountAuthorityError::InvalidCurrentManifest)?;
        manifests
            .validate_and_insert_from_trusted_anchor_batch(&historical_manifests, &anchor)
            .map_err(|_| RoomAccountAuthorityError::InvalidHistoricalManifest)?;

        let removals = removals_of(&governance_envelopes, &governance);
        Ok(Self {
            room_id,
            account_id,
            commitment,
            governance_envelopes,
            governance,
            manifests,
            current_manifest,
            historical_manifests,
            removals,
        })
    }

    /// ADR 0062: when the account removed `device_id` at `device_generation`, if it did -- the
    /// earliest `revoked_at_ms` of its accepted removals, 0 for one that names no instant.
    #[must_use]
    pub fn device_removed_at(&self, device_id: DeviceId, device_generation: u32) -> Option<u64> {
        self.removals.get(&(device_id, device_generation)).copied()
    }

    /// ADR 0062: every device generation the account removed, with the instant it did.
    pub fn removed_devices(&self) -> impl Iterator<Item = ((DeviceId, u32), u64)> + '_ {
        self.removals.iter().map(|(device, at)| (*device, *at))
    }

    #[must_use]
    pub const fn room_id(&self) -> RoomId {
        self.room_id
    }

    #[must_use]
    pub const fn account_id(&self) -> AccountId {
        self.account_id
    }

    #[must_use]
    pub fn commitment(&self) -> &ManifestAuthorityCommitment {
        &self.commitment
    }

    #[must_use]
    pub fn governance_envelopes(&self) -> &[GovernanceEnvelope] {
        &self.governance_envelopes
    }

    #[must_use]
    pub fn governance(&self) -> &CompleteGovernance {
        &self.governance
    }

    #[must_use]
    pub fn manifests(&self) -> &ManifestCatalog {
        &self.manifests
    }

    #[must_use]
    pub fn current_manifest(&self) -> &DeviceManifest {
        &self.current_manifest
    }

    #[must_use]
    pub fn historical_manifests(&self) -> &[DeviceManifest] {
        &self.historical_manifests
    }
}

/// Every device generation an accepted `REVOKE_WITH_LANES` of `governance` removes, at the
/// earliest instant one names.
fn removals_of(
    envelopes: &[GovernanceEnvelope],
    governance: &CompleteGovernance,
) -> BTreeMap<(DeviceId, u32), u64> {
    let accepted: std::collections::BTreeSet<_> = governance
        .reduction()
        .accepted
        .iter()
        .map(|node| node.governance_op_id)
        .collect();
    let mut removals = BTreeMap::new();
    for envelope in envelopes {
        let unsigned = &envelope.unsigned;
        if unsigned.id_body.action_kind != GovernanceActionKind::REVOKE_WITH_LANES
            || !accepted.contains(&unsigned.governance_op_id)
        {
            continue;
        }
        let Ok(payload) = decode_canonical_body::<DeviceRevokedWithLanesPayload>(
            unsigned.id_body.action_payload.as_slice(),
        ) else {
            continue;
        };
        removals
            .entry((payload.device_id, payload.device_generation))
            .and_modify(|at: &mut u64| *at = (*at).min(payload.revoked_at_ms()))
            .or_insert(payload.revoked_at_ms());
    }
    removals
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RoomAccountAuthorityError {
    #[error("room account authority has an invalid room or account scope")]
    InvalidScope,
    #[error("room account authority account does not match its commitment")]
    AccountMismatch,
    #[error("room account authority commitment does not match its envelopes")]
    InvalidCommitment,
    #[error("room account authority governance is invalid or incomplete")]
    InvalidGovernance,
    #[error("room account authority governance contains rejected closure evidence")]
    RejectedGovernance,
    #[error("room account authority commitment target differs from derived governance")]
    CommitmentTargetMismatch,
    #[error("room account authority current manifest is invalid")]
    InvalidCurrentManifest,
    #[error("room account authority repeats a historical manifest")]
    DuplicateHistoricalManifest,
    #[error("room account authority has conflicting historical manifests")]
    ConflictingHistoricalManifest,
    #[error("room account authority historical manifests exceed limit: {actual} > {limit}")]
    HistoricalManifestLimitExceeded { actual: usize, limit: usize },
    #[error("room account authority historical manifest is invalid")]
    InvalidHistoricalManifest,
}

fn is_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}
