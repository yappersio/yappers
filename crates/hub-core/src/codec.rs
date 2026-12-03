//! Canonical Postcard boundary for explicit Hub wire bodies.
//!
//! P-FORWARD-COMPAT: an extensible body ends with one extension region, `ext`, a strictly
//! ascending list of numbered fields an older build keeps byte for byte and otherwise skips:
//!
//! ```text
//! ext   := absent                      -- the only encoding of an empty region
//!        | varint(len) entry+          -- len = byte length of the entries, >= 1
//! entry := varint(field) varint(vlen) value[vlen]
//! ```
//!
//! An even field is ignorable; an odd field is critical, and a body holding a critical field this
//! build does not know decodes as [`CanonicalWireError::Unknown`]. So does a body naming a kind
//! code this build does not know (an open kind). Unknown is never malformed: truncation,
//! non-canonical bytes and broken bounds stay hard rejects.

use serde::{
    Deserialize, Deserializer, Serialize,
    de::{self, DeserializeOwned, Visitor},
};

use crate::{
    frame::{FrameError, decode_frame, encode_frame},
    limits::MAX_EXTENSION_ENTRIES,
    message::MessageType,
};

mod child_stream;
pub use child_stream::{CanonicalChildIoError, read_canonical_child, write_canonical_child};
mod children;
pub use children::{CanonicalBytes, Code};
pub(crate) use children::{ValidateField, bounded_bytes, child_error, without_signature};

pub(crate) mod private {
    pub trait Sealed {}
}

/// Marker implemented only by explicit canonical bodies owned by `hub-core`.
///
/// ```compile_fail
/// use hub_core::{codec::WireBody, message::MessageType};
/// use serde::{Deserialize, Serialize};
///
/// #[derive(Serialize, Deserialize)]
/// struct ExternalBody;
///
/// impl WireBody for ExternalBody {
///     const MESSAGE_TYPE: MessageType = MessageType::Receipt;
/// }
/// ```
#[allow(private_bounds)]
pub trait CanonicalBody: private::Sealed + Serialize + DeserializeOwned {
    const BODY_NAME: &'static str;
    /// Part of the wire contract: never raised after v1. An extensible body's bound holds its
    /// largest core encoding plus `MAX_EXTENSION_BYTES`.
    const MAX_BODY_BYTES: usize;
    /// The most bytes this body's extension region may encode to, its length prefix included;
    /// 0 for a body that has no region.
    ///
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = 0;
    /// Selective container entries may retain canonical unknown semantics as opaque
    /// counted data. Such entries confer no rights until a strict decode succeeds.
    const RETAIN_UNKNOWN_IN_PARENT: bool = false;

    /// This value's extension region, the last element of its encoding; `None` for a shape that
    /// carries none.
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        None
    }

    /// Regions in nested canonical bodies do not end this body's encoding.
    fn validate_nested_regions(&self) -> Result<(), CanonicalWireError> {
        Ok(())
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        Ok(())
    }
}

/// One extension region, as the `extensions!` macro declares it.
pub trait ExtensionRegion {
    /// Whether the region holds no field, and so is absent from the encoding.
    fn is_empty(&self) -> bool;
    /// The lowest critical (odd) field this build does not know.
    fn unknown_critical(&self) -> Option<u16>;
    /// How many fields the region holds, known and unknown.
    fn entries(&self) -> usize;
    /// The region's encoded length with its length prefix; 0 when empty.
    fn encoded_len(&self) -> usize;
}

/// The fields of one extension region this build does not know, kept verbatim and in field order
/// so a re-encoding gives back the bytes as received.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct UnknownFields(Vec<(u16, Vec<u8>)>);

impl UnknownFields {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Each unknown field's number and value bytes, ascending by number.
    pub fn iter(&self) -> impl Iterator<Item = (u16, &[u8])> {
        self.0
            .iter()
            .map(|(field, value)| (*field, value.as_slice()))
    }

    /// D2: the lowest odd field, which an older reader may not ignore.
    #[must_use]
    pub fn critical(&self) -> Option<u16> {
        self.0
            .iter()
            .map(|(field, _)| *field)
            .find(|field| field % 2 == 1)
    }

    pub(crate) fn push(&mut self, field: u16, value: Vec<u8>) {
        self.0.push((field, value));
    }
}

/// Declares an extension region: each known field by number, read as `Option` of its type, plus
/// the fields this build does not know. The struct sits last in its body, named `ext`.
///
/// A known field's value is the canonical Postcard encoding of its type, filling its entry
/// exactly. The containing body validates its known values' shapes.
macro_rules! extensions {
    (
        $(#[$meta:meta])*
        pub struct $name:ident {
            $($(#[$field_meta:meta])* $number:literal => $field:ident: $type:ty),* $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Debug, Default, PartialEq, Eq)]
        pub struct $name {
            $($(#[$field_meta])* pub $field: Option<$type>,)*
            /// The fields this build does not know, kept verbatim.
            pub unknown: $crate::codec::UnknownFields,
        }

        impl $name {
            fn region_entries(&self) -> Result<Vec<u8>, ::postcard::Error> {
                #[allow(unused_mut)]
                let mut known: Vec<(u16, Vec<u8>)> = Vec::new();
                $(
                    if let Some(value) = &self.$field {
                        known.push(($number, ::postcard::to_allocvec(value)?));
                    }
                )*
                Ok($crate::codec::encode_region_entries(known, &self.unknown))
            }
        }

        impl $crate::codec::ExtensionRegion for $name {
            fn is_empty(&self) -> bool {
                $(self.$field.is_none() &&)* self.unknown.is_empty()
            }

            fn unknown_critical(&self) -> Option<u16> {
                self.unknown.critical()
            }

            fn entries(&self) -> usize {
                $(usize::from(self.$field.is_some()) +)* self.unknown.len()
            }

            fn encoded_len(&self) -> usize {
                match self.region_entries() {
                    Ok(entries) if entries.is_empty() => 0,
                    Ok(entries) => $crate::codec::varint_len(entries.len()) + entries.len(),
                    Err(_) => usize::MAX,
                }
            }
        }

        impl ::serde::Serialize for $name {
            fn serialize<S: ::serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                let entries = self.region_entries().map_err(::serde::ser::Error::custom)?;
                serializer.serialize_bytes(&entries)
            }
        }

        impl<'de> ::serde::Deserialize<'de> for $name {
            fn deserialize<D: ::serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let raw = <$crate::codec::RawRegion as ::serde::Deserialize>::deserialize(
                    deserializer,
                )?;
                #[allow(unused_mut)]
                let mut region = Self::default();
                for (field, value) in raw.into_entries() {
                    #[allow(clippy::match_single_binding)]
                    match field {
                        $(
                            $number => {
                                region.$field = Some(
                                    $crate::codec::decode_extension_value(&value)
                                        .map_err(::serde::de::Error::custom)?,
                                );
                            }
                        )*
                        _ => region.unknown.push(field, value),
                    }
                }
                Ok(region)
            }
        }
    };
}
pub(crate) use extensions;

/// A `Debug` that names the type and never its private fields.
macro_rules! redacted_debug {
    ($($type:ty),+ $(,)?) => {$(
        impl std::fmt::Debug for $type {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str(concat!(stringify!($type), "([REDACTED])"))
            }
        }
    )+};
}
pub(crate) use redacted_debug;

/// Implements [`CanonicalBody`] for a body owned by this crate:
///
/// ```text
/// canonical_body!(Type, "name-v1", MAX_BYTES[, validator [=> map]][; ext = CAP][; wire = TYPE]);
/// ```
///
/// `validator` is a function of `&Type` whose error maps to `invalid name-v1`, or through `map`
/// when given. `ext = CAP` declares the body's extension region, its field `ext`, capped at `CAP`
/// bytes. `wire = TYPE` also implements [`WireBody`] with that message type.
/// `forward_ext = field, CAP` forwards the region of a final nested canonical
/// body, so its empty-region encoding is omitted at this boundary too.
macro_rules! canonical_body {
    (
        $type:ty, $name:literal, $max:expr
        $(, $validator:expr $(=> $map:expr)?)?
        $(; ext = $ext:expr)?
        $(; forward_ext = $field:ident, $forward_cap:expr)?
        $(; nested = $nested:expr)?
        $(; wire = $message_type:expr)?
        $(;)?
    ) => {
        impl $crate::codec::private::Sealed for $type {}

        impl $crate::codec::CanonicalBody for $type {
            const BODY_NAME: &'static str = $name;
            /// bound: object -- the size of one item; nothing accumulates.
            const MAX_BODY_BYTES: usize = $max;
            $(
                /// bound: object -- the size of one item; nothing accumulates.
                const MAX_EXTENSION_BYTES: usize = $ext;

                fn extensions(&self) -> Option<&dyn $crate::codec::ExtensionRegion> {
                    Some(&self.ext)
                }
            )?
            $(
                /// bound: object -- the size of one item; nothing accumulates.
                const MAX_EXTENSION_BYTES: usize = $forward_cap;

                fn extensions(&self) -> Option<&dyn $crate::codec::ExtensionRegion> {
                    $crate::codec::CanonicalBody::extensions(&self.$field)
                }
            )?
            $(
                fn validate_nested_regions(&self) -> Result<(), $crate::codec::CanonicalWireError> {
                    ($nested)(self)
                }
            )?
            $(
                fn validate_shape(&self) -> Result<(), $crate::codec::CanonicalShapeError> {
                    ($validator)(self).map_err($crate::codec::shape_error_map!($name $(, $map)?))
                }
            )?
        }

        $(
            impl $crate::codec::WireBody for $type {
                const MESSAGE_TYPE: $crate::message::MessageType = $message_type;
            }
        )?
    };
}
pub(crate) use canonical_body;

/// The error map [`canonical_body!`] gives a validator: the one named, or `invalid <name>`.
macro_rules! shape_error_map {
    ($name:literal) => {
        |_| $crate::codec::CanonicalShapeError::new(concat!("invalid ", $name))
    };
    ($name:literal, $map:expr) => {
        $map
    };
}
pub(crate) use shape_error_map;

extensions! {
    /// A region this build knows no field of: every extensible body that has declared none yet.
    pub struct OpaqueExtensions {}
}

impl OpaqueExtensions {
    /// An absent region, also usable by constant wire constructors.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            unknown: UnknownFields(Vec::new()),
        }
    }
}

/// Writes a region's entries, known and unknown merged in ascending field order, without the
/// region's own length prefix. Fields never repeat: decoding routes every known number to its
/// known slot.
pub(crate) fn encode_region_entries(
    mut entries: Vec<(u16, Vec<u8>)>,
    unknown: &UnknownFields,
) -> Vec<u8> {
    entries.extend(unknown.0.iter().cloned());
    entries.sort_unstable_by_key(|(field, _)| *field);
    let mut encoded = Vec::new();
    for (field, value) in entries {
        write_varint(&mut encoded, u64::from(field));
        write_varint(&mut encoded, value.len() as u64);
        encoded.extend_from_slice(&value);
    }
    encoded
}

/// Decodes one known field's value, which must fill its entry exactly.
pub(crate) fn decode_extension_value<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, &'static str> {
    match postcard::take_from_bytes::<T>(bytes) {
        Ok((value, [])) => Ok(value),
        Ok(_) => Err("extension value has trailing bytes"),
        Err(_) => Err("extension value does not decode"),
    }
}

/// The length of `value` as a Postcard varint.
pub(crate) const fn varint_len(value: usize) -> usize {
    let mut len = 1;
    let mut rest = value >> 7;
    while rest != 0 {
        len += 1;
        rest >>= 7;
    }
    len
}

fn write_varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push((value as u8) | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

/// Reads one LEB128 varint of at most `max_len` bytes. An overlong form is read here and refused
/// by the canonical re-encoding check.
fn read_varint(bytes: &[u8], max_len: usize) -> Result<(u64, &[u8]), &'static str> {
    let mut value = 0_u64;
    for (index, byte) in bytes.iter().enumerate().take(max_len) {
        value |= u64::from(byte & 0x7f) << (7 * index);
        if byte & 0x80 == 0 {
            return Ok((value, &bytes[index + 1..]));
        }
    }
    Err("extension varint is truncated or too long")
}

/// A region's entries as framed on the wire, before known fields are told from unknown ones.
pub(crate) struct RawRegion(Vec<(u16, Vec<u8>)>);

impl RawRegion {
    pub(crate) fn into_entries(self) -> Vec<(u16, Vec<u8>)> {
        self.0
    }

    fn parse(mut bytes: &[u8]) -> Result<Self, &'static str> {
        let mut entries = Vec::new();
        let mut previous = 0_u16;
        while !bytes.is_empty() {
            let (field, rest) = read_varint(bytes, 3)?;
            let field = u16::try_from(field).map_err(|_| "extension field exceeds u16")?;
            if field <= previous {
                return Err("extension fields must be nonzero and strictly ascending");
            }
            let (len, rest) = read_varint(rest, 5)?;
            let len = usize::try_from(len).map_err(|_| "extension value length overflows")?;
            if len > rest.len() {
                return Err("extension value overruns its region");
            }
            entries.push((field, rest[..len].to_vec()));
            bytes = &rest[len..];
            previous = field;
        }
        Ok(Self(entries))
    }
}

impl<'de> Deserialize<'de> for RawRegion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct RegionVisitor;

        impl Visitor<'_> for RegionVisitor {
            type Value = RawRegion;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("an extension region")
            }

            fn visit_bytes<E: de::Error>(self, bytes: &[u8]) -> Result<RawRegion, E> {
                RawRegion::parse(bytes).map_err(E::custom)
            }
        }

        deserializer.deserialize_bytes(RegionVisitor)
    }
}

/// Canonical body that may appear directly after a Hub frame header.
#[allow(private_bounds)]
pub trait WireBody: CanonicalBody {
    const MESSAGE_TYPE: MessageType;
}

pub fn encode_canonical_body<T: CanonicalBody>(value: &T) -> Result<Vec<u8>, CanonicalWireError> {
    encode_canonical_body_with_limit(value, T::MAX_BODY_BYTES)
}

fn encode_canonical_body_with_limit<T: CanonicalBody>(
    value: &T,
    max_body_bytes: usize,
) -> Result<Vec<u8>, CanonicalWireError> {
    value.validate_nested_regions()?;
    value.validate_shape().map_err(shape_error::<T>)?;
    validate_extensions(value)?;
    let encoded = serialize_canonical(value, max_body_bytes)?;
    validate_canonical_body_len_with_limit::<T>(encoded.len(), max_body_bytes)?;
    Ok(encoded)
}

/// [`encode_canonical_body`] keeping a critical unknown nested region as data:
/// the caller reports it as an opaque record (P-FORWARD-COMPAT slice 4). The
/// body and its nested regions are still held to their shapes and caps.
pub(crate) fn encode_canonical_body_opaque<T: CanonicalBody>(
    value: &T,
) -> Result<Vec<u8>, CanonicalWireError> {
    value.validate_shape().map_err(shape_error::<T>)?;
    validate_extensions(value)?;
    let encoded = serialize_canonical(value, T::MAX_BODY_BYTES)?;
    validate_canonical_body_len_with_limit::<T>(encoded.len(), T::MAX_BODY_BYTES)?;
    Ok(encoded)
}

/// Serializes `value` with an empty extension region left off the end. A body longer than
/// `max_body_bytes` even without the region is refused before it is written.
fn serialize_canonical<T: CanonicalBody>(
    value: &T,
    max_body_bytes: usize,
) -> Result<Vec<u8>, CanonicalWireError> {
    let region_absent = value.extensions().is_some_and(ExtensionRegion::is_empty);
    let encoded_len =
        postcard::experimental::serialized_size(value).map_err(CanonicalWireError::Encode)?;
    let canonical_len = encoded_len - usize::from(region_absent);
    validate_canonical_body_len_with_limit::<T>(canonical_len, max_body_bytes)?;

    let mut encoded = vec![0_u8; encoded_len];
    let written = postcard::to_slice(value, &mut encoded)
        .map_err(CanonicalWireError::Encode)?
        .len();
    if written != encoded_len {
        return Err(CanonicalWireError::InconsistentEncodedLength {
            measured: encoded_len,
            written,
        });
    }
    // An empty region encodes as its zero length prefix, the body's last byte.
    // A body whose encoding does not end with that byte declares a region that
    // is not its tail (a signature or a hash follows it): trimming would cut
    // that field instead, so it is refused rather than silently corrupted.
    if region_absent && encoded.last() != Some(&0) {
        return Err(CanonicalWireError::RegionNotTrailing {
            body_name: T::BODY_NAME,
        });
    }
    encoded.truncate(canonical_len);
    Ok(encoded)
}

/// Holds an extension region to its caps: [`MAX_EXTENSION_ENTRIES`] fields and the body's
/// `MAX_EXTENSION_BYTES`, unknown fields counting in full.
fn validate_extensions<T: CanonicalBody>(value: &T) -> Result<(), CanonicalWireError> {
    let Some(region) = value.extensions() else {
        return Ok(());
    };
    validate_region_size(region, T::MAX_EXTENSION_BYTES, T::BODY_NAME)
}

fn validate_region_size(
    region: &dyn ExtensionRegion,
    max: usize,
    body_name: &'static str,
) -> Result<(), CanonicalWireError> {
    let entries = region.entries();
    let bytes = region.encoded_len();
    if entries > MAX_EXTENSION_ENTRIES || bytes > max {
        return Err(CanonicalWireError::ExtensionTooLarge {
            body_name,
            entries,
            bytes,
        });
    }
    Ok(())
}

pub(crate) fn validate_nested_region(
    region: &dyn ExtensionRegion,
    max: usize,
    body_name: &'static str,
) -> Result<(), CanonicalWireError> {
    validate_region_size(region, max, body_name)?;
    if let Some(field) = region.unknown_critical() {
        return Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(
            field,
        )));
    }
    Ok(())
}

pub(crate) fn validate_nested_body<T: CanonicalBody>(body: &T) -> Result<(), CanonicalWireError> {
    body.validate_nested_regions()?;
    if let Some(region) = body.extensions() {
        validate_nested_region(region, T::MAX_EXTENSION_BYTES, T::BODY_NAME)?;
    }
    Ok(())
}

/// [`validate_nested_body`] for a body whose critical unknown region is
/// reported separately instead of refused: its size is still held to its cap
/// (P-FORWARD-COMPAT D2).
pub(crate) fn validate_nested_body_size<T: CanonicalBody>(
    body: &T,
) -> Result<(), CanonicalWireError> {
    body.validate_nested_regions()?;
    if let Some(region) = body.extensions() {
        validate_region_size(region, T::MAX_EXTENSION_BYTES, T::BODY_NAME)?;
    }
    Ok(())
}

pub fn decode_canonical_body<T: CanonicalBody>(bytes: &[u8]) -> Result<T, CanonicalWireError> {
    validate_canonical_body_len::<T>(bytes.len())?;
    let value = match parse_canonical_body::<T>(bytes) {
        Ok(value) => {
            if serialize_canonical(&value, usize::MAX)? != bytes {
                return Err(CanonicalWireError::NonCanonical);
            }
            value
        }
        Err(CanonicalWireError::Decode(postcard::Error::DeserializeUnexpectedEnd))
            if T::MAX_EXTENSION_BYTES > 0 =>
        {
            restore_region::<T>(bytes)?
        }
        Err(error) => return Err(error),
    };
    validate_extensions(&value)?;
    if let Err(error) = value.validate_shape()
        && let Some(part) = error.unknown_part()
    {
        return Err(CanonicalWireError::Unknown(part));
    }
    if let Some(field) = value
        .extensions()
        .and_then(ExtensionRegion::unknown_critical)
    {
        return Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(
            field,
        )));
    }
    Ok(value)
}

mod retained;
pub use retained::{
    decode_canonical_body_preserving_unknown, encode_canonical_body_preserving_unknown,
};

/// Reads a body that ends where its extension region would begin: the canonical encoding of an
/// empty region, which the region read must be, and the bytes exactly the canonical encoding of the
/// value read. A complete core still reports its shape/noncanonical error;
/// appending a byte must never repair a truncated nonempty region.
fn restore_region<T: CanonicalBody>(bytes: &[u8]) -> Result<T, CanonicalWireError> {
    let truncated = || CanonicalWireError::Decode(postcard::Error::DeserializeUnexpectedEnd);
    let mut restored = bytes.to_vec();
    restored.push(0);
    let (value, remainder) = postcard::take_from_bytes::<T>(&restored).map_err(|_| truncated())?;
    if !remainder.is_empty() || value.extensions().is_none_or(|region| !region.is_empty()) {
        return Err(truncated());
    }
    validate_parsed_body(&value, remainder)?;
    if serialize_canonical(&value, usize::MAX)? != bytes {
        return Err(CanonicalWireError::NonCanonical);
    }
    Ok(value)
}

/// Parses `bytes` as a whole body. A value naming a kind this build does not know parses, for the
/// caller to report once the bytes prove canonical; when bytes follow it, they are that kind's
/// payload, which this build cannot read, so the body is unknown at once.
fn parse_canonical_body<T: CanonicalBody>(bytes: &[u8]) -> Result<T, CanonicalWireError> {
    let (value, remainder) =
        postcard::take_from_bytes::<T>(bytes).map_err(CanonicalWireError::Decode)?;
    validate_parsed_body(&value, remainder)?;
    Ok(value)
}

fn validate_parsed_body<T: CanonicalBody>(
    value: &T,
    remainder: &[u8],
) -> Result<(), CanonicalWireError> {
    value.validate_nested_regions()?;
    let shape = value.validate_shape();
    let unknown = shape.err().and_then(CanonicalShapeError::unknown_part);
    if !remainder.is_empty() {
        return Err(match unknown {
            Some(part) => CanonicalWireError::Unknown(part),
            None => CanonicalWireError::TrailingBytes {
                actual: remainder.len(),
            },
        });
    }
    if unknown.is_none() {
        shape.map_err(shape_error::<T>)?;
    }
    Ok(())
}

fn shape_error<T: CanonicalBody>(error: CanonicalShapeError) -> CanonicalWireError {
    match error.unknown_part() {
        Some(part) => CanonicalWireError::Unknown(part),
        None => CanonicalWireError::InvalidShape {
            body_name: T::BODY_NAME,
            error,
        },
    }
}

pub fn encode_wire_frame<T: WireBody>(value: &T) -> Result<Vec<u8>, CanonicalWireError> {
    let body = encode_canonical_body(value)?;
    encode_frame(T::MESSAGE_TYPE, &body).map_err(CanonicalWireError::Frame)
}

/// A frame whose message code, version or flags this build does not know is unknown, never
/// malformed: the reader stops at the header field it cannot interpret.
pub fn decode_wire_frame<T: WireBody>(bytes: &[u8]) -> Result<T, CanonicalWireError> {
    let frame = decode_frame(bytes).map_err(frame_error)?;
    if frame.header.message_type() != T::MESSAGE_TYPE {
        return Err(CanonicalWireError::UnexpectedMessageType {
            expected: T::MESSAGE_TYPE,
            actual: frame.header.message_type(),
        });
    }
    decode_canonical_body(frame.body)
}

/// A frame error as the codec reports it: a message code, version or flag this build
/// does not know is unknown, never malformed.
pub(crate) fn frame_error(error: FrameError) -> CanonicalWireError {
    match error {
        FrameError::UnknownMessageType(code) => {
            CanonicalWireError::Unknown(UnknownPart::Kind(code))
        }
        FrameError::UnsupportedVersion(version) => {
            CanonicalWireError::Unknown(UnknownPart::FrameVersion(version))
        }
        FrameError::UnsupportedFlags(flags) => {
            CanonicalWireError::Unknown(UnknownPart::FrameFlags(flags))
        }
        error => CanonicalWireError::Frame(error),
    }
}

fn validate_canonical_body_len<T: CanonicalBody>(actual: usize) -> Result<(), CanonicalWireError> {
    validate_canonical_body_len_with_limit::<T>(actual, T::MAX_BODY_BYTES)
}

fn validate_canonical_body_len_with_limit<T: CanonicalBody>(
    actual: usize,
    max_body_bytes: usize,
) -> Result<(), CanonicalWireError> {
    if actual > max_body_bytes {
        return Err(CanonicalWireError::BodyTooLarge {
            body_name: T::BODY_NAME,
            actual,
            max: max_body_bytes,
        });
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum CanonicalWireError {
    #[error("canonical body is too large for {body_name}: {actual} > {max}")]
    BodyTooLarge {
        body_name: &'static str,
        actual: usize,
        max: usize,
    },
    #[error("failed to encode canonical body: {0}")]
    Encode(postcard::Error),
    #[error("failed to decode canonical body: {0}")]
    Decode(postcard::Error),
    #[error("canonical {body_name} shape is invalid: {error}")]
    InvalidShape {
        body_name: &'static str,
        error: CanonicalShapeError,
    },
    #[error("body encoded length changed between measurement and write: {measured} != {written}")]
    InconsistentEncodedLength { measured: usize, written: usize },
    #[error("body has trailing bytes: {actual}")]
    TrailingBytes { actual: usize },
    #[error("body uses a non-canonical encoding")]
    NonCanonical,
    #[error("extension region of {body_name} is over its caps: {entries} fields, {bytes} bytes")]
    ExtensionTooLarge {
        body_name: &'static str,
        entries: usize,
        bytes: usize,
    },
    /// D4: the body names a kind or holds a critical field this build does not know. It is well
    /// formed as far as this build can tell; each category has its own fallback for it.
    #[error("body is unknown to this build: {0:?}")]
    Unknown(UnknownPart),
    #[error("unexpected message type: expected {expected:?}, got {actual:?}")]
    UnexpectedMessageType {
        expected: MessageType,
        actual: MessageType,
    },
    #[error(transparent)]
    Frame(FrameError),
    /// The body declares an extension region that does not end its encoding,
    /// so an empty one cannot be left off: a coding error in the body's type.
    #[error("{body_name} declares an extension region that does not end its encoding")]
    RegionNotTrailing { body_name: &'static str },
}

/// What part of a body this build does not know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnknownPart {
    /// A kind code at an extension point (D3), or a frame's message code.
    Kind(u16),
    /// The lowest critical extension field this build does not know (D2).
    CriticalField(u16),
    /// A frame of another wire version (ADR 0064): always critical.
    FrameVersion(u16),
    /// A frame with flags this build does not know (ADR 0064): always critical.
    FrameFlags(u32),
}

impl UnknownPart {
    /// Whether the unknown part is critical: an odd kind code or an odd field. An ignorable
    /// (even) kind goes no further than its own category. Another frame version or unknown
    /// frame flags are always critical.
    #[must_use]
    pub const fn is_critical(self) -> bool {
        match self {
            Self::Kind(code) | Self::CriticalField(code) => code % 2 == 1,
            Self::FrameVersion(_) | Self::FrameFlags(_) => true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{reason}")]
pub struct CanonicalShapeError {
    reason: &'static str,
    unknown: Option<UnknownPart>,
}

impl CanonicalShapeError {
    #[must_use]
    pub const fn new(reason: &'static str) -> Self {
        Self {
            reason,
            unknown: None,
        }
    }

    /// An open kind's code this build does not know; the codec reports the body as
    /// [`CanonicalWireError::Unknown`].
    #[must_use]
    pub const fn unknown(kind: u16) -> Self {
        Self::from_unknown(UnknownPart::Kind(kind))
    }

    /// A nested body this build does not know, such as a raw-byte payload whose own decode
    /// reported [`CanonicalWireError::Unknown`]: the containing body is unknown alike.
    #[must_use]
    pub const fn from_unknown(part: UnknownPart) -> Self {
        Self {
            reason: "body is unknown to this build",
            unknown: Some(part),
        }
    }

    #[must_use]
    pub const fn reason(self) -> &'static str {
        self.reason
    }

    #[must_use]
    pub const fn unknown_part(self) -> Option<UnknownPart> {
        self.unknown
    }
}

#[cfg(test)]
mod tests {
    use serde::{Deserialize, Serialize};

    use super::*;
    use crate::{
        bounded::{BoundedBytes, BoundedString, BoundedVec},
        governance::GovernanceRefs,
        ids::AccountId,
        limits::{ACCOUNT_VIEW_SNAPSHOT_BYTES, RECEIPT_BODY_BYTES},
        manifest::{ActiveDevices, DeviceManifest, ManifestIdBody, derive_manifest_id},
        message::MessageType,
        view::{AccountReductionIdBody, AccountReductionSnapshot, derive_account_view_id},
        wire::WireVersion,
    };

    #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
    struct TestReceiptBody {
        sequence: u16,
        payload: BoundedBytes<4>,
    }

    impl private::Sealed for TestReceiptBody {}

    impl CanonicalBody for TestReceiptBody {
        const BODY_NAME: &'static str = "test-receipt";
        const MAX_BODY_BYTES: usize = RECEIPT_BODY_BYTES;
    }

    impl WireBody for TestReceiptBody {
        const MESSAGE_TYPE: MessageType = MessageType::Receipt;
    }

    #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
    struct TestReceiptBytes(BoundedBytes<RECEIPT_BODY_BYTES>);

    impl private::Sealed for TestReceiptBytes {}

    impl CanonicalBody for TestReceiptBytes {
        const BODY_NAME: &'static str = "test-receipt-bytes";
        const MAX_BODY_BYTES: usize = RECEIPT_BODY_BYTES;
    }

    impl WireBody for TestReceiptBytes {
        const MESSAGE_TYPE: MessageType = MessageType::Receipt;
    }

    #[test]
    fn canonical_body_and_frame_round_trip() {
        let value = TestReceiptBody {
            sequence: 7,
            payload: BoundedBytes::new(vec![1, 2, 3, 4]).unwrap(),
        };

        let body = encode_canonical_body(&value).unwrap();
        assert_eq!(
            decode_canonical_body::<TestReceiptBody>(&body).unwrap(),
            value
        );

        let frame = encode_wire_frame(&value).unwrap();
        assert_eq!(decode_wire_frame::<TestReceiptBody>(&frame).unwrap(), value);
    }

    #[test]
    fn canonical_body_rejects_trailing_and_truncated_bytes() {
        let value = TestReceiptBody {
            sequence: 1,
            payload: BoundedBytes::new(vec![7]).unwrap(),
        };
        let mut trailing = encode_canonical_body(&value).unwrap();
        trailing.push(0);

        assert!(matches!(
            decode_canonical_body::<TestReceiptBody>(&trailing),
            Err(CanonicalWireError::TrailingBytes { actual: 1 })
        ));

        let mut truncated = encode_canonical_body(&value).unwrap();
        truncated.pop();
        assert!(matches!(
            decode_canonical_body::<TestReceiptBody>(&truncated),
            Err(CanonicalWireError::Decode(_))
        ));
    }

    #[test]
    fn canonical_body_rejects_overlong_varint() {
        // sequence=1 encoded as an overlong two-byte varint, followed by empty bytes.
        let non_canonical = [0x81, 0x00, 0x00];

        assert!(matches!(
            decode_canonical_body::<TestReceiptBody>(&non_canonical),
            Err(CanonicalWireError::NonCanonical)
        ));
    }

    #[test]
    fn canonical_frame_rejects_wrong_registered_body_type() {
        let value = TestReceiptBody {
            sequence: 1,
            payload: BoundedBytes::new(vec![]).unwrap(),
        };
        let mut frame = encode_wire_frame(&value).unwrap();
        frame[6..8].copy_from_slice(&MessageType::Packet.code().to_be_bytes());

        assert!(matches!(
            decode_wire_frame::<TestReceiptBody>(&frame),
            Err(CanonicalWireError::UnexpectedMessageType {
                expected: MessageType::Receipt,
                actual: MessageType::Packet,
            })
        ));
    }

    #[test]
    fn canonical_encoding_accepts_exact_limit_and_rejects_plus_one() {
        let exact_payload = vec![0_u8; RECEIPT_BODY_BYTES - 2];
        let exact = TestReceiptBytes(BoundedBytes::new(exact_payload).unwrap());
        assert_eq!(
            encode_canonical_body(&exact).unwrap().len(),
            RECEIPT_BODY_BYTES
        );

        let oversized_payload = vec![0_u8; RECEIPT_BODY_BYTES - 1];
        let oversized = TestReceiptBytes(BoundedBytes::new(oversized_payload).unwrap());
        assert!(matches!(
            encode_canonical_body(&oversized),
            Err(CanonicalWireError::BodyTooLarge {
                body_name: "test-receipt-bytes",
                actual,
                max: RECEIPT_BODY_BYTES,
            }) if actual == RECEIPT_BODY_BYTES + 1
        ));
    }

    #[test]
    fn account_view_snapshot_limit_accepts_boundary_and_rejects_plus_one() {
        assert!(
            validate_canonical_body_len::<AccountReductionSnapshot>(ACCOUNT_VIEW_SNAPSHOT_BYTES)
                .is_ok()
        );
        assert!(matches!(
            validate_canonical_body_len::<AccountReductionSnapshot>(
                ACCOUNT_VIEW_SNAPSHOT_BYTES + 1
            ),
            Err(CanonicalWireError::BodyTooLarge {
                body_name: "account-view-snapshot-v1",
                actual,
                max,
            }) if actual == ACCOUNT_VIEW_SNAPSHOT_BYTES + 1
                && max == ACCOUNT_VIEW_SNAPSHOT_BYTES
        ));
    }

    #[test]
    fn account_view_snapshot_full_encoder_enforces_injected_limit_and_public_constant() {
        let account_id = AccountId::from_bytes([1; 32]);
        let manifest_body = ManifestIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            account_id,
            generation: 1,
            governance_heads: GovernanceRefs::new(Vec::new()).unwrap(),
            active_devices: ActiveDevices::new(Vec::new()).unwrap(),
        };
        let id_body = AccountReductionIdBody {
            version: WireVersion::new(),
            account_id,
            manifest: DeviceManifest {
                version: WireVersion::new(),
                manifest_id: derive_manifest_id(&manifest_body).unwrap(),
                id_body: manifest_body,
            },
            source_heads: BoundedVec::new(Vec::new()).unwrap(),
            profile: None,
            space_directory: BoundedVec::new(Vec::new()).unwrap(),
        };
        let snapshot = AccountReductionSnapshot {
            version: WireVersion::new(),
            view_id: derive_account_view_id(&id_body).unwrap(),
            id_body,
        };
        let encoded = encode_canonical_body(&snapshot).unwrap();
        let exact_len = encoded.len();

        assert_eq!(
            encode_canonical_body_with_limit(&snapshot, exact_len).unwrap(),
            encoded
        );
        assert!(matches!(
            encode_canonical_body_with_limit(&snapshot, exact_len - 1),
            Err(CanonicalWireError::BodyTooLarge {
                body_name: "account-view-snapshot-v1",
                actual,
                max,
            }) if actual == exact_len && max == exact_len - 1
        ));
        assert_eq!(
            encode_canonical_body(&snapshot).unwrap(),
            encode_canonical_body_with_limit(&snapshot, ACCOUNT_VIEW_SNAPSHOT_BYTES).unwrap()
        );
    }

    extensions! {
        /// The region of a body as a build from before `note` and `strict_mode` reads it.
        pub struct ExtV1 {}
    }

    extensions! {
        /// The same region once a newer build knows an ignorable note and a critical unit flag.
        pub struct ExtCurrent {
            2 => note: BoundedString<16>,
            3 => strict_mode: (),
        }
    }

    macro_rules! test_body {
        ($body:ident, $ext:ty, $max_ext:expr, $known_kinds:expr) => {
            impl private::Sealed for $body {}

            impl CanonicalBody for $body {
                const BODY_NAME: &'static str = stringify!($body);
                const MAX_BODY_BYTES: usize = 3 + $max_ext;
                const MAX_EXTENSION_BYTES: usize = $max_ext;

                fn extensions(&self) -> Option<&dyn ExtensionRegion> {
                    Some(&self.ext)
                }

                fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
                    if $known_kinds.contains(&self.core) {
                        Ok(())
                    } else {
                        Err(CanonicalShapeError::unknown(self.core))
                    }
                }
            }
        };
    }

    /// `core` doubles as an open kind: the older build knows kinds 1 to 7, the newer one up to 9.
    #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
    struct TestV1 {
        core: u16,
        ext: ExtV1,
    }
    test_body!(TestV1, ExtV1, 32, [1, 2, 5, 6, 7]);

    #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
    struct TestCurrent {
        core: u16,
        ext: ExtCurrent,
    }
    test_body!(TestCurrent, ExtCurrent, 32, [1, 2, 3, 4, 5, 6, 7]);

    /// A body with room for 33 unit fields, to reach the entry cap before the byte cap.
    #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
    struct TestWide {
        core: u16,
        ext: ExtV1,
    }
    test_body!(TestWide, ExtV1, 128, [7]);

    /// A signed shape gone wrong: it names its signed body's region as its own
    /// although a signature follows it.
    #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
    struct Misdeclared {
        unsigned: TestV1,
        signature: [u8; 4],
    }

    impl private::Sealed for Misdeclared {}

    impl CanonicalBody for Misdeclared {
        const BODY_NAME: &'static str = "misdeclared";
        const MAX_BODY_BYTES: usize = 64;
        const MAX_EXTENSION_BYTES: usize = 32;

        fn extensions(&self) -> Option<&dyn ExtensionRegion> {
            Some(&self.unsigned.ext)
        }
    }

    /// The encoder refuses a body whose declared region does not end it,
    /// rather than leave off its last byte (the signature's): this class of
    /// shape can no longer go out corrupted.
    #[test]
    fn a_region_that_is_not_the_tail_is_refused() {
        let body = Misdeclared {
            unsigned: TestV1 {
                core: 7,
                ext: ExtV1::default(),
            },
            signature: [1, 2, 3, 4],
        };
        assert!(matches!(
            encode_canonical_body(&body),
            Err(CanonicalWireError::RegionNotTrailing {
                body_name: "misdeclared"
            })
        ));
    }

    /// Stand-ins for an id and a signature over a body's bytes.
    fn id(bytes: &[u8]) -> [u8; 32] {
        *blake3::hash(bytes).as_bytes()
    }

    fn signature(bytes: &[u8]) -> [u8; 32] {
        *blake3::keyed_hash(&[9; 32], bytes).as_bytes()
    }

    fn current(note: Option<&str>, strict_mode: bool) -> TestCurrent {
        TestCurrent {
            core: 7,
            ext: ExtCurrent {
                note: note.map(|note| BoundedString::new(note.to_owned()).unwrap()),
                strict_mode: strict_mode.then_some(()),
                unknown: UnknownFields::default(),
            },
        }
    }

    #[test]
    fn an_older_reader_keeps_an_ignorable_field_and_reencodes_it_byte_equal() {
        let bytes = encode_canonical_body(&current(Some("hi"), false)).unwrap();
        // core, region length 5, field 2 with a 3-byte value: the string "hi".
        assert_eq!(bytes, [7, 5, 2, 3, 2, b'h', b'i']);
        let signed = signature(&bytes);

        let read = decode_canonical_body::<TestV1>(&bytes).unwrap();
        assert_eq!(read.core, 7);
        assert_eq!(
            read.ext.unknown.iter().collect::<Vec<_>>(),
            [(2, [2, b'h', b'i'].as_slice())]
        );
        let reencoded = encode_canonical_body(&read).unwrap();
        assert_eq!(reencoded, bytes);
        assert_eq!(id(&reencoded), id(&bytes));
        assert_eq!(signature(&reencoded), signed);
    }

    #[test]
    fn an_older_reader_reports_a_critical_field_as_unknown() {
        for value in [current(None, true), current(Some("hi"), true)] {
            let bytes = encode_canonical_body(&value).unwrap();
            assert!(matches!(
                decode_canonical_body::<TestV1>(&bytes),
                Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
            ));
            assert_eq!(decode_canonical_body::<TestCurrent>(&bytes).unwrap(), value);
        }
        // A unit flag is an entry with an empty value.
        assert_eq!(
            encode_canonical_body(&current(None, true)).unwrap(),
            [7, 2, 3, 0]
        );
    }

    #[test]
    fn a_newer_reader_reads_both_and_a_core_only_body_reads_everywhere() {
        let core_only = encode_canonical_body(&TestV1 {
            core: 7,
            ext: ExtV1::default(),
        })
        .unwrap();
        assert_eq!(core_only, [7]);
        assert_eq!(
            encode_canonical_body(&current(None, false)).unwrap(),
            core_only
        );
        assert_eq!(
            decode_canonical_body::<TestCurrent>(&core_only).unwrap(),
            current(None, false)
        );
        assert!(
            decode_canonical_body::<TestV1>(&core_only)
                .unwrap()
                .ext
                .unknown
                .is_empty()
        );
        let full = current(Some("hi"), true);
        let bytes = encode_canonical_body(&full).unwrap();
        assert_eq!(decode_canonical_body::<TestCurrent>(&bytes).unwrap(), full);
    }

    #[test]
    fn an_older_reader_reports_a_kind_it_lacks_as_unknown_with_its_criticality() {
        for (kind, critical) in [(3_u16, true), (4, false)] {
            let bytes = encode_canonical_body(&TestCurrent {
                core: kind,
                ext: ExtCurrent::default(),
            })
            .unwrap();
            let error = decode_canonical_body::<TestV1>(&bytes).unwrap_err();
            assert!(matches!(
                error,
                CanonicalWireError::Unknown(UnknownPart::Kind(code)) if code == kind
            ));
            let CanonicalWireError::Unknown(part) = error else {
                unreachable!()
            };
            assert_eq!(part.is_critical(), critical);
            assert_eq!(
                decode_canonical_body::<TestCurrent>(&bytes).unwrap().core,
                kind
            );
        }
        // This build never writes a kind it does not know.
        assert!(matches!(
            encode_canonical_body(&TestV1 {
                core: 4,
                ext: ExtV1::default(),
            }),
            Err(CanonicalWireError::Unknown(UnknownPart::Kind(4)))
        ));
    }

    #[test]
    fn a_region_has_exactly_one_encoding() {
        let non_canonical: [&[u8]; 4] = [
            // The empty region written out as its zero length.
            &[7, 0],
            // Overlong varints: the region length, a field number, a value length.
            &[7, 0x82, 0x00, 2, 0],
            &[7, 3, 0x82, 0x00, 0],
            &[7, 3, 2, 0x80, 0x00],
        ];
        for bytes in non_canonical {
            assert!(
                matches!(
                    decode_canonical_body::<TestV1>(bytes),
                    Err(CanonicalWireError::NonCanonical)
                ),
                "{bytes:?}"
            );
        }
        let malformed: [&[u8]; 4] = [
            // Unsorted, duplicate and zero fields, and a value past the region's end.
            &[7, 4, 4, 0, 2, 0],
            &[7, 4, 2, 0, 2, 0],
            &[7, 2, 0, 0],
            &[7, 2, 2, 5],
        ];
        for bytes in malformed {
            assert!(
                matches!(
                    decode_canonical_body::<TestV1>(bytes),
                    Err(CanonicalWireError::Decode(_))
                ),
                "{bytes:?}"
            );
        }
        assert!(matches!(
            decode_canonical_body::<TestV1>(&[7, 2, 2, 0, 9]),
            Err(CanonicalWireError::TrailingBytes { actual: 1 })
        ));
    }

    #[test]
    fn a_region_is_held_to_its_entry_and_byte_caps() {
        let units = |count: u16| {
            let mut entries = Vec::new();
            for field in 1..=count {
                entries.extend([u8::try_from(field * 2).unwrap(), 0]);
            }
            let mut bytes = vec![7, u8::try_from(entries.len()).unwrap()];
            bytes.extend(entries);
            bytes
        };
        let at_cap = units(32);
        let read = decode_canonical_body::<TestWide>(&at_cap).unwrap();
        assert_eq!(read.ext.unknown.len(), 32);
        assert_eq!(encode_canonical_body(&read).unwrap(), at_cap);
        assert!(matches!(
            decode_canonical_body::<TestWide>(&units(33)),
            Err(CanonicalWireError::ExtensionTooLarge { entries: 33, .. })
        ));

        // One unknown field whose region encodes to 33 bytes, one past the cap of 32.
        let mut over = vec![7, 32, 2, 30];
        over.extend([0xaa; 30]);
        assert!(matches!(
            decode_canonical_body::<TestV1>(&over),
            Err(CanonicalWireError::ExtensionTooLarge { bytes: 33, .. })
        ));
    }

    #[test]
    fn a_body_that_ends_before_its_region_reads_it_as_empty() {
        let value = TestV1 {
            core: 7,
            ext: ExtV1::default(),
        };
        // The empty region is left off the encoding, and read back as empty.
        assert_eq!(encode_canonical_body(&value).unwrap(), [7]);
        assert_eq!(decode_canonical_body::<TestV1>(&[7]).unwrap(), value);
        // An empty region written out, and a body cut inside its core, are refused.
        assert!(matches!(
            decode_canonical_body::<TestV1>(&[7, 0]),
            Err(CanonicalWireError::NonCanonical)
        ));
        assert!(matches!(
            decode_canonical_body::<TestV1>(&[]),
            Err(CanonicalWireError::Decode(_))
        ));
    }

    #[test]
    fn a_body_without_a_region_is_not_read_with_one() {
        let value = TestReceiptBody {
            sequence: 7,
            payload: BoundedBytes::new(vec![]).unwrap(),
        };
        assert_eq!(encode_canonical_body(&value).unwrap(), [7, 0]);
        assert!(matches!(
            decode_canonical_body::<TestReceiptBody>(&[7]),
            Err(CanonicalWireError::Decode(_))
        ));
    }

    #[test]
    fn a_frame_with_an_unknown_message_code_is_unknown() {
        let mut frame = encode_wire_frame(&TestReceiptBody {
            sequence: 1,
            payload: BoundedBytes::new(vec![]).unwrap(),
        })
        .unwrap();
        frame[6..8].copy_from_slice(&0xfff0_u16.to_be_bytes());
        assert!(matches!(
            decode_wire_frame::<TestReceiptBody>(&frame),
            Err(CanonicalWireError::Unknown(UnknownPart::Kind(0xfff0)))
        ));
    }
}
