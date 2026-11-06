//! Shared friend content preparation and existing transactional category reducers.

use super::InboxStoreError;
use hub_core::{
    audio::*,
    codec::decode_canonical_body,
    ids::AccountId,
    packet::PacketEnvelope,
    profile_card::{PROFILE_CARD_CONTENT_TYPE, PROFILE_CARD_REQUEST_CONTENT_TYPE, ProfileCard},
    restore_locator::{RESTORE_RENDEZVOUS_GRANT_CONTENT_TYPE, SignedRestoreRendezvousGrant},
    stream::*,
    wire::{PacketKind, PayloadClass},
};
use hub_crypto::{DeviceKeyBundle, EntropySource, SealedRendezvousGrant, VerifiedPacket};

/// Late explicit reads may outlive disposable mailbox ACK metadata. The shared
/// inbox's retained receipt still proves the exact received packet revision.
pub(crate) fn held_receipt_matches_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    peer: AccountId,
    packet: hub_core::ids::PacketId,
    logical: hub_core::ids::DeliveryId,
    revision: u32,
) -> Result<bool, InboxStoreError> {
    use redb::ReadableTable;
    let table = write.open_table(crate::schema::INBOX_RECEIPTS)?;
    let Some(raw) = table.get(packet.as_bytes().as_slice())? else {
        return Ok(false);
    };
    let row = super::codec::decode_indexed_receipt(raw.value())?;
    let receipt = row.receipt.unsigned;
    Ok(receipt.packet_id == packet
        && receipt.delivery_id == logical
        && receipt.delivery_revision == revision
        && receipt.sender_account == peer
        && receipt.receiver_account == account
        && receipt.status == hub_core::wire::ReceiptStatus::RECEIVED)
}

/// Owned validated plaintext or encrypted preparation, with no transport side effects.
pub(crate) enum PreparedFriendContent {
    Profile(ProfileCard),
    Restore {
        owner: AccountId,
        holder: AccountId,
        sealed: SealedRendezvousGrant,
    },
    AudioOffer(AudioOffer),
    AudioAccept(AudioAccept),
    AudioReject(AudioReject),
    AudioStop(AudioStop),
    StreamOffer(StreamOffer),
    StreamAccept(StreamAccept),
    StreamReject(StreamReject),
    StreamStop(StreamStop),
    /// Content the store keeps nothing of: opaque bytes, or a friend's profile card request
    /// (#58), which the app answers once the receipt is committed.
    Opaque,
}
impl PreparedFriendContent {
    /// Historical interpretation never replays transient sessions or replaces
    /// current recovery grants using an old arrival timestamp.
    pub(crate) fn replay_safe(&self) -> bool {
        matches!(self, Self::Profile(_) | Self::Opaque)
    }
    pub(crate) fn profile(&self) -> Option<&ProfileCard> {
        if let Self::Profile(value) = self {
            Some(value)
        } else {
            None
        }
    }
    pub(crate) fn apply_in_write(
        &self,
        write: &redb::WriteTransaction,
        envelope: &PacketEnvelope,
        now_ms: u64,
    ) -> Result<(), InboxStoreError> {
        use crate::{AudioControl, stream_session::StreamControl};
        let audio = match self {
            Self::AudioOffer(value) => Some(AudioControl::Offer(value)),
            Self::AudioAccept(value) => Some(AudioControl::Accept(value)),
            Self::AudioReject(value) => Some(AudioControl::Reject(value)),
            Self::AudioStop(value) => Some(AudioControl::Stop(value)),
            _ => None,
        };
        if let Some(control) = audio {
            if control.expires_at_ms() <= now_ms {
                return Err(InboxStoreError::AudioControlExpired);
            }
            crate::audio_session::record_control_in_write(
                write,
                envelope.to_account,
                envelope,
                control,
                now_ms,
            )?;
        }
        let stream = match self {
            Self::StreamOffer(value) => Some(StreamControl::Offer(value)),
            Self::StreamAccept(value) => Some(StreamControl::Accept(value)),
            Self::StreamReject(value) => Some(StreamControl::Reject(value)),
            Self::StreamStop(value) => Some(StreamControl::Stop(value)),
            _ => None,
        };
        if let Some(control) = stream {
            if control.expires_at_ms() <= now_ms {
                return Err(InboxStoreError::StreamControlExpired);
            }
            crate::stream_session::record_control_in_write(
                write,
                envelope.to_account,
                envelope,
                control,
                now_ms,
            )?;
        }
        if let Self::Restore {
            owner,
            holder,
            sealed,
        } = self
            && !crate::account_blocks::is_blocked_in_write(write, *holder, *owner)?
        {
            crate::restore_rendezvous_grants::keep_held_grant_in_write(write, sealed)?;
        }
        Ok(())
    }
}

/// Returns None for another category; callers use the existing DM/history reducer.
pub(crate) fn prepare(
    verified: &VerifiedPacket,
    device: &DeviceKeyBundle,
    now_ms: u64,
    entropy: &mut impl EntropySource,
) -> Result<Option<PreparedFriendContent>, InboxStoreError> {
    let envelope = verified.envelope();
    if envelope.kind != PacketKind::GENERIC || envelope.schema_version != 1 {
        return Ok(None);
    }
    let plaintext = verified.plaintext();
    let result = match envelope.content_type.as_str() {
        PROFILE_CARD_CONTENT_TYPE => prepare_profile(verified)?,
        RESTORE_RENDEZVOUS_GRANT_CONTENT_TYPE => prepare_restore(verified, device, entropy)?,
        AUDIO_OFFER_CONTENT_TYPE => {
            PreparedFriendContent::AudioOffer(decode_canonical_body(plaintext)?)
        }
        AUDIO_ACCEPT_CONTENT_TYPE => {
            PreparedFriendContent::AudioAccept(decode_canonical_body(plaintext)?)
        }
        AUDIO_REJECT_CONTENT_TYPE => {
            PreparedFriendContent::AudioReject(decode_canonical_body(plaintext)?)
        }
        AUDIO_STOP_CONTENT_TYPE => {
            PreparedFriendContent::AudioStop(decode_canonical_body(plaintext)?)
        }
        STREAM_OFFER_CONTENT_TYPE => {
            PreparedFriendContent::StreamOffer(decode_canonical_body(plaintext)?)
        }
        STREAM_ACCEPT_CONTENT_TYPE => {
            PreparedFriendContent::StreamAccept(decode_canonical_body(plaintext)?)
        }
        STREAM_REJECT_CONTENT_TYPE => {
            PreparedFriendContent::StreamReject(decode_canonical_body(plaintext)?)
        }
        STREAM_STOP_CONTENT_TYPE => {
            PreparedFriendContent::StreamStop(decode_canonical_body(plaintext)?)
        }
        "application/octet-stream" | PROFILE_CARD_REQUEST_CONTENT_TYPE
            if envelope.payload_class == PayloadClass::INLINE =>
        {
            PreparedFriendContent::Opaque
        }
        _ => return Ok(None),
    };
    let expires = match &result {
        PreparedFriendContent::AudioOffer(v) => Some((true, v.expires_at_ms)),
        PreparedFriendContent::AudioAccept(v) => Some((true, v.expires_at_ms)),
        PreparedFriendContent::AudioReject(v) => Some((true, v.expires_at_ms)),
        PreparedFriendContent::AudioStop(v) => Some((true, v.expires_at_ms)),
        PreparedFriendContent::StreamOffer(v) => Some((false, v.expires_at_ms)),
        PreparedFriendContent::StreamAccept(v) => Some((false, v.expires_at_ms)),
        PreparedFriendContent::StreamReject(v) => Some((false, v.expires_at_ms)),
        PreparedFriendContent::StreamStop(v) => Some((false, v.expires_at_ms)),
        _ => None,
    };
    if let Some((audio, expires)) = expires {
        if expires <= now_ms {
            return Err(if audio {
                InboxStoreError::AudioControlExpired
            } else {
                InboxStoreError::StreamControlExpired
            });
        }
        if envelope.payload_class != PayloadClass::SESSION_CONTROL {
            return Ok(None);
        }
    }
    Ok(Some(result))
}

pub(crate) fn prepare_profile(
    verified: &VerifiedPacket,
) -> Result<PreparedFriendContent, InboxStoreError> {
    let card = decode_canonical_body::<ProfileCard>(verified.plaintext())?;
    let envelope = verified.envelope();
    if envelope.kind != PacketKind::GENERIC
        || envelope.content_type.as_str() != PROFILE_CARD_CONTENT_TYPE
        || envelope.schema_version != 1
        || envelope.payload_class != PayloadClass::INLINE
        || card.unsigned.account_id != envelope.from_account
    {
        return Err(InboxStoreError::InvalidProfileCardCarrier);
    }
    Ok(PreparedFriendContent::Profile(card))
}

pub(crate) fn prepare_restore(
    verified: &VerifiedPacket,
    device: &DeviceKeyBundle,
    entropy: &mut impl EntropySource,
) -> Result<PreparedFriendContent, InboxStoreError> {
    if device.device_id() != verified.receiving_device()
        || device.generation() != verified.receiving_device_generation()
    {
        return Err(InboxStoreError::InvalidRestoreRendezvousGrantCarrier);
    }
    let signed = decode_canonical_body::<SignedRestoreRendezvousGrant>(verified.plaintext())?;
    let envelope = verified.envelope();
    if envelope.kind != PacketKind::GENERIC
        || envelope.content_type.as_str() != RESTORE_RENDEZVOUS_GRANT_CONTENT_TYPE
        || envelope.schema_version != 1
        || envelope.payload_class != PayloadClass::INLINE
        || signed.grant.owner != envelope.from_account
        || signed.grant.holder != envelope.to_account
        || hub_crypto::verify_restore_rendezvous_grant(&signed).is_err()
    {
        return Err(InboxStoreError::InvalidRestoreRendezvousGrantCarrier);
    }
    let sealed = hub_crypto::seal_rendezvous_grant(device, &signed.grant, entropy)
        .map_err(|_| InboxStoreError::InvalidRestoreRendezvousGrantCarrier)?;
    Ok(PreparedFriendContent::Restore {
        owner: signed.grant.owner,
        holder: signed.grant.holder,
        sealed,
    })
}
