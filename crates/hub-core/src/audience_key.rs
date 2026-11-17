//! Audience root identity and authenticated channel derivation context.
use crate::{
    channel_key_epoch::ChannelKeyEpochIdBody,
    codec::{
        CanonicalShapeError, CanonicalWireError, canonical_body, encode_canonical_body, extensions,
    },
    ids::{AccountId, ChannelKeyEpochId, DeviceId, RoomChannelId, RoomId},
    room_scoped_operation::RoomScopedAnchor,
    wire::WireVersion,
};
use serde::{Deserialize, Serialize};

/// The single registry for every audience KDF context and HPKE info string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudienceDomain {
    Id,
    RootEpochId,
    RootCommitment,
    HistoryRootCommitment,
    ChannelKey,
    ChannelHistoryKey,
    RootGrant,
    HistoryLink,
}
impl AudienceDomain {
    pub const ALL: [Self; 8] = [
        Self::Id,
        Self::RootEpochId,
        Self::RootCommitment,
        Self::HistoryRootCommitment,
        Self::ChannelKey,
        Self::ChannelHistoryKey,
        Self::RootGrant,
        Self::HistoryLink,
    ];
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Id => "hub.audience-id.v1",
            Self::RootEpochId => "hub.audience-root-epoch-id.v1",
            Self::RootCommitment => "hub.audience-root-key-commitment.v1",
            Self::HistoryRootCommitment => "hub.audience-history-root-key-commitment.v1",
            Self::ChannelKey => "hub.audience-channel-epoch-key.v1",
            Self::ChannelHistoryKey => "hub.audience-channel-history-key.v1",
            Self::RootGrant => "hub.audience-root-grant.v1",
            Self::HistoryLink => "hub.audience-history-link.v1",
        }
    }
}

/// Already normalized governance predicates, used only to derive an identity.
/// This borrowed encoding input is deliberately not a decodable wire record.
#[derive(Serialize)]
pub struct AudiencePolicyBody<'a> {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub readers: &'a [u8],
    pub history: &'a [u8],
}
pub fn derive_audience_id(body: &AudiencePolicyBody<'_>) -> Result<[u8; 32], CanonicalWireError> {
    if body.room_id.as_bytes() == &[0; 32] {
        return Err(CanonicalWireError::InvalidShape {
            body_name: "audience-policy-v1",
            error: CanonicalShapeError::new("zero audience space"),
        });
    }
    let canonical = postcard::to_allocvec(body).map_err(CanonicalWireError::Encode)?;
    Ok(blake3::derive_key(AudienceDomain::Id.as_str(), &canonical))
}

/// A channel carries only this fixed-size binding in its derived state. The root
/// context stays in the authenticated root announcement, identified by `operation`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudienceChannelBinding {
    pub root_id: [u8; 32],
    /// Exact live grant identities at the signed channel binding; prevents A-B-A reuse.
    pub policy_stamp: [u8; 32],
    pub audience_id: [u8; 32],
    pub channel: RoomChannelId,
    pub epoch: ChannelKeyEpochId,
    /// None only on the root's own carrier announcement (avoids a signed-ID cycle).
    pub operation: Option<crate::ids::RoomOperationId>,
}
impl AudienceChannelBinding {
    pub fn valid(&self) -> bool {
        self.root_id != [0; 32]
            && self.audience_id != [0; 32]
            && self.channel.as_bytes() != &[0; 32]
            && self.epoch.as_bytes() != &[0; 32]
            && self.operation.is_none_or(|id| id.as_bytes() != &[0; 32])
    }
}

/// A fingerprint of already authenticated governance identities, not a key KDF.
/// Fixed-width Space/channel/count/ID framing prevents ambiguous concatenation.
pub fn audience_policy_stamp(
    room: RoomId,
    channel: RoomChannelId,
    grants: impl IntoIterator<Item = crate::ids::RoomOperationId>,
) -> [u8; 32] {
    let grants: std::collections::BTreeSet<_> = grants.into_iter().collect();
    let mut hash = blake3::Hasher::new();
    hash.update(room.as_bytes());
    hash.update(channel.as_bytes());
    hash.update(&(grants.len() as u64).to_le_bytes());
    for grant in grants {
        hash.update(grant.as_bytes());
    }
    *hash.finalize().as_bytes()
}

/// Public Space audience; membership changes rotate the epoch, not the audience ID.
pub fn space_audience_id(room_id: RoomId) -> Result<[u8; 32], CanonicalWireError> {
    derive_audience_id(&AudiencePolicyBody {
        version: WireVersion::new(),
        room_id,
        readers: b"Everyone",
        history: b"channel-scoped",
    })
}

/// Pre-key identity: neither commitments nor the enclosing operation ID enter this hash.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudienceRootEpochIdBody {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub audience_id: [u8; 32],
    pub epoch: u32,
    pub issuer_account_id: AccountId,
    pub issuer_device_id: DeviceId,
    pub issuer_device_generation: u32,
    pub nonce: [u8; 32],
}
impl AudienceRootEpochIdBody {
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.room_id.as_bytes() == &[0; 32]
            || self.audience_id == [0; 32]
            || self.issuer_account_id.as_bytes() == &[0; 32]
            || self.issuer_device_id.as_bytes() == &[0; 32]
            || self.epoch == 0
            || self.issuer_device_generation == 0
            || self.nonce == [0; 32]
        {
            return Err(CanonicalShapeError::new("invalid audience root epoch"));
        }
        Ok(())
    }
}
canonical_body!(
    AudienceRootEpochIdBody,
    "audience-root-epoch-id-v1",
    192,
    Self::validate_shape
);
pub fn derive_audience_root_epoch_id(
    body: &AudienceRootEpochIdBody,
) -> Result<[u8; 32], CanonicalWireError> {
    Ok(blake3::derive_key(
        AudienceDomain::RootEpochId.as_str(),
        &encode_canonical_body(body)?,
    ))
}

extensions! {
    /// An audience root context's extension region (P-FORWARD-COMPAT).
    pub struct AudienceRootContextExtensions {
        /// Opens the previous root's key and history root key to a holder of this root's
        /// history root key (`hub_crypto::audience_key::open_audience_history_link`). Absent on
        /// a first root, and when the announcer could not open the previous root. Ignorable: a
        /// reader that skips it opens no history before this root, as if the link were absent,
        /// and keeps the bytes the grants' AAD authenticates.
        2 => history_link: crate::wire::ChannelKeyHistoryLink,
    }
}

/// Signed root announcement fields also authenticated by each root grant's HPKE AAD.
/// Bundle ciphertext commitment lives in the enclosing announcement, avoiding an AAD cycle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudienceRootContext {
    pub epoch: AudienceRootEpochIdBody,
    pub root_id: [u8; 32],
    pub key_commitment: [u8; 32],
    pub history_commitment: [u8; 32],
    pub anchor: RoomScopedAnchor,
    pub previous_root_id: Option<[u8; 32]>,
    pub ext: AudienceRootContextExtensions,
}
impl AudienceRootContext {
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if derive_audience_root_epoch_id(&self.epoch).ok() != Some(self.root_id)
            || self.key_commitment == [0; 32]
            || self.history_commitment == [0; 32]
            || self.anchor.validate_shape().is_err()
            || self.previous_root_id == Some([0; 32])
            || (self.ext.history_link.is_some() && self.previous_root_id.is_none())
            || self.ext.history_link.is_some_and(|link| {
                link.as_bytes() == &[0; crate::wire::ChannelKeyHistoryLink::BYTE_LEN]
            })
        {
            return Err(CanonicalShapeError::new("invalid audience root context"));
        }
        Ok(())
    }
    /// Fixed-width KDF context; channel epoch identity is validated before using it.
    pub fn channel_context(&self, channel: RoomChannelId, epoch: ChannelKeyEpochId) -> [u8; 160] {
        let mut bytes = [0; 160];
        for (part, value) in bytes.chunks_exact_mut(32).zip([
            self.epoch.room_id.as_bytes(),
            &self.epoch.audience_id,
            &self.root_id,
            channel.as_bytes(),
            epoch.as_bytes(),
        ]) {
            part.copy_from_slice(value);
        }
        bytes
    }
    pub fn matches_channel(&self, channel: &ChannelKeyEpochIdBody) -> bool {
        self.epoch.room_id == channel.room_id && channel.validate_shape().is_ok()
    }
}
canonical_body!(
    AudienceRootContext,
    "audience-root-context-v1",
    4096,
    Self::validate_shape;
    ext = crate::limits::FRAME_EXTENSION_BYTES
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        bounded::BoundedVec, codec::decode_canonical_body, ids::RoomOperationId,
        wire::ChannelKeyHistoryLink,
    };

    fn root_context() -> AudienceRootContext {
        let epoch = AudienceRootEpochIdBody {
            version: WireVersion::new(),
            room_id: RoomId::from_bytes([1; 32]),
            audience_id: [7; 32],
            epoch: 1,
            issuer_account_id: AccountId::from_bytes([3; 32]),
            issuer_device_id: DeviceId::from_bytes([4; 32]),
            issuer_device_generation: 1,
            nonce: [8; 32],
        };
        let root_id = derive_audience_root_epoch_id(&epoch).unwrap();
        AudienceRootContext {
            epoch,
            root_id,
            key_commitment: [5; 32],
            history_commitment: [6; 32],
            anchor: RoomScopedAnchor {
                space: BoundedVec::new(vec![RoomOperationId::from_bytes([9; 32])]).unwrap(),
                channel: BoundedVec::new(vec![]).unwrap(),
            },
            previous_root_id: None,
            ext: AudienceRootContextExtensions::default(),
        }
    }

    fn linked_root_context() -> AudienceRootContext {
        let mut root = root_context();
        root.previous_root_id = Some([9; 32]);
        root.ext.history_link = Some(ChannelKeyHistoryLink::from_bytes(
            [10; ChannelKeyHistoryLink::BYTE_LEN],
        ));
        root
    }

    #[test]
    fn a_root_context_with_a_link_needs_a_previous_root() {
        assert!(linked_root_context().validate_shape().is_ok());

        let mut no_previous = linked_root_context();
        no_previous.previous_root_id = None;
        assert!(no_previous.validate_shape().is_err());

        let mut zero_link = linked_root_context();
        zero_link.ext.history_link = Some(ChannelKeyHistoryLink::from_bytes(
            [0; ChannelKeyHistoryLink::BYTE_LEN],
        ));
        assert!(zero_link.validate_shape().is_err());
    }

    /// A region holding one field `field` with a one-byte value.
    fn one_field_region(field: u8) -> [u8; 4] {
        [3, field, 1, 0xa5]
    }

    #[test]
    fn a_root_context_keeps_an_unknown_ignorable_field_and_refuses_an_unknown_critical_one() {
        let plain = encode_canonical_body(&root_context()).unwrap();
        let ignorable = [plain.as_slice(), &one_field_region(6)].concat();
        let read = decode_canonical_body::<AudienceRootContext>(&ignorable).unwrap();
        assert_eq!(read.ext.history_link, None);
        assert_eq!(encode_canonical_body(&read).unwrap(), ignorable);

        let critical = [plain.as_slice(), &one_field_region(7)].concat();
        assert!(matches!(
            decode_canonical_body::<AudienceRootContext>(&critical),
            Err(CanonicalWireError::Unknown(
                crate::codec::UnknownPart::CriticalField(7)
            ))
        ));
    }

    #[test]
    fn a_root_context_region_is_bounded_at_one_frame_extension() {
        fn varint(mut value: usize, bytes: &mut Vec<u8>) {
            while value >= 128 {
                bytes.push((value as u8 & 127) | 128);
                value >>= 7;
            }
            bytes.push(value as u8);
        }
        fn region(field: u8, value_bytes: usize) -> Vec<u8> {
            let mut entries = vec![field];
            varint(value_bytes, &mut entries);
            entries.resize(entries.len() + value_bytes, 0xa5);
            let mut bytes = Vec::new();
            varint(entries.len(), &mut bytes);
            bytes.extend(entries);
            bytes
        }

        assert_eq!(
            <AudienceRootContext as crate::codec::CanonicalBody>::MAX_EXTENSION_BYTES,
            crate::limits::FRAME_EXTENSION_BYTES
        );
        let plain = encode_canonical_body(&root_context()).unwrap();
        let at_cap = [plain.as_slice(), &region(6, 1_019)].concat();
        assert_eq!(at_cap.len(), plain.len() + 1_024);
        let read = decode_canonical_body::<AudienceRootContext>(&at_cap).unwrap();
        assert_eq!(encode_canonical_body(&read).unwrap(), at_cap);

        let over = [plain.as_slice(), &region(6, 1_020)].concat();
        assert_eq!(over.len(), plain.len() + 1_025);
        assert!(matches!(
            decode_canonical_body::<AudienceRootContext>(&over),
            Err(CanonicalWireError::ExtensionTooLarge { bytes: 1_025, .. })
        ));
    }

    #[test]
    fn a_root_context_round_trips_with_and_without_a_link() {
        let plain = root_context();
        let linked = linked_root_context();
        for root in [&plain, &linked] {
            let encoded = encode_canonical_body(root).unwrap();
            assert_eq!(
                &decode_canonical_body::<AudienceRootContext>(&encoded).unwrap(),
                root
            );
        }
        assert_ne!(
            encode_canonical_body(&plain).unwrap(),
            encode_canonical_body(&linked).unwrap()
        );
    }

    #[test]
    fn the_root_context_encoding_is_pinned() {
        let encoded = encode_canonical_body(&linked_root_context()).unwrap();
        let hex: String = encoded.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(
            hex,
            "01010101010101010101010101010101010101010101010101010101010101010107070707070707070707070707070707070707070707070707070707070707070103030303030303030303030303030303030303030303030303030303030303030404040404040404040404040404040404040404040404040404040404040404010808080808080808080808080808080808080808080808080808080808080808cd24f9a0df11d1d2797ddaafa9f7562c97f9d36b636b088bdaf2d3bae09ebff405050505050505050505050505050505050505050505050505050505050505050606060606060606060606060606060606060606060606060606060606060606010909090909090909090909090909090909090909090909090909090909090909000109090909090909090909090909090909090909090909090909090909090909096a02680a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a"
        );
    }

    #[test]
    fn audience_domains_are_unique_and_do_not_reuse_existing_domains() {
        let values: std::collections::BTreeSet<_> = AudienceDomain::ALL
            .into_iter()
            .map(AudienceDomain::as_str)
            .collect();
        assert_eq!(values.len(), AudienceDomain::ALL.len());
        for value in values {
            assert!(!crate::domains::RESERVED_DOMAINS.contains(&value.as_bytes()));
            assert_ne!(
                value.as_bytes(),
                crate::channel_epoch_key_grant::CHANNEL_KEY_GRANT_V2_INFO
            );
        }
    }
}
