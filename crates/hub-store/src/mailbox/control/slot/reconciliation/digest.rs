//! Constant-memory digest of sorted complete canonical decisions in one read snapshot.

use super::*;
use hub_core::codec::CanonicalBody;
use hub_core::mailbox::{
    grant_digest::grant_digest_hasher,
    grants::{GrantUpdate, MAX_GRANT_DECISIONS, StoreGrantState},
};

pub(super) fn revision_in_read(
    read: &redb::ReadTransaction,
    account: AccountId,
) -> MailboxResult<u64> {
    let table = read.open_table(schema::MAILBOX_CONTROL)?;
    let row = table.get(super::super::super::revision::key(account).as_slice())?;
    super::super::super::revision::decode(account, row.as_ref().map(|row| row.value()))
}

pub(super) fn revision_in_write(
    tx: &redb::WriteTransaction,
    account: AccountId,
) -> MailboxResult<u64> {
    let table = tx.open_table(schema::MAILBOX_CONTROL)?;
    let row = table.get(super::super::super::revision::key(account).as_slice())?;
    super::super::super::revision::decode(account, row.as_ref().map(|row| row.value()))
}

pub(super) fn calculate(
    read: &redb::ReadTransaction,
    account: AccountId,
    store: StoreId,
    allocation: AllocationId,
) -> MailboxResult<[u8; 32]> {
    let prefix = owner::grant_decision_prefix(account, store);
    let table = read.open_table(schema::MAILBOX_OWN_GRANTS)?;
    if let Some(bytes) = table.get(owner::ledger_key(account, store).as_slice())? {
        let metadata = decode_canonical_body::<StoreGrantState>(bytes.value())?;
        if metadata.store_id != store || !metadata.updates.is_empty() {
            return Err(MailboxError::Integrity("grant digest ledger identity"));
        }
    }
    let mut length = 0_u32;
    let mut count = 0_usize;
    for row in table.range(prefix.as_slice()..)? {
        let (key, bytes) = row?;
        if !key.value().starts_with(&prefix) {
            break;
        }
        count += 1;
        if count > MAX_GRANT_DECISIONS {
            return Err(MailboxError::Integrity("grant digest decision count"));
        }
        if bytes.value().len() > GrantUpdate::MAX_BODY_BYTES {
            return Err(MailboxError::Integrity("grant digest decision bytes"));
        }
        let exact = CanonicalBytes::<GrantUpdate, 219>::from_bytes_preserving_unknown(
            bytes.value().to_vec(),
        )?;
        let (value, _) = exact.decode_preserving_unknown()?;
        if owner::grant_decision_key(account, store, value.kind, value.id).as_slice() != key.value()
        {
            return Err(MailboxError::Integrity("grant digest decision key"));
        }
        length = length
            .checked_add(
                u32::try_from(bytes.value().len())
                    .map_err(|_| MailboxError::Integrity("grant digest length"))?,
            )
            .and_then(|size| size.checked_add(4))
            .ok_or(MailboxError::Integrity("grant digest length"))?;
    }
    let mut digest = grant_digest_hasher(store, allocation, length)
        .map_err(|_| MailboxError::Integrity("grant digest framing"))?;
    for row in table.range(prefix.as_slice()..)? {
        let (key, bytes) = row?;
        if !key.value().starts_with(&prefix) {
            break;
        }
        digest.update(
            &u32::try_from(bytes.value().len())
                .map_err(|_| MailboxError::Integrity("grant digest length"))?
                .to_be_bytes(),
        );
        digest.update(bytes.value());
    }
    Ok(*digest.finalize().as_bytes())
}
