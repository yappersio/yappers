//! Test round #13/#14 (owner's sequence, 2026-10-15): the sender pairs a new device after the
//! friendship. Its next packet carries the new device list to the friend, whose stored card
//! still names the old one. The friend then takes the sender's profile card signed under the new
//! list (it dropped it as stale before) and downloads the sender's file (it answered
//! `ProviderUnknown` before, until a restart). Siblings relay contacts' profile cards.

use hub_core::{
    domain::ProfileDisplayName,
    friend::FriendPacketBody,
    profile_card::{ProfileCard, ProfileCardExt, ProfileCardUnsigned},
};
use hub_store::ProfileCachePutOutcome;

use super::*;

/// `device`'s account authorizes one more device, as an approved pairing does; `device`'s store
/// takes the new governance and manifest, as the approving device holds them.
pub(super) fn pair_new_device(device: &Device, words: &str, marker: u8) {
    let root = AccountMnemonic::import(words)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let current = device.authority();
    let added = DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
    let operation = root
        .authorize_device(
            &added,
            IrohEndpointId::from_bytes([marker; 32]),
            current.manifest().id_body.governance_heads.clone(),
            1,
        )
        .unwrap();
    let mut operations = current.operations().to_vec();
    operations.push(operation);
    let complete = validate_complete_governance(device.account, &operations).unwrap();
    let store = device.app.store();
    store
        .governance()
        .merge_closure(&operations, &complete.reduction().governance_heads)
        .unwrap();
    let descriptor = AccountDocumentDescriptor::account_core(device.account).unwrap();
    device
        .app
        .rebuild_account(device.account, &[descriptor.body])
        .unwrap();
    device.app.rebuild_account_view(device.account).unwrap();
    let authority = device.authority();
    assert_eq!(authority.manifest().id_body.active_devices.len(), 2);
    store
        .manifests()
        .put_trusted(
            &authority
                .catalog()
                .validated_manifest(authority.manifest().manifest_id)
                .unwrap(),
        )
        .unwrap();
    device.app.rebuild_account_view(device.account).unwrap();
}

/// `device`'s profile card under its account's current manifest.
fn profile_card(device: &Device, name: &str, revision: u64) -> ProfileCard {
    let manifest = device.authority().manifest().clone();
    device
        .device
        .sign_profile_card(ProfileCardUnsigned {
            version: WireVersion::new(),
            account_id: device.account,
            manifest_id: manifest.manifest_id,
            manifest_generation: manifest.id_body.generation,
            signer_device_id: device.device.device_id(),
            signer_device_generation: device.device.generation(),
            signer_public_key: device.device.signing_key().public_key(),
            profile_revision: revision,
            display_name: ProfileDisplayName::new(name.to_owned()).unwrap(),
            about: None,
            status: None,
            issued_at_ms: now_ms(),
            ext: ProfileCardExt::default(),
        })
        .unwrap()
}

/// `from` sends `to` a packet; `to` takes it from its mailbox.
pub(super) fn deliver(
    from: &Device,
    to: &Device,
    content_type: ContentType,
    payload: &[u8],
) -> DeliveryId {
    let delivery = from
        .app
        .friend_packet_authoring()
        .enqueue(
            Arc::clone(&from.device),
            from.authority(),
            to.account,
            content_type,
            payload,
            now_ms(),
            &mut OsEntropy,
        )
        .unwrap();
    let authority = from
        .app
        .prepare_packet_authority(&delivery.envelope, &from.device)
        .unwrap();
    let body = FriendPacketBody {
        ext: Default::default(),
        version: WireVersion::new(),
        authority: authority.carrier,
        packet: delivery.envelope.clone(),
    };
    let finalized = finalize(&body.authority, &authority.page_plan);
    crate::FriendPacketIngress::new_with_authority(
        Arc::clone(&to.app),
        Arc::clone(&to.device),
        to.authority(),
    )
    .unwrap()
    .receive_from_mailbox_with_finalized_authority(body, &finalized)
    .unwrap();
    delivery.envelope.delivery_id
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_friend_takes_the_profile_and_file_of_a_sender_that_paired_a_new_device() {
    let sending = account(SENDER_WORDS, &[0x61]).await.pop().unwrap();
    let peer = account(PEER_WORDS, &[0x63]).await.pop().unwrap();
    let (s, r) = (sending.account, peer.account);
    befriend(&peer, &[&sending]);

    // A sibling relays the peer's card only to a sibling that lacks it or holds it older.
    let peer_card = profile_card(&peer, "Peer", 3);
    assert_eq!(
        sending
            .app
            .profile_search()
            .cache_peer_profile_card(s, &peer_card, now_ms())
            .unwrap(),
        ProfileCachePutOutcome::Inserted
    );
    let known = |revision: Option<u64>| {
        hub_core::device_catalog::CatalogProfileRevisions::new(
            revision
                .map(
                    |profile_revision| hub_core::device_catalog::CatalogProfileRevision {
                        account_id: r,
                        manifest_generation: peer_card.unsigned.manifest_generation,
                        profile_revision,
                    },
                )
                .into_iter()
                .collect(),
        )
        .unwrap()
    };
    for (revision, sent) in [(None, 1), (Some(2), 1), (Some(3), 0)] {
        let cards =
            crate::device_catalog::catalog_profile_cards_for(&sending.app, s, &known(revision))
                .unwrap();
        assert_eq!(cards.len(), sent, "{revision:?}");
    }

    pair_new_device(&sending, SENDER_WORDS, 0x62);
    let stale_card = peer.app.store().hub_cards().current(s).unwrap().unwrap();
    assert_ne!(
        stale_card.manifest_id(),
        sending.authority().manifest().manifest_id
    );

    // A DM with a file, written after the pairing: its authority names the new device list.
    let source_path = sending.dir.path().join("clip.bin");
    let bytes: Vec<u8> = (0..60_000_u32).map(|i| (i % 239) as u8).collect();
    std::fs::write(&source_path, &bytes).unwrap();
    let attachments = stage_direct_message_attachments(
        &sending.app,
        &sending.blobs,
        &sending.device,
        s,
        r,
        vec![DirectMessageOutgoingAttachment {
            source_path,
            file_name: ContentFileName::new("clip.bin".to_owned()).unwrap(),
            media_type: ContentType::new("application/octet-stream".to_owned()).unwrap(),
        }],
        now_ms(),
        None,
    )
    .await
    .unwrap();
    let draft = sending
        .app
        .message_history()
        .direct_message_with_attachments(s, r, "a clip", None, attachments.clone())
        .unwrap();
    let delivery = deliver(&sending, &peer, draft.content_type, &draft.payload);
    // The peer's stored card is still the old one: no refresh ran.
    assert_eq!(
        peer.app
            .store()
            .hub_cards()
            .current(s)
            .unwrap()
            .unwrap()
            .manifest_id(),
        stale_card.manifest_id()
    );

    // The profile card under the new device list is taken (it was `StalePeerManifest`).
    let card = profile_card(&sending, "Sender and new device", 2);
    assert_eq!(
        peer.app
            .profile_search()
            .cache_peer_profile_card(r, &card, now_ms())
            .unwrap(),
        ProfileCachePutOutcome::Inserted
    );

    // The file comes from the sender at once (it was `ProviderUnknown` until a restart).
    let server = serve(&sending);
    let outcome = fetch(&peer, s, delivery, &attachments[0]).await.unwrap();
    assert_eq!(outcome.provider_endpoint_id, Some(sending.endpoint_id()));
    assert_eq!(exported(&peer, s, delivery, &attachments[0]).await, bytes);

    server.shutdown().await;
    for device in [&sending, &peer] {
        device.endpoint.close().await;
        device.blobs.shutdown().await.unwrap();
    }
}
