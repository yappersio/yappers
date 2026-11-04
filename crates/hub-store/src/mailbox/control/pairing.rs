//! Pairing target capture reads only the current owner and bounded signed rosters.
//! No root unlock, grant ledger, pending enrollment or network hint supplies a target.
#![deny(warnings)]

use super::*;
use hub_core::{
    mailbox::{
        bootstrap::{
            MAX_PAIRING_SLOT_TARGETS, MailboxBootstrapSeed, PairingBootstrapAccountRoute,
            PairingSlotTarget,
        },
        storage_types::client_control::{ClientControlRow, ClientStoreControlRow},
    },
    wire::Ed25519PublicKey,
};
use hub_crypto::mailbox::verify_roster;

#[cfg(test)]
mod tests;

impl MailboxRepository<'_> {
    /// Reads the small already approved private fragment for an exact authorization.
    /// This loads no contact/retired-secret/grant collections. Root-free recovery
    /// can reconstruct it after an interrupted approval from the same durable rows.
    pub fn pairing_bootstrap_fragment(
        &self,
        account: AccountId,
        device: DeviceId,
        generation: u32,
        authorization: hub_core::ids::GovernanceOpId,
    ) -> MailboxResult<Option<PairingBootstrapAccountRoute>> {
        use hub_core::{bounded::BoundedVec, mailbox::ticket::DeviceCertificate};
        let read = self.store.database().begin_read()?;
        let control = read.open_table(schema::MAILBOX_CONTROL)?;
        let owner = control
            .get(owner_key(account).as_slice())?
            .map(|row| decode_canonical_body::<ClientControlRow>(row.value()))
            .transpose()?;
        let Some(owner) = owner else {
            return Ok(None);
        };
        if owner.account != account
            || !owner.discovery_ready
            || owner.mrs != owner.authority_mrs
            || owner.mrs != owner.request_mrs
        {
            return Err(MailboxError::PendingAuthority);
        }
        let key = [
            b"certificate/".as_slice(),
            account.as_bytes(),
            device.as_bytes(),
        ]
        .concat();
        let certificate = control
            .get(key.as_slice())?
            .map(|row| {
                decode_canonical_body::<DeviceCertificate>(row.value())
                    .and_then(|cert| CanonicalBytes::<DeviceCertificate, 262>::from_value(&cert))
            })
            .transpose()?
            .ok_or(MailboxError::PendingAuthority)?;
        let cert = certificate.decode()?;
        hub_crypto::mailbox::verify_certificate(account, &cert)?;
        if cert.device_id != device
            || cert.device_generation != generation
            || cert.authorization_id != authorization.into_bytes()
        {
            return Err(MailboxError::PendingAuthority);
        }
        let rows = read.open_table(schema::MAILBOX_STORE_CONTROL)?;
        let mut rosters = Vec::new();
        for row in rows.range(account.as_bytes().as_slice()..)? {
            let (key, bytes) = row?;
            if !key.value().starts_with(account.as_bytes()) {
                break;
            }
            let row = decode_canonical_body::<ClientStoreControlRow>(bytes.value())?;
            if row.account != account || store_key(account, row.store).as_slice() != key.value() {
                return Err(MailboxError::Integrity("pairing fragment roster identity"));
            }
            let roster = row.roster.decode()?;
            if roster.ext.closed == Some(true) || roster.ext.provisional == Some(true) {
                continue;
            }
            if rosters.len() == MAX_PAIRING_SLOT_TARGETS {
                return Err(MailboxError::Capacity(MailboxPool::Control));
            }
            rosters.push(row.roster);
        }
        let seed = MailboxBootstrapSeed {
            mrs: owner.mrs,
            epoch: owner.epoch,
            authority_epoch: owner.authority_epoch,
            request_epoch: owner.request_epoch,
            rosters: BoundedVec::new(rosters)
                .map_err(|_| MailboxError::Integrity("pairing fragment roster count"))?,
            certificate,
            root_bootstrap: owner.root_bootstrap,
            own_authority: owner.own_authority,
            ext: hub_core::mailbox::sync_types::AuthorityKeyGeneration {
                key_epoch: owner.ext.key_epoch,
                ..Default::default()
            },
        };
        Ok(Some(PairingBootstrapAccountRoute {
            mailbox: CanonicalBytes::from_value(&seed)?,
            ext: Default::default(),
        }))
    }

    /// Captures every current durable roster's advisory target in StoreId order.
    /// Missing state returns no targets. Unsupported/unreadable state is typed;
    /// the pairing owner may proceed without targets, leaving stores pending.
    /// Service authorities must come from existing explicit local configuration.
    pub fn pairing_slot_targets(
        &self,
        account: AccountId,
        pins: impl Fn(hub_core::mailbox::ids::StoreId) -> Option<Ed25519PublicKey>,
    ) -> MailboxResult<Vec<CanonicalBytes<PairingSlotTarget, 112>>> {
        let read = self.store.database().begin_read()?;
        let owner = read
            .open_table(schema::MAILBOX_CONTROL)?
            .get(owner_key(account).as_slice())?
            .map(|row| decode_canonical_body::<ClientControlRow>(row.value()))
            .transpose()?;
        let Some(owner) = owner else {
            return Ok(Vec::new());
        };
        if owner.account != account {
            return Err(MailboxError::Integrity("pairing owner identity"));
        }
        let rows = read.open_table(schema::MAILBOX_STORE_CONTROL)?;
        let mut targets = Vec::new();
        for row in rows.range(account.as_bytes().as_slice()..)? {
            let (key, bytes) = row?;
            if !key.value().starts_with(account.as_bytes()) {
                break;
            }
            let row = decode_canonical_body::<ClientStoreControlRow>(bytes.value())?;
            if row.account != account || store_key(account, row.store).as_slice() != key.value() {
                return Err(MailboxError::Integrity("pairing roster identity"));
            }
            let roster = row.roster.decode()?;
            if roster.ext.closed == Some(true) || roster.ext.provisional == Some(true) {
                continue;
            }
            if targets.len() == MAX_PAIRING_SLOT_TARGETS {
                return Err(MailboxError::Capacity(MailboxPool::Control));
            }
            let pin = pins(row.store).ok_or(MailboxError::PendingAuthority)?;
            verify_roster(&roster, pin, row.store, roster.allocation)?;
            targets.push(CanonicalBytes::from_value(&PairingSlotTarget {
                store_id: roster.store_id,
                allocation: roster.allocation,
                ext: Default::default(),
            })?);
        }
        Ok(targets)
    }
}
