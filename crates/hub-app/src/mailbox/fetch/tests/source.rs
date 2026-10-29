//! Local source failures retain their provenance and prevent the next network effect.

use super::*;
use hub_core::mailbox::ops::MailboxFrame;
use hub_net::protocols::mailbox::ClientError;
use hub_store::{StoreError, mailbox::MailboxError};
use std::sync::atomic::AtomicUsize;

struct CheckedStore {
    inner: Store,
    checks: AtomicUsize,
    exchanges: AtomicUsize,
    fail_at: usize,
    disk: bool,
}
impl FetchTransport for CheckedStore {
    type Reply = <Store as FetchTransport>::Reply;

    fn store_id(&self) -> hub_core::mailbox::ids::StoreId {
        self.inner.store_id()
    }

    async fn recheck(&self, lease: FetchLease) -> Result<(), FetchError> {
        assert!(lease.is_active());
        if self.checks.fetch_add(1, Ordering::SeqCst) == self.fail_at {
            return Err(if self.disk {
                MailboxError::Store(StoreError::DataDir(std::io::Error::other("disk")))
            } else {
                MailboxError::StateChanged
            }
            .into());
        }
        Ok(())
    }

    async fn exchange(
        &self,
        request: MailboxFrame,
        count: usize,
        wire_bytes: usize,
    ) -> Result<Self::Reply, ClientError> {
        self.exchanges.fetch_add(1, Ordering::SeqCst);
        self.inner.exchange(request, count, wire_bytes).await
    }
}

#[tokio::test]
async fn local_disk_or_source_change_is_never_a_remote_refusal() {
    for disk in [false, true] {
        // Before Pending, Get, and ACK: each scheduled effect rechecks its source.
        for fail_at in 0..3 {
            let store = CheckedStore {
                inner: Store::new(1, &[10], false),
                checks: AtomicUsize::new(0),
                exchanges: AtomicUsize::new(0),
                fail_at,
                disk,
            };
            let coordinator = coordinator();
            let mut receiver = Receiver::default();
            let result = coordinator
                .opportunity(
                    std::slice::from_ref(&store),
                    &mut receiver,
                    &mut Entropy(20),
                )
                .await;
            if disk {
                assert!(matches!(
                    result,
                    Err(FetchError::Repository(MailboxError::Store(
                        StoreError::DataDir(_)
                    )))
                ));
            } else {
                assert!(matches!(
                    result,
                    Err(FetchError::Repository(MailboxError::StateChanged))
                ));
            }
            assert_eq!(store.exchanges.load(Ordering::SeqCst), fail_at);
            assert_eq!(store.checks.load(Ordering::SeqCst), fail_at + 1);
            assert!(coordinator.begin().is_ok());
        }
    }
}
