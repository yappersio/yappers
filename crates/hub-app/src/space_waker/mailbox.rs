//! The waker's one outbound call: `SPACE_WAKE` to one member mailbox. The
//! connection is authenticated by the waker's iroh endpoint, which is exactly
//! what the member's WAKE grant names; no slot, token or signature travels.
//! A wake is best effort: a lost or refused frame only delays a notice.

#[cfg(test)]
use hub_core::mailbox::ids::StoreId;
use hub_core::{
    bounded::BoundedVec,
    mailbox::{
        ids::{GrantId, SlotId},
        requests::{MAX_SPACE_WAKE_TARGETS, SpaceWake},
    },
    space_wake::SpaceWakeMailboxRoute,
};
use hub_crypto::{EntropySource, OsEntropy};
use hub_net::{IrohEndpoint, IrohEndpointAddr, MailboxClient};
#[cfg(test)]
use std::sync::Arc;
use std::time::Duration;

/// One frame's own timeout: a member mailbox that does not answer is asleep.
const DELIVER_TIMEOUT: Duration = Duration::from_secs(10);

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

    /// Sends `entries` to one member mailbox, chunked to the frame's bound.
    /// Returns how many frames the mailbox answered.
    pub(crate) async fn deliver(
        &self,
        route: &SpaceWakeMailboxRoute,
        entries: &[(GrantId, SlotId)],
    ) -> usize {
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
                usize::from(!entries.is_empty())
            }
            Self::Mailbox { endpoint, client } => {
                let Some(destination) = destination(route) else {
                    return 0;
                };
                let Ok(Ok(session)) =
                    tokio::time::timeout(DELIVER_TIMEOUT, client.connect(endpoint, destination))
                        .await
                else {
                    return 0;
                };
                let mut delivered = 0;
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
                    if tokio::time::timeout(DELIVER_TIMEOUT, session.space_wake(id, &request))
                        .await
                        .is_ok_and(|reply| reply.is_ok())
                    {
                        delivered += 1;
                    }
                }
                delivered
            }
        }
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
