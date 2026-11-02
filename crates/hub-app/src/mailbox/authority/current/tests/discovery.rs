//! A consistent local bootstrap is not evidence of activated request admission.
use super::{
    scripted::{Fault, Host},
    *,
};

#[tokio::test]
async fn current_invite_waits_for_confirmed_policy_and_refreshes_after_activation() {
    let host = Host::new().await;
    let (_dir, app, node, root) = crate::service_test_support::fresh_account().await;
    host.configure(&app);
    host.lookup(node.endpoint());
    let now = hub_core::time::unix_now_ms_saturating();
    crate::mailbox::initial_setup::initialize(&app, &root, &node, now)
        .await
        .unwrap();
    let account = node.identity().account_id();
    let device = node.shared_signing_device();
    assert!(
        app.store()
            .mailbox()
            .current_control_image(account)
            .unwrap()
            .unwrap()
            .row()
            .discovery_ready
    );
    assert!(app.current_friend_invite(&device, "Owner").is_err());
    host.script.lock().unwrap().fault = Fault::BeforePolicy;
    let report = turn(&app, &node).await;
    assert_eq!(report.published, 1);
    assert!(
        !app.store()
            .mailbox()
            .discovery_publication_confirmed(account)
            .unwrap()
    );
    assert!(app.current_friend_invite(&device, "Owner").is_err());
    let mut events = app.subscribe_state_invalidations();
    host.script.lock().unwrap().fault = Fault::Pass;
    for _ in 0..8 {
        turn(&app, &node).await;
        if app.current_friend_invite(&device, "Owner").is_ok() {
            break;
        }
    }
    assert!(app.current_friend_invite(&device, "Owner").is_ok());
    assert!(
        events.try_recv().is_ok(),
        "confirmation must wake the existing invite refresh"
    );
    node.shutdown().await;
    host.shutdown().await;
}
