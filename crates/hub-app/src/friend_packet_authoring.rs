use std::sync::Arc;

use hub_core::{
    friend_v2::FriendPacketBodyV2,
    ids::AccountId,
    manifest::ManifestProofBytesV1,
    wire::{ContactStateV2, ContentTypeV1, PacketKindV1, PayloadClassV1, WireVersionV2},
};
use hub_crypto::{DeviceKeyBundle, EntropySource, PacketMetadataV1, encrypt_packet_with_nonce};
use hub_store::{OutboxDelivery, SenderSelector};

use crate::{HubApp, friend_ingress::validate_manifest_proof};

pub struct FriendPacketAuthoring<'app> {
    app: &'app HubApp,
}

impl<'app> FriendPacketAuthoring<'app> {
    pub(crate) const fn new(app: &'app HubApp) -> Self {
        Self { app }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn enqueue<E: EntropySource>(
        &self,
        device: Arc<DeviceKeyBundle>,
        local_manifest_proof: ManifestProofBytesV1,
        peer_account: AccountId,
        content_type: ContentTypeV1,
        payload: &[u8],
        created_at_ms: u64,
        entropy: &mut E,
    ) -> Result<AuthoredFriendPacket, FriendPacketAuthoringError> {
        let local = validate_manifest_proof(&local_manifest_proof)?;
        let local_account = local.manifest.id_body.account_id;
        validate_local_device(&local.manifest, &device)?;
        require_accepted_contact(self.app, local_account, peer_account)?;
        let peer_route = self
            .app
            .store()
            .hub_cards()
            .current(peer_account)?
            .ok_or(FriendPacketAuthoringError::PeerRouteUnavailable)?;
        let sender = SenderSelector {
            account_id: local_account,
            device_id: device.device_id(),
            device_generation: device.generation(),
        };
        let delivery = self.app.deliveries().enqueue(
            sender,
            peer_account,
            entropy,
            |allocation, entropy| {
                encrypt_packet_with_nonce(
                    &device,
                    &local.manifest,
                    peer_route.manifest(),
                    PacketMetadataV1 {
                        delivery_id: allocation.delivery_id,
                        delivery_revision: allocation.delivery_revision,
                        packet_seq: allocation.packet_seq,
                        created_at_ms,
                        expires_at_ms: None,
                        kind: PacketKindV1::GENERIC,
                        content_type,
                        schema_version: 2,
                        payload_class: PayloadClassV1::INLINE,
                    },
                    allocation.nonce,
                    payload,
                    entropy,
                )
            },
        )?;
        Ok(AuthoredFriendPacket {
            packet: FriendPacketBodyV2 {
                version: WireVersionV2::new(),
                sender_manifest_governance_proof: local_manifest_proof,
                packet: delivery.envelope.clone(),
            },
            delivery,
        })
    }
}

fn validate_local_device(
    manifest: &hub_core::manifest::DeviceManifestV1,
    device: &DeviceKeyBundle,
) -> Result<(), FriendPacketAuthoringError> {
    let entry = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == device.device_id() && entry.device_generation == device.generation()
        })
        .ok_or(FriendPacketAuthoringError::LocalDeviceInactive)?;
    if entry.signing_public_key != device.signing_key().public_key()
        || entry.encryption_public_key != device.encryption_key().public_key()
    {
        return Err(FriendPacketAuthoringError::LocalDeviceKeyMismatch);
    }
    Ok(())
}

fn require_accepted_contact(
    app: &HubApp,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<(), FriendPacketAuthoringError> {
    let checkpoint = app
        .store()
        .account_views_v2()
        .load_current_checkpoint(local_account)?
        .ok_or(FriendPacketAuthoringError::AccountViewUnavailable)?;
    let accepted = checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .binary_search_by_key(&peer_account, |contact| contact.peer_account)
        .ok()
        .is_some_and(|index| {
            checkpoint.snapshot.id_body.contacts.as_slice()[index].state == ContactStateV2::ACCEPTED
        });
    if accepted {
        Ok(())
    } else {
        Err(FriendPacketAuthoringError::ContactNotAccepted)
    }
}

#[derive(Clone, Debug)]
pub struct AuthoredFriendPacket {
    pub packet: FriendPacketBodyV2,
    pub delivery: OutboxDelivery,
}

#[derive(Debug, thiserror::Error)]
pub enum FriendPacketAuthoringError {
    #[error(transparent)]
    FriendIngress(#[from] crate::FriendIngressError),
    #[error(transparent)]
    HubCard(#[from] hub_store::HubCardStoreError),
    #[error(transparent)]
    AccountView(#[from] hub_store::AccountViewCheckpointStoreError),
    #[error(transparent)]
    Outbox(#[from] hub_store::OutboxStoreError),
    #[error("local device is not active in proved manifest")]
    LocalDeviceInactive,
    #[error("local device keys do not match proved manifest")]
    LocalDeviceKeyMismatch,
    #[error("current account view is unavailable")]
    AccountViewUnavailable,
    #[error("generic packets require an Accepted contact")]
    ContactNotAccepted,
    #[error("current peer route is unavailable")]
    PeerRouteUnavailable,
}
