//! The waker's outbound SPACE_WAKE call. The member's WAKE grant names the
//! authenticated iroh endpoint. Replies acknowledge a frame, without a
//! per-slot or provider delivery receipt.

#[cfg(test)]
use hub_core::mailbox::ids::StoreId;
use hub_core::{
    bounded::BoundedVec,
    mailbox::{
        ids::{GrantId, SlotId},
        replies::PushState,
        requests::SpaceWake,
    },
    space_wake::SpaceWakeMailboxRoute,
};
use hub_crypto::{EntropySource, OsEntropy};
use hub_net::{IrohEndpoint, IrohEndpointAddr, MailboxClient};
#[cfg(test)]
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
};
use std::{future::Future, time::Duration};
use tokio::time::{Instant, timeout_at};

const DELIVER_TIMEOUT: Duration = Duration::from_secs(10);

pub(super) type WakeEntry = (GrantId, SlotId);

/// Supplies a frame after the dial, when its targets can be checked and claimed.
pub(super) trait FrameSource {
    /// Reconcile pending entries before opening a connection, without claiming a phone.
    fn prepare(&mut self) -> bool;

    fn next(
        &mut self,
        reply: Option<FrameReply>,
    ) -> impl Future<Output = Option<Vec<WakeEntry>>> + Send;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FrameReply {
    Accepted,
    Denied,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeliveryResult {
    Completed,
    Failed,
    RetryAfter(Duration),
    TimedOut,
    Yielded,
    Skipped,
}

#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SpaceWakeDeliveryRecord {
    pub store: StoreId,
    pub endpoint: [u8; 32],
    pub entries: Vec<WakeEntry>,
}

#[cfg(test)]
type Records = Arc<Mutex<Vec<SpaceWakeDeliveryRecord>>>;
#[cfg(test)]
type Script = Arc<Mutex<BTreeMap<[u8; 32], VecDeque<Result<FrameReply, DeliveryResult>>>>>;
#[cfg(test)]
type TimedReply = (Duration, Result<FrameReply, DeliveryResult>);
#[cfg(test)]
type TimedScript = Arc<Mutex<VecDeque<TimedReply>>>;
#[cfg(test)]
type Dials = Arc<Mutex<Vec<[u8; 32]>>>;

#[derive(Clone)]
pub(crate) enum SpaceWakeDelivery {
    Mailbox {
        endpoint: IrohEndpoint,
        client: Box<MailboxClient>,
    },
    #[cfg(test)]
    Recording(Records),
    #[cfg(test)]
    Delayed {
        delays: Arc<Mutex<BTreeMap<[u8; 32], Duration>>>,
        records: Records,
    },
    #[cfg(test)]
    Replies { replies: Script, records: Records },
    #[cfg(test)]
    HeldReply {
        endpoint: [u8; 32],
        result: Result<FrameReply, DeliveryResult>,
        records: Records,
    },
    #[cfg(test)]
    Scripted {
        dead: Option<[u8; 32]>,
        replies: TimedScript,
        dials: Dials,
        records: Records,
    },
}

impl SpaceWakeDelivery {
    #[cfg(test)]
    pub(super) fn scripted(
        dead: Option<[u8; 32]>,
        replies: impl IntoIterator<Item = TimedReply>,
    ) -> (Self, Records, Dials) {
        let records = Records::default();
        let dials = Dials::default();
        (
            Self::Scripted {
                dead,
                replies: Arc::new(Mutex::new(replies.into_iter().collect())),
                dials: Arc::clone(&dials),
                records: Arc::clone(&records),
            },
            records,
            dials,
        )
    }
    #[cfg(test)]
    pub(super) fn held_reply(
        endpoint: [u8; 32],
        result: Result<FrameReply, DeliveryResult>,
    ) -> (Self, Records) {
        let records = Records::default();
        (
            Self::HeldReply {
                endpoint,
                result,
                records: Arc::clone(&records),
            },
            records,
        )
    }
    pub(crate) fn mailbox(endpoint: IrohEndpoint) -> Self {
        Self::Mailbox {
            endpoint,
            client: Box::new(MailboxClient::new()),
        }
    }

    #[cfg(test)]
    pub(crate) fn recording() -> (Self, Records) {
        let records = Records::default();
        (Self::Recording(Arc::clone(&records)), records)
    }

    #[cfg(test)]
    pub(super) fn delayed(
        delays: impl IntoIterator<Item = ([u8; 32], Duration)>,
    ) -> (Self, Records) {
        let records = Records::default();
        let delays = Arc::new(Mutex::new(delays.into_iter().collect()));
        (
            Self::Delayed {
                delays,
                records: Arc::clone(&records),
            },
            records,
        )
    }

    #[cfg(test)]
    pub(super) fn replies(
        replies: impl IntoIterator<Item = ([u8; 32], Result<FrameReply, DeliveryResult>)>,
    ) -> (Self, Records) {
        let records = Records::default();
        let mut script: BTreeMap<_, VecDeque<_>> = BTreeMap::new();
        for (endpoint, reply) in replies {
            script.entry(endpoint).or_default().push_back(reply);
        }
        (
            Self::Replies {
                replies: Arc::new(Mutex::new(script)),
                records: Arc::clone(&records),
            },
            records,
        )
    }

    /// Pulls one bounded frame at a time. Reporting each answer before
    /// pulling the next frame preserves progress if the route runs out of time.
    pub(super) async fn deliver(
        &self,
        route: &SpaceWakeMailboxRoute,
        deadline: Instant,
        frames: &mut impl FrameSource,
    ) -> DeliveryResult {
        if Instant::now() >= deadline {
            return DeliveryResult::Yielded;
        }
        if !frames.prepare() {
            return DeliveryResult::Skipped;
        }
        if Instant::now() >= deadline {
            return DeliveryResult::Yielded;
        }
        match self {
            #[cfg(test)]
            Self::Recording(records) => {
                record_frames(route, records, frames, || Ok(FrameReply::Accepted)).await
            }
            #[cfg(test)]
            Self::Delayed { delays, records } => {
                let delay = delays
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .get(&route.endpoint)
                    .copied()
                    .unwrap_or_default();
                if timeout_at(deadline, tokio::time::sleep(delay))
                    .await
                    .is_err()
                {
                    return DeliveryResult::TimedOut;
                }
                record_frames(route, records, frames, || Ok(FrameReply::Accepted)).await
            }
            #[cfg(test)]
            Self::Replies { replies, records } => {
                record_frames(route, records, frames, || {
                    replies
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .get_mut(&route.endpoint)
                        .and_then(VecDeque::pop_front)
                        .unwrap_or(Ok(FrameReply::Accepted))
                })
                .await
            }
            #[cfg(test)]
            Self::HeldReply {
                endpoint,
                result,
                records,
            } => {
                let mut previous = None;
                while let Some(entries) = frames.next(previous).await {
                    record_frame(route, records, entries);
                    previous = if route.endpoint == *endpoint {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        match result {
                            Ok(reply) => Some(*reply),
                            Err(result) => return *result,
                        }
                    } else {
                        Some(FrameReply::Accepted)
                    };
                }
                DeliveryResult::Completed
            }
            #[cfg(test)]
            Self::Scripted {
                dead,
                replies,
                dials,
                records,
            } => {
                dials.lock().unwrap().push(route.endpoint);
                if *dead == Some(route.endpoint) {
                    tokio::time::sleep_until(deadline).await;
                    return DeliveryResult::TimedOut;
                }
                let mut previous = None;
                while let Some(entries) = frames.next(previous).await {
                    record_frame(route, records, entries);
                    let (delay, reply) = replies
                        .lock()
                        .unwrap()
                        .pop_front()
                        .unwrap_or((Duration::ZERO, Ok(FrameReply::Accepted)));
                    if timeout_at(deadline, tokio::time::sleep(delay))
                        .await
                        .is_err()
                    {
                        return DeliveryResult::TimedOut;
                    }
                    match reply {
                        Ok(reply) => previous = Some(reply),
                        Err(result) => return result,
                    }
                }
                DeliveryResult::Completed
            }
            Self::Mailbox { endpoint, client } => {
                let Some(destination) = destination(route) else {
                    return DeliveryResult::Failed;
                };
                let session = match timeout_at(
                    deadline.min(Instant::now() + DELIVER_TIMEOUT),
                    client.connect(endpoint, destination),
                )
                .await
                {
                    Ok(Ok(session)) => session,
                    Ok(Err(_)) => return DeliveryResult::Failed,
                    Err(_) => return timeout_result(deadline),
                };
                // A parallel route may have covered targets during the dial.
                let Some(mut entries) = frames.next(None).await else {
                    return DeliveryResult::Completed;
                };
                loop {
                    if Instant::now() >= deadline {
                        return DeliveryResult::Yielded;
                    }
                    let Ok(entries_for_wire) = BoundedVec::new(entries) else {
                        return DeliveryResult::Failed;
                    };
                    let request = SpaceWake {
                        entries: entries_for_wire,
                        ext: Default::default(),
                    };
                    let mut id = [0; 16];
                    if OsEntropy.fill(&mut id).is_err() {
                        return DeliveryResult::Failed;
                    }
                    let reply = match timeout_at(
                        deadline.min(Instant::now() + DELIVER_TIMEOUT),
                        session.space_wake(id, &request),
                    )
                    .await
                    {
                        Ok(Ok(reply)) => frame_reply(reply.state),
                        Ok(Err(hub_net::protocols::mailbox::ClientError::Refused {
                            retry_after_ms,
                            ..
                        })) if retry_after_ms > 0 => {
                            return DeliveryResult::RetryAfter(Duration::from_millis(
                                retry_after_ms.into(),
                            ));
                        }
                        Ok(Err(hub_net::protocols::mailbox::ClientError::Refused { .. })) => {
                            FrameReply::Denied
                        }
                        Ok(Err(_)) => return DeliveryResult::Failed,
                        Err(_) => return timeout_result(deadline),
                    };
                    let Some(next) = frames.next(Some(reply)).await else {
                        return DeliveryResult::Completed;
                    };
                    entries = next;
                }
            }
        }
    }
}

fn timeout_result(deadline: Instant) -> DeliveryResult {
    if Instant::now() >= deadline {
        DeliveryResult::TimedOut
    } else {
        DeliveryResult::Failed
    }
}

/// ACCEPTED acknowledges the submitted targets even when the mailbox woke
/// zero slots. Other states settle this frame without starting a cooldown.
fn frame_reply(state: PushState) -> FrameReply {
    if state == PushState::ACCEPTED {
        FrameReply::Accepted
    } else {
        FrameReply::Denied
    }
}

/// The member-signed route as a dial destination; an unusable relay hint
/// still leaves the signed endpoint.
fn destination(route: &SpaceWakeMailboxRoute) -> Option<IrohEndpointAddr> {
    let endpoint = iroh::EndpointId::from_bytes(&route.endpoint).ok()?;
    let mut destination = IrohEndpointAddr::new(endpoint);
    if !route.relay_hint.is_empty()
        && let Ok(text) = std::str::from_utf8(route.relay_hint.as_slice())
        && let Ok(relay) = text.parse::<iroh::RelayUrl>()
    {
        destination = destination.with_relay_url(relay);
    }
    Some(destination)
}

#[cfg(test)]
async fn record_frames(
    route: &SpaceWakeMailboxRoute,
    records: &Records,
    frames: &mut impl FrameSource,
    mut reply: impl FnMut() -> Result<FrameReply, DeliveryResult>,
) -> DeliveryResult {
    let mut previous = None;
    while let Some(entries) = frames.next(previous).await {
        record_frame(route, records, entries);
        match reply() {
            Ok(reply) => previous = Some(reply),
            Err(result) => return result,
        }
    }
    DeliveryResult::Completed
}

#[cfg(test)]
fn record_frame(route: &SpaceWakeMailboxRoute, records: &Records, entries: Vec<WakeEntry>) {
    records
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(SpaceWakeDeliveryRecord {
            store: route.store,
            endpoint: route.endpoint,
            entries,
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waker_003_only_accepted_replies_count_as_accepted_attempts() {
        for state in [
            PushState::RATE_LIMITED,
            PushState::UNSUPPORTED,
            PushState::from_code(9).unwrap(),
        ] {
            assert_eq!(frame_reply(state), FrameReply::Denied);
        }
        assert_eq!(frame_reply(PushState::ACCEPTED), FrameReply::Accepted);
    }
}
