//! Root-signed rosters and exact grant decisions converge independently of publication revision.

use super::*;
use hub_core::wire::Ed25519PublicKey;
use hub_core::{
    bounded::BoundedVec,
    mailbox::{
        grants::StoreGrantState,
        ids::StoreId,
        storage_types::client_control::{
            ClientControlRow, ClientRetainedSecretRow, ClientStoreControlRow,
        },
        sync_types::MailboxSyncState,
    },
};
use hub_crypto::mailbox::{verify_certificate, verify_roster};

mod additive;
pub(super) mod certificates;
mod components;
pub(in crate::mailbox) use certificates::retain as retain_certificate_in_write;
mod grants;
mod install;
mod sources;
mod store_headers;
mod sync_header;
mod sync_received;
mod sync_snapshot;
pub(in crate::mailbox) use components::access_hash as authority_access_hash;
pub use grants::GrantAcknowledgement;
pub use grants::OwnGrantPage;
pub(in crate::mailbox) use grants::decision_key as grant_decision_key;
pub(in crate::mailbox) use grants::decision_prefix as grant_decision_prefix;
pub(super) use grants::merge as merge_grant_decisions;
pub(super) use grants::retire_acknowledged_grant;
pub(in crate::mailbox) use grants::revision_floor as grant_revision_floor;
pub use store_headers::OwnedStoreHeaders;

/// Current owner secret/discovery image; complete grant ledgers are loaded separately.
pub struct CurrentControlImage {
    pub(super) row: ClientControlRow,
    pub(super) fingerprint: [u8; 32],
    pub(super) generation: u64,
}
impl CurrentControlImage {
    /// Exact current owner record; callers must never log its secret fields.
    pub fn row(&self) -> &ClientControlRow {
        &self.row
    }
    /// Compare-and-swap commitment to the complete owner record including extensions.
    pub const fn fingerprint(&self) -> [u8; 32] {
        self.fingerprint
    }
    /// Database incarnation that must still match before a prepared owner operation commits.
    pub const fn database_generation(&self) -> u64 {
        self.generation
    }
}
/// Fully checked synchronized image, bound to the local owner record and database incarnation.
pub struct PreparedControlImage {
    pub(super) state: MailboxSyncState,
    pub(super) generation: u64,
    pub(super) expected: Option<[u8; 32]>,
    pub(super) authority_mrs: [u8; 32],
    pub(super) request_mrs: [u8; 32],
}
impl PreparedControlImage {
    pub(in crate::mailbox) fn state(&self) -> &MailboxSyncState {
        &self.state
    }
    pub(in crate::mailbox) fn account(&self) -> AccountId {
        self.state.account
    }
    /// Database incarnation captured while validating the complete owner source.
    pub const fn database_generation(&self) -> u64 {
        self.generation
    }
}
pub(in crate::mailbox) use install::apply as apply_synced_image;
pub(in crate::mailbox) fn apply_control_sequence(
    tx: &redb::WriteTransaction,
    images: &mut [PreparedControlImage],
) -> MailboxResult<()> {
    let Some(first) = images.first() else {
        return Err(MailboxError::InvalidInput("empty recovery control set"));
    };
    let (account, generation, expected) = (first.state.account, first.generation, first.expected);
    if images.iter().any(|image| {
        image.state.account != account
            || image.generation != generation
            || image.expected != expected
    }) {
        return Err(MailboxError::StateChanged);
    }
    for (index, image) in images.iter_mut().enumerate() {
        if index > 0 {
            image.expected = tx
                .open_table(schema::MAILBOX_CONTROL)?
                .get(owner_key(account).as_slice())?
                .map(|v| *blake3::hash(v.value()).as_bytes());
        }
        install::apply(tx, image)?;
    }
    Ok(())
}
impl MailboxRepository<'_> {
    /// Point-reads owner secrets and discovery state without loading complete grant ledgers.
    pub fn current_control_image(
        &self,
        account: AccountId,
    ) -> MailboxResult<Option<CurrentControlImage>> {
        let database = self.store.database();
        let read = database.begin_read()?;
        let table = read.open_table(schema::MAILBOX_CONTROL)?;
        let Some(bytes) = table
            .get(owner_key(account).as_slice())?
            .map(|v| v.value().to_vec())
        else {
            return Ok(None);
        };
        let row = decode_canonical_body::<ClientControlRow>(&bytes)?;
        if row.account != account {
            return Err(MailboxError::Integrity("owner control identity"));
        }
        Ok(Some(CurrentControlImage {
            row,
            fingerprint: *blake3::hash(&bytes).as_bytes(),
            generation: database.generation(),
        }))
    }
    /// Prepares state from an authenticated same-account DeviceSync or validated root restore.
    /// This verifies signed children; the caller owns that authenticated account-source boundary.
    pub fn prepare_control_image(
        &self,
        account: AccountId,
        state: MailboxSyncState,
        pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
    ) -> MailboxResult<PreparedControlImage> {
        let _: MailboxSyncState = decode_canonical_body(&encode_canonical_body(&state)?)?;
        if state.account != account || state.mrs == [0; 32] || state.epoch == 0 {
            return Err(MailboxError::InvalidInput("owner control account or epoch"));
        }
        let (authority_mrs, request_mrs) = components::source(&state, &pins)?;
        for certificate in state.certificates.as_slice() {
            verify_certificate(account, &certificate.decode()?)?;
        }
        for roster in state.rosters.as_slice() {
            let roster = roster.decode()?;
            let pin = pins(roster.store_id).ok_or(MailboxError::PendingAuthority)?;
            verify_roster(&roster, pin, roster.store_id, roster.allocation)?;
            if roster.epoch > state.epoch {
                return Err(MailboxError::InvalidInput(
                    "roster epoch exceeds owner state",
                ));
            }
        }
        for ledger in state.grants.as_slice() {
            let ledger = ledger.decode()?;
            if !state
                .rosters
                .as_slice()
                .iter()
                .any(|r| r.decode().is_ok_and(|r| r.store_id == ledger.store_id))
            {
                return Err(MailboxError::InvalidInput("grant ledger lacks roster"));
            }
        }
        let generation = self.store.database_generation();
        let current = self.current_control_image(account)?;
        if self.store.database_generation() != generation {
            return Err(MailboxError::StateChanged);
        }
        if let Some(current) = &current {
            if state.epoch == current.row.epoch && state.mrs != current.row.mrs {
                return Err(MailboxError::Conflict);
            }
            if state.epoch > current.row.epoch
                && !state.retained.as_slice().iter().any(|r| {
                    r.decode()
                        .is_ok_and(|r| r.epoch == current.row.epoch && r.mrs == current.row.mrs)
                })
            {
                return Err(MailboxError::InvalidInput(
                    "new secret must retain previous epoch",
                ));
            }
        }
        Ok(PreparedControlImage {
            state,
            generation,
            expected: current.map(|value| value.fingerprint),
            authority_mrs,
            request_mrs,
        })
    }
    /// Installs each store's highest signed roster and merges exact individual grant decisions.
    /// Lower publication revision never overwrites higher contact or roster policy.
    pub fn install_control_image(&self, prepared: PreparedControlImage) -> MailboxResult<()> {
        let database = self.store.database();
        if database.generation() != prepared.generation {
            return Err(MailboxError::StateChanged);
        }
        let tx = crate::durable_write(&database)?;
        install::apply(&tx, &prepared)?;
        tx.commit()?;
        Ok(())
    }
    /// Exact current store roster and observed service reconciliation hints.
    pub fn store_control(
        &self,
        account: AccountId,
        store: StoreId,
    ) -> MailboxResult<Option<ClientStoreControlRow>> {
        let database = self.store.database();
        let read = database.begin_read()?;
        Ok(read
            .open_table(schema::MAILBOX_STORE_CONTROL)?
            .get(store_key(account, store).as_slice())?
            .map(|v| decode_canonical_body(v.value()))
            .transpose()?)
    }
}
pub(in crate::mailbox) fn owner_key(account: AccountId) -> Vec<u8> {
    [b"owner/".as_slice(), account.as_bytes()].concat()
}
pub(in crate::mailbox) fn store_key(account: AccountId, store: StoreId) -> Vec<u8> {
    [account.as_bytes().as_slice(), store.as_bytes()].concat()
}
pub(super) fn ledger_key(account: AccountId, store: StoreId) -> Vec<u8> {
    [b"ledger/".as_slice(), account.as_bytes(), store.as_bytes()].concat()
}
pub(super) fn secret_key(account: AccountId, epoch: u32) -> Vec<u8> {
    [account.as_bytes().as_slice(), &epoch.to_be_bytes()].concat()
}

#[cfg(test)]
mod tests;
