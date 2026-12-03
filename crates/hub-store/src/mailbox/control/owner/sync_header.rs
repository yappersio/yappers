//! Retains the approved state envelope's future fields without duplicating large ledgers.
//! This uses the existing canonical MailboxSyncState body in the control pool;
//! collections live in their normal rows and are empty in this envelope record.

use super::sync_snapshot::bounded;
use super::*;

/// bound: object -- the size of one item; nothing accumulates.
const MAX_HEADER_BYTES: usize = 4096;

pub(super) fn key(account: AccountId) -> Vec<u8> {
    [b"sync-envelope/".as_slice(), account.as_bytes()].concat()
}

pub(super) fn decode(account: AccountId, bytes: &[u8]) -> MailboxResult<MailboxSyncState> {
    if bytes.len() > MAX_HEADER_BYTES {
        return Err(MailboxError::Integrity("state envelope size"));
    }
    let value = decode_canonical_body::<MailboxSyncState>(bytes)?;
    if value.account != account
        || !value.retained.is_empty()
        || !value.rosters.is_empty()
        || !value.certificates.is_empty()
        || !value.grants.is_empty()
        || !value.received.is_empty()
    {
        return Err(MailboxError::Integrity(
            "state envelope identity or collections",
        ));
    }
    Ok(value)
}

pub(super) fn retain(tx: &redb::WriteTransaction, state: &MailboxSyncState) -> MailboxResult<()> {
    let key = key(state.account);
    let previous = tx
        .open_table(schema::MAILBOX_CONTROL)?
        .get(key.as_slice())?
        .map(|v| v.value().to_vec());
    let old = previous
        .as_deref()
        .map(|v| decode(state.account, v))
        .transpose()?;
    let mut header = MailboxSyncState {
        account: state.account,
        publisher_revision: state.publisher_revision,
        mrs: state.mrs,
        epoch: state.epoch,
        authority_epoch: state.authority_epoch,
        request_epoch: state.request_epoch,
        retained: bounded(Vec::new())?,
        rosters: bounded(Vec::new())?,
        certificates: bounded(Vec::new())?,
        grants: bounded(Vec::new())?,
        received: bounded(Vec::new())?,
        own_authority: state.own_authority.clone(),
        root_bootstrap: state.root_bootstrap.clone(),
        ext: state.ext.clone(),
    };
    if let Some(old) = old {
        if header.ext.unknown.is_empty() {
            header.ext.unknown = old.ext.unknown;
        } else if !old.ext.unknown.is_empty() && old.ext.unknown != header.ext.unknown {
            // This reader cannot decide precedence between unknown envelope policies.
            return Err(MailboxError::Conflict);
        }
    }
    let bytes = encode_canonical_body(&header)?;
    if bytes.len() > MAX_HEADER_BYTES {
        return Err(MailboxError::Integrity("state envelope bound"));
    }
    if previous.as_deref() != Some(bytes.as_slice()) {
        super::super::revision::bump(tx, state.account)?;
    }
    persistence::put(tx, schema::MAILBOX_CONTROL, &key, &bytes)
}
