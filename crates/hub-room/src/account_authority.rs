use std::collections::BTreeMap;

use hub_core::{
    codec::decode_canonical_body,
    governance::{DeviceRevokedWithLanesPayload, GovernanceActionKind, GovernanceEnvelope},
    ids::{AccountId, DeviceId, RoomId},
    manifest::DeviceManifest,
    manifest_authority::ManifestAuthorityCommitment,
};
use hub_viewbase::{
    CompleteGovernance, MAX_TRUSTED_MANIFESTS, ManifestCatalog, refused_activations,
    same_governance_operation, validate_complete_governance,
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

    /// #210: whether this authority holds every governance operation `held` holds, for the same
    /// room and account. Both reduce with nothing rejected, so this one keeps every removal
    /// `held` has, at no later instant: judging by it in place of `held` accepts nothing `held`
    /// refuses for a removal.
    #[must_use]
    pub fn extends(&self, held: &Self) -> bool {
        (self.room_id, self.account_id) == (held.room_id, held.account_id)
            && held.governance_envelopes.iter().all(|envelope| {
                self.governance_envelopes
                    .binary_search_by_key(&envelope.unsigned.governance_op_id, |own| {
                        own.unsigned.governance_op_id
                    })
                    .is_ok_and(|at| {
                        self.governance_envelopes
                            .get(at)
                            .is_some_and(|own| same_governance_operation(own, envelope))
                    })
            })
    }

    /// #210: this authority extended by `newer`, another accepted authority of the same room and
    /// account -- what a member holding this one adopts once a peer relays the account's
    /// current authority. The result rests on the union of both governance closures, so it
    /// keeps every root-signed operation this one holds: a relayed authority older than this
    /// one, or missing a removal it holds, changes nothing, and every manifest an operation
    /// verified under here still verifies after it. Only root-signed governance of the same
    /// account is ever added; a closure of another account, or a union that does not reduce
    /// cleanly, is refused.
    pub fn extended_by(&self, newer: &Self) -> Result<Self, RoomAccountAuthorityError> {
        if (newer.room_id, newer.account_id) != (self.room_id, self.account_id) {
            return Err(RoomAccountAuthorityError::AccountMismatch);
        }
        let mut union = BTreeMap::new();
        for envelope in self
            .governance_envelopes
            .iter()
            .chain(&newer.governance_envelopes)
        {
            match union.entry(envelope.unsigned.governance_op_id) {
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(envelope.clone());
                }
                // Finding #5: a re-signed copy (same body, same signer; both verified when
                // their authorities were accepted) is the same operation, and the held copy stays.
                std::collections::btree_map::Entry::Occupied(entry)
                    if !same_governance_operation(entry.get(), envelope) =>
                {
                    return Err(RoomAccountAuthorityError::InvalidGovernance);
                }
                std::collections::btree_map::Entry::Occupied(_) => {}
            }
        }
        let mut envelopes: Vec<GovernanceEnvelope> = union.into_values().collect();
        let mut governance = validate_complete_governance(self.account_id, &envelopes)
            .map_err(|_| RoomAccountAuthorityError::InvalidGovernance)?;
        // Finding #4: an activation one side held that the union refuses (a removal or a
        // duplicate that side lacked) is dropped; nothing else may be refused.
        let refused = refused_activations(&governance, &envelopes)
            .ok_or(RoomAccountAuthorityError::RejectedGovernance)?;
        if !refused.is_empty() {
            envelopes.retain(|envelope| !refused.contains(&envelope.unsigned.governance_op_id));
            governance = validate_complete_governance(self.account_id, &envelopes)
                .map_err(|_| RoomAccountAuthorityError::InvalidGovernance)?;
        }
        let current = governance
            .authority_snapshot()
            .map_err(|_| RoomAccountAuthorityError::InvalidGovernance)?
            .manifest()
            .clone();
        let commitment =
            ManifestAuthorityCommitment::from_manifest_and_envelopes(&current, &envelopes)
                .map_err(|_| RoomAccountAuthorityError::InvalidCommitment)?;
        // Every manifest either side verifies under, then the ones the union's history shows.
        let mut historical = Vec::new();
        let mut seen = std::collections::BTreeSet::from([current.manifest_id]);
        for manifest in [self, newer]
            .into_iter()
            .flat_map(|side| {
                std::iter::once(&side.current_manifest).chain(&side.historical_manifests)
            })
            .filter(|manifest| !rests_on_refused(manifest, &refused))
            .cloned()
            .chain(hub_viewbase::historical_manifests(&governance, &envelopes))
        {
            if seen.insert(manifest.manifest_id) {
                historical.push(manifest);
            }
        }
        historical.truncate(MAX_TRUSTED_MANIFESTS - 1);
        let extended = Self::new(
            self.room_id,
            self.account_id,
            commitment,
            envelopes,
            historical,
        )?;
        // Never a downgrade: every removal held stays, at no later instant.
        let keeps_removals = self.removals.iter().all(|(device, at)| {
            extended
                .removals
                .get(device)
                .is_some_and(|extended_at| extended_at <= at)
        });
        // A held manifest that rests on a refused activation no longer verifies anything.
        let keeps_manifests = std::iter::once(&self.current_manifest)
            .chain(&self.historical_manifests)
            .filter(|manifest| !rests_on_refused(manifest, &refused))
            .all(|manifest| extended.manifests.manifest(manifest.manifest_id).is_some());
        if !keeps_removals || !keeps_manifests {
            return Err(RoomAccountAuthorityError::NotAnExtension);
        }
        Ok(extended)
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

/// Whether `manifest` names a refused activation among its governance heads.
fn rests_on_refused(
    manifest: &DeviceManifest,
    refused: &std::collections::BTreeSet<hub_core::ids::GovernanceOpId>,
) -> bool {
    manifest
        .id_body
        .governance_heads
        .as_slice()
        .iter()
        .any(|head| refused.contains(head))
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
    /// #210: an extended authority lost a removal or a manifest the held one has.
    #[error("room account authority does not extend the held one")]
    NotAnExtension,
}

fn is_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}
