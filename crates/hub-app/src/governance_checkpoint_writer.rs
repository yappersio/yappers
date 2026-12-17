//! Writes the account's root-signed governance checkpoint where the root is open: at a pairing
//! approval, before the new device's authorization is signed, and after a words restore
//! installed the restored device. The checkpoint closes the account's governance so a device
//! stores what is above it, not the account's whole history.
//!
//! It is written only when due ([`hub_viewbase::governance_checkpoint_due`]): at least as many
//! operations above the current base as the checkpoint restates, so the cost over the account's life stays
//! linear. A failed write changes nothing and never fails the pairing or restore around it.
//!
//! The writing device states that it saw the checkpoint (`CHECKPOINT_SEEN`) in the same write;
//! every other live device states it when the checkpoint reaches it
//! ([`sign_checkpoint_seen_if_due`]). The operations below are dropped only once every live
//! device did. No checkpoint is written while an own device is pending activation: its
//! activation would be concurrent with the checkpoint.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use hub_core::{governance::GovernanceEnvelope, ids::AccountId};
use hub_crypto::{DeviceKeyBundle, RootSigningKey};
use hub_store::Store;
use hub_viewbase::{
    CompleteGovernance, GovernanceReduction, ManifestCatalog, ValidatedGovernanceClosure,
    governance_checkpoint_due, sign_governance_checkpoint, validate_complete_governance,
};

use crate::pairing_authorization::{GovernanceSnapshot, load_current_governance};

#[derive(Debug, thiserror::Error)]
pub(crate) enum GovernanceCheckpointWriteError {
    #[error("the governance snapshot's frontier is not its reduction's heads")]
    FrontierMismatch,
    #[error("the signed checkpoint is not the base of the governance it closes")]
    NotBase,
    #[error("this device is not live in the governance it would checkpoint")]
    NotLive,
    #[error(transparent)]
    Checkpoint(#[from] hub_viewbase::GovernanceCheckpointError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Governance(#[from] hub_viewbase::CompleteGovernanceError),
    #[error(transparent)]
    Manifest(#[from] hub_viewbase::ManifestError),
    #[error(transparent)]
    Catalog(#[from] hub_viewbase::ManifestCatalogError),
    #[error(transparent)]
    Commit(#[from] hub_store::GovernanceManifestCommitError),
}

/// Whether any device generation of `complete` waits for its activation.
fn any_pending(complete: &CompleteGovernance) -> bool {
    complete
        .reduction()
        .devices
        .iter()
        .flat_map(|device| &device.generations)
        .any(|generation| generation.pending)
}

/// `device`'s `CHECKPOINT_SEEN` of `checkpoint` over `heads`, one above `height`.
fn checkpoint_seen(
    device: &DeviceKeyBundle,
    account_id: AccountId,
    checkpoint: hub_core::ids::GovernanceOpId,
    heads: Vec<hub_core::ids::GovernanceOpId>,
    height: u64,
) -> Result<GovernanceEnvelope, GovernanceCheckpointWriteError> {
    let height = height
        .checked_add(1)
        .ok_or(GovernanceCheckpointWriteError::NotBase)?;
    Ok(device.signing_key().sign_checkpoint_seen(
        &hub_core::governance::GovernanceCheckpointSeenPayload {
            version: hub_core::wire::WireVersion::new(),
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            checkpoint_id: checkpoint,
            ext: Default::default(),
        },
        hub_core::governance::GovernanceRefs::new(heads)
            .map_err(|_| GovernanceCheckpointWriteError::NotBase)?,
        height,
    )?)
}

/// The base each account last logged as not yet seen by every live device generation.
static LOGGED_UNSEEN_BASE: std::sync::Mutex<
    std::collections::BTreeMap<AccountId, hub_core::ids::GovernanceOpId>,
> = std::sync::Mutex::new(std::collections::BTreeMap::new());

/// M1: logs once per base checkpoint which live device generations have not stated they saw it,
/// when the next checkpoint is due over it. Until they do, nothing below the base is dropped (a
/// lost device that stays authorized keeps the whole history stored); removing the device ends
/// it.
fn log_unseen_base(complete: &CompleteGovernance) {
    let reduction = complete.reduction();
    let Some(base) = reduction.base_checkpoint else {
        return;
    };
    if reduction.base_unseen_by.is_empty() {
        return;
    }
    {
        // Bounded by the accounts this process holds: one entry per account.
        let mut logged = LOGGED_UNSEEN_BASE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if logged.get(&reduction.account_id) == Some(&base) {
            return;
        }
        logged.insert(reduction.account_id, base);
    }
    tracing::info!(
        account_id = ?reduction.account_id,
        base_checkpoint = ?base,
        unseen_by = ?reduction.base_unseen_by,
        "governance base checkpoint not yet seen by every live device; history below it is kept"
    );
}

/// Writes a checkpoint over exactly `snapshot`'s frontier when one is due, with `device`'s
/// statement that it saw it. `Ok(true)` when it was written; the store refuses it when the
/// durable frontier moved since `snapshot`.
pub(crate) fn write_checkpoint_if_due(
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    store: &Store,
    snapshot: &GovernanceSnapshot,
) -> Result<bool, GovernanceCheckpointWriteError> {
    let reduction = snapshot.complete().reduction();
    if !governance_checkpoint_due(snapshot.complete()) || any_pending(snapshot.complete()) {
        return Ok(false);
    }
    if reduction.governance_heads != snapshot.frontier() {
        return Err(GovernanceCheckpointWriteError::FrontierMismatch);
    }
    log_unseen_base(snapshot.complete());
    let account_id = reduction.account_id;
    let parts = sign_governance_checkpoint(root, snapshot.complete())?;
    let (first, last) = match (parts.first(), parts.last()) {
        (Some(first), Some(last)) => (first.unsigned.governance_op_id, last),
        _ => return Err(GovernanceCheckpointWriteError::NotBase),
    };
    let seen = checkpoint_seen(
        device,
        account_id,
        last.unsigned.governance_op_id,
        vec![last.unsigned.governance_op_id],
        last.unsigned.id_body.logical_height,
    )?;
    let mut candidate = snapshot.operations().to_vec();
    candidate.extend(parts.iter().cloned());
    candidate.push(seen.clone());
    candidate.sort_by_key(|operation| operation.unsigned.governance_op_id);
    let complete = validate_complete_governance(account_id, &candidate)?;
    if complete.reduction().base_checkpoint != Some(first) {
        return Err(GovernanceCheckpointWriteError::NotBase);
    }
    if complete.reduction().accepted.len() != candidate.len() {
        return Err(GovernanceCheckpointWriteError::NotLive);
    }
    let manifest = complete.authority_snapshot()?.manifest().clone();
    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(&manifest, &candidate)?;
    let validated = catalog
        .validated_manifest(manifest.manifest_id)
        .ok_or(GovernanceCheckpointWriteError::NotBase)?;
    store.append_governance_checkpoint_with_manifest(
        &parts,
        &seen,
        snapshot.frontier(),
        &validated,
    )?;
    Ok(true)
}

/// Signs and appends `device`'s `CHECKPOINT_SEEN` of the account's newest checkpoint when the
/// account's governance holds one this device generation is live under and has not yet stated
/// (over the newest only, when several arrived together). `Ok(true)` when one was appended.
/// Idempotent: a generation with a checkpoint seen, or an authorization, above the newest
/// checkpoint signs nothing.
/// The frontier each (account, device generation) last found owing no checkpoint seen at: a
/// reconcile over the same frontier owes none again, so it skips the governance load and
/// reduction (m5). A frontier is content-addressed, so the verdict depends on it alone.
type SeenVerdicts = std::collections::BTreeMap<
    (AccountId, hub_core::ids::DeviceId, u32),
    Vec<hub_core::ids::GovernanceOpId>,
>;
static NOT_DUE_AT: std::sync::Mutex<SeenVerdicts> = std::sync::Mutex::new(SeenVerdicts::new());

#[cfg(test)]
thread_local! {
    /// Test counter: governance loads [`sign_checkpoint_seen_if_due`] ran on this thread.
    pub(crate) static SEEN_DUE_LOADS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(crate) fn sign_checkpoint_seen_if_due(
    store: &Store,
    device: &DeviceKeyBundle,
    account_id: AccountId,
) -> Result<bool, GovernanceCheckpointWriteError> {
    let key = (account_id, device.device_id(), device.generation());
    let frontier = store
        .governance()
        .frontier(account_id)
        .map_err(|_| GovernanceCheckpointWriteError::FrontierMismatch)?;
    let verdicts = || {
        NOT_DUE_AT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    if verdicts().get(&key) == Some(&frontier) {
        return Ok(false);
    }
    #[cfg(test)]
    SEEN_DUE_LOADS.with(|loads| loads.set(loads.get() + 1));
    let snapshot = load_current_governance(store, account_id)
        .map_err(|_| GovernanceCheckpointWriteError::FrontierMismatch)?;
    let Some(seen) = checkpoint_seen_due(device, &snapshot)? else {
        let mut verdicts = verdicts();
        // Bounded by the devices this process runs: one entry per account device generation.
        verdicts.insert(key, snapshot.frontier().to_vec());
        return Ok(false);
    };
    let mut candidate = snapshot.operations().to_vec();
    candidate.push(seen.clone());
    candidate.sort_by_key(|operation| operation.unsigned.governance_op_id);
    let complete = validate_complete_governance(account_id, &candidate)?;
    if !complete
        .reduction()
        .accepted
        .iter()
        .any(|node| node.governance_op_id == seen.unsigned.governance_op_id)
    {
        return Err(GovernanceCheckpointWriteError::NotLive);
    }
    let manifest = complete.authority_snapshot()?.manifest().clone();
    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(&manifest, &candidate)?;
    let validated = catalog
        .validated_manifest(manifest.manifest_id)
        .ok_or(GovernanceCheckpointWriteError::NotBase)?;
    store.append_governance_with_manifest(&seen, snapshot.frontier(), &validated)?;
    Ok(true)
}

/// `start` and every operation of `operations` that descends from it.
fn descendants_and_self(
    operations: &[GovernanceEnvelope],
    start: hub_core::ids::GovernanceOpId,
) -> std::collections::BTreeSet<hub_core::ids::GovernanceOpId> {
    let mut sorted = operations.iter().collect::<Vec<_>>();
    sorted.sort_by_key(|operation| operation.unsigned.id_body.logical_height);
    let mut above = std::collections::BTreeSet::from([start]);
    for operation in sorted {
        if operation
            .unsigned
            .id_body
            .parents
            .as_slice()
            .iter()
            .any(|parent| above.contains(parent))
        {
            above.insert(operation.unsigned.governance_op_id);
        }
    }
    above
}

/// The checkpoint seen `device` owes `snapshot`'s newest checkpoint, if any.
fn checkpoint_seen_due(
    device: &DeviceKeyBundle,
    snapshot: &GovernanceSnapshot,
) -> Result<Option<GovernanceEnvelope>, GovernanceCheckpointWriteError> {
    use hub_core::{
        codec::decode_canonical_body,
        governance::{GovernanceCheckpointPayload, GovernanceCheckpointSeenPayload},
        wire::GovernanceActionKind,
    };
    let reduction = snapshot.complete().reduction();
    let live = reduction
        .devices
        .iter()
        .filter(|candidate| candidate.device_id == device.device_id())
        .flat_map(|candidate| &candidate.generations)
        .find(|generation| {
            generation.device_generation == device.generation()
                && (generation.active || generation.pending)
        });
    let Some(live) = live else {
        return Ok(None);
    };
    let accepted = reduction
        .accepted
        .iter()
        .map(|node| node.governance_op_id)
        .collect::<std::collections::BTreeSet<_>>();
    // The newest whole checkpoint: the highest last part, the smallest id on a tie.
    let newest = snapshot
        .operations()
        .iter()
        .filter(|operation| {
            accepted.contains(&operation.unsigned.governance_op_id)
                && operation.unsigned.id_body.action_kind == GovernanceActionKind::CHECKPOINT
                && decode_canonical_body::<GovernanceCheckpointPayload>(
                    operation.unsigned.id_body.action_payload.as_slice(),
                )
                .is_ok_and(|payload| !payload.more_parts)
        })
        .min_by_key(|operation| {
            (
                std::cmp::Reverse(operation.unsigned.id_body.logical_height),
                operation.unsigned.governance_op_id,
            )
        });
    let Some(newest) = newest else {
        return Ok(None);
    };
    let checkpoint = newest.unsigned.governance_op_id;
    let above = descendants_and_self(snapshot.operations(), checkpoint);
    let stated = live
        .selected_authorization_id
        .is_some_and(|authorization| above.contains(&authorization))
        || snapshot.operations().iter().any(|operation| {
            above.contains(&operation.unsigned.governance_op_id)
                && operation.unsigned.id_body.action_kind == GovernanceActionKind::CHECKPOINT_SEEN
                && decode_canonical_body::<GovernanceCheckpointSeenPayload>(
                    operation.unsigned.id_body.action_payload.as_slice(),
                )
                .is_ok_and(|payload| {
                    payload.device_id == device.device_id()
                        && payload.device_generation == device.generation()
                })
        });
    if stated {
        return Ok(None);
    }
    let height = reduction
        .accepted
        .iter()
        .filter(|node| snapshot.frontier().contains(&node.governance_op_id))
        .map(|node| node.logical_height)
        .max()
        .ok_or(GovernanceCheckpointWriteError::FrontierMismatch)?;
    checkpoint_seen(
        device,
        reduction.account_id,
        checkpoint,
        snapshot.frontier().to_vec(),
        height,
    )
    .map(Some)
}

/// Checks that a replacement retains the known frontier and exact removal evidence.
/// An identical valid history is sufficient for a newer record of the same store.
#[cfg(test)]
fn recovery_history_covers(
    account_id: AccountId,
    first: &[GovernanceEnvelope],
    fresh: &[GovernanceEnvelope],
) -> bool {
    let (Ok(first), Ok(fresh)) = (
        ValidatedGovernanceClosure::validate(account_id, first.iter().cloned()),
        ValidatedGovernanceClosure::validate(account_id, fresh.iter().cloned()),
    ) else {
        return false;
    };
    retains_recovery_history(&first, &fresh)
}

/// Checks ancestry and exact removal coverage in already reduced histories.
pub(crate) fn retains_recovery_history(
    first: &ValidatedGovernanceClosure,
    fresh: &ValidatedGovernanceClosure,
) -> bool {
    if first.operations() == fresh.operations() {
        return true;
    }
    let prior = first.complete_governance().reduction();
    let next = fresh.complete_governance().reduction();
    let index: HashMap<_, _> = fresh
        .operations()
        .iter()
        .map(|op| (op.unsigned.governance_op_id, op))
        .collect();
    if first.operations().iter().any(|op| {
        index
            .get(&op.unsigned.governance_op_id)
            .is_some_and(|fresh| *fresh != op)
    }) {
        return false;
    }
    let mut ancestors = HashSet::new();
    let mut pending = next.governance_heads.clone();
    while let Some(id) = pending.pop() {
        if ancestors.insert(id)
            && let Some(op) = index.get(&id)
        {
            pending.extend(op.unsigned.id_body.parents.as_slice());
        }
    }
    if !prior
        .governance_heads
        .iter()
        .all(|id| ancestors.contains(id))
        || !retains_removals(prior, next)
    {
        return false;
    }
    if first
        .operations()
        .iter()
        .all(|op| index.contains_key(&op.unsigned.governance_op_id))
    {
        return true;
    }
    // Verify a pruned checkpoint with the known history present, including its
    // signed coverage commitment and device table, through the shared reducer.
    first.union(fresh).is_ok_and(|closure| {
        let combined = closure.complete_governance().reduction();
        combined.rejected.is_empty()
            && combined.governance_heads == next.governance_heads
            && combined.accepted_digest == next.accepted_digest
    })
}

/// Proves a pruned replacement against parents from the complete gathered closure.
pub(crate) fn retains_recovery_history_in(
    prior: &ValidatedGovernanceClosure,
    next: &ValidatedGovernanceClosure,
    gathered: &ValidatedGovernanceClosure,
) -> bool {
    if retains_recovery_history(prior, next) {
        return true;
    }
    if !retains_removals(
        prior.complete_governance().reduction(),
        next.complete_governance().reduction(),
    ) {
        return false;
    }
    let index: HashMap<_, _> = gathered
        .operations()
        .iter()
        .map(|op| (op.unsigned.governance_op_id, op))
        .collect();
    if !prior
        .operations()
        .iter()
        .chain(next.operations())
        .all(|op| index.get(&op.unsigned.governance_op_id) == Some(&op))
    {
        return false;
    }
    let mut pending = next
        .complete_governance()
        .reduction()
        .governance_heads
        .clone();
    let mut ancestors = HashSet::new();
    while let Some(id) = pending.pop() {
        if ancestors.insert(id)
            && let Some(operation) = index.get(&id)
        {
            pending.extend(operation.unsigned.id_body.parents.as_slice());
        }
    }
    prior
        .complete_governance()
        .reduction()
        .governance_heads
        .iter()
        .all(|head| ancestors.contains(head))
}

fn retains_removals(prior: &GovernanceReduction, next: &GovernanceReduction) -> bool {
    retains_all_removals(std::iter::once(prior), next)
}

pub(crate) fn retains_all_removals<'a>(
    mut priors: impl Iterator<Item = &'a GovernanceReduction>,
    next: &GovernanceReduction,
) -> bool {
    let removals: HashSet<_> = next
        .removed_generations
        .iter()
        .flat_map(|(id, generations)| generations.iter().map(move |generation| (id, generation)))
        .collect();
    let mut freezes = HashMap::new();
    let mut restatements = HashMap::new();
    for device in &next.devices {
        for generation in &device.generations {
            for freeze in &generation.freezes {
                freezes.insert(
                    (
                        device.device_id,
                        generation.device_generation,
                        freeze.governance_op_id,
                    ),
                    freeze,
                );
            }
            for restatement in &generation.restatements {
                restatements.insert(
                    (
                        device.device_id,
                        generation.device_generation,
                        restatement.freeze.governance_op_id,
                    ),
                    restatement,
                );
            }
        }
    }
    priors.all(|prior| {
        prior.removed_generations.iter().all(|(id, generations)| {
            generations
                .iter()
                .all(|generation| removals.contains(&(id, generation)))
        }) && prior.devices.iter().all(|device| {
            device.generations.iter().all(|generation| {
                generation.freezes.iter().all(|freeze| {
                    freezes.get(&(
                        device.device_id,
                        generation.device_generation,
                        freeze.governance_op_id,
                    )) == Some(&freeze)
                }) && generation.restatements.iter().all(|restatement| {
                    restatements.get(&(
                        device.device_id,
                        generation.device_generation,
                        restatement.freeze.governance_op_id,
                    )) == Some(&restatement)
                })
            })
        })
    })
}

/// m2: which of the `fetched` closures refuses an authorization signed over `chosen`'s heads
/// because it pruned them. The candidate must prove descent and retain removals.
#[cfg(test)]
fn pruned_past(
    account_id: AccountId,
    chosen: &[GovernanceEnvelope],
    fetched: &[&[GovernanceEnvelope]],
) -> Option<usize> {
    let chosen = ValidatedGovernanceClosure::validate(account_id, chosen.iter().cloned()).ok()?;
    let prior = chosen.complete_governance().reduction();
    let mut best: Option<(usize, usize)> = None;
    for (index, operations) in fetched.iter().enumerate() {
        let Ok(closure) =
            ValidatedGovernanceClosure::validate(account_id, operations.iter().cloned())
        else {
            continue;
        };
        let reduction = closure.complete_governance().reduction();
        if reduction.base_checkpoint.is_some()
            && reduction.below_base(&prior.governance_heads)
            && retains_recovery_history(&chosen, &closure)
            && best.is_none_or(|(_, count)| reduction.accepted_count > count)
        {
            best = Some((index, reduction.accepted_count));
        }
    }
    best.map(|(index, _)| index)
}

/// After a words restore installed this device: closes the account's governance when due,
/// then rebuilds the account's current authority over it. A failure is logged and changes
/// nothing; the restore stands either way.
pub(crate) fn checkpoint_after_restore(
    app: &Arc<crate::HubApp>,
    root: &RootSigningKey,
    device: &DeviceKeyBundle,
    account_id: AccountId,
) {
    let written = load_current_governance(app.store(), account_id)
        .map_err(|error| error.to_string())
        .and_then(|snapshot| {
            write_checkpoint_if_due(root, device, app.store(), &snapshot)
                .map_err(|error| error.to_string())
        });
    match written {
        Ok(true) => {
            if let Err(error) = app.rebuild_current_account_authority(account_id) {
                tracing::warn!(%error, "restore: authority rebuild after the checkpoint deferred");
            }
        }
        Ok(false) => {}
        Err(error) => tracing::info!(%error, "restore: no governance checkpoint was written"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        governance::GovernanceRefs,
        ids::{GovernanceOpId, IrohEndpointId},
    };
    use hub_crypto::{AccountMnemonic, EntropyError, EntropySource};

    const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon \
                            abandon abandon abandon about";

    struct Pattern(u8);
    impl EntropySource for Pattern {
        fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
            destination.fill(self.0);
            self.0 = self.0.wrapping_add(1);
            Ok(())
        }
    }

    fn root() -> RootSigningKey {
        AccountMnemonic::import(MNEMONIC)
            .unwrap()
            .derive_root_signing_key()
            .unwrap()
    }

    fn device(seed: u8) -> DeviceKeyBundle {
        DeviceKeyBundle::generate(1, &mut Pattern(seed)).unwrap()
    }

    fn ids(operations: &[GovernanceEnvelope]) -> Vec<GovernanceOpId> {
        operations
            .iter()
            .map(|operation| operation.unsigned.governance_op_id)
            .collect()
    }

    /// `count` authorize + revoke cycles of other devices over `history`'s heads.
    fn extend(root: &RootSigningKey, history: &mut Vec<GovernanceEnvelope>, count: u8, seed: u8) {
        for marker in 0..count {
            let complete = validate_complete_governance(root.account_id(), history).unwrap();
            let heads = complete.reduction().governance_heads.clone();
            let height = history
                .iter()
                .map(|operation| operation.unsigned.id_body.logical_height)
                .max()
                .unwrap()
                + 1;
            let other = device(seed.wrapping_add(marker));
            let authorize = root
                .authorize_device(
                    &other,
                    IrohEndpointId::from_bytes([marker.wrapping_add(seed); 32]),
                    GovernanceRefs::new(heads).unwrap(),
                    height,
                )
                .unwrap();
            let revoke = root
                .revoke_device(
                    other.device_id(),
                    1,
                    0,
                    None,
                    GovernanceRefs::new(vec![authorize.unsigned.governance_op_id]).unwrap(),
                    height + 1,
                )
                .unwrap();
            history.push(authorize);
            history.push(revoke);
        }
    }

    /// F2: a words restore read a stale source, then -- in the re-read before its commit -- a
    /// fresher one rooted at a checkpoint the account's devices wrote meanwhile and pruned
    /// below. The commit selects the re-read, so the authorization descends from that
    /// checkpoint and a pruned device merges it; one over the stale heads is refused there.
    #[test]
    fn a_restore_that_reread_a_newer_checkpoint_authorizes_over_it() {
        let root = root();
        let account = root.account_id();
        let live = device(1);
        let mut stale = vec![
            root.authorize_device(
                &live,
                IrohEndpointId::from_bytes([1; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap(),
        ];
        extend(&root, &mut stale, 2, 10);
        let mut moved = stale.clone();
        extend(&root, &mut moved, 2, 20);
        let complete = validate_complete_governance(account, &moved).unwrap();
        let parts = sign_governance_checkpoint(&root, &complete).unwrap();
        let last = parts.last().unwrap();
        let seen = checkpoint_seen(
            &live,
            account,
            last.unsigned.governance_op_id,
            vec![last.unsigned.governance_op_id],
            last.unsigned.id_body.logical_height,
        )
        .unwrap();
        let mut fresh = parts.clone();
        fresh.push(seen);

        // A device that dropped everything below the checkpoint.
        let directory = tempfile::tempdir().unwrap();
        let pruned = Store::open(Some(directory.path())).unwrap();
        let fresh_complete = validate_complete_governance(account, &fresh).unwrap();
        let fresh_heads = fresh_complete.reduction().governance_heads.clone();
        pruned
            .governance()
            .merge_closure(&fresh, &fresh_heads)
            .unwrap();

        // The intermediate closure opens the checkpoint's signed ancestry.
        assert!(recovery_history_covers(account, &moved, &fresh));
        assert!(!recovery_history_covers(account, &stale, &fresh));
        assert!(!recovery_history_covers(account, &fresh, &stale));
        assert!(recovery_history_covers(account, &fresh, &fresh));

        let restored = device(90);
        let authorize = |operations: &[GovernanceEnvelope]| {
            let complete = validate_complete_governance(account, operations).unwrap();
            let height = complete
                .reduction()
                .accepted
                .iter()
                .map(|node| node.logical_height)
                .max()
                .unwrap()
                + 1;
            root.authorize_device(
                &restored,
                IrohEndpointId::from_bytes([90; 32]),
                GovernanceRefs::new(complete.reduction().governance_heads.clone()).unwrap(),
                height,
            )
            .unwrap()
        };
        // Over the stale read (the old behaviour) the pruned device cannot merge it.
        assert!(
            pruned
                .governance()
                .append(&authorize(&stale), &fresh_heads)
                .is_err()
        );
        pruned
            .governance()
            .append(&authorize(&fresh), &fresh_heads)
            .unwrap();
        assert!(ids(&stale).iter().all(|id| !fresh_heads.contains(id)));
    }

    /// The closure of `history` pruned below a checkpoint over all of it that `live` saw.
    fn pruned_closure(
        root: &RootSigningKey,
        live: &DeviceKeyBundle,
        history: &[GovernanceEnvelope],
    ) -> Vec<GovernanceEnvelope> {
        let complete = validate_complete_governance(root.account_id(), history).unwrap();
        let mut parts = sign_governance_checkpoint(root, &complete).unwrap();
        let last = parts.last().unwrap();
        let seen = checkpoint_seen(
            live,
            root.account_id(),
            last.unsigned.governance_op_id,
            vec![last.unsigned.governance_op_id],
            last.unsigned.id_body.logical_height,
        )
        .unwrap();
        parts.push(seen);
        parts
    }

    /// m2: a friend's copy pruned below a newer checkpoint than the selected heads refuses an
    /// authorization over them (its parents are pruned there); the restore picks the newest such
    /// copy and signs over its heads, which a device pruned to it merges. A copy holding the
    /// selected heads' history in full, or the selected closure itself, refuses nothing.
    #[test]
    fn a_restore_signs_over_a_friend_copy_pruned_past_the_selected_heads() {
        let root = root();
        let account = root.account_id();
        let live = device(1);
        let mut stale = vec![
            root.authorize_device(
                &live,
                IrohEndpointId::from_bytes([1; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap(),
        ];
        extend(&root, &mut stale, 2, 10);
        let older_pruned = pruned_closure(&root, &live, &stale);
        let mut moved = stale.clone();
        extend(&root, &mut moved, 2, 20);
        let newer = pruned_closure(&root, &live, &moved);
        let mut newest_full = moved.clone();
        extend(&root, &mut newest_full, 1, 30);
        let newest = pruned_closure(&root, &live, &newest_full);

        let fetched: [&[GovernanceEnvelope]; 4] = [&stale, &older_pruned, &newer, &newest];
        assert_eq!(pruned_past(account, &stale, &fetched), Some(1));
        assert_eq!(pruned_past(account, &newest, &fetched), None);
        // A full copy holds the selected heads' past; it prunes nothing.
        assert_eq!(pruned_past(account, &stale, &[&newest_full]), None);
        // Even a copy pruned at the stale heads themselves dropped them: an authorization over
        // them would be concurrent with its checkpoint.
        assert_eq!(pruned_past(account, &stale, &[&older_pruned]), Some(0));

        let directory = tempfile::tempdir().unwrap();
        let pruned = Store::open(Some(directory.path())).unwrap();
        let heads = validate_complete_governance(account, &older_pruned)
            .unwrap()
            .reduction()
            .governance_heads
            .clone();
        pruned
            .governance()
            .merge_closure(&older_pruned, &heads)
            .unwrap();
        let restored = device(90);
        let authorize = |operations: &[GovernanceEnvelope]| {
            let complete = validate_complete_governance(account, operations).unwrap();
            let height = complete
                .reduction()
                .accepted
                .iter()
                .map(|node| node.logical_height)
                .max()
                .unwrap()
                + 1;
            root.authorize_device(
                &restored,
                IrohEndpointId::from_bytes([90; 32]),
                GovernanceRefs::new(complete.reduction().governance_heads.clone()).unwrap(),
                height,
            )
            .unwrap()
        };
        assert!(
            pruned
                .governance()
                .append(&authorize(&stale), &heads)
                .is_err()
        );
        pruned
            .governance()
            .append(&authorize(&older_pruned), &heads)
            .unwrap();
    }

    #[test]
    fn floor_003_longer_branch_cannot_erase_known_removal() {
        let root = root();
        let live = device(1);
        let genesis = root
            .authorize_device(
                &live,
                IrohEndpointId::from_bytes([1; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap();
        let mut s12 = vec![genesis.clone()];
        let mut s11 = vec![genesis];
        extend(&root, &mut s12, 1, 10);
        extend(&root, &mut s11, 3, 20);
        let account = root.account_id();
        assert!(s11.len() > s12.len());
        assert!(!recovery_history_covers(account, &s12, &s11));
        let fork = pruned_closure(&root, &live, &s11);
        assert!(!recovery_history_covers(account, &s12, &fork));
        assert_eq!(pruned_past(account, &s12, &[&fork]), None);
    }

    #[test]
    fn floor_003_removal_coverage_compares_the_cutoff_even_with_the_same_ids() {
        let root = root();
        let live = device(1);
        let mut history = vec![
            root.authorize_device(
                &live,
                IrohEndpointId::from_bytes([1; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap(),
        ];
        extend(&root, &mut history, 1, 10);
        let closed = validate_complete_governance(root.account_id(), &history).unwrap();
        let prior = closed.reduction();
        let mut changed = prior.clone();
        let removal = changed
            .devices
            .iter_mut()
            .flat_map(|device| &mut device.generations)
            .flat_map(|generation| &mut generation.freezes)
            .next()
            .unwrap();
        removal.revoked_at_ms += 1;
        assert_eq!(prior.governance_heads, changed.governance_heads);
        assert_eq!(prior.removed_generations, changed.removed_generations);
        assert!(!retains_removals(prior, &changed));
    }

    /// The words-restore wiring's writer: over a long own history it closes the governance with
    /// a checkpoint the restored (only live) device saw, and the history below it is dropped.
    #[test]
    fn the_restore_writer_closes_a_long_history() {
        let root = root();
        let account = root.account_id();
        let live = device(1);
        let mut history = vec![
            root.authorize_device(
                &live,
                IrohEndpointId::from_bytes([1; 32]),
                GovernanceRefs::new(Vec::new()).unwrap(),
                0,
            )
            .unwrap(),
        ];
        extend(&root, &mut history, 40, 30);
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(crate::HubApp::open(Some(directory.path())).unwrap());
        let heads = validate_complete_governance(account, &history)
            .unwrap()
            .reduction()
            .governance_heads
            .clone();
        app.store()
            .governance()
            .merge_closure(&history, &heads)
            .unwrap();

        checkpoint_after_restore(&app, &root, &live, account);

        let snapshot = load_current_governance(app.store(), account).unwrap();
        assert!(snapshot.complete().reduction().base_checkpoint.is_some());
        assert!(snapshot.operations().len() < history.len());
        // Idempotent: nothing is due right after the checkpoint.
        checkpoint_after_restore(&app, &root, &live, account);
        let again = load_current_governance(app.store(), account).unwrap();
        assert_eq!(again.frontier(), snapshot.frontier());
    }
}
