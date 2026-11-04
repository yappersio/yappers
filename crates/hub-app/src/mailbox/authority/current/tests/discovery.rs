//! A consistent local bootstrap is not evidence of activated request admission.
use super::{
    scripted::{Fault, Host},
    *,
};

#[tokio::test]
async fn current_invite_uses_live_card_until_policy_confirms_then_refreshes() {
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
    let direct = app
        .current_friend_invite(&device, "Owner")
        .unwrap()
        .discovery()
        .unwrap();
    assert!(direct.ext.direct_card.is_some());
    assert!(direct.ext.mailbox.is_none());
    let mut events = app.subscribe_state_invalidations();
    host.script.lock().unwrap().fault = Fault::Pass;
    for _ in 0..8 {
        turn(&app, &node).await;
        if app
            .store()
            .mailbox()
            .discovery_publication_confirmed(account)
            .unwrap()
        {
            break;
        }
    }
    assert!(
        app.current_friend_invite(&device, "Owner")
            .unwrap()
            .discovery()
            .unwrap()
            .ext
            .mailbox
            .is_some()
    );
    assert!(
        events.try_recv().is_ok(),
        "confirmation must wake the existing invite refresh"
    );
    while events.try_recv().is_ok() {}
    let revision = app.store().mailbox().own_control_revision(account).unwrap();
    turn(&app, &node).await;
    assert!(
        events.try_recv().is_err(),
        "a quiet turn must not refresh discovery again"
    );
    assert_eq!(
        app.store().mailbox().own_control_revision(account).unwrap(),
        revision
    );
    node.shutdown().await;
    host.shutdown().await;
}
