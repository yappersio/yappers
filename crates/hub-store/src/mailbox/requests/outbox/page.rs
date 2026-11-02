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
