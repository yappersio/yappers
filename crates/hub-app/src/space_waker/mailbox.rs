//! The waker's one outbound call: `SPACE_WAKE` to one member mailbox. The
//! connection is authenticated by the waker's iroh endpoint, which is exactly
//! what the member's WAKE grant names; no slot, token or signature travels.
//! A wake is best effort: a lost or refused frame only delays a notice. Per
//! grant answers (denied, rate limited, unsupported) never take the shared
//! route out of service for every member that uses it.

#[cfg(test)]
use hub_core::mailbox::ids::StoreId;
use hub_core::{
    bounded::BoundedVec,
    mailbox::{
        ids::{GrantId, SlotId},
        replies::PushState,
        requests::{MAX_SPACE_WAKE_TARGETS, SpaceWake},
    },
    space_wake::SpaceWakeMailboxRoute,
};
use hub_crypto::{EntropySource, OsEntropy};
use hub_net::{IrohEndpoint, IrohEndpointAddr, MailboxClient};
#[cfg(test)]
use std::collections::BTreeMap;
#[cfg(test)]
use std::sync::Arc;
use std::time::Duration;

/// One frame's own timeout: a member mailbox that does not answer is asleep.
const DELIVER_TIMEOUT: Duration = Duration::from_secs(10);

/// What one route's delivery attempt achieved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DeliveryResult {
    /// How many frames the mailbox answered.
    pub delivered: usize,
    /// How long the mailbox asked to be left alone, when it said so.
    pub retry_after: Option<Duration>,
    /// Whether the route itself failed: no connection, a timeout, or a
    /// source refusal that named a retry delay. A per-grant refusal does not.
    pub failed: bool,
}

/// One completed or attempted wake, for the waker runtime's tests.
#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SpaceWakeDeliveryRecord {
    pub store: StoreId,
    pub endpoint: [u8; 32],
    pub entries: Vec<(GrantId, SlotId)>,
}

/// The waker's mailbox path: the real iroh client, or a recorder in tests.
#[derive(Clone)]
pub(crate) enum SpaceWakeDelivery {
    Mailbox {
        endpoint: IrohEndpoint,
        client: Box<MailboxClient>,
    },
    #[cfg(test)]
    Recording(Arc<std::sync::Mutex<Vec<SpaceWakeDeliveryRecord>>>),
    #[cfg(test)]
    Delayed {
        delays: Arc<std::sync::Mutex<BTreeMap<[u8; 32], Duration>>>,
        records: Arc<std::sync::Mutex<Vec<SpaceWakeDeliveryRecord>>>,
    },
    #[cfg(test)]
    Replies {
        results: Arc<std::sync::Mutex<BTreeMap<[u8; 32], DeliveryResult>>>,
        records: Arc<std::sync::Mutex<Vec<SpaceWakeDeliveryRecord>>>,
    },
}

impl SpaceWakeDelivery {
    pub(crate) fn mailbox(endpoint: IrohEndpoint) -> Self {
        Self::Mailbox {
            endpoint,
            client: Box::new(MailboxClient::new()),
        }
    }

    #[cfg(test)]
    pub(crate) fn recording() -> (Self, Arc<std::sync::Mutex<Vec<SpaceWakeDeliveryRecord>>>) {
        let records = Arc::new(std::sync::Mutex::new(Vec::new()));
        (Self::Recording(Arc::clone(&records)), records)
    }

    /// A recorder where each route waits its own delay before answering; a
    /// route without an entry answers at once.
    #[cfg(test)]
    pub(crate) fn delayed(
        delays: impl IntoIterator<Item = ([u8; 32], Duration)>,
    ) -> (Self, Arc<std::sync::Mutex<Vec<SpaceWakeDeliveryRecord>>>) {
        let records = Arc::new(std::sync::Mutex::new(Vec::new()));
        let delays = Arc::new(std::sync::Mutex::new(delays.into_iter().collect()));
        (
            Self::Delayed {
                delays,
                records: Arc::clone(&records),
            },
            records,
        )
    }

    /// A recorder where each route answers with its configured result; a
    /// route without an entry succeeds. Used to prove that a per-grant denial
    /// never backs off the shared route.
    #[cfg(test)]
    pub(crate) fn replies(
        results: impl IntoIterator<Item = ([u8; 32], DeliveryResult)>,
    ) -> (Self, Arc<std::sync::Mutex<Vec<SpaceWakeDeliveryRecord>>>) {
        let records = Arc::new(std::sync::Mutex::new(Vec::new()));
        let results = Arc::new(std::sync::Mutex::new(results.into_iter().collect()));
        (
            Self::Replies {
                results,
                records: Arc::clone(&records),
            },
            records,
        )
    }

    /// Sends `entries` to one member mailbox, chunked to the frame's bound.
    /// One result for the route, never a wait past the caller's overall
    /// deadline.
    pub(crate) async fn deliver(
        &self,
        route: &SpaceWakeMailboxRoute,
        entries: &[(GrantId, SlotId)],
    ) -> DeliveryResult {
        match self {
            #[cfg(test)]
            Self::Recording(records) => {
                records
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(SpaceWakeDeliveryRecord {
                        store: route.store,
                        endpoint: route.endpoint,
                        entries: entries.to_vec(),
                    });
                DeliveryResult {
                    delivered: usize::from(!entries.is_empty()),
                    ..DeliveryResult::default()
                }
            }
            #[cfg(test)]
            Self::Delayed { delays, records } => {
                let delay = delays
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .get(&route.endpoint)
                    .copied()
                    .unwrap_or_default();
                tokio::time::sleep(delay).await;
                records
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(SpaceWakeDeliveryRecord {
                        store: route.store,
                        endpoint: route.endpoint,
                        entries: entries.to_vec(),
                    });
                DeliveryResult {
                    delivered: usize::from(!entries.is_empty()),
                    ..DeliveryResult::default()
                }
            }
            #[cfg(test)]
            Self::Replies { results, records } => {
                records
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(SpaceWakeDeliveryRecord {
                        store: route.store,
                        endpoint: route.endpoint,
                        entries: entries.to_vec(),
                    });
                results
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .get(&route.endpoint)
                    .copied()
                    .unwrap_or_else(|| DeliveryResult {
                        delivered: usize::from(!entries.is_empty()),
                        ..DeliveryResult::default()
                    })
            }
            Self::Mailbox { endpoint, client } => {
                let Some(destination) = destination(route) else {
                    return DeliveryResult {
                        failed: true,
                        ..DeliveryResult::default()
                    };
                };
                let Ok(Ok(session)) =
                    tokio::time::timeout(DELIVER_TIMEOUT, client.connect(endpoint, destination))
                        .await
                else {
                    return DeliveryResult {
                        failed: true,
                        ..DeliveryResult::default()
                    };
                };
                let mut result = DeliveryResult::default();
                for chunk in entries.chunks(MAX_SPACE_WAKE_TARGETS) {
                    let Ok(chunk) = BoundedVec::new(chunk.to_vec()) else {
                        continue;
                    };
                    let request = SpaceWake {
                        entries: chunk,
                        ext: Default::default(),
                    };
                    let mut id = [0; 16];
                    if OsEntropy.fill(&mut id).is_err() {
                        continue;
                    }
                    match tokio::time::timeout(DELIVER_TIMEOUT, session.space_wake(id, &request))
                        .await
                    {
                        // Only an accepted frame proves delivery. Denied,
                        // rate limited, unsupported and unknown answers are
                        // per-grant for this one entry: they never take the
                        // shared route out of service.
                        Ok(Ok(reply)) => note_push_state(&mut result, reply.state),
                        Ok(Err(hub_net::protocols::mailbox::ClientError::Refused {
                            retry_after_ms,
                            ..
                        })) if retry_after_ms > 0 => {
                            result.failed = true;
                            result.retry_after = Some(Duration::from_millis(retry_after_ms.into()));
                        }
                        // A refusal without a retry hint is a per-grant
                        // answer, not evidence that the route is down.
                        Ok(Err(hub_net::protocols::mailbox::ClientError::Refused { .. })) => {}
                        // A broken connection or a timed-out request is the
                        // route's own failure.
                        Ok(Err(_)) | Err(_) => result.failed = true,
                    }
                }
                result
            }
        }
    }
}

/// Records one reply state: only `ACCEPTED` proves an entry was delivered.
/// Every other state is a per-grant answer for this one frame.
fn note_push_state(result: &mut DeliveryResult, state: PushState) {
    if state == PushState::ACCEPTED {
        result.delivered += 1;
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
mod tests {
    use super::*;

    /// Item 1: a denied, rate-limited or unsupported answer for one entry is
    /// the grant's answer, never the route's failure.
    #[test]
    fn per_grant_answers_do_not_fail_the_route() {
        for state in [
            PushState::RATE_LIMITED,
            PushState::UNSUPPORTED,
            PushState::from_code(9).unwrap(),
        ] {
            let mut result = DeliveryResult::default();
            note_push_state(&mut result, state);
            assert_eq!(result, DeliveryResult::default(), "{state:?} backed off");
        }
        let mut accepted = DeliveryResult::default();
        note_push_state(&mut accepted, PushState::ACCEPTED);
        assert_eq!(accepted.delivered, 1);
        assert!(!accepted.failed);
    }
}
