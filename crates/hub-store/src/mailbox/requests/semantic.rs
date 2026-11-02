//! Logical control effects converge across service copies and independently rotated request keys.
use super::*;
use hub_core::codec::CanonicalBody;
use hub_core::mailbox::{
    request::{RequestPlain, TicketExchange},
    storage_types::client_ticket::ClientControlSemanticRow,
};

/// One bounded page of signed first-contact/control events for the existing contact flow.
pub struct ControlEventPage {
    /// Exact signed evidence; handled events remain deduplication evidence.
    pub events: Vec<ClientControlSemanticRow>,
    /// Exclusive stable peer/kind/logical cursor when more events remain.
    pub after: Option<[u8; 50]>,
    /// Retained malformed or future rows skipped by this finite page.
    pub issues: usize,
}
pub(super) fn event(row: &ClientControlJob) -> MailboxResult<ClientControlSemanticRow> {
    let logical = if row.kind == ClientControlKind::REQUEST {
        decode_canonical_body::<RequestPlain>(row.body.as_slice())?.request_id
    } else {
        decode_canonical_body::<TicketExchange>(row.body.as_slice())?
            .logical_id
            .into_bytes()
    };
    Ok(ClientControlSemanticRow {
        account: row.account,
        peer: row.peer,
        kind: row.kind,
        logical,
        body: row.body.clone(),
        identity: row.identity,
        not_after: row.not_after,
        handled: false,
        ext: Default::default(),
    })
}
pub(in crate::mailbox) fn key(row: &ClientControlSemanticRow) -> Vec<u8> {
    [
        prefix(row.account).as_slice(),
        row.peer.as_bytes(),
        &row.kind.code().to_be_bytes(),
        &row.logical,
    ]
    .concat()
}
pub(super) fn prefix(account: AccountId) -> Vec<u8> {
    [b"control-event/".as_slice(), account.as_bytes()].concat()
}
pub(super) fn snapshot(
    repo: &MailboxRepository<'_>,
    row: &ClientControlJob,
) -> MailboxResult<Option<[u8; 32]>> {
    let event = event(row)?;
    snapshot_event(repo, &event)
}
pub(super) fn snapshot_event(
    repo: &MailboxRepository<'_>,
    event: &ClientControlSemanticRow,
) -> MailboxResult<Option<[u8; 32]>> {
    let read = repo.store.database().begin_read()?;
    let value = read
        .open_table(schema::MAILBOX_CONTROL)?
        .get(key(event).as_slice())?
        .map(|v| v.value().to_vec());
    if let Some(value) = &value {
        same(
            &decode_canonical_body::<ClientControlSemanticRow>(value)?,
            event,
        )?;
    }
    Ok(value.map(|v| *blake3::hash(&v).as_bytes()))
}
fn same(old: &ClientControlSemanticRow, new: &ClientControlSemanticRow) -> MailboxResult<()> {
    if old.account != new.account
        || old.peer != new.peer
        || old.kind != new.kind
        || old.logical != new.logical
        || old.body != new.body
        || old.identity != new.identity
        || old.not_after != new.not_after
    {
        return Err(MailboxError::ImmutableConflict);
    }
    Ok(())
}
pub(super) fn apply(
    tx: &redb::WriteTransaction,
    row: &ClientControlJob,
    expected: Option<[u8; 32]>,
) -> MailboxResult<bool> {
    let event = event(row)?;
    apply_event(tx, &event, expected)
}
pub(super) fn apply_event(
    tx: &redb::WriteTransaction,
    event: &ClientControlSemanticRow,
    expected: Option<[u8; 32]>,
) -> MailboxResult<bool> {
    let key = key(event);
    let old = tx
        .open_table(schema::MAILBOX_CONTROL)?
        .get(key.as_slice())?
        .map(|v| v.value().to_vec());
    if old.as_ref().map(|v| *blake3::hash(v).as_bytes()) != expected {
        return Err(MailboxError::StateChanged);
    }
    if let Some(old) = old {
        same(
            &decode_canonical_body::<ClientControlSemanticRow>(&old)?,
            event,
        )?;
        return Ok(false);
    }
    super::live::absorb_in_write(tx, event)?;
    super::super::control::persistence::put(
        tx,
        schema::MAILBOX_CONTROL,
        &key,
        &encode_canonical_body(event)?,
    )?;
    Ok(true)
}
impl MailboxRepository<'_> {
    /// Reads at most 64 exact logical events and one MiB, with an explicit exclusive cursor.
    pub fn control_events(
        &self,
        account: AccountId,
        after: Option<[u8; 50]>,
        limit: usize,
    ) -> MailboxResult<ControlEventPage> {
        if !(1..=64).contains(&limit) {
            return Err(MailboxError::InvalidInput("control event page bound"));
        }
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::MAILBOX_CONTROL)?;
        let prefix = [b"control-event/".as_slice(), account.as_bytes()].concat();
        let start = after
            .as_ref()
            .map_or_else(|| prefix.clone(), |v| [prefix.as_slice(), v].concat());
        let end = [prefix.as_slice(), &[255; 51]].concat();
        let mut events = Vec::new();
        let mut bytes = 0_usize;
        let mut cursor = None;
        let mut more = false;
        let mut seen = 0;
        let mut issues = 0;
        for item in table.range(start.as_slice()..end.as_slice())? {
            let (key, value) = item?;
            if after.is_some() && key.value() == start {
                continue;
            }
            if seen == limit {
                more = true;
                break;
            }
            let next: [u8; 50] = key
                .value()
                .get(prefix.len()..)
                .ok_or(MailboxError::Integrity("control event key"))?
                .try_into()
                .map_err(|_| MailboxError::Integrity("control event key"))?;
            if value.value().len() <= ClientControlSemanticRow::MAX_BODY_BYTES
                && bytes.saturating_add(value.value().len()) > 1024 * 1024
            {
                more = true;
                break;
            }
            seen += 1;
            cursor = Some(next);
            if value.value().len() > ClientControlSemanticRow::MAX_BODY_BYTES {
                issues += 1;
                continue;
            }
            bytes += value.value().len();
            let row = match decode_canonical_body::<ClientControlSemanticRow>(value.value()) {
                Ok(row) => row,
                Err(_) => {
                    issues += 1;
                    continue;
                }
            };
            if row.account != account || self::key(&row).as_slice() != key.value() {
                issues += 1;
                continue;
            }
            events.push(row);
        }
        Ok(ControlEventPage {
            events,
            after: if more { cursor } else { None },
            issues,
        })
    }
    /// Marks only an exact logical event consumed; duplicates preserve this marker permanently.
    /// The phase-5 contact adapter performs its existing contact mutation in the same writer.
    pub fn mark_control_handled(&self, event: &ClientControlSemanticRow) -> MailboxResult<()> {
        let tx = crate::durable_write(&self.store.database())?;
        mark_handled_in_write(&tx, event)?;
        tx.commit()?;
        Ok(())
    }
    /// Consumes a final rejected request without adding a relationship document node.
    pub fn reject_control_event(&self, event: &ClientControlSemanticRow) -> MailboxResult<()> {
        if event.kind != ClientControlKind::REQUEST {
            return Err(MailboxError::InvalidInput("request rejection kind"));
        }
        let tx = crate::durable_write(&self.store.database())?;
        match finish_in_write(&tx, event, true) {
            Ok(()) => {}
            Err(MailboxError::NotFound) => return Ok(()),
            Err(error) => return Err(error),
        }
        tx.commit()?;
        Ok(())
    }
    /// An unchanged local event waits for another input commitment; this marker grants no rights.
    pub fn defer_control_event(
        &self,
        event: &ClientControlSemanticRow,
        inputs: [u8; 32],
    ) -> MailboxResult<()> {
        let tx = crate::durable_write(&self.store.database())?;
        let key = key(event);
        let mut row = tx
            .open_table(schema::MAILBOX_CONTROL)?
            .get(key.as_slice())?
            .map(|v| decode_canonical_body::<ClientControlSemanticRow>(v.value()))
            .transpose()?
            .ok_or(MailboxError::NotFound)?;
        same(&row, event)?;
        if row.handled || row.ext.deferred_inputs == Some(inputs) {
            return Ok(());
        }
        row.ext.deferred_inputs = Some(inputs);
        super::super::control::persistence::put(
            &tx,
            schema::MAILBOX_CONTROL,
            &key,
            &encode_canonical_body(&row)?,
        )?;
        tx.commit()?;
        Ok(())
    }
}
pub(crate) fn mark_handled_in_write(
    tx: &redb::WriteTransaction,
    event: &ClientControlSemanticRow,
) -> MailboxResult<()> {
    finish_in_write(tx, event, false)
}
fn finish_in_write(
    tx: &redb::WriteTransaction,
    event: &ClientControlSemanticRow,
    rejected: bool,
) -> MailboxResult<()> {
    let key = key(event);
    let mut row = tx
        .open_table(schema::MAILBOX_CONTROL)?
        .get(key.as_slice())?
        .map(|v| decode_canonical_body::<ClientControlSemanticRow>(v.value()))
        .transpose()?
        .ok_or(MailboxError::NotFound)?;
    same(&row, event)?;
    if row.handled {
        return Ok(());
    }
    row.handled = true;
    row.ext.deferred_inputs = None;
    row.ext.rejected = rejected.then_some(true);
    super::super::control::persistence::put(
        tx,
        schema::MAILBOX_CONTROL,
        &key,
        &encode_canonical_body(&row)?,
    )
}
