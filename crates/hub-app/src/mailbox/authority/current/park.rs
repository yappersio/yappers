//! P4 failures stop only their exact captured source; owner changes reopen the route.
use super::*;
use hub_core::mailbox::{error::ErrorCode, ids::StoreId};
use hub_net::protocols::mailbox::ClientError;

pub(super) fn blocked(
    resources: &AccountResources,
    service: StoreId,
    scope: [u8; 32],
) -> Result<Option<PublicationStop>, AuthorityPublishError> {
    let mut stops = resources
        .publication_stops
        .lock()
        .map_err(|_| FetchError::Poisoned)?;
    if let Some((recorded, reason)) = stops.get(&service).copied() {
        if recorded == scope {
            return Ok(Some(reason));
        }
        stops.remove(&service);
    }
    Ok(None)
}

pub(super) fn record(
    resources: &AccountResources,
    service: StoreId,
    scope: [u8; 32],
    error: &AuthorityPublishError,
) -> Result<Option<PublicationStop>, AuthorityPublishError> {
    let reason = match error {
        AuthorityPublishError::CounterOverflow => Some(PublicationStop::Integrity),
        AuthorityPublishError::Fetch(error) => match error.as_ref() {
            FetchError::Client(ClientError::Refused { code, .. }) => match *code {
                ErrorCode::AUTH_FAILED => Some(PublicationStop::Authentication),
                ErrorCode::MALFORMED => Some(PublicationStop::Malformed),
                ErrorCode::INTEGRITY_FAILURE => Some(PublicationStop::Integrity),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    };
    if let Some(reason) = reason {
        resources
            .publication_stops
            .lock()
            .map_err(|_| FetchError::Poisoned)?
            .insert(service, (scope, reason));
        tracing::warn!(
            ?reason,
            "mailbox publication parked until its source changes"
        );
    }
    Ok(reason)
}
