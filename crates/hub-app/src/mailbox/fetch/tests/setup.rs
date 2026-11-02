//! Setup owns the same account lease, wire allowance and ten-second deadline as fetch.
use super::*;
use hub_core::{
    ids::AccountId,
    mailbox::{
        ids::{AllocationId, SlotId},
        requests::{Auth, AuthRole},
    },
    wire::Ed25519Signature,
};
use hub_net::protocols::mailbox::{MailboxSession, ReceiveBudget};
use hub_net::{IrohEndpointAddr, MemoryNetwork, ScopedDialer, ScopedListener};

#[tokio::test(start_paused = true)]
async fn queued_admission_is_fair_cancellable_and_keeps_the_attempt_deadline() {
    let coordinator = coordinator();
    let held = coordinator.begin().unwrap();
    let first_owner = coordinator.clone();
    let first = tokio::spawn(async move { first_owner.begin_wait().await });
    tokio::task::yield_now().await;
    let second_owner = coordinator.clone();
    let second = tokio::spawn(async move { second_owner.begin_wait().await });
    tokio::task::yield_now().await;
    tokio::time::advance(std::time::Duration::from_secs(7)).await;
    drop(held);
    let admitted = first.await.unwrap().unwrap();
    assert_eq!(
        admitted
            .deadline()
            .saturating_duration_since(tokio::time::Instant::now()),
        std::time::Duration::from_secs(3)
    );
    assert!(!second.is_finished());
    second.abort();
    assert!(matches!(second.await, Err(error) if error.is_cancelled()));
    assert!(matches!(coordinator.begin(), Err(FetchError::Busy)));
    drop(admitted);
    assert!(coordinator.begin().is_ok());
}

#[tokio::test(start_paused = true)]
async fn setup_deadline_is_not_restarted_when_ready_readers_enter_fetch() {
    let coordinator = coordinator();
    let opportunity = coordinator.begin().unwrap();
    assert!(matches!(coordinator.begin(), Err(FetchError::Busy)));
    tokio::time::advance(MAX_FETCH_TIME).await;
    let store = Store::new(1, &[10], false);
    let mut receiver = Receiver::default();
    let report = coordinator
        .opportunity_with(opportunity, &[store], &mut receiver, &mut Entropy(10))
        .await
        .unwrap();
    assert_eq!(report.stop, FetchStop::Deadline);
    assert_eq!(report.bodies, 0);
    assert!(receiver.received.is_empty());
    assert!(coordinator.begin().is_ok());
}

#[tokio::test(start_paused = true)]
async fn auth_after_setup_consumes_original_remaining_time_and_charges_failed_exchange() {
    let coordinator = coordinator();
    let mut opportunity = coordinator.begin().unwrap();
    let began = tokio::time::Instant::now();
    tokio::time::advance(std::time::Duration::from_secs(7)).await;
    let (session, _server) = stalled_session().await;
    let request = Auth {
        role: AuthRole::SLOT,
        allocation: AllocationId::from_bytes([1; 32]),
        slot: SlotId::from_bytes([2; 16]),
        activation: None,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    assert!(matches!(
        opportunity.authenticate(&session, [3; 16], &request).await,
        Err(FetchError::Deadline)
    ));
    assert_eq!(tokio::time::Instant::now() - began, MAX_FETCH_TIME);
    assert!(opportunity.charged_bytes() > hub_core::frame::FRAME_HEADER_LEN);
    let charged = opportunity.charged_bytes();
    let mut receiver = Receiver::default();
    let report = coordinator
        .opportunity_with(
            opportunity,
            &[Store::new(1, &[10], false)],
            &mut receiver,
            &mut Entropy(11),
        )
        .await
        .unwrap();
    assert_eq!(report.stop, FetchStop::Deadline);
    assert_eq!(report.charged_bytes, charged);
}

async fn stalled_session() -> (MailboxSession, std::sync::Arc<dyn hub_net::ScopedLink>) {
    let network = MemoryNetwork::with_stream_window(8192);
    let local = hub_crypto::IrohEndpointSecret::from_bytes([41; 32]).endpoint_id();
    let remote = hub_crypto::IrohEndpointSecret::from_bytes([42; 32]).endpoint_id();
    let listener = network.listen(remote, hub_core::ALPN_MAILBOX);
    let link = network
        .dialer(local)
        .dial(
            IrohEndpointAddr::new(hub_net::IrohEndpointId::from_bytes(remote.as_bytes()).unwrap()),
            hub_core::ALPN_MAILBOX,
        )
        .await
        .unwrap();
    let server = listener.accept().await.unwrap();
    let session =
        MailboxSession::from_link(local.into_bytes(), link, ReceiveBudget::default()).unwrap();
    (session, server)
}

#[tokio::test(start_paused = true)]
async fn description_cannot_restart_a_wake_or_escape_its_wire_allowance() {
    let coordinator = coordinator();
    let mut opportunity = coordinator.begin().unwrap();
    let began = tokio::time::Instant::now();
    tokio::time::advance(std::time::Duration::from_secs(7)).await;
    let (session, _server) = stalled_session().await;
    assert!(matches!(
        opportunity.describe(&session, [51; 16]).await,
        Err(FetchError::Deadline)
    ));
    assert_eq!(tokio::time::Instant::now() - began, MAX_FETCH_TIME);
    assert!(opportunity.charged_bytes() > hub_core::frame::FRAME_HEADER_LEN);
    assert!(matches!(coordinator.begin(), Err(FetchError::Busy)));
    drop(opportunity);
    assert!(coordinator.begin().is_ok());
}

#[tokio::test]
async fn a_setup_token_cannot_be_transferred_to_another_account_runtime() {
    let first = coordinator();
    let token = first.begin().unwrap();
    let second = FetchCoordinator::new(AccountId::from_bytes([2; 32]));
    let mut receiver = Receiver::default();
    assert!(matches!(
        second
            .opportunity_with(
                token,
                &[Store::new(1, &[10], false)],
                &mut receiver,
                &mut Entropy(12)
            )
            .await,
        Err(FetchError::Identity)
    ));
    assert!(first.begin().is_ok());
    assert!(receiver.received.is_empty());
}
