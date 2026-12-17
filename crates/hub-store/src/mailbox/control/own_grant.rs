//! Active devices compose exact own grant decisions from the synchronized MRS, without root keys.

use super::*;
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    ids::{DeviceId, IrohEndpointId, RoomId},
    mailbox::{
        allocation_binding::AllocationBindingExtensions,
        grants::{Grant, GrantKind, GrantState, GrantUpdate, StoreGrantState, WakeGrant},
        ids::StoreId,
        requests::GrantBatch,
    },
};
use hub_crypto::{DeviceKeyBundle, mailbox::MailboxSecret};

/// One member device's WAKE grant decision at one mailbox, as the planner asks for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpaceWakeGrantRequest {
    /// Mailbox store holding the grant.
    pub store: StoreId,
    /// Space the wake is about.
    pub room: RoomId,
    /// The only endpoint allowed to present the grant.
    pub waker: IrohEndpointId,
    /// The member device this grant belongs to.
    pub member_device: DeviceId,
    /// Wanted state: active, or revoked.
    pub active: bool,
    /// Hourly wake budget, ignored on a revoke.
    pub wakes_per_hour: u16,
    /// Absolute expiry the caller wants for a new active grant.
    pub not_after_ms: u64,
    /// An active grant expiring after this instant is kept exactly as it is.
    pub renew_before_ms: u64,
    /// The revision this device asks for when the ledger holds no row (a
    /// re-activation after retirement continues above the revoked one). A
    /// held row always continues above its own revision.
    pub revision: u32,
}

/// The exact ledger decision a WAKE request resolved to.
pub struct PreparedSpaceWakeGrant {
    /// Canonical decision the account ledger holds after this call.
    pub update: CanonicalBytes<GrantUpdate, 219>,
    /// Revision the ledger holds.
    pub revision: u32,
    /// Expiry the ledger holds.
    pub not_after_ms: u64,
    /// Whether this call wrote a new decision (the replay must run).
    pub changed: bool,
}

/// Explicit policy for a newly activated grant; existing policy is never rebuilt from defaults.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OwnGrantPolicy {
    /// Recipient-selected maximum resident items for this contact.
    pub max_items: u16,
    /// Recipient-selected maximum resident bytes for this contact.
    pub max_bytes: u32,
    /// Additional hourly message wakes, still subject to allocation/service ceilings.
    pub message_wakes_per_hour: u16,
    /// Additional hourly call wakes, still subject to allocation/service ceilings.
    pub call_wakes_per_hour: u16,
}
/// Explicit owner action; rotation and revocation preserve the exact current policy extensions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnGrantChange {
    /// Create/reactivate a write grant with the owner's explicit resource policy.
    Activate(OwnGrantPolicy),
    /// Create a missing grant; retain active policy and never reactivate a revoked decision.
    EnsureActive(OwnGrantPolicy),
    /// Replace an active write key at the next revision, preserving its policy.
    Rotate,
    /// Revoke an existing grant; an already revoked decision is idempotent.
    Revoke,
}
impl MailboxRepository<'_> {
    /// Durably composes one root-free GrantBatch payload. Current local authority,
    /// MRS/roster and the prior exact decision are checked again in one writer.
    /// No root signing key or network action is used; retry transport with these
    /// exact returned bytes rather than composing another rotation.
    pub fn prepare_own_grant(
        &self,
        device: &DeviceKeyBundle,
        account: AccountId,
        peer: AccountId,
        store: StoreId,
        change: OwnGrantChange,
    ) -> MailboxResult<GrantBatch> {
        let local = self.local_receive_witness(account, device)?;
        let current = self
            .current_control_image(account)?
            .ok_or(MailboxError::PendingAuthority)?;
        let control = self
            .store_control(account, store)?
            .ok_or(MailboxError::PendingAuthority)?;
        let roster = control.roster.decode()?;
        if roster.epoch != current.row().epoch {
            return Err(MailboxError::PendingAuthority);
        }
        let secret = MailboxSecret::from_bytes(current.row().mrs.into());
        let id = secret.grant_id(store, roster.allocation, peer)?;
        let previous = self.own_grant_decision(account, store, GrantKind::WRITE, id)?;
        // A grant with no row starts above the ledger's revision floor: every revision it
        // ever had before its row left is at or below it (lifetime caps audit, L12).
        let floor =
            owner::grant_revision_floor(&self.store.database().begin_read()?, account, store)?;
        let old = previous.as_ref().map(|bytes| bytes.decode()).transpose()?;
        let grant = old
            .as_ref()
            .map(|update| decode_canonical_body::<Grant>(update.payload.as_slice()))
            .transpose()?;
        let mut next = match (&grant, change) {
            (Some(grant), _) => grant.clone(),
            (None, OwnGrantChange::Activate(policy) | OwnGrantChange::EnsureActive(policy)) => {
                Grant {
                    id,
                    write_key: [0; 32],
                    revision: floor,
                    max_items: policy.max_items,
                    max_bytes: policy.max_bytes,
                    message_wakes_per_hour: policy.message_wakes_per_hour,
                    call_wakes_per_hour: policy.call_wakes_per_hour,
                    state: GrantState::ACTIVE,
                    ext: Default::default(),
                }
            }
            (None, _) => return Err(MailboxError::NotFound),
        };
        if let Some(old) = &old
            && (old.kind != GrantKind::WRITE
                || old.id != id
                || next.id != id
                || old.ext.allocation_tag != Some(*secret.grant_tag(store, peer)?)
                || next.write_key
                    != secret
                        .grant_write_key(store, peer, next.revision)?
                        .public_key()
                        .into_bytes())
        {
            return Err(MailboxError::Integrity("current own grant derivation"));
        }
        let unchanged = match change {
            OwnGrantChange::EnsureActive(_) => {
                if next.state != GrantState::ACTIVE {
                    return Err(MailboxError::InvalidInput(
                        "cannot reactivate a revoked grant during refresh",
                    ));
                }
                grant.is_some()
            }
            OwnGrantChange::Activate(policy) => {
                let same = next.state == GrantState::ACTIVE
                    && next.max_items == policy.max_items
                    && next.max_bytes == policy.max_bytes
                    && next.message_wakes_per_hour == policy.message_wakes_per_hour
                    && next.call_wakes_per_hour == policy.call_wakes_per_hour
                    && grant.is_some();
                next.max_items = policy.max_items;
                next.max_bytes = policy.max_bytes;
                next.message_wakes_per_hour = policy.message_wakes_per_hour;
                next.call_wakes_per_hour = policy.call_wakes_per_hour;
                next.state = GrantState::ACTIVE;
                same
            }
            OwnGrantChange::Rotate => {
                if next.state != GrantState::ACTIVE {
                    return Err(MailboxError::InvalidInput("cannot rotate a revoked grant"));
                }
                false
            }
            OwnGrantChange::Revoke => {
                let same = next.state == GrantState::REVOKED;
                next.state = GrantState::REVOKED;
                same
            }
        };
        if !unchanged {
            next.revision = next
                .revision
                .checked_add(1)
                .ok_or(MailboxError::Integrity("own grant revision exhausted"))?;
            next.write_key = secret
                .grant_write_key(store, peer, next.revision)?
                .public_key()
                .into_bytes();
        }
        let tag = *secret.grant_tag(store, peer)?;
        let decision = if unchanged {
            previous
                .clone()
                .ok_or(MailboxError::Integrity("missing unchanged grant"))?
        } else {
            CanonicalBytes::from_value(&GrantUpdate {
                kind: GrantKind::WRITE,
                id,
                payload: BoundedBytes::new(encode_canonical_body(&next)?)
                    .map_err(|_| MailboxError::Integrity("own grant size"))?,
                ext: old.map_or_else(|| AllocationBindingExtensions::new(tag), |old| old.ext),
            })?
        };
        let _guard = self
            .store
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let database = self.store.database();
        if database.generation() != current.database_generation() {
            return Err(MailboxError::StateChanged);
        }
        let tx = crate::durable_write(&database)?;
        local.check(self.store, database.generation(), &tx)?;
        if !matches!(change, OwnGrantChange::Revoke)
            && crate::account_blocks::is_blocked_in_write(&tx, account, peer)?
        {
            return Err(MailboxError::InvalidInput(
                "blocked peer cannot receive an active grant",
            ));
        }
        let actual = tx
            .open_table(schema::MAILBOX_OWN_GRANTS)?
            .get(owner::grant_decision_key(account, store, GrantKind::WRITE, id).as_slice())?
            .map(|v| v.value().to_vec());
        if actual.as_deref() != previous.as_ref().map(CanonicalBytes::as_bytes)
            || owner::grant_revision_floor(&tx, account, store)? != floor
        {
            return Err(MailboxError::StateChanged);
        }
        super::keys::bind_owned_grant_in_write(
            &tx,
            account,
            peer,
            store,
            &current,
            &control,
            decision.clone(),
        )?;
        let batch = GrantBatch {
            grants: BoundedVec::new(vec![decision])
                .map_err(|_| MailboxError::Integrity("own grant batch"))?,
            ext: Default::default(),
        };
        tx.commit()?;
        Ok(batch)
    }
}

impl MailboxRepository<'_> {
    /// Composes one exact WAKE decision into the account's local grant ledger,
    /// deriving the permanent grant id from the mailbox secret and the current
    /// MRS. A held row's revision is continued; a fresh row starts at the
    /// caller's high-water so a revoke, a retirement and a lost reply all keep
    /// a single exact line. The caller sends nothing: the existing Auth digest
    /// replay publishes the ledger.
    pub fn prepare_space_wake_grant(
        &self,
        device: &DeviceKeyBundle,
        account: AccountId,
        request: &SpaceWakeGrantRequest,
    ) -> MailboxResult<PreparedSpaceWakeGrant> {
        let local = self.local_receive_witness(account, device)?;
        let current = self
            .current_control_image(account)?
            .ok_or(MailboxError::PendingAuthority)?;
        let control = self
            .store_control(account, request.store)?
            .ok_or(MailboxError::PendingAuthority)?;
        let roster = control.roster.decode()?;
        if roster.epoch != current.row().epoch {
            return Err(MailboxError::PendingAuthority);
        }
        if request.member_device != device.device_id() {
            return Err(MailboxError::Integrity("wake grant member device"));
        }
        let signer = device.derive_mailbox_slot(request.store, roster.allocation)?;
        let slot = hub_crypto::mailbox::slot_id(signer.public_key(), request.store)
            .map_err(|_| MailboxError::Integrity("wake grant slot"))?;
        let secret = MailboxSecret::from_bytes(current.row().mrs.into());
        let tag = *secret.space_wake_grant_tag(
            request.store,
            request.room,
            request.waker,
            request.member_device,
        )?;
        let id = secret.space_wake_grant_id(
            request.store,
            roster.allocation,
            request.room,
            request.waker,
            request.member_device,
        )?;
        let previous = self.own_grant_decision(account, request.store, GrantKind::WAKE, id)?;
        let old = previous.as_ref().map(|bytes| bytes.decode()).transpose()?;
        let old_grant = old
            .as_ref()
            .map(|update| decode_canonical_body::<WakeGrant>(update.payload.as_slice()))
            .transpose()?;
        if let Some(old) = &old
            && (old.kind != GrantKind::WAKE
                || old.id != id
                || old.ext.allocation_tag != Some(tag)
                || old_grant.as_ref().is_none_or(|grant| {
                    grant.id != id || grant.waker_endpoint != *request.waker.as_bytes()
                }))
        {
            return Err(MailboxError::Integrity("current own wake grant derivation"));
        }
        if let Some(grant) = &old_grant
            && grant.slot != slot
        {
            // Previously the device signing key was used directly. Only that
            // exact mistake on this device's verified ledger line may be repaired.
            // Both renewals and revocations continue above its revision.
            let legacy =
                hub_crypto::mailbox::slot_id(device.signing_key().public_key(), request.store)
                    .map_err(|_| MailboxError::Integrity("legacy wake grant slot"))?;
            if grant.slot != legacy {
                return Err(MailboxError::Integrity("current own wake grant slot"));
            }
        }
        let unchanged = match (request.active, old_grant.as_ref()) {
            (true, Some(grant)) => {
                grant.slot == slot
                    && grant.state == GrantState::ACTIVE
                    && grant.wakes_per_hour == request.wakes_per_hour
                    && grant.not_after_ms > request.renew_before_ms
            }
            (false, Some(grant)) => grant.slot == slot && grant.state == GrantState::REVOKED,
            (_, None) => {
                if request.active {
                    false
                } else {
                    return Err(MailboxError::NotFound);
                }
            }
        };
        if unchanged {
            let update = previous.ok_or(MailboxError::Integrity("missing unchanged wake grant"))?;
            let grant = old_grant.ok_or(MailboxError::Integrity("missing unchanged wake grant"))?;
            return Ok(PreparedSpaceWakeGrant {
                update,
                revision: grant.revision,
                not_after_ms: grant.not_after_ms,
                changed: false,
            });
        }
        let wanted = request.revision.max(1);
        let revision = match old_grant.as_ref() {
            Some(grant) => grant.revision.checked_add(1).map(|next| next.max(wanted)),
            None => Some(wanted),
        }
        .ok_or(MailboxError::Integrity("wake grant revision exhausted"))?;
        let not_after_ms = if request.active {
            request.not_after_ms
        } else {
            old_grant
                .as_ref()
                .map_or(request.not_after_ms, |grant| grant.not_after_ms)
        };
        let grant = WakeGrant {
            id,
            slot,
            waker_endpoint: request.waker.into_bytes(),
            revision,
            wakes_per_hour: request.wakes_per_hour,
            not_after_ms,
            state: if request.active {
                GrantState::ACTIVE
            } else {
                GrantState::REVOKED
            },
            ext: old_grant.map_or_else(Default::default, |grant| grant.ext),
        };
        let decision = CanonicalBytes::from_value(&GrantUpdate {
            kind: GrantKind::WAKE,
            id,
            payload: BoundedBytes::new(encode_canonical_body(&grant)?)
                .map_err(|_| MailboxError::Integrity("wake grant size"))?,
            ext: old.map_or_else(
                || AllocationBindingExtensions::new(tag),
                |update| update.ext,
            ),
        })?;
        let _guard = self
            .store
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let database = self.store.database();
        if database.generation() != current.database_generation() {
            return Err(MailboxError::StateChanged);
        }
        let tx = crate::durable_write(&database)?;
        local.check(self.store, database.generation(), &tx)?;
        // The grant id and slot must still name this allocation at commit.
        let expected_control = encode_canonical_body(&control)?;
        let owner_matches = tx
            .open_table(schema::MAILBOX_CONTROL)?
            .get(owner::owner_key(account).as_slice())?
            .is_some_and(|row| blake3::hash(row.value()).as_bytes() == &current.fingerprint());
        let store_matches = tx
            .open_table(schema::MAILBOX_STORE_CONTROL)?
            .get(owner::store_key(account, request.store).as_slice())?
            .is_some_and(|row| row.value() == expected_control);
        if !owner_matches || !store_matches {
            return Err(MailboxError::StateChanged);
        }
        let actual = tx
            .open_table(schema::MAILBOX_OWN_GRANTS)?
            .get(owner::grant_decision_key(account, request.store, GrantKind::WAKE, id).as_slice())?
            .map(|value| value.value().to_vec());
        if actual.as_deref() != previous.as_ref().map(CanonicalBytes::as_bytes) {
            return Err(MailboxError::StateChanged);
        }
        owner::merge_grant_decisions(
            &tx,
            account,
            &StoreGrantState {
                store_id: request.store,
                updates: BoundedVec::new(vec![decision.clone()])
                    .map_err(|_| MailboxError::Integrity("wake grant batch"))?,
                ext: Default::default(),
            },
        )?;
        let retained = tx
            .open_table(schema::MAILBOX_OWN_GRANTS)?
            .get(owner::grant_decision_key(account, request.store, GrantKind::WAKE, id).as_slice())?
            .map(|value| value.value().to_vec())
            .ok_or(MailboxError::StateChanged)?;
        if retained != decision.as_bytes() {
            return Err(MailboxError::StateChanged);
        }
        tx.commit()?;
        Ok(PreparedSpaceWakeGrant {
            update: decision,
            revision,
            not_after_ms,
            changed: true,
        })
    }

    /// Drops a held decision `store` acknowledged (see
    /// [`owner::retire_acknowledged_grant`]): a revoked contact or WAKE decision the store
    /// applied, or a contact decision the store answered RETIRED. Until this call the ledger
    /// row is what the grant replay carries; afterwards the store's own row is gone too.
    pub fn retire_acknowledged_grant(
        &self,
        account: AccountId,
        store: StoreId,
        kind: GrantKind,
        id: hub_core::mailbox::ids::GrantId,
        acknowledgement: owner::GrantAcknowledgement,
    ) -> MailboxResult<bool> {
        let _guard = self
            .store
            .account_backup_guard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let database = self.store.database();
        let tx = crate::durable_write(&database)?;
        let retired =
            owner::retire_acknowledged_grant(&tx, account, store, kind, id, acknowledgement)?;
        if retired {
            tx.commit()?;
        }
        Ok(retired)
    }
}

#[cfg(test)]
mod tests;
