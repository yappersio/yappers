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
/// One authenticated allocation's fair share across all of its connections, so
/// a self-created account cannot fill the shared allowance from several sources.
pub(super) const ACCOUNT_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
/// MB-6: a reply of at most this many bytes (Pending, an ack, an error) is small and is
/// prepared from a reserve large replies never take.
pub(super) const SMALL_RESPONSE_BYTES: usize = 64 * 1024;
/// MB-6: what unread large replies (Gets) may never hold of [`RESPONSE_BYTES`].
pub(super) const SMALL_RESPONSE_RESERVE_BYTES: usize = 4 * 1024 * 1024;
/// MB-6: what one source's large replies may hold, so holding the large lane with unread
/// replies takes eight places rather than four.
pub(super) const SOURCE_LARGE_RESPONSE_BYTES: usize =
    (RESPONSE_BYTES - SMALL_RESPONSE_RESERVE_BYTES) / 8;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Source {
    Direct(IpAddr),
    Endpoint([u8; 32]),
}
#[derive(Default)]
struct Counts {
    total: usize,
    /// Large replies' bytes, which never take the small reserve (MB-6).
    large: usize,
    sources: BTreeMap<Source, usize>,
    large_sources: BTreeMap<Source, usize>,
    accounts: BTreeMap<[u8; 32], usize>,
}
/// Shared global, transport-source and authenticated-allocation byte counters.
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
    pub(super) fn reserve(
        &self,
        bytes: usize,
        account: Option<[u8; 32]>,
    ) -> Result<ResponsePermit, ClientError> {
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
        let large = bytes > SMALL_RESPONSE_BYTES;
        let (large_total, large_source) = if large {
            (
                counts
                    .large
                    .checked_add(bytes)
                    .ok_or(ClientError::Capacity)?,
                counts
                    .large_sources
                    .get(&self.source)
                    .copied()
                    .unwrap_or(0)
                    .checked_add(bytes)
                    .ok_or(ClientError::Capacity)?,
            )
        } else {
            (counts.large, 0)
        };
        let scoped = match account {
            Some(account) => counts
                .accounts
                .get(&account)
                .copied()
                .unwrap_or(0)
                .checked_add(bytes)
                .ok_or(ClientError::Capacity)?,
            None => 0,
        };
        if total > RESPONSE_BYTES
            || source > SOURCE_RESPONSE_BYTES
            || (large
                && (large_total > RESPONSE_BYTES - SMALL_RESPONSE_RESERVE_BYTES
                    || large_source > SOURCE_LARGE_RESPONSE_BYTES))
            || account.is_some_and(|_| scoped > ACCOUNT_RESPONSE_BYTES)
        {
            return Err(ClientError::Capacity);
        }
        counts.total = total;
        counts.sources.insert(self.source, source);
        if large {
            counts.large = large_total;
            counts.large_sources.insert(self.source, large_source);
        }
        if let Some(account) = account {
            counts.accounts.insert(account, scoped);
        }
        Ok(ResponsePermit {
            budget: self.budget.clone(),
            source: self.source,
            account,
            bytes,
            large,
            _local: local,
        })
    }
}
/// Drops as soon as complete bytes and FIN have been handed to the transport.
pub(super) struct ResponsePermit {
    budget: ResponseBudget,
    source: Source,
    account: Option<[u8; 32]>,
    bytes: usize,
    large: bool,
    _local: OwnedSemaphorePermit,
}
impl Drop for ResponsePermit {
    fn drop(&mut self) {
        if let Ok(mut counts) = self.budget.0.lock() {
            counts.total = counts.total.saturating_sub(self.bytes);
            if self.large {
                counts.large = counts.large.saturating_sub(self.bytes);
                if let Some(source) = counts.large_sources.get_mut(&self.source) {
                    *source = source.saturating_sub(self.bytes);
                    if *source == 0 {
                        counts.large_sources.remove(&self.source);
                    }
                }
            }
            if let Some(source) = counts.sources.get_mut(&self.source) {
                *source = source.saturating_sub(self.bytes);
                if *source == 0 {
                    counts.sources.remove(&self.source);
                }
            }
            if let Some(account) = self.account
                && let Some(scoped) = counts.accounts.get_mut(&account)
            {
                *scoped = scoped.saturating_sub(self.bytes);
                if *scoped == 0 {
                    counts.accounts.remove(&account);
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
        // Small replies: a connection's own cap, then one source's, then the global.
        let small = SMALL_RESPONSE_BYTES;
        let first = make(Source::Endpoint([1; 32]));
        let held = (0..CONNECTION_RESPONSE_BYTES / small)
            .map(|_| first.reserve(small, None).unwrap())
            .collect::<Vec<_>>();
        assert!(first.reserve(1, None).is_err());
        let mut source = vec![held];
        for _ in 0..3 {
            let connection = make(first.source);
            source.push(
                (0..CONNECTION_RESPONSE_BYTES / small)
                    .map(|_| connection.reserve(small, None).unwrap())
                    .collect(),
            );
        }
        assert!(make(first.source).reserve(1, None).is_err());
        let mut total = Vec::new();
        for endpoint in 2..5 {
            for _ in 0..4 {
                let connection = make(Source::Endpoint([endpoint; 32]));
                total.push(
                    (0..CONNECTION_RESPONSE_BYTES / small)
                        .map(|_| connection.reserve(small, None).unwrap())
                        .collect::<Vec<_>>(),
                );
            }
        }
        assert_eq!(budget.available_bytes(), 0);
        assert!(make(Source::Endpoint([5; 32])).reserve(1, None).is_err());
        drop(source);
        drop(total);
        assert_eq!(budget.available_bytes(), RESPONSE_BYTES);
        let counts = budget.0.lock().unwrap();
        assert!(counts.sources.is_empty());
        assert!(counts.large_sources.is_empty());
        assert!(counts.accounts.is_empty());
    }
    /// MB-6: unread large replies (Gets) hold at most their lane and, per source, a share
    /// of it; small replies (the owner's Pending, acks, errors) are still prepared.
    #[test]
    fn unread_large_replies_never_refuse_a_small_reply() {
        let budget = ResponseBudget::default();
        let make = |source| ConnectionBudget {
            budget: budget.clone(),
            source,
            local: Arc::new(Semaphore::new(CONNECTION_RESPONSE_BYTES)),
        };
        let reply = 1024 * 1024 + 16 * 1024;
        let mut held = Vec::new();
        for endpoint in 1..=32_u8 {
            for _ in 0..3 {
                if let Ok(permit) =
                    make(Source::Endpoint([endpoint; 32])).reserve(reply, Some([endpoint; 32]))
                {
                    held.push(permit);
                }
            }
        }
        assert!(
            RESPONSE_BYTES - budget.available_bytes()
                <= RESPONSE_BYTES - SMALL_RESPONSE_RESERVE_BYTES
        );
        assert!(
            make(Source::Endpoint([1; 32]))
                .reserve(reply, Some([200; 32]))
                .is_err(),
            "one source holds at most its large share"
        );
        let owner = make(Source::Endpoint([100; 32]))
            .reserve(4 * 1024, Some([100; 32]))
            .expect("the owner's small reply is prepared");
        drop((held, owner));
        assert_eq!(budget.available_bytes(), RESPONSE_BYTES);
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
            .map(|c| {
                (0..CONNECTION_RESPONSE_BYTES / SMALL_RESPONSE_BYTES)
                    .map(|_| c.reserve(SMALL_RESPONSE_BYTES, None).unwrap())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        assert!(connections.last().unwrap().reserve(1, None).is_err());
        drop(held);
        assert!(connections.last().unwrap().reserve(1, None).is_ok());
    }
    #[test]
    fn one_account_across_sources_keeps_its_fair_share() {
        let budget = ResponseBudget::default();
        let account = [7; 32];
        let make = |source| ConnectionBudget {
            budget: budget.clone(),
            source,
            local: Arc::new(Semaphore::new(CONNECTION_RESPONSE_BYTES)),
        };
        let mut held = Vec::new();
        for endpoint in 1..=4 {
            held.push(
                make(Source::Endpoint([endpoint; 32]))
                    .reserve(CONNECTION_RESPONSE_BYTES / 2, Some(account))
                    .unwrap(),
            );
        }
        assert!(matches!(
            make(Source::Endpoint([9; 32])).reserve(1, Some(account)),
            Err(ClientError::Capacity)
        ));
        assert_eq!(
            budget.available_bytes(),
            RESPONSE_BYTES - ACCOUNT_RESPONSE_BYTES
        );
        let healthy = make(Source::Endpoint([10; 32]))
            .reserve(1024 * 1024, Some([8; 32]))
            .unwrap();
        drop(healthy);
        drop(held);
        let counts = budget.0.lock().unwrap();
        assert!(counts.accounts.is_empty());
        assert!(counts.sources.is_empty());
    }
}
