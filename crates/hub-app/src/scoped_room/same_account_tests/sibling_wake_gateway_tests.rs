//! Actual signed account state, admission, deadline, local mailbox and HTTP gateway.
use super::*;
use crate::paired_account_test_support as paired;
use crate::service_test_support::CurrentService;
use hub_core::{
    bounded::BoundedVec,
    codec::{decode_canonical_body, encode_canonical_body},
    push::{PushWakeBatchResponse, PushWakeClass, PushWakeResult, SignedPushWakeBatch},
    wire::WireVersion,
};
use hub_crypto::push::{PushGatewaySecret, verify_push_wake_batch};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

async fn gateway() -> (
    String,
    Arc<PushGatewaySecret>,
    tokio::sync::mpsc::UnboundedReceiver<PushWakeClass>,
    Arc<tokio::sync::Notify>,
    tokio::task::JoinHandle<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let key = Arc::new(PushGatewaySecret::generate(&mut OsEntropy).unwrap());
    let (send, receive) = tokio::sync::mpsc::unbounded_channel();
    let secret = key.clone();
    let introduced = Arc::new(tokio::sync::Notify::new());
    let ready = Arc::clone(&introduced);
    let task = tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let send = send.clone();
            let secret = secret.clone();
            let ready = Arc::clone(&ready);
            tokio::spawn(async move {
                let mut bytes = Vec::new();
                let mut buffer = [0; 4096];
                let (start, length, introduction) = loop {
                    let n = stream.read(&mut buffer).await.unwrap();
                    assert_ne!(n, 0);
                    bytes.extend_from_slice(&buffer[..n]);
                    assert!(bytes.len() < 100_000);
                    if let Some(start) = bytes.windows(4).position(|p| p == b"\r\n\r\n") {
                        let headers = String::from_utf8(bytes[..start].to_vec()).unwrap();
                        let path = headers.split_whitespace().nth(1).unwrap();
                        assert!(matches!(path, "/v1/introduce" | "/v1/wake"));
                        let length = headers
                            .lines()
                            .find_map(|line| {
                                line.to_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|n| n.trim().parse::<usize>().unwrap())
                            })
                            .unwrap();
                        break (start + 4, length, path == "/v1/introduce");
                    }
                };
                while bytes.len() < start + length {
                    let n = stream.read(&mut buffer).await.unwrap();
                    assert_ne!(n, 0);
                    bytes.extend_from_slice(&buffer[..n]);
                }
                let body = &bytes[start..start + length];
                if introduction {
                    hub_crypto::push::verify_push_introduction(body).unwrap();
                    stream
                        .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                        .await
                        .unwrap();
                    ready.notify_one();
                    return;
                }
                let signed: SignedPushWakeBatch = decode_canonical_body(body).unwrap();
                let batch = verify_push_wake_batch(&signed).unwrap();
                let mut results = Vec::new();
                for wake in batch.wakes.into_inner() {
                    let token = hub_crypto::push::open_push_registration(
                        &secret,
                        batch.mailbox_endpoint_id,
                        &wake.registration,
                    )
                    .unwrap();
                    assert_eq!(token.token.as_slice(), b"phone-only");
                    send.send(wake.class).unwrap();
                    results.push(PushWakeResult::SENT);
                }
                let body = encode_canonical_body(&PushWakeBatchResponse {
                    version: WireVersion::new(),
                    results: BoundedVec::new(results).unwrap(),
                    ext: Default::default(),
                })
                .unwrap();
                stream
                    .write_all(
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
                stream.write_all(&body).await.unwrap();
            });
        }
    });
    (url, key, receive, introduced, task)
}

#[tokio::test]
async fn the_gateway_verifies_the_mailbox_introduction_before_any_wakes() {
    let (url, _key, mut wakes, introduced, task) = gateway().await;
    let mailbox = CurrentService::new(Some(url)).await;
    tokio::time::timeout(std::time::Duration::from_secs(15), introduced.notified())
        .await
        .expect("the gateway accepted a signed introduction");
    assert!(matches!(
        wakes.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
    mailbox.shutdown().await;
    task.abort();
}

#[tokio::test]
async fn sibling_wake_real_deadline_gateway_read_and_live_cancellation() {
    init_test_logging();
    let seed = fresh_seed();
    let pc = Device::open("wake-pc-net", Some(&seed)).await;
    let (url, key, mut wakes, _, gateway_task) = gateway().await;
    let mailbox = CurrentService::new(Some(url)).await;
    let password = VaultPassword::new(&pc.password);
    let node = pc
        .app
        .unlock_local_device_password(&password, test_now_ms())
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    {
        let root = pc
            .app
            .store()
            .vault()
            .unlock_root_password(
                hub_store::VaultKey::new(pc.account_id(), VaultRecordKind::Root),
                &password,
                test_now_ms(),
            )
            .unwrap();
        mailbox.bootstrap(&pc.app, &node, &root).await;
    }
    pc.app.mailbox_resources.close_from(node.endpoint().id());
    node.shutdown().await;
    let (directory, app, device) = paired::join(&pc.app, &password).await;
    let phone = Device {
        _dir: directory,
        identity: app.store().local_identity().unwrap().unwrap(),
        app,
        device,
        password: pc.password.clone(),
    };
    let sender = Device::create("wake-sender-net").await;
    let at = test_now_ms();
    pc.app
        .profile_authoring()
        .set(
            &pc.device,
            crate::ProfileUpdate {
                display_name: hub_core::domain::ProfileDisplayName::new("Wake Reader".into())
                    .unwrap(),
                about: None,
                status: None,
                avatar: crate::ProfileAvatarUpdate::Keep,
                banner: crate::ProfileBannerUpdate::Keep,
                automated: None,
            },
            at,
        )
        .unwrap();
    let (room, channel, _) = room_with_members(&pc, &[&sender], at);
    pc.app
        .set_sibling_wake_interests(pc.account_id(), true, vec![], vec![])
        .unwrap();
    phone
        .app
        .set_sibling_wake_interests(phone.account_id(), true, vec![], vec![])
        .unwrap();
    phone
        .app
        .account_checkpoints()
        .publish_sibling_wake_state(
            &phone.device,
            &phone.app.sibling_wake.local(phone.account_id()).unwrap(),
            at + 200,
        )
        .unwrap();
    sync_account_core(&phone, &pc);
    pc.app
        .unlock_app_password(VaultPassword::new(&pc.password), test_now_ms())
        .await
        .unwrap();
    let phone_net =
        crate::AccountNetworkSupervisor::start(phone.app.clone(), EndpointMode::LocalOnly)
            .await
            .unwrap();
    let phone_push = phone_net.push_network().unwrap();
    mailbox.lookup(&phone_push.endpoint);
    crate::local_hub_card::publish_for_test(&phone.app, &phone_net).await;
    let descriptor = hub_net::push::PushGatewayDescriptor {
        key_id: hub_crypto::push::push_gateway_key_id(key.public_key()),
        public_key: key.public_key(),
    };
    let resources = phone.app.mailbox_resources.get(phone.account_id()).unwrap();
    let held = resources.fetch.begin_wait().await.unwrap();
    let push_network = phone_net.push_network().unwrap();
    let gateways = [descriptor];
    let mut registering = Box::pin(push_network.register_with_gateways(
        Some(hub_core::push::PushRegistrationPlain {
            version: WireVersion::new(),
            platform: hub_core::push::PushPlatform::FCM,
            environment: hub_core::push::PushEnvironment::PRODUCTION,
            token: hub_core::bounded::BoundedBytes::new(b"phone-only".to_vec()).unwrap(),
            voip_token: None,
            created_at_ms: test_now_ms(),
            ext: Default::default(),
        }),
        test_now_ms(),
        &gateways,
    ));
    let early = tokio::select! {
        _ = registering.as_mut() => true,
        _ = tokio::time::sleep(Duration::from_millis(50)) => false,
    };
    assert!(
        !early,
        "registration must wait for the occupied account lane"
    );
    drop(held);
    let registration = registering.await.unwrap();
    assert!(
        registration.is_some(),
        "the actual service must retain the phone registration"
    );
    phone_net.shutdown().await.unwrap();
    let pc_net = crate::AccountNetworkSupervisor::start(pc.app.clone(), EndpointMode::LocalOnly)
        .await
        .unwrap();
    mailbox.lookup(&pc_net.push_network().unwrap().endpoint);
    let state = pc
        .app
        .store()
        .mailbox()
        .current_sync_state(pc.account_id())
        .unwrap()
        .unwrap();
    assert!(
        state.rosters.as_slice().iter().any(|exact| {
            exact.decode().unwrap().slots.as_slice().iter().any(|slot| {
                slot.decode().unwrap().activation_rule.is_some_and(|rule| {
                    let rule = rule.decode().unwrap();
                    rule.device == phone.device_id() && rule.generation == phone.device.generation()
                })
            })
        }),
        "the paired phone must have its exact approved wake slot mapping"
    );
    assert!(
        pc.app
            .store()
            .mailbox()
            .control_authority_snapshot(
                pc.account_id(),
                pc.account_id(),
                phone.device_id(),
                phone.device.generation(),
            )
            .unwrap()
            .unwrap()
            .active()
    );
    // Real pairing records a successful sibling contact. Let its normal 30-second
    // suppression expire before measuring a new message's independent wake deadline.
    tokio::time::sleep(Duration::from_secs(31)).await;
    // Own message and a plain message in a mentions-only channel do not wake.
    send(&pc, room, channel, "question", test_now_ms());
    import_room(&pc, &sender, room, channel);
    let own = pc
        .app
        .scoped_rooms()
        .messages(
            &pc.device,
            room,
            channel,
            ScopedMessagePageRequest {
                before: None,
                limit: 10,
            },
        )
        .unwrap()
        .messages[0]
        .create_operation_id;
    send(&sender, room, channel, "ordinary", test_now_ms());
    import_room(&sender, &pc, room, channel);
    assert!(
        tokio::time::timeout(Duration::from_secs(11), wakes.recv())
            .await
            .is_err()
    );
    let reply = sender
        .app
        .scoped_rooms()
        .send_reply(&sender.device, room, channel, "answer", own, test_now_ms())
        .unwrap();
    let start = tokio::time::Instant::now();
    import_room(&sender, &pc, room, channel);
    assert!(
        tokio::time::timeout(Duration::from_secs(8), wakes.recv())
            .await
            .is_err()
    );
    // Account delay precedes the service's three-second coalescing and dispatch turn.
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), wakes.recv())
            .await
            .unwrap(),
        Some(PushWakeClass::MESSAGE)
    );
    assert!(start.elapsed() >= Duration::from_secs(10));
    // Re-importing the same signed create is not another arrival.
    import_room(&sender, &pc, room, channel);
    assert!(
        tokio::time::timeout(Duration::from_secs(6), wakes.recv())
            .await
            .is_err()
    );
    // A read on a sibling syncs to the PC and cancels an unread wake there.
    register(&phone, &sender, room);
    import_room(&pc, &phone, room, channel);
    let read_reply = sender
        .app
        .scoped_rooms()
        .send_reply(
            &sender.device,
            room,
            channel,
            "read elsewhere",
            own,
            test_now_ms(),
        )
        .unwrap();
    import_room(&sender, &pc, room, channel);
    import_room(&sender, &phone, room, channel);
    phone
        .app
        .scoped_rooms()
        .mark_channel_read(room, channel, read_reply.operation_id)
        .unwrap();
    assert!(
        !phone
            .app
            .account_checkpoints()
            .publish_sibling_wake_reads(&phone.device, test_now_ms())
            .unwrap()
    );
    sync_account_core(&phone, &pc);
    assert!(
        tokio::time::timeout(Duration::from_secs(11), wakes.recv())
            .await
            .is_err()
    );
    // A local read also suppresses; the old receipt must not suppress a newer message.
    let local = sender
        .app
        .scoped_rooms()
        .send_reply(
            &sender.device,
            room,
            channel,
            "read here",
            own,
            test_now_ms(),
        )
        .unwrap();
    import_room(&sender, &pc, room, channel);
    pc.app
        .scoped_rooms()
        .mark_channel_read(room, channel, local.operation_id)
        .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_secs(11), wakes.recv())
            .await
            .is_err()
    );
    assert_ne!(reply.operation_id, local.operation_id);

    // The offline device's All setting, not the PC's Mentions setting, admits this burst.
    phone
        .app
        .set_sibling_wake_interests(
            phone.account_id(),
            true,
            vec![hub_core::sibling_wake::WakeChannel {
                room,
                channel,
                all: true,
            }],
            vec![],
        )
        .unwrap();
    phone
        .app
        .account_checkpoints()
        .publish_sibling_wake_state(
            &phone.device,
            &phone.app.sibling_wake.local(phone.account_id()).unwrap(),
            test_now_ms(),
        )
        .unwrap();
    sync_account_core(&phone, &pc);
    // Authored at the permitted pace; delivered together as one arrival burst.
    let burst_at = test_now_ms();
    for n in 0..20 {
        send(
            &sender,
            room,
            channel,
            &format!("ordinary burst {n}"),
            burst_at + n * 1_000,
        );
    }
    import_room(&sender, &pc, room, channel);
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(25), wakes.recv())
            .await
            .unwrap(),
        Some(PushWakeClass::MESSAGE)
    );
    assert!(
        tokio::time::timeout(Duration::from_secs(11), wakes.recv())
            .await
            .is_err()
    );
    phone
        .app
        .set_sibling_wake_interests(phone.account_id(), true, vec![], vec![])
        .unwrap();
    phone
        .app
        .account_checkpoints()
        .publish_sibling_wake_state(
            &phone.device,
            &phone.app.sibling_wake.local(phone.account_id()).unwrap(),
            test_now_ms(),
        )
        .unwrap();
    sync_account_core(&phone, &pc);
    let mention_at = test_now_ms();
    for n in 0..20 {
        send(
            &sender,
            room,
            channel,
            &format!("@Wake Reader mention {n}"),
            mention_at + n * 1_000,
        );
    }
    import_room(&sender, &pc, room, channel);
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(25), wakes.recv())
            .await
            .unwrap(),
        Some(PushWakeClass::MESSAGE)
    );
    assert!(
        tokio::time::timeout(Duration::from_secs(11), wakes.recv())
            .await
            .is_err()
    );
    phone
        .app
        .set_sibling_wake_interests(phone.account_id(), true, vec![], vec![room])
        .unwrap();
    phone
        .app
        .account_checkpoints()
        .publish_sibling_wake_state(
            &phone.device,
            &phone.app.sibling_wake.local(phone.account_id()).unwrap(),
            test_now_ms(),
        )
        .unwrap();
    sync_account_core(&phone, &pc);
    send(
        &sender,
        room,
        channel,
        "@Wake Reader target muted",
        test_now_ms(),
    );
    import_room(&sender, &pc, room, channel);
    assert!(
        tokio::time::timeout(Duration::from_secs(11), wakes.recv())
            .await
            .is_err()
    );
    phone
        .app
        .set_sibling_wake_interests(phone.account_id(), true, vec![], vec![])
        .unwrap();
    phone
        .app
        .account_checkpoints()
        .publish_sibling_wake_state(
            &phone.device,
            &phone.app.sibling_wake.local(phone.account_id()).unwrap(),
            test_now_ms(),
        )
        .unwrap();
    sync_account_core(&phone, &pc);
    pc.app
        .update_scoped_session_priorities(crate::ScopedSessionPriorityUpdate::Snapshot {
            choices: vec![],
            muted_spaces: vec![room],
            muted_channels: vec![],
        })
        .unwrap();
    send(
        &sender,
        room,
        channel,
        "@Wake Reader only PC muted",
        test_now_ms(),
    );
    import_room(&sender, &pc, room, channel);
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(25), wakes.recv())
            .await
            .unwrap(),
        Some(PushWakeClass::MESSAGE),
        "use the phone's policy"
    );
    // The same contact observation the authenticated catalog ingress publishes: it arrives
    // inside the delay, and holds the next candidate back while it is under 30 s old.
    send(
        &sender,
        room,
        channel,
        "@Wake Reader before active",
        test_now_ms(),
    );
    import_room(&sender, &pc, room, channel);
    tokio::time::sleep(Duration::from_secs(4)).await;
    pc.app.note_sibling_contact(
        pc.account_id(),
        (pc.device_id(), pc.device.generation()),
        (phone.device_id(), phone.device.generation()),
    );
    send(
        &sender,
        room,
        channel,
        "@Wake Reader already active",
        test_now_ms(),
    );
    import_room(&sender, &pc, room, channel);
    assert!(
        tokio::time::timeout(Duration::from_secs(11), wakes.recv())
            .await
            .is_err()
    );
    let mut account_sync = pc.app.subscribe_account_sync_wakes();
    let wake_started = tokio::time::Instant::now();
    pc_net
        .push_network()
        .unwrap()
        .handle_push_wake(PushWakeClass::CALL, Duration::from_secs(1))
        .await;
    assert!(
        wake_started.elapsed() < Duration::from_secs(3),
        "a call waits for its ring within its budget, never for a Space window"
    );
    assert!(
        !account_sync.has_changed().unwrap(),
        "calls keep their existing mailbox-only wake path"
    );
    let wake_started = tokio::time::Instant::now();
    pc_net
        .push_network()
        .unwrap()
        .handle_push_wake(PushWakeClass::MESSAGE, Duration::from_secs(20))
        .await;
    assert!(
        wake_started.elapsed() >= Duration::from_millis(50),
        "Space sync retains a native wake window"
    );
    assert!(
        wake_started.elapsed()
            < crate::push_registration::transport::MESSAGE_WAKE_CAP + Duration::from_secs(2),
        "a message wake never holds the native thread past its cap"
    );
    assert!(
        account_sync.has_changed().unwrap(),
        "MESSAGE nudges bounded account sync for unknown Spaces"
    );
    account_sync.borrow_and_update();
    pc_net
        .push_network()
        .unwrap()
        .handle_push_wake(PushWakeClass::MESSAGE, Duration::from_millis(1))
        .await;
    assert!(
        !account_sync.has_changed().unwrap(),
        "weak hints retain the existing one-minute spacing"
    );
    pc_net.shutdown().await.unwrap();
    mailbox.shutdown().await;
    gateway_task.abort();
}

#[tokio::test]
async fn sibling_wakes_the_original_phone_without_an_activation_rule() {
    let (url, key, mut wakes, _, gateway_task) = gateway().await;
    let mailbox = CurrentService::new(Some(url)).await;
    let (_phone_dir, phone, phone_node) = mailbox.account().await;
    let (_desktop_dir, desktop, _keys) = paired::join(
        &phone,
        &VaultPassword::new(crate::service_test_support::ACCOUNT_PASSWORD),
    )
    .await;
    let desktop_node = desktop
        .unlock_local_device_platform_user()
        .await
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    mailbox.configure(&desktop);
    mailbox.lookup(desktop_node.endpoint());
    let account = phone_node.identity().account_id();
    for row in phone
        .store()
        .mailbox()
        .approved_slot_proposals(account)
        .unwrap()
    {
        for exact in row.proposals.as_slice() {
            desktop
                .store()
                .mailbox()
                .record_enrollment_proposal(account, exact.decode().unwrap())
                .unwrap();
        }
    }
    let phone_push = crate::push_registration::PushNetwork {
        app: phone.clone(),
        endpoint: phone_node.endpoint().clone(),
        device: phone_node.shared_signing_device(),
        account_id: account,
        poll: None,
    };
    let descriptor = hub_net::push::PushGatewayDescriptor {
        key_id: hub_crypto::push::push_gateway_key_id(key.public_key()),
        public_key: key.public_key(),
    };
    assert!(
        phone_push
            .register_with_gateways(
                Some(hub_core::push::PushRegistrationPlain {
                    version: WireVersion::new(),
                    platform: hub_core::push::PushPlatform::FCM,
                    environment: hub_core::push::PushEnvironment::PRODUCTION,
                    token: hub_core::bounded::BoundedBytes::new(b"phone-only".to_vec()).unwrap(),
                    voip_token: None,
                    created_at_ms: test_now_ms(),
                    ext: Default::default(),
                }),
                test_now_ms(),
                &[descriptor]
            )
            .await
            .unwrap()
            .is_some()
    );
    let desktop_push = crate::push_registration::PushNetwork {
        app: desktop.clone(),
        endpoint: desktop_node.endpoint().clone(),
        device: desktop_node.shared_signing_device(),
        account_id: account,
        poll: None,
    };
    desktop_push
        .wake_sibling((
            phone_node.identity().device_id(),
            phone_node.identity().device_generation(),
        ))
        .await
        .unwrap();
    // The event follows the gateway call; wait on it, with a guard far above any
    // load delay so a lost wake fails the test instead of hanging the suite.
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(60), wakes.recv())
            .await
            .expect("the sibling wake reaches the gateway"),
        Some(PushWakeClass::MESSAGE)
    );
    phone
        .mailbox_resources
        .close_from(phone_node.endpoint().id());
    desktop
        .mailbox_resources
        .close_from(desktop_node.endpoint().id());
    phone_node.shutdown().await;
    desktop_node.shutdown().await;
    mailbox.shutdown().await;
    gateway_task.abort();
}
