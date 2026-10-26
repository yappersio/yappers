//! Common validated primitives used by Hub wire bodies.

use std::fmt;

use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{self, SeqAccess, Visitor},
    ser::{SerializeStruct, SerializeTuple},
};

use crate::{
    domains::IdentifierDomain,
    ids::{CapabilityId, EncryptionKeyId},
    limits::CONTENT_TYPE_ASCII_BYTES,
};

macro_rules! fixed_wire_bytes {
    ($(#[$meta:meta])* $name:ident, $len:expr) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name([u8; $len]);

        impl $name {
            pub const BYTE_LEN: usize = $len;

            #[must_use]
            pub const fn from_bytes(bytes: [u8; $len]) -> Self {
                Self(bytes)
            }

            #[must_use]
            pub const fn as_bytes(&self) -> &[u8; $len] {
                &self.0
            }

            #[must_use]
            pub const fn into_bytes(self) -> [u8; $len] {
                self.0
            }
        }

        impl AsRef<[u8]> for $name {
            fn as_ref(&self) -> &[u8] {
                &self.0
            }
        }

        impl Serialize for $name {
            fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
            where
                S: Serializer,
            {
                let mut tuple = serializer.serialize_tuple($len)?;
                for byte in self.0 {
                    tuple.serialize_element(&byte)?;
                }
                tuple.end()
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: Deserializer<'de>,
            {
                deserializer
                    .deserialize_tuple($len, FixedBytesVisitor::<$len>)
                    .map(Self)
            }
        }
    };
}

macro_rules! secret_wire_bytes {
    ($(#[$meta:meta])* $name:ident, $len:expr) => {
        $(#[$meta])*
        #[derive(Clone, Eq, zeroize::Zeroize, zeroize::ZeroizeOnDrop)]
        pub struct $name([u8; $len]);

        impl $name {
            pub const BYTE_LEN: usize = $len;

            #[must_use]
            pub const fn from_bytes(bytes: [u8; $len]) -> Self {
                Self(bytes)
            }

            #[must_use]
            pub const fn as_bytes(&self) -> &[u8; $len] {
                &self.0
            }

            #[must_use]
            pub fn into_bytes(self) -> [u8; $len] {
                self.0
            }
        }

        impl PartialEq for $name {
            fn eq(&self, other: &Self) -> bool {
                let mut equal = true;
                // Compare every fixed-size block, including the padded tail, without early exit.
                for (left, right) in self.0.chunks(32).zip(other.0.chunks(32)) {
                    let mut a = zeroize::Zeroizing::new([0; 32]);
                    let mut b = zeroize::Zeroizing::new([0; 32]);
                    a[..left.len()].copy_from_slice(left);
                    b[..right.len()].copy_from_slice(right);
                    let a = zeroize::Zeroizing::new(blake3::Hash::from(*a));
                    let b = zeroize::Zeroizing::new(blake3::Hash::from(*b));
                    equal &= a == b;
                }
                equal
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(concat!(stringify!($name), "([REDACTED])"))
            }
        }

        impl AsRef<[u8]> for $name {
            fn as_ref(&self) -> &[u8] {
                &self.0
            }
        }

        impl Serialize for $name {
            fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
            where
                S: Serializer,
            {
                let mut tuple = serializer.serialize_tuple($len)?;
                for byte in self.0 {
                    tuple.serialize_element(&byte)?;
                }
                tuple.end()
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: Deserializer<'de>,
            {
                deserializer
                    .deserialize_tuple($len, FixedBytesVisitor::<$len>)
                    .map(Self)
            }
        }
    };
}

struct FixedBytesVisitor<const N: usize>;

impl<'de, const N: usize> Visitor<'de> for FixedBytesVisitor<N> {
    type Value = [u8; N];

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "exactly {N} bytes")
    }

    fn visit_seq<A>(self, mut sequence: A) -> Result<Self::Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        let mut bytes = [0; N];
        for (index, byte) in bytes.iter_mut().enumerate() {
            *byte = sequence
                .next_element()?
                .ok_or_else(|| de::Error::invalid_length(index, &self))?;
        }
        Ok(bytes)
    }
}

fixed_wire_bytes!(
    /// Ed25519 verification key bytes.
    Ed25519PublicKey,
    32
);
fixed_wire_bytes!(
    /// Ed25519 signature bytes.
    Ed25519Signature,
    64
);
fixed_wire_bytes!(
    /// X25519 public key bytes.
    X25519PublicKey,
    32
);
fixed_wire_bytes!(
    /// XChaCha20-Poly1305 packet nonce bytes.
    PacketNonce,
    24
);
fixed_wire_bytes!(
    /// HPKE encapsulated key bytes for one recipient slot.
    HpkeEncapsulation,
    32
);
secret_wire_bytes!(
    /// Fixed ciphertext carrying one encrypted pairing confirmation.
    PairingConfirmationCiphertext,
    48
);
fixed_wire_bytes!(
    /// Domain-separated digest of one pairing confirmation carrier.
    PairingConfirmationDigest,
    32
);
fixed_wire_bytes!(
    /// Domain-separated digest of one canonical pairing transcript.
    PairingTranscriptDigest,
    32
);
fixed_wire_bytes!(
    /// HPKE-wrapped packet key ciphertext bytes.
    WrappedKeyCiphertext,
    48
);
fixed_wire_bytes!(
    /// HPKE-wrapped immutable content-key ciphertext bytes.
    ContentKeyCiphertext,
    48
);
fixed_wire_bytes!(
    /// P-SPACE-SCALE R-SPACE-1 C: one channel epoch's history link, the previous epoch's key and
    /// history key sealed under this epoch's history key, with its tag.
    ChannelKeyHistoryLink,
    104
);
secret_wire_bytes!(
    /// Write-only friend-request submission capability secret.
    FriendSubmissionSecret,
    16
);
secret_wire_bytes!(
    /// General bearer or pairing capability secret.
    CapabilitySecret,
    32
);
secret_wire_bytes!(
    /// Same-account recovery capability derived from an account seed or shared by pairing.
    RecoveryCapability,
    32
);
fixed_wire_bytes!(
    /// Keyed proof of one same-account recovery claim.
    RecoveryProof,
    32
);
secret_wire_bytes!(
    /// Short-lived admission secret for one accepted reliable byte session.
    StreamAdmissionSecret,
    32
);
secret_wire_bytes!(
    /// Short-lived admission secret for one accepted live-audio session.
    AudioAdmissionSecret,
    32
);
fixed_wire_bytes!(
    /// Opaque feature-owned binding for one reliable byte session.
    StreamContentBinding,
    32
);
fixed_wire_bytes!(
    /// Fresh random nonce identifying one reliable-stream resume capability.
    StreamResumeNonce,
    16
);
fixed_wire_bytes!(
    /// Fresh public nonce contributed by one reliable byte-session peer.
    StreamSessionNonce,
    32
);
fixed_wire_bytes!(
    /// Domain-separated digest of the canonical reliable byte-session hello pair.
    StreamSessionHelloDigest,
    32
);
fixed_wire_bytes!(
    /// TLS exporter digest bound into one reliable byte-session transcript.
    StreamSessionExporterDigest,
    32
);
fixed_wire_bytes!(
    /// Domain-separated identity of one exporter-bound reliable byte-session transcript.
    StreamSessionTranscriptId,
    32
);
fixed_wire_bytes!(
    /// Fresh public nonce contributed by one live-audio session peer.
    AudioSessionNonce,
    32
);
fixed_wire_bytes!(
    /// TLS exporter digest bound into one live-audio session transcript.
    AudioSessionExporterDigest,
    32
);
fixed_wire_bytes!(
    /// Domain-separated identity of one exporter-bound live-audio session transcript.
    AudioSessionTranscriptId,
    32
);
fixed_wire_bytes!(
    /// Fresh public nonce contributed by one pairing-session initiator.
    PairingNonce,
    32
);
fixed_wire_bytes!(
    /// Per-stream correlation nonce for a signed device-catalog request.
    CatalogRequestNonce,
    32
);
fixed_wire_bytes!(
    /// Per-stream correlation nonce for a signed peer-governance request.
    PeerGovernanceRequestNonce,
    32
);
fixed_wire_bytes!(
    /// Fresh per-stream nonce for same-account governance bootstrap paging.
    AccountGovernanceRequestNonce,
    32
);
fixed_wire_bytes!(
    /// Fresh per-stream nonce for direct manifest refresh.
    ManifestRefreshRequestNonce,
    32
);
fixed_wire_bytes!(
    /// Fresh nonce for unauthenticated public Hub Card governance bootstrap.
    HubCardGovernanceBootstrapRequestNonce,
    32
);
fixed_wire_bytes!(
    /// Domain-separated hash of one mailbox command's selected payload.
    MailboxPayloadHash,
    32
);
fixed_wire_bytes!(
    /// Root commitment to one device generation's relationship lane map.
    SparseMerkleRoot,
    32
);
fixed_wire_bytes!(
    /// Fresh public nonce contributed by one authenticated scoped room-session peer.
    RoomScopedSessionNonce,
    32
);
fixed_wire_bytes!(
    /// Domain-separated digest of one canonical scoped room-session transcript.
    RoomScopedSessionTranscriptDigest,
    32
);
fixed_wire_bytes!(
    /// Domain-separated binding to one scoped room-session transcript and Iroh TLS exporter.
    RoomScopedSessionExporterBinding,
    32
);
fixed_wire_bytes!(
    /// ADR 0055 plan slice S23c1, owner decision 21: fresh nonce a scoped
    /// attachment permit requester contributes to its own
    /// `RoomScopedFrameKind::AttachmentPermitRequest`, echoed back on the
    /// matching `AttachmentPermitResponse`. Several requests for the same
    /// `origin_operation_id` can be outstanding on one session at once (for
    /// example a user retrying a slow download), so the origin id alone
    /// cannot tell two such responses apart; this nonce is what does.
    RoomScopedAttachmentPermitNonce,
    32
);
fixed_wire_bytes!(
    /// Plan milestone M12: fresh public nonce contributed by one voice link peer.
    VoiceLinkNonce,
    32
);
fixed_wire_bytes!(
    /// Domain-separated digest of one canonical voice link transcript.
    VoiceLinkTranscriptDigest,
    32
);
fixed_wire_bytes!(
    /// Domain-separated binding to one voice link transcript and Iroh TLS exporter.
    VoiceLinkExporterBinding,
    32
);
fixed_wire_bytes!(
    /// T13: the BLAKE3 digest of one encoded video frame's payload, which the
    /// sharer's per-frame signature covers.
    VideoPayloadDigest,
    32
);
fixed_wire_bytes!(
    /// P-VOICE-FORWARDERS: the BLAKE3 digest of one voice frame's Opus
    /// payload, which the speaker's per-frame signature covers.
    VoicePayloadDigest,
    32
);

#[must_use]
pub fn derive_encryption_key_id(public_key: &X25519PublicKey) -> EncryptionKeyId {
    EncryptionKeyId::from_bytes(blake3::derive_key(
        IdentifierDomain::EncryptionKey.as_str(),
        public_key.as_bytes(),
    ))
}

#[must_use]
pub fn derive_capability_id(secret: &CapabilitySecret) -> CapabilityId {
    CapabilityId::from_bytes(blake3::derive_key(
        IdentifierDomain::Capability.as_str(),
        secret.as_bytes(),
    ))
}

#[must_use]
pub fn derive_stream_admission_capability_id(secret: &StreamAdmissionSecret) -> CapabilityId {
    CapabilityId::from_bytes(blake3::derive_key(
        IdentifierDomain::StreamAdmissionCapability.as_str(),
        secret.as_bytes(),
    ))
}

#[must_use]
pub fn derive_audio_admission_capability_id(secret: &AudioAdmissionSecret) -> CapabilityId {
    CapabilityId::from_bytes(blake3::derive_key(
        IdentifierDomain::AudioAdmissionCapability.as_str(),
        secret.as_bytes(),
    ))
}

/// Current Hub protocol version field.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WireVersion(u16);

impl WireVersion {
    pub const CODE: u16 = 1;

    #[must_use]
    pub const fn new() -> Self {
        Self(Self::CODE)
    }

    #[must_use]
    pub const fn code(self) -> u16 {
        self.0
    }
}

impl Default for WireVersion {
    fn default() -> Self {
        Self::new()
    }
}

impl Serialize for WireVersion {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u16(self.0)
    }
}

impl<'de> Deserialize<'de> for WireVersion {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let code = u16::deserialize(deserializer)?;
        if code != Self::CODE {
            return Err(de::Error::custom(UnknownWireCode::new("WireVersion", code)));
        }
        Ok(Self::new())
    }
}

/// Validation failure for an ASCII content type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ContentTypeError {
    #[error("content type must not be empty")]
    Empty,
    #[error("content type exceeds ASCII byte limit: {actual} > {limit}")]
    TooLong { actual: usize, limit: usize },
    #[error("content type contains a non-ASCII byte at index {index}")]
    NonAscii { index: usize },
}

/// Bounded ASCII media/schema label carried by packet metadata.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContentType(String);

impl ContentType {
    pub const MAX_BYTES: usize = CONTENT_TYPE_ASCII_BYTES;

    pub fn new(value: String) -> Result<Self, ContentTypeError> {
        validate_content_type(&value)?;
        Ok(Self(value))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    #[must_use]
    pub fn into_inner(self) -> String {
        self.0
    }
}

impl TryFrom<String> for ContentType {
    type Error = ContentTypeError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl AsRef<str> for ContentType {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl Serialize for ContentType {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for ContentType {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_str(ContentTypeVisitor)
    }
}

struct ContentTypeVisitor;

impl<'de> Visitor<'de> for ContentTypeVisitor {
    type Value = ContentType;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "an ASCII content type of at most {CONTENT_TYPE_ASCII_BYTES} bytes"
        )
    }

    fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        validate_content_type(value).map_err(E::custom)?;
        Ok(ContentType(value.to_owned()))
    }

    fn visit_borrowed_str<E>(self, value: &'de str) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        self.visit_str(value)
    }

    fn visit_string<E>(self, value: String) -> Result<Self::Value, E>
    where
        E: de::Error,
    {
        ContentType::new(value).map_err(E::custom)
    }
}

fn validate_content_type(value: &str) -> Result<(), ContentTypeError> {
    if value.is_empty() {
        return Err(ContentTypeError::Empty);
    }
    if value.len() > CONTENT_TYPE_ASCII_BYTES {
        return Err(ContentTypeError::TooLong {
            actual: value.len(),
            limit: CONTENT_TYPE_ASCII_BYTES,
        });
    }
    if let Some(index) = value.as_bytes().iter().position(|byte| !byte.is_ascii()) {
        return Err(ContentTypeError::NonAscii { index });
    }
    Ok(())
}

/// Unknown value for a closed V1 numeric registry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("unknown {registry} code: {code}")]
pub struct UnknownWireCode {
    registry: &'static str,
    code: u16,
}

impl UnknownWireCode {
    pub(crate) const fn new(registry: &'static str, code: u16) -> Self {
        Self { registry, code }
    }

    #[must_use]
    pub const fn registry(self) -> &'static str {
        self.registry
    }

    #[must_use]
    pub const fn code(self) -> u16 {
        self.code
    }
}

/// Whether `code` is one of `reserved`, a registry's retired codes.
pub(crate) const fn reserved_contains(reserved: &[u16], code: u16) -> bool {
    let mut index = 0;
    while index < reserved.len() {
        if reserved[index] == code {
            return true;
        }
        index += 1;
    }
    false
}

/// Declares a closed `u16` registry: a newtype with one constant per code, `code`, `from_code`
/// and a Serde encoding as the bare `u16` that refuses every code it does not hold.
///
/// A `reserved [..]` list holds retired codes: they never decode, and no constant may take one
/// again (checked when the crate compiles). `error: Type = |code| value` makes `from_code` fail
/// with `value` instead of [`UnknownWireCode`].
macro_rules! closed_u16_registry {
    (
        $(#[$meta:meta])*
        $name:ident {
            $($(#[$constant_meta:meta])* $constant:ident = $code:literal),+ $(,)?
        }
        $(reserved [$($reserved:literal),+ $(,)?])?
        $(error: $error_type:ty = |$error_code:pat_param| $error:expr)?
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(u16);

        impl $name {
            $($(#[$constant_meta])* pub const $constant: Self = Self($code);)+

            /// Retired codes: refused like any code this registry does not hold, and never
            /// reused.
            pub const RESERVED: &'static [u16] = &[$($($reserved),+)?];

            #[must_use]
            pub const fn code(self) -> u16 {
                self.0
            }

            pub const fn from_code(
                code: u16,
            ) -> Result<Self, $crate::wire::registry_error_type!($($error_type)?)> {
                match code {
                    $($code => Ok(Self::$constant),)+
                    _ => Err($crate::wire::registry_error!($name, code $(, $error_code => $error)?)),
                }
            }

            /// Whether `code` is a retired code of this registry.
            #[must_use]
            pub const fn is_reserved(code: u16) -> bool {
                $crate::wire::reserved_contains(Self::RESERVED, code)
            }
        }

        const _: () = {
            let mut index = 0;
            while index < $name::RESERVED.len() {
                let code = $name::RESERVED[index];
                assert!($(code != $code &&)+ true, "a reserved code is reused");
                index += 1;
            }
        };

        impl ::serde::Serialize for $name {
            fn serialize<S: ::serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_u16(self.0)
            }
        }

        impl<'de> ::serde::Deserialize<'de> for $name {
            fn deserialize<D: ::serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let code = <u16 as ::serde::Deserialize>::deserialize(deserializer)?;
                Self::from_code(code).map_err(::serde::de::Error::custom)
            }
        }
    };
}
pub(crate) use closed_u16_registry;

/// The error type of a [`closed_u16_registry!`]'s `from_code`.
macro_rules! registry_error_type {
    () => {
        $crate::wire::UnknownWireCode
    };
    ($error_type:ty) => {
        $error_type
    };
}
pub(crate) use registry_error_type;

/// The error a [`closed_u16_registry!`]'s `from_code` returns for `code`.
macro_rules! registry_error {
    ($name:ident, $code:ident) => {
        $crate::wire::UnknownWireCode::new(stringify!($name), $code)
    };
    ($name:ident, $code:ident, $error_code:pat_param => $error:expr) => {{
        let $error_code = $code;
        $error
    }};
}
pub(crate) use registry_error;

closed_u16_registry!(
    /// Backup-buddy request registry (P-ACCOUNT-BACKUP).
    BackupBuddyRequestKind {
        MEET = 1,
        OFFER = 2,
        RETRIEVE = 3,
    }
);
closed_u16_registry!(
    /// Backup-buddy response outcome registry (P-ACCOUNT-BACKUP).
    BackupBuddyOutcome {
        OK = 1,
        NOT_TRUSTED = 2,
        REFUSED = 3,
        NOT_HELD = 4,
    }
);
closed_u16_registry!(
    /// Root-governance action registry. Code 2, the retired plain device revoke without lane
    /// maps, is reserved: a device is revoked only with its lane maps (`REVOKE_WITH_LANES`).
    GovernanceActionKind {
        AUTHORIZE = 1,
        REVOKE_WITH_LANES = 3,
        DEVICE_ACTIVATED = 4,
    }
    reserved [2]
);
closed_u16_registry!(
    /// Public peer-scoped relationship event registry.
    RelationshipEventKind {
        CONTACT_REQUESTED = 1,
        CONTACT_ACCEPTED = 2,
        REQUEST_WITHDRAWN = 3,
        CONTACT_REMOVED = 4,
    }
);
closed_u16_registry!(
    /// Canonical sparse-Merkle sibling representation.
    SparseMerkleSiblingKind {
        VALUE = 1,
        MERGE_WITH_ZERO = 2,
    }
);
closed_u16_registry!(
    /// Device source-chain operation registry. Code 2, the retired unscoped room genesis, is
    /// reserved.
    DeviceOperationKind {
        DOMAIN_OPERATION = 1,
    }
    reserved [2]
);
/// An open registry (P-FORWARD-COMPAT D3): any code but a reserved one decodes, and the body that
/// names one this build does not know is unknown, never malformed. A reserved code is a retired
/// kind: it fails to decode (fail closed), so it is never read as a newer build's kind, and no
/// constant may take it again (checked when the crate compiles).
macro_rules! open_u16_registry {
    (
        $(#[$meta:meta])*
        $name:ident {
            $($constant:ident = $code:literal),+ $(,)?
        }
        $(reserved [$($reserved:literal),+ $(,)?])?
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(u16);

        impl $name {
            $(#[doc = concat!("Registry code `", stringify!($constant), "`.")]
            pub const $constant: Self = Self($code);)+

            /// Retired codes: they never decode and are never reused.
            pub const RESERVED: &'static [u16] = &[$($($reserved),+)?];

            /// Returns the canonical open numeric code.
            #[must_use]
            pub const fn code(self) -> u16 {
                self.0
            }

            /// Whether this build knows the code.
            #[must_use]
            pub const fn is_known(self) -> bool {
                false $(|| self.0 == $code)+
            }

            /// Whether `code` is a retired code of this registry.
            #[must_use]
            pub const fn is_reserved(code: u16) -> bool {
                $crate::wire::reserved_contains(Self::RESERVED, code)
            }
        }

        impl $name {
            /// Constructs any live or future code, refusing permanently retired values.
            #[must_use]
            pub const fn from_code(code: u16) -> Option<Self> {
                if Self::is_reserved(code) { None } else { Some(Self(code)) }
            }
        }

        const _: () = {
            let mut index = 0;
            while index < $name::RESERVED.len() {
                assert!(
                    !$name($name::RESERVED[index]).is_known(),
                    "a reserved code is reused"
                );
                index += 1;
            }
        };

        impl serde::Serialize for $name {
            fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
            where
                S: serde::Serializer,
            {
                serializer.serialize_u16(self.0)
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: serde::Deserializer<'de>,
            {
                let code = <u16 as serde::Deserialize<'de>>::deserialize(deserializer)?;
                if Self::is_reserved(code) {
                    return Err(serde::de::Error::custom(concat!(
                        "reserved ",
                        stringify!($name),
                        " code"
                    )));
                }
                Ok(Self(code))
            }
        }
    };
}

pub(crate) use open_u16_registry;

open_u16_registry!(
    /// Delivery receipt status registry (R-FRIEND-6). `RECEIVED` settles the delivery.
    /// `RETRY_LATER` answers a friend request refused at the receiver's pending-request window:
    /// the receiver kept nothing of it, and the sender keeps the delivery pending and sends it
    /// again later. A status this build does not know settles nothing.
    ReceiptStatus {
        RECEIVED = 1,
        RETRY_LATER = 2,
    }
);
open_u16_registry!(
    /// Private account policy registry. Unknown kinds remain source-chain links.
    PrivateRelationshipPolicyCode {
        IGNORE = 1,
        BLOCK = 2,
        UNBLOCK = 3,
        EXPIRE = 4,
        LANE_OVERFLOW = 5,
        SELECTOR_OVERFLOW = 6,
        RETIRE = 7,
    }
);

open_u16_registry!(
    /// Account-domain operation registry. `ACCOUNT_CHECKPOINT` (P-ACCOUNT-LOG AL4) folds the
    /// account's operations through its covered heads. An operation from a newer device of the
    /// account may name a kind this build does not know. Reserved, never decoded and never
    /// reused: codes 2-9, the retired account-log contact operations (relationship events replaced
    /// them); 10-11, the retired signed packet activity and its retention checkpoint
    /// (P-ACCOUNT-LOG AL2); and 12-14, the retired legacy room-membership navigation records
    /// (ADR 0055 plan slice S37a, owner decision 61).
    AccountOperationKind {
        PROFILE_SET = 1,
        SPACE_DIRECTORY_JOINED = 15,
        SPACE_DIRECTORY_LEFT = 16,
        ACCOUNT_CHECKPOINT = 17,
        DEVICE_FEATURES = 18,
        SIBLING_WAKE_STATE = 19,
        SIBLING_WAKE_READS = 20,
    }
    reserved [2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14]
);
closed_u16_registry!(
    /// Why an account's Space directory entry ended (ADR 0055 plan slice
    /// S37a): the account left the Space itself, or a kick or ban removed it.
    SpaceDirectoryLeftReason {
        LEFT = 1,
        REMOVED = 2,
    }
);
closed_u16_registry!(
    /// Account packet-activity direction registry.
    ActivityDirection {
        SENT = 1,
        RECEIVED = 2,
    }
);
closed_u16_registry!(
    /// relationship-lane contact-state registry.
    ContactState {
        PENDING = 1,
        IGNORED = 2,
        ACCEPTED = 3,
        BLOCKED = 4,
    }
);
closed_u16_registry!(
    /// Authorization and synchronization scope registry.
    ScopeKind { ACCOUNT = 1 }
);
closed_u16_registry!(
    /// Account-document partition registry. Code 3, the retired activity documents
    /// (P-ACCOUNT-LOG AL2), is reserved.
    DocumentKind {
        ACCOUNT_CORE = 1,
        NOTE = 2,
    }
    reserved [3]
);
closed_u16_registry!(
    /// account and relationship document descriptor registry.
    SyncDocumentDescriptorKind {
        ACCOUNT = 1,
        RELATIONSHIP = 2,
    }
);
closed_u16_registry!(
    /// relationship-lane proof carrier registry.
    RelationshipLaneProofKind {
        ACTIVE = 1,
        FROZEN = 2,
    }
);
closed_u16_registry!(
    /// Encrypted packet semantic registry.
    PacketKind {
        GENERIC = 1,
        FRIEND_REQUEST = 2,
        FRIEND_DECISION = 3,
    }
);
closed_u16_registry!(
    /// Packet payload transport class registry.
    PayloadClass {
        INLINE = 1,
        CONTENT_REF = 2,
        SESSION_CONTROL = 3,
    }
);
closed_u16_registry!(
    /// Reliable byte-session data direction.
    StreamDirection {
        OFFERER_TO_ANSWERER = 1,
        ANSWERER_TO_OFFERER = 2,
        BIDIRECTIONAL = 3,
    }
);
closed_u16_registry!(
    /// Durable rejection reason for a reliable byte-session offer.
    StreamRejectReason {
        DECLINED = 1,
        BUSY = 2,
        UNSUPPORTED = 3,
        UNAUTHORIZED = 4,
        EXPIRED = 5,
    }
);
closed_u16_registry!(
    /// Durable stop reason for a reliable byte session.
    StreamStopReason {
        CANCELLED = 1,
        AUTHORITY_CHANGED = 2,
        EXPIRED = 3,
        PROTOCOL_ERROR = 4,
    }
);
closed_u16_registry!(
    /// Authorization scope for one live-audio session. Code 2, the retired legacy room audio, is
    /// reserved.
    AudioScopeKind {
        DIRECT = 1,
    }
    reserved [2]
);
closed_u16_registry!(
    /// The codec of one media frame: a live-audio session's negotiated
    /// profile, and (T13, `docs/design/screen-share.md`) the video codecs and
    /// the sound a screen share carries -- Opus, stereo, 48 kHz, 20 ms frames
    /// -- which the same media frame AAD names. P-VOICE-FORWARDERS adds a
    /// bundle of speakers' signed voice frames, each Opus mono 48 kHz 20 ms
    /// (`crate::voice_bundle`).
    AudioCodecProfile {
        OPUS_VOIP_MONO_48K_20MS = 1,
        H264_ANNEXB = 2,
        VP8 = 3,
        OPUS_STEREO_48K_20MS = 4,
        VOICE_BUNDLE_OPUS_20MS = 5,
    }
);

impl AudioCodecProfile {
    /// Whether this is a video codec of a screen share rather than an audio
    /// profile.
    #[must_use]
    pub const fn is_video(self) -> bool {
        matches!(self.0, 2 | 3)
    }

    /// Whether this is a screen share's sound, which travels with its video
    /// and never as a live-audio session's voice.
    #[must_use]
    pub const fn is_stream_audio(self) -> bool {
        self.0 == 4
    }

    /// Whether a screen share's frame may carry this codec: its video or its
    /// sound.
    #[must_use]
    pub const fn is_share_media(self) -> bool {
        self.is_video() || self.is_stream_audio()
    }
}
closed_u16_registry!(
    /// Durable rejection reason for a live-audio offer.
    AudioRejectReason {
        DECLINED = 1,
        BUSY = 2,
        UNSUPPORTED = 3,
        UNAUTHORIZED = 4,
        EXPIRED = 5,
    }
);
closed_u16_registry!(
    /// Durable stop reason for a live-audio session.
    AudioStopReason {
        CANCELLED = 1,
        AUTHORITY_CHANGED = 2,
        EXPIRED = 3,
        PROTOCOL_ERROR = 4,
        DEVICE_LOST = 5,
    }
);
closed_u16_registry!(
    /// Friendship decisions disclosed to the peer.
    FriendDecisionKind {
        ACCEPTED = 1,
        WITHDRAWN = 2,
        REMOVED = 3,
    }
);
closed_u16_registry!(
    /// Device-sync outer-carrier registry.
    DeviceSyncCarrierKind { OPAQUE_PAYLOAD = 1 }
);
closed_u16_registry!(
    /// Device-sync inner-record registry.
    DeviceSyncRecordKind {
        SYNC_OPEN = 1,
        AUTOMERGE_MESSAGE = 2,
        SESSION_CLOSE = 3,
        SESSION_ERROR = 4,
    }
);
closed_u16_registry!(
    /// device-catalog request/page registry.
    DeviceCatalogKind {
        REQUEST = 1,
        PAGE = 2,
        MANIFEST_AUTHORITY_PAGE = 3,
    }
);
closed_u16_registry!(
    /// peer-governance request/page registry.
    PeerGovernanceKind {
        REQUEST = 1,
        PAGE = 2,
        MANIFEST_AUTHORITY_PAGE = 3,
    }
);
closed_u16_registry!(
    /// direct manifest-refresh request/page registry.
    ManifestRefreshKind {
        REQUEST = 1,
        PAGE = 2,
        HUB_CARD_GOVERNANCE_BOOTSTRAP_REQUEST = 3,
        HUB_CARD_GOVERNANCE_BOOTSTRAP_ANCHOR = 4,
        HUB_CARD_GOVERNANCE_BOOTSTRAP_PAGE = 5,
    }
);
closed_u16_registry!(
    /// Public Hub Card governance-bootstrap purpose registry.
    HubCardGovernanceBootstrapPurpose { HUB_CARD_IMPORT = 1 }
);
closed_u16_registry!(
    /// Device-sync session error registry. `LIMIT_EXCEEDED` keeps its
    /// permanent-limit meaning; `BUSY` is a separate, retryable refusal
    /// (ADR 0055 owner decisions items 7 and 12).
    DeviceSyncErrorCode {
        INVALID_OPEN = 1,
        UNAUTHORIZED = 2,
        LIMIT_EXCEEDED = 3,
        PROTOCOL = 4,
        CONFLICT = 5,
        INTERNAL = 6,
        BUSY = 7,
    }
);
closed_u16_registry!(
    /// Pairing outer-carrier registry.
    PairingCarrierKind {
        PRE_AUTHORIZATION = 1,
        CONFIRMATION = 2,
        COMPLETION = 3,
        AUTHORIZATION_REQUEST = 4,
        AUTHORIZATION_PROPOSAL = 5,
        BOOTSTRAP_ENVELOPE = 6,
        ACCOUNT_GOVERNANCE_REQUEST = 7,
        ACCOUNT_GOVERNANCE_PAGE = 8,
        BOOTSTRAP_CONFIRMATION = 9,
        RECOVERY_REQUEST = 10,
        RECOVERY_BOOTSTRAP = 11,
        RECOVERY_INSTALLED = 12,
        MANIFEST_AUTHORITY_PAGE = 13,
    }
);
closed_u16_registry!(
    /// Pairing authentication-mode registry.
    PairingMode { QR = 1 }
);
closed_u16_registry!(
    /// Sender role for an encrypted pairing confirmation.
    PairingConfirmationRole {
        APPROVER = 1,
        INITIATOR = 2,
    }
);
closed_u16_registry!(
    /// Post-authorization pairing recovery purpose registry.
    PairingRecoveryPurpose { POST_AUTHORIZATION = 1 }
);
closed_u16_registry!(
    /// Sender role for post-authorization pairing recovery.
    PairingRecoveryRole {
        REQUESTER = 1,
        SOURCE = 2,
    }
);
closed_u16_registry!(
    /// Mailbox-command outer-carrier registry.
    MailboxCommandCarrierKind { OPAQUE_PAYLOAD = 1 }
);
closed_u16_registry!(
    /// Mailbox inner-record stream role registry.
    MailboxRecordRole {
        REQUEST = 1,
        RESPONSE = 2,
        ITEM = 3,
        COMPLETE = 4,
    }
);
closed_u16_registry!(
    /// Mailbox operation registry.
    MailboxOperation {
        RESOLVE = 1,
        RESOLVER_UPDATE = 2,
        SUBMIT = 3,
        FETCH = 4,
        LEASE_ACK = 5,
        BLOCK = 6,
        REFRESH = 7,
        DELETE = 8,
        REQUEST_POLICY_UPDATE = 9,
        RECOVERY_READ = 15,
        TIME = 16,
        // 17: R5, a device leaves its sealed push registration, or takes it away.
        PUSH_REGISTER = 17,
        WAKE_SIBLING = 18,
        // 10 to 14 named the Space mailbox operations, gone with P2.3 (ADR 0057 D1); never reuse
        // them.
    }
);
closed_u16_registry!(
    /// Mailbox queued-item registry.
    MailboxItemKind {
        PACKET = 1,
        RECEIPT = 2,
        // 3 named the Space mailbox entry, gone with P2.3 (ADR 0057 D1); never reuse it.
    }
);
closed_u16_registry!(
    /// Mailbox bounded response registry.
    MailboxOutcome {
        ACCEPTED = 1,
        FOUND = 2,
        NOT_FOUND = 3,
        RETRY_LATER = 4,
        REJECTED = 5,
    }
);
closed_u16_registry!(
    /// Recipient mailbox sender-filter mutation registry.
    MailboxBlockAction {
        BLOCK = 1,
        UNBLOCK = 2,
    }
);
closed_u16_registry!(
    /// Versioned opaque payload-descriptor registry.
    DescriptorCarrierKind { OPAQUE_DESCRIPTOR = 1 }
);

/// Frozen HPKE KEM/KDF/AEAD identifiers for V1 recipient key slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct KeyWrapSuite {
    kem_id: u16,
    kdf_id: u16,
    aead_id: u16,
}

impl KeyWrapSuite {
    pub const KEM_ID: u16 = 0x0020;
    pub const KDF_ID: u16 = 0x0001;
    pub const AEAD_ID: u16 = 0x0003;

    #[must_use]
    pub const fn new() -> Self {
        Self {
            kem_id: Self::KEM_ID,
            kdf_id: Self::KDF_ID,
            aead_id: Self::AEAD_ID,
        }
    }

    #[must_use]
    pub const fn kem_id(self) -> u16 {
        self.kem_id
    }

    #[must_use]
    pub const fn kdf_id(self) -> u16 {
        self.kdf_id
    }

    #[must_use]
    pub const fn aead_id(self) -> u16 {
        self.aead_id
    }
}

impl Default for KeyWrapSuite {
    fn default() -> Self {
        Self::new()
    }
}

impl Serialize for KeyWrapSuite {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut state = serializer.serialize_struct("KeyWrapSuite", 3)?;
        state.serialize_field("kem_id", &self.kem_id)?;
        state.serialize_field("kdf_id", &self.kdf_id)?;
        state.serialize_field("aead_id", &self.aead_id)?;
        state.end()
    }
}

impl<'de> Deserialize<'de> for KeyWrapSuite {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct Repr {
            kem_id: u16,
            kdf_id: u16,
            aead_id: u16,
        }

        let value = Repr::deserialize(deserializer)?;
        if value.kem_id != Self::KEM_ID
            || value.kdf_id != Self::KDF_ID
            || value.aead_id != Self::AEAD_ID
        {
            return Err(de::Error::custom(format_args!(
                "unsupported KeyWrapSuite: kem={:#06x}, kdf={:#06x}, aead={:#06x}",
                value.kem_id, value.kdf_id, value.aead_id
            )));
        }
        Ok(Self::new())
    }
}
