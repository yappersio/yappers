//! Intake reclaims finished evidence before reserving another bounded local stranger row.
use super::*;
use hub_core::codec::CanonicalBody;
/// bound: stranger -- strangers' requests; a polite refuse, freed when a request is answered or
/// expires.
const MAX_LIVE_REQUESTS: usize = 128;
/// bound: stranger -- strangers' requests; a polite refuse, freed when a request is answered or
/// expires.
const MAX_LIVE_REQUESTS_PER_SENDER: usize = 2;

pub(super) fn make_room(
    tx: &redb::WriteTransaction,
    incoming: &ClientControlSemanticRow,
    now_ms: u64,
) -> MailboxResult<bool> {
    let prefix = prefix(incoming.account);
    let end = crate::mailbox::inbox_state::storage::prefix_end(&prefix);
    let table = tx.open_table(schema::MAILBOX_CONTROL)?;
    let mut live = 0;
    let mut sender = 0;
    let mut remove = Vec::new();
    for item in table
        .range(prefix.as_slice()..end.as_slice())?
        .take(MAX_LIVE_REQUESTS + 1)
    {
        let (key, value) = item?;
        let row = (value.value().len() <= ClientControlSemanticRow::MAX_BODY_BYTES)
            .then(|| decode_canonical_body::<ClientControlSemanticRow>(value.value()).ok())
            .flatten();
        if let Some(row) = &row
            && row.account == incoming.account
            && self::key(row).is_some_and(|expected| expected == key.value())
            && (row.handled
                || row.not_after <= now_ms
                || crate::account_blocks::is_blocked_in_write(tx, row.account, row.peer)?)
        {
            remove.push((key.value().to_vec(), row.clone()));
        } else {
            live += 1;
            sender += usize::from(row.is_some_and(|row| row.peer == incoming.peer));
        }
    }
    drop(table);
    for (key, row) in remove {
        super::continuation::remove_in_write(tx, &row)?;
        crate::mailbox::control::persistence::remove(tx, schema::MAILBOX_CONTROL, &key)?;
    }
    Ok(live < MAX_LIVE_REQUESTS && sender < MAX_LIVE_REQUESTS_PER_SENDER)
}
fn key(row: &ClientControlSemanticRow) -> Option<Vec<u8>> {
    let request = decode_canonical_body::<RequestPlain>(row.body.as_slice()).ok()?;
    Some(super::key(
        row.account,
        derive_relationship_mailbox_request_id(&request).ok()?,
    ))
}
