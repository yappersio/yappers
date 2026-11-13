//! The endpoint's address record on the Mainline DHT (Wave R1), beside our pkarr servers
//! (`paced_pkarr`): the same record, signed the same way, naming the home relay alone and
//! never an IP address, in the public mode only (`crate::dht::allowed`).
//!
//! - Publishing: the latest record goes out at once when it changes and again every
//!   [`DHT_REPUBLISH_EVERY`], within the two hours DHT nodes keep an item. A put that fails
//!   is tried again after five seconds, twice as long each time up to a quarter of an hour:
//!   a lost put must not keep a new home relay out of the DHT for long.
//! - Resolving: the DHT is asked only after [`DHT_RESOLVE_DELAY`] and only for a peer no
//!   pkarr relay returned a record for in the last minute (the fast path's answer, whether
//!   found or not found there, keeps the peer's id off strangers' DHT nodes). A dial that
//!   succeeds meanwhile drops the lookup before it starts. A get that finds nothing is made
//!   once more ([`DHT_RESOLVE_ATTEMPTS`]).

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use iroh::{
    Endpoint, EndpointId, SecretKey,
    address_lookup::{
        AddrFilter, AddressLookup, AddressLookupBuilder, AddressLookupBuilderError,
        DEFAULT_PKARR_TTL, EndpointData, EndpointInfo, Error as AddressLookupError,
        Item as AddressLookupItem,
    },
};
use n0_future::{boxed::BoxStream, task::AbortOnDropHandle};
use tokio::sync::watch;

use super::PkarrFound;
use crate::dht::DhtNode;

/// How often an unchanged record is put on the DHT again.
pub const DHT_REPUBLISH_EVERY: Duration = Duration::from_secs(60 * 60);
/// How long a lookup waits before it asks the DHT.
pub const DHT_RESOLVE_DELAY: Duration = Duration::from_secs(2);
/// The first wait after a failed put.
const FIRST_RETRY: Duration = Duration::from_secs(5);
/// The longest wait after failed puts.
const MAX_RETRY: Duration = Duration::from_secs(15 * 60);

/// How many gets one lookup makes at most: a get that finds nothing is made once more, as
/// a DHT query can miss a record when answers are lost.
pub const DHT_RESOLVE_ATTEMPTS: usize = 2;

/// The provenance a DHT answer carries in iroh's path sources.
pub const DHT_PROVENANCE: &str = "hub-dht";

/// Builds a [`DhtLookup`] for the endpoint it is installed on.
#[derive(Debug)]
pub(super) struct DhtLookupBuilder {
    pub(super) node: Arc<DhtNode>,
    pub(super) found: PkarrFound,
}

impl AddressLookupBuilder for DhtLookupBuilder {
    fn into_address_lookup(
        self,
        endpoint: &Endpoint,
    ) -> Result<impl AddressLookup, AddressLookupBuilderError> {
        Ok(DhtLookup::new(
            endpoint.secret_key().clone(),
            self.node,
            self.found,
        ))
    }
}

/// Publishes the endpoint's address record to the DHT and resolves peers' records there
/// (see the module doc); its publisher stops when it is dropped.
#[derive(Debug)]
pub(super) struct DhtLookup {
    secret_key_id: EndpointId,
    node: Arc<DhtNode>,
    found: PkarrFound,
    latest: watch::Sender<Option<EndpointInfo>>,
    _task: AbortOnDropHandle<()>,
}

impl DhtLookup {
    pub(super) fn new(secret_key: SecretKey, node: Arc<DhtNode>, found: PkarrFound) -> Self {
        let (latest, records) = watch::channel(None);
        let secret_key_id = secret_key.public();
        let task = tokio::spawn(publish_latest(secret_key, Arc::clone(&node), records));
        Self {
            secret_key_id,
            node,
            found,
            latest,
            _task: AbortOnDropHandle::new(task),
        }
    }
}

impl AddressLookup for DhtLookup {
    fn publish(&self, data: &EndpointData) {
        // The home relay alone, never an IP address: a DHT record is world-readable under
        // an id every friend and Space member holds.
        let data = data.apply_filter(&AddrFilter::relay_only()).into_owned();
        if data.relay_urls().next().is_none() {
            return;
        }
        let info = EndpointInfo::from_parts(self.secret_key_id, data);
        self.latest.send_if_modified(|latest| {
            let changed = latest.as_ref() != Some(&info);
            if changed {
                *latest = Some(info);
            }
            changed
        });
    }

    fn resolve(
        &self,
        endpoint_id: EndpointId,
    ) -> Option<BoxStream<Result<AddressLookupItem, AddressLookupError>>> {
        let node = Arc::clone(&self.node);
        let local = self.secret_key_id;
        let found = self.found.clone();
        let lookup = async move {
            tokio::time::sleep(DHT_RESOLVE_DELAY).await;
            if found.recently(endpoint_id, Instant::now()) {
                return Err(AddressLookupError::from_err(
                    DHT_PROVENANCE,
                    FoundOnPkarr(endpoint_id),
                ));
            }
            let mut found_record = Ok(None);
            for _ in 0..DHT_RESOLVE_ATTEMPTS {
                found_record = node.get(&endpoint_id).await;
                if matches!(found_record, Ok(Some(_))) {
                    break;
                }
            }
            let packet = found_record
                .map_err(|error| AddressLookupError::from_err(DHT_PROVENANCE, error))?
                .ok_or_else(|| {
                    AddressLookupError::from_err(DHT_PROVENANCE, NoRecord(endpoint_id))
                })?;
            let info = EndpointInfo::from_pkarr_signed_packet(&packet)
                .map_err(|error| AddressLookupError::from_err(DHT_PROVENANCE, error))?;
            let item = AddressLookupItem::new(info, DHT_PROVENANCE, None);
            Ok(super::reachable_item(local, &item))
        };
        Some(Box::pin(n0_future::stream::once_future(lookup)))
    }
}

/// The DHT holds no record of the endpoint.
#[derive(Debug, thiserror::Error)]
#[error("the DHT holds no address record of {0}")]
struct NoRecord(EndpointId);

/// A pkarr relay returned a record of the endpoint lately, so the DHT was not asked.
#[derive(Debug, thiserror::Error)]
#[error("a pkarr relay returned a record of {0} lately")]
struct FoundOnPkarr(EndpointId);

/// Puts each latest record of `records` on the DHT until the lookup is dropped (see the
/// module doc).
async fn publish_latest(
    secret_key: SecretKey,
    node: Arc<DhtNode>,
    mut records: watch::Receiver<Option<EndpointInfo>>,
) {
    if records.wait_for(Option::is_some).await.is_err() {
        return;
    }
    let mut retry = FIRST_RETRY;
    loop {
        let Some(info) = records.borrow_and_update().clone() else {
            return;
        };
        let wait = match info.to_pkarr_signed_packet(&secret_key, DEFAULT_PKARR_TTL) {
            Ok(packet) => match node.put(&packet).await {
                Ok(()) => {
                    retry = FIRST_RETRY;
                    DHT_REPUBLISH_EVERY
                }
                Err(error) => {
                    tracing::debug!(%error, "dht: the address record was not put");
                    let wait = retry;
                    retry = retry.saturating_mul(2).min(MAX_RETRY);
                    wait
                }
            },
            Err(error) => {
                tracing::warn!(%error, "dht: the address record does not encode");
                DHT_REPUBLISH_EVERY
            }
        };
        tokio::select! {
            changed = records.changed() => if changed.is_err() { return },
            () = tokio::time::sleep(wait) => {}
        }
    }
}
