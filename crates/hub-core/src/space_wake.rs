//! The member-side Space push registration: one member device tells at most two
//! waker devices, over its authenticated Space session, how to ask the member's
//! own mailbox for a content-free wake.
//!
//! The registration is HPKE-sealed to the waker device's encryption key and
//! signed by the member device ([`crate::domains::SignatureDomain::SpaceWakeRegistration`]);
//! only the waker stores it. It carries no token, no secret and no Space record:
//! the mailbox route, WAKE grant id, slot id, notification level and channel
//! overrides are the whole payload. An empty `stores` list clears the waker's row.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{
        CanonicalBody, CanonicalShapeError, CanonicalWireError, ExtensionRegion, ValidateField,
        extensions, private,
    },
    ids::{RoomChannelId, RoomId},
    limits::SMALL_EXTENSION_BYTES,
    mailbox::ids::{GrantId, SlotId},
    wire::{Ed25519Signature, WireVersion},
};

/// How many mailbox stores one member registration names.
pub const SPACE_WAKE_STORES: usize = 2;
/// How many channel overrides one member registration carries.
pub const SPACE_WAKE_CHANNELS: usize = 64;
/// The largest canonical registration plaintext.
pub const SPACE_WAKE_REGISTRATION_BODY_BYTES: usize = 2_319;
/// The largest canonical sealed registration envelope, without its signature.
pub const SPACE_WAKE_ENVELOPE_BODY_BYTES: usize = 2_436;
/// The largest complete sealed registration the session frame carries.
pub const SPACE_WAKE_SEALED_BODY_BYTES: usize = SPACE_WAKE_ENVELOPE_BODY_BYTES + 64;

macro_rules! open_u8_code {
    ($(#[$meta:meta])* $name:ident { $($(#[$item_meta:meta])* $item:ident = $code:literal),* $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub u8);

        impl $name {
            $($(#[$item_meta])* pub const $item: Self = Self($code);)*
        }
        impl ValidateField for $name {
            fn validate_field(&self) -> Result<(), CanonicalWireError> {
                if self.is_known() {
                    Ok(())
                } else {
                    Err(CanonicalWireError::Unknown(crate::codec::UnknownPart::Kind(
                        u16::from(self.0),
                    )))
                }
            }
        }
    };
}

open_u8_code!(
    /// What a registered Space wake should notify about.
    SpaceWakeLevel {
        /// Only the member's typed mentions, reply targets and role mentions.
        MENTIONS = 1,
        /// Every live message the member may read in the channel.
        ALL = 2,
    }
);

impl SpaceWakeLevel {
    /// Whether this build understands the level.
    #[must_use]
    pub const fn is_known(self) -> bool {
        matches!(self.0, 1 | 2)
    }
}

open_u8_code!(
    /// One channel's override on top of the registration's level.
    SpaceWakeChannelState {
        /// Every live message in this channel wakes the member.
        ALL = 1,
        /// Nothing in this channel wakes the member.
        MUTED = 2,
    }
);

impl SpaceWakeChannelState {
    /// Whether this build understands the override.
    #[must_use]
    pub const fn is_known(self) -> bool {
        matches!(self.0, 1 | 2)
    }
}

crate::wire::open_u16_registry!(
    /// How a waker answered one registration.
    SpaceWakeRegisteredState { STORED = 0, STALE = 1, REFUSED = 2 }
);
impl crate::codec::ValidateField for SpaceWakeRegisteredState {}

/// One mailbox store the member's wake can be sent to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceWakeStore {
    /// The opaque registration tag the push echoes back.
    pub route: [u8; 8],
    /// The WAKE grant installed at that mailbox.
    pub grant_id: GrantId,
    /// The member device's slot at that mailbox.
    pub slot: SlotId,
}

impl ValidateField for SpaceWakeStore {
    fn validate_field(&self) -> Result<(), CanonicalWireError> {
        if self.grant_id.is_zero() || self.slot.is_zero() {
            return Err(CanonicalWireError::InvalidShape {
                body_name: "space-wake-store-v1",
                error: CanonicalShapeError::new("zero store identity"),
            });
        }
        Ok(())
    }
}

/// One channel's notification choice for this Space.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SpaceWakeChannel {
    /// The text channel the choice applies to.
    pub channel: RoomChannelId,
    /// All or muted.
    pub state: SpaceWakeChannelState,
}

impl ValidateField for SpaceWakeChannel {
    fn validate_field(&self) -> Result<(), CanonicalWireError> {
        self.state.validate_field()?;
        if self.channel.as_bytes().iter().all(|byte| *byte == 0) {
            return Err(CanonicalWireError::InvalidShape {
                body_name: "space-wake-channel-v1",
                error: CanonicalShapeError::new("zero channel identity"),
            });
        }
        Ok(())
    }
}

extensions! {
    /// A registration plaintext's extension region. Every field is ignorable.
    pub struct SpaceWakeRegistrationExt {}
}

/// What a member device tells one waker about one Space.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceWakeRegistration {
    pub version: WireVersion,
    pub room: RoomId,
    /// Up to two mailbox stores; empty clears the waker's row.
    pub stores: BoundedVec<SpaceWakeStore, SPACE_WAKE_STORES>,
    pub level: SpaceWakeLevel,
    /// Strictly ascending channel overrides.
    pub channels: BoundedVec<SpaceWakeChannel, SPACE_WAKE_CHANNELS>,
    /// Monotonic member revision; a stale one is refused.
    pub revision: u32,
    pub issued_at_ms: u64,
    /// Zero only on a clear registration.
    pub not_after_ms: u64,
    pub ext: SpaceWakeRegistrationExt,
}

impl SpaceWakeRegistration {
    /// Whether this registration removes the member's row instead of replacing it.
    #[must_use]
    pub fn is_clear(&self) -> bool {
        self.stores.is_empty()
    }
}

fn validate_registration(value: &SpaceWakeRegistration) -> Result<(), CanonicalShapeError> {
    if value.room.as_bytes().iter().all(|byte| *byte == 0) {
        return Err(CanonicalShapeError::new("zero registration room"));
    }
    if !value.level.is_known() {
        return Err(CanonicalShapeError::unknown(u16::from(value.level.0)));
    }
    if value.revision == 0 || value.issued_at_ms == 0 {
        return Err(CanonicalShapeError::new(
            "registration needs a revision and an issue time",
        ));
    }
    let channels = value.channels.as_slice();
    if channels
        .windows(2)
        .any(|pair| pair[0].channel >= pair[1].channel)
        || channels.iter().any(|choice| !choice.state.is_known())
    {
        return Err(CanonicalShapeError::new(
            "channel overrides must be sorted, distinct and known",
        ));
    }
    if value.is_clear() {
        if value.not_after_ms != 0 || !channels.is_empty() {
            return Err(CanonicalShapeError::new(
                "a clear registration carries no expiry or channels",
            ));
        }
    } else if value.not_after_ms <= value.issued_at_ms {
        return Err(CanonicalShapeError::new(
            "registration expires after it was issued",
        ));
    }
    Ok(())
}

extensions! {
    /// A sealed registration envelope's extension region. Every field is ignorable.
    pub struct SpaceWakeEnvelopeExt {}
}

/// The signed, sealed bytes a waker receives, without the signature.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceWakeRegistrationEnvelope {
    pub version: WireVersion,
    pub hpke_enc: [u8; 32],
    pub ciphertext: BoundedBytes<{ SPACE_WAKE_REGISTRATION_BODY_BYTES + 16 }>,
    pub ext: SpaceWakeEnvelopeExt,
}

impl SpaceWakeRegistrationEnvelope {
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.hpke_enc == [0; 32] || self.ciphertext.is_empty() {
            return Err(CanonicalShapeError::new("empty sealed registration"));
        }
        Ok(())
    }
}

extensions! {
    /// A complete sealed registration's extension region. Every field is ignorable.
    pub struct SealedSpaceWakeRegistrationExt {}
}

/// A registration sealed to one waker and signed by the member device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SealedSpaceWakeRegistration {
    pub version: WireVersion,
    pub hpke_enc: [u8; 32],
    pub ciphertext: BoundedBytes<{ SPACE_WAKE_REGISTRATION_BODY_BYTES + 16 }>,
    pub signature: Ed25519Signature,
    pub ext: SealedSpaceWakeRegistrationExt,
}

impl SealedSpaceWakeRegistration {
    /// The exact bytes the signature covers, in the same order as the sealed body.
    pub fn unsigned(&self) -> SpaceWakeRegistrationEnvelope {
        SpaceWakeRegistrationEnvelope {
            version: self.version,
            hpke_enc: self.hpke_enc,
            ciphertext: self.ciphertext.clone(),
            ext: SpaceWakeEnvelopeExt {
                unknown: self.ext.unknown.clone(),
            },
        }
    }

    pub fn validate_sealed_shape(&self) -> Result<(), CanonicalShapeError> {
        self.unsigned().validate_shape()
    }
}

macro_rules! canonical_space_wake {
    ($type:ty, $name:literal, $max:expr, $validator:expr, $nested:expr) => {
        impl private::Sealed for $type {}
        impl CanonicalBody for $type {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $max;
            const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;

            fn extensions(&self) -> Option<&dyn ExtensionRegion> {
                Some(&self.ext)
            }

            fn validate_nested_regions(&self) -> Result<(), CanonicalWireError> {
                ($nested)(self)
            }

            fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                ($validator)(self)
            }
        }
    };
}

canonical_space_wake!(
    SpaceWakeRegistration,
    "space-wake-registration-v1",
    SPACE_WAKE_REGISTRATION_BODY_BYTES,
    validate_registration,
    |value: &SpaceWakeRegistration| {
        value.stores.validate_field()?;
        value.channels.validate_field()
    }
);
canonical_space_wake!(
    SpaceWakeRegistrationEnvelope,
    "space-wake-registration-envelope-v1",
    SPACE_WAKE_ENVELOPE_BODY_BYTES,
    SpaceWakeRegistrationEnvelope::validate_shape,
    |_: &SpaceWakeRegistrationEnvelope| Ok(())
);

impl private::Sealed for SealedSpaceWakeRegistration {}
impl CanonicalBody for SealedSpaceWakeRegistration {
    const BODY_NAME: &'static str = "sealed-space-wake-registration-v1";
    const MAX_BODY_BYTES: usize = SPACE_WAKE_SEALED_BODY_BYTES;
    const MAX_EXTENSION_BYTES: usize = SMALL_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_nested_regions(&self) -> Result<(), CanonicalWireError> {
        self.unsigned()
            .validate_shape()
            .map_err(|error| CanonicalWireError::InvalidShape {
                body_name: "sealed-space-wake-registration-v1",
                error,
            })
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.validate_sealed_shape()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registration() -> SpaceWakeRegistration {
        SpaceWakeRegistration {
            version: WireVersion::new(),
            room: RoomId::from_bytes([1; 32]),
            stores: BoundedVec::new(vec![SpaceWakeStore {
                route: [2; 8],
                grant_id: GrantId::from_bytes([3; 16]),
                slot: SlotId::from_bytes([4; 16]),
            }])
            .unwrap(),
            level: SpaceWakeLevel::ALL,
            channels: BoundedVec::new(vec![
                SpaceWakeChannel {
                    channel: RoomChannelId::from_bytes([5; 32]),
                    state: SpaceWakeChannelState::MUTED,
                },
                SpaceWakeChannel {
                    channel: RoomChannelId::from_bytes([6; 32]),
                    state: SpaceWakeChannelState::ALL,
                },
            ])
            .unwrap(),
            revision: 7,
            issued_at_ms: 1_800_000_000_000,
            not_after_ms: 1_802_592_000_000,
            ext: SpaceWakeRegistrationExt::default(),
        }
    }

    #[test]
    fn a_registration_round_trips_and_a_clear_one_carries_nothing() {
        let value = registration();
        let bytes = crate::codec::encode_canonical_body(&value).unwrap();
        assert!(bytes.len() <= SPACE_WAKE_REGISTRATION_BODY_BYTES);
        assert_eq!(
            crate::codec::decode_canonical_body::<SpaceWakeRegistration>(&bytes).unwrap(),
            value
        );
        let clear = SpaceWakeRegistration {
            stores: BoundedVec::new(Vec::new()).unwrap(),
            channels: BoundedVec::new(Vec::new()).unwrap(),
            level: SpaceWakeLevel::MENTIONS,
            not_after_ms: 0,
            revision: 8,
            ..value
        };
        let bytes = crate::codec::encode_canonical_body(&clear).unwrap();
        assert_eq!(
            crate::codec::decode_canonical_body::<SpaceWakeRegistration>(&bytes).unwrap(),
            clear
        );
    }

    #[test]
    fn the_largest_registration_fits_its_bound() {
        let mut value = registration();
        value.stores = BoundedVec::new(
            (0..SPACE_WAKE_STORES)
                .map(|index| SpaceWakeStore {
                    route: [index as u8; 8],
                    grant_id: GrantId::from_bytes([index as u8 + 1; 16]),
                    slot: SlotId::from_bytes([index as u8 + 2; 16]),
                })
                .collect(),
        )
        .unwrap();
        value.channels = BoundedVec::new(
            (0..SPACE_WAKE_CHANNELS)
                .map(|index| SpaceWakeChannel {
                    channel: RoomChannelId::from_bytes([index as u8 + 1; 32]),
                    state: if index % 2 == 0 {
                        SpaceWakeChannelState::ALL
                    } else {
                        SpaceWakeChannelState::MUTED
                    },
                })
                .collect(),
        )
        .unwrap();
        value.channels = {
            let mut channels = value.channels.into_inner();
            channels.sort_by_key(|choice| choice.channel);
            BoundedVec::new(channels).unwrap()
        };
        let bytes = crate::codec::encode_canonical_body(&value).unwrap();
        assert!(bytes.len() <= SPACE_WAKE_REGISTRATION_BODY_BYTES);
        assert_eq!(
            crate::codec::decode_canonical_body::<SpaceWakeRegistration>(&bytes).unwrap(),
            value
        );
    }

    #[test]
    fn a_sealed_registration_carries_its_exact_unsigned_bytes() {
        let sealed = SealedSpaceWakeRegistration {
            version: WireVersion::new(),
            hpke_enc: [9; 32],
            ciphertext: BoundedBytes::new(vec![10; 128]).unwrap(),
            signature: Ed25519Signature::from_bytes([11; 64]),
            ext: SealedSpaceWakeRegistrationExt::default(),
        };
        let unsigned = crate::codec::encode_canonical_body(&sealed.unsigned()).unwrap();
        let complete = crate::codec::encode_canonical_body(&sealed).unwrap();
        assert!(complete.starts_with(&unsigned));
        assert_eq!(
            crate::codec::decode_canonical_body::<SealedSpaceWakeRegistration>(&complete).unwrap(),
            sealed
        );
    }

    #[test]
    fn unsorted_or_expired_registrations_are_refused() {
        let mut value = registration();
        value.channels = BoundedVec::new(vec![
            value.channels.as_slice()[1],
            value.channels.as_slice()[0],
        ])
        .unwrap();
        assert!(crate::codec::encode_canonical_body(&value).is_err());

        let mut value = registration();
        value.not_after_ms = value.issued_at_ms;
        assert!(crate::codec::encode_canonical_body(&value).is_err());

        let mut value = registration();
        value.level = SpaceWakeLevel(9);
        assert!(matches!(
            crate::codec::encode_canonical_body(&value),
            Err(CanonicalWireError::Unknown(
                crate::codec::UnknownPart::Kind(9)
            ))
        ));
    }
}
