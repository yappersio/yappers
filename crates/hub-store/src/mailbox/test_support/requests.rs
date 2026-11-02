//! Future-body fixture only changes retained local evidence, never a document or permission.
use crate::mailbox::{MailboxError, MailboxResult, control::persistence, requests, schema};
use hub_core::{
    bounded::BoundedBytes, codec::encode_canonical_body,
    mailbox::storage_types::client_ticket::ClientControlSemanticRow,
};

/// Models an unrecognized critical request field in an already retained local event.
pub fn retain_unknown_request_body(
    store: &crate::Store,
    mut event: ClientControlSemanticRow,
) -> MailboxResult<()> {
    let mut body = event.body.as_slice().to_vec();
    body.extend_from_slice(&[3, 3, 1, 99]);
    event.body = BoundedBytes::new(body)
        .map_err(|_| MailboxError::InvalidInput("future request fixture"))?;
    event.identity = requests::control_identity(event.kind, event.body.as_slice());
    let tx = crate::durable_write(&store.database())?;
    persistence::put(
        &tx,
        schema::MAILBOX_CONTROL,
        &requests::semantic::key(&event),
        &encode_canonical_body(&event)?,
    )?;
    tx.commit()?;
    Ok(())
}
