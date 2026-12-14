//! Inactive bounded epoch-input preparation; NOT readable-reference/ACL/custody
//! proof. No producer, GET, byte ownership, or automatic cold actor load.
use super::{ScopedRoomError, ScopedRoomUseCases, governance, index};
use hub_core::{
    ids::{AccountId, ChannelKeyEpochId, DeviceId},
    room_scoped_operation::SignedRoomScopedOperation,
    room_scoped_support::RoomScopedSupportOperation,
    wire::WireVersion,
};
use hub_crypto::{ChannelEpochKey, DeviceKeyBundle};
use hub_room::{AcceptedRoomAccountAuthority, ScopedChannelKeyEpoch};
use hub_store::{MirrorBookkeepingError, MirrorCustodySourceSnapshot};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
const CAP: usize = hub_core::peer_governance_exchange::MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES;
#[derive(Debug, thiserror::Error)]
pub(super) enum MirrorGrantPreparationError {
    #[error(transparent)]
    Room(#[from] ScopedRoomError),
    #[error(transparent)]
    Source(#[from] MirrorBookkeepingError),
}

/// Complete raw prefix under one source capture, never a permission to retain.
/// Private fields prohibit incomplete/cancelled pages from becoming prepared.
pub(super) struct PreparedMirrorEpochGrants {
    actor: governance::MirrorActorRead,
    source: MirrorCustodySourceSnapshot,
    setting_epoch: u64,
    // Inactive single-epoch grants, read only by the test-only single-epoch opener.
    #[cfg_attr(not(test), allow(dead_code))]
    epoch: ScopedChannelKeyEpoch,
    epochs: Vec<ScopedChannelKeyEpoch>,
    wait_owner: bool,
    device: DeviceId,
    generation: u32,
    accounts: BTreeSet<AccountId>,
    operations: Vec<SignedRoomScopedOperation>,
    grants: Vec<index::CountedKeyGrant>,
    evidence_bytes: usize,
}
impl PreparedMirrorEpochGrants {
    pub(super) fn source(&self) -> &MirrorCustodySourceSnapshot {
        &self.source
    }
    pub(super) fn actor(&self) -> &governance::MirrorActorRead {
        &self.actor
    }
    pub(super) fn evidence_bytes(&self) -> usize {
        self.evidence_bytes
    }
}
impl ScopedRoomUseCases {
    /// Consumes/releases the owner BEFORE paging, decoding, authority or key work.
    /// Requires an already witnessed warm actor. Existing cold preparation is
    /// deliberately not called here; no unbounded grant scan or product count cap.
    // Inactive single-epoch mirror grant preparation, kept only for its proof tests.
    #[cfg(test)]
    pub(super) fn prepare_mirror_epoch_grants(
        &self,
        held: governance::RoomLock<'_>,
        actor: governance::MirrorActorRead,
        setting_epoch: u64,
        epoch_id: ChannelKeyEpochId,
        device: &DeviceKeyBundle,
        cancelled: &AtomicBool,
    ) -> Result<Option<PreparedMirrorEpochGrants>, MirrorGrantPreparationError> {
        self.prepare_mirror_keys_with_originals(
            held,
            actor,
            setting_epoch,
            &[epoch_id],
            device,
            cancelled,
            Vec::new(),
            CAP,
            false,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Key preparation keeps the captured governance actor, setting, original operations and byte budget together."
    )]
    pub(super) fn prepare_mirror_keys_with_originals(
        &self,
        held: governance::RoomLock<'_>,
        actor: governance::MirrorActorRead,
        setting_epoch: u64,
        epoch_ids: &[ChannelKeyEpochId],
        device: &DeviceKeyBundle,
        cancelled: &AtomicBool,
        originals: Vec<(SignedRoomScopedOperation, usize)>,
        byte_budget: usize,
        wait_owner: bool,
    ) -> Result<Option<PreparedMirrorEpochGrants>, MirrorGrantPreparationError> {
        let cap = byte_budget.min(CAP);
        let source = actor.source().clone();
        let target = source.target();
        let current = governance::mirror_actor_read_held(&self.app, &held, source.clone())?;
        let valid = current
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current.state(), actor.state()));
        let mut epochs = Vec::new();
        for id in epoch_ids {
            if epochs
                .iter()
                .any(|epoch: &ScopedChannelKeyEpoch| epoch.epoch_id == *id)
            {
                continue;
            }
            let Some(epoch) = actor
                .state()
                .channel_key_epoch_by_id(target.channel_id, *id)
                .cloned()
            else {
                drop(held);
                return Ok(None);
            };
            epochs.push(epoch);
        }
        drop(held);
        if !valid
            || cancelled.load(Ordering::Relaxed)
            || self.local_account_id()? != target.local_account_id
        {
            return Ok(None);
        }
        let Some(epoch) = epochs.first().cloned() else {
            return Ok(None);
        };
        let base_bytes = source.evidence_bytes();
        let mut used = originals
            .iter()
            .try_fold(0usize, |sum, (_, bytes)| sum.checked_add(*bytes))
            .ok_or(MirrorBookkeepingError::EvidenceLimit)?;
        let mut accounts = BTreeSet::from([target.local_account_id]);
        let mut operations = Vec::new();
        for (operation, _) in originals {
            accounts.insert(operation.unsigned.id_body.author_account_id);
            operations.push(operation);
        }
        let mut grants = Vec::new();
        let selected_ids: BTreeSet<_> = epochs
            .iter()
            .flat_map(|epoch| {
                std::iter::once(epoch.epoch_id).chain(epoch.audience.map(|binding| binding.epoch))
            })
            .collect();
        for epoch_id in selected_ids {
            let mut after = None;
            loop {
                if cancelled.load(Ordering::Relaxed) {
                    return Ok(None);
                }
                let remaining = cap
                    .checked_sub(base_bytes + used)
                    .ok_or(MirrorBookkeepingError::EvidenceLimit)?;
                let page = self.app.store().mirror_key_grant_page(
                    &source,
                    setting_epoch,
                    epoch_id,
                    device.device_id(),
                    after.as_ref(),
                    remaining,
                )?;
                used = used
                    .checked_add(page.evidence_bytes())
                    .ok_or(MirrorBookkeepingError::EvidenceLimit)?;
                for row in &page.rows {
                    if cancelled.load(Ordering::Relaxed) {
                        return Ok(None);
                    }
                    let Some((scope, seal)) = index::mirror_grant_source(
                        row,
                        actor.state(),
                        epoch_id,
                        target.local_account_id,
                        device.device_id(),
                        device.generation(),
                    )?
                    else {
                        continue;
                    };
                    let remaining = cap
                        .checked_sub(base_bytes + used)
                        .ok_or(MirrorBookkeepingError::EvidenceLimit)?;
                    let Some((operation, bytes)) =
                        self.app.store().mirror_key_grant_source_operation(
                            &source,
                            setting_epoch,
                            scope,
                            seal,
                            remaining,
                        )?
                    else {
                        return Ok(None);
                    };
                    used = used
                        .checked_add(bytes)
                        .ok_or(MirrorBookkeepingError::EvidenceLimit)?;
                    let grant = index::mirror_grant_from_source(
                        row,
                        actor.state(),
                        epoch_id,
                        target.local_account_id,
                        device.device_id(),
                        device.generation(),
                        target.channel_id,
                        &operation,
                    )?;
                    accounts.insert(operation.unsigned.id_body.author_account_id);
                    accounts.insert(grant.grant.grantor_account_id());
                    operations.push(operation);
                    grants.push(grant);
                }
                if !page.has_more {
                    break;
                }
                after = page.after;
                if after.is_none() {
                    return Err(MirrorBookkeepingError::Corrupt.into());
                }
            }
        }
        let remaining = cap
            .checked_sub(used)
            .ok_or(MirrorBookkeepingError::EvidenceLimit)?;
        let declarations: Vec<_> = accounts.iter().copied().collect();
        let expanded = self.app.store().capture_mirror_custody_source_bounded(
            target,
            source.binding(),
            &declarations,
            remaining,
        )?;
        if !source.same_scoped_inputs(&expanded) {
            return Err(MirrorBookkeepingError::SourceChanged.into());
        }
        self.app
            .store()
            .mirror_grant_source_is_current(&expanded, setting_epoch)?;
        if cancelled.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let evidence_bytes = used + expanded.evidence_bytes();
        Ok(Some(PreparedMirrorEpochGrants {
            actor,
            source: expanded,
            setting_epoch,
            epoch,
            epochs,
            wait_owner,
            device: device.device_id(),
            generation: device.generation(),
            accounts,
            operations,
            grants,
            evidence_bytes,
        }))
    }

    /// ALL authority inputs were captured before this first signature/key open.
    /// Registry-only peer authority is unavailable because Store cannot CAS it.
    /// Feeds EXACT prepared grants: no index scan, cache shortcut or owner hold.
    // Inactive single-epoch mirror key opening, kept only for its proof tests.
    #[cfg(test)]
    pub(super) fn open_prepared_mirror_epoch_key(
        &self,
        device: &DeviceKeyBundle,
        prepared: &PreparedMirrorEpochGrants,
        cancelled: &AtomicBool,
    ) -> Result<Option<Arc<ChannelEpochKey>>, MirrorGrantPreparationError> {
        self.open_prepared_mirror_epoch_key_for(
            device,
            prepared,
            prepared.epoch.epoch_id,
            cancelled,
        )
    }

    pub(super) fn open_prepared_mirror_epoch_key_for(
        &self,
        device: &DeviceKeyBundle,
        prepared: &PreparedMirrorEpochGrants,
        epoch_id: ChannelKeyEpochId,
        cancelled: &AtomicBool,
    ) -> Result<Option<Arc<ChannelEpochKey>>, MirrorGrantPreparationError> {
        let Some(epoch) = prepared
            .epochs
            .iter()
            .find(|epoch| epoch.epoch_id == epoch_id)
        else {
            return Ok(None);
        };
        if cancelled.load(Ordering::Relaxed)
            || device.device_id() != prepared.device
            || device.generation() != prepared.generation
        {
            return Ok(None);
        }
        self.app
            .store()
            .mirror_grant_source_is_current(&prepared.source, prepared.setting_epoch)?;
        let target = prepared.source.target();
        if self.local_account_id()? != target.local_account_id {
            return Ok(None);
        }
        // A caller accidentally holding this room cannot run heavy opens here.
        let owner = self.room_owner(target.room_id)?;
        {
            let Some(held) =
                super::cached_mirror_runtime::lock_for_job(&owner, prepared.wait_owner)
            else {
                return Ok(None);
            };
            let current =
                governance::mirror_actor_read_held(&self.app, &held, prepared.source.clone())?;
            if !current
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current.state(), prepared.actor.state()))
            {
                return Ok(None);
            }
        }
        let mut authorities: BTreeMap<AccountId, Arc<AcceptedRoomAccountAuthority>> =
            BTreeMap::new();
        for account in &prepared.accounts {
            let authority = if *account == target.local_account_id {
                Some(self.local_account_authority(target.room_id)?)
            } else {
                self.durable_peer_account_authority(
                    target.room_id,
                    target.local_account_id,
                    *account,
                )?
            };
            let Some(authority) = authority else {
                return Ok(None);
            };
            authorities.insert(*account, authority);
        }
        let own = authorities
            .get(&target.local_account_id)
            .ok_or(MirrorBookkeepingError::Corrupt)?;
        if !own
            .current_manifest()
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id == device.device_id()
                    && entry.device_generation == device.generation()
            })
        {
            return Ok(None);
        }
        for operation in &prepared.operations {
            if cancelled.load(Ordering::Relaxed) {
                return Ok(None);
            }
            let authority = authorities
                .get(&operation.unsigned.id_body.author_account_id)
                .ok_or(MirrorBookkeepingError::Corrupt)?;
            let record = RoomScopedSupportOperation {
                version: WireVersion::new(),
                scope: operation.unsigned.id_body.scope,
                operation_id: operation.unsigned.operation_id,
            };
            hub_room::verify_scoped_support_signature(&record, operation, authority)
                .map_err(ScopedRoomError::from)?;
        }
        let grants: Vec<_> = prepared
            .grants
            .iter()
            .filter(|grant| {
                grant.grant.epoch_id == epoch_id
                    || epoch.audience.is_some_and(|binding| {
                        grant.grant.epoch_id == binding.epoch
                            && grant.grant.audience_root == Some(binding.root_id)
                    })
            })
            .cloned()
            .collect();
        let key =
            self.open_mirror_prepared_grants(device, prepared.actor.state(), epoch, &grants)?;
        // Complete expanded captured rows, not merely a numeric/latest stamp.
        self.app
            .store()
            .mirror_grant_source_is_current(&prepared.source, prepared.setting_epoch)?;
        if cancelled.load(Ordering::Relaxed) {
            return Ok(None);
        }
        {
            let Some(held) =
                super::cached_mirror_runtime::lock_for_job(&owner, prepared.wait_owner)
            else {
                return Ok(None);
            };
            let current =
                governance::mirror_actor_read_held(&self.app, &held, prepared.source.clone())?;
            if !current
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current.state(), prepared.actor.state()))
            {
                return Ok(None);
            }
            self.app
                .store()
                .mirror_grant_source_is_current(&prepared.source, prepared.setting_epoch)?;
        }
        Ok(key.map(Arc::new))
    }
}
