//! Exact per-store ACK batches settle only after a matching successful reply.

use super::*;
use hub_core::{
    codec::CanonicalBytes,
    mailbox::{
        inbox::{Ack, AckEntry},
        replies::AckReply,
    },
};

pub(super) async fn send<T: FetchTransport, R: FetchReceiver>(
    transport: &T,
    receiver: &mut R,
    entropy: &mut impl EntropySource,
    lease: &FetchLease,
    turn: &mut Turn,
    entries: Vec<CanonicalBytes<AckEntry, 99>>,
) -> Result<(), FetchError> {
    let store = transport.store_id();
    if entries.len() > 64 {
        return Err(FetchError::Protocol);
    }
    let mut understood = Vec::new();
    for entry in entries {
        let value = entry.decode()?;
        if turn.budget.see(store, value.copy_id) {
            understood.push((value.copy_id, entry));
        }
    }
    understood.sort_by_key(|(id, _)| *id);
    if understood
        .windows(2)
        .any(|pair| pair.first().map(|(id, _)| id) == pair.last().map(|(id, _)| id))
    {
        return Err(FetchError::Protocol);
    }
    if understood.is_empty() {
        return Ok(());
    }
    let entries = understood
        .into_iter()
        .map(|(_, entry)| entry)
        .collect::<Vec<_>>();
    let request = Ack {
        entries: BoundedVec::new(entries.clone()).map_err(|_| FetchError::Protocol)?,
        ext: Default::default(),
    };
    let response = operations::exchange(
        (transport, lease),
        FrameKind::ACK,
        &request,
        1,
        256,
        entropy,
        &mut turn.budget,
    )
    .await?;
    let reply: AckReply =
        operations::decode(response.frames().first().ok_or(FetchError::Protocol)?)?;
    if usize::from(reply.processed) != entries.len() {
        return Err(FetchError::Protocol);
    }
    let count = entries.len();
    receiver.acknowledged(store, entries, lease.clone()).await?;
    turn.report.acknowledged += count;
    Ok(())
}
