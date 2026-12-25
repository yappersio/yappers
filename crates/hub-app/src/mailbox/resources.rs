//! Shared per-account admission and transport survive pairing-to-runtime ownership changes.
//! These are ephemeral resources, never a stored or signed account body.
use super::fetch::{FetchCoordinator, FetchError};
use hub_core::ids::AccountId;
use hub_net::protocols::mailbox::MailboxClient;
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};
use tokio::sync::Semaphore;

const MAX_ACCOUNT_RESOURCES: usize = 4;
pub(crate) const SETUP_JOBS: usize = 2;
/// An authenticated source and its complete local ledger select one ephemeral continuation.
pub(crate) struct GrantReplay {
    pub(crate) scope: ([u8; 32], [u8; 16], u64),
    pub(crate) after: Option<Vec<u8>>,
    /// The store kept its own newer decision for a contact or wake grant of this ledger, so
    /// this replay cannot make both sets equal.
    pub(crate) differs: bool,
}
/// A foreground setup turn preserves time for each remaining approved store.
/// The account's original deadline is never extended or restarted.
pub(crate) fn store_turn_deadline(
    deadline: tokio::time::Instant,
    remaining: usize,
) -> Result<tokio::time::Instant, FetchError> {
    let now = tokio::time::Instant::now();
    let count = u32::try_from(remaining).map_err(|_| FetchError::Identity)?;
    let allowance = deadline
        .saturating_duration_since(now)
        .checked_div(count)
        .ok_or(FetchError::Deadline)?;
    if allowance.is_zero() {
        return Err(FetchError::Deadline);
    }
    Ok((now + allowance).min(deadline))
}
/// Shared account-wide setup/fetch lanes and existing pooled client.
pub(crate) struct AccountResources {
    /// Real lifecycle recovery re-arms setup without treating retry wakes as recovery.
    pub(crate) setup_recovery: std::sync::atomic::AtomicU64,
    /// Installed paired slots need one successful setup per process, not per retry wake.
    pub(crate) paired_slots_ready: AtomicBool,
    /// Lifecycle edges reach the same coalescing account receive actor.
    pub(crate) fetch_wake: Mutex<Option<crate::mailbox_poll_runtime::MailboxPollHandle>>,
    /// Receive and send workers advance the same finite retention cursors.
    pub(crate) maintenance: Mutex<super::maintenance::Maintenance>,
    /// Every account trigger admits through this same single-flight owner.
    pub(crate) fetch: FetchCoordinator,
    /// Existing protocol client; no endpoint or listener is constructed.
    pub(crate) client: MailboxClient,
    /// Recovery Auth cannot share a TLS reader identity with device-slot Auth.
    /// Both role pools still share this account's opportunity and setup limits.
    pub(crate) recovery_client: MailboxClient,
    /// Blocking setup jobs retain one of two account-wide permits.
    pub(crate) setup: Arc<Semaphore>,
    /// At most the two selected publication sources; a changed owner fingerprint resumes them.
    pub(crate) publication_stops: Mutex<
        BTreeMap<
            hub_core::mailbox::ids::StoreId,
            ([u8; 32], super::authority::current::PublicationStop),
        >,
    >,
    /// At most the three current/retained owned stores; restart safely replays from the start.
    pub(crate) grant_replays: Mutex<BTreeMap<hub_core::mailbox::ids::StoreId, GrantReplay>>,
    /// Disposable fair scan position for explicit foreground live-control work.
    pub(crate) live_after: Mutex<Option<hub_core::ids::RelationshipEventId>>,
    /// Offline and live controls alternate first use of the same original foreground allowance.
    pub(crate) next_control: AtomicUsize,
    /// Semantic requests retain fair continuation while a full pending window defers admission.
    pub(crate) semantic_after: Mutex<Option<[u8; 50]>>,
    /// Fair bounded continuation through pending ticket controls.
    pub(crate) control_send_after: Mutex<Option<hub_store::mailbox::MailboxScanCursor>>,
    /// Existing coalesced receipt selector shares the same account and send lane.
    pub(crate) receipts: Mutex<super::receipts::ReceiptCoordinator>,
    /// The account's failing contact copies and the wait before each one's next attempt.
    pub(crate) send_backoff: super::send::attempt::backoff::SendBackoff,
    /// Whether the last send pass found due work, so the routes are told only of a change.
    pub(crate) sends_due: AtomicBool,
    next_stores: AtomicUsize,
}
impl AccountResources {
    /// Rotates at most two bounded owned sources across opportunities.
    /// The account resource outlives endpoint and receiver ownership changes.
    pub(crate) fn fetch_stores(
        &self,
        stores: &[hub_core::mailbox::ids::StoreId],
    ) -> Result<Vec<hub_core::mailbox::ids::StoreId>, FetchError> {
        if stores.len() > hub_core::mailbox::sync_types::MAX_OWNED_STORES {
            return Err(FetchError::Identity);
        }
        if stores.len() <= 2 {
            return Ok(stores.to_vec());
        }
        let first = self.next_stores.fetch_add(1, Ordering::Relaxed) % stores.len();
        (0..2)
            .map(|offset| {
                stores
                    .get((first + offset) % stores.len())
                    .copied()
                    .ok_or(FetchError::Identity)
            })
            .collect()
    }
}
/// Bounded application-owned registry, including a pending pairing's account.
#[derive(Default)]
pub(crate) struct AccountResourceRegistry {
    rows: Mutex<BTreeMap<AccountId, Arc<AccountResources>>>,
    store: Weak<hub_store::Store>,
}
impl AccountResourceRegistry {
    pub(crate) fn new(store: &Arc<hub_store::Store>) -> Self {
        Self {
            rows: Mutex::default(),
            store: Arc::downgrade(store),
        }
    }

    /// Releases pooled mailbox links before their existing endpoint is shut down.
    pub(crate) fn close_from(&self, local: hub_net::IrohEndpointId) {
        let rows = match self.rows.lock() {
            Ok(rows) => rows,
            Err(error) => error.into_inner(),
        };
        for resources in rows.values() {
            resources.client.close_from(local);
            resources.recovery_client.close_from(local);
        }
    }
    /// Captures one account's stable resources without starting network work.
    pub(crate) fn get(&self, account: AccountId) -> Result<Arc<AccountResources>, FetchError> {
        if account.as_bytes() == &[0; 32] {
            return Err(FetchError::Identity);
        }
        let mut rows = self.rows.lock().map_err(|_| FetchError::Poisoned)?;
        if let Some(resources) = rows.get(&account) {
            return Ok(Arc::clone(resources));
        }
        if rows.len() == MAX_ACCOUNT_RESOURCES {
            let current = self
                .store
                .upgrade()
                .map(|store| store.local_identity())
                .transpose()
                .map_err(hub_store::mailbox::MailboxError::from)?
                .flatten()
                .map(|identity| identity.account_id());
            rows.retain(|account, resources| {
                Some(*account) == current
                    || Arc::strong_count(resources) > 1
                    || resources.fetch.begin().is_err()
            });
            if rows.len() == MAX_ACCOUNT_RESOURCES {
                return Err(FetchError::Busy);
            }
        }
        let resources = Arc::new(AccountResources {
            paired_slots_ready: AtomicBool::new(false),
            setup_recovery: std::sync::atomic::AtomicU64::new(0),
            fetch_wake: Mutex::new(None),
            maintenance: Mutex::default(),
            fetch: FetchCoordinator::new(account),
            client: MailboxClient::new(),
            recovery_client: MailboxClient::new(),
            setup: Arc::new(Semaphore::new(SETUP_JOBS)),
            publication_stops: Mutex::new(BTreeMap::new()),
            grant_replays: Mutex::new(BTreeMap::new()),
            live_after: Mutex::new(None),
            next_control: AtomicUsize::new(0),
            semantic_after: Mutex::new(None),
            control_send_after: Mutex::new(None),
            receipts: Mutex::new(super::receipts::ReceiptCoordinator::new(account)),
            send_backoff: Default::default(),
            sends_due: AtomicBool::new(false),
            next_stores: AtomicUsize::new(0),
        });
        rows.insert(account, Arc::clone(&resources));
        Ok(resources)
    }
}
#[cfg(test)]
mod tests {
    //! Pairing and finalized owners cannot create overlapping account opportunities.
    #![allow(clippy::unwrap_used)]
    use super::*;
    #[test]
    fn the_current_identity_keeps_its_idle_wake_owner_when_other_accounts_are_reclaimed() {
        let f = hub_store::mailbox::test_support::Fixture::new();
        let current = f.local.account();
        let app = crate::HubApp::from_shared_store(Arc::new(f.store));
        let resources = app.mailbox_resources.get(current).unwrap();
        let weak = Arc::downgrade(&resources);
        drop(resources);
        for marker in 1..12 {
            drop(
                app.mailbox_resources
                    .get(AccountId::from_bytes([marker; 32]))
                    .unwrap(),
            );
        }
        assert!(Arc::ptr_eq(
            &weak.upgrade().unwrap(),
            &app.mailbox_resources.get(current).unwrap()
        ));
    }
    #[test]
    fn inactive_accounts_are_reclaimed_but_an_admitted_job_keeps_its_resources() {
        let registry = AccountResourceRegistry::default();
        let first = AccountId::from_bytes([1; 32]);
        let resource = registry.get(first).unwrap();
        let lease = resource.fetch.begin().unwrap();
        let weak = Arc::downgrade(&resource);
        drop(resource);
        for marker in 2..12 {
            drop(registry.get(AccountId::from_bytes([marker; 32])).unwrap());
        }
        assert!(Arc::ptr_eq(
            &weak.upgrade().unwrap(),
            &registry.get(first).unwrap()
        ));
        drop(lease);
        for marker in 12..20 {
            drop(registry.get(AccountId::from_bytes([marker; 32])).unwrap());
        }
        assert!(weak.upgrade().is_none());
    }
    #[test]
    fn retained_source_rotation_is_shared_across_receiver_owners_and_visits_all_pairs() {
        use hub_core::mailbox::ids::StoreId;
        let registry = AccountResourceRegistry::default();
        let account = AccountId::from_bytes([1; 32]);
        let stores = [
            StoreId::from_bytes([1; 16]),
            StoreId::from_bytes([2; 16]),
            StoreId::from_bytes([3; 16]),
        ];
        let first = registry.get(account).unwrap();
        let second = registry.get(account).unwrap();
        assert_eq!(
            first.fetch_stores(&stores).unwrap(),
            vec![stores[0], stores[1]]
        );
        assert_eq!(
            second.fetch_stores(&stores).unwrap(),
            vec![stores[1], stores[2]]
        );
        assert_eq!(
            first.fetch_stores(&stores).unwrap(),
            vec![stores[2], stores[0]]
        );
        assert_eq!(first.fetch_stores(&stores[..2]).unwrap(), stores[..2]);
    }
    #[test]
    fn all_owners_share_one_account_lease_and_other_accounts_stay_independent() {
        let registry = AccountResourceRegistry::default();
        let account = AccountId::from_bytes([1; 32]);
        let pairing = registry.get(account).unwrap();
        let normal = registry.get(account).unwrap();
        assert!(Arc::ptr_eq(&pairing, &normal));
        let lease = pairing.fetch.begin().unwrap();
        assert!(matches!(normal.fetch.begin(), Err(FetchError::Busy)));
        assert!(
            registry
                .get(AccountId::from_bytes([2; 32]))
                .unwrap()
                .fetch
                .begin()
                .is_ok()
        );
        drop(lease);
        assert!(normal.fetch.begin().is_ok());
    }
    #[test]
    fn registry_is_bounded_without_eviction_of_an_active_account() {
        let registry = AccountResourceRegistry::default();
        let active = (1..=MAX_ACCOUNT_RESOURCES as u8)
            .map(|id| registry.get(AccountId::from_bytes([id; 32])).unwrap())
            .collect::<Vec<_>>();
        let lease = active.first().unwrap().fetch.begin().unwrap();
        assert!(matches!(
            registry.get(AccountId::from_bytes([99; 32])),
            Err(FetchError::Busy)
        ));
        assert!(matches!(
            registry
                .get(AccountId::from_bytes([1; 32]))
                .unwrap()
                .fetch
                .begin(),
            Err(FetchError::Busy)
        ));
        drop(lease);
    }
    #[tokio::test(start_paused = true)]
    async fn a_silent_first_store_leaves_a_second_turn_under_the_same_account_deadline() {
        let registry = AccountResourceRegistry::default();
        let resources = registry.get(AccountId::from_bytes([1; 32])).unwrap();
        let opportunity = resources.fetch.begin().unwrap();
        let deadline = opportunity.deadline();
        let first = store_turn_deadline(deadline, 2).unwrap();
        assert!(
            tokio::time::timeout_at(first, std::future::pending::<()>())
                .await
                .is_err()
        );
        assert!(tokio::time::Instant::now() < deadline);
        let second = store_turn_deadline(deadline, 1).unwrap();
        assert_eq!(second, deadline);
        tokio::time::timeout_at(second, async {}).await.unwrap();
        assert!(matches!(resources.fetch.begin(), Err(FetchError::Busy)));
        tokio::time::advance(deadline.saturating_duration_since(tokio::time::Instant::now())).await;
        assert!(matches!(
            store_turn_deadline(deadline, 1),
            Err(FetchError::Deadline)
        ));
    }
}
