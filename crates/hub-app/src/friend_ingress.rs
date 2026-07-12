use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use hub_core::{
    codec::{decode_canonical_body, decode_canonical_body_v2},
    document_v2::RelationshipDocumentIdBodyV1,
    friend_v2::{FriendDecisionPayloadV2, FriendRequestPayloadV2, ReceiptBodyV2},
    manifest::{DeviceManifestV1, ManifestGovernanceProofV1, ManifestProofBytesV1},
    receipt::ReceiptUnsignedV1,
    relationship::SignedRelationshipEventV1,
    relationship_proof::RelationshipLaneProofCarrierV2,
    relationship_publication::{
        RelationshipDocumentRecordV1, RelationshipDocumentRecordsV1,
        RelationshipGovernanceEvidenceV1, RelationshipStagingHashBodyV1, RelationshipStagingV1,
        derive_relationship_staging_hash,
    },
    relationship_smt::RelationshipLaneFreezeOpeningV1,
    wire::{ReceiptStatusV1, WireVersionV1},
};
use hub_crypto::{
    DeviceKeyBundle, decrypt_verified_packet, verify_manifest_governance_proof,
    verify_receipt_for_manifest,
};
use hub_net::{
    AuthenticatedTransportPeer, FriendControlBodyV2, FriendRequestServiceError,
    FriendRequestServiceV2,
};
use hub_viewbase::{
    CompleteGovernance, ManifestCatalog, RelationshipLaneInput, RelationshipLaneQuarantine,
    RelationshipLaneReduction, RelationshipLaneSelector, reduce_relationship_lane,
    validate_complete_governance,
};

use crate::{HubApp, relationship_publication::publish_staged_relationship};

type Clock = fn() -> u64;

pub struct FriendRequestIngressV2 {
    app: Arc<HubApp>,
    recipient: Arc<DeviceKeyBundle>,
    recipient_proof_bytes: ManifestProofBytesV1,
    recipient_manifest: DeviceManifestV1,
    clock: Clock,
}

impl std::fmt::Debug for FriendRequestIngressV2 {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FriendRequestIngressV2")
            .field("data_dir", &self.app.data_dir())
            .field("recipient", &self.recipient)
            .field(
                "recipient_manifest_id",
                &self.recipient_manifest.manifest_id,
            )
            .finish_non_exhaustive()
    }
}

impl FriendRequestIngressV2 {
    pub fn new(
        app: Arc<HubApp>,
        recipient: Arc<DeviceKeyBundle>,
        recipient_proof_bytes: ManifestProofBytesV1,
    ) -> Result<Self, FriendIngressError> {
        Self::with_clock(app, recipient, recipient_proof_bytes, unix_time_ms)
    }

    pub fn with_clock(
        app: Arc<HubApp>,
        recipient: Arc<DeviceKeyBundle>,
        recipient_proof_bytes: ManifestProofBytesV1,
        clock: Clock,
    ) -> Result<Self, FriendIngressError> {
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
            .ok_or(FriendIngressError::RecipientDeviceInactive)?;
        if entry.signing_public_key != recipient.signing_key().public_key()
            || entry.encryption_public_key != recipient.encryption_key().public_key()
        {
            return Err(FriendIngressError::RecipientKeyMismatch);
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
        body: FriendControlBodyV2,
    ) -> Result<ReceiptBodyV2, FriendIngressError> {
        self.receive_inner(Some(peer.endpoint_id()), body)
    }

    pub fn receive_from_mailbox(
        &self,
        body: FriendControlBodyV2,
    ) -> Result<ReceiptBodyV2, FriendIngressError> {
        self.receive_inner(None, body)
    }

    fn receive_inner(
        &self,
        authenticated_sender: Option<hub_core::ids::IrohEndpointId>,
        body: FriendControlBodyV2,
    ) -> Result<ReceiptBodyV2, FriendIngressError> {
        match &body {
            FriendControlBodyV2::Request(body) => body.validate_shape()?,
            FriendControlBodyV2::Decision(body) => body.validate_shape()?,
        }
        let (proof_bytes, envelope, payload_kind) = match &body {
            FriendControlBodyV2::Request(body) => (
                &body.sender_manifest_governance_proof,
                &body.packet,
                PayloadKind::Request,
            ),
            FriendControlBodyV2::Decision(body) => (
                &body.sender_manifest_governance_proof,
                &body.packet,
                PayloadKind::Decision,
            ),
        };
        let sender = validate_manifest_proof(proof_bytes)?;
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
            .ok_or(FriendIngressError::SenderDeviceInactive)?;
        if authenticated_sender.is_some_and(|endpoint_id| {
            sender_entry.transport_binding.unsigned.iroh_endpoint_id != endpoint_id
        }) {
            return Err(FriendIngressError::TransportBindingMismatch);
        }

        let now_ms = (self.clock)();
        let (verified_packet, plaintext) = decrypt_verified_packet(
            &self.recipient,
            &self.recipient_manifest,
            &sender.manifest,
            envelope,
            now_ms,
        )?;
        let payload = decode_payload(
            payload_kind,
            &plaintext,
            envelope.from_account,
            envelope.to_account,
        )?;
        self.app.import_hub_card(&payload.return_hub_card)?;
        let lane = reduce_proof(&payload.proof, &sender.governance, &sender.catalog)?;
        let staging = build_staging(
            envelope,
            envelope.to_account,
            payload.target_event,
            payload.proof,
            sender.proof.governance_operations.as_slice(),
        )?;

        let outcome = self
            .app
            .store()
            .relationships()
            .receive_staged_relationship(
                &verified_packet,
                &plaintext,
                &staging,
                &lane,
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
                    verify_receipt_for_manifest(&receipt, &self.recipient_manifest)
                        .map_err(Into::into)
                },
            )?;

        // Receipt is durable now. Publication failure leaves its recovery marker intact.
        let _ = publish_staged_relationship(
            self.app.store(),
            envelope.to_account,
            envelope.packet_id,
            &lane,
        );

        let receipt = ReceiptBodyV2 {
            version: hub_core::wire::WireVersionV2::new(),
            receiver_manifest_governance_proof: self.recipient_proof_bytes.clone(),
            receipt: outcome.receipt,
        };
        receipt
            .validate_shape()
            .map_err(|_| FriendIngressError::InvalidReceiptCarrier)?;
        Ok(receipt)
    }
}

impl FriendRequestServiceV2 for FriendRequestIngressV2 {
    async fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendControlBodyV2,
    ) -> Result<ReceiptBodyV2, FriendRequestServiceError> {
        self.receive(peer, body)
            .map_err(|_| FriendRequestServiceError::Rejected("invalid friend control packet"))
    }
}

pub(crate) struct ValidatedManifestProof {
    pub(crate) proof: ManifestGovernanceProofV1,
    pub(crate) manifest: DeviceManifestV1,
    pub(crate) governance: CompleteGovernance,
    pub(crate) catalog: ManifestCatalog,
}

pub(crate) fn validate_manifest_proof(
    bytes: &ManifestProofBytesV1,
) -> Result<ValidatedManifestProof, FriendIngressError> {
    let proof = decode_canonical_body::<ManifestGovernanceProofV1>(bytes.as_slice())?;
    verify_manifest_governance_proof(&proof)?;
    let account_id = proof.manifest.id_body.account_id;
    let governance =
        validate_complete_governance(account_id, proof.governance_operations.as_slice())?;
    let current = governance.authority_snapshot()?.manifest().clone();
    if current != proof.manifest {
        return Err(FriendIngressError::ManifestNotCurrent);
    }
    let mut catalog = ManifestCatalog::new();
    catalog.validate_and_insert(&proof.manifest, proof.governance_operations.as_slice())?;
    Ok(ValidatedManifestProof {
        manifest: proof.manifest.clone(),
        proof,
        governance,
        catalog,
    })
}

enum PayloadKind {
    Request,
    Decision,
}

struct DecodedPayload {
    proof: RelationshipLaneProofCarrierV2,
    target_event: hub_core::ids::RelationshipEventId,
    return_hub_card: hub_core::hub_card::HubCardV1,
}

fn decode_payload(
    kind: PayloadKind,
    plaintext: &[u8],
    sender: hub_core::ids::AccountId,
    receiver: hub_core::ids::AccountId,
) -> Result<DecodedPayload, FriendIngressError> {
    let (proof, target_event, return_hub_card) = match kind {
        PayloadKind::Request => {
            let payload = decode_canonical_body_v2::<FriendRequestPayloadV2>(plaintext)?;
            payload.validate_for_accounts(sender, receiver)?;
            let target_event = payload.target_event()?.unsigned.event_id;
            (payload.proof, target_event, payload.return_hub_card)
        }
        PayloadKind::Decision => {
            let payload = decode_canonical_body_v2::<FriendDecisionPayloadV2>(plaintext)?;
            payload.validate_for_accounts(sender, receiver)?;
            let target_event = payload.target_event()?.unsigned.event_id;
            (payload.proof, target_event, payload.return_hub_card)
        }
    };
    Ok(DecodedPayload {
        proof,
        target_event,
        return_hub_card,
    })
}

fn proof_parts(
    proof: &RelationshipLaneProofCarrierV2,
) -> Result<
    (
        &[SignedRelationshipEventV1],
        &[RelationshipLaneFreezeOpeningV1],
    ),
    FriendIngressError,
> {
    if let Some(active) = proof.active.as_ref() {
        Ok((active.events.as_slice(), &[]))
    } else if let Some(frozen) = proof.frozen.as_ref() {
        Ok((frozen.events.as_slice(), frozen.freeze_openings.as_slice()))
    } else {
        Err(FriendIngressError::InvalidRelationshipProof)
    }
}

fn reduce_proof(
    proof: &RelationshipLaneProofCarrierV2,
    governance: &CompleteGovernance,
    catalog: &ManifestCatalog,
) -> Result<RelationshipLaneReduction, FriendIngressError> {
    let target_id = proof
        .target_event_id()
        .map_err(|_| FriendIngressError::InvalidRelationshipProof)?;
    let (events, openings) = proof_parts(proof)?;
    let target = events
        .iter()
        .find(|event| event.unsigned.event_id == target_id)
        .ok_or(FriendIngressError::InvalidRelationshipProof)?;
    let body = &target.unsigned.id_body;
    let reduction = reduce_relationship_lane(RelationshipLaneInput {
        selector: RelationshipLaneSelector {
            event_account: body.account_id,
            peer_account: body.peer_account,
            device_id: body.author_device_id,
            device_generation: body.author_device_generation,
        },
        governance,
        events,
        freeze_openings: openings,
        manifests: catalog,
        quarantine: RelationshipLaneQuarantine::default(),
    })?;
    if !reduction
        .accepted()
        .iter()
        .any(|event| event.unsigned.event_id == target_id)
    {
        return Err(FriendIngressError::RelationshipTargetRejected);
    }
    Ok(reduction)
}

fn build_staging(
    envelope: &hub_core::packet::PacketEnvelopeV1,
    local_account: hub_core::ids::AccountId,
    target_event_id: hub_core::ids::RelationshipEventId,
    proof: RelationshipLaneProofCarrierV2,
    governance: &[hub_core::governance::RootGovernanceEnvelopeV1],
) -> Result<RelationshipStagingV1, FriendIngressError> {
    let descriptor = RelationshipDocumentIdBodyV1 {
        version: WireVersionV1::new(),
        owner_account: local_account,
        peer_account: envelope.from_account,
        generation: 1,
    };
    let (events, openings) = proof_parts(&proof)?;
    let mut records = events
        .iter()
        .map(RelationshipDocumentRecordV1::relationship_event)
        .collect::<Result<Vec<_>, _>>()?;
    for opening in openings {
        records.push(RelationshipDocumentRecordV1::freeze_opening(
            &descriptor,
            opening,
        )?);
    }
    records.sort_by_key(
        |record| match (record.event_id, record.freeze_evidence_id) {
            (Some(id), None) => (1, id.into_bytes()),
            (None, Some(id)) => (2, id.into_bytes()),
            _ => (3, [0; 32]),
        },
    );
    let body = RelationshipStagingHashBodyV1 {
        version: WireVersionV1::new(),
        local_account,
        packet_id: envelope.packet_id,
        delivery_id: envelope.delivery_id,
        delivery_revision: envelope.delivery_revision,
        target_event_id,
        relationship_descriptor: descriptor,
        proof,
        governance: RelationshipGovernanceEvidenceV1::new(governance.to_vec())?,
        records: RelationshipDocumentRecordsV1::new(records)?,
    };
    let staging_hash = derive_relationship_staging_hash(&body)?;
    Ok(RelationshipStagingV1 {
        version: body.version,
        local_account: body.local_account,
        packet_id: body.packet_id,
        delivery_id: body.delivery_id,
        delivery_revision: body.delivery_revision,
        target_event_id: body.target_event_id,
        relationship_descriptor: body.relationship_descriptor,
        proof: body.proof,
        governance: body.governance,
        records: body.records,
        staging_hash,
    })
}

fn unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |value| {
            u64::try_from(value.as_millis()).unwrap_or(u64::MAX)
        })
}

#[derive(Debug, thiserror::Error)]
pub enum FriendIngressError {
    #[error("friend ingress canonical V1 body is invalid")]
    CanonicalV1(#[from] hub_core::codec::CanonicalWireError),
    #[error("friend ingress canonical V2 body is invalid")]
    CanonicalV2(#[from] hub_core::codec::CanonicalWireErrorV2),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Governance(#[from] hub_viewbase::CompleteGovernanceError),
    #[error(transparent)]
    Manifest(#[from] hub_viewbase::ManifestError),
    #[error(transparent)]
    Catalog(#[from] hub_viewbase::ManifestCatalogError),
    #[error(transparent)]
    Payload(#[from] hub_core::friend_v2::FriendPayloadV2Error),
    #[error(transparent)]
    Outer(#[from] hub_core::friend_v2::FriendOuterV2Error),
    #[error(transparent)]
    HubCard(#[from] crate::ImportHubCardError),
    #[error(transparent)]
    Lane(#[from] hub_viewbase::RelationshipLaneReduceError),
    #[error(transparent)]
    PublicationBuild(#[from] hub_core::relationship_publication::RelationshipPublicationBuildError),
    #[error(transparent)]
    Limit(#[from] hub_core::bounded::LimitError),
    #[error(transparent)]
    Inbox(#[from] hub_store::InboxStoreError),
    #[error("proved manifest is not current under its complete governance")]
    ManifestNotCurrent,
    #[error("local recipient device is not active in proved manifest")]
    RecipientDeviceInactive,
    #[error("local recipient keys do not match proved manifest")]
    RecipientKeyMismatch,
    #[error("sender device is not active in proved manifest")]
    SenderDeviceInactive,
    #[error("authenticated Iroh peer does not match sender transport binding")]
    TransportBindingMismatch,
    #[error("relationship proof has no valid selected lane")]
    InvalidRelationshipProof,
    #[error("relationship proof target was not accepted")]
    RelationshipTargetRejected,
    #[error("generated receipt carrier is invalid")]
    InvalidReceiptCarrier,
}
