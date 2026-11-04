//! Frozen request destinations share one custody/epoch/retry selection rule.
//! Selection grants no authority and never changes signed bytes or original deadlines.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use hub_core::{
    codec::CanonicalWireError,
    mailbox::{
        ids::{CopyId, StoreId},
        storage_types::client_request::{ClientRequestIntent, RequestDeliveryState},
    },
};
use hub_store::mailbox::{MailboxError, MailboxResult};

/// Exact newest authorized copy, with any earlier valid custody preserved for this store.
pub(crate) struct DestinationSelection {
    /// Exact selected ciphertext identity.
    pub(crate) copy: CopyId,
    /// Earliest persisted retry time, in corrected Unix milliseconds.
    pub(crate) retry_at_ms: u64,
    /// An originally selected variant already committed at this same store.
    pub(crate) committed: bool,
    /// Current state permits another automatic attempt of these exact bytes.
    pub(crate) retryable: bool,
}

/// Keeps custody of an older authorized epoch while selecting the newest retryable variant.
pub(crate) fn destination(
    row: &ClientRequestIntent,
    source: StoreId,
) -> MailboxResult<DestinationSelection> {
    let mut choices = row
        .destinations
        .as_slice()
        .iter()
        .map(|value| value.decode())
        .collect::<Result<Vec<_>, _>>()?;
    choices.retain(|choice| choice.store == source);
    let committed = choices
        .iter()
        .any(|choice| choice.state == RequestDeliveryState::COMMITTED);
    let selected = choices
        .into_iter()
        .map(|choice| {
            let header = choice.copy.decode()?.header.decode()?;
            Ok::<_, CanonicalWireError>((
                header.epoch,
                header.copy_id,
                choice.retry_at_ms,
                choice.state,
            ))
        })
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .max_by_key(|(epoch, _, _, _)| *epoch)
        .ok_or(MailboxError::Integrity("request destination is missing"))?;
    Ok(DestinationSelection {
        copy: selected.1,
        retry_at_ms: selected.2,
        committed,
        retryable: matches!(
            selected.3,
            RequestDeliveryState::READY | RequestDeliveryState::RETRY
        ),
    })
}

/// Earliest retry still permitted among the original named stores; terminal work has none.
pub(crate) fn next_retry(row: &ClientRequestIntent) -> MailboxResult<Option<u64>> {
    let mut earliest = None;
    if row.ext.bootstrap.is_none() {
        let at = row
            .ext
            .direct_retry_at_ms
            .unwrap_or(row.request.decode()?.created_at);
        return Ok((at < row.not_after).then_some(at));
    }
    for entry in row
        .ext
        .bootstrap
        .iter()
        .flat_map(|bootstrap| bootstrap.entries.as_slice())
    {
        let choice = destination(row, entry.decode()?.store_id)?;
        if !choice.committed && choice.retryable {
            earliest =
                Some(earliest.map_or(choice.retry_at_ms, |old: u64| old.min(choice.retry_at_ms)));
        }
    }
    Ok(earliest.filter(|time| *time < row.not_after))
}
