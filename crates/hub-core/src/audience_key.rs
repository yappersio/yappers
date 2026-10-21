//! Audience root identity and authenticated channel derivation context.
use crate::{
    channel_key_epoch::ChannelKeyEpochIdBody,
    codec::{CanonicalShapeError, CanonicalWireError, canonical_body, encode_canonical_body},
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
}
impl AudienceDomain {
    pub const ALL: [Self; 7] = [
        Self::Id,
        Self::RootEpochId,
        Self::RootCommitment,
        Self::HistoryRootCommitment,
        Self::ChannelKey,
        Self::ChannelHistoryKey,
        Self::RootGrant,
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
}
impl AudienceRootContext {
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if derive_audience_root_epoch_id(&self.epoch).ok() != Some(self.root_id)
            || self.key_commitment == [0; 32]
            || self.history_commitment == [0; 32]
            || self.anchor.validate_shape().is_err()
            || self.previous_root_id == Some([0; 32])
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
    Self::validate_shape
);

#[cfg(test)]
mod tests {
    use super::*;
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
