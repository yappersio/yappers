//! One durable transaction resolves held copies, retries ACKs and checks receive headroom.

use super::super::{MailboxError, MailboxRepository, MailboxResult, schema};
use super::{ack_key, ack_scan, acknowledgements::queue_due};
use hub_core::{
    codec::{CanonicalBytes, decode_canonical_body, encode_canonical_body},
    ids::AccountId,
    mailbox::{
        ids::{CopyId, StoreId},
        inbox::AckEntry,
        storage_types::client_receive::{ClientAckRow, ReceiveAckState},
    },
};
use redb::ReadableTable;

/// A snapshot of durable ACK work and bodies still needed from one store.
pub struct ReceivePlan {
    /// Distinct input identities lacking held, quarantined or unsupported evidence.
    pub missing: Vec<CopyId>,
    /// Up to 64 pending acknowledgements, including retries from previous turns.
    pub acknowledgements: Vec<CanonicalBytes<AckEntry, 99>>,
    /// Receive permission is independent of other peers' optional evidence pools.
    pub can_get: bool,
    /// Scoped unusable local rows; they grant no disposition and do not fail this pass.
    pub issues: Vec<super::ReceiveScanIssue>,
}

impl MailboxRepository<'_> {
    /// Queues only authenticated known dispositions and returns one atomic plan.
    /// Outer IDs only address this lookup; their presence alone grants no ACK.
    pub fn plan_receive(
        &self,
        account: AccountId,
        store: StoreId,
        ids: &[CopyId],
    ) -> MailboxResult<ReceivePlan> {
        if ids.len() > 64
            || ids
                .iter()
                .copied()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                != ids.len()
        {
            return Err(MailboxError::InvalidInput("receive plan identities"));
        }
        let database = self.store.database();
        let write = crate::durable_write(&database)?;
        let mut missing = Vec::new();
        let mut issues = Vec::new();
        let mut observed = std::collections::BTreeMap::new();
        for id in ids {
            let key = ack_key(account, store, *id);
            let known = match ack_scan::load(&write, account, store, *id) {
                Ok(Some(mut row)) => {
                    if row.state != ReceiveAckState::PENDING {
                        let before = encode_canonical_body(&row)?.len();
                        row.state = ReceiveAckState::PENDING;
                        let bytes = encode_canonical_body(&row)?;
                        if bytes.len() != before {
                            super::storage::charge(
                                &write,
                                super::storage::RECEIVE,
                                key.len(),
                                Some(before),
                                Some(bytes.len()),
                            )?;
                        }
                        write
                            .open_table(schema::MAILBOX_RECEIVE_ACKS)?
                            .insert(key.as_slice(), bytes.as_slice())?;
                    }
                    queue_due(&write, &key)?;
                    observed.insert(
                        row.copy_id,
                        CanonicalBytes::from_value(&AckEntry {
                            copy_id: row.copy_id,
                            disposition: row.disposition,
                            ext: Default::default(),
                        })?,
                    );
                    true
                }
                Ok(None) => match super::skips::take(&write, account, store, *id)? {
                    Some(super::skips::Skip::Tombstone {
                        disposition,
                        identity,
                        not_after,
                    }) => {
                        let ack = ClientAckRow {
                            account,
                            store,
                            copy_id: *id,
                            identity,
                            not_after,
                            disposition,
                            state: ReceiveAckState::PENDING,
                            catchup_pending: false,
                            ext: Default::default(),
                        };
                        match super::acknowledgements::persist_ack(&write, &ack) {
                            Ok(()) => {
                                observed.insert(
                                    *id,
                                    CanonicalBytes::from_value(&AckEntry {
                                        copy_id: *id,
                                        disposition,
                                        ext: Default::default(),
                                    })?,
                                );
                                true
                            }
                            // MB-3: a full metadata pool leaves the tombstone's copy to a plain
                            // fetch instead of aborting this store's whole receive plan.
                            Err(MailboxError::Capacity(_)) => false,
                            Err(error) => return Err(error),
                        }
                    }
                    Some(super::skips::Skip::Deferred { .. }) => true,
                    None => false,
                },
                Err(error) => {
                    let failure = ack_scan::issue(error)?;
                    issues.push(failure);
                    ack_scan::remove_due(&write, &key, &mut issues)?;
                    // Unknown local evidence is retained without interpretation.
                    failure == super::ReceiveScanIssue::Unsupported
                }
            };
            if !known && body_needed(&write, account, store, *id, &mut issues)? {
                missing.push(*id);
            }
        }
        let page = ack_scan::scan(&write, account, store, 64)?;
        issues.extend(page.issues);
        for entry in page.entries {
            if observed.len() == 64 {
                break;
            }
            observed.entry(entry.decode()?.copy_id).or_insert(entry);
        }
        write.commit()?;
        Ok(ReceivePlan {
            missing,
            acknowledgements: observed.into_values().collect(),
            can_get: true,
            issues,
        })
    }
}
fn body_needed(
    tx: &redb::WriteTransaction,
    account: AccountId,
    store: StoreId,
    id: CopyId,
    issues: &mut Vec<super::ReceiveScanIssue>,
) -> MailboxResult<bool> {
    if super::super::quarantine::contains_in_write(tx, account, store, id)?
        || super::super::requests::contains_control_in_write(tx, account, store, id)?
    {
        return Ok(false);
    }
    match fetch_blocked(tx, account, store, id) {
        Ok(blocked) => Ok(!blocked),
        Err(error) => {
            let failure = ack_scan::issue(error)?;
            issues.push(failure);
            Ok(failure != super::ReceiveScanIssue::Unsupported)
        }
    }
}

fn fetch_blocked(
    tx: &redb::WriteTransaction,
    account: AccountId,
    store: StoreId,
    id: CopyId,
) -> MailboxResult<bool> {
    let key = [
        account.as_bytes().as_slice(),
        store.as_bytes(),
        &[1],
        id.as_bytes(),
    ]
    .concat();
    let table = tx.open_table(schema::MAILBOX_FETCH_EVIDENCE)?;
    let Some(row) = table.get(key.as_slice())? else {
        return Ok(false);
    };
    let row: hub_core::mailbox::storage_types::client_fetch::ClientFetchEvidence =
        decode_canonical_body(row.value())?;
    if row.account != account || row.store != store || row.copy_id != Some(id) {
        return Err(MailboxError::Integrity("fetch evidence ownership"));
    }
    Ok(row.format_level >= hub_core::FORMAT_LEVEL)
}
