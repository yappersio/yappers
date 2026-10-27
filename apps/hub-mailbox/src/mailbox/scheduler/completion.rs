//! Completed response buffers acquire their byte reservation before leaving the worker.

use super::{Input, Lease, ReadyOutcome};
use crate::mailbox::protocol::{self, Outcome};
use hub_core::mailbox_next::ops::FrameKind;
use hub_mailbox_store::StoreError;
use hub_net::protocols::mailbox::{RequestReceiveGuard, ResponseContext, ServiceError};

pub(super) fn discard(
    input: Input,
    lease: Lease,
    error: StoreError,
) -> Result<ReadyOutcome, ServiceError> {
    let Input {
        operation,
        context,
        actor: _,
        kind,
        bytes: _,
        prepared: _,
        response_context,
        receive,
    } = input;
    drop(operation);
    complete(
        kind,
        context.request_id,
        receive,
        response_context,
        lease,
        Err(error),
    )
}

pub(super) fn complete(
    kind: FrameKind,
    id: [u8; 16],
    receive: RequestReceiveGuard,
    context: ResponseContext,
    lease: Lease,
    result: Result<Outcome, StoreError>,
) -> Result<ReadyOutcome, ServiceError> {
    // Every caller has dropped its decoded request payloads before this boundary.
    drop(receive);
    let outcome = result
        .or_else(|error| {
            protocol::error_reply(kind, id, error.code()).map(|frame| Outcome {
                frames: vec![frame],
                actor: None,
            })
        })
        .map_err(|_| ServiceError::InvalidResponse)?;
    let response = context.prepare(outcome.frames)?;
    drop(lease);
    Ok(ReadyOutcome {
        response,
        actor: outcome.actor,
    })
}
