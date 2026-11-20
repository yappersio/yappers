//! Bounded restart discovery exposes independent damaged/future rows without hiding later intents.
use super::*;

/// Opaque exclusive/inclusive position that can skip malformed key branches without skipping valid work.
#[derive(Clone, Copy)]
pub struct RequestOutboxCursor {
    id: [u8; 16],
    inclusive: bool,
}
impl RequestOutboxCursor {
    /// Continues strictly after one examined request, so one due row cannot starve its neighbors.
    /// This is a local scan position, never an authorization or transport capability.
    pub const fn after_request(id: [u8; 16]) -> Self {
        Self {
            id,
            inclusive: false,
        }
    }
}
/// One finite request-outbox page, retaining opaque rows and the next exact cursor.
pub struct RequestOutboxPage {
    /// Known exact persisted intents, including terminal evidence needed for UI history.
    pub intents: Vec<ClientRequestIntent>,
    /// Number of unknown or invalid entries left untouched for feature-local diagnostics.
    pub retained: usize,
    /// Exclusive request identity for the next page; None means the bounded scan reached its end.
    pub after: Option<RequestOutboxCursor>,
}
impl MailboxRepository<'_> {
    /// Closes direct retries only for exact requests accepted by the current published view.
    /// The checkpoint is checked again in the writer; signed request bytes never change.
    pub fn finish_accepted_direct_requests(
        &self,
        account: AccountId,
        rows: &[ClientRequestIntent],
    ) -> MailboxResult<std::collections::BTreeSet<[u8; 16]>> {
        if rows.len() > 64 {
            return Err(MailboxError::InvalidInput("request completion page bound"));
        }
        let mut finished = std::collections::BTreeSet::new();
        if !rows
            .iter()
            .any(|row| row.phase == RequestIntentPhase::OPEN && row.destinations.is_empty())
        {
            return Ok(finished);
        }
        let database = self.store.database();
        let read = database.begin_read()?;
        let Some(_header) = crate::account_view::rows::read_header(&read, account)? else {
            return Ok(finished);
        };
        let mut candidates = Vec::new();
        for row in rows.iter().filter(|row| {
            row.account == account
                && row.phase == RequestIntentPhase::OPEN
                && row.destinations.is_empty()
        }) {
            if crate::account_view::rows::read_dirty_mark(&read, account, row.peer)?.is_some() {
                continue;
            }
            let Some(peer_row) =
                crate::account_view::rows::read_peer_row(&read, account, row.peer)?
            else {
                continue;
            };
            let Some(contact) = peer_row.contact.as_ref() else {
                continue;
            };
            if contact.state == hub_core::wire::ContactState::ACCEPTED
                && contact.request_id.map(|id| id.into_bytes()) == Some(row.request_id)
                && let Some(requested) = &contact.requested
                && requested.event_account == account
            {
                candidates.push((
                    row.request_id,
                    row.peer,
                    requested.event_id,
                    peer_row.row_hash,
                ));
            }
        }
        if candidates.is_empty() {
            return Ok(finished);
        }
        drop(read);
        #[cfg(test)]
        super::super::test_hooks::run(self.store);
        let tx = crate::durable_write(&database)?;
        for (_, peer, _, row_hash) in &candidates {
            let current = crate::account_view::rows::read_peer_row_in_write(&tx, account, *peer)?
                .map(|row| row.row_hash);
            // The header is part of the read's precondition: an account-wide touch between the
            // read and this write drops it and must refuse the completion.
            if current != Some(*row_hash)
                || crate::account_evidence::accepted_status_in_write(&tx, account, *peer)?
                    != Some(true)
            {
                return Err(MailboxError::StateChanged);
            }
        }
        for (id, peer, node, _) in candidates {
            let Some(mut row) = load_write(&tx, account, id)? else {
                continue;
            };
            if row.peer == peer
                && row.phase == RequestIntentPhase::OPEN
                && row.destinations.is_empty()
                && hub_core::relationship_publication::derive_relationship_mailbox_request_id(
                    &row.request.decode()?,
                )? == node
            {
                row.phase = RequestIntentPhase::COMPLETE;
                write(&tx, &row)?;
                finished.insert(id);
            }
        }
        tx.commit()?;
        Ok(finished)
    }
    /// Loads at most 64 rows and one MiB; a future intent never prevents a later known intent from resuming.
    pub fn request_outbox_page(
        &self,
        account: AccountId,
        after: Option<RequestOutboxCursor>,
        limit: usize,
    ) -> MailboxResult<RequestOutboxPage> {
        if !(1..=64).contains(&limit) {
            return Err(MailboxError::InvalidInput("request outbox page bound"));
        }
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::MAILBOX_CONTROL)?;
        let prefix = [b"request-out/".as_slice(), account.as_bytes()].concat();
        let start = after.as_ref().map_or_else(
            || prefix.clone(),
            |cursor| [prefix.as_slice(), &cursor.id].concat(),
        );
        let end = [prefix.as_slice(), &[255; 17]].concat();
        let mut intents = Vec::new();
        let mut count = 0_usize;
        let mut bytes = 0_usize;
        let mut cursor = None;
        let mut retained = 0;
        let mut more = false;
        for item in table.range(start.as_slice()..end.as_slice())? {
            let (stored, value) = item?;
            if after.is_some_and(|cursor| !cursor.inclusive) && stored.value() == start {
                continue;
            }
            if count == limit
                || (count > 0 && bytes.saturating_add(value.value().len()) > 1024 * 1024)
            {
                more = true;
                break;
            }
            count += 1;
            bytes = bytes.saturating_add(value.value().len());
            let suffix = stored
                .value()
                .get(prefix.len()..)
                .ok_or(MailboxError::Integrity("request key prefix"))?;
            let id: [u8; 16] = if let Ok(id) = suffix.try_into() {
                id
            } else {
                retained += 1;
                let mut id = [0; 16];
                let count = suffix.len().min(16);
                id.get_mut(..count)
                    .ok_or(MailboxError::Integrity("request key suffix"))?
                    .copy_from_slice(
                        suffix
                            .get(..count)
                            .ok_or(MailboxError::Integrity("request key suffix"))?,
                    );
                if suffix.len() > 16 {
                    let mut advanced = false;
                    for byte in id.iter_mut().rev() {
                        if *byte < 255 {
                            *byte += 1;
                            advanced = true;
                            break;
                        }
                        *byte = 0;
                    }
                    if !advanced {
                        break;
                    }
                }
                cursor = Some(RequestOutboxCursor {
                    id,
                    inclusive: true,
                });
                continue;
            };
            cursor = Some(RequestOutboxCursor {
                id,
                inclusive: false,
            });
            match decode_canonical_body::<ClientRequestIntent>(value.value()) {
                Ok(row) if row.account == account && row.request_id == id => intents.push(row),
                _ => retained += 1,
            }
        }
        if more && cursor.is_none() {
            return Err(MailboxError::Integrity("request outbox continuation"));
        }
        Ok(RequestOutboxPage {
            intents,
            retained,
            after: if more { cursor } else { None },
        })
    }
}
