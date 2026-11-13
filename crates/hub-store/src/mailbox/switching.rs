//! Verification evidence is local to one root device, exact selection and source generation.
use super::{MailboxError, MailboxRepository, MailboxResult, schema};
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, DeviceId},
    mailbox::{
        ids::StoreId,
        storage_types::client_enrollment::{ClientMailboxCheck, ClientMailboxUpdate},
    },
};
use redb::{ReadableDatabase, ReadableTable};
#[cfg(test)]
mod tests;

/// At most four new friend controls per second, across process restarts as well as live wakes.
pub const MAILBOX_UPDATE_SPACING_MS: u64 = 250;

/// The key suffix of a closed store's first final-read attempt (MC-7).
const CLOSED_READ_SINCE_SUFFIX: &[u8] = b"closed-read-since";

/// MC-8: whether the next friend update paced for `next_at_ms` may go at `now_ms`. A pace
/// further ahead than one spacing can only come from a clock that moved back since it was
/// written; it is due rather than holding the queue until the clock catches up.
fn pace_due(next_at_ms: u64, now_ms: u64) -> bool {
    now_ms >= next_at_ms || next_at_ms > now_ms.saturating_add(MAILBOX_UPDATE_SPACING_MS)
}

fn key(account: AccountId, suffix: &[u8]) -> Vec<u8> {
    [account.as_bytes().as_slice(), suffix].concat()
}
fn update_key(account: AccountId, peer: AccountId, staged: bool) -> Vec<u8> {
    key(
        account,
        &[&[u8::from(staged)][..], peer.as_bytes()].concat(),
    )
}
impl MailboxRepository<'_> {
    /// Bounded coverage/status counters over per-friend work in one current generation.
    pub fn mailbox_update_progress(
        &self,
        account: AccountId,
        generation: u32,
    ) -> MailboxResult<(usize, usize, usize)> {
        let tx = self.store.database().begin_read()?;
        let mut counts = (0, 0, 0);
        for item in tx
            .open_table(schema::MAILBOX_UPDATES)?
            .range(account.as_bytes().as_slice()..)?
        {
            let (k, v) = item?;
            if !k.value().starts_with(account.as_bytes()) {
                break;
            }
            if k.value().len() == 32 {
                continue;
            }
            let job: ClientMailboxUpdate = decode_canonical_body(v.value())?;
            if job.generation != generation {
                continue;
            }
            counts.0 += 1;
            if job.staged {
                counts.1 += 1;
                let key = super::send_intent::SendKey {
                    account,
                    logical_id: job.logical,
                    revision: 0,
                    kind: hub_core::mailbox::copy::InnerKind::TICKET_EXCHANGE,
                };
                if let Some(send) = self.load_send(key)?
                    && send.row.hard_complete
                    && send.row.progress
                        != hub_core::mailbox::storage_types::client_send::DeliveryProgress::SENDING
                {
                    counts.2 += 1;
                }
            }
        }
        Ok(counts)
    }
    /// Point-read publication barrier for the first friend update in this generation.
    pub fn mailbox_updates_started(
        &self,
        account: AccountId,
        generation: u32,
    ) -> MailboxResult<bool> {
        let row = self
            .store
            .database()
            .begin_read()?
            .open_table(schema::MAILBOX_UPDATES)?
            .get(account.as_bytes().as_slice())?
            .map(|value| {
                decode_canonical_body::<
                    hub_core::mailbox::storage_types::client_enrollment::ClientMailboxUpdatePace,
                >(value.value())
            })
            .transpose()?;
        Ok(row.is_some_and(|row| {
            row.account == account && row.generation == generation && row.published
        }))
    }
    /// Whether any current-generation artifacts still need their first custody.
    pub fn mailbox_updates_staged(
        &self,
        account: AccountId,
        generation: u32,
    ) -> MailboxResult<bool> {
        let row = self
            .store
            .database()
            .begin_read()?
            .open_table(schema::MAILBOX_UPDATES)?
            .get(account.as_bytes().as_slice())?
            .map(|value| {
                decode_canonical_body::<
                    hub_core::mailbox::storage_types::client_enrollment::ClientMailboxUpdatePace,
                >(value.value())
            })
            .transpose()?;
        Ok(row.is_some_and(|row| row.generation == generation && row.staged > 0))
    }
    /// Read-only pacing hint; the durable staging writer checks it again.
    pub fn mailbox_update_ready(
        &self,
        account: AccountId,
        generation: u32,
        now_ms: u64,
    ) -> MailboxResult<bool> {
        let row = self
            .store
            .database()
            .begin_read()?
            .open_table(schema::MAILBOX_UPDATES)?
            .get(account.as_bytes().as_slice())?
            .map(|value| {
                decode_canonical_body::<
                    hub_core::mailbox::storage_types::client_enrollment::ClientMailboxUpdatePace,
                >(value.value())
            })
            .transpose()?;
        Ok(row.is_none_or(|row| row.generation != generation || pace_due(row.next_at_ms, now_ms)))
    }
    /// Test fixtures: queues `jobs` as a provider switch does.
    #[cfg(any(test, feature = "test-support"))]
    pub fn queue_mailbox_updates_for_test(
        &self,
        jobs: &[ClientMailboxUpdate],
    ) -> MailboxResult<()> {
        let tx = crate::durable_write(&self.store.database())?;
        queue_updates(&tx, jobs)?;
        tx.commit()?;
        Ok(())
    }
    /// Drops superseded publication work without creating a send.
    pub fn discard_mailbox_update(&self, job: &ClientMailboxUpdate) -> MailboxResult<()> {
        let tx = crate::durable_write(&self.store.database())?;
        tx.open_table(schema::MAILBOX_UPDATES)?
            .remove(update_key(job.account, job.peer, false).as_slice())?;
        tx.commit()?;
        Ok(())
    }
    /// Whether this device completed its final read under the exact closed roster revision.
    pub fn closed_mailbox_read(
        &self,
        account: AccountId,
        device: DeviceId,
        store: StoreId,
        revision: u64,
    ) -> MailboxResult<bool> {
        let k = key(
            account,
            &[store.as_bytes().as_slice(), device.as_bytes()].concat(),
        );
        let row = self
            .store
            .database()
            .begin_read()?
            .open_table(schema::MAILBOX_CHECKS)?
            .get(k.as_slice())?
            .map(|value| {
                decode_canonical_body::<
                    hub_core::mailbox::storage_types::client_control::ClientControlRevision,
                >(value.value())
            })
            .transpose()?;
        Ok(row.is_some_and(|row| row.account == account && row.revision == revision))
    }
    /// MC-7: whether the final read of `store`, closed at `revision`, is due no more: this device
    /// first wanted it at least the longest retention ago
    /// ([`hub_core::mailbox::provisioning::MAX_RETENTION_SECONDS`]), so every copy the store held
    /// has expired there. The first call for a revision records `now_ms` as that start.
    pub fn closed_mailbox_read_expired(
        &self,
        account: AccountId,
        device: DeviceId,
        store: StoreId,
        revision: u64,
        now_ms: u64,
    ) -> MailboxResult<bool> {
        let k = key(
            account,
            &[
                store.as_bytes().as_slice(),
                device.as_bytes(),
                CLOSED_READ_SINCE_SUFFIX,
            ]
            .concat(),
        );
        let held = self
            .store
            .database()
            .begin_read()?
            .open_table(schema::MAILBOX_CHECKS)?
            .get(k.as_slice())?
            .and_then(|value| <[u8; 16]>::try_from(value.value()).ok())
            .map(|value| {
                let (held_revision, since) = value.split_at(8);
                (
                    u64::from_be_bytes(held_revision.try_into().unwrap_or([0; 8])),
                    u64::from_be_bytes(since.try_into().unwrap_or([0; 8])),
                )
            })
            .filter(|(held_revision, _)| *held_revision == revision);
        let since = match held {
            Some((_, since)) => since,
            None => {
                let mut value = [0_u8; 16];
                value[..8].copy_from_slice(&revision.to_be_bytes());
                value[8..].copy_from_slice(&now_ms.to_be_bytes());
                let tx = crate::durable_write(&self.store.database())?;
                tx.open_table(schema::MAILBOX_CHECKS)?
                    .insert(k.as_slice(), value.as_slice())?;
                tx.commit()?;
                now_ms
            }
        };
        Ok(now_ms.saturating_sub(since)
            >= u64::from(hub_core::mailbox::provisioning::MAX_RETENTION_SECONDS) * 1_000)
    }
    /// Records only an authenticated empty final read after the root's closure was applied.
    pub fn finish_closed_mailbox_read(
        &self,
        account: AccountId,
        device: DeviceId,
        store: StoreId,
        revision: u64,
    ) -> MailboxResult<()> {
        let control = self
            .store_control(account, store)?
            .ok_or(MailboxError::PendingAuthority)?;
        let roster = control.roster.decode()?;
        if roster.revision != revision || roster.ext.closed != Some(true) {
            return Err(MailboxError::StateChanged);
        }
        let tx = crate::durable_write(&self.store.database())?;
        let k = key(
            account,
            &[store.as_bytes().as_slice(), device.as_bytes()].concat(),
        );
        let row = hub_core::mailbox::storage_types::client_control::ClientControlRevision {
            account,
            revision,
            ext: Default::default(),
        };
        tx.open_table(schema::MAILBOX_CHECKS)?
            .insert(k.as_slice(), encode_canonical_body(&row)?.as_slice())?;
        tx.commit()?;
        Ok(())
    }
    /// Loads at most one provider's bounded verification work, including interrupted cleanup.
    pub fn mailbox_check(
        &self,
        account: AccountId,
        store: StoreId,
    ) -> MailboxResult<Option<ClientMailboxCheck>> {
        self.store
            .database()
            .begin_read()?
            .open_table(schema::MAILBOX_CHECKS)?
            .get(key(account, store.as_bytes()).as_slice())?
            .map(|v| decode_canonical_body(v.value()).map_err(Into::into))
            .transpose()
    }
    /// Persists the probe before allocation, grant or PUT effects; never writes a friend update.
    pub fn save_mailbox_check(&self, check: &ClientMailboxCheck) -> MailboxResult<()> {
        if check
            .copy
            .as_ref()
            .is_some_and(|copy| copy.as_bytes().len() > 4400)
        {
            return Err(MailboxError::InvalidInput("mailbox probe size"));
        }
        let tx = crate::durable_write(&self.store.database())?;
        tx.open_table(schema::MAILBOX_CHECKS)?.insert(
            key(check.account, check.store.as_bytes()).as_slice(),
            encode_canonical_body(check)?.as_slice(),
        )?;
        tx.commit()?;
        Ok(())
    }
    /// Requires every check and fresh typed consent before the root changes advertised providers.
    #[expect(
        clippy::too_many_arguments,
        reason = "Consent binds account, device, exact selection, source generation and verification time."
    )]
    pub fn require_mailbox_checks(
        &self,
        account: AccountId,
        device: DeviceId,
        stores: &[StoreId],
        selection: [u8; 32],
        source_generation: u32,
        now: u64,
        confirmed: bool,
    ) -> MailboxResult<Vec<ClientMailboxCheck>> {
        if !(1..=2).contains(&stores.len()) {
            return Err(MailboxError::InvalidInput("mailbox provider count"));
        }
        stores
            .iter()
            .map(|store| {
                let check = self
                    .mailbox_check(account, *store)?
                    .ok_or(MailboxError::PendingAuthority)?;
                if check.device != device
                    || check.selection != selection
                    || check.source_generation != source_generation
                    || check.passed != 63
                    || check.cleanup_pending
                    || check.checked_at > now
                    || now.saturating_sub(check.checked_at) > 120_000
                    || confirmed && !check.confirmed
                {
                    return Err(MailboxError::PendingAuthority);
                }
                Ok(check)
            })
            .collect()
    }
    /// One due friend job; source ordering and its artifact identity survive restart.
    pub fn next_mailbox_update(
        &self,
        account: AccountId,
    ) -> MailboxResult<Option<ClientMailboxUpdate>> {
        let tx = self.store.database().begin_read()?;
        let prefix = key(account, &[0]);
        for item in tx
            .open_table(schema::MAILBOX_UPDATES)?
            .range(prefix.as_slice()..)?
        {
            let (k, v) = item?;
            if !k.value().starts_with(&prefix) {
                break;
            }
            let job: ClientMailboxUpdate = decode_canonical_body(v.value())?;
            if !job.staged {
                return Ok(Some(job));
            }
        }
        Ok(None)
    }
    /// Stages the exact signed artifact and marks its job in the same durable writer.
    pub fn stage_mailbox_update(
        &self,
        job: &ClientMailboxUpdate,
        draft: &super::send_intent::CompactSend,
        now_ms: u64,
    ) -> MailboxResult<bool> {
        let tx = crate::durable_write(&self.store.database())?;
        let k = update_key(job.account, job.peer, false);
        let owner = tx
            .open_table(schema::MAILBOX_CONTROL)?
            .get(super::control::owner_key(job.account).as_slice())?
            .map(|value| {
                decode_canonical_body::<
                    hub_core::mailbox::storage_types::client_control::ClientControlRow,
                >(value.value())
            })
            .transpose()?
            .ok_or(MailboxError::PendingAuthority)?;
        if owner.authority_epoch != job.generation {
            return Err(MailboxError::Stale);
        }
        let stored: ClientMailboxUpdate = tx
            .open_table(schema::MAILBOX_UPDATES)?
            .get(k.as_slice())?
            .map(|v| decode_canonical_body(v.value()))
            .transpose()?
            .ok_or(MailboxError::NotFound)?;
        if stored != *job
            || draft.key().logical_id != job.logical
            || draft.row().account != job.account
            || draft.row().peer != job.peer
            || draft.row().ext.mailbox_update != Some(job.generation)
        {
            return Err(MailboxError::StateChanged);
        }
        let pace = tx
            .open_table(schema::MAILBOX_UPDATES)?
            .get(job.account.as_bytes().as_slice())?
            .map(|value| {
                decode_canonical_body::<
                    hub_core::mailbox::storage_types::client_enrollment::ClientMailboxUpdatePace,
                >(value.value())
            })
            .transpose()?;
        if pace.as_ref().is_some_and(|pace| {
            pace.generation == job.generation && !pace_due(pace.next_at_ms, now_ms)
        }) {
            return Ok(false);
        }
        super::send_intent::insert_compact_send_in_write(&tx, draft)?;
        let mut staged = job.clone();
        staged.staged = true;
        tx.open_table(schema::MAILBOX_UPDATES)?
            .remove(k.as_slice())?;
        tx.open_table(schema::MAILBOX_UPDATES)?.insert(
            update_key(job.account, job.peer, true).as_slice(),
            encode_canonical_body(&staged)?.as_slice(),
        )?;
        let marker = hub_core::mailbox::storage_types::client_enrollment::ClientMailboxUpdatePace {
            account: job.account,
            generation: job.generation,
            next_at_ms: now_ms.saturating_add(MAILBOX_UPDATE_SPACING_MS),
            staged: pace
                .as_ref()
                .filter(|pace| pace.generation == job.generation)
                .map_or(0, |pace| pace.staged)
                .checked_add(1)
                .ok_or(MailboxError::InvalidInput("mailbox update count"))?,
            published: pace
                .as_ref()
                .is_some_and(|pace| pace.generation == job.generation && pace.published),
            ext: Default::default(),
        };
        tx.open_table(schema::MAILBOX_UPDATES)?.insert(
            job.account.as_bytes().as_slice(),
            encode_canonical_body(&marker)?.as_slice(),
        )?;
        tx.commit()?;
        Ok(true)
    }
}

pub(in crate::mailbox) fn observe_published(
    tx: &redb::WriteTransaction,
    row: &hub_core::mailbox::storage_types::client_send::ClientSendRow,
) -> MailboxResult<()> {
    if row.kind != hub_core::mailbox::copy::InnerKind::TICKET_EXCHANGE {
        return Ok(());
    }
    let Some(generation) = row.ext.mailbox_update else {
        return Ok(());
    };
    if !row
        .destinations
        .as_slice()
        .iter()
        .any(|value| value.decode().is_ok_and(|value| value.ever_committed))
    {
        return Ok(());
    }
    let pace = tx
        .open_table(schema::MAILBOX_UPDATES)?
        .get(row.account.as_bytes().as_slice())?
        .map(|value| {
            decode_canonical_body::<
                hub_core::mailbox::storage_types::client_enrollment::ClientMailboxUpdatePace,
            >(value.value())
        })
        .transpose()?;
    if let Some(mut pace) = pace
        && pace.generation == generation
        && !pace.published
    {
        pace.published = true;
        tx.open_table(schema::MAILBOX_UPDATES)?.insert(
            row.account.as_bytes().as_slice(),
            encode_canonical_body(&pace)?.as_slice(),
        )?;
    }
    Ok(())
}

pub(in crate::mailbox) fn queue_updates(
    tx: &redb::WriteTransaction,
    jobs: &[ClientMailboxUpdate],
) -> MailboxResult<()> {
    for job in jobs {
        tx.open_table(schema::MAILBOX_UPDATES)?.insert(
            update_key(job.account, job.peer, false).as_slice(),
            encode_canonical_body(job)?.as_slice(),
        )?;
        tx.open_table(schema::MAILBOX_UPDATES)?
            .remove(update_key(job.account, job.peer, true).as_slice())?;
    }
    Ok(())
}
