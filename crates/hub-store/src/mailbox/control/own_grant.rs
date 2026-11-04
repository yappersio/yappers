//! Active devices compose exact own grant decisions from the synchronized MRS, without root keys.

use super::*;
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    mailbox::{
        allocation_binding::AllocationBindingExtensions,
        grants::{Grant, GrantKind, GrantState, GrantUpdate},
        ids::StoreId,
        requests::GrantBatch,
    },
};
use hub_crypto::{DeviceKeyBundle, mailbox::MailboxSecret};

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
    /// Retains a checked temporary grant's revocation so ordinary grant reconciliation stays exact.
    pub fn retain_mailbox_probe_revocation(
        &self,
        check: &hub_core::mailbox::storage_types::client_enrollment::ClientMailboxCheck,
        update: CanonicalBytes<GrantUpdate, 219>,
    ) -> MailboxResult<()> {
        let saved = self
            .mailbox_check(check.account, check.store)?
            .ok_or(MailboxError::PendingAuthority)?;
        if saved.seed != check.seed
            || saved.grant_tag != check.grant_tag
            || saved.device != check.device
        {
            return Err(MailboxError::StateChanged);
        }
        let roster = check
            .roster
            .as_ref()
            .ok_or(MailboxError::PendingAuthority)?
            .decode()?;
        let value = update.decode()?;
        let grant: Grant = decode_canonical_body(value.payload.as_slice())?;
        if value.kind != GrantKind::WRITE
            || grant.state != GrantState::REVOKED
            || grant.revision != 2
            || value.ext.allocation_tag != Some(check.grant_tag)
            || hub_core::mailbox::allocation_binding::grant_id(roster.allocation, &check.grant_tag)
                .map_err(|_| MailboxError::Integrity("probe grant binding"))?
                != value.id
        {
            return Err(MailboxError::InvalidInput("probe revocation"));
        }
        let tx = crate::durable_write(&self.store.database())?;
        super::owner::merge_grant_decisions(
            &tx,
            check.account,
            &hub_core::mailbox::grants::StoreGrantState {
                store_id: check.store,
                updates: hub_core::bounded::BoundedVec::new(vec![update])
                    .map_err(|_| MailboxError::InvalidInput("probe grant count"))?,
                ext: Default::default(),
            },
        )?;
        tx.commit()?;
        Ok(())
    }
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
                    revision: 0,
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
        if actual.as_deref() != previous.as_ref().map(CanonicalBytes::as_bytes) {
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

#[cfg(test)]
mod tests;
