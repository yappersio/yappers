//! The real repository receiver opens signed encrypted copies through one bounded opportunity.

use hub_core::{
    bounded::BoundedBytes,
    codec::{CanonicalBytes, encode_canonical_body},
    ids::DeliveryId,
    mailbox::{
        allocation_binding::AllocationBindingExtensions,
        copy::{Copy, CopyHeader, Inner, InnerKind, SizeClass, Wake},
        grants::{Grant, GrantKind, GrantState, GrantUpdate},
    },
    wire::{ContentType, PacketKind, PayloadClass},
};
use hub_crypto::{
    PacketMetadata,
    mailbox::{MailboxSecret, copy_id, seal_outer},
};
use hub_store::mailbox::test_support::{Fixture, evidence, owner_image, owner_service};

pub(crate) fn install(f: &Fixture) {
    let state = owner_image(f, 1, 1, 1);
    let service = owner_service();
    let prepared = f
        .store
        .mailbox()
        .prepare_control_image(f.local.account(), state, |_| Some(service.public_key()))
        .unwrap();
    f.store.mailbox().install_control_image(prepared).unwrap();
    let secret = MailboxSecret::from_bytes([37; 32].into());
    for store in Fixture::stores() {
        let root = f.local.mnemonic.derive_mailbox_root(store).unwrap();
        let id = secret
            .grant_id(store, root.allocation(), f.peer.account())
            .unwrap();
        let grant = Grant {
            id,
            write_key: secret
                .grant_write_key(store, f.peer.account(), 1)
                .unwrap()
                .public_key()
                .into_bytes(),
            revision: 1,
            max_items: 100,
            max_bytes: 400_000,
            message_wakes_per_hour: 20,
            call_wakes_per_hour: 4,
            state: GrantState::ACTIVE,
            ext: Default::default(),
        };
        let update = GrantUpdate {
            kind: GrantKind::WRITE,
            id,
            payload: BoundedBytes::new(encode_canonical_body(&grant).unwrap()).unwrap(),
            ext: AllocationBindingExtensions::new(
                *secret.grant_tag(store, f.peer.account()).unwrap(),
            ),
        };
        f.store
            .mailbox()
            .bind_owned_grant(
                f.local.account(),
                f.peer.account(),
                store,
                CanonicalBytes::from_value(&update).unwrap(),
            )
            .unwrap();
    }
}

pub(crate) fn copies(f: &Fixture, epoch: u32) -> Vec<CanonicalBytes<Copy, 278762>> {
    message_copies(
        f,
        epoch,
        66,
        hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE,
        &hub_core::direct_message::DirectMessage::encode_text(
            "one offline body, two store acknowledgements",
            None,
            hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
        )
        .unwrap(),
    )
}
pub(crate) fn message_copies(
    f: &Fixture,
    epoch: u32,
    id: u8,
    content: &str,
    plaintext: &[u8],
) -> Vec<CanonicalBytes<Copy, 278762>> {
    message_copies_at(f, epoch, id, content, plaintext, 1000)
}
/// [`message_copies`] of a packet its author dated `created_at_ms`.
pub(crate) fn message_copies_at(
    f: &Fixture,
    epoch: u32,
    id: u8,
    content: &str,
    plaintext: &[u8],
    created_at_ms: u64,
) -> Vec<CanonicalBytes<Copy, 278762>> {
    // A1: a message-creating body carries the salt that binds its id to the peer.
    let delivery_id =
        hub_store::dm_id_fixtures::fixture_delivery(f.peer.account(), content, [id; 16]);
    let plaintext = hub_store::dm_id_fixtures::salted(delivery_id, content, plaintext);
    let packet = hub_crypto::encrypt_mailbox_packet(
        &f.peer.device,
        f.peer.manifest(),
        f.local.manifest(),
        PacketMetadata {
            delivery_id,
            delivery_revision: 1,
            packet_seq: u64::from(id),
            created_at_ms,
            expires_at_ms: Some(created_at_ms.max(500_000)),
            kind: PacketKind::GENERIC,
            content_type: ContentType::new(content.to_owned()).unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::INLINE,
        },
        &plaintext,
        &mut hub_store::mailbox::test_support::Entropy(id.wrapping_add(100)),
    )
    .unwrap();
    sealed_copies(
        f,
        epoch,
        packet.delivery_id,
        encode_canonical_body(&packet).unwrap(),
    )
}
/// Copies of a peer's call offer that lives until `expires_at_ms`.
pub(crate) fn offer_copies(
    f: &Fixture,
    id: u8,
    created_at_ms: u64,
    expires_at_ms: u64,
) -> Vec<CanonicalBytes<Copy, 278762>> {
    let participant = |account_id, device: &hub_crypto::DeviceKeyBundle, manifest_id| {
        hub_core::audio::AudioParticipant {
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
            manifest_id,
        }
    };
    let offer = hub_core::audio::AudioOffer {
        version: hub_core::wire::WireVersion::new(),
        context: hub_core::audio::AudioSessionContext {
            session_id: hub_core::ids::AudioSessionId::from_bytes([id; 16]),
            offerer: participant(
                f.peer.account(),
                &f.peer.device,
                f.peer.manifest().manifest_id,
            ),
            answerer: participant(
                f.local.account(),
                &f.local.device,
                f.local.manifest().manifest_id,
            ),
            scope: hub_core::audio::AudioScope {
                kind: hub_core::audio::AudioScopeKind::DIRECT,
                room_id: None,
                room_authority: None,
            },
            codec_profile: hub_core::audio::AudioCodecProfile::OPUS_VOIP_MONO_48K_20MS,
            channels: hub_core::limits::AUDIO_CHANNELS,
            sample_rate_hz: hub_core::limits::AUDIO_SAMPLE_RATE_HZ,
            frame_duration_ms: hub_core::limits::AUDIO_FRAME_DURATION_MS,
            min_bitrate_bps: hub_core::limits::AUDIO_MIN_BITRATE_BPS,
            max_bitrate_bps: hub_core::limits::AUDIO_MAX_BITRATE_BPS,
            max_duration_ms: hub_core::limits::AUDIO_AUTHORING_MAX_DURATION_MS,
        },
        created_at_ms,
        expires_at_ms,
        ext: Default::default(),
    };
    let packet = hub_crypto::encrypt_mailbox_packet(
        &f.peer.device,
        f.peer.manifest(),
        f.local.manifest(),
        PacketMetadata {
            delivery_id: DeliveryId::from_bytes([id; 16]),
            delivery_revision: 1,
            packet_seq: u64::from(id),
            created_at_ms,
            expires_at_ms: Some(expires_at_ms),
            kind: PacketKind::GENERIC,
            content_type: ContentType::new(hub_core::audio::AUDIO_OFFER_CONTENT_TYPE.to_owned())
                .unwrap(),
            schema_version: 1,
            payload_class: PayloadClass::SESSION_CONTROL,
        },
        &encode_canonical_body(&offer).unwrap(),
        &mut hub_store::mailbox::test_support::Entropy(id.wrapping_add(100)),
    )
    .unwrap();
    sealed_copies(
        f,
        1,
        packet.delivery_id,
        encode_canonical_body(&packet).unwrap(),
    )
}
/// Copies whose authenticated inner artifact is not a decodable packet.
pub(crate) fn malformed_packet_copies(f: &Fixture, id: u8) -> Vec<CanonicalBytes<Copy, 278762>> {
    sealed_copies(f, 1, DeliveryId::from_bytes([id; 16]), vec![0xff; 16])
}
/// Seals one peer-authored inner artifact to every fixture store.
fn sealed_copies(
    f: &Fixture,
    epoch: u32,
    delivery_id: DeliveryId,
    artifact: Vec<u8>,
) -> Vec<CanonicalBytes<Copy, 278762>> {
    let proof = evidence(
        f.peer.account(),
        &f.peer.device,
        &f.peer.certificate,
        f.peer.manifest(),
        &artifact,
    );
    let inner = encode_canonical_body(&Inner {
        kind: InnerKind::PACKET,
        not_after: 500_000,
        authority: Some(CanonicalBytes::from_value(&proof).unwrap()),
        artifact: BoundedBytes::new(artifact).unwrap(),
        ext: Default::default(),
    })
    .unwrap();
    let secret = MailboxSecret::from_bytes([37; 32].into());
    Fixture::stores()
        .into_iter()
        .map(|store| {
            let allocation = f
                .local
                .mnemonic
                .derive_mailbox_root(store)
                .unwrap()
                .allocation();
            let header = CanonicalBytes::from_value(&CopyHeader {
                copy_id: copy_id(
                    &secret.copy_key(store, f.peer.account()).unwrap(),
                    store,
                    delivery_id.as_bytes(),
                    1,
                    InnerKind::PACKET.code(),
                )
                .unwrap(),
                grant_id: secret
                    .grant_id(store, allocation, f.peer.account())
                    .unwrap(),
                epoch,
                not_after: 500_000,
                wake: Wake::NONE,
                size_class: SizeClass::KIB_4,
                ext: Default::default(),
            })
            .unwrap();
            let sealed = seal_outer(
                secret.outer_key(store, epoch).unwrap().public_key(),
                store,
                header.as_bytes(),
                &inner,
                &[167; 32],
            )
            .unwrap();
            CanonicalBytes::from_value(&Copy {
                header,
                enc: sealed.enc,
                ciphertext: BoundedBytes::new(sealed.ciphertext).unwrap(),
                ext: Default::default(),
            })
            .unwrap()
        })
        .collect()
}
