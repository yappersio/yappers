//! Durable sealed restore staging. Pending credentials never authorize a device.
use crate::{Store, StoreError, StoreResult, schema};
use hub_core::ids::{AccountId, DeviceId, IrohEndpointId};
use hub_crypto::{VaultRecord, VaultRecordKind};
use redb::{ReadableDatabase, ReadableTable, ReadableTableMetadata};
use serde::{Deserialize, Serialize};
mod history;
pub use history::AccountRestoreSnapshot;

const KEY: &[u8] = b"pending";
const INSTALLED_KEY: &[u8] = b"installed";
/// bound: object -- the size of one item; nothing accumulates.
const MAX_JOURNAL_BYTES: usize = 512 * 1024;
#[cfg(test)]
thread_local! { static FAIL_AFTER_JOURNAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
#[cfg(test)]
thread_local! { static FAIL_AFTER_INSTALL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
#[cfg(test)]
thread_local! {
    static FAIL_AFTER_ABANDON_VAULTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FAIL_BEFORE_ABANDON_COMMIT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AccountRestoreJournalPhase {
    Pending,
    FetchingHistory,
    AuthorizingDevice,
    Activating,
    Ready,
    Incomplete,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AccountRestoreJournalReason {
    MailboxUnavailable,
    HistoryNotFound,
    Unsupported,
    InvalidHistory,
    DiscoveryUnavailable,
    ActivationFailed,
    /// The account already has the most active devices; the restore installs nothing.
    DeviceLimit,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountRestoreJournalStatus {
    pub account_id: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub endpoint_id: IrohEndpointId,
    pub attempt_generation: u64,
    pub phase: AccountRestoreJournalPhase,
    pub reason: Option<AccountRestoreJournalReason>,
    pub retry_at_ms: Option<u64>,
    pub retrying: bool,
}

#[derive(Clone)]
pub struct PendingAccountRestore {
    root_vault: VaultRecord,
    device_vault: VaultRecord,
    status: AccountRestoreJournalStatus,
    nonce: [u8; 32],
}
impl PendingAccountRestore {
    pub fn new(
        root_vault: VaultRecord,
        device_vault: VaultRecord,
        account_id: AccountId,
        device_id: DeviceId,
        device_generation: u32,
        endpoint_id: IrohEndpointId,
        nonce: [u8; 32],
    ) -> StoreResult<Self> {
        let value = Self {
            root_vault,
            device_vault,
            nonce,
            status: AccountRestoreJournalStatus {
                account_id,
                device_id,
                device_generation,
                endpoint_id,
                attempt_generation: 1,
                phase: AccountRestoreJournalPhase::Pending,
                reason: None,
                retry_at_ms: None,
                retrying: false,
            },
        };
        value.validate()?;
        Ok(value)
    }
    pub fn root_vault(&self) -> &VaultRecord {
        &self.root_vault
    }
    pub fn device_vault(&self) -> &VaultRecord {
        &self.device_vault
    }
    pub fn status(&self) -> &AccountRestoreJournalStatus {
        &self.status
    }
    pub fn nonce(&self) -> [u8; 32] {
        self.nonce
    }
    fn validate(&self) -> StoreResult<()> {
        if self.root_vault.kind() != VaultRecordKind::Root
            || self.device_vault.kind() != VaultRecordKind::Device
            || self.root_vault.account_id() != self.status.account_id
            || self.device_vault.account_id() != self.status.account_id
            || self.status.account_id.as_bytes() == &[0; 32]
            || self.status.device_id.as_bytes() == &[0; 32]
            || self.status.endpoint_id.as_bytes() == &[0; 32]
            || self.status.device_generation == 0
            || self.nonce == [0; 32]
            || self.status.attempt_generation == 0
        {
            return Err(StoreError::IdentityInitCorrupt(
                "invalid pending restore selectors",
            ));
        }
        Ok(())
    }
}
#[derive(Serialize, Deserialize)]
struct Journal {
    version: u16,
    root: Vec<u8>,
    device: Vec<u8>,
    status: AccountRestoreJournalStatus,
    nonce: [u8; 32],
}

pub struct VerifiedAccountRestoreHistory {
    snapshot: AccountRestoreSnapshot,
    governance: Vec<hub_core::governance::GovernanceEnvelope>,
    manifest: hub_viewbase::ValidatedManifest,
    card: Option<hub_crypto::CryptographicallyVerifiedHubCard>,
    friend_snapshot: Option<hub_core::friend_recovery::RecoveryReadSnapshot>,
}
impl VerifiedAccountRestoreHistory {
    /// Complete local selection bound to this restore attempt, independent of transport framing.
    pub fn snapshot(&self) -> &AccountRestoreSnapshot {
        &self.snapshot
    }
    /// Complete root-verified operations contributing to the selected manifest.
    pub fn governance(&self) -> &[hub_core::governance::GovernanceEnvelope] {
        &self.governance
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FinalizedAccountRestore {
    pub identity: crate::LocalIdentity,
    pub status: AccountRestoreJournalStatus,
}
/// A local activation capability, distinct from mailbox recovery completion.
///
/// Produced only from installed authority and an exact opened device vault.
/// Deliberately not Clone: the App/native owner transfers it by value once,
/// after joining its restore transport. The owner must still guard its current
/// session, network generation and unlocked state when consuming the witness.
pub struct AccountRestoreActivationWitness {
    owner: std::sync::Arc<()>,
    identity: crate::LocalIdentity,
    status: AccountRestoreJournalStatus,
    nonce: [u8; 32],
    installed: InstalledRestore,
    current_manifest_id: hub_core::ids::ManifestId,
    binding: hub_crypto::OpenedDeviceVaultBinding,
}

#[derive(PartialEq, Eq, Serialize, Deserialize)]
struct InstalledRestore {
    version: u16,
    nonce: [u8; 32],
    authorization: hub_core::ids::GovernanceOpId,
    manifest: hub_core::ids::ManifestId,
}
fn restored_identity(
    store: &Store,
    pending: &PendingAccountRestore,
    installed: &InstalledRestore,
) -> StoreResult<crate::LocalIdentity> {
    if installed.version != 1 || installed.nonce != pending.nonce {
        return Err(StoreError::IdentityInitCorrupt("restored journal binding"));
    }
    let authorization = store
        .governance()
        .get(pending.status.account_id, installed.authorization)
        .map_err(|_| StoreError::IdentityInitCorrupt("restored authorization missing"))?;
    let Some(authorization) = authorization else {
        return checkpointed_restored_identity(store, pending, installed);
    };
    let manifest = store
        .manifests()
        .get_trusted(pending.status.account_id, installed.manifest)
        .map_err(|_| StoreError::IdentityInitCorrupt("restored manifest missing"))?
        .ok_or(StoreError::IdentityInitCorrupt("restored manifest missing"))?;
    let identity = crate::identity_init::marker::LocalIdentity::from_restored_authority(
        &authorization,
        &manifest,
    )?;
    if identity.account_id() != pending.status.account_id
        || identity.device_id() != pending.status.device_id
        || identity.device_generation() != pending.status.device_generation
        || identity.iroh_endpoint_id() != pending.status.endpoint_id
    {
        return Err(StoreError::IdentityInitCorrupt(
            "restored selectors mismatch",
        ));
    }
    Ok(identity)
}

/// SD-2: a governance checkpoint may prune the restore's own authorization below the account's
/// base while the journal still waits for its mailbox step. The identity marker written when the
/// restore installed names that authorization and manifest; it stands for it when it matches the
/// installed row and the journal's selectors, and the marker audit validates it against the
/// checkpoint (`audit_checkpointed_identity`), as it does for every checkpointed identity.
fn checkpointed_restored_identity(
    store: &Store,
    pending: &PendingAccountRestore,
    installed: &InstalledRestore,
) -> StoreResult<crate::LocalIdentity> {
    let missing = StoreError::IdentityInitCorrupt("restored authorization missing");
    let Some(identity) = crate::identity_init::marker::load_at(store.data_dir())? else {
        return Err(missing);
    };
    if identity.kind() != crate::identity_init::marker::LocalIdentityKind::Restored
        || identity.governance_op_id() != installed.authorization
        || identity.manifest_id() != installed.manifest
        || identity.account_id() != pending.status.account_id
        || identity.device_id() != pending.status.device_id
        || identity.device_generation() != pending.status.device_generation
        || identity.iroh_endpoint_id() != pending.status.endpoint_id
    {
        return Err(missing);
    }
    Ok(identity)
}

fn append_restore_activation(
    operations: &mut Vec<hub_core::governance::GovernanceEnvelope>,
    authorization: &hub_core::governance::GovernanceEnvelope,
    history: &hub_core::manifest_authority::ManifestAuthorityCommitment,
    activation: &hub_core::governance::GovernanceEnvelope,
) -> StoreResult<()> {
    use hub_core::governance::{DeviceActivatedPayload, DeviceAuthorizedPayload, GovernanceRefs};
    if authorization.unsigned.id_body.action_schema_version != 2 {
        return Err(StoreError::IdentityInitCorrupt(
            "restore activation requires pending authorization",
        ));
    }
    let authorized: DeviceAuthorizedPayload = hub_core::codec::decode_canonical_body(
        authorization.unsigned.id_body.action_payload.as_slice(),
    )
    .map_err(|_| StoreError::IdentityInitCorrupt("restore authorization shape"))?;
    let activated: DeviceActivatedPayload = hub_core::codec::decode_canonical_body(
        activation.unsigned.id_body.action_payload.as_slice(),
    )
    .map_err(|_| StoreError::IdentityInitCorrupt("restore activation shape"))?;
    let expected_hash =
        hub_core::governance::derive_device_restore_install_hash(authorization, history)
            .map_err(|_| StoreError::IdentityInitCorrupt("restore installation commitment"))?;
    if !matches!(
        activation.signer,
        hub_core::governance::GovernanceSigner::Device { .. }
    ) || !activation
        .unsigned
        .id_body
        .is_known_action(hub_core::wire::GovernanceActionKind::DEVICE_ACTIVATED)
        || activation.unsigned.id_body.account_id != authorization.unsigned.id_body.account_id
        || activated.account_id != authorization.unsigned.id_body.account_id
        || activated.device_id != authorized.device_id
        || activated.device_generation != authorized.device_generation
        || activated.authorization_op_id != authorization.unsigned.governance_op_id
        || activated.bootstrap_hash != expected_hash
        || activation.unsigned.id_body.parents
            != GovernanceRefs::new(vec![authorization.unsigned.governance_op_id])
                .map_err(|_| StoreError::IdentityInitConflict)?
        || activation.unsigned.id_body.logical_height
            != authorization
                .unsigned
                .id_body
                .logical_height
                .checked_add(1)
                .ok_or(StoreError::IdentityInitConflict)?
    {
        return Err(StoreError::IdentityInitCorrupt(
            "restore activation binding mismatch",
        ));
    }
    operations.push(activation.clone());
    Ok(())
}

/// The earlier manifests of the account whose verified history is `complete`, derived from
/// that history and trusted under its current manifest, already in `catalog`. Records the
/// account signed under an earlier device roster (a profile, a backup's account records)
/// verify against these on a device that never held them. A manifest that does not validate
/// is left out; it never blocks the restore. Mirrors `install_peer_history` in hub-app's
/// `device_catalog.rs`.
fn derived_manifest_history(
    catalog: &mut hub_viewbase::ManifestCatalog,
    complete: &hub_viewbase::CompleteGovernance,
    operations: &[hub_core::governance::GovernanceEnvelope],
    current: hub_core::ids::ManifestId,
) -> Vec<hub_viewbase::ValidatedManifest> {
    let Ok(anchor) = catalog.trusted_manifest_anchor(current) else {
        return Vec::new();
    };
    hub_viewbase::historical_manifests(complete, operations)
        .iter()
        .filter_map(|manifest| {
            catalog
                .validate_and_insert_from_trusted_anchor_token(manifest, &anchor)
                .ok()?;
            catalog.validated_manifest(manifest.manifest_id)
        })
        .collect()
}

/// [`derived_manifest_history`] of the account whose history is `operations` (any order,
/// repeats allowed) then `child`; nothing when that history is not complete.
fn derived_manifest_history_of(
    account: hub_core::ids::AccountId,
    operations: impl IntoIterator<Item = hub_core::governance::GovernanceEnvelope>,
    child: &hub_core::governance::GovernanceEnvelope,
) -> Vec<hub_viewbase::ValidatedManifest> {
    let union: std::collections::BTreeMap<_, _> = operations
        .into_iter()
        .map(|op| (op.unsigned.governance_op_id, op))
        .collect();
    let mut operations: Vec<_> = union.into_values().collect();
    operations.push(child.clone());
    let Ok(complete) = hub_viewbase::validate_complete_governance(account, &operations) else {
        return Vec::new();
    };
    let Ok(authority) = complete.authority_snapshot() else {
        return Vec::new();
    };
    let manifest = authority.manifest().clone();
    let mut catalog = hub_viewbase::ManifestCatalog::new();
    if catalog.validate_and_insert(&manifest, &operations).is_err() {
        return Vec::new();
    }
    derived_manifest_history(&mut catalog, &complete, &operations, manifest.manifest_id)
}

/// Trusts each derived earlier manifest in `write`. One the store refuses (a quota, a
/// collision) is left out: preparing reads only, so the restore goes on without it.
fn install_derived_manifests_in_write(
    write: &redb::WriteTransaction,
    earlier: &[hub_viewbase::ValidatedManifest],
) -> StoreResult<()> {
    for validated in earlier {
        let Ok(prepared) = crate::manifest::prepare_trusted_in_write(write, validated) else {
            continue;
        };
        crate::manifest::apply_prepared_trusted_in_write(write, &prepared)
            .map_err(|_| StoreError::IdentityInitCorrupt("restored earlier manifest commit"))?;
    }
    Ok(())
}

impl Store {
    /// Establishes local usability without claiming a successful remote exchange.
    /// The durable journal remains Activating/Incomplete, never Ready.
    pub fn prepare_account_restore_activation(
        &self,
        expected_generation: u64,
        binding: &hub_crypto::OpenedDeviceVaultBinding,
    ) -> StoreResult<AccountRestoreActivationWitness> {
        let _guard = self
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.revalidate_account_restore_activation(expected_generation, binding)
    }

    /// Consumes a non-Clone witness after the caller's restore transport has joined.
    /// Rechecks durable state and current authority; an earlier successful prepare
    /// cannot bypass a later journal change, revocation or credential replacement.
    /// This is a point-in-time handoff, never a substitute for the normal account
    /// network startup's fresh current-device authority checks.
    pub fn consume_account_restore_activation(
        &self,
        witness: AccountRestoreActivationWitness,
        binding: &hub_crypto::OpenedDeviceVaultBinding,
    ) -> StoreResult<FinalizedAccountRestore> {
        let _guard = self
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let current =
            self.revalidate_account_restore_activation(witness.status.attempt_generation, binding)?;
        if !std::sync::Arc::ptr_eq(&current.owner, &witness.owner)
            || current.identity != witness.identity
            || current.status != witness.status
            || current.nonce != witness.nonce
            || current.installed != witness.installed
            || current.current_manifest_id != witness.current_manifest_id
            || current.binding != witness.binding
        {
            return Err(StoreError::IdentityInitConflict);
        }
        Ok(FinalizedAccountRestore {
            identity: current.identity,
            status: current.status,
        })
    }

    fn revalidate_account_restore_activation(
        &self,
        expected_generation: u64,
        binding: &hub_crypto::OpenedDeviceVaultBinding,
    ) -> StoreResult<AccountRestoreActivationWitness> {
        // The single redb writer fences governance.merge_closure as well as
        // journal writes. No durable write or claim is made: this transaction
        // drops uncommitted after validating a coherent committed generation.
        let write = self.database().begin_write()?;
        let table = write.open_table(schema::PENDING_ACCOUNT_RESTORE)?;
        let pending = table
            .get(KEY)?
            .map(|row| decode(row.value()))
            .transpose()?
            .ok_or(StoreError::IdentityInitConflict)?;
        if pending.status.attempt_generation != expected_generation
            || !matches!(
                pending.status.phase,
                AccountRestoreJournalPhase::Activating | AccountRestoreJournalPhase::Incomplete
            )
        {
            return Err(StoreError::IdentityInitConflict);
        }
        let installed = table
            .get(INSTALLED_KEY)?
            .map(|row| {
                postcard::from_bytes::<InstalledRestore>(row.value())
                    .map_err(|_| StoreError::IdentityInitCorrupt("activation installed decode"))
            })
            .transpose()?
            .ok_or(StoreError::IdentityInitConflict)?;
        let identity = restored_identity(self, &pending, &installed)?;
        if self.local_identity()? != Some(identity) {
            return Err(StoreError::IdentityInitConflict);
        }

        // This snapshot is the current complete closure, not the historical
        // manifest saved in the immutable identity/installed marker.
        let governance = crate::governance::snapshot_in_write(&write, identity.account_id())
            .map_err(|_| StoreError::IdentityInitCorrupt("activation current history"))?;
        let complete = hub_viewbase::validate_complete_governance(
            identity.account_id(),
            &governance.operations,
        )
        .map_err(|_| StoreError::IdentityInitCorrupt("activation complete authority"))?;
        if complete.reduction().governance_heads != governance.frontier {
            return Err(StoreError::IdentityInitConflict);
        }
        let authority = complete
            .authority_snapshot()
            .map_err(|_| StoreError::IdentityInitCorrupt("activation current authority"))?;
        let manifest = authority.manifest();
        if !manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|device| {
                device.device_id == identity.device_id()
                    && device.device_generation == identity.device_generation()
                    && device.iroh_endpoint_id == identity.iroh_endpoint_id()
                    && device.signing_public_key == binding.signing_public_key()
                    && device.encryption_public_key == binding.encryption_public_key()
            })
        {
            return Err(StoreError::IdentityInitConflict);
        }

        // The current record load under vault_guard is the validation point:
        // the database writer still fences every governance/journal change.
        // Throttle/revision metadata is not provenance. A later revoke/reseal
        // can invalidate usability, so callers must retain ordinary startup
        // current-device authority and unlocked-owner checks; this witness
        // does not pin authority for the lifetime of the normal network.
        let vault = self.vault().load(crate::VaultKey::new(
            identity.account_id(),
            VaultRecordKind::Device,
        ))?;
        if !binding.matches_record(pending.device_vault())
            || !binding.matches_record(vault.record())
            || binding.device_id() != identity.device_id()
            || binding.generation() != identity.device_generation()
            || binding.endpoint_id() != identity.iroh_endpoint_id()
        {
            return Err(StoreError::IdentityInitConflict);
        }
        Ok(AccountRestoreActivationWitness {
            owner: std::sync::Arc::clone(&self.restore_activation_owner),
            identity,
            status: pending.status,
            nonce: pending.nonce,
            installed,
            current_manifest_id: manifest.manifest_id,
            binding: binding.clone(),
        })
    }

    /// Existing complete authority needs no further AUTHORIZE to retry route
    /// publication. Accept only an exact already-adopted historical subset.
    pub fn refresh_initialized_account_recovery_route(
        &self,
        history: &VerifiedAccountRestoreHistory,
        binding: &hub_crypto::OpenedDeviceVaultBinding,
    ) -> StoreResult<()> {
        let _guard = self
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let identity = self
            .local_identity()?
            .ok_or(StoreError::IdentityInitConflict)?;
        let account = identity.account_id();
        let vault = self
            .vault()
            .load(crate::VaultKey::new(account, VaultRecordKind::Device))?;
        if history.snapshot.account_id != account
            || history.snapshot.claimant_endpoint_id != identity.iroh_endpoint_id()
            || !binding.matches_record(vault.record())
            || binding.device_id() != identity.device_id()
            || binding.generation() != identity.device_generation()
            || binding.endpoint_id() != identity.iroh_endpoint_id()
        {
            return Err(StoreError::IdentityInitConflict);
        }
        let mut write = self.database().begin_write()?;
        write.set_durability(redb::Durability::Immediate)?;
        let local = crate::governance::snapshot_in_write(&write, account)
            .map_err(|_| StoreError::IdentityInitCorrupt("recovery route local history"))?;
        let indexed: std::collections::BTreeMap<_, _> = local
            .operations
            .iter()
            .map(|op| (op.unsigned.governance_op_id, op))
            .collect();
        if history.governance.iter().any(|op| {
            indexed
                .get(&op.unsigned.governance_op_id)
                .is_none_or(|stored| **stored != *op)
        }) {
            return Err(StoreError::IdentityInitConflict);
        }
        let complete = hub_viewbase::validate_complete_governance(account, &local.operations)
            .map_err(|_| StoreError::IdentityInitCorrupt("recovery route complete authority"))?;
        let authority = complete
            .authority_snapshot()
            .map_err(|_| StoreError::IdentityInitCorrupt("recovery route current authority"))?;
        let manifest = authority.manifest();
        if !(manifest == &history.snapshot.manifest
            || manifest.id_body.generation > history.snapshot.manifest.id_body.generation)
            || !manifest
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .any(|device| {
                    device.device_id == identity.device_id()
                        && device.device_generation == identity.device_generation()
                        && device.iroh_endpoint_id == identity.iroh_endpoint_id()
                        && device.signing_public_key == binding.signing_public_key()
                        && device.encryption_public_key == binding.encryption_public_key()
                })
        {
            return Err(StoreError::IdentityInitConflict);
        }
        if let Some(card) = &history.card {
            crate::hub_card::local_route::seed_recovery_route_floor_in_write(
                &write,
                &history.manifest,
                card,
            )
            .map_err(|_| StoreError::IdentityInitCorrupt("recovery route floor"))?;
        }
        write.commit()?;
        Ok(())
    }

    /// The account owner proves knowledge of its root before any friend-held
    /// record is looked up. Friendship alone grants no read capability.
    pub fn prepare_peer_account_restore_history(
        &self,
        local_account: AccountId,
        request: &hub_core::friend_recovery::RecoveryReadRequest,
        authenticated_claimant: IrohEndpointId,
        service_endpoint: IrohEndpointId,
    ) -> StoreResult<Option<VerifiedAccountRestoreHistory>> {
        let now = hub_core::time::unix_now_ms_saturating();
        hub_crypto::verify_friend_recovery_read(
            request,
            authenticated_claimant,
            service_endpoint,
            now,
        )
        .map_err(|_| StoreError::IdentityInitCorrupt("friend recovery root proof"))?;
        let keep = hub_core::friend_recovery::RECOVERY_REQUEST_WINDOW_MS
            + hub_core::limits::ALLOWED_CLOCK_SKEW_MS * 2;
        if !hub_crypto::replay::consume_signed_request(
            request.unsigned.account_id,
            *request.root_signature.as_bytes(),
            now,
            keep,
        ) {
            return Err(StoreError::IdentityInitConflict);
        }
        let account = request.unsigned.account_id;
        if account == local_account || request.unsigned.after.is_some() {
            return Err(StoreError::IdentityInitConflict);
        }
        let Some(peer) = self
            .peer_governance()
            .snapshot(local_account, account)
            .map_err(|_| StoreError::IdentityInitCorrupt("friend recovery peer closure"))?
        else {
            return Ok(None);
        };
        let Some(current) = self
            .hub_cards()
            .current(account)
            .map_err(|_| StoreError::IdentityInitCorrupt("friend recovery current card"))?
        else {
            return Ok(None);
        };
        let Some(card) = current.cards().first() else {
            return Ok(None);
        };
        let commitment =
            hub_core::manifest_authority::ManifestAuthorityCommitment::from_manifest_and_envelopes(
                current.manifest(),
                &peer.operations,
            )
            .map_err(|_| StoreError::IdentityInitCorrupt("friend recovery closure commitment"))?;
        if request
            .unsigned
            .expected
            .as_ref()
            .is_some_and(|expected| *expected != commitment)
        {
            return Ok(None);
        }
        let snapshot = hub_core::friend_recovery::RecoveryReadSnapshot {
            version: hub_core::wire::WireVersion::new(),
            request_id: request.unsigned.request_id,
            account_id: account,
            service_endpoint_id: service_endpoint,
            claimant_endpoint_id: authenticated_claimant,
            nonce: request.unsigned.nonce,
            commitment,
            manifest: current.manifest().clone(),
            card: card.clone(),
            routes: hub_core::friend_recovery::RecoveryRoutes::new(
                current.device_routes().to_vec(),
            )
            .map_err(|_| StoreError::IdentityInitCorrupt("friend recovery route bound"))?,
            ext: Default::default(),
        };
        self.prepare_account_restore_history(&snapshot, &peer.operations)
            .map(Some)
    }

    /// Repairs an older word import that already installed its own root. The
    /// immutable local identity remains its historical credential proof; the
    /// current authority becomes a real child of both authenticated histories.
    pub fn repair_initialized_account_recovery(
        &self,
        history: &VerifiedAccountRestoreHistory,
        authorization: &hub_core::governance::GovernanceEnvelope,
        binding: &hub_crypto::OpenedDeviceVaultBinding,
        _now_ms: u64,
    ) -> StoreResult<hub_core::manifest::DeviceManifest> {
        let _guard = self
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let identity = self
            .local_identity()?
            .ok_or(StoreError::IdentityInitConflict)?;
        let account = identity.account_id();
        let vault = self
            .vault()
            .load(crate::VaultKey::new(account, VaultRecordKind::Device))?;
        if history.snapshot.account_id != account
            || history.snapshot.claimant_endpoint_id != identity.iroh_endpoint_id()
            || !binding.matches_record(vault.record())
            || binding.device_id() != identity.device_id()
            || binding.generation() != identity.device_generation()
            || binding.endpoint_id() != identity.iroh_endpoint_id()
        {
            return Err(StoreError::IdentityInitConflict);
        }
        let payload = hub_core::codec::decode_canonical_body::<
            hub_core::governance::DeviceAuthorizedPayload,
        >(authorization.unsigned.id_body.action_payload.as_slice())
        .map_err(|_| StoreError::IdentityInitCorrupt("root reconciliation authorization shape"))?;
        if authorization.unsigned.id_body.account_id != account
            || authorization.unsigned.id_body.action_kind
                != hub_core::wire::GovernanceActionKind::AUTHORIZE
            || payload.device_id != identity.device_id()
            || payload.device_generation != identity.device_generation()
            || payload.iroh_endpoint_id != identity.iroh_endpoint_id()
            || payload.signing_public_key != binding.signing_public_key()
            || payload.encryption_public_key != binding.encryption_public_key()
        {
            return Err(StoreError::IdentityInitCorrupt(
                "root reconciliation credential mismatch",
            ));
        }
        // The earlier manifests are derived from a read snapshot, outside the write lock; they
        // are kept only if the write sees the same local history.
        let read_local = {
            let read = self.database().begin_read()?;
            crate::governance::snapshot_in_read(&read, account).ok()
        };
        let read_ids: Option<Vec<_>> = read_local.as_ref().map(|local| {
            local
                .operations
                .iter()
                .map(|op| op.unsigned.governance_op_id)
                .collect()
        });
        let derived = read_local.map_or_else(Vec::new, |local| {
            derived_manifest_history_of(
                account,
                local
                    .operations
                    .into_iter()
                    .chain(history.governance.iter().cloned()),
                authorization,
            )
        });
        let write = crate::durable_write(&self.database())?;
        let local = crate::governance::snapshot_in_write(&write, account)
            .map_err(|_| StoreError::IdentityInitCorrupt("root reconciliation local history"))?;
        let unchanged = read_ids.is_some_and(|ids| {
            ids.iter().copied().eq(local
                .operations
                .iter()
                .map(|op| op.unsigned.governance_op_id))
        });
        let earlier = if unchanged { derived } else { Vec::new() };
        let mut union = std::collections::BTreeMap::new();
        for op in local.operations.iter().chain(history.governance.iter()) {
            if let Some(old) = union.insert(op.unsigned.governance_op_id, op.clone())
                && old != *op
            {
                return Err(StoreError::IdentityInitCorrupt(
                    "root reconciliation history collision",
                ));
            }
        }
        let mut operations: Vec<_> = union.into_values().collect();
        let before = hub_viewbase::validate_complete_governance(account, &operations)
            .map_err(|_| StoreError::IdentityInitCorrupt("root reconciliation incomplete union"))?;
        let before_authority = before
            .authority_snapshot()
            .map_err(|_| StoreError::IdentityInitCorrupt("root reconciliation union authority"))?;
        if !before_authority
            .manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|device| {
                device.device_id == identity.device_id()
                    && device.device_generation == identity.device_generation()
                    && device.iroh_endpoint_id == identity.iroh_endpoint_id()
                    && device.signing_public_key == binding.signing_public_key()
                    && device.encryption_public_key == binding.encryption_public_key()
            })
        {
            return Err(StoreError::IdentityInitCorrupt(
                "root reconciliation cannot resurrect or replace current device authority",
            ));
        }
        let heads =
            hub_core::governance::GovernanceRefs::new(before.reduction().governance_heads.clone())
                .map_err(|_| {
                    StoreError::IdentityInitCorrupt("root reconciliation union frontier")
                })?;
        let height = operations
            .iter()
            .map(|op| op.unsigned.id_body.logical_height)
            .max()
            .ok_or(StoreError::IdentityInitConflict)?
            .checked_add(1)
            .ok_or(StoreError::IdentityInitConflict)?;
        if authorization.unsigned.id_body.parents != heads
            || authorization.unsigned.id_body.logical_height != height
        {
            return Err(StoreError::IdentityInitCorrupt(
                "root reconciliation is not exact union descendant",
            ));
        }
        operations.push(authorization.clone());
        let complete = hub_viewbase::validate_complete_governance(account, &operations)
            .map_err(|_| StoreError::IdentityInitCorrupt("root reconciliation child history"))?;
        if !complete
            .reduction()
            .accepted
            .iter()
            .any(|op| op.governance_op_id == authorization.unsigned.governance_op_id)
        {
            return Err(StoreError::IdentityInitCorrupt(
                "root reconciliation child ineffective",
            ));
        }
        let manifest = complete
            .authority_snapshot()
            .map_err(|_| StoreError::IdentityInitCorrupt("root reconciliation child authority"))?
            .manifest()
            .clone();
        let mut catalog = hub_viewbase::ManifestCatalog::new();
        catalog
            .validate_and_insert(&manifest, &operations)
            .map_err(|_| StoreError::IdentityInitCorrupt("root reconciliation manifest proof"))?;
        let trusted = catalog
            .validated_manifest(manifest.manifest_id)
            .ok_or(StoreError::IdentityInitConflict)?;
        crate::governance::merge_closure_in_write(
            &write,
            &operations,
            manifest.id_body.governance_heads.as_slice(),
        )
        .map_err(|_| StoreError::IdentityInitCorrupt("root reconciliation closure commit"))?;
        for validated in [&history.manifest, &trusted] {
            let prepared =
                crate::manifest::prepare_trusted_in_write(&write, validated).map_err(|_| {
                    StoreError::IdentityInitCorrupt("root reconciliation manifest prepare")
                })?;
            crate::manifest::apply_prepared_trusted_in_write(&write, &prepared).map_err(|_| {
                StoreError::IdentityInitCorrupt("root reconciliation manifest commit")
            })?;
        }
        install_derived_manifests_in_write(&write, &earlier)?;
        if let Some(card) = &history.card {
            crate::hub_card::local_route::seed_recovery_route_floor_in_write(
                &write,
                &history.manifest,
                card,
            )
            .map_err(|_| StoreError::IdentityInitCorrupt("root reconciliation route floor"))?;
        }
        write.commit()?;
        Ok(manifest)
    }

    pub fn prepare_account_restore_history(
        &self,
        snapshot: &hub_core::friend_recovery::RecoveryReadSnapshot,
        governance: &[hub_core::governance::GovernanceEnvelope],
    ) -> StoreResult<VerifiedAccountRestoreHistory> {
        history::require_friend_snapshot(snapshot)?;
        if hub_core::manifest_authority::ManifestAuthorityCommitment::from_manifest_and_envelopes(
            &snapshot.manifest,
            governance,
        )
        .map_err(|_| StoreError::IdentityInitCorrupt("restore closure commitment"))?
            != snapshot.commitment
        {
            return Err(StoreError::IdentityInitCorrupt(
                "restore closure commitment",
            ));
        }
        let complete = hub_viewbase::validate_complete_governance(snapshot.account_id, governance)
            .map_err(|_| StoreError::IdentityInitCorrupt("restore closure incomplete"))?;
        let authority = complete
            .authority_snapshot()
            .map_err(|_| StoreError::IdentityInitCorrupt("restore authority"))?;
        if authority.manifest() != &snapshot.manifest {
            return Err(StoreError::IdentityInitCorrupt("restore manifest mismatch"));
        }
        let card = hub_crypto::verify_hub_card(&snapshot.card, &authority)
            .map_err(|_| StoreError::IdentityInitCorrupt("restore card signature"))?;
        let mut selectors = std::collections::BTreeSet::new();
        for route in snapshot.routes.as_slice() {
            let signer = snapshot
                .manifest
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .find(|device| {
                    device.device_id == route.unsigned.device_id
                        && device.device_generation == route.unsigned.device_generation
                })
                .ok_or(StoreError::IdentityInitCorrupt("restore route signer"))?;
            if route.unsigned.account_id != snapshot.account_id
                || !selectors.insert((signer.device_id, signer.device_generation))
            {
                return Err(StoreError::IdentityInitCorrupt("restore route selector"));
            }
            hub_crypto::verify_device_route_signature(signer.signing_public_key, route)
                .map_err(|_| StoreError::IdentityInitCorrupt("restore route signature"))?;
        }
        let mut catalog = hub_viewbase::ManifestCatalog::new();
        catalog
            .validate_and_insert(&snapshot.manifest, governance)
            .map_err(|_| StoreError::IdentityInitCorrupt("restore manifest proof"))?;
        let manifest = catalog
            .validated_manifest(snapshot.manifest.manifest_id)
            .ok_or(StoreError::IdentityInitCorrupt("restore manifest proof"))?;
        Ok(VerifiedAccountRestoreHistory {
            snapshot: AccountRestoreSnapshot {
                account_id: snapshot.account_id,
                claimant_endpoint_id: snapshot.claimant_endpoint_id,
                nonce: snapshot.nonce,
                manifest: snapshot.manifest.clone(),
                commitment: snapshot.commitment.clone(),
            },
            governance: governance.to_vec(),
            manifest,
            card: Some(card),
            friend_snapshot: Some(snapshot.clone()),
        })
    }

    /// Fresh word restoration requires a schema-2 pending authorization and its exact signed
    /// device activation. Both commit atomically with the durable opened-vault binding; there
    /// is no authorization-only installation path.
    pub fn finalize_account_restore(
        &self,
        expected_generation: u64,
        history: &VerifiedAccountRestoreHistory,
        authorization: &hub_core::governance::GovernanceEnvelope,
        activation: &hub_core::governance::GovernanceEnvelope,
        device_binding: &hub_crypto::OpenedDeviceVaultBinding,
        _now_ms: u64,
    ) -> StoreResult<FinalizedAccountRestore> {
        let _guard = self
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Incomplete is a retryable activation state even after installation.
        // Its journal must never authorize a second install over the marker;
        // later verified history uses the explicit union-repair path instead.
        let installed = self.database().begin_read()?;
        if installed
            .open_table(schema::PENDING_ACCOUNT_RESTORE)?
            .get(INSTALLED_KEY)?
            .is_some()
        {
            return Err(StoreError::IdentityInitConflict);
        }
        drop(installed);
        let mut pending = self
            .pending_restore_material()?
            .ok_or(StoreError::IdentityInitConflict)?;
        if pending.status.attempt_generation != expected_generation
            || pending.status.account_id != history.snapshot.account_id
            || history.snapshot.claimant_endpoint_id != pending.status.endpoint_id
            || history.snapshot.nonce != pending.nonce
            || matches!(
                pending.status.phase,
                AccountRestoreJournalPhase::Activating | AccountRestoreJournalPhase::Ready
            )
        {
            return Err(StoreError::IdentityInitConflict);
        }
        let account = pending.status.account_id;
        if !device_binding.matches_record(&pending.device_vault)
            || device_binding.device_id() != pending.status.device_id
            || device_binding.generation() != pending.status.device_generation
            || device_binding.endpoint_id() != pending.status.endpoint_id
        {
            return Err(StoreError::IdentityInitCorrupt(
                "restored credential provenance mismatch",
            ));
        }
        if authorization.unsigned.id_body.account_id != account
            || authorization.unsigned.id_body.action_kind
                != hub_core::wire::GovernanceActionKind::AUTHORIZE
            || authorization.unsigned.id_body.parents
                != history.snapshot.commitment.target_governance_heads
            || authorization.unsigned.id_body.logical_height
                != history
                    .governance
                    .iter()
                    .map(|op| op.unsigned.id_body.logical_height)
                    .max()
                    .unwrap_or(0)
                    .checked_add(1)
                    .ok_or(StoreError::IdentityInitConflict)?
        {
            return Err(StoreError::IdentityInitCorrupt(
                "restored authorization is not an exact child",
            ));
        }
        let payload = hub_core::codec::decode_canonical_body::<
            hub_core::governance::DeviceAuthorizedPayload,
        >(authorization.unsigned.id_body.action_payload.as_slice())
        .map_err(|_| StoreError::IdentityInitCorrupt("restore authorization shape"))?;
        if payload.device_id != pending.status.device_id
            || payload.device_generation != pending.status.device_generation
            || payload.iroh_endpoint_id != pending.status.endpoint_id
            || payload.signing_public_key != device_binding.signing_public_key()
            || payload.encryption_public_key != device_binding.encryption_public_key()
        {
            return Err(StoreError::IdentityInitCorrupt(
                "restore device selector mismatch",
            ));
        }
        let mut operations = history.governance.clone();
        operations.push(authorization.clone());
        append_restore_activation(
            &mut operations,
            authorization,
            &history.snapshot.commitment,
            activation,
        )?;
        let complete = hub_viewbase::validate_complete_governance(account, &operations)
            .map_err(|_| StoreError::IdentityInitCorrupt("restored child governance"))?;
        if !complete
            .reduction()
            .accepted
            .iter()
            .any(|node| node.governance_op_id == authorization.unsigned.governance_op_id)
            || !complete
                .reduction()
                .accepted
                .iter()
                .any(|node| node.governance_op_id == activation.unsigned.governance_op_id)
        {
            return Err(StoreError::IdentityInitCorrupt(
                "restored child ineffective",
            ));
        }
        let manifest = complete
            .authority_snapshot()
            .map_err(|_| StoreError::IdentityInitCorrupt("restored child authority"))?
            .manifest()
            .clone();
        let identity = crate::identity_init::marker::LocalIdentity::from_restored_authority(
            authorization,
            &manifest,
        )?;
        let mut catalog = hub_viewbase::ManifestCatalog::new();
        catalog
            .validate_and_insert(&manifest, &operations)
            .map_err(|_| StoreError::IdentityInitCorrupt("restored trusted manifest"))?;
        let trusted = catalog
            .validated_manifest(manifest.manifest_id)
            .ok_or(StoreError::IdentityInitCorrupt("restored trusted manifest"))?;
        let earlier =
            derived_manifest_history(&mut catalog, &complete, &operations, manifest.manifest_id);
        let write = crate::durable_write(&self.database())?;
        crate::governance::merge_closure_in_write(
            &write,
            &operations,
            manifest.id_body.governance_heads.as_slice(),
        )
        .map_err(|_| StoreError::IdentityInitCorrupt("restored closure commit"))?;
        for validated in [&history.manifest, &trusted] {
            let prepared = crate::manifest::prepare_trusted_in_write(&write, validated)
                .map_err(|_| StoreError::IdentityInitCorrupt("restored manifest prepare"))?;
            crate::manifest::apply_prepared_trusted_in_write(&write, &prepared)
                .map_err(|_| StoreError::IdentityInitCorrupt("restored manifest commit"))?;
        }
        install_derived_manifests_in_write(&write, &earlier)?;
        if let Some(card) = &history.card {
            crate::hub_card::local_route::seed_restored_route_in_write(
                &write,
                &history.manifest,
                card,
            )
            .map_err(|_| StoreError::IdentityInitCorrupt("restored route seed"))?;
        }
        pending.status.attempt_generation = pending
            .status
            .attempt_generation
            .checked_add(1)
            .ok_or(StoreError::IdentityInitConflict)?;
        pending.status.phase = AccountRestoreJournalPhase::Activating;
        pending.status.reason = None;
        pending.status.retrying = false;
        pending.status.retry_at_ms = None;
        let installed = InstalledRestore {
            version: 1,
            nonce: pending.nonce,
            authorization: authorization.unsigned.governance_op_id,
            manifest: manifest.manifest_id,
        };
        let mut table = write.open_table(schema::PENDING_ACCOUNT_RESTORE)?;
        table.insert(KEY, encode(&pending)?.as_slice())?;
        table.insert(
            INSTALLED_KEY,
            postcard::to_allocvec(&installed)
                .map_err(|_| StoreError::IdentityInitCorrupt("restore installed encode"))?
                .as_slice(),
        )?;
        drop(table);
        write.commit()?;
        #[cfg(test)]
        if FAIL_AFTER_INSTALL.with(|fail| fail.replace(false)) {
            return Err(StoreError::IdentityInitCorrupt(
                "injected failure after restored authority commit",
            ));
        }
        // If marker publication fails, the committed installed journal repairs
        // it at next open. It never signs another authorization.
        crate::identity_init::marker::ensure(self, &identity)?;
        Ok(FinalizedAccountRestore {
            identity,
            status: pending.status,
        })
    }

    /// App calls this only after successful resolver publication and inbox fetch.
    /// Store corroborates local durable identity/card; it does not manufacture a
    /// claim that local state proves the remote mailbox exchange succeeded.
    pub fn complete_account_restore(
        &self,
        expected_generation: u64,
    ) -> StoreResult<AccountRestoreJournalStatus> {
        let _guard = self
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut pending = self
            .pending_restore_material()?
            .ok_or(StoreError::IdentityInitConflict)?;
        if pending.status.attempt_generation != expected_generation
            || pending.status.phase != AccountRestoreJournalPhase::Activating
        {
            return Err(StoreError::IdentityInitConflict);
        }
        let identity = self
            .local_identity()?
            .ok_or(StoreError::IdentityInitConflict)?;
        if identity.account_id() != pending.status.account_id
            || identity.device_id() != pending.status.device_id
            || identity.iroh_endpoint_id() != pending.status.endpoint_id
        {
            return Err(StoreError::IdentityInitConflict);
        }
        let card = self
            .hub_cards()
            .local_route_for_authority_refresh(identity.account_id())
            .map_err(|_| StoreError::IdentityInitConflict)?
            .ok_or(StoreError::IdentityInitConflict)?;
        if card.unsigned.signer_device_id != identity.device_id()
            || card.unsigned.signer_device_generation != identity.device_generation()
        {
            return Err(StoreError::IdentityInitConflict);
        }
        pending.status.attempt_generation = pending
            .status
            .attempt_generation
            .checked_add(1)
            .ok_or(StoreError::IdentityInitConflict)?;
        pending.status.phase = AccountRestoreJournalPhase::Ready;
        pending.status.reason = None;
        pending.status.retrying = false;
        pending.status.retry_at_ms = None;
        let write = self.database().begin_write()?;
        write
            .open_table(schema::PENDING_ACCOUNT_RESTORE)?
            .insert(KEY, encode_ready(&pending)?.as_slice())?;
        crate::mailbox::acquisition::finish_retry_in_write(
            &write,
            pending.status.account_id,
            pending.status.account_id,
            crate::mailbox::acquisition::recovery_attempt(&pending.nonce),
        )?;
        write.commit()?;
        Ok(pending.status)
    }
}
fn encode(pending: &PendingAccountRestore) -> StoreResult<Vec<u8>> {
    pending.validate()?;
    let value = Journal {
        version: 1,
        root: pending
            .root_vault
            .encode()
            .map_err(StoreError::VaultCodec)?,
        device: pending
            .device_vault
            .encode()
            .map_err(StoreError::VaultCodec)?,
        status: pending.status.clone(),
        nonce: pending.nonce,
    };
    let bytes = postcard::to_allocvec(&value)
        .map_err(|_| StoreError::IdentityInitCorrupt("restore journal encode"))?;
    if bytes.len() > MAX_JOURNAL_BYTES {
        return Err(StoreError::IdentityInitCorrupt("restore journal too large"));
    }
    Ok(bytes)
}
fn decode(bytes: &[u8]) -> StoreResult<PendingAccountRestore> {
    if bytes.len() > MAX_JOURNAL_BYTES {
        return Err(StoreError::IdentityInitCorrupt("restore journal too large"));
    }
    let journal: Journal = postcard::from_bytes(bytes)
        .map_err(|_| StoreError::IdentityInitCorrupt("restore journal decode"))?;
    if journal.version != 1 {
        return Err(StoreError::IdentityInitCorrupt("restore journal version"));
    }
    let value = PendingAccountRestore {
        root_vault: VaultRecord::decode(&journal.root).map_err(StoreError::VaultCodec)?,
        device_vault: VaultRecord::decode(&journal.device).map_err(StoreError::VaultCodec)?,
        status: journal.status,
        nonce: journal.nonce,
    };
    value.validate()?;
    Ok(value)
}

fn encode_ready(pending: &PendingAccountRestore) -> StoreResult<Vec<u8>> {
    let value = Journal {
        version: 1,
        root: vec![],
        device: vec![],
        status: pending.status.clone(),
        nonce: pending.nonce,
    };
    postcard::to_allocvec(&value)
        .map_err(|_| StoreError::IdentityInitCorrupt("ready restore journal encode"))
}

impl Store {
    fn restore_journal(&self) -> StoreResult<Option<PendingAccountRestore>> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::PENDING_ACCOUNT_RESTORE)?;
        if table.len()? > 2 {
            return Err(StoreError::IdentityInitCorrupt("multiple pending restores"));
        }
        let Some(row) = table.get(KEY)? else {
            return Ok(None);
        };
        let journal: Journal = postcard::from_bytes(row.value())
            .map_err(|_| StoreError::IdentityInitCorrupt("restore journal decode"))?;
        if journal.status.phase == AccountRestoreJournalPhase::Ready {
            if !journal.root.is_empty() || !journal.device.is_empty() {
                return Err(StoreError::IdentityInitCorrupt(
                    "ready restore retains credentials",
                ));
            }
            return Ok(None);
        }
        decode(row.value()).map(Some)
    }
    pub fn pending_restore_material(&self) -> StoreResult<Option<PendingAccountRestore>> {
        Ok(self
            .restore_journal()?
            .filter(|pending| pending.status.phase != AccountRestoreJournalPhase::Ready))
    }
    pub fn pending_account_restore(&self) -> StoreResult<Option<AccountRestoreJournalStatus>> {
        let read = self.database().begin_read()?;
        let table = read.open_table(schema::PENDING_ACCOUNT_RESTORE)?;
        let Some(row) = table.get(KEY)? else {
            return Ok(None);
        };
        if row.value().len() > MAX_JOURNAL_BYTES {
            return Err(StoreError::IdentityInitCorrupt("restore journal too large"));
        }
        let journal: Journal = postcard::from_bytes(row.value())
            .map_err(|_| StoreError::IdentityInitCorrupt("restore journal decode"))?;
        if journal.version != 1 {
            return Err(StoreError::IdentityInitCorrupt("restore journal version"));
        }
        if journal.status.phase == AccountRestoreJournalPhase::Ready {
            if !journal.root.is_empty() || !journal.device.is_empty() {
                return Err(StoreError::IdentityInitCorrupt(
                    "ready restore retains credentials",
                ));
            }
            let identity = crate::identity_init::current_identity_marker(self)?.ok_or(
                StoreError::IdentityInitCorrupt("ready restore identity missing"),
            )?;
            if identity.kind() != crate::LocalIdentityKind::Restored
                || identity.account_id() != journal.status.account_id
                || identity.device_id() != journal.status.device_id
                || identity.device_generation() != journal.status.device_generation
                || identity.iroh_endpoint_id() != journal.status.endpoint_id
            {
                return Err(StoreError::IdentityInitCorrupt(
                    "ready restore identity mismatch",
                ));
            }
        } else {
            decode(row.value())?;
        }
        Ok(Some(journal.status))
    }
    pub fn stage_account_restore(
        &self,
        pending: &PendingAccountRestore,
    ) -> StoreResult<AccountRestoreJournalStatus> {
        let bytes = encode(pending)?;
        let _guard = self
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        crate::account_backup::ensure_absent(self)?;
        if crate::identity_init::current_identity_marker(self)?.is_some() {
            return Err(StoreError::IdentityInitConflict);
        }
        if let Some(existing) = self.pending_restore_material()? {
            if encode(&existing)? != bytes {
                return Err(StoreError::IdentityInitConflict);
            }
        } else {
            if self.vault().has_any_records()? || crate::identity_init::has_pending_install(self)? {
                return Err(StoreError::IdentityInitConflict);
            }
            let write = crate::durable_write(&self.database())?;
            write
                .open_table(schema::PENDING_ACCOUNT_RESTORE)?
                .insert(KEY, bytes.as_slice())?;
            write.commit()?;
        }
        #[cfg(test)]
        if FAIL_AFTER_JOURNAL.with(|fail| fail.replace(false)) {
            return Err(StoreError::IdentityInitCorrupt(
                "injected failure after restore journal commit",
            ));
        }
        recover_pending(self)?;
        Ok(pending.status.clone())
    }
    pub fn update_account_restore(
        &self,
        expected_generation: u64,
        phase: AccountRestoreJournalPhase,
        reason: Option<AccountRestoreJournalReason>,
        retry_at_ms: Option<u64>,
        retrying: bool,
    ) -> StoreResult<AccountRestoreJournalStatus> {
        let _guard = self
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let write = crate::durable_write(&self.database())?;
        let mut table = write.open_table(schema::PENDING_ACCOUNT_RESTORE)?;
        let mut pending = table
            .get(KEY)?
            .map(|row| decode(row.value()))
            .transpose()?
            .ok_or(StoreError::IdentityInitConflict)?;
        if pending.status.attempt_generation != expected_generation
            || pending.status.phase == AccountRestoreJournalPhase::Ready
        {
            return Err(StoreError::IdentityInitConflict);
        }
        if phase == AccountRestoreJournalPhase::Ready {
            return Err(StoreError::IdentityInitConflict);
        }
        pending.status.attempt_generation = pending
            .status
            .attempt_generation
            .checked_add(1)
            .ok_or(StoreError::IdentityInitConflict)?;
        pending.status.phase = phase;
        pending.status.reason = reason;
        pending.status.retry_at_ms = retry_at_ms;
        pending.status.retrying = retrying;
        table.insert(KEY, encode(&pending)?.as_slice())?;
        drop(table);
        write.commit()?;
        Ok(pending.status)
    }

    /// Drops a staged restore that installed nothing: wrong recovery words,
    /// or history no mailbox or friend ever answered. Refused once a restored
    /// authority was installed or any local identity exists.
    ///
    /// The vault files go first: a crash before the journal row is removed
    /// leaves the staged restore whole, because the next open recreates its
    /// vaults from the journal copies, and the abandon can simply run again.
    /// Returns the dropped material; the caller discards its keystore
    /// credentials only after this returns, so a crash never leaves a journal
    /// whose credentials are gone.
    pub fn abandon_account_restore(&self) -> StoreResult<PendingAccountRestore> {
        let _guard = self
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let pending = self
            .pending_restore_material()?
            .ok_or(StoreError::IdentityInitConflict)?;
        let read = self.database().begin_read()?;
        let installed = read
            .open_table(schema::PENDING_ACCOUNT_RESTORE)?
            .get(INSTALLED_KEY)?
            .is_some();
        drop(read);
        if installed || crate::identity_init::current_identity_marker(self)?.is_some() {
            return Err(StoreError::IdentityInitConflict);
        }
        let account = pending.status.account_id;
        for kind in [VaultRecordKind::Device, VaultRecordKind::Root] {
            self.vault()
                .remove_unauthorized(crate::VaultKey::new(account, kind))?;
        }
        #[cfg(test)]
        if FAIL_AFTER_ABANDON_VAULTS.with(|fail| fail.replace(false)) {
            return Err(StoreError::IdentityInitCorrupt(
                "injected failure after abandoned restore vault removal",
            ));
        }
        let write = crate::durable_write(&self.database())?;
        let mut table = write.open_table(schema::PENDING_ACCOUNT_RESTORE)?;
        table.remove(KEY)?;
        drop(table);
        // A backup file staged for this restore (P-ACCOUNT-BACKUP) goes in the same commit.
        write
            .open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)?
            .remove(account.as_bytes().as_slice())?;
        crate::mailbox::abandon_in_write(&write, account)?;
        crate::restore_backup_search::abandon_in_write(&write)?;
        #[cfg(test)]
        if FAIL_BEFORE_ABANDON_COMMIT.with(|fail| fail.replace(false)) {
            return Err(StoreError::IdentityInitCorrupt(
                "injected abandonment commit failure",
            ));
        }
        write.commit()?;
        Ok(pending)
    }
}

pub(crate) fn recover_pending(store: &Store) -> StoreResult<()> {
    let Some(mut pending) = store.restore_journal()? else {
        return Ok(());
    };
    if pending.status.phase == AccountRestoreJournalPhase::Ready {
        return Ok(());
    }
    let read = store.database().begin_read()?;
    let installed = read
        .open_table(schema::PENDING_ACCOUNT_RESTORE)?
        .get(INSTALLED_KEY)?
        .map(|row| {
            postcard::from_bytes::<InstalledRestore>(row.value())
                .map_err(|_| StoreError::IdentityInitCorrupt("installed restore decode"))
        })
        .transpose()?;
    drop(read);
    let root = ensure_restore_vault(store, &pending.root_vault)?;
    let device = ensure_restore_vault(store, &pending.device_vault)?;
    let mut rewrite = pending.status.retrying;
    if root.is_some() || device.is_some() {
        if installed.is_some() {
            // The installed identity owns its vault: an owner reseal (the app
            // password) replaced the sealing of the same keys. The journal
            // follows it, so later activation compares the opened vault with
            // the record on disk. Its keys still have to match the authorized
            // device in current governance before anything activates.
            if let Some(root) = root {
                pending.root_vault = root;
            }
            if let Some(device) = device {
                pending.device_vault = device;
            }
            rewrite = true;
            store.note_table_health(
                "pending_account_restore",
                crate::store_health::StoreTableState::Repaired,
                "restore journal adopted the resealed vault records".to_owned(),
            );
        } else {
            // Nothing was installed, so no authority names these keys. The
            // journal keeps its own copies: activation stays refused until
            // the restore is abandoned and staged again, and the vault on
            // disk is left as it is.
            store.note_table_health(
                "pending_account_restore",
                crate::store_health::StoreTableState::Degraded,
                "staged restore vault records differ from the journal".to_owned(),
            );
        }
    }
    if let Some(installed) = installed {
        let identity = restored_identity(store, &pending, &installed)?;
        crate::identity_init::marker::ensure(store, &identity)?;
    }
    if rewrite {
        pending.status.retrying = false;
        let write = store.database().begin_write()?;
        write
            .open_table(schema::PENDING_ACCOUNT_RESTORE)?
            .insert(KEY, encode(&pending)?.as_slice())?;
        write.commit()?;
    }
    Ok(())
}

// Unlock attempts update revision/throttle metadata while this journal remains
// active; that metadata is not provenance. Returns the vault's own record when
// it differs from the journal's sealed copy, and recreates a missing one.
fn ensure_restore_vault(store: &Store, record: &VaultRecord) -> StoreResult<Option<VaultRecord>> {
    let key = crate::VaultKey::new(record.account_id(), record.kind());
    match store.vault().load(key) {
        Ok(existing) => {
            if existing.record().encode().map_err(StoreError::VaultCodec)?
                == record.encode().map_err(StoreError::VaultCodec)?
            {
                return Ok(None);
            }
            Ok(Some(existing.record().clone()))
        }
        Err(StoreError::VaultNotFound) => store
            .vault()
            .create(record, hub_crypto::UnlockThrottle::default())
            .map(|_| None),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    mod mailbox_abandon;
    use super::*;
    use hub_crypto::{
        AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource, IrohEndpointSecret,
        VaultPassword,
    };
    struct Entropy(u8);
    impl EntropySource for Entropy {
        fn fill(&mut self, bytes: &mut [u8]) -> Result<(), EntropyError> {
            bytes.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }

    struct ActivationFixture {
        _dir: tempfile::TempDir,
        store: Store,
        root: hub_crypto::RootSigningKey,
        device: DeviceKeyBundle,
        endpoint: IrohEndpointSecret,
        password: VaultPassword,
        opened: hub_crypto::DeviceVaultSession,
        governance: Vec<hub_core::governance::GovernanceEnvelope>,
        status: AccountRestoreJournalStatus,
    }

    fn pending_word_authorization(
        root: &hub_crypto::RootSigningKey,
        device: &DeviceKeyBundle,
        endpoint: IrohEndpointId,

        parents: hub_core::governance::GovernanceRefs,
        height: u64,
    ) -> hub_core::governance::GovernanceEnvelope {
        root.authorize_pending_device_payload(
            hub_core::governance::DeviceAuthorizedPayload {
                ext: Default::default(),
                version: hub_core::wire::WireVersion::new(),
                device_id: device.device_id(),
                device_generation: device.generation(),
                signing_public_key: device.signing_key().public_key(),
                encryption_public_key: device.encryption_key().public_key(),
                iroh_endpoint_id: endpoint,
            },
            parents,
            height,
        )
        .unwrap()
    }

    fn word_activation(
        device: &DeviceKeyBundle,
        authorization: &hub_core::governance::GovernanceEnvelope,
        history: &hub_core::manifest_authority::ManifestAuthorityCommitment,
    ) -> hub_core::governance::GovernanceEnvelope {
        device
            .signing_key()
            .activate_device(
                hub_core::governance::DeviceActivatedPayload {
                    ext: Default::default(),
                    version: hub_core::wire::WireVersion::new(),
                    account_id: authorization.unsigned.id_body.account_id,
                    device_id: device.device_id(),
                    device_generation: device.generation(),
                    authorization_op_id: authorization.unsigned.governance_op_id,
                    bootstrap_hash: hub_core::governance::derive_device_restore_install_hash(
                        authorization,
                        history,
                    )
                    .unwrap(),
                },
                hub_core::governance::GovernanceRefs::new(vec![
                    authorization.unsigned.governance_op_id,
                ])
                .unwrap(),
                authorization
                    .unsigned
                    .id_body
                    .logical_height
                    .checked_add(1)
                    .unwrap(),
            )
            .unwrap()
    }

    fn activation_fixture() -> ActivationFixture {
        use hub_core::{
            friend_recovery::{RecoveryReadSnapshot, RecoveryRoutes},
            governance::GovernanceRefs,
            hub_card::HubCardUnsigned,
            manifest_authority::ManifestAuthorityCommitment,
            wire::WireVersion,
        };
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let mut entropy = Entropy(180);
        let words = AccountMnemonic::generate(&mut entropy).unwrap();
        let root = words.derive_root_signing_key().unwrap();
        let account = root.account_id();
        let old = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
        let old_endpoint = IrohEndpointId::from_bytes([181; 32]);

        let old_authorization = root
            .authorize_device(&old, old_endpoint, GovernanceRefs::new(vec![]).unwrap(), 0)
            .unwrap();
        let mut governance = vec![old_authorization];
        let complete = hub_viewbase::validate_complete_governance(account, &governance).unwrap();
        let manifest = complete.authority_snapshot().unwrap().manifest().clone();
        let card = old
            .sign_hub_card(HubCardUnsigned {
                ext: Default::default(),
                version: WireVersion::new(),
                account_id: account,
                rotation_epoch: 1,
                signer_device_id: old.device_id(),
                signer_device_generation: old.generation(),
                signer_public_key: old.signing_key().public_key(),
                iroh_endpoint_id: old_endpoint,
                route: None,
                manifest_id: manifest.manifest_id,
                manifest_generation: manifest.id_body.generation,
                inline_manifest_proof: None,
            })
            .unwrap();
        let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
        let endpoint = IrohEndpointSecret::generate(&mut entropy).unwrap();
        let password = VaultPassword::new("activation-witness");
        let pending = PendingAccountRestore::new(
            VaultRecord::seal_root_password(&words, &password, &mut entropy).unwrap(),
            VaultRecord::seal_device_password(account, &device, &endpoint, &password, &mut entropy)
                .unwrap(),
            account,
            device.device_id(),
            device.generation(),
            endpoint.endpoint_id(),
            [184; 32],
        )
        .unwrap();
        store.stage_account_restore(&pending).unwrap();
        let snapshot = RecoveryReadSnapshot {
            version: WireVersion::new(),
            request_id: [185; 16],
            account_id: account,
            service_endpoint_id: IrohEndpointId::from_bytes([182; 32]),
            claimant_endpoint_id: endpoint.endpoint_id(),
            nonce: pending.nonce(),
            commitment: ManifestAuthorityCommitment::from_manifest_and_envelopes(
                &manifest,
                &governance,
            )
            .unwrap(),
            manifest: manifest.clone(),
            card,
            routes: RecoveryRoutes::new(vec![]).unwrap(),
            ext: Default::default(),
        };
        let verified = store
            .prepare_account_restore_history(&snapshot, &governance)
            .unwrap();
        let opened = store
            .vault()
            .unlock_device_password(
                crate::VaultKey::new(account, VaultRecordKind::Device),
                &password,
                100,
            )
            .unwrap();
        let child = pending_word_authorization(
            &root,
            &device,
            endpoint.endpoint_id(),
            manifest.id_body.governance_heads.clone(),
            1,
        );
        let activation_payload = hub_core::governance::DeviceActivatedPayload {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: account,
            device_id: device.device_id(),
            device_generation: device.generation(),
            authorization_op_id: child.unsigned.governance_op_id,
            bootstrap_hash: hub_core::governance::derive_device_restore_install_hash(
                &child,
                &snapshot.commitment,
            )
            .unwrap(),
        };
        let sign_activation = |payload, signing: &hub_crypto::DeviceSigningKey| {
            signing
                .activate_device(
                    payload,
                    GovernanceRefs::new(vec![child.unsigned.governance_op_id]).unwrap(),
                    2,
                )
                .unwrap()
        };
        let activation = sign_activation(activation_payload.clone(), device.signing_key());
        let mut wrong_hash = activation_payload.clone();
        wrong_hash.bootstrap_hash =
            hub_core::pairing_bootstrap::PairingBootstrapHash::from_bytes([1; 32]);
        let unrelated = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
        for rejected in [
            sign_activation(wrong_hash, device.signing_key()),
            sign_activation(activation_payload, unrelated.signing_key()),
        ] {
            assert!(
                store
                    .finalize_account_restore(
                        1,
                        &verified,
                        &child,
                        &rejected,
                        opened.opened_binding().unwrap(),
                        100
                    )
                    .is_err()
            );
            assert!(store.governance().frontier(account).unwrap().is_empty());
            assert!(store.local_identity().unwrap().is_none());
            assert_eq!(
                store
                    .pending_account_restore()
                    .unwrap()
                    .unwrap()
                    .attempt_generation,
                1
            );
        }
        assert!(
            store
                .finalize_account_restore(
                    1,
                    &verified,
                    &child,
                    &child,
                    opened.opened_binding().unwrap(),
                    100,
                )
                .is_err(),
            "authorization cannot substitute for the required device activation"
        );
        assert!(store.governance().frontier(account).unwrap().is_empty());
        assert!(store.local_identity().unwrap().is_none());
        assert_eq!(
            store
                .pending_account_restore()
                .unwrap()
                .unwrap()
                .attempt_generation,
            1
        );
        let finalized = store
            .finalize_account_restore(
                1,
                &verified,
                &child,
                &activation,
                opened.opened_binding().unwrap(),
                100,
            )
            .unwrap();
        governance.push(child);
        governance.push(activation);
        ActivationFixture {
            _dir: dir,
            store,
            root,
            device,
            endpoint,
            password,
            opened,
            governance,
            status: finalized.status,
        }
    }

    #[test]
    fn fxar_bad_local_seals_are_archived_and_the_next_export_restarts_the_chain() {
        use hub_core::account_backup::AccountBackupExt;
        use hub_crypto::account_backup::verify_account_backup;

        let ActivationFixture {
            _dir: dir,
            store,
            password,
            ..
        } = activation_fixture();
        let identity = store.local_identity().unwrap().unwrap();
        let owner = identity.account_id();
        let key = crate::own_account_backup_versions::local_seal_key(identity);
        let seal = |store: &Store, based_on| {
            let versions = store.own_account_backup_versions();
            assert_eq!(
                versions.export_predecessor(identity, false).unwrap(),
                based_on
            );
            let root = store
                .vault()
                .unlock_root_password(
                    crate::VaultKey::new(owner, VaultRecordKind::Root),
                    &password,
                    200,
                )
                .unwrap();
            let binding = versions.prepare_export_binding(identity).unwrap();
            let version = versions.reserve_export(&binding, 0).unwrap();
            let bytes = root
                .seal_account_backup_with(
                    version,
                    1,
                    b"sealed state",
                    AccountBackupExt {
                        based_on,
                        author_device_generation: Some(identity.device_generation()),
                        ..Default::default()
                    },
                    &mut hub_crypto::OsEntropy,
                )
                .unwrap();
            let verified = verify_account_backup(&bytes, owner).unwrap();
            versions
                .observe_export_signed_floor(&binding, &verified)
                .unwrap();
            assert_eq!(versions.state(owner).unwrap().adopted_floor, None);
            version
        };
        let mut last = seal(&store, None);
        let mut store = store;
        for damage in [b"bad".to_vec(), u64::MAX.to_be_bytes().to_vec()] {
            let write = store.database().begin_write().unwrap();
            write
                .open_table(schema::RESTORE_BACKUP_SEARCH)
                .unwrap()
                .insert(key.as_slice(), damage.as_slice())
                .unwrap();
            write.commit().unwrap();
            drop(store);
            store = Store::open(Some(dir.path())).unwrap();
            assert_eq!(store.local_identity().unwrap(), Some(identity));
            let fresh = seal(&store, None);
            assert!(fresh.counter > last.counter);
            drop(store);
            store = Store::open(Some(dir.path())).unwrap();
            last = seal(&store, Some(fresh));
            let archive = crate::restore_backup_search::archive_key(&key, &damage);
            let read = store.database().begin_read().unwrap();
            let table = read.open_table(schema::RESTORE_BACKUP_SEARCH).unwrap();
            assert_eq!(
                table.get(archive.as_slice()).unwrap().unwrap().value(),
                damage
            );
        }
    }

    #[test]
    fn word_restore_self_activation_is_atomic_bound_to_install_and_survives_restart() {
        let fixture = activation_fixture();
        let identity = fixture.store.local_identity().unwrap().unwrap();
        let frontier = fixture
            .store
            .governance()
            .frontier(identity.account_id())
            .unwrap();
        assert_eq!(
            frontier,
            vec![fixture.governance.last().unwrap().unsigned.governance_op_id]
        );
        let binding = fixture.opened.opened_binding().unwrap();
        assert!(
            fixture
                .store
                .prepare_account_restore_activation(fixture.status.attempt_generation, binding)
                .is_ok()
        );
        let directory = fixture._dir.path().to_path_buf();
        let operations = fixture.governance.clone();
        drop(fixture.store);
        let reopened = Store::open(Some(&directory)).unwrap();
        assert_eq!(reopened.local_identity().unwrap(), Some(identity));
        assert_eq!(
            reopened
                .governance()
                .frontier(identity.account_id())
                .unwrap(),
            frontier
        );
        for operation in operations {
            assert_eq!(
                reopened
                    .governance()
                    .get(identity.account_id(), operation.unsigned.governance_op_id)
                    .unwrap(),
                Some(operation)
            );
        }
        assert!(
            reopened
                .prepare_account_restore_activation(fixture.status.attempt_generation, binding)
                .is_ok()
        );
    }

    #[test]
    fn activation_witness_preserves_incomplete_journal_without_remote_ready() {
        let fixture = activation_fixture();
        let binding = fixture.opened.opened_binding().unwrap();
        let before = fixture.store.pending_account_restore().unwrap().unwrap();
        let witness = fixture
            .store
            .prepare_account_restore_activation(before.attempt_generation, binding)
            .unwrap();
        let activated = fixture
            .store
            .consume_account_restore_activation(witness, binding)
            .unwrap();
        assert_eq!(
            activated.identity,
            fixture.store.local_identity().unwrap().unwrap()
        );
        assert_eq!(activated.status, before);
        assert_eq!(
            fixture.store.pending_account_restore().unwrap(),
            Some(before.clone())
        );
        assert_eq!(before.phase, AccountRestoreJournalPhase::Activating);
        assert!(fixture.store.pending_restore_material().unwrap().is_some());
        assert!(
            fixture
                .store
                .complete_account_restore(before.attempt_generation)
                .is_err()
        );

        let incomplete = fixture
            .store
            .update_account_restore(
                before.attempt_generation,
                AccountRestoreJournalPhase::Incomplete,
                Some(AccountRestoreJournalReason::MailboxUnavailable),
                Some(1000),
                true,
            )
            .unwrap();
        let witness = fixture
            .store
            .prepare_account_restore_activation(incomplete.attempt_generation, binding)
            .unwrap();
        let activated = fixture
            .store
            .consume_account_restore_activation(witness, binding)
            .unwrap();
        assert_eq!(activated.status, incomplete);
        assert_eq!(
            activated.status.phase,
            AccountRestoreJournalPhase::Incomplete
        );
        assert_eq!(
            fixture.store.pending_account_restore().unwrap(),
            Some(incomplete)
        );
    }

    #[test]
    fn activation_witness_rejects_stale_journal_and_revalidates_a_new_attempt() {
        let fixture = activation_fixture();
        let binding = fixture.opened.opened_binding().unwrap();
        let witness = fixture
            .store
            .prepare_account_restore_activation(fixture.status.attempt_generation, binding)
            .unwrap();
        let next = fixture
            .store
            .update_account_restore(
                fixture.status.attempt_generation,
                AccountRestoreJournalPhase::Incomplete,
                Some(AccountRestoreJournalReason::MailboxUnavailable),
                None,
                false,
            )
            .unwrap();
        assert!(
            fixture
                .store
                .consume_account_restore_activation(witness, binding)
                .is_err()
        );
        assert!(
            fixture
                .store
                .prepare_account_restore_activation(fixture.status.attempt_generation, binding)
                .is_err()
        );
        let fresh = fixture
            .store
            .prepare_account_restore_activation(next.attempt_generation, binding)
            .unwrap();
        assert_eq!(
            fixture
                .store
                .consume_account_restore_activation(fresh, binding)
                .unwrap()
                .status,
            next,
        );
    }

    #[test]
    fn activation_witness_rejects_changed_or_missing_installed_journal_binding() {
        for mutation in 0..7 {
            let fixture = activation_fixture();
            let binding = fixture.opened.opened_binding().unwrap();
            let witness = fixture
                .store
                .prepare_account_restore_activation(fixture.status.attempt_generation, binding)
                .unwrap();
            let write = fixture.store.database().begin_write().unwrap();
            {
                let mut table = write.open_table(schema::PENDING_ACCOUNT_RESTORE).unwrap();
                let bytes = table.get(INSTALLED_KEY).unwrap().unwrap().value().to_vec();
                let mut installed: InstalledRestore = postcard::from_bytes(&bytes).unwrap();
                match mutation {
                    0 => {
                        table.remove(INSTALLED_KEY).unwrap();
                    }
                    1 => {
                        installed.nonce[0] ^= 1;
                        table
                            .insert(
                                INSTALLED_KEY,
                                postcard::to_allocvec(&installed).unwrap().as_slice(),
                            )
                            .unwrap();
                    }
                    2 => {
                        installed.version = 0;
                        table
                            .insert(
                                INSTALLED_KEY,
                                postcard::to_allocvec(&installed).unwrap().as_slice(),
                            )
                            .unwrap();
                    }
                    3 => {
                        installed.authorization =
                            hub_core::ids::GovernanceOpId::from_bytes([199; 32]);
                        table
                            .insert(
                                INSTALLED_KEY,
                                postcard::to_allocvec(&installed).unwrap().as_slice(),
                            )
                            .unwrap();
                    }
                    4 => {
                        installed.manifest = hub_core::ids::ManifestId::from_bytes([199; 32]);
                        table
                            .insert(
                                INSTALLED_KEY,
                                postcard::to_allocvec(&installed).unwrap().as_slice(),
                            )
                            .unwrap();
                    }
                    _ => {
                        let mut pending = decode(table.get(KEY).unwrap().unwrap().value()).unwrap();
                        pending.nonce[0] ^= 1;
                        if mutation == 6 {
                            installed.nonce = pending.nonce;
                            table
                                .insert(
                                    INSTALLED_KEY,
                                    postcard::to_allocvec(&installed).unwrap().as_slice(),
                                )
                                .unwrap();
                        }
                        table
                            .insert(KEY, encode(&pending).unwrap().as_slice())
                            .unwrap();
                    }
                }
            }
            write.commit().unwrap();
            assert!(
                fixture
                    .store
                    .consume_account_restore_activation(witness, binding)
                    .is_err()
            );
            let prepared = fixture
                .store
                .prepare_account_restore_activation(fixture.status.attempt_generation, binding);
            if mutation == 6 {
                assert!(
                    prepared.is_ok(),
                    "the new nonce is valid, but cannot reuse its old witness"
                );
            } else {
                assert!(prepared.is_err());
            }
            assert_ne!(
                fixture
                    .store
                    .pending_account_restore()
                    .unwrap()
                    .unwrap()
                    .phase,
                AccountRestoreJournalPhase::Ready
            );
        }
    }

    #[test]
    fn activation_witness_rejects_resealed_and_replaced_current_device_vaults() {
        for replace_keys in [false, true] {
            let fixture = activation_fixture();
            let binding = fixture.opened.opened_binding().unwrap();
            let witness = fixture
                .store
                .prepare_account_restore_activation(fixture.status.attempt_generation, binding)
                .unwrap();
            let mut entropy = Entropy(220);
            let replacement_device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
            let replacement = VaultRecord::seal_device_password(
                fixture.status.account_id,
                if replace_keys {
                    &replacement_device
                } else {
                    &fixture.device
                },
                &fixture.endpoint,
                &fixture.password,
                &mut entropy,
            )
            .unwrap();
            let key = crate::VaultKey::new(fixture.status.account_id, VaultRecordKind::Device);
            let expected = fixture.store.vault().load(key).unwrap();
            fixture
                .store
                .vault()
                .replace_exact(&expected, &replacement)
                .unwrap();
            assert!(
                fixture
                    .store
                    .consume_account_restore_activation(witness, binding)
                    .is_err()
            );
            assert!(
                fixture
                    .store
                    .prepare_account_restore_activation(fixture.status.attempt_generation, binding)
                    .is_err()
            );
            let newly_opened = fixture
                .store
                .vault()
                .unlock_device_password(key, &fixture.password, 200)
                .unwrap();
            assert!(
                fixture
                    .store
                    .prepare_account_restore_activation(
                        fixture.status.attempt_generation,
                        newly_opened.opened_binding().unwrap(),
                    )
                    .is_err(),
                "a newly opened replacement cannot bypass the journal's exact record"
            );
        }
    }

    #[test]
    fn activation_witness_rejects_current_revocation_despite_historical_installed_identity() {
        let mut fixture = activation_fixture();
        let binding = fixture.opened.opened_binding().unwrap();
        let identity = fixture.store.local_identity().unwrap().unwrap();
        let witness = fixture
            .store
            .prepare_account_restore_activation(fixture.status.attempt_generation, binding)
            .unwrap();
        let revoke = fixture
            .root
            .revoke_device(
                fixture.device.device_id(),
                fixture.device.generation(),
                0,
                None,
                hub_core::governance::GovernanceRefs::new(vec![
                    fixture.governance.last().unwrap().unsigned.governance_op_id,
                ])
                .unwrap(),
                fixture
                    .governance
                    .last()
                    .unwrap()
                    .unsigned
                    .id_body
                    .logical_height
                    + 1,
            )
            .unwrap();
        fixture.governance.push(revoke.clone());
        fixture
            .store
            .governance()
            .merge_closure(&fixture.governance, &[revoke.unsigned.governance_op_id])
            .unwrap();
        assert_eq!(fixture.store.local_identity().unwrap(), Some(identity));
        assert!(
            fixture
                .store
                .consume_account_restore_activation(witness, binding)
                .is_err()
        );
        assert!(
            fixture
                .store
                .prepare_account_restore_activation(fixture.status.attempt_generation, binding)
                .is_err()
        );
        assert_eq!(
            fixture.store.pending_account_restore().unwrap(),
            Some(fixture.status)
        );
    }

    #[test]
    fn activation_witness_survives_only_mutable_unlock_throttle_metadata() {
        let fixture = activation_fixture();
        let binding = fixture.opened.opened_binding().unwrap();
        let witness = fixture
            .store
            .prepare_account_restore_activation(fixture.status.attempt_generation, binding)
            .unwrap();
        let key = crate::VaultKey::new(fixture.status.account_id, VaultRecordKind::Device);
        let before = fixture.store.vault().load(key).unwrap();
        assert!(
            fixture
                .store
                .vault()
                .unlock_device_password(key, &VaultPassword::new("incorrect"), 200,)
                .is_err()
        );
        let after = fixture.store.vault().load(key).unwrap();
        assert_ne!(before.revision(), after.revision());
        assert!(binding.matches_record(after.record()));
        let activated = fixture
            .store
            .consume_account_restore_activation(witness, binding)
            .unwrap();
        assert_eq!(activated.status, fixture.status);
    }

    #[test]
    fn activation_witness_can_be_freshly_revalidated_after_restart_without_service_ready() {
        let fixture = activation_fixture();
        let identity = fixture.store.local_identity().unwrap().unwrap();
        let witness = fixture
            .store
            .prepare_account_restore_activation(
                fixture.status.attempt_generation,
                fixture.opened.opened_binding().unwrap(),
            )
            .unwrap();
        // An old process owner cannot carry its handoff into the new session.
        drop(fixture.store);
        let reopened = Store::open(Some(fixture._dir.path())).unwrap();
        let opened = reopened
            .vault()
            .unlock_device_password(
                crate::VaultKey::new(fixture.status.account_id, VaultRecordKind::Device),
                &fixture.password,
                200,
            )
            .unwrap();
        let status = reopened.pending_account_restore().unwrap().unwrap();
        let binding = opened.opened_binding().unwrap();
        assert!(
            reopened
                .consume_account_restore_activation(witness, binding)
                .is_err()
        );
        let fresh = reopened
            .prepare_account_restore_activation(status.attempt_generation, binding)
            .unwrap();
        let activated = reopened
            .consume_account_restore_activation(fresh, binding)
            .unwrap();
        assert_eq!(activated.identity, identity);
        assert_eq!(activated.status, status);
        assert_ne!(status.phase, AccountRestoreJournalPhase::Ready);
        assert!(reopened.pending_restore_material().unwrap().is_some());
    }

    #[test]
    fn activation_witness_rejects_a_changed_frontier_and_accepts_fresh_current_authority() {
        let mut fixture = activation_fixture();
        let binding = fixture.opened.opened_binding().unwrap();
        let witness = fixture
            .store
            .prepare_account_restore_activation(fixture.status.attempt_generation, binding)
            .unwrap();
        let mut entropy = Entropy(230);
        let sibling = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
        let complete = hub_viewbase::validate_complete_governance(
            fixture.status.account_id,
            &fixture.governance,
        )
        .unwrap();
        let manifest = complete.authority_snapshot().unwrap().manifest().clone();
        let mut commitment_evidence = fixture.governance.clone();
        commitment_evidence.sort_by_key(|operation| operation.unsigned.governance_op_id);
        let commitment =
            hub_core::manifest_authority::ManifestAuthorityCommitment::from_manifest_and_envelopes(
                &manifest,
                &commitment_evidence,
            )
            .unwrap();
        let child = pending_word_authorization(
            &fixture.root,
            &sibling,
            IrohEndpointId::from_bytes([231; 32]),
            manifest.id_body.governance_heads.clone(),
            fixture
                .governance
                .iter()
                .map(|operation| operation.unsigned.id_body.logical_height)
                .max()
                .unwrap()
                .checked_add(1)
                .unwrap(),
        );
        let activation = word_activation(&sibling, &child, &commitment);
        fixture.governance.push(child.clone());
        fixture.governance.push(activation.clone());
        fixture
            .store
            .governance()
            .merge_closure(&fixture.governance, &[activation.unsigned.governance_op_id])
            .unwrap();
        assert!(
            fixture
                .store
                .consume_account_restore_activation(witness, binding)
                .is_err()
        );
        let fresh = fixture
            .store
            .prepare_account_restore_activation(fixture.status.attempt_generation, binding)
            .unwrap();
        let activated = fixture
            .store
            .consume_account_restore_activation(fresh, binding)
            .unwrap();
        assert_eq!(activated.status, fixture.status);
        assert_eq!(
            activated.identity,
            fixture.store.local_identity().unwrap().unwrap()
        );
    }

    #[test]
    fn verified_history_installs_a_child_crash_recovers_and_ready_drops_old_credentials() {
        use hub_core::{
            friend_recovery::{RecoveryReadSnapshot, RecoveryRoutes},
            governance::GovernanceRefs,
            hub_card::HubCardUnsigned,
            manifest_authority::ManifestAuthorityCommitment,
            wire::WireVersion,
        };
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let mut entropy = Entropy(30);
        let words = AccountMnemonic::generate(&mut entropy).unwrap();
        let root = words.derive_root_signing_key().unwrap();
        let account = root.account_id();
        let old = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
        let old_endpoint = IrohEndpointId::from_bytes([35; 32]);

        let old_authorization = root
            .authorize_device(&old, old_endpoint, GovernanceRefs::new(vec![]).unwrap(), 0)
            .unwrap();
        let history = vec![old_authorization];
        let complete = hub_viewbase::validate_complete_governance(account, &history).unwrap();
        let old_manifest = complete.authority_snapshot().unwrap().manifest().clone();
        let card_body = HubCardUnsigned {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id: account,
            rotation_epoch: 7,
            signer_device_id: old.device_id(),
            signer_device_generation: 1,
            signer_public_key: old.signing_key().public_key(),
            iroh_endpoint_id: old_endpoint,
            route: None,
            manifest_id: old_manifest.manifest_id,
            manifest_generation: old_manifest.id_body.generation,
            inline_manifest_proof: None,
        };
        let old_card = old.sign_hub_card(card_body.clone()).unwrap();
        let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
        let endpoint = IrohEndpointSecret::generate(&mut entropy).unwrap();
        let password = VaultPassword::new("restore-finalization");
        let root_vault = VaultRecord::seal_root_password(&words, &password, &mut entropy).unwrap();
        let device_vault =
            VaultRecord::seal_device_password(account, &device, &endpoint, &password, &mut entropy)
                .unwrap();
        let pending = PendingAccountRestore::new(
            root_vault,
            device_vault,
            account,
            device.device_id(),
            1,
            endpoint.endpoint_id(),
            [38; 32],
        )
        .unwrap();
        store.stage_account_restore(&pending).unwrap();
        let snapshot = RecoveryReadSnapshot {
            version: WireVersion::new(),
            request_id: [39; 16],
            account_id: account,
            service_endpoint_id: IrohEndpointId::from_bytes([36; 32]),
            claimant_endpoint_id: endpoint.endpoint_id(),
            nonce: pending.nonce(),
            commitment: ManifestAuthorityCommitment::from_manifest_and_envelopes(
                &old_manifest,
                &history,
            )
            .unwrap(),
            manifest: old_manifest.clone(),
            card: old_card.clone(),
            routes: RecoveryRoutes::new(vec![]).unwrap(),
            ext: postcard::from_bytes(&[3, 4, 1, 7]).unwrap(),
        };
        let verified = store
            .prepare_account_restore_history(&snapshot, &history)
            .unwrap();
        assert_eq!(verified.friend_snapshot(), Some(&snapshot));
        let before = store.persisted_rows_fingerprint().unwrap();
        let mut future = snapshot.clone();
        future.ext = postcard::from_bytes(&[3, 3, 1, 7]).unwrap();
        assert!(matches!(
            store.prepare_account_restore_history(&future, &history),
            Err(StoreError::UnknownBody(
                hub_core::codec::UnknownPart::CriticalField(3)
            ))
        ));
        assert_eq!(store.persisted_rows_fingerprint().unwrap(), before);
        let device_key = crate::VaultKey::new(account, VaultRecordKind::Device);
        assert!(
            store
                .vault()
                .unlock_device_password(device_key, &VaultPassword::new("wrong password"), 100)
                .is_err()
        );
        let opened = store
            .vault()
            .unlock_device_password(device_key, &password, 1000)
            .unwrap();
        let duplicated = opened.duplicate().unwrap();
        let device_binding = duplicated.opened_binding().unwrap();
        assert!(
            device_binding.matches_record(pending.device_vault()),
            "mutable password throttle does not change credential provenance"
        );
        let competing = root
            .authorize_device(
                &device,
                endpoint.endpoint_id(),
                GovernanceRefs::new(vec![]).unwrap(),
                0,
            )
            .unwrap();
        assert!(
            store
                .finalize_account_restore(1, &verified, &competing, &competing, device_binding, 100)
                .is_err()
        );
        assert!(store.governance().frontier(account).unwrap().is_empty());
        assert!(store.local_identity().unwrap().is_none());
        let child = pending_word_authorization(
            &root,
            &device,
            endpoint.endpoint_id(),
            old_manifest.id_body.governance_heads.clone(),
            1,
        );
        let activation = word_activation(&device, &child, &snapshot.commitment);
        let wrong_keys = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
        for wrong_signing in [true, false] {
            let mut body = child.unsigned.id_body.clone();
            let mut payload = hub_core::codec::decode_canonical_body::<
                hub_core::governance::DeviceAuthorizedPayload,
            >(body.action_payload.as_slice())
            .unwrap();
            if wrong_signing {
                payload.signing_public_key = wrong_keys.signing_key().public_key();
            } else {
                payload.encryption_public_key = wrong_keys.encryption_key().public_key();
            }
            body.action_payload = hub_core::bounded::BoundedBytes::new(
                hub_core::codec::encode_canonical_body(&payload).unwrap(),
            )
            .unwrap();
            let wrong = root
                .sign_governance(hub_core::governance::GovernanceUnsigned {
                    version: WireVersion::new(),
                    governance_op_id: hub_core::governance::derive_governance_op_id(&body).unwrap(),
                    id_body: body,
                })
                .unwrap();
            assert!(
                store
                    .finalize_account_restore(
                        1,
                        &verified,
                        &wrong,
                        &activation,
                        device_binding,
                        100
                    )
                    .is_err(),
                "same random selector with wrong public key must fail before effects"
            );
            assert!(store.governance().frontier(account).unwrap().is_empty());
            assert!(store.local_identity().unwrap().is_none());
            assert_eq!(
                store
                    .pending_account_restore()
                    .unwrap()
                    .unwrap()
                    .attempt_generation,
                1
            );
        }
        // An already initialized account needs an active union descendant, not a fresh
        // pending authorization. This is current reconciliation, not pairing compatibility.
        let initialized_dir = tempfile::tempdir().unwrap();
        let initialized = Store::open(Some(initialized_dir.path())).unwrap();
        let initial = crate::InitialIdentity::new(
            pending.root_vault().clone(),
            pending.device_vault().clone(),
            competing.clone(),
        )
        .unwrap();
        initialized.install_initial_identity(&initial).unwrap();
        let original_identity = initialized.local_identity().unwrap().unwrap();
        let original_heads = initialized.governance().frontier(account).unwrap();
        let active_child = root
            .authorize_device(
                &device,
                endpoint.endpoint_id(),
                old_manifest.id_body.governance_heads.clone(),
                1,
            )
            .unwrap();
        assert!(
            initialized
                .repair_initialized_account_recovery(&verified, &active_child, device_binding, 100)
                .is_err(),
            "remote-only parents cannot discard the already initialized root"
        );
        assert_eq!(
            initialized.governance().frontier(account).unwrap(),
            original_heads
        );
        let mut union_heads = old_manifest.id_body.governance_heads.as_slice().to_vec();
        union_heads.push(competing.unsigned.governance_op_id);
        union_heads.sort();
        union_heads.dedup();
        // A genuine authenticated revocation of this exact initialized device is
        // not the competing-root bug and must not be undone automatically.
        let revoked = root
            .revoke_device(
                device.device_id(),
                device.generation(),
                0,
                None,
                GovernanceRefs::new(union_heads.clone()).unwrap(),
                1,
            )
            .unwrap();
        let mut revoked_operations = history.clone();
        revoked_operations.extend([competing.clone(), revoked.clone()]);
        revoked_operations.sort_by_key(|operation| operation.unsigned.governance_op_id);
        let revoked_complete =
            hub_viewbase::validate_complete_governance(account, &revoked_operations).unwrap();
        let revoked_manifest = revoked_complete
            .authority_snapshot()
            .unwrap()
            .manifest()
            .clone();
        let mut revoked_card_body = card_body.clone();
        revoked_card_body.manifest_id = revoked_manifest.manifest_id;
        revoked_card_body.manifest_generation = revoked_manifest.id_body.generation;
        let mut revoked_snapshot = snapshot.clone();
        revoked_snapshot.manifest = revoked_manifest.clone();
        revoked_snapshot.card = old.sign_hub_card(revoked_card_body).unwrap();
        revoked_snapshot.commitment =
            hub_core::manifest_authority::ManifestAuthorityCommitment::from_manifest_and_envelopes(
                &revoked_manifest,
                &revoked_operations,
            )
            .unwrap();
        let revoked_history = initialized
            .prepare_account_restore_history(&revoked_snapshot, &revoked_operations)
            .unwrap();
        let resurrection = root
            .authorize_device(
                &device,
                endpoint.endpoint_id(),
                revoked_manifest.id_body.governance_heads.clone(),
                2,
            )
            .unwrap();
        assert!(
            initialized
                .repair_initialized_account_recovery(
                    &revoked_history,
                    &resurrection,
                    device_binding,
                    100
                )
                .is_err(),
            "authenticated union revocation cannot be undone with same-generation authorization"
        );
        assert_eq!(
            initialized.governance().frontier(account).unwrap(),
            original_heads
        );
        assert!(
            initialized
                .hub_cards()
                .local_route_for_authority_refresh(account)
                .unwrap()
                .is_none()
        );
        let revoked_dir = tempfile::tempdir().unwrap();
        let revoked_store = Store::open(Some(revoked_dir.path())).unwrap();
        revoked_store.install_initial_identity(&initial).unwrap();
        revoked_store
            .governance()
            .merge_closure(
                &revoked_operations,
                revoked_manifest.id_body.governance_heads.as_slice(),
            )
            .unwrap();
        assert!(
            revoked_store
                .refresh_initialized_account_recovery_route(&revoked_history, device_binding)
                .is_err(),
            "floor-only path also rejects a genuinely revoked exact device"
        );
        assert!(
            revoked_store
                .hub_cards()
                .local_route_for_authority_refresh(account)
                .unwrap()
                .is_none()
        );
        let union_child = root
            .authorize_device(
                &device,
                endpoint.endpoint_id(),
                GovernanceRefs::new(union_heads.clone()).unwrap(),
                1,
            )
            .unwrap();
        let repaired = initialized
            .repair_initialized_account_recovery(&verified, &union_child, device_binding, 100)
            .unwrap();
        assert_eq!(
            initialized.governance().frontier(account).unwrap(),
            vec![union_child.unsigned.governance_op_id]
        );
        assert_eq!(
            repaired.id_body.governance_heads.as_slice(),
            &[union_child.unsigned.governance_op_id]
        );
        assert_eq!(
            initialized.local_identity().unwrap(),
            Some(original_identity)
        );
        assert!(initialized.pending_account_restore().unwrap().is_none());
        assert_eq!(
            initialized
                .hub_cards()
                .local_route_for_authority_refresh(account)
                .unwrap(),
            Some(old_card.clone())
        );
        drop(initialized);
        let initialized = Store::open(Some(initialized_dir.path())).unwrap();
        assert_eq!(
            initialized.local_identity().unwrap(),
            Some(original_identity)
        );
        assert_eq!(
            initialized
                .governance()
                .get(account, union_child.unsigned.governance_op_id)
                .unwrap()
                .unwrap()
                .unsigned
                .id_body
                .parents
                .as_slice(),
            union_heads.as_slice()
        );
        let retry_dir = tempfile::tempdir().unwrap();
        let retry_store = Store::open(Some(retry_dir.path())).unwrap();
        retry_store.stage_account_restore(&pending).unwrap();
        let finalized = retry_store
            .finalize_account_restore(1, &verified, &child, &activation, device_binding, 100)
            .unwrap();
        let incomplete = retry_store
            .update_account_restore(
                finalized.status.attempt_generation,
                AccountRestoreJournalPhase::Incomplete,
                Some(AccountRestoreJournalReason::MailboxUnavailable),
                None,
                false,
            )
            .unwrap();
        assert!(
            retry_store
                .finalize_account_restore(
                    incomplete.attempt_generation,
                    &verified,
                    &child,
                    &activation,
                    device_binding,
                    101
                )
                .is_err(),
            "activation retry cannot install authority over its historical marker"
        );
        assert_eq!(
            retry_store.local_identity().unwrap(),
            Some(finalized.identity)
        );
        assert_eq!(
            retry_store.pending_account_restore().unwrap(),
            Some(incomplete.clone())
        );
        drop(retry_store);
        let retry_store = Store::open(Some(retry_dir.path())).unwrap();
        assert_eq!(
            retry_store.local_identity().unwrap(),
            Some(finalized.identity)
        );
        assert_eq!(
            retry_store.pending_account_restore().unwrap(),
            Some(incomplete)
        );

        FAIL_AFTER_INSTALL.with(|fail| fail.set(true));
        assert!(
            store
                .finalize_account_restore(1, &verified, &child, &activation, device_binding, 100)
                .is_err()
        );
        assert_eq!(
            store.pending_account_restore().unwrap().unwrap().phase,
            AccountRestoreJournalPhase::Activating
        );
        assert!(
            crate::identity_init::current_identity_marker(&store)
                .unwrap()
                .is_none(),
            "the injected crash precedes marker publication"
        );
        drop(store);
        let store = Store::open(Some(dir.path())).unwrap();
        let identity = store.local_identity().unwrap().unwrap();
        assert_eq!(identity.kind(), crate::LocalIdentityKind::Restored);
        assert_eq!(identity.device_id(), device.device_id());
        assert_eq!(
            store.governance().frontier(account).unwrap(),
            vec![activation.unsigned.governance_op_id]
        );
        assert_eq!(
            store
                .hub_cards()
                .local_route_for_authority_refresh(account)
                .unwrap(),
            Some(old_card)
        );
        assert!(
            store.complete_account_restore(2).is_err(),
            "old signer route is not activation completion"
        );
        let manifest = store
            .manifests()
            .get_trusted(account, identity.manifest_id())
            .unwrap()
            .unwrap();
        let mut new_body = card_body;
        new_body.signer_device_id = device.device_id();
        new_body.signer_public_key = device.signing_key().public_key();
        new_body.iroh_endpoint_id = endpoint.endpoint_id();
        new_body.manifest_id = manifest.manifest_id;
        new_body.manifest_generation = manifest.id_body.generation;
        let new_card = device.sign_hub_card(new_body).unwrap();
        let mut operations = history;
        operations.push(child);
        operations.push(activation);
        let mut catalog = hub_viewbase::ManifestCatalog::new();
        catalog.validate_and_insert(&manifest, &operations).unwrap();
        let trusted = catalog.validated_manifest(manifest.manifest_id).unwrap();
        let verified_card =
            hub_crypto::verify_hub_card(&new_card, &hub_crypto::TestValidatedManifest(&manifest))
                .unwrap();
        store
            .hub_cards()
            .put_current_local_route(&trusted, &verified_card)
            .unwrap();
        let nonce = store.pending_restore_material().unwrap().unwrap().nonce();
        let attempt = crate::mailbox::acquisition::recovery_attempt(&nonce);
        store
            .mailbox()
            .reserve_acquisition_bytes(
                account,
                account,
                crate::mailbox::acquisition::AcquisitionMode::ExplicitRecovery(attempt),
                1000,
                1,
            )
            .unwrap();
        assert!(mailbox_abandon::has_budget(&store, account, attempt));
        let ready = store.complete_account_restore(2).unwrap();
        assert!(!mailbox_abandon::has_budget(&store, account, attempt));
        assert_eq!(ready.phase, AccountRestoreJournalPhase::Ready);
        assert_eq!(ready.attempt_generation, 3);
        assert!(store.pending_restore_material().unwrap().is_none());
        assert!(!crate::identity_init::has_pending_install(&store).unwrap());
        let read = store.database().begin_read().unwrap();
        let raw = read
            .open_table(schema::PENDING_ACCOUNT_RESTORE)
            .unwrap()
            .get(KEY)
            .unwrap()
            .unwrap()
            .value()
            .to_vec();
        drop(read);
        let journal: Journal = postcard::from_bytes(&raw).unwrap();
        assert!(journal.root.is_empty() && journal.device.is_empty());
        // A later normal password reseal changes vault bytes. Ready startup
        // must not reinstall the journal's old encrypted credential copies.
        let root_key = crate::VaultKey::new(account, VaultRecordKind::Root);
        let root_session = store
            .vault()
            .unlock_root_password(root_key, &password, 200)
            .unwrap();
        let replacement_password = VaultPassword::new("restore-finalization-resealed");
        let resealed =
            VaultRecord::seal_root_password(&words, &replacement_password, &mut entropy).unwrap();
        // The public vault reseal API performs the normal revision CAS.
        let expected = store.vault().load(root_key).unwrap();
        store.vault().replace_exact(&expected, &resealed).unwrap();
        drop(root_session);
        drop(store);
        let reopened = Store::open(Some(dir.path())).unwrap();
        assert_eq!(reopened.pending_account_restore().unwrap(), Some(ready));
        assert!(reopened.pending_restore_material().unwrap().is_none());
        assert_eq!(
            reopened
                .vault()
                .load(root_key)
                .unwrap()
                .record()
                .encode()
                .unwrap(),
            resealed.encode().unwrap()
        );
    }

    #[test]
    fn sealed_restore_stages_without_authority_survives_restart_and_rejects_stale_attempts() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let mut entropy = Entropy(20);
        let words = AccountMnemonic::generate(&mut entropy).unwrap();
        let root = words.derive_root_signing_key().unwrap();
        let account = root.account_id();
        let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
        let endpoint = IrohEndpointSecret::generate(&mut entropy).unwrap();
        let password = VaultPassword::new("pending-restore-test");
        let root_vault = VaultRecord::seal_root_password(&words, &password, &mut entropy).unwrap();
        let device_vault =
            VaultRecord::seal_device_password(account, &device, &endpoint, &password, &mut entropy)
                .unwrap();
        let pending = PendingAccountRestore::new(
            root_vault,
            device_vault,
            account,
            device.device_id(),
            1,
            IrohEndpointId::from_bytes([7; 32]),
            [8; 32],
        )
        .unwrap();
        FAIL_AFTER_JOURNAL.with(|fail| fail.set(true));
        assert!(store.stage_account_restore(&pending).is_err());
        assert!(
            !store.vault().has_any_records().unwrap(),
            "the injected crash precedes any vault file"
        );
        assert!(
            store.account_backup().begin(account).is_err(),
            "a staged DB journal excludes creation backup ownership before vault files exist"
        );
        assert!(
            store
                .begin_pairing_attempt(hub_core::ids::PairingSessionId::from_bytes([11; 16]))
                .is_err()
        );
        let authorization = root
            .authorize_device(
                &device,
                IrohEndpointId::from_bytes([7; 32]),
                hub_core::governance::GovernanceRefs::new(vec![]).unwrap(),
                0,
            )
            .unwrap();
        let fresh = crate::InitialIdentity::new(
            pending.root_vault().clone(),
            pending.device_vault().clone(),
            authorization,
        )
        .unwrap();
        assert!(
            store.install_initial_identity(&fresh).is_err(),
            "CREATE cannot race a committed restore with missing vault files"
        );
        let status = store.stage_account_restore(&pending).unwrap();
        assert_eq!(store.stage_account_restore(&pending).unwrap(), status);
        assert!(store.local_identity().unwrap().is_none());
        assert!(store.governance().frontier(account).unwrap().is_empty());
        assert!(
            store
                .manifests()
                .list_trusted_page(account, None, 10)
                .unwrap()
                .manifests
                .is_empty()
        );
        let changed = store
            .update_account_restore(
                1,
                AccountRestoreJournalPhase::Incomplete,
                Some(AccountRestoreJournalReason::MailboxUnavailable),
                Some(1000),
                true,
            )
            .unwrap();
        assert_eq!(changed.attempt_generation, 2);
        assert!(
            store
                .update_account_restore(
                    1,
                    AccountRestoreJournalPhase::AuthorizingDevice,
                    None,
                    None,
                    false
                )
                .is_err()
        );
        assert!(
            store
                .update_account_restore(2, AccountRestoreJournalPhase::Ready, None, None, false)
                .is_err(),
            "status transitions alone cannot authorize readiness"
        );
        let restored = store.pending_restore_material().unwrap().unwrap();
        assert_eq!(
            restored.root_vault().encode().unwrap(),
            pending.root_vault().encode().unwrap()
        );
        assert_eq!(
            restored.device_vault().encode().unwrap(),
            pending.device_vault().encode().unwrap()
        );
        drop(store);
        let reopened = Store::open(Some(dir.path())).unwrap();
        let mut stopped = changed;
        stopped.retrying = false;
        assert_eq!(reopened.pending_account_restore().unwrap(), Some(stopped));
        assert!(reopened.local_identity().unwrap().is_none());
        let mut other = pending.clone();
        other.nonce[0] ^= 1;
        assert!(reopened.stage_account_restore(&other).is_err());
        assert!(reopened.governance().frontier(account).unwrap().is_empty());
        let other_dir = tempfile::tempdir().unwrap();
        let other_store = Store::open(Some(other_dir.path())).unwrap();
        other_store.account_backup().begin(account).unwrap();
        assert!(
            other_store.stage_account_restore(&pending).is_err(),
            "creation backup ownership excludes restore staging symmetrically"
        );
        assert!(other_store.pending_account_restore().unwrap().is_none());
    }

    fn staged_restore(
        store: &Store,
        seed: u8,
    ) -> (PendingAccountRestore, DeviceKeyBundle, IrohEndpointSecret) {
        let mut entropy = Entropy(seed);
        let words = AccountMnemonic::generate(&mut entropy).unwrap();
        let account = words.derive_root_signing_key().unwrap().account_id();
        let device = DeviceKeyBundle::generate(1, &mut entropy).unwrap();
        let endpoint = IrohEndpointSecret::generate(&mut entropy).unwrap();
        let password = VaultPassword::new("abandon-restore-test");
        let pending = PendingAccountRestore::new(
            VaultRecord::seal_root_password(&words, &password, &mut entropy).unwrap(),
            VaultRecord::seal_device_password(account, &device, &endpoint, &password, &mut entropy)
                .unwrap(),
            account,
            device.device_id(),
            device.generation(),
            endpoint.endpoint_id(),
            [seed; 32],
        )
        .unwrap();
        store.stage_account_restore(&pending).unwrap();
        (pending, device, endpoint)
    }

    fn has_finding(store: &Store, state: crate::store_health::StoreTableState) -> bool {
        store
            .table_findings()
            .iter()
            .any(|finding| finding.table == "pending_account_restore" && finding.state == state)
    }

    #[test]
    fn abandoned_restore_drops_journal_and_vaults_and_admits_other_words() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let (pending, _, _) = staged_restore(&store, 40);
        store
            .update_account_restore(
                1,
                AccountRestoreJournalPhase::Incomplete,
                Some(AccountRestoreJournalReason::HistoryNotFound),
                Some(1_000),
                false,
            )
            .unwrap();
        // 0.0.3 review H8: a file picked while waiting for authority staged its DM history.
        store
            .stage_backup_history(&[vec![1; 40], vec![2; 40]])
            .unwrap();
        let dropped = store.abandon_account_restore().unwrap();
        assert_eq!(dropped.nonce(), pending.nonce());
        assert!(store.pending_account_restore().unwrap().is_none());
        assert!(
            !store.has_staged_backup_history().unwrap(),
            "the abandoned restore's DM history goes with it"
        );
        assert!(!store.vault().has_any_records().unwrap());
        assert!(
            store.abandon_account_restore().is_err(),
            "nothing is left to abandon"
        );
        let (other, _, _) = staged_restore(&store, 90);
        assert_ne!(other.status().account_id, pending.status().account_id);
        drop(store);
        let reopened = Store::open(Some(dir.path())).unwrap();
        assert_eq!(
            reopened
                .pending_account_restore()
                .unwrap()
                .map(|status| status.account_id),
            Some(other.status().account_id)
        );
    }

    #[test]
    fn abandon_cut_short_after_vault_removal_reopens_whole_and_abandons_again() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let (pending, _, _) = staged_restore(&store, 41);
        // A backup file staged for this restore (P-ACCOUNT-BACKUP) shares the journal's fate.
        let account = pending.status().account_id;
        let staged_file = |store: &Store| {
            store
                .database()
                .begin_read()
                .unwrap()
                .open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)
                .unwrap()
                .get(account.as_bytes().as_slice())
                .unwrap()
                .is_some()
        };
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::ACCOUNT_BACKUP_ADOPTIONS)
            .unwrap()
            .insert(account.as_bytes().as_slice(), &[1, 2, 3][..])
            .unwrap();
        write.commit().unwrap();
        FAIL_AFTER_ABANDON_VAULTS.with(|fail| fail.set(true));
        assert!(store.abandon_account_restore().is_err());
        drop(store);
        let reopened = Store::open(Some(dir.path())).unwrap();
        assert!(staged_file(&reopened));
        let kept = reopened.pending_restore_material().unwrap().unwrap();
        assert_eq!(kept.nonce(), pending.nonce());
        assert!(
            reopened
                .vault()
                .contains_exact(pending.root_vault())
                .unwrap()
        );
        assert!(
            reopened
                .vault()
                .contains_exact(pending.device_vault())
                .unwrap()
        );
        reopened.abandon_account_restore().unwrap();
        drop(reopened);
        let again = Store::open(Some(dir.path())).unwrap();
        assert!(again.pending_account_restore().unwrap().is_none());
        assert!(!again.vault().has_any_records().unwrap());
        assert!(!staged_file(&again));
    }

    #[test]
    fn installed_restore_cannot_be_abandoned() {
        let fixture = activation_fixture();
        let before = fixture.store.pending_account_restore().unwrap();
        assert!(matches!(
            fixture.store.abandon_account_restore(),
            Err(StoreError::IdentityInitConflict)
        ));
        assert_eq!(fixture.store.pending_account_restore().unwrap(), before);
        assert!(fixture.store.local_identity().unwrap().is_some());
        for kind in [VaultRecordKind::Root, VaultRecordKind::Device] {
            assert!(
                fixture
                    .store
                    .vault()
                    .load(crate::VaultKey::new(fixture.status.account_id, kind))
                    .is_ok()
            );
        }
    }

    #[test]
    fn installed_restore_reseal_while_incomplete_reopens_and_journal_follows_the_vault() {
        let ActivationFixture {
            _dir: dir,
            store,
            device,
            endpoint,
            status,
            ..
        } = activation_fixture();
        let incomplete = store
            .update_account_restore(
                status.attempt_generation,
                AccountRestoreJournalPhase::Incomplete,
                Some(AccountRestoreJournalReason::MailboxUnavailable),
                Some(1_000),
                true,
            )
            .unwrap();
        let account = status.account_id;
        let key = crate::VaultKey::new(account, VaultRecordKind::Device);
        let new_password = VaultPassword::new("resealed-while-incomplete");
        let mut entropy = Entropy(230);
        let resealed = VaultRecord::seal_device_password(
            account,
            &device,
            &endpoint,
            &new_password,
            &mut entropy,
        )
        .unwrap();
        let expected = store.vault().load(key).unwrap();
        store.vault().replace_exact(&expected, &resealed).unwrap();
        drop(store);
        let reopened =
            Store::open(Some(dir.path())).expect("a reseal never stops the store from opening");
        assert!(has_finding(
            &reopened,
            crate::store_health::StoreTableState::Repaired
        ));
        let pending = reopened.pending_restore_material().unwrap().unwrap();
        assert_eq!(
            pending.device_vault().encode().unwrap(),
            resealed.encode().unwrap()
        );
        let mut stopped = incomplete;
        stopped.retrying = false;
        assert_eq!(pending.status(), &stopped);
        let opened = reopened
            .vault()
            .unlock_device_password(key, &new_password, 300)
            .unwrap();
        let binding = opened.opened_binding().unwrap();
        let witness = reopened
            .prepare_account_restore_activation(stopped.attempt_generation, binding)
            .unwrap();
        let activated = reopened
            .consume_account_restore_activation(witness, binding)
            .unwrap();
        assert_eq!(activated.status, stopped);
        drop(reopened);
        let again = Store::open(Some(dir.path())).unwrap();
        assert!(
            !has_finding(&again, crate::store_health::StoreTableState::Repaired),
            "the adopted journal matches the vault on the next open"
        );
    }

    #[test]
    fn staged_restore_with_a_differing_vault_record_opens_degraded_and_can_be_abandoned() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(Some(dir.path())).unwrap();
        let (pending, device, endpoint) = staged_restore(&store, 42);
        let account = pending.status().account_id;
        let key = crate::VaultKey::new(account, VaultRecordKind::Device);
        let mut entropy = Entropy(240);
        let differing = VaultRecord::seal_device_password(
            account,
            &device,
            &endpoint,
            &VaultPassword::new("differing-staged-vault"),
            &mut entropy,
        )
        .unwrap();
        let expected = store.vault().load(key).unwrap();
        store.vault().replace_exact(&expected, &differing).unwrap();
        drop(store);
        let reopened = Store::open(Some(dir.path()))
            .expect("a differing staged vault never stops the store from opening");
        assert!(has_finding(
            &reopened,
            crate::store_health::StoreTableState::Degraded
        ));
        let kept = reopened.pending_restore_material().unwrap().unwrap();
        assert_eq!(
            kept.device_vault().encode().unwrap(),
            pending.device_vault().encode().unwrap(),
            "nothing was installed: the journal keeps its own copy"
        );
        assert_eq!(
            reopened
                .vault()
                .load(key)
                .unwrap()
                .record()
                .encode()
                .unwrap(),
            differing.encode().unwrap()
        );
        reopened.abandon_account_restore().unwrap();
        assert!(reopened.pending_account_restore().unwrap().is_none());
        assert!(!reopened.vault().has_any_records().unwrap());
    }

    /// SD-2: a words restore whose mailbox step has not finished must reopen after a governance
    /// checkpoint pruned the restore's own authorization, as the marker audit already does.
    #[test]
    fn installed_restore_reopens_after_a_checkpoint_pruned_its_authorization() {
        use hub_core::governance::{
            DeviceAuthorizedPayload, GovernanceCheckpointSeenPayload, GovernanceRefs,
        };
        let fixture = activation_fixture();
        let account = fixture.status.account_id;
        let identity = fixture.store.local_identity().unwrap().unwrap();
        let directory = fixture._dir.path().to_path_buf();
        let heads = |store: &Store| {
            let read = store.database().begin_read().unwrap();
            let snapshot = crate::governance::snapshot_in_read(&read, account).unwrap();
            let height = snapshot
                .operations
                .iter()
                .map(|op| op.unsigned.id_body.logical_height)
                .max()
                .unwrap()
                + 1;
            (snapshot.operations, snapshot.frontier, height)
        };
        // The lost old device is removed: the restored device is the only live one.
        let old: DeviceAuthorizedPayload = hub_core::codec::decode_canonical_body(
            fixture.governance[0]
                .unsigned
                .id_body
                .action_payload
                .as_slice(),
        )
        .unwrap();
        let (_, frontier, height) = heads(&fixture.store);
        let revoke = fixture
            .root
            .revoke_device(
                old.device_id,
                old.device_generation,
                0,
                None,
                GovernanceRefs::new(frontier.clone()).unwrap(),
                height,
            )
            .unwrap();
        fixture
            .store
            .governance()
            .append(&revoke, &frontier)
            .unwrap();
        // What hub-app's `checkpoint_after_restore` writes: the root's checkpoint and the
        // restored device's CHECKPOINT_SEEN, which prunes everything below the base.
        let (operations, frontier, height) = heads(&fixture.store);
        let complete = hub_viewbase::validate_complete_governance(account, &operations).unwrap();
        let payload = hub_viewbase::governance_checkpoint_payloads(&complete)
            .unwrap()
            .remove(0);
        let checkpoint = fixture
            .root
            .sign_governance_checkpoint(
                &payload,
                GovernanceRefs::new(frontier.clone()).unwrap(),
                height,
            )
            .unwrap();
        let frontier = fixture
            .store
            .governance()
            .append(&checkpoint, &frontier)
            .unwrap();
        let seen = fixture
            .device
            .signing_key()
            .sign_checkpoint_seen(
                &GovernanceCheckpointSeenPayload {
                    version: hub_core::wire::WireVersion::new(),
                    account_id: account,
                    device_id: fixture.device.device_id(),
                    device_generation: fixture.device.generation(),
                    checkpoint_id: checkpoint.unsigned.governance_op_id,
                    ext: Default::default(),
                },
                GovernanceRefs::new(frontier.clone()).unwrap(),
                height + 1,
            )
            .unwrap();
        fixture.store.governance().append(&seen, &frontier).unwrap();
        assert_eq!(
            fixture
                .store
                .governance()
                .get(account, identity.governance_op_id())
                .unwrap(),
            None,
            "the restore's authorization is pruned below the base"
        );
        // The marker audit accepts the checkpointed identity; the journal is still not Ready.
        assert_eq!(fixture.store.local_identity().unwrap(), Some(identity));
        assert_ne!(
            fixture
                .store
                .pending_account_restore()
                .unwrap()
                .unwrap()
                .phase,
            AccountRestoreJournalPhase::Ready
        );
        drop(fixture.store);
        let reopened = Store::open(Some(&directory)).expect("the store reopens");
        assert_eq!(reopened.local_identity().unwrap(), Some(identity));
    }

    #[test]
    fn restored_identity_with_unverifiable_history_opens_degraded() {
        let ActivationFixture {
            _dir: dir,
            store,
            governance,
            status,
            ..
        } = activation_fixture();
        let identity = store.local_identity().unwrap().unwrap();
        // The restored authorization stays; the history it descends from loses its root.
        let mut parent = status.account_id.as_bytes().to_vec();
        parent.extend_from_slice(governance[0].unsigned.governance_op_id.as_bytes());
        let write = store.database().begin_write().unwrap();
        write
            .open_table(schema::GOVERNANCE)
            .unwrap()
            .remove(parent.as_slice())
            .unwrap();
        write.commit().unwrap();
        drop(store);
        let reopened = Store::open(Some(dir.path()))
            .expect("an unverifiable restored history never stops the store from opening");
        assert_eq!(reopened.local_identity().unwrap(), Some(identity));
        assert_eq!(reopened.local_identity().unwrap(), Some(identity));
        let noted = reopened
            .table_findings()
            .into_iter()
            .filter(|finding| {
                finding.table == "local_identity"
                    && finding.state == crate::store_health::StoreTableState::Degraded
            })
            .count();
        assert_eq!(noted, 1, "noted once however often the identity is read");
    }

    #[test]
    fn restored_identity_audits_an_unchanged_history_once() {
        use std::sync::atomic::Ordering;
        let ActivationFixture {
            _dir,
            store,
            root,
            governance,
            status,
            ..
        } = activation_fixture();
        let audits = || store.restored_history_audits.load(Ordering::Relaxed);
        let identity = store.local_identity().unwrap().unwrap();
        let before = audits();
        for _ in 0..3 {
            assert_eq!(store.local_identity().unwrap(), Some(identity));
        }
        assert_eq!(
            audits(),
            before,
            "an unchanged history is not audited again"
        );

        // An append moves the frontier: the next read audits the new history, once.
        let frontier = store.governance().frontier(status.account_id).unwrap();
        let height = governance
            .iter()
            .filter(|operation| frontier.contains(&operation.unsigned.governance_op_id))
            .map(|operation| operation.unsigned.id_body.logical_height)
            .max()
            .unwrap();
        let added = root
            .authorize_device(
                &DeviceKeyBundle::generate(1, &mut Entropy(200)).unwrap(),
                IrohEndpointId::from_bytes([199; 32]),
                hub_core::governance::GovernanceRefs::new(frontier.clone()).unwrap(),
                height + 1,
            )
            .unwrap();
        store.governance().append(&added, &frontier).unwrap();
        assert_eq!(store.local_identity().unwrap(), Some(identity));
        assert_eq!(store.local_identity().unwrap(), Some(identity));
        assert_eq!(audits(), before + 1);
    }
}
