//! Bounded local evidence scans isolate one malformed/future row without syncing it.
use super::*;
use hub_core::codec::CanonicalBody;

/// One finite foreground page; rows remain unverified until latest authority processing.
pub struct LiveRequestPage {
    /// Known unhandled local rows only, never a contact projection.
    pub events: Vec<ClientControlSemanticRow>,
    /// Exclusive node-key continuation when another bounded page remains.
    pub after: Option<RelationshipEventId>,
    /// Malformed/future rows retained without permission; other known rows still proceed.
    pub issues: usize,
}
impl MailboxRepository<'_> {
    /// Scans at most 64 local row keys / one MiB, returning only known unhandled R.
    pub fn live_request_events(
        &self,
        account: AccountId,
        after: Option<RelationshipEventId>,
        limit: usize,
    ) -> MailboxResult<LiveRequestPage> {
        if !(1..=64).contains(&limit) {
            return Err(MailboxError::InvalidInput("live request page bound"));
        }
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::MAILBOX_CONTROL)?;
        let prefix = prefix(account);
        let start = after.map_or_else(|| prefix.clone(), |node| key(account, node));
        let end = [prefix.as_slice(), &[255; 33]].concat();
        let mut events = Vec::new();
        let mut scanned = 0;
        let mut bytes = 0_usize;
        let mut cursor = None;
        let mut more = false;
        let mut issues = 0;
        for item in table.range(start.as_slice()..end.as_slice())? {
            let (stored_key, value) = item?;
            if after.is_some() && stored_key.value() == start {
                continue;
            }
            if scanned == limit {
                more = true;
                break;
            }
            scanned += 1;
            let Some(node) = stored_key
                .value()
                .get(prefix.len()..)
                .and_then(|v| v.try_into().ok())
                .map(RelationshipEventId::from_bytes)
            else {
                issues += 1;
                continue;
            };
            if value.value().len() > ClientControlSemanticRow::MAX_BODY_BYTES {
                cursor = Some(node);
                issues += 1;
                continue;
            }
            if bytes.saturating_add(value.value().len()) > 1024 * 1024 {
                more = true;
                break;
            }
            bytes = bytes.saturating_add(value.value().len());
            cursor = Some(node);
            let row = match decode_canonical_body::<ClientControlSemanticRow>(value.value()) {
                Ok(row) => row,
                Err(_) => {
                    issues += 1;
                    continue;
                }
            };
            let request = match decode_canonical_body::<RequestPlain>(row.body.as_slice()) {
                Ok(r) => r,
                Err(_) => {
                    issues += 1;
                    continue;
                }
            };
            if row.account != account
                || row.peer != request.sender
                || request.recipient != account
                || row.kind != ClientControlKind::REQUEST
                || row.logical != request.request_id
                || row.identity != control_identity(row.kind, row.body.as_slice())
                || !derive_relationship_mailbox_request_id(&request).is_ok_and(|id| id == node)
            {
                issues += 1;
                continue;
            }
            if !row.handled {
                events.push(row);
            }
        }
        Ok(LiveRequestPage {
            events,
            after: if more { cursor } else { None },
            issues,
        })
    }
}
