//! T49 approver timeout tests: every timeout sends close code 3.

use hub_core::limits::PAIRING_COMPARISON_TTL_MS;

use super::*;

#[tokio::test]
async fn approver_times_out_waiting_for_its_own_person() {
    let Approver {
        _directory,
        app: _approver_app,
        supervisor,
        _mailbox,
    } = Approver::start(0x28).await;
    let endpoint_id = IrohEndpointId::from_bytes(
        *supervisor
            .active_runtime()
            .unwrap()
            .endpoint()
            .id()
            .as_bytes(),
    );
    // The pending attempt's own router serves C1 and keeps the comparison open: no joiner
    // timer can end the session first, so the close code proves the approver sent it.
    let joiner = Joiner::start().await;
    joiner.pending.manual_comparison_for_test();
    let service = joiner.pending.comparison_service_for_test();
    assert!(
        service
            .authenticated_claim(joiner.session_id())
            .unwrap()
            .is_none()
    );
    let qr = joiner.qr();
    let approval = spawn_approval(supervisor, qr, NoAnswerGate);
    tokio::time::pause();
    tokio::time::advance(Duration::from_millis(PAIRING_COMPARISON_TTL_MS + 1)).await;
    let (result, supervisor) = approval.await.unwrap();
    assert!(comparison_timed_out(result.unwrap_err()));
    assert!(
        yield_until_peer_end(endpoint_id).await,
        "the approver timeout must send the comparison-ended close code"
    );
    supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn approver_times_out_waiting_for_the_joiner() {
    let Approver {
        _directory,
        app: _approver_app,
        supervisor,
        _mailbox,
    } = Approver::start(0x29).await;
    let endpoint_id = IrohEndpointId::from_bytes(
        *supervisor
            .active_runtime()
            .unwrap()
            .endpoint()
            .id()
            .as_bytes(),
    );
    let joiner = Joiner::start().await;
    joiner.pending.manual_comparison_for_test();
    let service = joiner.pending.comparison_service_for_test();
    let qr = joiner.qr();
    let (gate, answer) = ChannelGate::new();
    let approval = spawn_approval(supervisor, qr, gate.clone());
    let _ = gate.prompt().await;
    answer.send(PairingComparisonDecision::Match).unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    tokio::time::pause();
    // Step the clock in poll-sized slices so the live connection is exercised, not killed by
    // one 120 second jump into an idle timeout.
    for _ in 0..15 {
        if approval.is_finished() {
            break;
        }
        tokio::time::advance(Duration::from_secs(10)).await;
        for _ in 0..16 {
            tokio::task::yield_now().await;
        }
    }
    let (result, supervisor) = approval.await.unwrap();
    assert!(
        comparison_timed_out_of(&result),
        "the approver must time out: {result:?}"
    );
    assert!(
        yield_until_peer_end(endpoint_id).await,
        "the approver timeout must send the comparison-ended close code"
    );
    assert!(
        service
            .authenticated_claim(joiner.session_id())
            .unwrap()
            .is_none()
    );
    supervisor.shutdown().await.unwrap();
}
