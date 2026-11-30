//! Exact received metadata prefers current local policy and never revives a revoked ticket.
//! Recovered evidence remains metadata; ambiguous unvalidated alternatives block
//! publication until the ordinary latest-authority ticket owner resolves them.

use super::*;
use hub_core::codec::CanonicalBody;
use hub_core::mailbox::{
    storage_types::{
        client_restore::ClientRecoveredTicketRow,
        client_ticket::{ClientTicketRow, ClientTicketStatus},
    },
    sync_types::ReceivedTicket,
};
use std::collections::BTreeMap;

type Exact = CanonicalBytes<ReceivedTicket, 2551>;
use hub_core::mailbox::sync_types::MAX_RECEIVED_TICKETS;

#[cfg(test)]
mod tests;

pub(super) fn read(read: &redb::ReadTransaction, account: AccountId) -> MailboxResult<Vec<Exact>> {
    // A locally revoked row is kept only so a recovered or refreshed capability can never
    // revive it; it is not synced and does not count toward the live bound (R7).
    let mut revoked = std::collections::BTreeSet::new();
    let current = super::sync_snapshot::scan_kept(
        read,
        schema::MAILBOX_TICKETS,
        account.as_bytes(),
        32,
        MAX_RECEIVED_TICKETS,
        ClientTicketRow::MAX_BODY_BYTES,
        |key, bytes| {
            let row = decode_canonical_body::<ClientTicketRow>(bytes)?;
            if row.account != account
                || [account.as_bytes().as_slice(), row.peer.as_bytes()].concat() != key
            {
                return Err(MailboxError::Integrity("sync received ticket identity"));
            }
            if row.state == ClientTicketStatus::REVOKED {
                revoked.insert(row.peer);
                return Ok(None);
            }
            let value = CanonicalBytes::from_value(&ReceivedTicket {
                peer: row.peer,
                ticket: row.ticket,
                authority: row.authority,
                ext: row.ext,
            })?;
            Ok(Some((row.peer, value)))
        },
    )?;
    let mut current: BTreeMap<_, _> = current.into_iter().collect();
    let mut recovered: BTreeMap<AccountId, Exact> = BTreeMap::new();
    let prefix = [b"recovered/".as_slice(), account.as_bytes(), &[2]].concat();
    let end = [prefix.as_slice(), &[255; 65]].concat();
    let table = read.open_table(schema::MAILBOX_CONTROL)?;
    for item in table.range(prefix.as_slice()..end.as_slice())? {
        let (key, bytes) = item?;
        if bytes.value().len() > ClientRecoveredTicketRow::MAX_BODY_BYTES {
            return Err(MailboxError::Integrity("sync recovered ticket bound"));
        }
        let row = decode_canonical_body::<ClientRecoveredTicketRow>(bytes.value())?;
        let value = row.received.decode()?;
        let expected = [
            prefix.as_slice(),
            row.peer.as_bytes(),
            blake3::hash(row.received.as_bytes()).as_bytes(),
        ]
        .concat();
        if row.account != account || row.peer != value.peer || key.value() != expected {
            return Err(MailboxError::Integrity("sync recovered ticket identity"));
        }
        if revoked.contains(&row.peer) {
            continue;
        }
        if let Some(selected) = current.get(&row.peer) {
            let selected = selected.decode()?;
            if selected.ticket != value.ticket || selected.authority != value.authority {
                continue;
            }
        }
        if let Some(previous) = recovered.get(&row.peer)
            && previous.as_bytes() != row.received.as_bytes()
        {
            return Err(MailboxError::PendingAuthority);
        }
        recovered.insert(row.peer, row.received);
        if recovered.len() > MAX_RECEIVED_TICKETS {
            return Err(MailboxError::Capacity(MailboxPool::Control));
        }
    }
    // A matching exact source retains its ignorable future envelope bytes.
    for (peer, exact) in recovered {
        current.insert(peer, exact);
    }
    let values: Vec<_> = current.into_values().collect();
    if values.len() > MAX_RECEIVED_TICKETS {
        return Err(MailboxError::Capacity(MailboxPool::Control));
    }
    Ok(values)
}
