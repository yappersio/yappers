//! A cancelled request sender cannot release admission held by its durable reply write.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]
use super::*;
use crate::mailbox::{
    fetch::{FetchCoordinator, FetchError},
    requests::{
        author::tests::{fixture, input},
        author_request,
    },
};
use hub_store::mailbox::test_support::{Entropy, Fixture, owner_service};

struct Committed {
    observed: Arc<tokio::sync::Notify>,
}
impl RequestTransport for Committed {
    fn store(&self) -> StoreId {
        Fixture::stores()[0]
    }
    async fn put(&self, _: [u8; 16], _: &RequestPut) -> Result<PutReply, ClientError> {
        self.observed.notify_one();
        Ok(PutReply {
            state: PutState::COMMITTED,
            ext: Default::default(),
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reply_commit_keeps_the_account_lease_after_sender_cancellation() {
    let f = fixture();
    let account = f.local.account();
    let authored = author_request(
        &f.store,
        &f.local.device,
        input(&f),
        |_| Some(owner_service().public_key()),
        &mut Entropy(238),
    )
    .unwrap();
    let request_id = authored.intent.request_id;
    let store = Arc::new(f.store);
    let coordinator = FetchCoordinator::new(account);
    let opportunity = coordinator.begin().unwrap();
    // MVCC reads still proceed, but the sender's final durable result writer
    // queues behind this real transaction rather than a fake store callback.
    let write = hub_store::mailbox::test_support::hold_test_writer(&store).unwrap();
    let observed = Arc::new(tokio::sync::Notify::new());
    let signal = Arc::clone(&observed);
    let db = Arc::clone(&store);
    let task = tokio::spawn(async move {
        RequestSendCoordinator::default()
            .opportunity_admitted(
                db,
                request_id,
                &Committed { observed: signal },
                1100,
                &mut Entropy(239),
                &opportunity,
            )
            .await
    });
    observed.notified().await;
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert!(matches!(coordinator.begin(), Err(FetchError::Busy)));
    drop(write);
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if let Ok(opportunity) = coordinator.begin() {
                drop(opportunity);
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let retained = store
        .mailbox()
        .request_intent(account, request_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        retained.destinations.as_slice()[0].decode().unwrap().state,
        RequestDeliveryState::COMMITTED
    );
}
