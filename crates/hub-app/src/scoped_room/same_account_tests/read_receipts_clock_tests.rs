use super::*;

/// A8: a sibling whose clock was far ahead switches read receipts off; once its clock is set
/// right, the other device switches them back on, and every device of the account follows the
/// later choice instead of the one dated decades ahead.
#[tokio::test(start_paused = true)]
async fn a_siblings_choice_dated_far_ahead_does_not_lock_read_receipts() {
    let seed = fresh_seed();
    let a = Device::import("a8-receipts-a", &seed).await;
    let b = Device::import("a8-receipts-b", &seed).await;
    pair(&a, &b);
    let now = test_now_ms();
    let far = now + 75 * 365 * 24 * 60 * 60 * 1_000;
    b.app
        .account_checkpoints()
        .publish_read_receipts(&b.device, false, far)
        .expect("b switches receipts off on its clock far ahead");
    sync_account_core(&b, &a);
    assert_eq!(
        a.app.latest_read_receipts(a.account_id()).unwrap(),
        Some(false)
    );
    a.app
        .account_checkpoints()
        .publish_read_receipts(&a.device, true, now)
        .expect("a switches receipts back on");
    sync_account_core(&a, &b);
    for device in [&a, &b] {
        assert_eq!(
            device
                .app
                .latest_read_receipts(device.account_id())
                .unwrap(),
            Some(true),
            "the later choice wins on every device"
        );
    }
}
