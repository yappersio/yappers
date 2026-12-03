//! Bounded later-store enrollment state shares charged control storage and governance CAS.
use super::{MailboxError, MailboxPool, MailboxRepository, MailboxResult, control, schema};
use hub_core::{
    bounded::BoundedVec,
    codec::{CanonicalBody, CanonicalBytes, decode_canonical_body, encode_canonical_body},
    ids::AccountId,
    mailbox::{
        bootstrap::{SlotProposalBatch, SlotProposalPurpose},
        ids::StoreId,
        storage_types::client_enrollment::{ClientEnrollmentProposals, ClientPendingEnrollment},
    },
};
use hub_crypto::mailbox::{SlotProposalContext, enrollment_readiness, verify_slot_proposal_batch};
use redb::{ReadableDatabase, ReadableTable};

mod approved;
mod complete;
mod limit;
mod retention;
pub(in crate::mailbox) use complete::complete_in_write;

/// bound: live -- bounded by live state; rows of finished or removed items are deleted.
const MAX_TARGETS: usize = hub_core::mailbox::sync_types::MAX_OWNED_STORES;
impl MailboxRepository<'_> {
    /// Exact pending verified targets; missing devices are re-evaluated against current governance.
    pub fn pending_store_enrollments(
        &self,
        account: AccountId,
    ) -> MailboxResult<Vec<ClientPendingEnrollment>> {
        let read = self.store.database().begin_read()?;
        rows(&read, &prefix(b"enrollment/", account))
    }
    /// Exact signed proof sets, advisory until root verifies the target certificate and all devices.
    pub fn enrollment_proposals(
        &self,
        account: AccountId,
    ) -> MailboxResult<Vec<ClientEnrollmentProposals>> {
        let read = self.store.database().begin_read()?;
        rows(&read, &prefix(b"slot-proposals/", account))
    }

    /// Persists one attended signup target and its original device proof before siblings are online.
    /// No roster, discovery route or ready state is created by this write.
    pub fn begin_store_enrollment(
        &self,
        mut pending: ClientPendingEnrollment,
        own: SlotProposalBatch,
    ) -> MailboxResult<()> {
        self.check_store_enrollment_limit(pending.account, pending.store)?;
        let authority = self
            .load_control_authority(pending.account, pending.account)?
            .ok_or(MailboxError::PendingAuthority)?;
        let manifest = authority
            .manifest()
            .map_err(|_| MailboxError::PendingAuthority)?;
        let certificate = pending.certificate.decode()?;
        if certificate.store_id != pending.store
            || pending.introduction.decode()?.store_id != pending.store
        {
            return Err(MailboxError::InvalidInput("enrollment target binding"));
        }
        let context = SlotProposalContext::enrollment(&certificate)?;
        let proof = verify_slot_proposal_batch(&own, &context, manifest)?;
        pending.missing = BoundedVec::new(
            enrollment_readiness(manifest, &context, &[proof])?
                .missing_devices()
                .to_vec(),
        )
        .map_err(|_| MailboxError::Capacity(MailboxPool::Control))?;
        let frontier = crate::PeerCommitAuthority::new(authority.governance_heads().to_vec())
            .map_err(|_| MailboxError::PendingAuthority)?;
        let db = self.store.database();
        let tx = crate::durable_write(&db)?;
        let owner = tx
            .open_table(schema::MAILBOX_CONTROL)?
            .get(control::owner_key(pending.account).as_slice())?
            .map(|value| {
                decode_canonical_body::<
                    hub_core::mailbox::storage_types::client_control::ClientControlRow,
                >(value.value())
            })
            .transpose()?;
        if let Some(owner) = owner {
            limit::check_pair_in_write(&tx, pending.account, pending.store, &owner)?;
        }
        if !frontier.matches_in_write(&tx, pending.account)? {
            return Err(MailboxError::StateChanged);
        }
        let target_key = key(b"enrollment/", pending.account, pending.store);
        if let Some(old) = get::<ClientPendingEnrollment>(&tx, &target_key)? {
            pending.ext = old.ext;
        }
        let proposals_key = key(b"slot-proposals/", pending.account, pending.store);
        if get::<ClientEnrollmentProposals>(&tx, &proposals_key)?
            .is_some_and(|proposals| proposals.context != own.context)
        {
            control::persistence::remove(&tx, schema::MAILBOX_CONTROL, &proposals_key)?;
        }
        put(
            &tx,
            &target_key,
            &pending,
            &prefix(b"enrollment/", pending.account),
        )?;
        merge(&tx, pending.account, pending.store, own, b"slot-proposals/")?;
        tx.commit()?;
        Ok(())
    }
    /// Receives a device-signed proof on an authenticated own-account session.
    /// The accepted manifest and durable governance frontier must still agree in the writer.
    pub fn record_enrollment_proposal(
        &self,
        account: AccountId,
        batch: SlotProposalBatch,
    ) -> MailboxResult<bool> {
        let authority = self
            .load_control_authority(account, account)?
            .ok_or(MailboxError::PendingAuthority)?;
        let manifest = authority
            .manifest()
            .map_err(|_| MailboxError::PendingAuthority)?;
        let target = target(&batch)?;
        // The offer's context is advisory here; root checks the real certificate at completion.
        hub_crypto::mailbox::verify_enrollment_offer(&batch, manifest)?;
        let frontier = crate::PeerCommitAuthority::new(authority.governance_heads().to_vec())
            .map_err(|_| MailboxError::PendingAuthority)?;
        let db = self.store.database();
        let tx = crate::durable_write(&db)?;
        if !frontier.matches_in_write(&tx, account)? {
            return Err(MailboxError::StateChanged);
        }
        if account != batch.account {
            return Err(MailboxError::InvalidInput("enrollment account"));
        }
        if let Some(pending) =
            get::<ClientPendingEnrollment>(&tx, &key(b"enrollment/", account, target))?
        {
            let context = SlotProposalContext::enrollment(&pending.certificate.decode()?)?;
            verify_slot_proposal_batch(&batch, &context, manifest)?;
        } else if complete::already_enrolled(&tx, account, target, &batch)? {
            let changed = merge(&tx, account, target, batch, b"approved-slots/")?;
            tx.commit()?;
            return Ok(changed);
        }
        let changed = merge(&tx, account, target, batch, b"slot-proposals/")?;
        tx.commit()?;
        Ok(changed)
    }
    /// Updates the explicit missing-device state after rechecking all current signed proofs.
    pub fn store_enrollment_readiness(
        &self,
        account: AccountId,
        store: StoreId,
    ) -> MailboxResult<ClientPendingEnrollment> {
        let authority = self
            .load_control_authority(account, account)?
            .ok_or(MailboxError::PendingAuthority)?;
        let manifest = authority
            .manifest()
            .map_err(|_| MailboxError::PendingAuthority)?;
        let frontier = crate::PeerCommitAuthority::new(authority.governance_heads().to_vec())
            .map_err(|_| MailboxError::PendingAuthority)?;
        let db = self.store.database();
        let tx = crate::durable_write(&db)?;
        if !frontier.matches_in_write(&tx, account)? {
            return Err(MailboxError::StateChanged);
        }
        let id = key(b"enrollment/", account, store);
        let mut pending =
            get::<ClientPendingEnrollment>(&tx, &id)?.ok_or(MailboxError::NotFound)?;
        let context = SlotProposalContext::enrollment(&pending.certificate.decode()?)?;
        let mut proposals =
            get::<ClientEnrollmentProposals>(&tx, &key(b"slot-proposals/", account, store))?
                .ok_or(MailboxError::PendingAuthority)?;
        let batches = proposals
            .proposals
            .as_slice()
            .iter()
            .map(|value| value.decode())
            .collect::<Result<Vec<_>, _>>()?;
        let valid = batches
            .iter()
            .filter(|batch| {
                manifest
                    .id_body
                    .active_devices
                    .as_slice()
                    .iter()
                    .any(|entry| {
                        entry.device_id == batch.device
                            && entry.device_generation == batch.generation
                    })
            })
            .map(|batch| verify_slot_proposal_batch(batch, &context, manifest))
            .collect::<Result<Vec<_>, _>>()?;
        pending.missing = BoundedVec::new(
            enrollment_readiness(manifest, &context, &valid)?
                .missing_devices()
                .to_vec(),
        )
        .map_err(|_| MailboxError::Capacity(MailboxPool::Control))?;
        let original_count = proposals.proposals.len();
        proposals.proposals = BoundedVec::new(
            proposals
                .proposals
                .into_inner()
                .into_iter()
                .zip(batches.iter())
                .filter(|(_, batch)| {
                    manifest
                        .id_body
                        .active_devices
                        .as_slice()
                        .iter()
                        .any(|entry| {
                            entry.device_id == batch.device
                                && entry.device_generation == batch.generation
                        })
                })
                .map(|(exact, _)| exact)
                .collect(),
        )
        .map_err(|_| MailboxError::Capacity(MailboxPool::Control))?;
        if proposals.proposals.len() != original_count {
            control::persistence::put(
                &tx,
                schema::MAILBOX_CONTROL,
                &key(b"slot-proposals/", account, store),
                &encode_canonical_body(&proposals)?,
            )?;
        }
        control::persistence::put(
            &tx,
            schema::MAILBOX_CONTROL,
            &id,
            &encode_canonical_body(&pending)?,
        )?;
        tx.commit()?;
        Ok(pending)
    }
}

fn target(batch: &SlotProposalBatch) -> MailboxResult<StoreId> {
    if batch.purpose != SlotProposalPurpose::ENROLLMENT || batch.proposals.len() != 1 {
        return Err(MailboxError::InvalidInput(
            "one enrollment certificate per batch",
        ));
    }
    Ok(batch
        .proposals
        .as_slice()
        .first()
        .ok_or(MailboxError::InvalidInput("empty slot proposal"))?
        .decode()?
        .store_id)
}
fn merge(
    tx: &redb::WriteTransaction,
    account: AccountId,
    store: StoreId,
    batch: SlotProposalBatch,
    kind: &[u8],
) -> MailboxResult<bool> {
    if target(&batch)? != store {
        return Err(MailboxError::InvalidInput("enrollment store"));
    }
    let id = key(kind, account, store);
    let mut row = get::<ClientEnrollmentProposals>(tx, &id)?.unwrap_or(ClientEnrollmentProposals {
        account,
        store,
        context: batch.context,
        proposals: BoundedVec::new(Vec::new())
            .map_err(|_| MailboxError::Capacity(MailboxPool::Control))?,
        ext: Default::default(),
    });
    if row.context != batch.context {
        if kind != b"approved-slots/" {
            return Err(MailboxError::Conflict);
        }
        row.context = batch.context;
        row.proposals = BoundedVec::new(Vec::new())
            .map_err(|_| MailboxError::Capacity(MailboxPool::Control))?;
    }
    if kind == b"approved-slots/" {
        let mut retained = Vec::new();
        for exact in row.proposals.into_inner() {
            if complete::already_enrolled(tx, account, store, &exact.decode()?)? {
                retained.push(exact);
            }
        }
        row.proposals =
            BoundedVec::new(retained).map_err(|_| MailboxError::Capacity(MailboxPool::Control))?;
    }
    let mut proposals = row.proposals.into_inner();
    let exact = CanonicalBytes::from_value(&batch)?;
    if let Some(index) = proposals.iter().position(|value| {
        value
            .decode()
            .is_ok_and(|value| value.device == batch.device)
    }) {
        let old = proposals.get_mut(index).ok_or(MailboxError::StateChanged)?;
        if *old == exact {
            return Ok(false);
        }
        *old = exact;
    } else {
        proposals.push(exact);
    }
    proposals.sort_by_key(|value| value.decode().map(|value| value.device).ok());
    row.proposals =
        BoundedVec::new(proposals).map_err(|_| MailboxError::Capacity(MailboxPool::Control))?;
    put(tx, &id, &row, &prefix(kind, account))?;
    Ok(true)
}
fn prefix(kind: &[u8], account: AccountId) -> Vec<u8> {
    [kind, account.as_bytes()].concat()
}
fn key(kind: &[u8], account: AccountId, store: StoreId) -> Vec<u8> {
    [prefix(kind, account).as_slice(), store.as_bytes()].concat()
}
fn get<T: CanonicalBody>(tx: &redb::WriteTransaction, key: &[u8]) -> MailboxResult<Option<T>> {
    Ok(tx
        .open_table(schema::MAILBOX_CONTROL)?
        .get(key)?
        .map(|value| decode_canonical_body(value.value()))
        .transpose()?)
}
fn rows<T: CanonicalBody>(read: &redb::ReadTransaction, prefix: &[u8]) -> MailboxResult<Vec<T>> {
    let mut result = Vec::new();
    for entry in read
        .open_table(schema::MAILBOX_CONTROL)?
        .range(prefix..)?
        .take(MAX_TARGETS + 1)
    {
        let (key, value) = entry?;
        if !key.value().starts_with(prefix) {
            break;
        }
        if result.len() == MAX_TARGETS {
            return Err(MailboxError::Integrity("enrollment target count"));
        }
        result.push(decode_canonical_body(value.value())?);
    }
    Ok(result)
}
fn put<T: CanonicalBody>(
    tx: &redb::WriteTransaction,
    key: &[u8],
    value: &T,
    prefix: &[u8],
) -> MailboxResult<()> {
    let table = tx.open_table(schema::MAILBOX_CONTROL)?;
    if table.get(key)?.is_none() {
        let mut count = 0;
        for entry in table.range(prefix..)?.take(MAX_TARGETS + 1) {
            let (key, _) = entry?;
            if !key.value().starts_with(prefix) {
                break;
            }
            count += 1;
        }
        if count >= MAX_TARGETS {
            return Err(MailboxError::Capacity(MailboxPool::Control));
        }
    }
    drop(table);
    control::persistence::put(
        tx,
        schema::MAILBOX_CONTROL,
        key,
        &encode_canonical_body(value)?,
    )
}

#[cfg(test)]
mod tests;
