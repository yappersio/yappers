//! Per-entry Get failures preserve ordinal binding and never hide known siblings.

use super::*;
use hub_core::codec::CanonicalBody;
use hub_core::mailbox::ops::MailboxFrame;
use hub_core::mailbox::{
    ids::CopyId,
    inbox::Get,
    replies::{GetReply, GetState},
};

pub(super) async fn get<T: FetchTransport, R: FetchReceiver>(
    transport: &T,
    receiver: &mut R,
    entropy: &mut impl EntropySource,
    lease: &FetchLease,
    turn: &mut Turn,
    ids: BoundedVec<CopyId, 64>,
    share_bytes: bool,
) -> Result<(), FetchError> {
    let store = transport.store_id();
    let available = if share_bytes {
        turn.budget.bytes / 2
    } else {
        turn.budget.bytes
    };
    let overhead = ids
        .len()
        .checked_mul(GetReply::COPY_WIRE_OVERHEAD_BYTES)
        .and_then(|bytes| bytes.checked_add(Get::MAX_BODY_BYTES))
        .and_then(|bytes| bytes.checked_add(MailboxFrame::MAX_WIRE_OVERHEAD_BYTES))
        .ok_or(FetchError::Budget)?;
    let copies = available
        .checked_sub(overhead)
        .filter(|bytes| *bytes >= 1024)
        .ok_or(FetchError::Budget)?;
    let request = Get {
        ids,
        byte_budget: u32::try_from(copies).map_err(|_| FetchError::Budget)?,
        ext: Default::default(),
    };
    let response = operations::exchange(
        (transport, lease),
        FrameKind::GET,
        &request,
        request.ids.len(),
        copies + GetReply::COPY_WIRE_OVERHEAD_BYTES * request.ids.len(),
        entropy,
        &mut turn.budget,
    )
    .await?;
    if response.frames().len() == 1
        && let Some(raw) = response.frames().first()
        && raw.frame.kind == FrameKind::ERROR
    {
        if matches!(raw.payload, PayloadStatus::Unknown { .. }) {
            // There is no per-entry ordinal in a whole-request refusal. Retain
            // it against the store operation, never the first requested copy.
            receiver
                .retain_unknown(
                    store,
                    None,
                    encode_canonical_body(&raw.frame)?,
                    lease.clone(),
                )
                .await?;
            turn.issue(store, FetchIssueKind::Unsupported);
            return Ok(());
        }
        let _: GetReply = operations::decode(raw)?;
        return Err(FetchError::Protocol);
    }
    let mut remaining = copies;
    for (index, (raw, expected)) in response
        .frames()
        .iter()
        .zip(request.ids.as_slice())
        .enumerate()
    {
        match &raw.payload {
            PayloadStatus::Unknown { .. } => {
                receiver
                    .retain_unknown(
                        store,
                        Some(*expected),
                        encode_canonical_body(&raw.frame)?,
                        lease.clone(),
                    )
                    .await?;
                turn.issue(store, FetchIssueKind::Unsupported);
                continue;
            }
            PayloadStatus::Malformed(_) => {
                turn.issue(store, FetchIssueKind::Invalid);
                continue;
            }
            PayloadStatus::Known => {}
        }
        let reply: GetReply = match operations::decode(raw) {
            Ok(reply) => reply,
            Err(error @ FetchError::Client(_)) => {
                turn.retry_after(&error);
                turn.issue(store, FetchIssueKind::Unavailable);
                continue;
            }
            Err(_) => {
                turn.issue(store, FetchIssueKind::Invalid);
                continue;
            }
        };
        if usize::from(reply.index) != index
            || reply.id != *expected
            || reply.last != (index + 1 == request.ids.len())
        {
            return Err(FetchError::Protocol);
        }
        if reply.state == GetState::BUDGET_EXHAUSTED {
            // It waits on the store and did not fit this turn: another turn takes it now, not
            // the next push or poll.
            turn.report.stop = FetchStop::Bytes;
        }
        if reply.state == GetState::BODY {
            let copy = reply.copy.ok_or(FetchError::Protocol)?;
            remaining = remaining
                .checked_sub(copy.as_bytes().len())
                .ok_or(FetchError::Protocol)?;
            match receiver.receive(store, copy, lease.clone()).await {
                Ok(()) => turn.report.bodies += 1,
                Err(hub_store::mailbox::MailboxError::Capacity(
                    hub_store::mailbox::MailboxPool::Quarantine,
                )) => {
                    turn.issue(store, FetchIssueKind::Capacity);
                }
                Err(hub_store::mailbox::MailboxError::Capacity(_)) => {
                    turn.pause_get = true;
                    turn.issue(store, FetchIssueKind::Capacity);
                }
                Err(error @ hub_store::mailbox::MailboxError::Store(_)) => {
                    return Err(error.into());
                }
                Err(_) => {
                    // No ACK follows a failed local commit. A bad item must not
                    // hide a later independently authenticated sibling result.
                    turn.issue(store, FetchIssueKind::Invalid);
                }
            }
        }
    }
    Ok(())
}
