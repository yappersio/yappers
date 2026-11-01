//! Late block policy removes earlier peer items atomically with the account checkpoint.
use super::{
    changes::{decode_edit, record_in_write, tombstone_in_write},
    history::{LogSubject, remove_log_subject_in_write},
    keys::{ACCOUNT_BYTES, decode_log_subject_key, delivery_index_key, log_subject_key},
    model::MessageArchiveStoreError,
    usage::{
        load_conversation_usage_in_write, load_global_usage_in_write, persist_conversation_usage,
        persist_global_usage, remove_record_in_write,
    },
};
use crate::{StoreError, account_blocks::interval_covers, schema};
use hub_core::ids::{AccountId, DeliveryId};
use hub_crypto::LocalMessageDirection;
use hub_viewbase::BlockInterval;
use redb::ReadableTable;

pub(crate) fn remove_blocked_items_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    intervals: &[BlockInterval],
) -> Result<(), StoreError> {
    purge(write, account, peer, intervals).map_err(|error| match error {
        MessageArchiveStoreError::Store(error) => error,
        _ => StoreError::Corrupt("blocked conversation archive cleanup failed"),
    })
}

fn purge(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    intervals: &[BlockInterval],
) -> Result<(), MessageArchiveStoreError> {
    let target = DeliveryId::from_bytes([0; 16]);
    let seeds = [
        LogSubject::Message {
            account_id: account,
            peer_account_id: peer,
            delivery_id: target,
        },
        LogSubject::Edit {
            account_id: account,
            peer_account_id: peer,
            target,
        },
        LogSubject::Delete {
            account_id: account,
            peer_account_id: peer,
            target,
        },
        LogSubject::Reaction {
            account_id: account,
            peer_account_id: peer,
            target,
            reactor: peer,
            index: [0; 32],
        },
    ];
    for seed in seeds {
        let prefix = log_subject_key(&seed.encode()[..1 + ACCOUNT_BYTES * 2]);
        let mut after = prefix.clone();
        loop {
            let subjects = batch(write, &prefix, &after)?;
            let Some(last) = subjects.last() else { break };
            after = log_subject_key(&last.encode());
            for subject in subjects {
                remove_subject(write, subject, account, peer, intervals)?;
            }
        }
    }
    super::changes::remove_blocked_pending_in_write(write, account, peer, intervals)
}

fn batch(
    write: &redb::WriteTransaction,
    prefix: &[u8],
    after: &[u8],
) -> Result<Vec<LogSubject>, MessageArchiveStoreError> {
    let table = write.open_table(schema::MESSAGE_ARCHIVE_LOG)?;
    let mut subjects = Vec::new();
    for row in table.range(after..)? {
        let (key, _) = row?;
        if !key.value().starts_with(prefix) {
            break;
        }
        if key.value() == after {
            continue;
        }
        subjects.push(LogSubject::decode(decode_log_subject_key(key.value())?)?);
        if subjects.len() == 128 {
            break;
        }
    }
    Ok(subjects)
}

fn remove_subject(
    write: &redb::WriteTransaction,
    subject: LogSubject,
    account: AccountId,
    peer: AccountId,
    intervals: &[BlockInterval],
) -> Result<(), MessageArchiveStoreError> {
    let covered = |at| intervals.iter().any(|i| interval_covers(i, at));
    match subject {
        LogSubject::Message { delivery_id, .. } => {
            if let Some((message, bytes)) = record_in_write(write, account, delivery_id)?
                && message.direction == LocalMessageDirection::Incoming
                && covered(message.created_at_ms)
            {
                remove_message(write, &message, bytes)?;
            }
        }
        LogSubject::Edit { target, .. } => {
            let key = delivery_index_key(account, target);
            let edit = write
                .open_table(schema::MESSAGE_ARCHIVE_EDITS)?
                .get(key.as_slice())?
                .map(|v| decode_edit(account, target, v.value()))
                .transpose()?;
            if edit.is_some_and(|e| {
                e.direction == LocalMessageDirection::Incoming && covered(e.edited_at_ms)
            }) {
                write
                    .open_table(schema::MESSAGE_ARCHIVE_EDITS)?
                    .remove(key.as_slice())?;
                remove_log_subject_in_write(write, subject)?;
            }
        }
        LogSubject::Delete { target, .. } => {
            if tombstone_in_write(write, account, target)?
                .is_some_and(|t| t.author_account_id == peer && covered(t.deleted_at_ms))
            {
                super::copied_tombstones::drop_in_write(write, account, peer, target)?;
                write
                    .open_table(schema::MESSAGE_ARCHIVE_TOMBSTONES)?
                    .remove(delivery_index_key(account, target).as_slice())?;
                remove_log_subject_in_write(write, subject)?;
            }
        }
        LogSubject::Reaction {
            target,
            reactor,
            index,
            ..
        } if reactor == peer => {
            remove_reaction(write, account, peer, target, index, intervals)?;
        }
        _ => {}
    }
    Ok(())
}

fn remove_reaction(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    target: DeliveryId,
    index: [u8; 32],
    intervals: &[BlockInterval],
) -> Result<(), MessageArchiveStoreError> {
    let key = [
        account.as_bytes().as_slice(),
        peer.as_bytes().as_slice(),
        target.as_bytes().as_slice(),
        peer.as_bytes().as_slice(),
        &index,
    ]
    .concat();
    let reaction = write
        .open_table(schema::MESSAGE_ARCHIVE_REACTIONS)?
        .get(key.as_slice())?
        .map(|v| super::reactions::archived_reaction(&key, v.value()))
        .transpose()?;
    if reaction.is_some_and(|r| {
        intervals
            .iter()
            .any(|i| interval_covers(i, r.reacted_at_ms()))
    }) {
        write
            .open_table(schema::MESSAGE_ARCHIVE_REACTIONS)?
            .remove(key.as_slice())?;
        super::reactions::remove_log_if_present(write, &key)?;
    }
    Ok(())
}

fn remove_message(
    write: &redb::WriteTransaction,
    message: &super::model::ArchivedMessage,
    bytes: u64,
) -> Result<(), MessageArchiveStoreError> {
    let (account, peer, target) = (
        message.account_id,
        message.peer_account_id,
        message.delivery_id,
    );
    remove_record_in_write(write, &super::usage::metadata_from_record(message, bytes))?;
    super::changes::discard_pending_in_write(write, account, peer, target)?;
    let mut global = load_global_usage_in_write(write)?;
    global.remove(bytes)?;
    persist_global_usage(write, global)?;
    let key = super::keys::conversation_key(account, peer);
    let mut usage = load_conversation_usage_in_write(write, key)?;
    usage.remove(bytes)?;
    persist_conversation_usage(write, key, usage)
}
