//! Only the device executing a root-authenticated removal may replace an unreadable removed publisher.
use super::*;
use hub_core::mailbox::{
    ids::{SlotId, StoreId},
    storage_types::client_restore::ClientPublicationReference,
};
use redb::{ReadableDatabase, ReadableTable};
fn prefix(account: AccountId, service: StoreId) -> Vec<u8> {
    [
        b"removed-publisher/".as_slice(),
        account.as_bytes(),
        service.as_bytes(),
    ]
    .concat()
}
impl MailboxRepository<'_> {
    /// Installs a root-held roster change and its local publication obligation in the same commit.
    pub fn install_root_slot_removal(
        &self,
        root: &hub_crypto::RootVaultSession,
        prepared: PreparedControlImage,
    ) -> MailboxResult<()> {
        let account = prepared.state.account;
        if root.root().account_id() != account
            || prepared.generation != self.store.database_generation()
        {
            return Err(MailboxError::StateChanged);
        }
        let tx = crate::durable_write(&self.store.database())?;
        for exact in prepared.state.rosters.as_slice() {
            let roster = exact.decode()?;
            let secrets = root.mailbox_root(roster.store_id)?;
            if roster.allocation != secrets.allocation()
                || roster.recovery_key != secrets.recovery_signing().public_key().into_bytes()
            {
                return Err(MailboxError::InvalidInput("root slot removal allocation"));
            }
            let prior = tx
                .open_table(schema::MAILBOX_STORE_CONTROL)?
                .get(store_key(account, roster.store_id).as_slice())?
                .map(|value| {
                    decode_canonical_body::<
                        hub_core::mailbox::storage_types::client_control::ClientStoreControlRow,
                    >(value.value())
                })
                .transpose()?;
            let Some(prior) = prior else {
                return Err(MailboxError::PendingAuthority);
            };
            let prior = prior.roster.decode()?;
            let remaining = roster
                .slots
                .as_slice()
                .iter()
                .map(|slot| slot.decode().map(|slot| slot.slot))
                .collect::<Result<std::collections::BTreeSet<_>, _>>()?;
            for slot in prior.slots.as_slice() {
                let slot = slot.decode()?;
                if remaining.contains(&slot.slot) {
                    continue;
                }
                let key = [
                    prefix(account, roster.store_id),
                    slot.slot.as_bytes().to_vec(),
                ]
                .concat();
                persistence::put(
                    &tx,
                    schema::MAILBOX_STORE_CONTROL,
                    &key,
                    &encode_canonical_body(&ClientPublicationReference {
                        job: slot.slot.into_bytes(),
                        ext: hub_core::mailbox::storage_types::client_restore::PublicationReferenceExtensions {
                            removed_slot_key: Some(slot.slot_key), ..Default::default()
                        },
                    })?,
                )?;
            }
            let start = prefix(account, roster.store_id);
            let end = [start.clone(), vec![255; 17]].concat();
            if tx
                .open_table(schema::MAILBOX_STORE_CONTROL)?
                .range(start.as_slice()..end.as_slice())?
                .take(33)
                .count()
                > 32
            {
                return Err(MailboxError::Capacity(super::super::MailboxPool::Control));
            }
        }
        apply_control_sequence(&tx, &mut [prepared])?;
        tx.commit()?;
        Ok(())
    }
    /// A retained local obligation alone grants no exception if root subsequently re-added the slot.
    pub fn removed_publisher(
        &self,
        account: AccountId,
        service: StoreId,
        slot: SlotId,
    ) -> MailboxResult<bool> {
        let database = self.store.database();
        let read = database.begin_read()?;
        let key = [prefix(account, service), slot.as_bytes().to_vec()].concat();
        if read
            .open_table(schema::MAILBOX_STORE_CONTROL)?
            .get(key.as_slice())?
            .is_none()
        {
            return Ok(false);
        }
        let Some(roster) = self.store_control(account, service)? else {
            return Ok(false);
        };
        Ok(!roster
            .roster
            .decode()?
            .slots
            .as_slice()
            .iter()
            .any(|entry| entry.decode().is_ok_and(|entry| entry.slot == slot)))
    }
    /// Verifies the removed publisher's head with its key retained from the prior root roster.
    pub fn verify_removed_publisher(
        &self,
        account: AccountId,
        service: StoreId,
        allocation: hub_core::mailbox::ids::AllocationId,
        head: &hub_core::mailbox::records::RecordHead,
    ) -> MailboxResult<bool> {
        if !self.removed_publisher(account, service, head.publisher_slot)? {
            return Ok(false);
        }
        let read = self.store.database().begin_read()?;
        let key = [
            prefix(account, service),
            head.publisher_slot.as_bytes().to_vec(),
        ]
        .concat();
        let reference = read
            .open_table(schema::MAILBOX_STORE_CONTROL)?
            .get(key.as_slice())?
            .map(|value| decode_canonical_body::<ClientPublicationReference>(value.value()))
            .transpose()?;
        let Some(key) = reference.and_then(|reference| reference.ext.removed_slot_key) else {
            return Ok(false);
        };
        Ok(hub_crypto::mailbox::verify_record_head(
            hub_core::wire::Ed25519PublicKey::from_bytes(key),
            service,
            allocation,
            head,
        )
        .is_ok())
    }

    /// A verified current replacement discharges at most 32 local root-removal obligations.
    pub fn complete_removed_publication(
        &self,
        account: AccountId,
        service: StoreId,
    ) -> MailboxResult<()> {
        let tx = crate::durable_write(&self.store.database())?;
        let start = prefix(account, service);
        let end = [start.clone(), vec![255; 17]].concat();
        let keys = tx
            .open_table(schema::MAILBOX_STORE_CONTROL)?
            .range(start.as_slice()..end.as_slice())?
            .take(32)
            .map(|item| item.map(|(key, _)| key.value().to_vec()))
            .collect::<Result<Vec<_>, _>>()?;
        if keys.is_empty() {
            return Ok(());
        }
        for key in keys {
            tx.open_table(schema::MAILBOX_STORE_CONTROL)?
                .remove(key.as_slice())?;
        }
        tx.commit()?;
        Ok(())
    }
}
