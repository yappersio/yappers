//! Missing tickets have bounded durable backoff and never renew intrinsic expiry.

use super::*;
use hub_store::mailbox::send_intent::send_deadline;

/// Shortest failed-ticket delay, in corrected milliseconds.
pub const MIN_TICKET_REFRESH_BACKOFF_MS: u64 = 1000;
/// Longest failed-ticket delay, in corrected milliseconds.
pub const MAX_TICKET_REFRESH_BACKOFF_MS: u64 = 60 * 60 * 1000;

/// Reduces one failed ticket refresh. Commit the returned row through the normal
/// generation CAS; retries preserve the original authoring and expiry fields.
pub fn ticket_refresh_failed(
    row: &ClientSendRow,
    now_ms: u64,
    backoff_ms: u64,
) -> MailboxResult<ClientSendRow> {
    if terminal(row) {
        return Ok(row.clone());
    }
    if !row.destinations.is_empty() || row.inner_hash.is_some() {
        return Err(MailboxError::InvalidInput(
            "ticket wait requires an unfrozen unnamed send",
        ));
    }
    let deadline = send_deadline(row);
    if now_ms >= deadline {
        return expire(row, now_ms);
    }
    let mut next = row.clone();
    next.due_at_ms = row
        .due_at_ms
        .max(now_ms.saturating_add(
            backoff_ms.clamp(MIN_TICKET_REFRESH_BACKOFF_MS, MAX_TICKET_REFRESH_BACKOFF_MS),
        ))
        .min(deadline);
    Ok(next)
}

#[cfg(test)]
mod tests;
