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
use redb::{ReadableDatabase, ReadableTable, WriteTransaction};

use crate::{Store, StoreError, schema};

use super::{
    codec::*,
    compaction_index::{
        compaction_index_key, decode_compaction_index_key, decode_compaction_index_value,
        encode_compaction_index_value, insert_compaction_row_in_write,
    },
    persistence::*,
    processing_index::{
        ProcessingCursor, ProcessingIndexValue, ProcessingLane, decode_processing_index_key,
        decode_processing_index_value, encode_processing_index_value, is_processing_cursor_key,
        load_processing_cursor_in_write, processing_index_key, processing_index_through_key,
        store_processing_cursor_in_write,
    },
    replay_usage::store_usage_in_write as store_replay_usage_in_write,
    usage::{
        InboxCapacityClass, apply_usage_delta, enforce_usage_limits, load_usage_in_write,
        store_usage_in_write,
    },
};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InboxReceiveDisposition {
    Pending,
    Processed,
}

impl InboxReceiveDisposition {
    pub(super) const fn capacity_class(self) -> InboxCapacityClass {
        match self {
            Self::Pending => InboxCapacityClass::Opaque,
            Self::Processed => InboxCapacityClass::Typed,
        }
    }
}

#[derive(Clone, Debug)]
struct ProcessingCandidate {
    old_index_key: Vec<u8>,
    packet_id: PacketId,
    record: InboxRecord,
    prior_generation: u64,
    prior_bytes: u64,
    lane: ProcessingLane,
}

fn load_processing_candidate(
    inbox: &impl ReadableTable<&'static [u8], &'static [u8]>,
    index_key: &[u8],
    index_value: &[u8],
    lane: ProcessingLane,
    now_ms: u64,
) -> Result<ProcessingCandidate, InboxStoreError> {
    let (ready_at_ms, packet_id) = decode_processing_index_key(index_key)?;
    let index_value = decode_processing_index_value(index_value)?;
    let packet_key = packet_key(packet_id);
    let bytes = inbox
        .get(packet_key.as_slice())
        .map_err(StoreError::from)?
        .ok_or(InboxStoreError::Corrupt(
            "inbox processing index packet is missing",
        ))?
        .value()
        .to_vec();
    let record = decode_inbox_record(&bytes)?;
    if record.envelope.packet_id != packet_id {
        return Err(InboxStoreError::Corrupt(
            "inbox processing index packet id disagrees",
        ));
    }
    let prior_generation = match (lane, record.processing) {
        (ProcessingLane::Pending, ProcessingState::Pending)
            if ready_at_ms == 0 && index_value.claim_generation == 0 =>
        {
            0
        }
        (
            ProcessingLane::ExpiredClaimed,
            ProcessingState::Claimed {
                generation,
                lease_until_ms,
            },
        ) if generation == index_value.claim_generation
            && lease_until_ms == ready_at_ms
            && lease_until_ms > 0
            && lease_until_ms <= now_ms =>
        {
            generation
        }
        (_, ProcessingState::Processed) => {
            return Err(InboxStoreError::Corrupt(
                "processed inbox packet has processing index row",
            ));
        }
        _ => {
            return Err(InboxStoreError::Corrupt(
                "inbox processing index disagrees with packet state",
            ));
        }
    };
    Ok(ProcessingCandidate {
        old_index_key: index_key.to_vec(),
        packet_id,
        record,
        prior_generation,
        prior_bytes: u64::try_from(bytes.len()).map_err(|_| InboxStoreError::ByteQuotaExceeded)?,
        lane,
    })
}

pub struct InboxRepository<'store> {
    store: &'store Store,
}

trait InboxPacketEvidence {
    fn envelope(&self) -> &PacketEnvelope;
    fn receiver_selector(&self) -> InboxReceiverSelector;
}

impl InboxPacketEvidence for VerifiedPacket {
    fn envelope(&self) -> &PacketEnvelope {
        self.envelope()
    }

    fn receiver_selector(&self) -> InboxReceiverSelector {
        InboxReceiverSelector {
            account_id: self.receiver_account(),
            device_id: self.receiving_device(),
            device_generation: self.receiving_device_generation(),
        }
    }
}

trait InboxReceiptEvidence {
    fn into_receipt(self) -> Receipt;
}

impl InboxReceiptEvidence for VerifiedReceipt {
    fn into_receipt(self) -> Receipt {
        self.into_inner()
    }
}

#[cfg(test)]
struct TestVerifiedPacket {
    envelope: PacketEnvelope,
    receiver: InboxReceiverSelector,
}

#[cfg(test)]
impl InboxPacketEvidence for TestVerifiedPacket {
    fn envelope(&self) -> &PacketEnvelope {
        &self.envelope
    }

    fn receiver_selector(&self) -> InboxReceiverSelector {
        self.receiver
    }
}

#[cfg(test)]
struct TestVerifiedReceipt(Receipt);

#[cfg(test)]
impl InboxReceiptEvidence for TestVerifiedReceipt {
    fn into_receipt(self) -> Receipt {
        self.0
    }
}

#[cfg(test)]
pub(super) struct TestPreverifiedInboxItem {
    pub(super) envelope: PacketEnvelope,
    pub(super) receiver_account: AccountId,
    pub(super) receiver_device: DeviceId,
    pub(super) receiver_device_generation: u32,
    pub(super) receipt: Receipt,
    pub(super) disposition: InboxReceiveDisposition,
}

#[cfg(test)]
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

fn validate_prepared_sender_authority(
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
        let write = durable_write(self.store.database())?;
        let outcome = self.receive_with_kind_hook_in_write_with_disposition(
            &write,
            verified,
            build_receipt,
            InboxReceiveDisposition::Pending,
            |_, _| Ok(()),
        )?;
        write.commit().map_err(StoreError::from)?;
        Ok(outcome)
    }

    #[cfg(test)]
    pub(super) fn receive_preverified_batch_for_test(
        &self,
        items: Vec<TestPreverifiedInboxItem>,
        effect_hook: &dyn Fn(
            &WriteTransaction,
            InboxReceiveKind,
            InboxReceiveDisposition,
        ) -> Result<(), InboxStoreError>,
    ) -> Result<Vec<InboxReceiveOutcome>, InboxStoreError> {
        if items.is_empty() || items.len() > 100 {
            return Err(InboxStoreError::InvalidQueryLimit);
        }
        let write = durable_write(self.store.database())?;
        let mut outcomes = Vec::with_capacity(items.len());
        for item in items {
            let TestPreverifiedInboxItem {
                envelope,
                receiver_account,
                receiver_device,
                receiver_device_generation,
                receipt,
                disposition,
            } = item;
            let verified = TestVerifiedPacket {
                envelope,
                receiver: InboxReceiverSelector {
                    account_id: receiver_account,
                    device_id: receiver_device,
                    device_generation: receiver_device_generation,
                },
            };
            let outcome = self.receive_with_kind_effect_in_write_with_disposition(
                &write,
                &verified,
                |_| Ok(TestVerifiedReceipt(receipt)),
                disposition,
                |_, _| Ok(()),
                |write, kind, ()| {
                    if kind == InboxReceiveKind::NewDelivery {
                        effect_hook(write, kind, disposition)?;
                    }
                    Ok(())
                },
            )?;
            outcomes.push(outcome);
        }
        write.commit().map_err(StoreError::from)?;
        Ok(outcomes)
    }

    pub fn receive_from_accepted_contact_with_prepared_accepted_artifact_ingress<F>(
        &self,
        verified: &VerifiedPacket,
        prepared: &crate::PreparedAcceptedArtifactIngress,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        self.receive_from_accepted_contact_with_prepared_accepted_artifact_ingress_with_expected_receipt(
            verified,
            prepared,
            None,
            build_receipt,
        )
    }

    pub fn receive_authoritative_duplicate_with_prepared_accepted_artifact_ingress(
        &self,
        verified: &VerifiedPacket,
        prepared: &crate::PreparedAcceptedArtifactIngress,
        expected: &VerifiedReceipt,
    ) -> Result<InboxReceiveOutcome, InboxStoreError> {
        self.receive_from_accepted_contact_with_prepared_accepted_artifact_ingress_with_expected_receipt(
            verified,
            prepared,
            Some(expected.receipt()),
            |_| Err(InboxStoreError::PreparedReceiptStateChanged),
        )
    }

    fn receive_from_accepted_contact_with_prepared_accepted_artifact_ingress_with_expected_receipt<
        F,
    >(
        &self,
        verified: &VerifiedPacket,
        prepared: &crate::PreparedAcceptedArtifactIngress,
        expected_receipt: Option<&Receipt>,
        build_receipt: F,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
    {
        validate_prepared_sender_authority(prepared.authority(), verified.envelope())?;
        let write = durable_write(self.store.database())?;
        crate::account_view::check_prepared_accepted_artifact_ingress_in_write(
            &write,
            prepared,
            verified.envelope().to_account,
            verified.envelope().from_account,
            verified.envelope().packet_id,
        )?;
        match self
            .store
            .peer_governance()
            .apply_prepared_artifact_authority_in_write(
                &write,
                prepared.authority(),
                verified.envelope().to_account,
                verified.envelope().from_account,
            ) {
            Ok(_) => {}
            Err(crate::PeerGovernanceDeltaApplyError::CasChanged) => {
                return Err(InboxStoreError::PreparedAuthorityCasChanged);
            }
            Err(error) => return Err(InboxStoreError::PreparedAuthorityDelta(error)),
        }
        crate::account_view::install_prepared_projected_accepted_contact_in_write(
            &write, prepared,
        )?;
        require_accepted_contact_only(
            &write,
            verified.envelope().to_account,
            verified.envelope().from_account,
        )?;
        let outcome = self.receive_with_kind_hook_in_write_with_disposition(
            &write,
            verified,
            build_receipt,
            InboxReceiveDisposition::Pending,
            |_, _| Ok(()),
        )?;
        if expected_receipt.is_some_and(|expected_receipt| &outcome.receipt != expected_receipt) {
            return Err(InboxStoreError::ReceiptMismatch);
        }
        write.commit().map_err(StoreError::from)?;
        Ok(outcome)
    }

    #[allow(clippy::too_many_arguments)]
    #[cfg(test)]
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
        prepared_authority: &crate::PreparedAcceptedArtifactIngress,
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
        let prepared = crate::message_archive::prepare_insert(
            self.store,
            local_device,
            envelope.to_account,
            LocalMessageDirection::Incoming,
            envelope,
            plaintext,
            admitted_at_ms,
            entropy,
        )?;
        self.receive_with_prepared_authority_kind_hook(
            verified,
            prepared_authority,
            build_receipt,
            move |write, kind| {
                if kind == InboxReceiveKind::NewDelivery {
                    crate::message_archive::apply_prepared_in_write_default(write, &prepared)?;
                }
                Ok(())
            },
        )
    }

    pub fn receive_room_join_request_with_prepared_authority<F>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedAcceptedArtifactIngress,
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

    #[cfg(test)]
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
        prepared_authority: &crate::PreparedAcceptedArtifactIngress,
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

    #[cfg(test)]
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
        prepared_authority: &crate::PreparedAcceptedArtifactIngress,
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

    pub fn receive_content_offer_with_prepared_authority<F>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedAcceptedArtifactIngress,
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
    #[allow(clippy::too_many_arguments)]
    pub fn receive_content_provider_claim_with_prepared_authority<F>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedAcceptedArtifactIngress,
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
        let provider_governance = prepared_authority
            .authority()
            .evaluation()
            .current()
            .ok_or(InboxStoreError::PreparedAuthorityUnavailable)?
            .complete_governance();
        let provider_authority_guard = crate::RoomAccountAuthorityGuard::peer(
            envelope.to_account,
            envelope.from_account,
            provider_governance.reduction().governance_heads.clone(),
            prepared_authority
                .authority()
                .proposed_governance_frontier()
                .clone(),
        );
        let prepared_claim = crate::content_provider_store::prepare_contact_claim(
            provider_governance,
            &claim,
            now_ms,
        );
        self.receive_with_prepared_authority_kind_hook(
            verified,
            prepared_authority,
            build_receipt,
            |write, kind| {
                if kind == InboxReceiveKind::NewDelivery {
                    let prepared_claim = prepared_claim?;
                    crate::content_provider_store::apply_prepared_contact_claim_in_write(
                        write,
                        envelope.to_account,
                        provider_governance,
                        &provider_authority_guard,
                        prepared_claim,
                    )?;
                }
                Ok(())
            },
        )
    }

    pub fn receive_content_verified_receipt_with_prepared_authority<F>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedAcceptedArtifactIngress,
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

    #[cfg(test)]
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
        prepared_authority: &crate::PreparedAcceptedArtifactIngress,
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

    #[cfg(test)]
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
        prepared_authority: &crate::PreparedAcceptedArtifactIngress,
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

    pub fn receive_audio_accept_with_prepared_authority<F>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedAcceptedArtifactIngress,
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

    pub fn receive_audio_reject_with_prepared_authority<F>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedAcceptedArtifactIngress,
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

    pub fn receive_audio_stop_with_prepared_authority<F>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedAcceptedArtifactIngress,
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

    #[cfg(test)]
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
        prepared_authority: &crate::PreparedAcceptedArtifactIngress,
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

    pub fn receive_stream_accept_with_prepared_authority<F>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedAcceptedArtifactIngress,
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

    pub fn receive_stream_reject_with_prepared_authority<F>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedAcceptedArtifactIngress,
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

    pub fn receive_stream_stop_with_prepared_authority<F>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedAcceptedArtifactIngress,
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

    #[cfg(test)]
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
        prepared_authority: &crate::PreparedAcceptedArtifactIngress,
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
        self.receive_with_kind_hook(verified, build_receipt, precondition, |write, kind| {
            if kind == InboxReceiveKind::NewDelivery {
                hook(write)?;
            }
            Ok(())
        })
    }

    fn receive_with_prepared_authority_hook<F, H>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedAcceptedArtifactIngress,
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
            |write, kind| {
                if kind == InboxReceiveKind::NewDelivery {
                    hook(write)?;
                }
                Ok(())
            },
        )
    }

    fn receive_with_prepared_authority_kind_hook<F, H>(
        &self,
        verified: &VerifiedPacket,
        prepared_authority: &crate::PreparedAcceptedArtifactIngress,
        build_receipt: F,
        hook: H,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
        H: FnOnce(&WriteTransaction, InboxReceiveKind) -> Result<(), InboxStoreError>,
    {
        validate_prepared_sender_authority(prepared_authority.authority(), verified.envelope())?;
        let write = durable_write(self.store.database())?;
        crate::account_view::check_prepared_accepted_artifact_ingress_in_write(
            &write,
            prepared_authority,
            verified.envelope().to_account,
            verified.envelope().from_account,
            verified.envelope().packet_id,
        )?;
        match self
            .store
            .peer_governance()
            .apply_prepared_artifact_authority_in_write(
                &write,
                prepared_authority.authority(),
                verified.envelope().to_account,
                verified.envelope().from_account,
            ) {
            Ok(_) => {}
            Err(crate::PeerGovernanceDeltaApplyError::CasChanged) => {
                return Err(InboxStoreError::PreparedAuthorityCasChanged);
            }
            Err(error) => return Err(InboxStoreError::PreparedAuthorityDelta(error)),
        }
        crate::account_view::install_prepared_projected_accepted_contact_in_write(
            &write,
            prepared_authority,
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
        repair_receipt_index(
            &write,
            envelope,
            &record.receipt,
            InboxCapacityClass::Typed,
        )?;
        write.commit().map_err(StoreError::from)?;
        Ok(Some(InboxReceiveOutcome {
            receipt: record.receipt,
            kind: InboxReceiveKind::DuplicateDelivery,
        }))
    }

    pub fn next_receipt_sequence(&self, verified: &VerifiedPacket) -> Result<u64, InboxStoreError> {
        let receiver = InboxReceiverSelector {
            account_id: verified.receiver_account(),
            device_id: verified.receiving_device(),
            device_generation: verified.receiving_device_generation(),
        };
        let envelope = verified.envelope();
        validate_receiver(envelope, receiver)?;
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let allocators = read
            .open_table(schema::RECEIPT_ALLOCATORS)
            .map_err(StoreError::from)?;
        let key = receiver_key(receiver);
        let allocated = allocators
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_allocator(value.value()))
            .transpose()?
            .unwrap_or(0);
        allocated
            .checked_add(1)
            .ok_or(InboxStoreError::ReceiptSequenceExhausted)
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
        self.receive_with_kind_effect_in_write(
            write,
            verified,
            build_receipt,
            |_, _| Ok(()),
            |write, kind, ()| hook(write, kind),
        )
    }

    pub(crate) fn receive_with_kind_effect_in_write<'write, T, F, P, A>(
        &self,
        write: &'write WriteTransaction,
        verified: &VerifiedPacket,
        build_receipt: F,
        prepare_effect: P,
        apply_effect: A,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
        P: FnOnce(&'write WriteTransaction, InboxReceiveKind) -> Result<T, InboxStoreError>,
        A: FnOnce(&'write WriteTransaction, InboxReceiveKind, T) -> Result<(), InboxStoreError>,
    {
        self.receive_with_kind_effect_in_write_with_disposition(
            write,
            verified,
            build_receipt,
            InboxReceiveDisposition::Processed,
            prepare_effect,
            apply_effect,
        )
    }

    fn receive_with_kind_hook_in_write_with_disposition<F, H>(
        &self,
        write: &WriteTransaction,
        verified: &VerifiedPacket,
        build_receipt: F,
        disposition: InboxReceiveDisposition,
        hook: H,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        F: FnOnce(InboxReceiveContext<'_>) -> Result<VerifiedReceipt, InboxStoreError>,
        H: FnOnce(&WriteTransaction, InboxReceiveKind) -> Result<(), InboxStoreError>,
    {
        self.receive_with_kind_effect_in_write_with_disposition(
            write,
            verified,
            build_receipt,
            disposition,
            |_, _| Ok(()),
            |write, kind, ()| hook(write, kind),
        )
    }

    fn receive_with_kind_effect_in_write_with_disposition<'write, T, F, P, A, V, R>(
        &self,
        write: &'write WriteTransaction,
        verified: &V,
        build_receipt: F,
        disposition: InboxReceiveDisposition,
        prepare_effect: P,
        apply_effect: A,
    ) -> Result<InboxReceiveOutcome, InboxStoreError>
    where
        V: InboxPacketEvidence,
        R: InboxReceiptEvidence,
        F: FnOnce(InboxReceiveContext<'_>) -> Result<R, InboxStoreError>,
        P: FnOnce(&'write WriteTransaction, InboxReceiveKind) -> Result<T, InboxStoreError>,
        A: FnOnce(&'write WriteTransaction, InboxReceiveKind, T) -> Result<(), InboxStoreError>,
    {
        let receiver = verified.receiver_selector();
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
            let _prepared_effect = prepare_effect(write, InboxReceiveKind::DuplicateDelivery)?;
            repair_receipt_index(
                &write,
                envelope,
                &record.receipt,
                InboxCapacityClass::Typed,
            )?;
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
            let _prepared_effect = prepare_effect(write, InboxReceiveKind::DuplicateDelivery)?;
            if let Some(receipt) = lookup_indexed_receipt(&write, envelope)? {
                validate_receipt(envelope, receiver, None, &receipt)?;
                return Ok(InboxReceiveOutcome {
                    receipt,
                    kind: InboxReceiveKind::DuplicateDelivery,
                });
            }
            let receipt_seq = next_receipt_sequence(&write, receiver)?;
            let verified_receipt = build_receipt(InboxReceiveContext {
                envelope,
                receipt_seq,
            })?;
            let receipt = verified_receipt.into_receipt();
            validate_receipt(envelope, receiver, Some(receipt_seq), &receipt)?;
            persist_missing_receipt(
                &write,
                envelope,
                &receipt,
                InboxCapacityClass::Typed,
            )?;
            persist_receipt_sequence(&write, receiver, receipt_seq)?;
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

        let kind = if prior_delivery.is_some() {
            InboxReceiveKind::DuplicateDelivery
        } else {
            InboxReceiveKind::NewDelivery
        };
        let prepared_effect = prepare_effect(write, kind)?;
        let replay = prepare_replay_update(&write, envelope, packet_binding)?;
        let receipt_seq = next_receipt_sequence(&write, receiver)?;
        let verified_receipt = build_receipt(InboxReceiveContext {
            envelope,
            receipt_seq,
        })?;
        let receipt = verified_receipt.into_receipt();
        validate_receipt(envelope, receiver, Some(receipt_seq), &receipt)?;

        let canonical_receipt = encode_canonical_body(&receipt)?;
        let processing = if kind == InboxReceiveKind::DuplicateDelivery {
            ProcessingState::Processed
        } else {
            match disposition {
                InboxReceiveDisposition::Pending => ProcessingState::Pending,
                InboxReceiveDisposition::Processed => ProcessingState::Processed,
            }
        };
        let processing_index = (kind == InboxReceiveKind::NewDelivery
            && processing == ProcessingState::Pending)
            .then(|| {
                (
                    processing_index_key(0, envelope.packet_id),
                    encode_processing_index_value(ProcessingIndexValue {
                        claim_generation: 0,
                    }),
                )
            });
        let compaction_index = (processing == ProcessingState::Processed).then(|| {
            let received_at_ms = receipt.unsigned.received_at_ms;
            (
                compaction_index_key(received_at_ms, envelope.packet_id),
                encode_compaction_index_value(received_at_ms, envelope.packet_id),
            )
        });
        let complete = encode_inbox_record(&canonical_envelope, &canonical_receipt, processing)?;
        let encoded_receipt = encode_receipt_bytes(
            &canonical_receipt,
            super::codec::derive_envelope_commitment(envelope)?,
        )?;
        let encoded_delivery = prior_delivery
            .is_none()
            .then(|| encode_delivery_binding(expected_delivery));
        let added_bytes = u64::try_from(complete.len())
            .and_then(|bytes| u64::try_from(encoded_receipt.len()).map(|receipt| bytes + receipt))
            .and_then(|bytes| {
                u64::try_from(encoded_delivery.as_ref().map_or(0, |bytes| bytes.len()))
                    .map(|delivery| bytes + delivery)
            })
            .map_err(|_| InboxStoreError::ByteQuotaExceeded)?;
        let usage =
            reserve_inbox_usage_for_new_rows(&write, 1, added_bytes, disposition.capacity_class())?;
        let encoded_replay = encode_replay(&replay)?;
        let replay_usage = enforce_replay_quota(
            &write,
            replay_key(sender).as_slice(),
            u64::try_from(encoded_replay.len())
                .map_err(|_| InboxStoreError::ReplayByteQuotaExceeded)?,
        )?;

        {
            let mut inbox = write.open_table(schema::INBOX).map_err(StoreError::from)?;
            inbox
                .insert(packet_key.as_slice(), complete.as_slice())
                .map_err(StoreError::from)?;
            if let Some(encoded) = encoded_delivery.as_ref() {
                inbox
                    .insert(delivery_key.as_slice(), encoded.as_slice())
                    .map_err(StoreError::from)?;
            }
        }
        if let Some((key, value)) = processing_index {
            write
                .open_table(schema::INBOX_PROCESSING)
                .map_err(StoreError::from)?
                .insert(key.as_slice(), value.as_slice())
                .map_err(StoreError::from)?;
        }
        if let Some((key, value)) = compaction_index {
            let mut index = write
                .open_table(schema::INBOX_COMPACTION)
                .map_err(StoreError::from)?;
            if index
                .insert(key.as_slice(), value.as_slice())
                .map_err(StoreError::from)?
                .is_some()
            {
                return Err(InboxStoreError::Corrupt(
                    "inbox compaction index row already exists",
                ));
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
            let key = replay_key(sender);
            let mut states = write.open_table(schema::REPLAY).map_err(StoreError::from)?;
            states
                .insert(key.as_slice(), encoded_replay.as_slice())
                .map_err(StoreError::from)?;
        }
        store_replay_usage_in_write(&write, replay_usage)?;
        persist_preaccounted_new_receipt_bytes(&write, envelope.packet_id, &encoded_receipt)?;
        persist_receipt_sequence(&write, receiver, receipt_seq)?;
        store_usage_in_write(&write, usage)?;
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
        apply_effect(write, kind, prepared_effect)?;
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

    pub fn lookup_authoritative_receipt(
        &self,
        verified: &VerifiedPacket,
    ) -> Result<Option<Receipt>, InboxStoreError> {
        let receiver = InboxReceiverSelector {
            account_id: verified.receiver_account(),
            device_id: verified.receiving_device(),
            device_generation: verified.receiving_device_generation(),
        };
        let envelope = verified.envelope();
        self.lookup_authoritative_receipt_for_receiver(envelope, receiver)
    }

    /// Recovers the durable receipt for an exact mailbox-redelivered envelope.
    ///
    /// Caller must validate the immutable authority carrier against `envelope`
    /// before using this receipt. No freshness or current-authority check belongs
    /// here: successful admission already made this exact envelope authoritative.
    pub fn lookup_authoritative_receipt_for_exact_envelope(
        &self,
        envelope: &PacketEnvelope,
        receiver_account: AccountId,
        receiving_device: DeviceId,
        receiving_device_generation: u32,
    ) -> Result<Option<Receipt>, InboxStoreError> {
        let receiver = InboxReceiverSelector {
            account_id: receiver_account,
            device_id: receiving_device,
            device_generation: receiving_device_generation,
        };
        self.lookup_authoritative_receipt_for_receiver(envelope, receiver)
    }

    fn lookup_authoritative_receipt_for_receiver(
        &self,
        envelope: &PacketEnvelope,
        receiver: InboxReceiverSelector,
    ) -> Result<Option<Receipt>, InboxStoreError> {
        validate_receiver(envelope, receiver)?;
        let read = self
            .store
            .database()
            .begin_read()
            .map_err(StoreError::from)?;
        let inbox = read.open_table(schema::INBOX).map_err(StoreError::from)?;
        let key = packet_key(envelope.packet_id);
        let record = inbox
            .get(key.as_slice())
            .map_err(StoreError::from)?
            .map(|value| decode_inbox_record(value.value()))
            .transpose()?;
        if let Some(record) = record {
            if &record.envelope != envelope {
                return Err(InboxStoreError::PacketConflict);
            }
            validate_receipt(envelope, receiver, None, &record.receipt)?;
            return Ok(Some(record.receipt));
        }
        drop(inbox);
        let receipts = read
            .open_table(schema::INBOX_RECEIPTS)
            .map_err(StoreError::from)?;
        let Some(indexed) = receipts
            .get(envelope.packet_id.as_bytes().as_slice())
            .map_err(StoreError::from)?
            .map(|value| super::codec::decode_indexed_receipt(value.value()))
            .transpose()?
        else {
            return Ok(None);
        };
        if indexed.envelope_commitment != super::codec::derive_envelope_commitment(envelope)? {
            return Err(InboxStoreError::PacketConflict);
        }
        validate_receipt(envelope, receiver, None, &indexed.receipt)?;
        Ok(Some(indexed.receipt))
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
        let cursor = load_processing_cursor_in_write(&write)?;
        let (pending_candidates, expired_candidates) = {
            let index = write
                .open_table(schema::INBOX_PROCESSING)
                .map_err(StoreError::from)?;
            let inbox = write.open_table(schema::INBOX).map_err(StoreError::from)?;
            let pending_upper = processing_index_through_key(0);
            let upper = processing_index_through_key(now_ms);
            let mut pending = Vec::with_capacity(limit);
            if let Some(last_pending) = cursor.last_pending_packet_id {
                let last_key = processing_index_key(0, last_pending);
                let after_last: (std::ops::Bound<&[u8]>, std::ops::Bound<&[u8]>) = (
                    std::ops::Bound::Excluded(last_key.as_slice()),
                    std::ops::Bound::Included(pending_upper.as_slice()),
                );
                for entry in index.range::<&[u8]>(after_last).map_err(StoreError::from)? {
                    let (key, value) = entry.map_err(StoreError::from)?;
                    if is_processing_cursor_key(key.value()) {
                        continue;
                    }
                    pending.push(load_processing_candidate(
                        &inbox,
                        key.value(),
                        value.value(),
                        ProcessingLane::Pending,
                        now_ms,
                    )?);
                    if pending.len() == limit {
                        break;
                    }
                }
                if pending.len() < limit {
                    let before_last: (std::ops::Bound<&[u8]>, std::ops::Bound<&[u8]>) = (
                        std::ops::Bound::Unbounded,
                        std::ops::Bound::Excluded(last_key.as_slice()),
                    );
                    for entry in index
                        .range::<&[u8]>(before_last)
                        .map_err(StoreError::from)?
                    {
                        let (key, value) = entry.map_err(StoreError::from)?;
                        if is_processing_cursor_key(key.value()) {
                            continue;
                        }
                        pending.push(load_processing_candidate(
                            &inbox,
                            key.value(),
                            value.value(),
                            ProcessingLane::Pending,
                            now_ms,
                        )?);
                        if pending.len() == limit {
                            break;
                        }
                    }
                }
            } else {
                let initial_pending: (std::ops::Bound<&[u8]>, std::ops::Bound<&[u8]>) = (
                    std::ops::Bound::Unbounded,
                    std::ops::Bound::Included(pending_upper.as_slice()),
                );
                for entry in index
                    .range::<&[u8]>(initial_pending)
                    .map_err(StoreError::from)?
                {
                    let (key, value) = entry.map_err(StoreError::from)?;
                    if is_processing_cursor_key(key.value()) {
                        continue;
                    }
                    pending.push(load_processing_candidate(
                        &inbox,
                        key.value(),
                        value.value(),
                        ProcessingLane::Pending,
                        now_ms,
                    )?);
                    if pending.len() == limit {
                        break;
                    }
                }
            }
            let mut expired = Vec::with_capacity(limit);
            let expired_range: (std::ops::Bound<&[u8]>, std::ops::Bound<&[u8]>) = (
                std::ops::Bound::Excluded(pending_upper.as_slice()),
                std::ops::Bound::Included(upper.as_slice()),
            );
            for entry in index
                .range::<&[u8]>(expired_range)
                .map_err(StoreError::from)?
            {
                let (key, value) = entry.map_err(StoreError::from)?;
                if is_processing_cursor_key(key.value()) {
                    continue;
                }
                expired.push(load_processing_candidate(
                    &inbox,
                    key.value(),
                    value.value(),
                    ProcessingLane::ExpiredClaimed,
                    now_ms,
                )?);
                if expired.len() == limit {
                    break;
                }
            }
            (pending, expired)
        };
        let mut candidates = Vec::with_capacity(limit);
        let mut pending = pending_candidates.into_iter();
        let mut expired = expired_candidates.into_iter();
        let mut next_lane = cursor.next_lane;
        let mut last_pending_packet_id = cursor.last_pending_packet_id;
        while candidates.len() < limit {
            let candidate = match next_lane {
                ProcessingLane::Pending => pending.next().or_else(|| expired.next()),
                ProcessingLane::ExpiredClaimed => expired.next().or_else(|| pending.next()),
            };
            let Some(candidate) = candidate else {
                break;
            };
            if candidate.lane == ProcessingLane::Pending {
                last_pending_packet_id = Some(candidate.packet_id);
            }
            next_lane = candidate.lane.other();
            candidates.push(candidate);
        }
        let mut replacements = Vec::with_capacity(candidates.len());
        let mut claims = Vec::with_capacity(candidates.len());
        let mut replaced_bytes_added = 0_u64;
        let mut replaced_bytes_removed = 0_u64;
        for candidate in candidates {
            let generation = candidate
                .prior_generation
                .checked_add(1)
                .ok_or(InboxStoreError::ProcessingClaimExhausted)?;
            let envelope = encode_canonical_body(&candidate.record.envelope)?;
            let receipt = encode_canonical_body(&candidate.record.receipt)?;
            let encoded = encode_inbox_record(
                &envelope,
                &receipt,
                ProcessingState::Claimed {
                    generation,
                    lease_until_ms,
                },
            )?;
            let encoded_bytes =
                u64::try_from(encoded.len()).map_err(|_| InboxStoreError::ByteQuotaExceeded)?;
            replaced_bytes_added = replaced_bytes_added
                .checked_add(encoded_bytes)
                .ok_or(InboxStoreError::ByteQuotaExceeded)?;
            replaced_bytes_removed = replaced_bytes_removed
                .checked_add(candidate.prior_bytes)
                .ok_or(InboxStoreError::ByteQuotaExceeded)?;
            replacements.push((
                packet_key(candidate.packet_id).to_vec(),
                candidate.old_index_key,
                processing_index_key(lease_until_ms, candidate.packet_id),
                encode_processing_index_value(ProcessingIndexValue {
                    claim_generation: generation,
                }),
                encoded,
            ));
            claims.push(InboxProcessingClaim {
                envelope: candidate.record.envelope,
                claim_generation: generation,
                lease_until_ms,
            });
        }
        if !replacements.is_empty() {
            let usage = apply_usage_delta(
                load_usage_in_write(&write)?,
                0,
                0,
                replaced_bytes_added,
                replaced_bytes_removed,
            )?;
            enforce_usage_limits(usage, InboxCapacityClass::Typed)?;
            {
                let mut index = write
                    .open_table(schema::INBOX_PROCESSING)
                    .map_err(StoreError::from)?;
                for (_, _, new_key, _, _) in &replacements {
                    if index
                        .get(new_key.as_slice())
                        .map_err(StoreError::from)?
                        .is_some()
                    {
                        return Err(InboxStoreError::Corrupt(
                            "inbox processing index replacement already exists",
                        ));
                    }
                }
                for (_, old_key, _, _, _) in &replacements {
                    index.remove(old_key.as_slice()).map_err(StoreError::from)?;
                }
                for (_, _, new_key, new_value, _) in &replacements {
                    index
                        .insert(new_key.as_slice(), new_value.as_slice())
                        .map_err(StoreError::from)?;
                }
            }
            {
                let mut inbox = write.open_table(schema::INBOX).map_err(StoreError::from)?;
                for (key, _, _, _, encoded) in replacements {
                    inbox
                        .insert(key.as_slice(), encoded.as_slice())
                        .map_err(StoreError::from)?;
                }
            }
            store_usage_in_write(&write, usage)?;
            store_processing_cursor_in_write(
                &write,
                ProcessingCursor {
                    next_lane,
                    last_pending_packet_id,
                },
            )?;
        };
        write.commit().map_err(StoreError::from)?;
        Ok(claims)
    }

    pub fn mark_processed(
        &self,
        packet_id: PacketId,
        claim_generation: u64,
    ) -> Result<bool, InboxStoreError> {
        let write = durable_write(self.store.database())?;
        let updated = self.mark_processed_in_write(&write, packet_id, claim_generation)?;
        write.commit().map_err(StoreError::from)?;
        Ok(updated)
    }

    #[cfg(test)]
    pub(super) fn mark_processed_batch_for_test(
        &self,
        claims: &[(PacketId, u64)],
    ) -> Result<Vec<bool>, InboxStoreError> {
        if claims.is_empty() || claims.len() > 100 {
            return Err(InboxStoreError::InvalidQueryLimit);
        }
        let write = durable_write(self.store.database())?;
        let mut updated = Vec::with_capacity(claims.len());
        for &(packet_id, claim_generation) in claims {
            updated.push(self.mark_processed_in_write(&write, packet_id, claim_generation)?);
        }
        write.commit().map_err(StoreError::from)?;
        Ok(updated)
    }

    fn mark_processed_in_write(
        &self,
        write: &WriteTransaction,
        packet_id: PacketId,
        claim_generation: u64,
    ) -> Result<bool, InboxStoreError> {
        let key = packet_key(packet_id);
        let Some(bytes) = ({
            let inbox = write.open_table(schema::INBOX).map_err(StoreError::from)?;
            inbox
                .get(key.as_slice())
                .map_err(StoreError::from)?
                .map(|value| value.value().to_vec())
        }) else {
            return Ok(false);
        };
        let updated = {
            let record = decode_inbox_record(&bytes)?;
            if let ProcessingState::Claimed {
                generation,
                lease_until_ms,
            } = record.processing
            {
                if generation != claim_generation {
                    false
                } else {
                    let index_key = processing_index_key(lease_until_ms, packet_id);
                    let indexed = {
                        let index = write
                            .open_table(schema::INBOX_PROCESSING)
                            .map_err(StoreError::from)?;
                        index
                            .get(index_key.as_slice())
                            .map_err(StoreError::from)?
                            .map(|value| value.value().to_vec())
                    }
                    .ok_or(InboxStoreError::Corrupt(
                        "claimed inbox packet has no processing index row",
                    ))?;
                    if decode_processing_index_value(&indexed)?.claim_generation != generation {
                        return Err(InboxStoreError::Corrupt(
                            "claimed inbox packet processing index disagrees",
                        ));
                    }
                    let envelope = encode_canonical_body(&record.envelope)?;
                    let receipt = encode_canonical_body(&record.receipt)?;
                    let encoded =
                        encode_inbox_record(&envelope, &receipt, ProcessingState::Processed)?;
                    let usage = apply_usage_delta(
                        load_usage_in_write(&write)?,
                        0,
                        0,
                        u64::try_from(encoded.len())
                            .map_err(|_| InboxStoreError::ByteQuotaExceeded)?,
                        u64::try_from(bytes.len())
                            .map_err(|_| InboxStoreError::ByteQuotaExceeded)?,
                    )?;
                    enforce_usage_limits(usage, InboxCapacityClass::Typed)?;
                    insert_compaction_row_in_write(
                        &write,
                        record.receipt.unsigned.received_at_ms,
                        packet_id,
                    )?;
                    {
                        write
                            .open_table(schema::INBOX_PROCESSING)
                            .map_err(StoreError::from)?
                            .remove(index_key.as_slice())
                            .map_err(StoreError::from)?;
                    }
                    {
                        let mut inbox =
                            write.open_table(schema::INBOX).map_err(StoreError::from)?;
                        inbox
                            .insert(key.as_slice(), encoded.as_slice())
                            .map_err(StoreError::from)?;
                    }
                    store_usage_in_write(&write, usage)?;
                    true
                }
            } else {
                false
            }
        };
        Ok(updated)
    }

    pub fn compact_processed_payloads(&self, limit: usize) -> Result<u64, InboxStoreError> {
        if !(1..=100).contains(&limit) {
            return Err(InboxStoreError::InvalidQueryLimit);
        }
        let write = durable_write(self.store.database())?;
        let indexed = {
            let index = write
                .open_table(schema::INBOX_COMPACTION)
                .map_err(StoreError::from)?;
            let range: (std::ops::Bound<&[u8]>, std::ops::Bound<&[u8]>) =
                (std::ops::Bound::Unbounded, std::ops::Bound::Unbounded);
            let mut indexed = Vec::with_capacity(limit);
            for entry in index.range::<&[u8]>(range).map_err(StoreError::from)? {
                let (key, value) = entry.map_err(StoreError::from)?;
                let selector = decode_compaction_index_key(key.value())?;
                if decode_compaction_index_value(value.value())? != selector {
                    return Err(InboxStoreError::Corrupt(
                        "inbox compaction index key and value disagree",
                    ));
                }
                indexed.push((key.value().to_vec(), selector.0, selector.1));
                if indexed.len() == limit {
                    break;
                }
            }
            indexed
        };
        let candidates = {
            let inbox = write.open_table(schema::INBOX).map_err(StoreError::from)?;
            let mut candidates = Vec::with_capacity(indexed.len());
            for (index_key, received_at_ms, packet_id) in indexed {
                let key = packet_key(packet_id);
                let bytes = inbox
                    .get(key.as_slice())
                    .map_err(StoreError::from)?
                    .ok_or(InboxStoreError::Corrupt(
                        "inbox compaction packet is missing",
                    ))?
                    .value()
                    .to_vec();
                let record = decode_inbox_record(&bytes)?;
                if record.envelope.packet_id != packet_id
                    || record.receipt.unsigned.packet_id != packet_id
                {
                    return Err(InboxStoreError::Corrupt(
                        "inbox compaction packet id disagrees",
                    ));
                }
                if record.processing != ProcessingState::Processed {
                    return Err(InboxStoreError::Corrupt(
                        "inbox compaction packet is not processed",
                    ));
                }
                if record.receipt.unsigned.received_at_ms != received_at_ms {
                    return Err(InboxStoreError::Corrupt(
                        "inbox compaction receipt ordering disagrees",
                    ));
                }
                let receiver = InboxReceiverSelector {
                    account_id: record.receipt.unsigned.receiver_account,
                    device_id: record.receipt.unsigned.receiving_device,
                    device_generation: record.receipt.unsigned.receiving_device_generation,
                };
                validate_receipt(&record.envelope, receiver, None, &record.receipt)?;
                candidates.push((
                    index_key,
                    key,
                    bytes,
                    packet_id,
                    record.envelope,
                    record.receipt,
                ));
            }
            candidates
        };
        for (_, _, _, _, envelope, receipt) in &candidates {
            repair_receipt_index(&write, envelope, receipt, InboxCapacityClass::Typed)?;
        }
        let removed =
            u64::try_from(candidates.len()).map_err(|_| InboxStoreError::CountQuotaExceeded)?;
        let removed_bytes = candidates
            .iter()
            .try_fold(0_u64, |total, (_, _, bytes, _, _, _)| {
                total
                    .checked_add(
                        u64::try_from(bytes.len())
                            .map_err(|_| InboxStoreError::ByteQuotaExceeded)?,
                    )
                    .ok_or(InboxStoreError::ByteQuotaExceeded)
            })?;
        let usage = apply_usage_delta(load_usage_in_write(&write)?, 0, removed, 0, removed_bytes)?;
        {
            let mut inbox = write.open_table(schema::INBOX).map_err(StoreError::from)?;
            for (_, packet_key, _, _, _, _) in &candidates {
                if inbox
                    .remove(packet_key.as_slice())
                    .map_err(StoreError::from)?
                    .is_none()
                {
                    return Err(InboxStoreError::Corrupt(
                        "inbox compaction packet disappeared",
                    ));
                }
            }
        }
        {
            let mut index = write
                .open_table(schema::INBOX_COMPACTION)
                .map_err(StoreError::from)?;
            for (index_key, _, _, _, _, _) in candidates {
                if index
                    .remove(index_key.as_slice())
                    .map_err(StoreError::from)?
                    .is_none()
                {
                    return Err(InboxStoreError::Corrupt(
                        "inbox compaction index row disappeared",
                    ));
                }
            }
        }
        store_usage_in_write(&write, usage)?;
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
    #[error(transparent)]
    HubCard(Box<crate::HubCardStoreError>),
    #[error(transparent)]
    PreparedAcceptedArtifact(#[from] crate::PreparedAcceptedArtifactIngressError),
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
    #[error("prepared receipt sequence changed before inbox commit")]
    PreparedReceiptStateChanged,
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

impl From<crate::HubCardStoreError> for InboxStoreError {
    fn from(error: crate::HubCardStoreError) -> Self {
        Self::HubCard(Box::new(error))
    }
}
