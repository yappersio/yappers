//! One trusted authority/control image over the existing generation-aware account database.
//! Complete governance is reduced outside a write; wake paths read only small indexes.

use super::{MailboxError, MailboxPool, MailboxRepository, MailboxResult, schema};
use hub_core::{
    codec::{CanonicalBytes, decode_canonical_body, encode_canonical_body},
    ids::{AccountId, DeviceId},
    mailbox::storage_types::client_control::{ClientAuthorityRow, ClientRevocationRow},
};
use hub_viewbase::ValidatedMailboxAuthority;
use redb::{ReadableDatabase, ReadableTable};

mod activation;
mod authority;
pub(in crate::mailbox) use activation::accepted as accepted_publication_activation;
mod issue;
mod keys;
mod own_grant;
mod pairing;
mod pairing_commit;
mod pairing_install;
pub use pairing_commit::{
    PairingAuthorityCommitError, PairingAuthorityCommitInput, PairingCommitKind,
};
mod revocation;
mod slot;
pub use revocation::certified_revocation;
pub use slot::{OwnGrantSnapshot, OwnerReconciliation, PreparedSlot};
mod owner;
pub use own_grant::{
    OwnGrantChange, OwnGrantPolicy, PreparedSpaceWakeGrant, SpaceWakeGrantRequest,
};
pub(crate) mod persistence;
pub(in crate::mailbox) mod revision;
#[cfg(test)]
mod snapshot_tests;
pub use authority::PreparedAuthority;
pub(crate) use authority::{apply_authority_in_write, authority_is_current_in_write};
pub use keys::{ReceiveBindingCursor, ReceiveBindingRepair, ReceiveKeyMaterial};
pub(in crate::mailbox) use owner::apply_control_sequence;
pub(in crate::mailbox) use owner::apply_synced_image;
pub(in crate::mailbox) use owner::authority_access_hash;
pub(in crate::mailbox) use owner::grant_decision_key;
pub use owner::{
    CurrentControlImage, GrantAcknowledgement, OwnGrantPage, OwnedStoreHeaders,
    PreparedControlImage,
};
pub(in crate::mailbox) use owner::{owner_key, store_key};

/// Closed point-read revocation/current-membership snapshot. Missing devices are not revoked.
pub struct ControlAuthoritySnapshot {
    fingerprint: [u8; 32],
    manifest_id: Option<hub_core::ids::ManifestId>,
    generation: u64,
    revoked: bool,
    current: Option<hub_core::manifest::ActiveDeviceEntry>,
}
impl ControlAuthoritySnapshot {
    /// Exact cached current manifest identity, without loading/reducing its governance closure.
    pub const fn manifest_id(&self) -> Option<hub_core::ids::ManifestId> {
        self.manifest_id
    }
    /// Exact authority commitment checked again by the eventual receive transaction.
    pub const fn fingerprint(&self) -> [u8; 32] {
        self.fingerprint
    }
    /// Database incarnation used for this snapshot; a reopen requires re-preparation.
    pub const fn database_generation(&self) -> u64 {
        self.generation
    }
    /// Positive accepted revocation evidence, never inferred from cache absence.
    pub const fn known_revoked(&self) -> bool {
        self.revoked
    }
    /// Current projected device membership; pending and revoked devices are excluded.
    pub fn active(&self) -> bool {
        self.current.is_some() && !self.revoked
    }
    /// Exact current device keys for independent local lifecycle/key matching.
    pub fn current_device(&self) -> Option<&hub_core::manifest::ActiveDeviceEntry> {
        self.current.as_ref()
    }
}
impl MailboxRepository<'_> {
    /// Reads one authority header and one device floor, never a governance closure.
    pub fn control_authority_snapshot(
        &self,
        account: AccountId,
        peer: AccountId,
        device: DeviceId,
        generation: u32,
    ) -> MailboxResult<Option<ControlAuthoritySnapshot>> {
        let database = self.store.database();
        let epoch = database.generation();
        let read = database.begin_read()?;
        let table = read.open_table(schema::MAILBOX_AUTHORITIES)?;
        let Some(row) = table
            .get(meta_key(account, peer).as_slice())?
            .map(|v| decode_canonical_body::<ClientAuthorityRow>(v.value()))
            .transpose()?
        else {
            return Ok(None);
        };
        check_meta(&row, account, peer)?;
        let revoked = table
            .get(revocation_key(account, peer, device).as_slice())?
            .map(|v| decode_canonical_body::<ClientRevocationRow>(v.value()))
            .transpose()?;
        let revoked = if let Some(row) = revoked {
            if row.account != account || row.peer != peer || row.device != device {
                return Err(MailboxError::Integrity("revocation index identity"));
            }
            generation <= row.generation
        } else {
            false
        };
        let manifest = row.manifest.as_ref().map(|v| v.decode()).transpose()?;
        let manifest_id = manifest.as_ref().map(|manifest| manifest.manifest_id);
        let current = manifest.and_then(|manifest| {
            manifest
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .find(|entry| entry.device_id == device && entry.device_generation == generation)
                .cloned()
        });
        Ok(Some(ControlAuthoritySnapshot {
            fingerprint: row.fingerprint,
            manifest_id,
            generation: epoch,
            revoked,
            current,
        }))
    }
    /// Loads complete trusted evidence only outside the bounded phone wake path.
    pub fn load_control_authority(
        &self,
        account: AccountId,
        peer: AccountId,
    ) -> MailboxResult<Option<ValidatedMailboxAuthority>> {
        let database = self.store.database();
        let read = database.begin_read()?;
        authority::load(&read, account, peer).map(|value| value.map(|(_, witness)| witness))
    }
}

pub(crate) fn check_control_authority_in_write(
    tx: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    expected: Option<[u8; 32]>,
) -> MailboxResult<()> {
    let table = tx.open_table(schema::MAILBOX_AUTHORITIES)?;
    let row = table
        .get(meta_key(account, peer).as_slice())?
        .map(|v| decode_canonical_body::<ClientAuthorityRow>(v.value()))
        .transpose()?;
    if let Some(row) = &row {
        check_meta(row, account, peer)?;
    }
    if row.map(|value| value.fingerprint) != expected {
        return Err(MailboxError::StateChanged);
    }
    Ok(())
}
/// Requires the exact currently installed target manifest while the caller holds its committing writer.
/// A caller-supplied or frozen ID alone cannot authorize a top-up after current own authority changes.
pub(crate) fn check_current_manifest_in_write(
    tx: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    expected: [u8; 32],
) -> MailboxResult<()> {
    let row = tx
        .open_table(schema::MAILBOX_AUTHORITIES)?
        .get(meta_key(account, peer).as_slice())?
        .map(|v| decode_canonical_body::<ClientAuthorityRow>(v.value()))
        .transpose()?
        .ok_or(MailboxError::StateChanged)?;
    check_meta(&row, account, peer)?;
    let manifest = row
        .manifest
        .as_ref()
        .ok_or(MailboxError::StateChanged)?
        .decode()?;
    if manifest.id_body.account_id != peer || manifest.manifest_id.into_bytes() != expected {
        return Err(MailboxError::StateChanged);
    }
    Ok(())
}
fn check_meta(row: &ClientAuthorityRow, account: AccountId, peer: AccountId) -> MailboxResult<()> {
    if row.account != account || row.peer != peer {
        return Err(MailboxError::Integrity("authority cache identity"));
    }
    if row.read_only {
        return Err(MailboxError::PendingAuthority);
    }
    Ok(())
}
fn prefix(tag: u8, account: AccountId, peer: AccountId) -> Vec<u8> {
    [&[tag], account.as_bytes().as_slice(), peer.as_bytes()].concat()
}
/// R1/R2 (never brick): drops `peer`'s authority rows under `account` -- governance
/// operations, revocation floors and the meta row -- with their control-pool usage, when the
/// pair it was held for is forgotten. A later request from the peer fetches it again.
pub(crate) fn forget_peer_authority_in_write(
    tx: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
) -> MailboxResult<()> {
    if account == peer {
        return Ok(());
    }
    for tag in [1_u8, 2] {
        let start = prefix(tag, account, peer);
        let keys = {
            let table = tx.open_table(schema::MAILBOX_AUTHORITIES)?;
            let mut keys = Vec::new();
            for entry in table.range(start.as_slice()..)? {
                let (key, _) = entry?;
                if !key.value().starts_with(&start) {
                    break;
                }
                keys.push(key.value().to_vec());
            }
            keys
        };
        for key in keys {
            persistence::remove(tx, schema::MAILBOX_AUTHORITIES, &key)?;
        }
    }
    persistence::remove(tx, schema::MAILBOX_AUTHORITIES, &meta_key(account, peer))
}
pub(crate) fn meta_key(account: AccountId, peer: AccountId) -> Vec<u8> {
    prefix(0, account, peer)
}
fn revocation_key(account: AccountId, peer: AccountId, device: DeviceId) -> Vec<u8> {
    [prefix(2, account, peer).as_slice(), device.as_bytes()].concat()
}

/// Whether the account's own installed authority holds accepted revocation evidence covering
/// `device` at `generation`: the floor index the authority install keeps, never cache absence.
fn own_device_revoked_in_write(
    tx: &redb::WriteTransaction,
    account: AccountId,
    device: DeviceId,
    generation: u32,
) -> MailboxResult<bool> {
    let floor = tx
        .open_table(schema::MAILBOX_AUTHORITIES)?
        .get(revocation_key(account, account, device).as_slice())?
        .map(|v| decode_canonical_body::<ClientRevocationRow>(v.value()))
        .transpose()?;
    match floor {
        Some(row) if row.account != account || row.peer != account || row.device != device => {
            Err(MailboxError::Integrity("revocation index identity"))
        }
        Some(row) => Ok(generation <= row.generation),
        None => Ok(false),
    }
}

mod removal;
