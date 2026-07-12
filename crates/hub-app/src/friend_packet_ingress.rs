use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use hub_core::{
    friend_v2::{FriendPacketBodyV2, ReceiptBodyV2},
    manifest::{DeviceManifestV1, ManifestProofBytesV1},
    receipt::ReceiptUnsignedV1,
    wire::{ReceiptStatusV1, WireVersionV1, WireVersionV2},
};
use hub_crypto::{DeviceKeyBundle, decrypt_verified_packet, verify_receipt_for_manifest};
use hub_net::{AuthenticatedTransportPeer, FriendPacketServiceError, FriendPacketServiceV2};

use crate::{HubApp, friend_ingress::validate_manifest_proof};

type Clock = fn() -> u64;

pub struct FriendPacketIngressV2 {
    app: Arc<HubApp>,
    recipient: Arc<DeviceKeyBundle>,
    recipient_proof_bytes: ManifestProofBytesV1,
    recipient_manifest: DeviceManifestV1,
    clock: Clock,
}

impl std::fmt::Debug for FriendPacketIngressV2 {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FriendPacketIngressV2")
            .field("data_dir", &self.app.data_dir())
            .field("recipient", &self.recipient)
            .field(
                "recipient_manifest_id",
                &self.recipient_manifest.manifest_id,
            )
            .finish_non_exhaustive()
    }
}

impl FriendPacketIngressV2 {
    pub fn new(
        app: Arc<HubApp>,
        recipient: Arc<DeviceKeyBundle>,
        recipient_proof_bytes: ManifestProofBytesV1,
    ) -> Result<Self, FriendPacketIngressError> {
        Self::with_clock(app, recipient, recipient_proof_bytes, unix_time_ms)
    }

    pub fn with_clock(
        app: Arc<HubApp>,
        recipient: Arc<DeviceKeyBundle>,
        recipient_proof_bytes: ManifestProofBytesV1,
        clock: Clock,
    ) -> Result<Self, FriendPacketIngressError> {
        let validated = validate_manifest_proof(&recipient_proof_bytes)?;
        let entry = validated
            .manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == recipient.device_id()
                    && entry.device_generation == recipient.generation()
            })
            .ok_or(FriendPacketIngressError::RecipientDeviceInactive)?;
        if entry.signing_public_key != recipient.signing_key().public_key()
            || entry.encryption_public_key != recipient.encryption_key().public_key()
        {
            return Err(FriendPacketIngressError::RecipientKeyMismatch);
        }
        Ok(Self {
            app,
            recipient,
            recipient_proof_bytes,
            recipient_manifest: validated.manifest,
            clock,
        })
    }

    pub fn receive(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendPacketBodyV2,
    ) -> Result<ReceiptBodyV2, FriendPacketIngressError> {
        self.receive_inner(Some(peer.endpoint_id()), body)
    }

    pub fn receive_from_mailbox(
        &self,
        body: FriendPacketBodyV2,
    ) -> Result<ReceiptBodyV2, FriendPacketIngressError> {
        self.receive_inner(None, body)
    }

    fn receive_inner(
        &self,
        authenticated_sender: Option<hub_core::ids::IrohEndpointId>,
        body: FriendPacketBodyV2,
    ) -> Result<ReceiptBodyV2, FriendPacketIngressError> {
        body.validate_shape()?;
        let envelope = &body.packet;
        let sender = validate_manifest_proof(&body.sender_manifest_governance_proof)?;
        let sender_entry = sender
            .manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == envelope.from_device
                    && entry.device_generation == envelope.from_device_generation
            })
            .ok_or(FriendPacketIngressError::SenderDeviceInactive)?;
        if authenticated_sender.is_some_and(|endpoint_id| {
            sender_entry.transport_binding.unsigned.iroh_endpoint_id != endpoint_id
        }) {
            return Err(FriendPacketIngressError::TransportBindingMismatch);
        }
        let now_ms = (self.clock)();
        let (verified_packet, _) = decrypt_verified_packet(
            &self.recipient,
            &self.recipient_manifest,
            &sender.manifest,
            envelope,
            now_ms,
        )?;
        let outcome = self.app.store().inbox().receive_from_accepted_contact(
            &verified_packet,
            |context| {
                let receipt = self.recipient.sign_receipt(ReceiptUnsignedV1 {
                    version: WireVersionV1::new(),
                    delivery_id: context.envelope.delivery_id,
                    delivery_revision: context.envelope.delivery_revision,
                    packet_id: context.envelope.packet_id,
                    sender_account: context.envelope.from_account,
                    receiver_account: context.envelope.to_account,
                    receiving_device: self.recipient.device_id(),
                    receiving_device_generation: self.recipient.generation(),
                    recipient_manifest_id: context.envelope.recipient_manifest_id,
                    receipt_seq: context.receipt_seq,
                    status: ReceiptStatusV1::RECEIVED,
                    received_at_ms: now_ms,
                })?;
                verify_receipt_for_manifest(&receipt, &self.recipient_manifest).map_err(Into::into)
            },
        )?;
        let receipt = ReceiptBodyV2 {
            version: WireVersionV2::new(),
            receiver_manifest_governance_proof: self.recipient_proof_bytes.clone(),
            receipt: outcome.receipt,
        };
        receipt
            .validate_shape()
            .map_err(|_| FriendPacketIngressError::InvalidReceiptCarrier)?;
        Ok(receipt)
    }
}

impl FriendPacketServiceV2 for FriendPacketIngressV2 {
    async fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendPacketBodyV2,
    ) -> Result<ReceiptBodyV2, FriendPacketServiceError> {
        self.receive(peer, body).map_err(|_| {
            FriendPacketServiceError::Rejected("invalid or unauthorized friend packet")
        })
    }
}

fn unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |value| {
            u64::try_from(value.as_millis()).unwrap_or(u64::MAX)
        })
}

#[derive(Debug, thiserror::Error)]
pub enum FriendPacketIngressError {
    #[error(transparent)]
    FriendIngress(#[from] crate::FriendIngressError),
    #[error(transparent)]
    Outer(#[from] hub_core::friend_v2::FriendOuterV2Error),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Inbox(#[from] hub_store::InboxStoreError),
    #[error("local recipient device is not active in proved manifest")]
    RecipientDeviceInactive,
    #[error("local recipient keys do not match proved manifest")]
    RecipientKeyMismatch,
    #[error("sender device is not active in proved manifest")]
    SenderDeviceInactive,
    #[error("authenticated Iroh peer does not match sender transport binding")]
    TransportBindingMismatch,
    #[error("generated receipt carrier is invalid")]
    InvalidReceiptCarrier,
}
