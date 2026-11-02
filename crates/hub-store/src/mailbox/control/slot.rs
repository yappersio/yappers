//! Closed current device-slot preparation for normal client Auth and roster repush.
//! Secrets stay private; exact local identity, owner and roster sources are
//! rechecked before each exporter-bound proof. No network or root key is used.

use super::*;
use hub_core::governance::GovernanceEnvelope;
use hub_core::{
    ids::GovernanceOpId,
    mailbox::{
        ids::{AllocationId, SlotId, StoreId},
        ops::FrameKind,
        provisioning::RootSlotRoster,
        requests::{Auth, AuthRole, ControlMutation},
    },
    wire::Ed25519Signature,
};
use hub_crypto::{
    DeviceKeyBundle,
    mailbox::{MailboxSigningKey, slot_id, verify_activation, verify_roster},
};

mod identity;
mod own;
mod reconciliation;
use identity::LocalSlotSource;
pub use reconciliation::{OwnGrantSnapshot, OwnerReconciliation};

/// Checked current slot key and its exact durable authority/control source.
/// It exposes only typed Auth/roster proofs, never a raw signing seed or generic signer.
pub struct PreparedSlot {
    account: AccountId,
    device: DeviceId,
    device_generation: u32,
    database_generation: u64,
    local_identity: LocalSlotSource,
    authority: [u8; 32],
    frontier: Vec<GovernanceOpId>,
    owner: [u8; 32],
    roster_hash: [u8; 32],
    roster: CanonicalBytes<RootSlotRoster, 10792>,
    allocation: AllocationId,
    store: StoreId,
    slot: SlotId,
    signer: MailboxSigningKey,
    activation: Option<CanonicalBytes<GovernanceEnvelope, 2048>>,
}
impl PreparedSlot {
    /// Stable configured store associated with this slot.
    pub const fn store_id(&self) -> StoreId {
        self.store
    }
    /// Certified account allocation, distinct from the public AccountId.
    pub const fn allocation(&self) -> AllocationId {
        self.allocation
    }
    /// Included current slot identity.
    pub const fn slot_id(&self) -> SlotId {
        self.slot
    }

    /// Exact accepted activation used by this current prepared slot, if its
    /// root-approved roster still requires one. This grants no new membership.
    pub fn activation(&self) -> Option<&CanonicalBytes<GovernanceEnvelope, 2048>> {
        self.activation.as_ref()
    }

    /// Rechecks local keys/current membership, owner fingerprint and exact roster bytes.
    /// Call before using an authenticated connection after an await/cancellation boundary.
    pub fn recheck(&self, store: &crate::Store, device: &DeviceKeyBundle) -> MailboxResult<()> {
        if store.database_generation() != self.database_generation
            || device.device_id() != self.device
            || device.generation() != self.device_generation
        {
            return Err(MailboxError::StateChanged);
        }
        if self.local_identity.is_ready() {
            let _local = store
                .mailbox()
                .local_receive_witness(self.account, device)?;
        }
        let _guard = store
            .account_backup_guard
            .lock()
            .map_err(|_| MailboxError::StateChanged)?;
        self.recheck_sources(store, device)
    }

    fn recheck_sources(&self, store: &crate::Store, device: &DeviceKeyBundle) -> MailboxResult<()> {
        self.local_identity.recheck(store, self.account, device)?;
        let database = store.database();
        let read = database.begin_read()?;
        if current_frontier_in_read(&read, self.account, self.authority)? != self.frontier {
            return Err(MailboxError::StateChanged);
        }
        let owner_key = owner_key(self.account);
        let owner = read
            .open_table(schema::MAILBOX_CONTROL)?
            .get(owner_key.as_slice())?
            .map(|row| *blake3::hash(row.value()).as_bytes());
        let roster_key = store_key(self.account, self.store);
        let roster = read
            .open_table(schema::MAILBOX_STORE_CONTROL)?
            .get(roster_key.as_slice())?
            .map(|row| {
                decode_canonical_body::<
                    hub_core::mailbox::storage_types::client_control::ClientStoreControlRow,
                >(row.value())
            })
            .transpose()?
            .ok_or(MailboxError::PendingAuthority)?;
        if owner != Some(self.owner)
            || roster.account != self.account
            || roster.store != self.store
            || blake3::hash(roster.roster.as_bytes()).as_bytes() != &self.roster_hash
            || database.generation() != self.database_generation
        {
            return Err(MailboxError::StateChanged);
        }
        Ok(())
    }

    /// Builds the exact slot Auth body for this connection's exporter and nonzero request ID.
    /// The caller owns connection endpoint/pin checking and the common opportunity deadline.
    pub fn authenticate(
        &self,
        store: &crate::Store,
        device: &DeviceKeyBundle,
        exporter: &[u8; 32],
        id: [u8; 16],
    ) -> MailboxResult<Auth> {
        self.recheck(store, device)?;
        if id == [0; 16] {
            return Err(MailboxError::InvalidInput("zero Auth identity"));
        }
        let mut auth = Auth {
            role: AuthRole::SLOT,
            allocation: self.allocation,
            slot: self.slot,
            activation: self.activation.clone(),
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        };
        auth.signature = self.signer.sign_command(
            exporter,
            &id,
            FrameKind::AUTH.code(),
            &auth.unsigned_bytes()?,
        )?;
        Ok(auth)
    }

    /// Replays the existing exact root-signed roster using this included slot's possession.
    /// Only Allocate or SlotSet may be selected; no root-free Reset/PlanSet is exposed here.
    pub fn roster_request(
        &self,
        store: &crate::Store,
        device: &DeviceKeyBundle,
        exporter: &[u8; 32],
        id: [u8; 16],
        kind: FrameKind,
    ) -> MailboxResult<ControlMutation> {
        self.recheck(store, device)?;
        if id == [0; 16] || !matches!(kind, FrameKind::ALLOCATE | FrameKind::SLOT_SET) {
            return Err(MailboxError::InvalidInput(
                "slot roster operation or identity",
            ));
        }
        let mut request = ControlMutation {
            roster: self.roster.clone(),
            actor_slot: self.slot,
            activation: self.activation.clone(),
            signature: Ed25519Signature::from_bytes([0; 64]),
            ext: Default::default(),
        };
        request.signature =
            self.signer
                .sign_command(exporter, &id, kind.code(), &request.unsigned_bytes()?)?;
        Ok(request)
    }
}

impl MailboxRepository<'_> {
    /// Prepares the current device's included slot against an explicitly configured service pin.
    /// Pending slots require the caller's exact already accepted activation.
    /// Preparation uses point reads and never loads a governance closure.
    pub fn prepare_slot(
        &self,
        account: AccountId,
        device: &DeviceKeyBundle,
        store: StoreId,
        pin: hub_core::wire::Ed25519PublicKey,
        activation: Option<CanonicalBytes<GovernanceEnvelope, 2048>>,
    ) -> MailboxResult<PreparedSlot> {
        let generation = self.store.database_generation();
        let local = self.local_receive_witness(account, device)?;
        self.prepare_slot_with_source(
            account,
            device,
            store,
            pin,
            activation,
            (LocalSlotSource::Ready(local.identity), generation),
        )
    }

    /// Prepares only an installed pairing's owner slot before broader catch-up is ready.
    /// The durable bound journal, bootstrap hash, accepted ACT and current membership
    /// must match. This creates no finalized local identity or history-writer permission.
    /// Use only for explicit foreground pairing setup, never a phone wake.
    pub fn prepare_pairing_slot(
        &self,
        account: AccountId,
        device: &DeviceKeyBundle,
        store: StoreId,
        pin: hub_core::wire::Ed25519PublicKey,
        activation: CanonicalBytes<GovernanceEnvelope, 2048>,
    ) -> MailboxResult<PreparedSlot> {
        let generation = self.store.database_generation();
        let local = {
            let _guard = self
                .store
                .account_backup_guard
                .lock()
                .map_err(|_| MailboxError::StateChanged)?;
            LocalSlotSource::pairing(self.store, account, device, &activation)?
        };
        self.prepare_slot_with_source(
            account,
            device,
            store,
            pin,
            Some(activation),
            (local, generation),
        )
    }

    fn prepare_slot_with_source(
        &self,
        account: AccountId,
        device: &DeviceKeyBundle,
        store: StoreId,
        pin: hub_core::wire::Ed25519PublicKey,
        activation: Option<CanonicalBytes<GovernanceEnvelope, 2048>>,
        source: (LocalSlotSource, u64),
    ) -> MailboxResult<PreparedSlot> {
        let (local_identity, generation) = source;
        let authority = self
            .control_authority_snapshot(account, account, device.device_id(), device.generation())?
            .ok_or(MailboxError::PendingAuthority)?;
        let owner = self
            .current_control_image(account)?
            .ok_or(MailboxError::PendingAuthority)?;
        let current = self
            .store_control(account, store)?
            .ok_or(MailboxError::PendingAuthority)?;
        let roster = current.roster.decode()?;
        verify_roster(&roster, pin, store, roster.allocation)?;
        if roster.epoch != owner.row().epoch {
            return Err(MailboxError::PendingAuthority);
        }
        let signer = device.derive_mailbox_slot(store, roster.allocation)?;
        let slot = slot_id(signer.public_key(), store)?;
        let mut included = None;
        for entry in roster.slots.as_slice() {
            let entry = entry.decode()?;
            if entry.slot == slot {
                included = Some(entry);
                break;
            }
        }
        let included = included.ok_or(MailboxError::PendingAuthority)?;
        if included.slot_key != signer.public_key().into_bytes() {
            return Err(MailboxError::StateChanged);
        }
        let activation = if included.pending {
            let rule = included
                .activation_rule
                .ok_or(MailboxError::PendingAuthority)?
                .decode()?;
            if rule.account != account
                || rule.device != device.device_id()
                || rule.generation != device.generation()
            {
                return Err(MailboxError::StateChanged);
            }
            let activation = match activation {
                Some(activation) => activation,
                None => {
                    let read = self.store.database().begin_read()?;
                    super::activation::accepted(account, account, &rule, &mut |table, key| {
                        Ok(read
                            .open_table(table)?
                            .get(key)?
                            .map(|value| value.value().to_vec()))
                    })?
                    .ok_or(MailboxError::PendingAuthority)?
                }
            };
            let operation = activation.decode()?;
            verify_activation(&rule, &operation)?;
            let read = self.store.database().begin_read()?;
            let key = [
                prefix(1, account, account).as_slice(),
                operation.unsigned.governance_op_id.as_bytes(),
            ]
            .concat();
            let table = read.open_table(schema::MAILBOX_AUTHORITIES)?;
            if table.get(key.as_slice())?.as_ref().map(|row| row.value())
                != Some(activation.as_bytes())
            {
                return Err(MailboxError::PendingAuthority);
            }
            Some(activation)
        } else {
            None
        };
        let prepared = PreparedSlot {
            account,
            device: device.device_id(),
            device_generation: device.generation(),
            database_generation: generation,
            local_identity,
            authority: authority.fingerprint(),
            frontier: current_frontier(self.store, account, authority.fingerprint())?,
            owner: owner.fingerprint(),
            roster_hash: *blake3::hash(current.roster.as_bytes()).as_bytes(),
            roster: current.roster,
            allocation: roster.allocation,
            store,
            slot,
            signer,
            activation,
        };
        prepared.recheck(self.store, device)?;
        Ok(prepared)
    }
}

fn current_frontier(
    store: &crate::Store,
    account: AccountId,
    fingerprint: [u8; 32],
) -> MailboxResult<Vec<GovernanceOpId>> {
    let read = store.database().begin_read()?;
    current_frontier_in_read(&read, account, fingerprint)
}

fn current_frontier_in_read(
    read: &redb::ReadTransaction,
    account: AccountId,
    fingerprint: [u8; 32],
) -> MailboxResult<Vec<GovernanceOpId>> {
    let table = read.open_table(schema::MAILBOX_AUTHORITIES)?;
    let row = table
        .get(meta_key(account, account).as_slice())?
        .map(|v| decode_canonical_body::<ClientAuthorityRow>(v.value()))
        .transpose()?
        .ok_or(MailboxError::PendingAuthority)?;
    check_meta(&row, account, account)?;
    if row.fingerprint != fingerprint {
        return Err(MailboxError::StateChanged);
    }
    let frontier = crate::governance::persisted_frontier_token_in_read(read, account)?;
    let heads: Vec<_> = row
        .heads
        .as_slice()
        .iter()
        .map(|id| GovernanceOpId::from_bytes(*id))
        .collect();
    if frontier != heads {
        return Err(MailboxError::PendingAuthority);
    }
    Ok(frontier)
}

#[cfg(all(test, windows))]
mod pairing_tests;
#[cfg(test)]
mod tests;
