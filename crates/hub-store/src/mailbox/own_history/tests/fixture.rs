//! Authenticated own carrier and derived two-store identities for receive tests.
use super::super::super::{
    inbox_state::{CopyIdentityKey, ReceiveInput},
    test_support::evidence,
};
use super::*;
use hub_core::{
    bounded::BoundedBytes,
    codec::{CanonicalBytes, encode_canonical_body},
    dm_history::{
        DM_SIBLING_COPY_CONTENT_TYPE, DecodedDmHistoryEntry, DmHistoryEntry, DmHistoryMessage,
        DmSiblingCopy,
    },
    ids::AccountId,
    mailbox::{
        copy::{CopyHeader, Inner, InnerKind, SizeClass, Wake},
        ids::GrantId,
        inspect::{InspectedInner, inspect_inner},
    },
    manifest::derive_manifest_id,
    wire::{ActivityDirection, ContentType, PacketKind, PacketNonce, PayloadClass, WireVersion},
};
use hub_crypto::{PacketMetadata, encrypt_mailbox_packet_for_devices};

pub(super) enum Targets<'a> {
    Local,
    Author,
    Retained(&'a hub_crypto::DeviceKeyBundle),
}
pub(super) struct OwnBody {
    pub(super) inner: InspectedInner,
    pub(super) header: CopyHeader,
    keys: Vec<CopyIdentityKey>,
    pub(super) packet_bytes: Vec<u8>,
}
impl OwnBody {
    pub(super) fn new(fixture: &Fixture, entry: DmHistoryEntry, targets: Targets<'_>) -> Self {
        Self::with_marker(fixture, entry, targets, 81)
    }
    pub(super) fn with_marker(
        fixture: &Fixture,
        entry: DmHistoryEntry,
        targets: Targets<'_>,
        marker: u8,
    ) -> Self {
        let mut manifest = fixture.local.manifest().clone();
        if let Targets::Retained(old) = targets {
            let mut devices = manifest.id_body.active_devices.clone().into_inner();
            for device in &mut devices {
                if device.device_id == old.device_id() {
                    device.encryption_public_key = old.encryption_key().public_key();
                }
            }
            manifest.id_body.active_devices =
                hub_core::manifest::ActiveDevices::new(devices).unwrap();
            manifest.manifest_id = derive_manifest_id(&manifest.id_body).unwrap();
        }
        let receiver = match targets {
            Targets::Author => fixture.sibling.device_id(),
            _ => fixture.local.device.device_id(),
        };
        let recipients = manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .filter(|entry| entry.device_id == receiver)
            .cloned()
            .collect::<Vec<_>>();
        let body = DmSiblingCopy {
            version: WireVersion::new(),
            entry,
            ext: Default::default(),
        };
        let packet = encrypt_mailbox_packet_for_devices(
            &fixture.sibling,
            &manifest,
            &manifest,
            &recipients,
            PacketMetadata {
                delivery_id: DeliveryId::from_bytes([marker; 16]),
                delivery_revision: 0,
                packet_seq: u64::from(marker),
                created_at_ms: 2000,
                expires_at_ms: None,
                kind: PacketKind::GENERIC,
                content_type: ContentType::new(DM_SIBLING_COPY_CONTENT_TYPE.to_owned()).unwrap(),
                schema_version: 1,
                payload_class: PayloadClass::INLINE,
            },
            PacketNonce::from_bytes([marker.wrapping_add(1); 24]),
            &encode_canonical_body(&body).unwrap(),
            &mut Entropy(marker.wrapping_add(2)),
        )
        .unwrap();
        let packet_bytes = encode_canonical_body(&packet).unwrap();
        let authority = evidence(
            fixture.local.account(),
            &fixture.sibling,
            &fixture.sibling_certificate,
            &manifest,
            &packet_bytes,
        );
        let inner = Inner {
            kind: InnerKind::OWN_HISTORY,
            not_after: 900_000,
            authority: Some(CanonicalBytes::from_value(&authority).unwrap()),
            artifact: BoundedBytes::new(packet_bytes.clone()).unwrap(),
            ext: Default::default(),
        };
        let inner = inspect_inner(&encode_canonical_body(&inner).unwrap()).unwrap();
        let header = CopyHeader {
            copy_id: hub_crypto::mailbox::copy_id(
                &[40; 32],
                Fixture::stores()[0],
                packet.delivery_id.as_bytes(),
                0,
                InnerKind::OWN_HISTORY.code(),
            )
            .unwrap(),
            grant_id: GrantId::from_bytes([0; 16]),
            epoch: 1,
            not_after: 900_000,
            wake: Wake::NONE,
            size_class: SizeClass::KIB_4,
            ext: Default::default(),
        };
        Self {
            inner,
            header,
            keys: Fixture::copy_keys(true),
            packet_bytes,
        }
    }
    pub(super) fn input(&self, account: AccountId) -> ReceiveInput<'_> {
        ReceiveInput {
            account,
            peer: account,
            store: Fixture::stores()[0],
            header: &self.header,
            inner: &self.inner,
            copy_keys: &self.keys,
            now_ms: 3000,
            receipt_delay_ms: 5000,
            content: ReceiveContent::DirectMessage,
        }
    }
}
pub(super) fn message(fixture: &Fixture) -> DmHistoryEntry {
    DmHistoryEntry::encode(
        1,
        fixture.peer.account(),
        &DecodedDmHistoryEntry::Message(DmHistoryMessage {
            direction: ActivityDirection::SENT,
            delivery_id: crate::dm_id_fixtures::bound_id(fixture.local.account(), 61),
            packet_id: PacketId::from_bytes([62; 32]),
            created_at_ms: 1000,
            content_type: ContentType::new(
                hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned(),
            )
            .unwrap(),
            body: BoundedBytes::new(
                hub_core::direct_message::DirectMessage::encode_text(
                    "own history plaintext",
                    None,
                    crate::dm_id_fixtures::fixture_salt(61),
                )
                .unwrap(),
            )
            .unwrap(),
            ext: Default::default(),
        }),
    )
    .unwrap()
}
