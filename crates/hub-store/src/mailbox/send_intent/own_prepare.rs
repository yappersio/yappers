//! Initial own destinations derive only from the current root-verified control image.
//! The writer checks the local actor and every exact control source before admission.
use super::*;
use hub_core::mailbox::ids::GrantId;
use hub_crypto::{DeviceKeyBundle, mailbox::MailboxSecret};
use zeroize::Zeroizing;
#[cfg(test)]
mod tests;

impl MailboxRepository<'_> {
    /// Installs one/two current own-history destinations without caller-provided grants.
    /// Prepared sealed history stays exact; stale identity, owner or roster rolls back.
    pub fn prepare_own_send(
        &self,
        device: &DeviceKeyBundle,
        key: SendKey,
        expected: u64,
    ) -> MailboxResult<ClientSendRow> {
        if key.kind != InnerKind::OWN_HISTORY {
            return Err(MailboxError::InvalidInput("own send kind"));
        }
        self.check_current_device(key.account, device)?;
        let local = self.local_receive_witness(key.account, device)?;
        let owner = self
            .current_control_image(key.account)?
            .ok_or(MailboxError::PendingAuthority)?;
        let secret = MailboxSecret::from_bytes(Zeroizing::new(owner.row().mrs));
        let bootstrap = owner.row().root_bootstrap.decode()?;
        let mut sources = Vec::new();
        let mut tickets = Vec::new();
        for entry in bootstrap.entries.as_slice() {
            let service = entry.decode()?.store_id;
            let control = self
                .store_control(key.account, service)?
                .ok_or(MailboxError::PendingAuthority)?;
            let roster = control.roster.decode()?;
            if control.account != key.account
                || control.store != service
                || roster.store_id != service
                || roster.epoch != owner.row().epoch
            {
                return Err(MailboxError::PendingAuthority);
            }
            tickets.push(StoreTicket {
                store_id: service,
                grant_id: GrantId::from_bytes([0; 16]),
                grant_revision: 0,
                write_seed: [0; 32],
                outer_key: secret
                    .outer_key(service, roster.epoch)?
                    .public_key()
                    .into_bytes(),
                epoch: roster.epoch,
                copy_key: *secret.own_copy_key(service)?,
                retention_seconds: u32::from(roster.plan.decode()?.retention_days)
                    .checked_mul(86400)
                    .ok_or(MailboxError::Integrity("own retention"))?,
                ext: Default::default(),
            });
            sources.push((service, encode_canonical_body(&control)?));
        }
        let tx = crate::durable_write(&self.store.database())?;
        local.check(self.store, owner.database_generation(), &tx)?;
        let actual = tx
            .open_table(schema::MAILBOX_CONTROL)?
            .get(super::super::control::owner_key(key.account).as_slice())?
            .map(|raw| *blake3::hash(raw.value()).as_bytes());
        if actual != Some(owner.fingerprint()) {
            return Err(MailboxError::StateChanged);
        }
        for (service, exact) in sources {
            let current = tx
                .open_table(schema::MAILBOX_STORE_CONTROL)?
                .get(super::super::control::store_key(key.account, service).as_slice())?
                .map(|raw| raw.value().to_vec());
            if current.as_deref() != Some(exact.as_slice()) {
                return Err(MailboxError::StateChanged);
            }
        }
        let row = compact::prepare_send_in_write(&tx, key, expected, &tickets)?;
        tx.commit()?;
        Ok(row)
    }
}
