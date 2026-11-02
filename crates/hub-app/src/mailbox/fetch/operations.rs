//! Raw guarded exchanges retain unknown bytes and charge requests plus responses.

use super::{FetchError, FetchLease, FetchReply, FetchTransport, budget::Budget};
use hub_core::{
    bounded::BoundedBytes,
    codec::{CanonicalBody, decode_canonical_body, encode_canonical_body},
    mailbox::{
        error::ErrorReply,
        frame_decode::{DecodedMailboxFrame, PayloadStatus},
        ops::{FrameKind, MailboxFrame},
    },
};
use hub_crypto::EntropySource;

pub(super) async fn exchange<T: FetchTransport, Q: CanonicalBody>(
    source: (&T, &FetchLease),
    kind: FrameKind,
    body: &Q,
    count: usize,
    response_bytes: usize,
    entropy: &mut impl EntropySource,
    budget: &mut Budget,
) -> Result<T::Reply, FetchError> {
    let (transport, lease) = source;
    let mut id = [0; 16];
    for _ in 0..4 {
        entropy.fill(&mut id)?;
        if id != [0; 16] {
            break;
        }
    }
    if id == [0; 16] {
        return Err(hub_crypto::EntropyError::Unavailable.into());
    }
    let frame = MailboxFrame {
        kind,
        request_id: id,
        payload: BoundedBytes::new(encode_canonical_body(body)?).map_err(|_| FetchError::Budget)?,
        ext: Default::default(),
    };
    transport.recheck(lease.clone()).await?;
    let reserved = budget.reserve(&frame, response_bytes)?;
    let reply = transport.exchange(frame, count, response_bytes).await?;
    budget.complete(reserved, reply.wire_bytes())?;
    // The closed network response includes EOF validation. A sole ERROR is a
    // whole-request refusal for either one or many requested IDs.
    let whole_refusal = reply.frames().len() == 1
        && reply
            .frames()
            .first()
            .is_some_and(|raw| raw.frame.kind == FrameKind::ERROR);
    if reply.frames().len() != count && !whole_refusal {
        return Err(FetchError::Protocol);
    }
    for decoded in reply.frames() {
        if decoded.frame.request_id != id
            || (decoded.frame.kind != FrameKind::ERROR
                && decoded.frame.kind.code() != kind.code() | 0x80)
        {
            return Err(FetchError::Protocol);
        }
    }
    Ok(reply)
}

pub(super) fn decode<R: CanonicalBody>(frame: &DecodedMailboxFrame) -> Result<R, FetchError> {
    if !matches!(frame.payload, PayloadStatus::Known) {
        return Err(FetchError::Protocol);
    }
    if frame.frame.kind == FrameKind::ERROR {
        let error: ErrorReply = decode_canonical_body(frame.frame.payload.as_slice())?;
        return Err(hub_net::protocols::mailbox::ClientError::Refused {
            code: error.code,
            retry_after_ms: error.retry_after_ms,
            current_revision: error.current_revision,
            unsupported_kind: error.unsupported_kind,
        }
        .into());
    }
    Ok(decode_canonical_body(frame.frame.payload.as_slice())?)
}
