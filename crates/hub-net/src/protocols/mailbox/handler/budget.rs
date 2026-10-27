//! Exact unsent response accounting, independent of operation concurrency.

use super::{ClientError, SessionBinding};
use std::{
    collections::BTreeMap,
    net::IpAddr,
    sync::{Arc, Mutex},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

// abuse-and-capacity.md bounds resident transport buffers separately from work.
pub(super) const RESPONSE_BYTES: usize = 32 * 1024 * 1024;
const CONNECTION_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const SOURCE_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Source {
    Direct(IpAddr),
    Endpoint([u8; 32]),
}
#[derive(Default)]
struct Counts {
    total: usize,
    sources: BTreeMap<Source, usize>,
}
/// Shared global and authenticated-transport-source byte counters.
#[derive(Clone, Default)]
pub(super) struct ResponseBudget(Arc<Mutex<Counts>>);
impl ResponseBudget {
    pub(super) fn connection(&self, binding: &SessionBinding) -> ConnectionBudget {
        ConnectionBudget {
            budget: self.clone(),
            source: binding
                .source_ip()
                .map_or(Source::Endpoint(*binding.remote_endpoint()), Source::Direct),
            local: Arc::new(Semaphore::new(CONNECTION_RESPONSE_BYTES)),
        }
    }
    #[cfg(test)]
    pub(super) fn available_bytes(&self) -> usize {
        self.0
            .lock()
            .map_or(0, |counts| RESPONSE_BYTES - counts.total)
    }
}
/// One connection can retain at most two MiB of complete encoded responses.
#[derive(Clone)]
pub(super) struct ConnectionBudget {
    budget: ResponseBudget,
    source: Source,
    local: Arc<Semaphore>,
}
impl ConnectionBudget {
    pub(super) fn reserve(&self, bytes: usize) -> Result<ResponsePermit, ClientError> {
        let amount = u32::try_from(bytes).map_err(|_| ClientError::Capacity)?;
        let local = Arc::clone(&self.local)
            .try_acquire_many_owned(amount)
            .map_err(|_| ClientError::Capacity)?;
        let mut counts = self.budget.0.lock().map_err(|_| ClientError::Capacity)?;
        let total = counts
            .total
            .checked_add(bytes)
            .ok_or(ClientError::Capacity)?;
        let source = counts
            .sources
            .get(&self.source)
            .copied()
            .unwrap_or(0)
            .checked_add(bytes)
            .ok_or(ClientError::Capacity)?;
        if total > RESPONSE_BYTES || source > SOURCE_RESPONSE_BYTES {
            return Err(ClientError::Capacity);
        }
        counts.total = total;
        counts.sources.insert(self.source, source);
        Ok(ResponsePermit {
            budget: self.budget.clone(),
            source: self.source,
            bytes,
            _local: local,
        })
    }
}
/// Drops as soon as complete bytes and FIN have been handed to the transport.
pub(super) struct ResponsePermit {
    budget: ResponseBudget,
    source: Source,
    bytes: usize,
    _local: OwnedSemaphorePermit,
}
impl Drop for ResponsePermit {
    fn drop(&mut self) {
        if let Ok(mut counts) = self.budget.0.lock() {
            counts.total = counts.total.saturating_sub(self.bytes);
            if let Some(source) = counts.sources.get_mut(&self.source) {
                *source = source.saturating_sub(self.bytes);
                if *source == 0 {
                    counts.sources.remove(&self.source);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    #[test]
    fn exact_response_bytes_enforce_connection_source_and_global_caps() {
        let budget = ResponseBudget::default();
        let make = |source| ConnectionBudget {
            budget: budget.clone(),
            source,
            local: Arc::new(Semaphore::new(CONNECTION_RESPONSE_BYTES)),
        };
        let first = make(Source::Endpoint([1; 32]));
        let held = first.reserve(CONNECTION_RESPONSE_BYTES).unwrap();
        assert!(first.reserve(1).is_err());
        assert_eq!(
            budget.available_bytes(),
            RESPONSE_BYTES - CONNECTION_RESPONSE_BYTES
        );
        let mut source = vec![held];
        for _ in 0..3 {
            source.push(
                make(first.source)
                    .reserve(CONNECTION_RESPONSE_BYTES)
                    .unwrap(),
            );
        }
        assert!(make(first.source).reserve(1).is_err());
        let mut total = Vec::new();
        for endpoint in 2..5 {
            for _ in 0..4 {
                total.push(
                    make(Source::Endpoint([endpoint; 32]))
                        .reserve(CONNECTION_RESPONSE_BYTES)
                        .unwrap(),
                );
            }
        }
        assert_eq!(budget.available_bytes(), 0);
        assert!(make(Source::Endpoint([5; 32])).reserve(1).is_err());
        drop(source);
        drop(total);
        assert_eq!(budget.available_bytes(), RESPONSE_BYTES);
        assert!(budget.0.lock().unwrap().sources.is_empty());
    }
    #[test]
    fn direct_source_is_shared_across_distinct_endpoint_connections() {
        let budget = ResponseBudget::default();
        let source = Source::Direct(std::net::Ipv4Addr::LOCALHOST.into());
        let connections = (0..5)
            .map(|_| ConnectionBudget {
                budget: budget.clone(),
                source,
                local: Arc::new(Semaphore::new(CONNECTION_RESPONSE_BYTES)),
            })
            .collect::<Vec<_>>();
        let held = connections
            .iter()
            .take(4)
            .map(|c| c.reserve(CONNECTION_RESPONSE_BYTES).unwrap())
            .collect::<Vec<_>>();
        assert!(connections.last().unwrap().reserve(1).is_err());
        drop(held);
        assert!(connections.last().unwrap().reserve(1).is_ok());
    }
}
