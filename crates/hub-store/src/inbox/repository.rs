use hub_core::{
    account_view::AccountViewCheckpoint,
    audio::{AudioAccept, AudioOffer, AudioReject, AudioStop},
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    content::{
        CONTENT_OFFER_CONTENT_TYPE, CONTENT_VERIFIED_RECEIPT_CONTENT_TYPE, ContentOffer,
        ContentVerifiedReceipt,
    },
    content_provider::{CONTENT_PROVIDER_CLAIM_CONTENT_TYPE, ContentProviderClaim},
    ids::{AccountId, DeliveryId, DeviceId, ManifestId, PacketId},
    packet::PacketEnvelope,
    receipt::Receipt,
    stream::{StreamAccept, StreamOffer, StreamReject, StreamStop},
    wire::{ContactState, PacketKind, PayloadClass},
};
use hub_crypto::{
    CryptoError, DeviceKeyBundle, EntropySource, LocalMessageDirection, VerifiedPacket,
    VerifiedReceipt,
};
use hub_viewbase::CompleteGovernance;
use redb::{ReadableDatabase, ReadableTable, WriteTransaction};

use crate::{Store, StoreError, schema};

use super::{codec::*, persistence::*};

#[cfg(test)]
#[path = "stream_control_tests.rs"]
mod stream_control_tests;

#[cfg(test)]
#[path = "text_message_tests.rs"]
mod text_message_tests;

pub(super) const PACKET_KEY_PREFIX: u8 = b'p';
pub(super) const DELIVERY_KEY_PREFIX: u8 = b'd';
pub(super) const REPLAY_BINDING_KEY_BYTES: usize = 32 + 32 + 4 + 8;

pub const MAX_INBOX_PACKETS: u64 = 10_000;
pub const MAX_INBOX_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_REPLAY_SENDERS: u64 = 10_000;
pub const MAX_REPLAY_BINDINGS: u64 = 1_000_000;
pub const MAX_REPLAY_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InboxReceiveKind {
    NewDelivery,
    DuplicateDelivery,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct InboxReceiverSelector {
    pub(super) account_id: AccountId,
    pub(super) device_id: DeviceId,
    pub(super) device_generation: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct InboxReceiveContext<'a> {
    pub envelope: &'a PacketEnvelope,
    pub receipt_seq: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InboxReceiveOutcome {
    pub receipt: Receipt,
    pub kind: InboxReceiveKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InboxProcessingClaim {
    pub envelope: PacketEnvelope,
    pub claim_generation: u64,
    pub lease_until_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplaySnapshot {
    pub highest_seen: u64,
    pub binding_count: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SenderSelector {
    pub(super) account_id: AccountId,
    pub(super) device_id: DeviceId,
    pub(super) device_generation: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct DeliveryBinding {
    pub(super) sender: SenderSelector,
    pub(super) recipient_account: AccountId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PacketBinding {
    pub(super) packet_id: PacketId,
    pub(super) delivery_id: DeliveryId,
    pub(super) delivery_revision: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ReplayState {
    pub(super) highest_seen: u64,
    pub(super) binding_count: u64,
}

#[derive(Clone, Debug)]
pub(super) struct InboxRecord {
    pub(super) envelope: PacketEnvelope,
    pub(super) receipt: Receipt,
    pub(super) processing: ProcessingState,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ProcessingState {
    #[default]
    Pending,
    Claimed {
        generation: u64,
        lease_until_ms: u64,
    },
    Processed,
}

pub struct InboxRepository<'store> {
    store: &'store Store,
}

fn require_accepted_contact(
    write: &WriteTransaction,
    authority_guard: &crate::PeerGovernanceFrontierGuard,
    local_account: AccountId,
    peer_account: AccountId,
    sender_manifest_id: ManifestId,
    sender_device_id: DeviceId,
    sender_device_generation: u32,
) -> Result<(), InboxStoreError> {
    require_sender_authority_guard(
        write,
        authority_guard,
        local_account,
        peer_account,
        sender_manifest_id,
        sender_device_id,
        sender_device_generation,
        false,
    )?;
    require_accepted_contact_only(write, local_account, peer_account)
}

fn require_accepted_contact_only(
    write: &WriteTransaction,
    local_account: AccountId,
    peer_account: AccountId,
) -> Result<(), InboxStoreError> {
    let checkpoints = write
        .open_table(schema::ACCOUNT_VIEW_CHECKPOINTS)
        .map_err(StoreError::from)?;
    let checkpoint = checkpoints
        .get(local_account.as_bytes().as_slice())
        .map_err(StoreError::from)?
        .ok_or(InboxStoreError::AccountViewUnavailable)?;
    let checkpoint = decode_canonical_body::<AccountViewCheckpoint>(checkpoint.value())
        .map_err(|_| InboxStoreError::InvalidAccountView)?;
    checkpoint
        .validate_integrity()
        .map_err(|_| InboxStoreError::InvalidAccountView)?;
    if checkpoint.account_id != local_account {
        return Err(InboxStoreError::InvalidAccountView);
    }
    let accepted = checkpoint
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .binary_search_by_key(&peer_account, |contact| contact.peer_account)
        .ok()
        .is_some_and(|index| {
            checkpoint.snapshot.id_body.contacts.as_slice()[index].state == ContactState::ACCEPTED
        });
    if !accepted {
        return Err(InboxStoreError::ContactNotAccepted);
    }
    Ok(())
}

fn require_prepared_sender_authority(
    store: &Store,
    write: &WriteTransaction,
    prepared_authority: &crate::PreparedArtifactAuthorityIngress,
    envelope: &PacketEnvelope,
) -> Result<(), InboxStoreError> {
    let evaluation = prepared_authority.evaluation();
    let current = evaluation
        .current()
        .ok_or(InboxStoreError::PreparedAuthorityUnavailable)?
        .manifest();
    let historical = evaluation.historical().manifest();
    if current.id_body.account_id != envelope.from_account
        || historical.id_body.account_id != envelope.from_account
        || historical.manifest_id != envelope.sender_manifest_id
    {
        return Err(InboxStoreError::PreparedAuthorityMismatch);
    }
    let current_signer = current
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == envelope.from_device
                && entry.device_generation == envelope.from_device_generation
        })
        .ok_or(InboxStoreError::PreparedAuthoritySignerChanged)?;
    let historical_signer = historical
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == envelope.from_device
                && entry.device_generation == envelope.from_device_generation
        })
        .ok_or(InboxStoreError::PreparedAuthoritySignerChanged)?;
    if current_signer != historical_signer {
        return Err(InboxStoreError::PreparedAuthoritySignerChanged);
    }

    match store
        .peer_governance()
        .apply_prepared_artifact_authority_in_write(
            write,
            prepared_authority,
            envelope.to_account,
            envelope.from_account,
        ) {
        Ok(_) => {}
        Err(crate::PeerGovernanceDeltaApplyError::CasChanged) => {
            return Err(InboxStoreError::PreparedAuthorityCasChanged);
        }
        Err(error) => return Err(InboxStoreError::PreparedAuthorityDelta(error)),
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn require_sender_authority_guard(
    write: &WriteTransaction,
    authority_guard: &crate::PeerGovernanceFrontierGuard,
    local_account: AccountId,
    peer_account: AccountId,
    sender_manifest_id: ManifestId,
    sender_device_id: DeviceId,
    sender_device_generation: u32,
    allow_absent: bool,
) -> Result<(), InboxStoreError> {
    if authority_guard.local_account() != local_account
        || authority_guard.peer_account() != peer_account
    {
        return Err(InboxStoreError::SenderAuthorityGuardMismatch);
    }
    match crate::peer_governance::assert_frontier_guard_in_write(write, authority_guard) {
        Ok(()) => {}
        Err(crate::PeerGovernanceStoreError::FrontierChanged) => {
            return Err(InboxStoreError::SenderAuthorityChanged);
        }
        Err(crate::PeerGovernanceStoreError::InvalidGuard) => {
            return Err(InboxStoreError::SenderAuthorityGuardMismatch);
        }
        Err(crate::PeerGovernanceStoreError::Store(error)) => {
            return Err(InboxStoreError::Store(error));
        }
        Err(_) => return Err(InboxStoreError::SenderAuthorityInvalid),
    }
    let Some(manifest) = authority_guard.current_manifest() else {
        return if allow_absent {
            Ok(())
        } else {
            Err(InboxStoreError::SenderAuthorityUnavailable)
        };
    };
    if authority_guard.refresh_required()
        || manifest.id_body.account_id != peer_account
        || manifest.manifest_id != sender_manifest_id
        || !manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id == sender_device_id
                    && entry.device_generation == sender_device_generation
            })
    {
        return Err(InboxStoreError::SenderAuthorityChanged);
    }
    Ok(())
}

impl<'store> InboxRepository<'store> {
    #[must_use]
    pub const fn new(store: &'store Store) -> Self {
        Self { store }
    }

    #[cfg(test)]
    pub(crate) fn receive<F>(
        &self,
        verified: &VerifiedPacket,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        self.receive_with_hook(verified, build_receipt, |_| Ok(()), |_| Ok(()))
    }

    pub fn receive_from_accepted_contact<F>(
        &self,
        verified: &VerifiedPacket,
        authority_guard: &crate::PeerGovernanceFrontierGuard,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        let envelope = verified.envelope();
        self.receive_with_hook(
            verified,
            build_receipt,
            |write| {
                require_accepted_contact(
                    write,
                    authority_guard,
                    envelope.to_account,
                    envelope.from_account,
                    envelope.sender_manifest_id,
                    envelope.from_device,
                    envelope.from_device_generation,
                )
            },
            |_| Ok(()),
        )
    }

    pub fn receive_from_accepted_contact_with_prepared_authority<F>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedArtifactAuthorityIngress,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        self.receive_with_prepared_authority_hook(
            verified,
            prepared_authority,
            build_receipt,
            |_| Ok(()),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn receive_text_message<F>(
        &self,
        verified: &VerifiedPacket,
        authority_guard: &crate::PeerGovernanceFrontierGuard,
        local_device: &DeviceKeyBundle,
        plaintext: &[u8],
        admitted_at_ms: u64,
        entropy: &mut impl EntropySource,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if local_device.device_id() != verified.receiving_device()
            || local_device.generation() != verified.receiving_device_generation()
        {
            return Err(InboxStoreError::ReceiverMismatch);
        }
        if !verified.matches_plaintext(plaintext) {
            return Err(InboxStoreError::TextMessagePlaintextMismatch);
        }
        let envelope = verified.envelope();
        self.receive_with_kind_hook(
            verified,
            build_receipt,
            |write| {
                require_accepted_contact(
                    write,
                    authority_guard,
                    envelope.to_account,
                    envelope.from_account,
                    envelope.sender_manifest_id,
                    envelope.from_device,
                    envelope.from_device_generation,
                )
            },
            |write, kind| {
                if kind == InboxReceiveKind::NewDelivery {
                    crate::message_archive::insert_in_write(
                        write,
                        local_device,
                        envelope.to_account,
                        LocalMessageDirection::Incoming,
                        envelope,
                        plaintext,
                        admitted_at_ms,
                        entropy,
                    )?;
                }
                Ok(())
            },
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn receive_text_message_with_prepared_authority<F>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedArtifactAuthorityIngress,
        local_device: &DeviceKeyBundle,
        plaintext: &[u8],
        admitted_at_ms: u64,
        entropy: &mut impl EntropySource,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if local_device.device_id() != verified.receiving_device()
            || local_device.generation() != verified.receiving_device_generation()
        {
            return Err(InboxStoreError::ReceiverMismatch);
        }
        if !verified.matches_plaintext(plaintext) {
            return Err(InboxStoreError::TextMessagePlaintextMismatch);
        }
        let envelope = verified.envelope();
        self.receive_with_prepared_authority_kind_hook(
            verified,
            prepared_authority,
            build_receipt,
            |write, kind| {
                if kind == InboxReceiveKind::NewDelivery {
                    crate::message_archive::insert_in_write(
                        write,
                        local_device,
                        envelope.to_account,
                        LocalMessageDirection::Incoming,
                        envelope,
                        plaintext,
                        admitted_at_ms,
                        entropy,
                    )?;
                }
                Ok(())
            },
        )
    }

    pub fn receive_room_join_request<F>(
        &self,
        verified: &VerifiedPacket,
        authority_guard: &crate::PeerGovernanceFrontierGuard,
        plaintext: &[u8],
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if !verified.matches_plaintext(plaintext) {
            return Err(InboxStoreError::RoomJoinPlaintextMismatch);
        }
        let request = decode_canonical_body::<hub_core::room_join::RoomJoinRequest>(plaintext)?;
        let envelope = verified.envelope();
        self.receive_with_hook(
            verified,
            build_receipt,
            |write| {
                require_accepted_contact(
                    write,
                    authority_guard,
                    envelope.to_account,
                    envelope.from_account,
                    envelope.sender_manifest_id,
                    envelope.from_device,
                    envelope.from_device_generation,
                )?;
                crate::room_join_request::insert_in_write(write, envelope, &request)?;
                Ok(())
            },
            |_| Ok(()),
        )
    }

    pub fn receive_room_join_request_with_prepared_authority<F>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedArtifactAuthorityIngress,
        plaintext: &[u8],
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if !verified.matches_plaintext(plaintext) {
            return Err(InboxStoreError::RoomJoinPlaintextMismatch);
        }
        let request = decode_canonical_body::<hub_core::room_join::RoomJoinRequest>(plaintext)?;
        let envelope = verified.envelope();
        self.receive_with_prepared_authority_hook(
            verified,
            prepared_authority,
            build_receipt,
            |write| {
                crate::room_join_request::insert_in_write(write, envelope, &request)?;
                Ok(())
            },
        )
    }

    pub fn receive_room_join_granted<F>(
        &self,
        verified: &VerifiedPacket,
        authority_guard: &crate::PeerGovernanceFrontierGuard,
        plaintext: &[u8],
        received_at_ms: u64,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if !verified.matches_plaintext(plaintext) {
            return Err(InboxStoreError::RoomJoinGrantPlaintextMismatch);
        }
        let grant = decode_canonical_body::<hub_core::room_join::RoomJoinGranted>(plaintext)?;
        let envelope = verified.envelope();
        self.receive_with_kind_hook(
            verified,
            build_receipt,
            |write| {
                require_accepted_contact(
                    write,
                    authority_guard,
                    envelope.to_account,
                    envelope.from_account,
                    envelope.sender_manifest_id,
                    envelope.from_device,
                    envelope.from_device_generation,
                )
            },
            |write, kind| {
                match kind {
                    InboxReceiveKind::NewDelivery => {
                        crate::room_join_grant::insert_incoming_in_write(
                            write,
                            envelope,
                            &grant,
                            received_at_ms,
                        )?;
                    }
                    InboxReceiveKind::DuplicateDelivery => {
                        crate::room_join_grant::assert_duplicate_in_write(write, envelope, &grant)?;
                    }
                }
                Ok(())
            },
        )
    }

    pub fn receive_room_join_granted_with_prepared_authority<F>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedArtifactAuthorityIngress,
        plaintext: &[u8],
        received_at_ms: u64,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if !verified.matches_plaintext(plaintext) {
            return Err(InboxStoreError::RoomJoinGrantPlaintextMismatch);
        }
        let grant = decode_canonical_body::<hub_core::room_join::RoomJoinGranted>(plaintext)?;
        let envelope = verified.envelope();
        self.receive_with_prepared_authority_kind_hook(
            verified,
            prepared_authority,
            build_receipt,
            |write, kind| {
                match kind {
                    InboxReceiveKind::NewDelivery => {
                        crate::room_join_grant::insert_incoming_in_write(
                            write,
                            envelope,
                            &grant,
                            received_at_ms,
                        )?;
                    }
                    InboxReceiveKind::DuplicateDelivery => {
                        crate::room_join_grant::assert_duplicate_in_write(write, envelope, &grant)?;
                    }
                }
                Ok(())
            },
        )
    }

    pub fn receive_room_invite<F>(
        &self,
        verified: &VerifiedPacket,
        authority_guard: &crate::PeerGovernanceFrontierGuard,
        plaintext: &[u8],
        now_ms: u64,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if !verified.matches_plaintext(plaintext) {
            return Err(InboxStoreError::RoomInvitePlaintextMismatch);
        }
        let invite = decode_canonical_body::<hub_core::room_join::RoomInvite>(plaintext)?;
        let envelope = verified.envelope();
        self.receive_with_kind_hook(
            verified,
            build_receipt,
            |write| {
                require_accepted_contact(
                    write,
                    authority_guard,
                    envelope.to_account,
                    envelope.from_account,
                    envelope.sender_manifest_id,
                    envelope.from_device,
                    envelope.from_device_generation,
                )
            },
            |write, kind| {
                if kind == InboxReceiveKind::NewDelivery {
                    crate::room_invite_delivery::insert_incoming_in_write(
                        write, envelope, &invite, now_ms,
                    )?;
                }
                Ok(())
            },
        )
    }

    pub fn receive_room_invite_with_prepared_authority<F>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedArtifactAuthorityIngress,
        plaintext: &[u8],
        now_ms: u64,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if !verified.matches_plaintext(plaintext) {
            return Err(InboxStoreError::RoomInvitePlaintextMismatch);
        }
        let invite = decode_canonical_body::<hub_core::room_join::RoomInvite>(plaintext)?;
        let envelope = verified.envelope();
        self.receive_with_prepared_authority_kind_hook(
            verified,
            prepared_authority,
            build_receipt,
            |write, kind| {
                if kind == InboxReceiveKind::NewDelivery {
                    crate::room_invite_delivery::insert_incoming_in_write(
                        write, envelope, &invite, now_ms,
                    )?;
                }
                Ok(())
            },
        )
    }

    pub fn receive_content_offer<F>(
        &self,
        verified: &VerifiedPacket,
        authority_guard: &crate::PeerGovernanceFrontierGuard,
        plaintext: &[u8],
        now_ms: u64,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if !verified.matches_plaintext(plaintext) {
            return Err(InboxStoreError::ContentOfferPlaintextMismatch);
        }
        let offer = decode_canonical_body::<ContentOffer>(plaintext)?;
        let envelope = verified.envelope();
        if envelope.kind != PacketKind::GENERIC
            || envelope.content_type.as_str() != CONTENT_OFFER_CONTENT_TYPE
            || envelope.schema_version != 1
            || envelope.payload_class != PayloadClass::CONTENT_REF
            || offer.recipient_account != envelope.to_account
            || offer.recipient_manifest_id != envelope.recipient_manifest_id
        {
            return Err(InboxStoreError::InvalidContentOfferCarrier);
        }
        if offer
            .descriptor
            .binding
            .expires_at_ms
            .is_some_and(|expires_at_ms| expires_at_ms <= now_ms)
        {
            return Err(InboxStoreError::ContentOfferExpired);
        }
        self.receive_with_hook(
            verified,
            build_receipt,
            |write| {
                require_accepted_contact(
                    write,
                    authority_guard,
                    envelope.to_account,
                    envelope.from_account,
                    envelope.sender_manifest_id,
                    envelope.from_device,
                    envelope.from_device_generation,
                )
            },
            |write| {
                crate::content_meta::insert_incoming_offer_in_write(
                    write,
                    &offer,
                    envelope.from_account,
                    now_ms,
                )?;
                Ok(())
            },
        )
    }

    pub fn receive_content_offer_with_prepared_authority<F>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedArtifactAuthorityIngress,
        plaintext: &[u8],
        now_ms: u64,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if !verified.matches_plaintext(plaintext) {
            return Err(InboxStoreError::ContentOfferPlaintextMismatch);
        }
        let offer = decode_canonical_body::<ContentOffer>(plaintext)?;
        let envelope = verified.envelope();
        if envelope.kind != PacketKind::GENERIC
            || envelope.content_type.as_str() != CONTENT_OFFER_CONTENT_TYPE
            || envelope.schema_version != 1
            || envelope.payload_class != PayloadClass::CONTENT_REF
            || offer.recipient_account != envelope.to_account
            || offer.recipient_manifest_id != envelope.recipient_manifest_id
        {
            return Err(InboxStoreError::InvalidContentOfferCarrier);
        }
        if offer
            .descriptor
            .binding
            .expires_at_ms
            .is_some_and(|expires_at_ms| expires_at_ms <= now_ms)
        {
            return Err(InboxStoreError::ContentOfferExpired);
        }
        self.receive_with_prepared_authority_hook(
            verified,
            prepared_authority,
            build_receipt,
            |write| {
                crate::content_meta::insert_incoming_offer_in_write(
                    write,
                    &offer,
                    envelope.from_account,
                    now_ms,
                )?;
                Ok(())
            },
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn receive_content_provider_claim<F>(
        &self,
        verified: &VerifiedPacket,
        ingress_authority_guard: &crate::PeerGovernanceFrontierGuard,
        plaintext: &[u8],
        provider_governance: &CompleteGovernance,
        provider_authority_guard: &crate::RoomAccountAuthorityGuard,
        now_ms: u64,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if !verified.matches_plaintext(plaintext) {
            return Err(InboxStoreError::ContentProviderPlaintextMismatch);
        }
        let claim = decode_canonical_body::<ContentProviderClaim>(plaintext)?;
        let envelope = verified.envelope();
        if envelope.kind != PacketKind::GENERIC
            || envelope.content_type.as_str() != CONTENT_PROVIDER_CLAIM_CONTENT_TYPE
            || envelope.schema_version != 1
            || envelope.payload_class != PayloadClass::INLINE
            || claim.unsigned.provider_account_id != envelope.from_account
            || claim.unsigned.provider_device_id != envelope.from_device
            || claim.unsigned.provider_device_generation != envelope.from_device_generation
            || claim.unsigned.audience.contact_account_id != Some(envelope.to_account)
            || claim.unsigned.audience.room_id.is_some()
        {
            return Err(InboxStoreError::InvalidContentProviderCarrier);
        }
        self.receive_with_hook(
            verified,
            build_receipt,
            |write| {
                require_accepted_contact(
                    write,
                    ingress_authority_guard,
                    envelope.to_account,
                    envelope.from_account,
                    envelope.sender_manifest_id,
                    envelope.from_device,
                    envelope.from_device_generation,
                )
            },
            |write| {
                crate::content_provider_store::apply_contact_claim_in_write(
                    write,
                    envelope.to_account,
                    provider_governance,
                    provider_authority_guard,
                    claim,
                    now_ms,
                )?;
                Ok(())
            },
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn receive_content_provider_claim_with_prepared_authority<F>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedArtifactAuthorityIngress,
        plaintext: &[u8],
        now_ms: u64,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if !verified.matches_plaintext(plaintext) {
            return Err(InboxStoreError::ContentProviderPlaintextMismatch);
        }
        let claim = decode_canonical_body::<ContentProviderClaim>(plaintext)?;
        let envelope = verified.envelope();
        if envelope.kind != PacketKind::GENERIC
            || envelope.content_type.as_str() != CONTENT_PROVIDER_CLAIM_CONTENT_TYPE
            || envelope.schema_version != 1
            || envelope.payload_class != PayloadClass::INLINE
            || claim.unsigned.provider_account_id != envelope.from_account
            || claim.unsigned.provider_device_id != envelope.from_device
            || claim.unsigned.provider_device_generation != envelope.from_device_generation
            || claim.unsigned.audience.contact_account_id != Some(envelope.to_account)
            || claim.unsigned.audience.room_id.is_some()
        {
            return Err(InboxStoreError::InvalidContentProviderCarrier);
        }
        let content_authority = prepared_authority.content_authority();
        let provider_authority_guard = content_authority
            .room_authority_guard()
            .ok_or(InboxStoreError::PreparedAuthorityMismatch)?;
        let provider_governance = content_authority.historical_governance();
        let write = durable_write(self.store.database())?;
        require_prepared_sender_authority(self.store, &write, prepared_authority, envelope)?;
        require_accepted_contact_only(&write, envelope.to_account, envelope.from_account)?;
        crate::room_authority_guard::assert_peer_session_in_write(
            &write,
            envelope.to_account,
            envelope.from_account,
            &provider_authority_guard,
        )
        .map_err(crate::ContentProviderStoreError::from)?;
        let outcome =
            self.receive_with_kind_hook_in_write(&write, verified, build_receipt, |write, _| {
                crate::content_provider_store::apply_contact_claim_in_write(
                    write,
                    envelope.to_account,
                    provider_governance,
                    &provider_authority_guard,
                    claim,
                    now_ms,
                )?;
                Ok(())
            })?;
        write.commit().map_err(StoreError::from)?;
        Ok(outcome)
    }

    pub fn receive_content_verified_receipt<F>(
        &self,
        verified: &VerifiedPacket,
        authority_guard: &crate::PeerGovernanceFrontierGuard,
        plaintext: &[u8],
        now_ms: u64,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if !verified.matches_plaintext(plaintext) {
            return Err(InboxStoreError::ContentVerifiedPlaintextMismatch);
        }
        let receipt = decode_canonical_body::<ContentVerifiedReceipt>(plaintext)?;
        let envelope = verified.envelope();
        if envelope.kind != PacketKind::GENERIC
            || envelope.content_type.as_str() != CONTENT_VERIFIED_RECEIPT_CONTENT_TYPE
            || envelope.schema_version != 1
            || envelope.payload_class != PayloadClass::INLINE
        {
            return Err(InboxStoreError::InvalidContentVerifiedCarrier);
        }
        self.receive_with_hook(
            verified,
            build_receipt,
            |write| {
                require_accepted_contact(
                    write,
                    authority_guard,
                    envelope.to_account,
                    envelope.from_account,
                    envelope.sender_manifest_id,
                    envelope.from_device,
                    envelope.from_device_generation,
                )
            },
            |write| {
                crate::content_meta::record_peer_content_verified_in_write(
                    write,
                    &receipt,
                    envelope.from_account,
                    now_ms,
                )?;
                Ok(())
            },
        )
    }

    pub fn receive_content_verified_receipt_with_prepared_authority<F>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedArtifactAuthorityIngress,
        plaintext: &[u8],
        now_ms: u64,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if !verified.matches_plaintext(plaintext) {
            return Err(InboxStoreError::ContentVerifiedPlaintextMismatch);
        }
        let receipt = decode_canonical_body::<ContentVerifiedReceipt>(plaintext)?;
        let envelope = verified.envelope();
        if envelope.kind != PacketKind::GENERIC
            || envelope.content_type.as_str() != CONTENT_VERIFIED_RECEIPT_CONTENT_TYPE
            || envelope.schema_version != 1
            || envelope.payload_class != PayloadClass::INLINE
        {
            return Err(InboxStoreError::InvalidContentVerifiedCarrier);
        }
        self.receive_with_prepared_authority_hook(
            verified,
            prepared_authority,
            build_receipt,
            |write| {
                crate::content_meta::record_peer_content_verified_in_write(
                    write,
                    &receipt,
                    envelope.from_account,
                    now_ms,
                )?;
                Ok(())
            },
        )
    }

    pub fn receive_stream_offer<F>(
        &self,
        verified: &VerifiedPacket,
        authority_guard: &crate::PeerGovernanceFrontierGuard,
        plaintext: &[u8],
        now_ms: u64,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if !verified.matches_plaintext(plaintext) {
            return Err(InboxStoreError::StreamControlPlaintextMismatch);
        }
        let offer = decode_canonical_body::<StreamOffer>(plaintext)?;
        self.receive_stream_control(
            verified,
            authority_guard,
            now_ms,
            crate::stream_session::StreamControl::Offer(&offer),
            build_receipt,
        )
    }

    pub fn receive_stream_offer_with_prepared_authority<F>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedArtifactAuthorityIngress,
        plaintext: &[u8],
        now_ms: u64,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if !verified.matches_plaintext(plaintext) {
            return Err(InboxStoreError::StreamControlPlaintextMismatch);
        }
        let offer = decode_canonical_body::<StreamOffer>(plaintext)?;
        self.receive_stream_control_with_prepared_authority(
            verified,
            prepared_authority,
            now_ms,
            crate::stream_session::StreamControl::Offer(&offer),
            build_receipt,
        )
    }

    pub fn receive_audio_offer<F>(
        &self,
        verified: &VerifiedPacket,
        authority_guard: &crate::PeerGovernanceFrontierGuard,
        plaintext: &[u8],
        now_ms: u64,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if !verified.matches_plaintext(plaintext) {
            return Err(InboxStoreError::AudioControlPlaintextMismatch);
        }
        let control = decode_canonical_body::<AudioOffer>(plaintext)?;
        self.receive_audio_control(
            verified,
            authority_guard,
            now_ms,
            crate::AudioControl::Offer(&control),
            build_receipt,
        )
    }

    pub fn receive_audio_offer_with_prepared_authority<F>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedArtifactAuthorityIngress,
        plaintext: &[u8],
        now_ms: u64,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if !verified.matches_plaintext(plaintext) {
            return Err(InboxStoreError::AudioControlPlaintextMismatch);
        }
        let control = decode_canonical_body::<AudioOffer>(plaintext)?;
        self.receive_audio_control_with_prepared_authority(
            verified,
            prepared_authority,
            now_ms,
            crate::AudioControl::Offer(&control),
            build_receipt,
        )
    }

    pub fn receive_audio_accept<F>(
        &self,
        verified: &VerifiedPacket,
        authority_guard: &crate::PeerGovernanceFrontierGuard,
        plaintext: &[u8],
        now_ms: u64,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if !verified.matches_plaintext(plaintext) {
            return Err(InboxStoreError::AudioControlPlaintextMismatch);
        }
        let control = decode_canonical_body::<AudioAccept>(plaintext)?;
        self.receive_audio_control(
            verified,
            authority_guard,
            now_ms,
            crate::AudioControl::Accept(&control),
            build_receipt,
        )
    }

    pub fn receive_audio_accept_with_prepared_authority<F>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedArtifactAuthorityIngress,
        plaintext: &[u8],
        now_ms: u64,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if !verified.matches_plaintext(plaintext) {
            return Err(InboxStoreError::AudioControlPlaintextMismatch);
        }
        let control = decode_canonical_body::<AudioAccept>(plaintext)?;
        self.receive_audio_control_with_prepared_authority(
            verified,
            prepared_authority,
            now_ms,
            crate::AudioControl::Accept(&control),
            build_receipt,
        )
    }

    pub fn receive_audio_reject<F>(
        &self,
        verified: &VerifiedPacket,
        authority_guard: &crate::PeerGovernanceFrontierGuard,
        plaintext: &[u8],
        now_ms: u64,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if !verified.matches_plaintext(plaintext) {
            return Err(InboxStoreError::AudioControlPlaintextMismatch);
        }
        let control = decode_canonical_body::<AudioReject>(plaintext)?;
        self.receive_audio_control(
            verified,
            authority_guard,
            now_ms,
            crate::AudioControl::Reject(&control),
            build_receipt,
        )
    }

    pub fn receive_audio_reject_with_prepared_authority<F>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedArtifactAuthorityIngress,
        plaintext: &[u8],
        now_ms: u64,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if !verified.matches_plaintext(plaintext) {
            return Err(InboxStoreError::AudioControlPlaintextMismatch);
        }
        let control = decode_canonical_body::<AudioReject>(plaintext)?;
        self.receive_audio_control_with_prepared_authority(
            verified,
            prepared_authority,
            now_ms,
            crate::AudioControl::Reject(&control),
            build_receipt,
        )
    }

    pub fn receive_audio_stop<F>(
        &self,
        verified: &VerifiedPacket,
        authority_guard: &crate::PeerGovernanceFrontierGuard,
        plaintext: &[u8],
        now_ms: u64,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if !verified.matches_plaintext(plaintext) {
            return Err(InboxStoreError::AudioControlPlaintextMismatch);
        }
        let control = decode_canonical_body::<AudioStop>(plaintext)?;
        self.receive_audio_control(
            verified,
            authority_guard,
            now_ms,
            crate::AudioControl::Stop(&control),
            build_receipt,
        )
    }

    pub fn receive_audio_stop_with_prepared_authority<F>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedArtifactAuthorityIngress,
        plaintext: &[u8],
        now_ms: u64,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if !verified.matches_plaintext(plaintext) {
            return Err(InboxStoreError::AudioControlPlaintextMismatch);
        }
        let control = decode_canonical_body::<AudioStop>(plaintext)?;
        self.receive_audio_control_with_prepared_authority(
            verified,
            prepared_authority,
            now_ms,
            crate::AudioControl::Stop(&control),
            build_receipt,
        )
    }

    fn receive_audio_control<F>(
        &self,
        verified: &VerifiedPacket,
        authority_guard: &crate::PeerGovernanceFrontierGuard,
        now_ms: u64,
        control: crate::AudioControl<'_>,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if control.expires_at_ms() <= now_ms {
            return Err(InboxStoreError::AudioControlExpired);
        }
        let envelope = verified.envelope();
        self.receive_with_hook(
            verified,
            build_receipt,
            |write| {
                require_accepted_contact(
                    write,
                    authority_guard,
                    envelope.to_account,
                    envelope.from_account,
                    envelope.sender_manifest_id,
                    envelope.from_device,
                    envelope.from_device_generation,
                )
            },
            |write| {
                crate::audio_session::record_control_in_write(
                    write,
                    envelope.to_account,
                    envelope,
                    control,
                )?;
                Ok(())
            },
        )
    }

    fn receive_audio_control_with_prepared_authority<F>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedArtifactAuthorityIngress,
        now_ms: u64,
        control: crate::AudioControl<'_>,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if control.expires_at_ms() <= now_ms {
            return Err(InboxStoreError::AudioControlExpired);
        }
        let envelope = verified.envelope();
        self.receive_with_prepared_authority_hook(
            verified,
            prepared_authority,
            build_receipt,
            |write| {
                crate::audio_session::record_control_in_write(
                    write,
                    envelope.to_account,
                    envelope,
                    control,
                )?;
                Ok(())
            },
        )
    }

    pub fn receive_stream_accept<F>(
        &self,
        verified: &VerifiedPacket,
        authority_guard: &crate::PeerGovernanceFrontierGuard,
        plaintext: &[u8],
        now_ms: u64,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if !verified.matches_plaintext(plaintext) {
            return Err(InboxStoreError::StreamControlPlaintextMismatch);
        }
        let accept = decode_canonical_body::<StreamAccept>(plaintext)?;
        self.receive_stream_control(
            verified,
            authority_guard,
            now_ms,
            crate::stream_session::StreamControl::Accept(&accept),
            build_receipt,
        )
    }

    pub fn receive_stream_accept_with_prepared_authority<F>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedArtifactAuthorityIngress,
        plaintext: &[u8],
        now_ms: u64,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if !verified.matches_plaintext(plaintext) {
            return Err(InboxStoreError::StreamControlPlaintextMismatch);
        }
        let accept = decode_canonical_body::<StreamAccept>(plaintext)?;
        self.receive_stream_control_with_prepared_authority(
            verified,
            prepared_authority,
            now_ms,
            crate::stream_session::StreamControl::Accept(&accept),
            build_receipt,
        )
    }

    pub fn receive_stream_reject<F>(
        &self,
        verified: &VerifiedPacket,
        authority_guard: &crate::PeerGovernanceFrontierGuard,
        plaintext: &[u8],
        now_ms: u64,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if !verified.matches_plaintext(plaintext) {
            return Err(InboxStoreError::StreamControlPlaintextMismatch);
        }
        let reject = decode_canonical_body::<StreamReject>(plaintext)?;
        self.receive_stream_control(
            verified,
            authority_guard,
            now_ms,
            crate::stream_session::StreamControl::Reject(&reject),
            build_receipt,
        )
    }

    pub fn receive_stream_reject_with_prepared_authority<F>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedArtifactAuthorityIngress,
        plaintext: &[u8],
        now_ms: u64,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if !verified.matches_plaintext(plaintext) {
            return Err(InboxStoreError::StreamControlPlaintextMismatch);
        }
        let reject = decode_canonical_body::<StreamReject>(plaintext)?;
        self.receive_stream_control_with_prepared_authority(
            verified,
            prepared_authority,
            now_ms,
            crate::stream_session::StreamControl::Reject(&reject),
            build_receipt,
        )
    }

    pub fn receive_stream_stop<F>(
        &self,
        verified: &VerifiedPacket,
        authority_guard: &crate::PeerGovernanceFrontierGuard,
        plaintext: &[u8],
        now_ms: u64,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if !verified.matches_plaintext(plaintext) {
            return Err(InboxStoreError::StreamControlPlaintextMismatch);
        }
        let stop = decode_canonical_body::<StreamStop>(plaintext)?;
        self.receive_stream_control(
            verified,
            authority_guard,
            now_ms,
            crate::stream_session::StreamControl::Stop(&stop),
            build_receipt,
        )
    }

    pub fn receive_stream_stop_with_prepared_authority<F>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedArtifactAuthorityIngress,
        plaintext: &[u8],
        now_ms: u64,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if !verified.matches_plaintext(plaintext) {
            return Err(InboxStoreError::StreamControlPlaintextMismatch);
        }
        let stop = decode_canonical_body::<StreamStop>(plaintext)?;
        self.receive_stream_control_with_prepared_authority(
            verified,
            prepared_authority,
            now_ms,
            crate::stream_session::StreamControl::Stop(&stop),
            build_receipt,
        )
    }

    fn receive_stream_control<F>(
        &self,
        verified: &VerifiedPacket,
        authority_guard: &crate::PeerGovernanceFrontierGuard,
        now_ms: u64,
        control: crate::stream_session::StreamControl<'_>,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if control.expires_at_ms() <= now_ms {
            return Err(InboxStoreError::StreamControlExpired);
        }
        let envelope = verified.envelope();
        self.receive_with_hook(
            verified,
            build_receipt,
            |write| {
                require_accepted_contact(
                    write,
                    authority_guard,
                    envelope.to_account,
                    envelope.from_account,
                    envelope.sender_manifest_id,
                    envelope.from_device,
                    envelope.from_device_generation,
                )
            },
            |write| {
                crate::stream_session::record_control_in_write(
                    write,
                    envelope.to_account,
                    envelope,
                    control,
                )?;
                Ok(())
            },
        )
    }

    fn receive_stream_control_with_prepared_authority<F>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedArtifactAuthorityIngress,
        now_ms: u64,
        control: crate::stream_session::StreamControl<'_>,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        if control.expires_at_ms() <= now_ms {
            return Err(InboxStoreError::StreamControlExpired);
        }
        let envelope = verified.envelope();
        self.receive_with_prepared_authority_hook(
            verified,
            prepared_authority,
            build_receipt,
            |write| {
                crate::stream_session::record_control_in_write(
                    write,
                    envelope.to_account,
                    envelope,
                    control,
                )?;
                Ok(())
            },
        )
    }

    pub(crate) fn receive_with_hook<F, P, H>(
        &self,
        verified: &VerifiedPacket,
        build_receipt: F,
        precondition: P,
        hook: H,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
        P: FnOnce(&WriteTransaction) -> Result<(), InboxStoreError>,
        H: FnOnce(&WriteTransaction) -> Result<(), InboxStoreError>,
    {
        self.receive_with_kind_hook(verified, build_receipt, precondition, |write, _| {
            hook(write)
        })
    }

    fn receive_with_prepared_authority_hook<F, H>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedArtifactAuthorityIngress,
        build_receipt: F,
        hook: H,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
        H: FnOnce(&WriteTransaction) -> Result<(), InboxStoreError>,
    {
        self.receive_with_prepared_authority_kind_hook(
            verified,
            prepared_authority,
            build_receipt,
            |write, _| hook(write),
        )
    }

    fn receive_with_prepared_authority_kind_hook<F, H>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedArtifactAuthorityIngress,
        build_receipt: F,
        hook: H,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
        H: FnOnce(&WriteTransaction, InboxReceiveKind) -> Result<(), InboxStoreError>,
    {
        let write = durable_write(self.store.database())?;
        require_prepared_sender_authority(
            self.store,
            &write,
            prepared_authority,
            verified.envelope(),
        )?;
        require_accepted_contact_only(
            &write,
            verified.envelope().to_account,
            verified.envelope().from_account,
        )?;
        let outcome =
            self.receive_with_kind_hook_in_write(&write, verified, build_receipt, hook)?;
        write.commit().map_err(StoreError::from)?;
        Ok(outcome)
    }

    pub(crate) fn receive_existing_with_precondition<P>(
        &self,
        verified: &VerifiedPacket,
        precondition: P,
    ) -> Result<Option<InboxReceiveOutcome>, InboxStoreError>
    where
        P: FnOnce(&WriteTransaction) -> Result<(), InboxStoreError>,
    {
        let receiver = InboxReceiverSelector {
            account_id: verified.receiver_account(),
            device_id: verified.receiving_device(),
            device_generation: verified.receiving_device_generation(),
        };
        let envelope = verified.envelope();
        validate_receiver(envelope, receiver)?;
        let packet_key = packet_key(envelope.packet_id);
        let write = durable_write(self.store.database())?;
        precondition(&write)?;
        let existing = {
            let inbox = write.open_table(schema::INBOX).map_err(StoreError::from)?;
            inbox
                .get(packet_key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| decode_inbox_record(value.value()))
                .transpose()?
        };
        let Some(record) = existing else {
            return Ok(None);
        };
        if &record.envelope != envelope {
            return Err(InboxStoreError::PacketConflict);
        }
        validate_receipt(envelope, receiver, None, &record.receipt)?;
        repair_receipt_index(&write, envelope.packet_id, &record.receipt)?;
        write.commit().map_err(StoreError::from)?;
        Ok(Some(InboxReceiveOutcome {
            receipt: record.receipt,
            kind: InboxReceiveKind::DuplicateDelivery,
        }))
    }

    pub(super) fn receive_with_kind_hook<F, P, H>(
        &self,
        verified: &VerifiedPacket,
        build_receipt: F,
        precondition: P,
        hook: H,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
        P: FnOnce(&WriteTransaction) -> Result<(), InboxStoreError>,
        H: FnOnce(&WriteTransaction, InboxReceiveKind) -> Result<(), InboxStoreError>,
    {
        let write = durable_write(self.store.database())?;
        precondition(&write)?;
        let outcome =
            self.receive_with_kind_hook_in_write(&write, verified, build_receipt, hook)?;
        write.commit().map_err(StoreError::from)?;
        Ok(outcome)
    }

    pub(crate) fn receive_with_kind_hook_in_write<F, H>(
        &self,
        write: &WriteTransaction,
        verified: &VerifiedPacket,
        build_receipt: F,
        hook: H,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
        H: FnOnce(&WriteTransaction, InboxReceiveKind) -> Result<(), InboxStoreError>,
    {
        let receiver = InboxReceiverSelector {
            account_id: verified.receiver_account(),
            device_id: verified.receiving_device(),
            device_generation: verified.receiving_device_generation(),
        };
        let envelope = verified.envelope();
        validate_receiver(envelope, receiver)?;
        let canonical_envelope = encode_canonical_body(envelope)?;
        let packet_key = packet_key(envelope.packet_id);
        let existing = {
            let inbox = write.open_table(schema::INBOX).map_err(StoreError::from)?;
            inbox
                .get(packet_key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| decode_inbox_record(value.value()))
                .transpose()?
        };
        if let Some(record) = existing {
            if &record.envelope != envelope {
                return Err(InboxStoreError::PacketConflict);
            }
            validate_receipt(envelope, receiver, None, &record.receipt)?;
            repair_receipt_index(&write, envelope.packet_id, &record.receipt)?;
            return Ok(InboxReceiveOutcome {
                receipt: record.receipt,
                kind: InboxReceiveKind::DuplicateDelivery,
            });
        }

        let sender = sender_selector(envelope);
        let sequence_key = replay_binding_key(sender, envelope.packet_seq);
        let existing_sequence = {
            let bindings = write
                .open_table(schema::REPLAY_BINDINGS)
                .map_err(StoreError::from)?;
            bindings
                .get(sequence_key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| decode_packet_binding(value.value()))
                .transpose()?
        };
        let packet_binding = packet_binding(envelope);
        if let Some(existing_binding) = existing_sequence {
            if existing_binding != packet_binding {
                return Err(InboxStoreError::ReplayConflict);
            }
            if let Some(receipt) = lookup_indexed_receipt(&write, envelope.packet_id)? {
                validate_receipt(envelope, receiver, None, &receipt)?;
                return Ok(InboxReceiveOutcome {
                    receipt,
                    kind: InboxReceiveKind::DuplicateDelivery,
                });
            }
            let receipt_seq = allocate_receipt_sequence(&write, receiver)?;
            let verified_receipt = build_receipt(InboxReceiveContext {
                envelope,
                receipt_seq,
            })?;
            let receipt = verified_receipt.into_inner();
            validate_receipt(envelope, receiver, Some(receipt_seq), &receipt)?;
            persist_receipt(&write, envelope.packet_id, &receipt)?;
            return Ok(InboxReceiveOutcome {
                receipt,
                kind: InboxReceiveKind::DuplicateDelivery,
            });
        }

        let delivery_key = delivery_key(envelope.delivery_id);
        let prior_delivery = {
            let inbox = write.open_table(schema::INBOX).map_err(StoreError::from)?;
            inbox
                .get(delivery_key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| decode_delivery_binding(value.value()))
                .transpose()?
        };
        let expected_delivery = DeliveryBinding {
            sender,
            recipient_account: envelope.to_account,
        };
        if prior_delivery.is_some_and(|prior| prior != expected_delivery) {
            return Err(InboxStoreError::DeliveryConflict);
        }

        let replay = prepare_replay_update(&write, envelope, packet_binding)?;
        let kind = if prior_delivery.is_some() {
            InboxReceiveKind::DuplicateDelivery
        } else {
            InboxReceiveKind::NewDelivery
        };
        let receipt_seq = allocate_receipt_sequence(&write, receiver)?;
        let verified_receipt = build_receipt(InboxReceiveContext {
            envelope,
            receipt_seq,
        })?;
        let receipt = verified_receipt.into_inner();
        validate_receipt(envelope, receiver, Some(receipt_seq), &receipt)?;

        let canonical_receipt = encode_canonical_body(&receipt)?;
        let complete = encode_inbox_record(
            &canonical_envelope,
            &canonical_receipt,
            if kind == InboxReceiveKind::DuplicateDelivery {
                ProcessingState::Processed
            } else {
                ProcessingState::Pending
            },
        )?;
        let encoded_receipt = encode_receipt_bytes(&canonical_receipt)?;
        let delivery_bytes = if prior_delivery.is_none() {
            DELIVERY_BINDING_BYTES as u64
        } else {
            0
        };
        enforce_inbox_quota(
            &write,
            1,
            complete.len() as u64 + encoded_receipt.len() as u64 + delivery_bytes,
        )?;
        enforce_replay_quota(
            &write,
            replay_key(sender).as_slice(),
            encode_replay(&replay)?.len() as u64,
            true,
        )?;

        {
            let mut inbox = write.open_table(schema::INBOX).map_err(StoreError::from)?;
            inbox
                .insert(packet_key.as_slice(), complete.as_slice())
                .map_err(StoreError::from)?;
            if prior_delivery.is_none() {
                let encoded = encode_delivery_binding(expected_delivery);
                inbox
                    .insert(delivery_key.as_slice(), encoded.as_slice())
                    .map_err(StoreError::from)?;
            }
        }
        {
            let encoded = encode_packet_binding(packet_binding);
            let mut bindings = write
                .open_table(schema::REPLAY_BINDINGS)
                .map_err(StoreError::from)?;
            bindings
                .insert(sequence_key.as_slice(), encoded.as_slice())
                .map_err(StoreError::from)?;
        }
        {
            let encoded = encode_replay(&replay)?;
            let key = replay_key(sender);
            let mut states = write.open_table(schema::REPLAY).map_err(StoreError::from)?;
            states
                .insert(key.as_slice(), encoded.as_slice())
                .map_err(StoreError::from)?;
        }
        persist_receipt_bytes(&write, envelope.packet_id, &encoded_receipt)?;
        crate::activity_publication::insert_incoming_in_write(
            &write,
            crate::ActivityPublicationSelector {
                account_id: receiver.account_id,
                device_id: receiver.device_id,
                device_generation: receiver.device_generation,
            },
            envelope,
            &receipt,
        )?;
        hook(&write, kind)?;
        Ok(InboxReceiveOutcome { receipt, kind })
    }

    pub fn lookup_receipt(&self, packet_id: PacketId) -> Result<Option<Receipt>, InboxStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let receipts = read
            .open_table(schema::INBOX_RECEIPTS)
            .map_err(StoreError::from)?;
        receipts
            .get(packet_id.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_receipt(value.value()))
            .transpose()
    }

    pub fn lookup_packet(
        &self,
        packet_id: PacketId,
    ) -> Result<Option<PacketEnvelope>, InboxStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let inbox = read.open_table(schema::INBOX).map_err(StoreError::from)?;
        let key = packet_key(packet_id);
        inbox
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_inbox_record(value.value()).map(|record| record.envelope))
            .transpose()
    }

    pub fn replay_snapshot(
        &self,
        account_id: AccountId,
        device_id: DeviceId,
        device_generation: u32,
    ) -> Result<Option<ReplaySnapshot>, InboxStoreError> {
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let replay = read.open_table(schema::REPLAY).map_err(StoreError::from)?;
        let key = replay_key(SenderSelector {
            account_id,
            device_id,
            device_generation,
        });
        replay
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| {
                let state = decode_replay(value.value())?;
                Ok(ReplaySnapshot {
                    highest_seen: state.highest_seen,
                    binding_count: state.binding_count,
                })
            })
            .transpose()
    }

    pub fn claim_pending_processing(
        &self,
        now_ms: u64,
        lease_until_ms: u64,
        limit: usize,
    ) -> Result<Vec<InboxProcessingClaim>, InboxStoreError> {
        if !(1..=100).contains(&limit) {
            return Err(InboxStoreError::InvalidQueryLimit);
        }
        if lease_until_ms <= now_ms {
            return Err(InboxStoreError::InvalidProcessingLease);
        }
        let write = durable_write(self.store.database())?;
        let claims = {
            let mut inbox = write.open_table(schema::INBOX).map_err(StoreError::from)?;
            let mut candidates = Vec::with_capacity(limit);
            for entry in inbox.iter().map_err(StoreError::from)? {
                let (key, value) = entry.map_err(StoreError::from)?;
                if key.value().first() != Some(&PACKET_KEY_PREFIX) {
                    continue;
                }
                let record = decode_inbox_record(value.value())?;
                let prior_generation = match record.processing {
                    ProcessingState::Pending => 0,
                    ProcessingState::Claimed {
                        generation,
                        lease_until_ms,
                    } if lease_until_ms <= now_ms => generation,
                    ProcessingState::Claimed { .. } | ProcessingState::Processed => continue,
                };
                candidates.push((key.value().to_vec(), record, prior_generation));
                if candidates.len() == limit {
                    break;
                }
            }
            let mut claims = Vec::with_capacity(candidates.len());
            for (key, record, prior_generation) in candidates {
                let generation = prior_generation
                    .checked_add(1)
                    .ok_or(InboxStoreError::ProcessingClaimExhausted)?;
                let envelope = encode_canonical_body(&record.envelope)?;
                let receipt = encode_canonical_body(&record.receipt)?;
                let encoded = encode_inbox_record(
                    &envelope,
                    &receipt,
                    ProcessingState::Claimed {
                        generation,
                        lease_until_ms,
                    },
                )?;
                inbox
                    .insert(key.as_slice(), encoded.as_slice())
                    .map_err(StoreError::from)?;
                claims.push(InboxProcessingClaim {
                    envelope: record.envelope,
                    claim_generation: generation,
                    lease_until_ms,
                });
            }
            claims
        };
        write.commit().map_err(StoreError::from)?;
        Ok(claims)
    }

    pub fn mark_processed(
        &self,
        packet_id: PacketId,
        claim_generation: u64,
    ) -> Result<bool, InboxStoreError> {
        let key = packet_key(packet_id);
        let write = durable_write(self.store.database())?;
        let updated = {
            let mut inbox = write.open_table(schema::INBOX).map_err(StoreError::from)?;
            let Some(bytes) = inbox
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| value.value().to_vec())
            else {
                return Ok(false);
            };
            let record = decode_inbox_record(&bytes)?;
            if matches!(
                record.processing,
                ProcessingState::Claimed { generation, .. } if generation == claim_generation
            ) {
                let envelope = encode_canonical_body(&record.envelope)?;
                let receipt = encode_canonical_body(&record.receipt)?;
                let encoded = encode_inbox_record(&envelope, &receipt, ProcessingState::Processed)?;
                inbox
                    .insert(key.as_slice(), encoded.as_slice())
                    .map_err(StoreError::from)?;
                true
            } else {
                false
            }
        };
        write.commit().map_err(StoreError::from)?;
        Ok(updated)
    }

    pub fn compact_payloads_through(
        &self,
        account_id: AccountId,
        device_id: DeviceId,
        device_generation: u32,
        packet_seq: u64,
    ) -> Result<u64, InboxStoreError> {
        let sender = SenderSelector {
            account_id,
            device_id,
            device_generation,
        };
        let write = durable_write(self.store.database())?;
        let keys = {
            let inbox = write.open_table(schema::INBOX).map_err(StoreError::from)?;
            let mut keys = Vec::new();
            for entry in inbox.iter().map_err(StoreError::from)? {
                let (key, value) = entry.map_err(StoreError::from)?;
                if key.value().first() != Some(&PACKET_KEY_PREFIX) {
                    continue;
                }
                let record = decode_inbox_record(value.value())?;
                if sender_selector(&record.envelope) == sender
                    && record.envelope.packet_seq <= packet_seq
                    && record.processing == ProcessingState::Processed
                {
                    keys.push(key.value().to_vec());
                }
            }
            keys
        };
        let removed = u64::try_from(keys.len()).map_err(|_| InboxStoreError::CountQuotaExceeded)?;
        {
            let mut inbox = write.open_table(schema::INBOX).map_err(StoreError::from)?;
            for key in keys {
                inbox.remove(key.as_slice()).map_err(StoreError::from)?;
            }
        }
        write.commit().map_err(StoreError::from)?;
        Ok(removed)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum InboxStoreError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("inbox canonical encoding failed: {0}")]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error(transparent)]
    Relationship(#[from] crate::RelationshipStoreError),
    #[error(transparent)]
    ActivityPublication(#[from] crate::ActivityPublicationStoreError),
    #[error(transparent)]
    RoomJoinRequest(#[from] crate::RoomJoinRequestStoreError),
    #[error(transparent)]
    RoomJoinGrant(#[from] crate::RoomJoinGrantStoreError),
    #[error(transparent)]
    RoomInviteDelivery(#[from] crate::RoomInviteDeliveryStoreError),
    #[error(transparent)]
    ContentTransfer(#[from] crate::ContentTransferStoreError),
    #[error(transparent)]
    ContentProvider(#[from] crate::ContentProviderStoreError),
    #[error(transparent)]
    StreamSession(#[from] crate::StreamSessionStoreError),
    #[error(transparent)]
    AudioSession(#[from] crate::AudioSessionStoreError),
    #[error(transparent)]
    MessageArchive(#[from] crate::MessageArchiveStoreError),
    #[error("packet id is already bound to different envelope bytes")]
    PacketConflict,
    #[error("delivery id is already bound to a different sender or recipient")]
    DeliveryConflict,
    #[error("sender sequence is already bound to a different packet/delivery/revision")]
    ReplayConflict,
    #[error("receiver selector does not match packet direction")]
    ReceiverMismatch,
    #[error("receipt does not match persisted packet, direction, receiver, or sequence")]
    ReceiptMismatch,
    #[error("receipt sequence allocator is exhausted")]
    ReceiptSequenceExhausted,
    #[error("inbox packet count quota exceeded")]
    CountQuotaExceeded,
    #[error("inbox byte quota exceeded")]
    ByteQuotaExceeded,
    #[error("replay sender count quota exceeded")]
    ReplayCountQuotaExceeded,
    #[error("replay binding count quota exceeded")]
    ReplayBindingQuotaExceeded,
    #[error("replay byte quota exceeded")]
    ReplayByteQuotaExceeded,
    #[error("inbox query limit is outside 1..=100")]
    InvalidQueryLimit,
    #[error("inbox processing lease must end after now")]
    InvalidProcessingLease,
    #[error("inbox processing claim generation is exhausted")]
    ProcessingClaimExhausted,
    #[error("inbox storage is corrupt: {0}")]
    Corrupt(&'static str),
    #[error("current account view is unavailable for friend packet admission")]
    AccountViewUnavailable,
    #[error("current account view is invalid for friend packet admission")]
    InvalidAccountView,
    #[error("generic friend packet sender is not an Accepted contact")]
    ContactNotAccepted,
    #[error("current sender authority is unavailable for friend packet admission")]
    SenderAuthorityUnavailable,
    #[error("current sender authority is invalid for friend packet admission")]
    SenderAuthorityInvalid,
    #[error("peer-governance guard does not match friend packet direction")]
    SenderAuthorityGuardMismatch,
    #[error("peer authority changed before friend packet admission committed")]
    SenderAuthorityChanged,
    #[error("friend packet sender manifest is older than locally trusted authority")]
    SenderManifestStale,
    #[error("prepared artifact authority has no current sender manifest")]
    PreparedAuthorityUnavailable,
    #[error("prepared artifact authority does not match friend packet")]
    PreparedAuthorityMismatch,
    #[error("prepared artifact authority does not preserve sender stable-device authority")]
    PreparedAuthoritySignerChanged,
    #[error("prepared artifact authority changed before friend packet admission committed")]
    PreparedAuthorityCasChanged,
    #[error(transparent)]
    PreparedAuthorityDelta(crate::PeerGovernanceDeltaApplyError),
    #[error("text message plaintext does not match verified packet")]
    TextMessagePlaintextMismatch,
    #[error("room join request plaintext does not match verified packet")]
    RoomJoinPlaintextMismatch,
    #[error("room join grant plaintext does not match verified packet")]
    RoomJoinGrantPlaintextMismatch,
    #[error("room invite plaintext does not match verified packet")]
    RoomInvitePlaintextMismatch,
    #[error("content offer plaintext does not match verified packet")]
    ContentOfferPlaintextMismatch,
    #[error("content offer carrier does not match its signed packet")]
    InvalidContentOfferCarrier,
    #[error("content offer is expired")]
    ContentOfferExpired,
    #[error("content provider claim plaintext does not match verified packet")]
    ContentProviderPlaintextMismatch,
    #[error("content provider claim carrier does not match its signed packet")]
    InvalidContentProviderCarrier,
    #[error("content-verified receipt plaintext does not match verified packet")]
    ContentVerifiedPlaintextMismatch,
    #[error("content-verified receipt carrier does not match its signed packet")]
    InvalidContentVerifiedCarrier,
    #[error("stream control plaintext does not match verified packet")]
    StreamControlPlaintextMismatch,
    #[error("stream control is expired")]
    StreamControlExpired,
    #[error("audio control plaintext does not match verified packet payload")]
    AudioControlPlaintextMismatch,
    #[error("audio control is expired")]
    AudioControlExpired,
}
