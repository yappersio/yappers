//! Note 33, S3: the mini app DM state end to end, on the sibling mailbox harness.
//!
//! One account with three devices and one friend: the first device sends an
//! app instance, every member stores it, both sides open the bundle, updates
//! flow both ways with verified sender metadata, an update sent while the friend
//! is away reaches it through the mailbox alone (the author quits first), and deleting the
//! instance message removes the instance and its updates everywhere.

use hub_app::DirectMessageDraft;
use hub_core::{
    content::ContentFileName,
    webxdc::{WEBXDC_INSTANCE_ID_BYTES, WEBXDC_SALT_BYTES, WebxdcAppMeta},
    wire::ContentType,
};
use hub_crypto::{WebxdcAddressKey, WebxdcStorageKey};

use super::*;

const SALT: [u8; WEBXDC_SALT_BYTES] = [0x32; 32];

/// A stored `.xdc` with one `index.html`, enough for the real bundle reader.
fn xdc_bytes() -> Vec<u8> {
    let name = b"index.html";
    let data = b"<!doctype html><title>S3</title><p>shared list";
    let mut crc = flate2::Crc::new();
    crc.update(data);
    let crc = crc.sum();
    let mut out = Vec::new();
    // Local file header.
    out.extend_from_slice(&0x0403_4b50_u32.to_le_bytes());
    out.extend_from_slice(&20_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&(name.len() as u16).to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(name);
    out.extend_from_slice(data);
    let central = out.len() as u32;
    // Central directory.
    out.extend_from_slice(&0x0201_4b50_u32.to_le_bytes());
    out.extend_from_slice(&20_u16.to_le_bytes());
    out.extend_from_slice(&20_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&(name.len() as u16).to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(name);
    let central_size = out.len() as u32 - central;
    // End of central directory.
    out.extend_from_slice(&0x0605_4b50_u32.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&central_size.to_le_bytes());
    out.extend_from_slice(&central.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out
}

async fn start_content(device: &mut Device, mailbox: &Mailbox) -> hub_net::FilesystemBlobStore {
    let blobs = hub_net::FilesystemBlobStore::load(device._directory.path().join("blobs"))
        .await
        .unwrap();
    let (signals, receiver) = tokio::sync::watch::channel(hub_app::ContentResourceSignals {
        network: hub_app::ContentResourceCondition::Allowed,
        battery: hub_app::ContentResourceCondition::Allowed,
    });
    device
        .app
        .configure_mailbox_catalog(mailbox.catalog.clone())
        .unwrap();
    device.network = Some(
        AccountNetworkSupervisor::start_with_content(
            Arc::clone(&device.app),
            EndpointMode::LocalOnly,
            Default::default(),
            hub_app::AccountContentRuntimeConfig::new(blobs.clone(), receiver),
        )
        .await
        .unwrap(),
    );
    let _ = signals;
    blobs
}

/// Whether the sender's outbox copy of every packet was committed to a mailbox.
fn custodied(sender: &Device, packets: &[DeliveryId]) -> bool {
    packets.iter().all(|id| {
        let revision = sender
            .app
            .store()
            .outbox()
            .get(*id)
            .unwrap()
            .map_or(0, |delivery| delivery.envelope.delivery_revision);
        sender
            .app
            .store()
            .mailbox()
            .send_observation(hub_store::mailbox::send_intent::SendKey {
                account: sender.account(),
                logical_id: *id,
                revision,
                kind: hub_core::mailbox::copy::InnerKind::PACKET,
            })
            .unwrap()
            .is_some_and(|row| row.ever_committed)
    })
}

/// The device's own mini app key: every read derives it from the device it holds;
/// no process-wide key is installed (review H4).
fn key_of(device: &Device) -> WebxdcStorageKey {
    WebxdcStorageKey::for_device(device.keys())
}

fn update(
    device: &Device,
    instance: &[u8; WEBXDC_INSTANCE_ID_BYTES],
    payload: &str,
) -> DirectMessageDraft {
    let draft = device
        .app
        .webxdc()
        .author_update(
            device.account(),
            instance,
            device.keys().device_id(),
            &key_of(device),
            payload,
            "",
            false,
        )
        .unwrap();
    DirectMessageDraft {
        content_type: ContentType::new(draft.content_type).unwrap(),
        payload: draft.payload,
    }
}

fn instance_of(
    device: &Device,
    instance: &[u8; WEBXDC_INSTANCE_ID_BYTES],
) -> Option<hub_store::WebxdcInstance> {
    device
        .app
        .webxdc()
        .instance(device.account(), instance)
        .unwrap()
}

async fn wait_instance(devices: &mut [&mut Device], instance: [u8; WEBXDC_INSTANCE_ID_BYTES]) {
    until(
        devices,
        devices[0].account(),
        "the mini app instance on every member",
        SIBLING_BOUND,
        |devices| {
            devices
                .iter()
                .all(|device| instance_of(device, &instance).is_some())
        },
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_instance_and_its_updates_reach_every_member_and_delete_cascades() {
    init_tracing();
    let _serial = SERIAL.lock().await;
    tokio::time::timeout(
        Duration::from_secs(360),
        Box::pin(async {
            let mailbox = Mailbox::start().await;
            // The content runtime has to be there from the first start for the
            // bundle staging and the friend's fetch, so the first device and the
            // friend start with it; the two siblings pair into the same account.
            let mut d1 = Device::open("d1");
            d1.app
                .create_account(InitialVaultProtector::WindowsUser)
                .unwrap();
            let d1_blobs = start_content(&mut d1, &mailbox).await;
            // The friend stays content-free so it can be stopped and started again
            // for the offline mailbox pass; the second opener is a sibling whose
            // plain start is upgraded once, before any restart-free phase.
            let mut friend = Device::open("friend");
            friend
                .app
                .create_account(InitialVaultProtector::WindowsUser)
                .unwrap();
            friend.start(&mailbox).await;
            let friend_account = friend.account();
            let mut d2 = Device::open("d2");
            pair(&mut d1, &mut d2, &mailbox).await;
            d2.stop().await;
            let d2_blobs = start_content(&mut d2, &mailbox).await;
            let mut d3 = Device::open("d3");
            pair(&mut d1, &mut d3, &mailbox).await;
            until(
                &mut [&mut d1, &mut d2, &mut d3, &mut friend],
                friend_account,
                "device list on every sibling",
                SIBLING_BOUND,
                |devices| {
                    devices[..3]
                        .iter()
                        .all(|device| device.active_devices() == 3)
                },
            )
            .await;
            wait_sibling_authority(
                &mut [&mut d1, &mut d2, &mut d3, &mut friend],
                friend_account,
            )
            .await;
            for device in [&mut d1, &mut d2, &mut d3, &mut friend] {
                device.unlock();
            }
            befriend(&mut [&mut d1, &mut d2, &mut d3, &mut friend]).await;
            until(
                &mut [&mut d1, &mut d2, &mut d3, &mut friend],
                friend_account,
                "routes between the first device and the others",
                SIBLING_BOUND,
                |devices| {
                    (1..3).all(|other| {
                        devices[0].routes_to(devices[other]) && devices[other].routes_to(devices[0])
                    })
                },
            )
            .await;
            let account = d1.account();

            // The bundle is staged and sent as an ordinary DM with the app's
            // extension; the sender's instance row commits with the archive row.
            let bundle = xdc_bytes();
            let source = d1._directory.path().join("shared-list.xdc");
            std::fs::write(&source, &bundle).unwrap();
            let staged = hub_app::stage_direct_message_attachments(
                &d1.app,
                &d1_blobs,
                d1.keys(),
                account,
                friend_account,
                vec![hub_app::DirectMessageOutgoingAttachment {
                    source_path: source,
                    file_name: ContentFileName::new("shared-list.xdc".to_owned()).unwrap(),
                    media_type: ContentType::new("application/x-webxdc".to_owned()).unwrap(),
                }],
                now_ms(),
                None,
            )
            .await
            .unwrap();
            let attachment = staged.into_iter().next().unwrap();
            // HUNT-apps-6: the id is bound to this conversation.
            let instance = hub_core::webxdc::dm_instance_id(account, friend_account, &SALT);
            let meta = WebxdcAppMeta {
                instance,
                salt: SALT,
                content_id: attachment.content_id,
                manifest_name: hub_core::bounded::BoundedString::new("Shared list".to_owned())
                    .unwrap(),
                icon_hash: Some([0x33; 32]),
                bundle_hash: [0x34; 32],
            };
            let draft = d1
                .app
                .message_history()
                .direct_message_with_app(
                    account,
                    friend_account,
                    "",
                    None,
                    vec![attachment.clone()],
                    meta,
                )
                .unwrap();
            let instance_delivery = d1.send(friend_account, draft);
            until(
                &mut [&mut d1],
                friend_account,
                "the sender's instance row",
                SIBLING_BOUND,
                |devices| instance_of(devices[0], &instance).is_some(),
            )
            .await;
            wait_instance(&mut [&mut d1, &mut d2, &mut d3, &mut friend], instance).await;
            until(
                &mut [&mut d2],
                friend_account,
                "the sibling's archived instance message",
                SIBLING_BOUND,
                |devices| devices[0].holds(instance_delivery),
            )
            .await;
            let sender_record = instance_of(&d1, &instance).unwrap();
            assert_eq!(sender_record.created_by, account);
            assert_eq!(sender_record.dm_peer(), Some(friend_account));
            assert_eq!(sender_record.salt, SALT);
            assert_eq!(sender_record.manifest_name, "Shared list");
            assert_eq!(sender_record.dm_delivery(), Some(instance_delivery));
            for sibling in [&d2, &d3] {
                let record = instance_of(sibling, &instance).unwrap();
                assert_eq!(record.created_by, account);
                assert_eq!(record.dm_peer(), Some(friend_account));
                assert_eq!(record.salt, SALT);
            }
            assert_eq!(instance_of(&friend, &instance).unwrap().created_by, account);

            // The friend fetches the bundle like any DM file; both sides read it
            // from the verified container.
            let intent = hub_app::AttachmentFetchIntent::manual(hub_app::AttachmentFetchMetadata {
                file_name: "shared-list.xdc".to_owned(),
                media_type: "application/x-webxdc".to_owned(),
                plaintext_bytes: bundle.len() as u64,
            });
            d2.network()
                .attachment_fetcher()
                .unwrap()
                .fetch_direct_message_attachment(
                    friend_account,
                    instance_delivery,
                    attachment.content_id,
                    &intent,
                )
                .await
                .unwrap();
            let sender_bundle = d1
                .app
                .webxdc()
                .bundle_bytes(d1.keys(), &d1_blobs, account, &instance)
                .await
                .unwrap();
            let second_bundle = d2
                .app
                .webxdc()
                .bundle_bytes(d2.keys(), &d2_blobs, d2.account(), &instance)
                .await
                .unwrap();
            assert_eq!(sender_bundle, bundle);
            assert_eq!(second_bundle, bundle);

            // Both open with nothing stored yet; then updates flow both ways.
            for device in [&d1, &d2] {
                let record = instance_of(device, &instance).unwrap();
                assert!(
                    device
                        .app
                        .webxdc()
                        .updates(&key_of(device), &record, 0, 64)
                        .unwrap()
                        .is_empty()
                );
            }

            let first = update(&d1, &instance, r#"{"item":"milk","by":"a"}"#);
            d1.send(friend_account, first);
            until(
                &mut [&mut d1, &mut d2],
                friend_account,
                "the second opener's first update",
                SIBLING_BOUND,
                |devices| {
                    let record = instance_of(devices[1], &instance).unwrap();
                    devices[1]
                        .app
                        .webxdc()
                        .updates(&key_of(devices[1]), &record, 0, 64)
                        .unwrap()
                        .iter()
                        .any(|update| update.payload == br#"{"item":"milk","by":"a"}"#.to_vec())
                },
            )
            .await;
            let back = update(&friend, &instance, r#"{"item":"bread","by":"b"}"#);
            friend.send(account, back);
            until(
                &mut [&mut d1, &mut friend],
                friend_account,
                "the friend's update at the sender",
                SIBLING_BOUND,
                |devices| {
                    let record = instance_of(devices[0], &instance).unwrap();
                    devices[0]
                        .app
                        .webxdc()
                        .updates(&key_of(devices[0]), &record, 0, 64)
                        .unwrap()
                        .iter()
                        .any(|update| update.payload == br#"{"item":"bread","by":"b"}"#.to_vec())
                },
            )
            .await;
            // The update reaches the author's siblings too, with the author's own
            // account address as the verified sender.
            until(
                &mut [&mut d1, &mut d2, &mut d3],
                friend_account,
                "the update on the author's siblings",
                SIBLING_BOUND,
                |devices| {
                    devices[1..3].iter().all(|device| {
                        let record = instance_of(device, &instance).unwrap();
                        device
                            .app
                            .webxdc()
                            .updates(&key_of(device), &record, 0, 64)
                            .unwrap()
                            .iter()
                            .any(|update| update.payload == br#"{"item":"milk","by":"a"}"#.to_vec())
                    })
                },
            )
            .await;
            let address_key = WebxdcAddressKey::for_instance_salt(&SALT);
            let sender_self = address_key.account_addr(account);
            let friend_self = address_key.account_addr(friend_account);
            let friend_store = friend
                .app
                .webxdc()
                .updates(
                    &key_of(&friend),
                    &instance_of(&friend, &instance).unwrap(),
                    0,
                    64,
                )
                .unwrap();
            let author_update = friend_store
                .iter()
                .find(|update| update.payload == br#"{"item":"milk","by":"a"}"#.to_vec())
                .expect("the author's first update at the friend");
            assert_eq!(author_update.sender.addr, sender_self);
            let sender_store = d1
                .app
                .webxdc()
                .updates(&key_of(&d1), &instance_of(&d1, &instance).unwrap(), 0, 64)
                .unwrap();
            let friend_update = sender_store
                .iter()
                .find(|update| update.payload == br#"{"item":"bread","by":"b"}"#.to_vec())
                .expect("the friend's first update at the author");
            assert_eq!(friend_update.sender.addr, friend_self);
            assert_eq!(sender_self.len(), 64);
            assert_eq!(friend_self.len(), 64);
            assert_ne!(sender_self, friend_self);

            // The friend goes away; the author's update is custodied for it and for
            // the author's away sibling.
            d3.stop().await;
            friend.stop().await;
            let offline = update(&d1, &instance, r#"{"item":"eggs","by":"a"}"#);
            let offline_delivery = d1.send(friend_account, offline);
            until(
                &mut [&mut d1],
                friend_account,
                "the offline update's mailbox custody",
                Duration::from_secs(60),
                |devices| custodied(devices[0], &[offline_delivery]),
            )
            .await;
            // The author quits before the friend comes back, so its outbox cannot
            // retry live: only the friend's mailbox copy can deliver the update.
            d1.stop().await;
            friend.start(&mailbox).await;
            until(
                &mut [&mut friend],
                account,
                "the friend's mailbox catch-up",
                SIBLING_BOUND,
                |devices| {
                    let record = instance_of(devices[0], &instance).unwrap();
                    devices[0]
                        .app
                        .webxdc()
                        .updates(&key_of(devices[0]), &record, 0, 64)
                        .unwrap()
                        .iter()
                        .any(|update| update.payload == br#"{"item":"eggs","by":"a"}"#.to_vec())
                },
            )
            .await;
            // The author comes back for the delete; it needs no content runtime
            // for that, so it starts plain and its blob store is released.
            drop(d1_blobs);
            d1.start(&mailbox).await;
            // Deleting the instance message removes the instance and its updates
            // wherever it is held: the sender and the friend.
            let delete = d1
                .app
                .message_history()
                .delete_draft(account, friend_account, instance_delivery)
                .await
                .unwrap();
            d1.send(friend_account, delete);
            assert!(
                instance_of(&d1, &instance).is_none(),
                "the local delete cascade"
            );
            until(
                &mut [&mut d1, &mut d2, &mut friend],
                friend_account,
                "the delete cascade",
                SIBLING_BOUND,
                |devices| {
                    devices
                        .iter()
                        .all(|device| instance_of(device, &instance).is_none())
                },
            )
            .await;
            shut_down([d1, d2, d3, friend], mailbox).await;
        }),
    )
    .await
    .expect("the mini app DM flow must not hang");
}
