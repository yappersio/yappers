//! Own variants derive keys only from the current installed root-verified owner image.

use super::*;
use hub_core::mailbox::{ids::GrantId, storage_types::client_control::ClientStoreControlRow};
use hub_crypto::mailbox::MailboxSecret;
use zeroize::Zeroizing;

impl MailboxRepository<'_> {
    /// Prepares grant-zero own history from the installed current MRS and exact verified root roster.
    /// No root key, caller-supplied capability or unverified epoch assertion is accepted.
    pub fn prepare_own_epoch_variant(
        &self,
        key: SendKey,
        expected: u64,
        store: StoreId,
        now_ms: u64,
    ) -> MailboxResult<Option<PreparedEpochVariant>> {
        let current = self
            .current_control_image(key.account)?
            .ok_or(MailboxError::PendingAuthority)?;
        let generation = current.database_generation();
        let control = self
            .store_control(key.account, store)?
            .ok_or(MailboxError::PendingAuthority)?;
        let roster = control.roster.decode()?;
        if control.account != key.account
            || control.store != store
            || roster.store_id != store
            || roster.epoch != current.row().epoch
        {
            return Err(MailboxError::PendingAuthority);
        }
        let intent = self.load_send(key)?.ok_or(MailboxError::NotFound)?;
        if key.kind != InnerKind::OWN_HISTORY || intent.row.peer != key.account {
            return Err(MailboxError::InvalidInput("own epoch authority scope"));
        }
        let secret = MailboxSecret::from_bytes(Zeroizing::new(current.row().mrs));
        let ticket = StoreTicket {
            store_id: store,
            grant_id: GrantId::from_bytes([0; 16]),
            grant_revision: 0,
            write_seed: [0; 32],
            outer_key: secret
                .outer_key(store, roster.epoch)?
                .public_key()
                .into_bytes(),
            epoch: roster.epoch,
            copy_key: *secret.own_copy_key(store)?,
            retention_seconds: u32::from(roster.plan.decode()?.retention_days)
                .checked_mul(86400)
                .ok_or(MailboxError::Integrity("own retention"))?,
            ext: Default::default(),
        };
        let next = prepare(
            &intent,
            expected,
            CanonicalBytes::from_value(&ticket)?,
            now_ms,
            true,
        )?;
        if self.store.database_generation() != generation {
            return Err(MailboxError::StateChanged);
        }
        Ok(next.map(|next| PreparedEpochVariant {
            key,
            expected,
            generation,
            authority: Authority::Owner {
                fingerprint: current.fingerprint(),
                store,
                roster: control.roster.as_bytes().to_vec(),
            },
            next,
        }))
    }
}

pub(super) fn check(
    tx: &redb::WriteTransaction,
    account: AccountId,
    fingerprint: [u8; 32],
    store: StoreId,
    roster: &[u8],
) -> MailboxResult<()> {
    let actual = tx
        .open_table(schema::MAILBOX_CONTROL)?
        .get(control::owner_key(account).as_slice())?
        .map(|v| *blake3::hash(v.value()).as_bytes());
    let current = tx
        .open_table(schema::MAILBOX_STORE_CONTROL)?
        .get(control::store_key(account, store).as_slice())?
        .map(|v| decode_canonical_body::<ClientStoreControlRow>(v.value()))
        .transpose()?
        .ok_or(MailboxError::StateChanged)?;
    if actual != Some(fingerprint)
        || current.account != account
        || current.store != store
        || current.roster.as_bytes() != roster
    {
        return Err(MailboxError::StateChanged);
    }
    Ok(())
}
