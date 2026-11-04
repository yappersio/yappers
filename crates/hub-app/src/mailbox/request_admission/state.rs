//! Rejected events finish once; deferred events only resume against changed local inputs.
use super::*;
use hub_core::{codec::decode_canonical_body, mailbox::request::RequestPlain};
use hub_net::mailbox_catalog::MailboxCatalog;

pub(super) fn early(
    app: &HubApp,
    event: &ClientControlSemanticRow,
    inputs: [u8; 32],
    catalog: &MailboxCatalog,
) -> hub_store::mailbox::MailboxResult<Option<RequestAdmission>> {
    if event.ext.deferred_inputs == Some(inputs) {
        return Ok(Some(RequestAdmission::Deferred));
    }
    let request: RequestPlain =
        decode_canonical_body(event.body.as_slice()).map_err(MailboxError::from)?;
    let certificate = hub_crypto::mailbox::verify_live_request_signature(&request, event.account)?;
    let repo = app.store().mailbox();
    let author = repo.control_authority_snapshot(
        event.account,
        event.peer,
        certificate.device_id,
        certificate.device_generation,
    )?;
    if author.as_ref().is_some_and(|author| author.known_revoked()) {
        repo.reject_control_event(event)?;
        return Ok(Some(RequestAdmission::Rejected));
    }
    let mut unavailable = author.is_none_or(|author| !author.active());
    if let Some(mailbox) = &request.ext.mailbox {
        for route in mailbox
            .authority
            .decode()
            .map_err(MailboxError::from)?
            .routes
            .as_slice()
        {
            let store = route
                .decode()
                .and_then(|route| route.store.decode())
                .map_err(MailboxError::from)?;
            unavailable |= catalog
                .pin(store.store_id)
                .is_none_or(|pin| pin.service_key().into_bytes() != store.service_key);
        }
    }
    if unavailable {
        repo.defer_control_event(event, inputs)?;
        return Ok(Some(RequestAdmission::Deferred));
    }
    Ok(None)
}

pub(super) fn failed(
    app: &HubApp,
    event: &ClientControlSemanticRow,
    inputs: Option<[u8; 32]>,
    error: MailboxError,
) -> Result<RequestAdmission, RequestAdmissionError> {
    match error {
        MailboxError::Crypto(_)
        | MailboxError::InvalidInput(_)
        | MailboxError::Unsupported(_)
        | MailboxError::Canonical(_) => {
            app.store()
                .mailbox()
                .reject_control_event(event)
                .map_err(Box::new)?;
            Ok(RequestAdmission::Rejected)
        }
        MailboxError::Relationship(error)
            if matches!(
                error.as_ref(),
                hub_store::RelationshipStoreError::SyncedDocumentRejected(_)
            ) =>
        {
            app.store()
                .mailbox()
                .reject_control_event(event)
                .map_err(Box::new)?;
            Ok(RequestAdmission::Rejected)
        }
        MailboxError::PendingAuthority
        | MailboxError::Capacity(_)
        | MailboxError::StateChanged
        | MailboxError::Relationship(_) => {
            if let Some(inputs) = inputs {
                app.store()
                    .mailbox()
                    .defer_control_event(event, inputs)
                    .map_err(Box::new)?;
            }
            Ok(RequestAdmission::Deferred)
        }
        error => Err(RequestAdmissionError::Repository(Box::new(error))),
    }
}
