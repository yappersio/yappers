//! Bounded CB children preserve canonical bytes, including unknown fields (I34).

#![deny(missing_docs, warnings)]
#![deny(clippy::unwrap_used, clippy::expect_used)]
#![deny(clippy::panic, clippy::indexing_slicing)]

use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{
        CanonicalBody, CanonicalWireError, UnknownPart, decode_canonical_body,
        decode_canonical_body_preserving_unknown, encode_canonical_body,
    },
};
use std::marker::PhantomData;

/// A separately length-delimited canonical child with its own extension boundary.
///
/// Debug is deliberately absent: tickets and sync children may contain secrets.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(transparent, bound = "")]
pub struct CanonicalBytes<T, const N: usize> {
    bytes: BoundedBytes<N>,
    #[serde(skip)]
    body: PhantomData<T>,
}

impl<T: CanonicalBody, const N: usize> CanonicalBytes<T, N> {
    /// Encodes a validated body with the house codec and checks this boundary's cap.
    pub fn from_value(value: &T) -> Result<Self, CanonicalWireError> {
        Self::from_bytes(encode_canonical_body(value)?)
    }

    /// Validates exact child bytes; Unknown remains a typed house-codec result.
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, CanonicalWireError> {
        let bytes = bounded_bytes(bytes, T::BODY_NAME)?;
        let value = Self {
            bytes,
            body: PhantomData,
        };
        value.decode()?;
        Ok(value)
    }

    /// Decodes the bounded child without discarding its retained original bytes.
    pub fn decode(&self) -> Result<T, CanonicalWireError> {
        decode_canonical_body(self.bytes.as_slice())
    }

    /// Retains canonical unknown entry bytes for counted, no-rights container storage.
    pub fn from_bytes_preserving_unknown(bytes: Vec<u8>) -> Result<Self, CanonicalWireError> {
        let bytes = bounded_bytes(bytes, T::BODY_NAME)?;
        let value = Self {
            bytes,
            body: PhantomData,
        };
        value.decode_preserving_unknown()?;
        Ok(value)
    }

    /// Inspects a retained entry without turning unknown semantics into permission.
    pub fn decode_preserving_unknown(
        &self,
    ) -> Result<(T, Option<UnknownPart>), CanonicalWireError> {
        decode_canonical_body_preserving_unknown(self.bytes.as_slice())
    }

    /// Borrows exact signed/hash input bytes, without the enclosing length prefix.
    pub fn as_bytes(&self) -> &[u8] {
        self.bytes.as_slice()
    }
}

/// Internal traversal of CB boundaries; primitives need no nested validation.
pub(crate) trait ValidateField {
    fn validate_field(&self) -> Result<(), CanonicalWireError> {
        Ok(())
    }
}

impl<T: CanonicalBody, const N: usize> ValidateField for CanonicalBytes<T, N> {
    fn validate_field(&self) -> Result<(), CanonicalWireError> {
        if T::RETAIN_UNKNOWN_IN_PARENT {
            self.decode_preserving_unknown().map(|_| ())
        } else {
            self.decode().map(|_| ())
        }
    }
}
impl<T: ValidateField> ValidateField for Option<T> {
    fn validate_field(&self) -> Result<(), CanonicalWireError> {
        if let Some(value) = self {
            value.validate_field()?;
        }
        Ok(())
    }
}
impl<T: ValidateField, const N: usize> ValidateField for BoundedVec<T, N> {
    fn validate_field(&self) -> Result<(), CanonicalWireError> {
        for value in self.as_slice() {
            value.validate_field()?;
        }
        Ok(())
    }
}
impl<A: ValidateField, B: ValidateField> ValidateField for (A, B) {
    fn validate_field(&self) -> Result<(), CanonicalWireError> {
        self.0.validate_field()?;
        self.1.validate_field()
    }
}
impl<const N: usize> ValidateField for BoundedBytes<N> {}
impl<const N: usize> ValidateField for [u8; N] {}
macro_rules! primitive {
    ($($ty:ty),* $(,)?) => { $(impl ValidateField for $ty {})* };
}
primitive!(bool, u8, u16, u32, u64, crate::wire::Ed25519Signature);

macro_rules! semantic_id {
    ($($ty:ty),* $(,)?) => { $(
        impl ValidateField for $ty {
            fn validate_field(&self) -> Result<(),CanonicalWireError> {
                if self.as_bytes().iter().all(|byte| *byte == 0) {
                    return Err(CanonicalWireError::InvalidShape {
                        body_name: stringify!($ty),
                        error: crate::codec::CanonicalShapeError::new("zero semantic identity"),
                    });
                }
                Ok(())
            }
        }
    )* };
}
semantic_id!(
    crate::ids::AccountId,
    crate::ids::DeviceId,
    crate::ids::DeliveryId,
    crate::ids::PacketId
);

/// Removes only the fixed signature field from an otherwise house-encoded body.
pub(crate) fn without_signature<T: CanonicalBody>(
    value: &T,
    offset: usize,
) -> Result<Vec<u8>, CanonicalWireError> {
    // A signature preimage is also an opaque evidence identity. Preserve an
    // unknown nested region here, just as an unknown own region is preserved.
    // Typed issuers/verifiers independently require Known before granting rights.
    let mut bytes = match encode_canonical_body(value) {
        Err(CanonicalWireError::Unknown(_)) => {
            super::encode_canonical_body_preserving_unknown(value)?
        }
        result => result?,
    };
    let end = offset
        .checked_add(64)
        .ok_or(CanonicalWireError::NonCanonical)?;
    if end > bytes.len() {
        return Err(CanonicalWireError::NonCanonical);
    }
    bytes.drain(offset..end);
    Ok(bytes)
}

/// Open code for payloads whose semantic family is supplied by its enclosing schema.
/// Named protocol families use their owning open registry instead.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(transparent)]
pub struct Code(
    /// Raw value; unknown values never imply permission or success.
    pub u16,
);
impl ValidateField for Code {}

/// Bounds canonical child bytes while preserving the owning body's error context.
pub(crate) fn bounded_bytes<const N: usize>(
    bytes: Vec<u8>,
    body_name: &'static str,
) -> Result<BoundedBytes<N>, CanonicalWireError> {
    let actual = bytes.len();
    BoundedBytes::new(bytes).map_err(|_| CanonicalWireError::BodyTooLarge {
        body_name,
        actual,
        max: N,
    })
}

/// Preserves a child's Unknown classification without converting it into corruption.
pub(crate) fn child_error(error: CanonicalWireError) -> crate::codec::CanonicalShapeError {
    match error {
        CanonicalWireError::Unknown(part) => crate::codec::CanonicalShapeError::from_unknown(part),
        _ => crate::codec::CanonicalShapeError::new("invalid canonical child"),
    }
}
