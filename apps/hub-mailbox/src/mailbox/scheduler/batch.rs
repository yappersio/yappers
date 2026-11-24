//! A single blocking writer dispatches reserved classes first and groups only ready bounded mutations.

use super::{
    super::{
        protocol::{self, Operation, Outcome},
        service::Shared,
    },
    Job,
    completion::complete,
};
use hub_mailbox_store::{ReadyMutation, StoreError};
use std::collections::VecDeque;

pub(super) fn execute(shared: &Shared, mut queued: VecDeque<Job>) {
    let mut ordered = VecDeque::new();
    let mut last = None;
    while !queued.is_empty() {
        let rank = queued.iter().map(|job| job.lease.class.rank()).min();
        let different = queued
            .iter()
            .position(|job| Some(job.lease.class.rank()) == rank && job.lease.allocation != last);
        let position = different.or_else(|| {
            queued
                .iter()
                .position(|job| Some(job.lease.class.rank()) == rank)
        });
        let Some(job) = position.and_then(|index| queued.remove(index)) else {
            break;
        };
        last = job.lease.allocation;
        ordered.push_back(job);
    }
    while let Some(first) = ordered.pop_front() {
        if first.response.is_closed() {
            continue;
        }
        if is_mutation(&first.input.operation) {
            let mut jobs = vec![first];
            while ordered
                .front()
                .is_some_and(|job| is_mutation(&job.input.operation))
            {
                if let Some(job) = ordered.pop_front()
                    && !job.response.is_closed()
                {
                    jobs.push(job);
                }
            }
            mutations(shared, jobs);
        } else {
            let observation = first.input.observation;
            let result = shared.sample().and_then(|sample| {
                shared.execute(
                    first.input.operation,
                    &first.input.context,
                    first.input.actor.as_ref(),
                    sample,
                    first.input.kind,
                    first.input.prepared,
                )
            });
            shared.stats.record_outcome(&observation, &result);
            shared.hint_result(first.input.kind, first.lease.allocation, &result);
            send(
                first.input.kind,
                first.input.context.request_id,
                first.input.receive,
                first.input.response_context,
                first.lease,
                first.response,
                result,
            );
        }
    }
}

fn is_mutation(value: &Operation) -> bool {
    matches!(
        value,
        Operation::Put(_)
            | Operation::Ack(_)
            | Operation::Grants(_)
            | Operation::RecordPut(_)
            | Operation::Push(_)
            | Operation::Wake(_)
            | Operation::SpaceWake(_)
    )
}

fn mutations(shared: &Shared, jobs: Vec<Job>) {
    let mut work_guards = Vec::with_capacity(jobs.len());
    let mut requests = Vec::with_capacity(jobs.len());
    let mut replies = Vec::with_capacity(jobs.len());
    for job in jobs {
        work_guards.push(job._work);
        let observation = job.input.observation.clone();
        match job.input.operation.mutation() {
            Some(request) => {
                requests.push(ReadyMutation {
                    context: job.input.context.clone(),
                    actor: job.input.actor,
                    request,
                });
                replies.push((
                    job.input.kind,
                    job.input.context.request_id,
                    job.input.receive,
                    job.input.response_context,
                    job.lease,
                    job.response,
                    observation,
                ));
            }
            None => {
                shared.stats.store_error(&StoreError::Malformed);
                send(
                    job.input.kind,
                    job.input.context.request_id,
                    job.input.receive,
                    job.input.response_context,
                    job.lease,
                    job.response,
                    Err(StoreError::Malformed),
                );
            }
        }
    }
    let result = shared.sample().and_then(|sample| {
        shared
            .store()?
            .commit_group(sample, &requests)
            .map(|value| value.into_outcome())
    });
    // All full mutation payloads leave memory before their receive guards can drop.
    drop(requests);
    match result {
        Ok(results) => {
            let mut results = results.into_iter();
            for (kind, id, receive, response_context, lease, response, observation) in replies {
                let result = results
                    .next()
                    .ok_or(StoreError::Integrity)
                    .and_then(|result| result)
                    .and_then(|result| protocol::mutation_reply(kind, id, result))
                    .map(|frame| Outcome {
                        frames: vec![frame],
                        actor: None,
                        delivered: Vec::new(),
                    });
                shared.stats.record_outcome(&observation, &result);
                shared.hint_result(kind, lease.allocation, &result);
                send(kind, id, receive, response_context, lease, response, result);
            }
        }
        Err(error) => {
            for (kind, id, receive, response_context, lease, response, _observation) in replies {
                shared.stats.store_error(&error);
                let result = protocol::error_reply(kind, id, error.code()).map(|frame| Outcome {
                    frames: vec![frame],
                    actor: None,
                    delivered: Vec::new(),
                });
                send(kind, id, receive, response_context, lease, response, result);
            }
        }
    }
}

fn send(
    kind: hub_core::mailbox::ops::FrameKind,
    id: [u8; 16],
    receive: hub_net::protocols::mailbox::RequestReceiveGuard,
    context: hub_net::protocols::mailbox::ResponseContext,
    lease: super::Lease,
    response: tokio::sync::oneshot::Sender<
        Result<super::ReadyOutcome, hub_net::protocols::mailbox::ServiceError>,
    >,
    result: Result<Outcome, StoreError>,
) {
    // Encode and reserve before dropping work admission or delivering through oneshot.
    let result = complete(kind, id, receive, context, lease, result);
    let _ = response.send(result);
}
