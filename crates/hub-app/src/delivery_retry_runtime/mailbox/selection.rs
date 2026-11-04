//! One bounded account-wide scan resumes only this device's frozen request intents.
//! Future/damaged rows remain untouched; the cursor advances past each chosen request.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::eligibility;
use hub_core::{
    ids::{AccountId, DeviceId, IrohEndpointId},
    mailbox::storage_types::client_request::RequestIntentPhase,
};
use hub_store::mailbox::{MailboxError, MailboxResult, requests::RequestOutboxCursor};

/// Ephemeral scan result; no signed body, receipt or persisted status is invented here.
pub(super) struct Selection {
    /// Exact selected logical request; its original immutable intent remains authoritative.
    pub(super) request: Option<[u8; 16]>,
    /// Position strictly after the chosen row, or after the bounded scan page.
    pub(super) after: Option<RequestOutboxCursor>,
    /// Another bounded page or neighbor can be considered without revisiting this request.
    pub(super) more: bool,
    /// Earliest known future retry from examined rows, in corrected Unix milliseconds.
    pub(super) retry_at_ms: Option<u64>,
}

/// Examines at most 32 rows, admitting no I/O for another endpoint or creating device.
pub(super) fn select(
    store: &hub_store::Store,
    account: AccountId,
    device: DeviceId,
    generation: u32,
    endpoint: IrohEndpointId,
    after: Option<RequestOutboxCursor>,
    now_ms: u64,
) -> MailboxResult<Selection> {
    let identity = store
        .local_identity()?
        .ok_or(MailboxError::PendingAuthority)?;
    if identity.account_id() != account
        || identity.device_id() != device
        || identity.device_generation() != generation
        || identity.iroh_endpoint_id() != endpoint
    {
        return Err(MailboxError::StateChanged);
    }
    let mut page = store.mailbox().request_outbox_page(account, after, 32)?;
    let finished = store
        .mailbox()
        .finish_accepted_direct_requests(account, &page.intents)?;
    page.intents
        .retain(|row| !finished.contains(&row.request_id));
    let mut result = Selection {
        request: None,
        after: page.after,
        more: page.after.is_some()
            || (after.is_some() && page.intents.is_empty() && page.retained == 0),
        retry_at_ms: None,
    };
    for (index, row) in page.intents.iter().enumerate() {
        if row.phase != RequestIntentPhase::OPEN || now_ms >= row.not_after {
            continue;
        }
        let request = match row.request.decode() {
            Ok(request) => request,
            Err(_) => continue,
        };
        let certificate =
            match hub_crypto::mailbox::verify_live_request_signature(&request, request.recipient) {
                Ok(certificate) => certificate,
                Err(_) => continue,
            };
        if request.sender != account
            || request.recipient != row.peer
            || request.request_id != row.request_id
            || certificate.device_id != device
            || certificate.device_generation != generation
        {
            continue;
        }
        let Some(at) = eligibility::next_retry(row).ok().flatten() else {
            continue;
        };
        if at <= now_ms {
            result.request = Some(row.request_id);
            result.after = Some(RequestOutboxCursor::after_request(row.request_id));
            result.more = index.saturating_add(1) < page.intents.len()
                || page.after.is_some()
                || page.retained > 0;
            break;
        }
        result.retry_at_ms = Some(result.retry_at_ms.map_or(at, |old| old.min(at)));
    }
    Ok(result)
}
