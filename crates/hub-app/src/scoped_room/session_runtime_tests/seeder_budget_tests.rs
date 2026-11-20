//! Multi-account Seeder (design `multiacct-seeder.md` section 3): a seeder's Space sessions
//! within the budget every seeder shares.

use super::*;
use crate::SeederBudget;

fn allowed() -> tokio::sync::watch::Receiver<crate::ContentResourceSignals> {
    tokio::sync::watch::channel(crate::ContentResourceSignals {
        network: crate::ContentResourceCondition::Allowed,
        battery: crate::ContentResourceCondition::Allowed,
    })
    .1
}

/// Owner decision 2026-11-20: a seeder dials out only in the Spaces its owner mirrors, two
/// sessions each, and in no other.
#[test]
fn a_seeder_dials_out_only_in_mirrored_spaces() {
    assert_eq!(
        session_runtime::seeder_outbound_target(true),
        crate::scoped_room::viewing::OFF_SCREEN_OUTBOUND_TARGET
    );
    assert_eq!(session_runtime::seeder_outbound_target(false), 0);
}

/// The app of no seeder takes no permit; a seeder's sessions take the shared ones until none is
/// left, and get one back as a session ends.
#[test]
fn a_seeder_takes_shared_session_permits() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    assert!(matches!(
        app.scoped_room_runtime.seeder_session_permit(),
        Ok(None)
    ));
    let budget = Arc::new(SeederBudget::with_limits(
        allowed(),
        1,
        1,
        1,
        Box::new(|| false),
    ));
    app.scoped_room_runtime
        .use_seeder_budget(Arc::clone(&budget));
    let held = app
        .scoped_room_runtime
        .seeder_session_permit()
        .expect("a first permit")
        .expect("a seeder takes one");
    assert!(app.scoped_room_runtime.seeder_session_permit().is_err());
    drop(held);
    assert!(matches!(
        app.scoped_room_runtime.seeder_session_permit(),
        Ok(Some(_))
    ));
}

/// Past the shared permits a seeder refuses an inbound member (the typed `BUSY` close on its
/// sync stream); once a permit is free again, the same member connects.
#[tokio::test(start_paused = true)]
async fn a_seeder_past_its_permits_refuses_a_member_until_one_is_free() {
    let base = test_now_ms();
    let owner = TestAccount::create("seeder-budget-owner").await;
    let member = TestAccount::create("seeder-budget-member").await;
    let (room_id, _) = join_space(&owner, &member, base);
    let budget = Arc::new(SeederBudget::with_limits(
        allowed(),
        1,
        1,
        1,
        Box::new(|| false),
    ));
    owner
        .app
        .scoped_room_runtime
        .use_seeder_budget(Arc::clone(&budget));
    let taken = budget.session_permit().expect("the only permit");

    let network = MemoryNetwork::new();
    let runtime = start_inbound_runtime(&owner, &network);
    settle().await;
    let link = dial_streamless(&network, &owner, member.endpoint_id()).await;
    let now_ms = test_now_ms();
    let session = scoped_session_initiate(
        &member.app,
        Arc::clone(&link),
        room_id,
        &member.device,
        now_ms,
    )
    .await
    .expect("the handshake completes before the refusal");
    let _refused = establish_and_join_scoped_session(
        Arc::clone(&member.app),
        link,
        session,
        Arc::clone(&member.device),
        None,
        now_ms,
    )
    .await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(
        !runtime
            .connected_peers(room_id)
            .await
            .contains(&member.account_id()),
        "a member past the seeder budget holds no session"
    );
    assert!(
        budget.session_permit().is_none(),
        "the refusal took no permit"
    );

    drop(taken);
    let _session = tokio::time::timeout(
        Duration::from_secs(30),
        establish_inbound_member(&owner, &member, &network, &runtime, room_id),
    )
    .await
    .expect("with a permit free the member connects");
    assert!(
        budget.session_permit().is_none(),
        "the live session holds the permit"
    );
    runtime.shutdown().await.unwrap();
}
