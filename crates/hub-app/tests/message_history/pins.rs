//! #142: shared direct-message pins through the current authoring and receive gates.
use super::*;

use hub_core::direct_message::{
    DIRECT_MESSAGE_PIN_CONTENT_TYPE, DirectMessageDelete, DirectMessagePin,
};

fn pin_local(
    fixture: &Fixture,
    target: DeliveryId,
    pinned: bool,
    now_ms: u64,
    entropy: u8,
) -> Result<bool, FriendPacketAuthoringError> {
    let account = fixture.local_account_id();
    let authority = fixture
        .app
        .current_manifest_authority(account)
        .expect("the local authority");
    fixture.app.friend_packet_authoring().pin_direct_message(
        &fixture.local.device,
        authority,
        fixture.peer_account_id(),
        target,
        pinned,
        now_ms,
        &mut PatternEntropy(entropy),
    )
}

fn pin_body(target: DeliveryId, pinned: bool) -> Vec<u8> {
    encode_canonical_body(&DirectMessagePin {
        version: WireVersion::new(),
        target,
        pinned,
        ext: Default::default(),
    })
    .unwrap()
}

async fn peer_pin(fixture: &Fixture, target: DeliveryId, pinned: bool, marker: u8, now_ms: u64) {
    fixture
        .receive_from(
            &fixture.peer,
            DIRECT_MESSAGE_PIN_CONTENT_TYPE,
            &pin_body(target, pinned),
            marker,
            now_ms,
        )
        .await;
}

fn outgoing_target(fixture: &Fixture) -> DeliveryId {
    conversation(fixture)
        .iter()
        .find(|message| message.direction == LocalMessageDirection::Outgoing)
        .expect("an outgoing message")
        .delivery_id
}

fn incoming_target(fixture: &Fixture) -> DeliveryId {
    conversation(fixture)
        .iter()
        .find(|message| message.direction == LocalMessageDirection::Incoming)
        .expect("an incoming message")
        .delivery_id
}

fn pinned_rows(fixture: &Fixture) -> Vec<(DeliveryId, u64, bool)> {
    fixture
        .app
        .message_history()
        .pinned_messages(
            &fixture.local.device,
            fixture.local_account_id(),
            fixture.peer_account_id(),
            None,
            50,
        )
        .unwrap()
        .0
        .into_iter()
        .map(|row| (row.message.delivery_id, row.pinned_at_ms, row.pinned_by_me))
        .collect()
}

#[tokio::test]
async fn either_side_pins_and_the_other_side_sees_it() {
    let fixture = Fixture::new().await;
    fixture.send_outgoing("outgoing", 2_000, 91);
    fixture.receive_incoming("incoming", 80, 2_100).await;
    let outgoing = outgoing_target(&fixture);
    let incoming = incoming_target(&fixture);
    assert!(pin_local(&fixture, outgoing, true, 3_000, 101).unwrap());
    peer_pin(&fixture, incoming, true, 110, 4_000).await;

    let messages = conversation(&fixture);
    assert!(messages.iter().all(|message| message.pinned));
    let pinned = pinned_rows(&fixture);
    assert_eq!(pinned.len(), 2);
    assert!(
        pinned
            .iter()
            .find(|(delivery_id, _, _)| *delivery_id == outgoing)
            .unwrap()
            .2
    );
    assert!(
        !pinned
            .iter()
            .find(|(delivery_id, _, _)| *delivery_id == incoming)
            .unwrap()
            .2
    );
}

#[tokio::test]
async fn either_side_unpins_the_other_s_pin() {
    let fixture = Fixture::new().await;
    fixture.send_outgoing("outgoing", 2_000, 91);
    fixture.receive_incoming("incoming", 80, 2_100).await;
    let outgoing = outgoing_target(&fixture);
    let incoming = incoming_target(&fixture);
    assert!(pin_local(&fixture, outgoing, true, 3_000, 101).unwrap());
    peer_pin(&fixture, incoming, true, 110, 4_000).await;

    assert!(pin_local(&fixture, incoming, false, 5_000, 102).unwrap());
    peer_pin(&fixture, outgoing, false, 111, 6_000).await;

    let messages = conversation(&fixture);
    assert!(messages.iter().all(|message| !message.pinned));
    assert!(pinned_rows(&fixture).is_empty());
    // An unpin is the register's value, kept for a late older pin.
    assert!(
        !fixture
            .app
            .store()
            .message_archive()
            .pin(
                fixture.local_account_id(),
                fixture.peer_account_id(),
                outgoing
            )
            .unwrap()
            .unwrap()
            .pinned
    );
}

#[tokio::test]
async fn a_new_action_is_stamped_after_the_row_it_replaces() {
    let fixture = Fixture::new().await;
    fixture.send_outgoing("outgoing", 2_000, 91);
    let target = outgoing_target(&fixture);
    assert!(pin_local(&fixture, target, true, 10_000, 101).unwrap());
    let before = pending_identity_set(&fixture.app);
    // The action is asked for with an earlier local time; the stored row's
    // changed time still wins.
    assert!(pin_local(&fixture, target, false, 5_000, 102).unwrap());
    let after = pending_identity_set(&fixture.app);
    let added: Vec<_> = after.difference(&before).collect();
    assert_eq!(added.len(), 1);
    let delivery = fixture
        .app
        .store()
        .outbox()
        .pending_due(u64::MAX, 100)
        .unwrap()
        .into_iter()
        .find(|delivery| *delivery.envelope.delivery_id.as_bytes() == added[0].0)
        .expect("the unpin packet");
    assert_eq!(delivery.envelope.created_at_ms, 10_001);
}

#[tokio::test]
async fn a_peer_s_pin_dated_ahead_is_clamped_to_the_allowed_skew() {
    let fixture = Fixture::new().await;
    fixture.receive_incoming("incoming", 80, 2_000).await;
    let target = incoming_target(&fixture);
    let sent_at = hub_core::time::unix_now_ms_saturating()
        + hub_core::limits::ALLOWED_CLOCK_SKEW_MS
        + 3_600_000;
    peer_pin(&fixture, target, true, 110, sent_at).await;
    let pin = fixture
        .app
        .store()
        .message_archive()
        .pin(
            fixture.local_account_id(),
            fixture.peer_account_id(),
            target,
        )
        .unwrap()
        .expect("the pin is stored with the clamped time");
    assert!(pin.pinned);
    assert!(pin.changed_at_ms < sent_at);
}

#[tokio::test]
async fn a_pin_that_arrives_before_its_message_shows_once_the_message_does() {
    let fixture = Fixture::new().await;
    let target = hub_store::dm_id_fixtures::bound_id(fixture.peer_account_id(), 120);
    peer_pin(&fixture, target, true, 110, 2_000).await;
    // R9 keeps early records outside the live register. An older unpin
    // cannot displace the waiting pin, even before the message arrives.
    let register = || {
        fixture
            .app
            .store()
            .message_archive()
            .pin(
                fixture.local_account_id(),
                fixture.peer_account_id(),
                target,
            )
            .unwrap()
    };
    assert!(register().is_none());
    peer_pin(&fixture, target, false, 111, 1_999).await;
    assert!(register().is_none());
    assert!(pinned_rows(&fixture).is_empty(), "the reader skips it");

    fixture.receive_incoming("late", 120, 2_500).await;
    let promoted = register().expect("the waiting pin was promoted");
    assert!(promoted.pinned);
    assert_eq!(promoted.changed_at_ms, 2_000);
    let message = conversation(&fixture)
        .into_iter()
        .find(|message| message.delivery_id == target)
        .expect("the message arrived after its pin");
    assert!(message.pinned);
    assert_eq!(
        pinned_rows(&fixture),
        vec![(target, 2_000, false)],
        "the waiting pin shows once its message does"
    );
}

#[tokio::test]
async fn a_pin_from_a_blocked_peer_is_dropped() {
    let fixture = Fixture::new().await;
    fixture.receive_incoming("incoming", 80, 2_000).await;
    let target = incoming_target(&fixture);
    fixture
        .app
        .friend_private_decisions()
        .block(&fixture.local.device, fixture.peer_account_id(), 2_500)
        .expect("block the peer");
    // A blocked peer is not an accepted contact, so the packet is refused
    // before its content is read; either way no pin may be stored.
    assert!(
        fixture
            .try_receive_from(
                &fixture.peer,
                DIRECT_MESSAGE_PIN_CONTENT_TYPE,
                &pin_body(target, true),
                110,
                3_000,
            )
            .await
            .is_err()
    );
    assert!(
        fixture
            .app
            .store()
            .message_archive()
            .pin(
                fixture.local_account_id(),
                fixture.peer_account_id(),
                target
            )
            .unwrap()
            .is_none()
    );
}
#[tokio::test]
async fn a_pin_of_a_deleted_or_foreign_message_is_refused() {
    let fixture = Fixture::new().await;
    fixture.receive_incoming("incoming", 80, 2_000).await;
    let target = incoming_target(&fixture);
    let other_peer = AccountId::from_bytes([99; 32]);
    let authority = fixture
        .app
        .current_manifest_authority(fixture.local_account_id())
        .unwrap();
    assert!(matches!(
        fixture.app.friend_packet_authoring().pin_direct_message(
            &fixture.local.device,
            authority,
            other_peer,
            target,
            true,
            3_000,
            &mut PatternEntropy(102),
        ),
        Err(FriendPacketAuthoringError::PinTargetUnavailable)
    ));
    fixture
        .receive_from(
            &fixture.peer,
            hub_core::direct_message::DIRECT_MESSAGE_DELETE_CONTENT_TYPE,
            &encode_canonical_body(&DirectMessageDelete {
                version: WireVersion::new(),
                target,
                ext: Default::default(),
            })
            .unwrap(),
            112,
            4_000,
        )
        .await;
    assert!(matches!(
        pin_local(&fixture, target, true, 5_000, 103),
        Err(FriendPacketAuthoringError::PinTargetUnavailable)
    ));
}

#[tokio::test]
async fn pinning_what_is_already_pinned_sends_nothing() {
    let fixture = Fixture::new().await;
    fixture.send_outgoing("outgoing", 2_000, 91);
    let target = outgoing_target(&fixture);
    assert!(pin_local(&fixture, target, true, 3_000, 101).unwrap());
    let before = pending_identity_set(&fixture.app);
    assert!(!pin_local(&fixture, target, true, 4_000, 102).unwrap());
    assert_eq!(pending_identity_set(&fixture.app), before);
}
