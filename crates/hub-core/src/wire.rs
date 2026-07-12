//! Common validated primitives used by V1 wire bodies.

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
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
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
    Ed25519PublicKeyV1,
    32
);
fixed_wire_bytes!(
    /// Ed25519 signature bytes.
    Ed25519SignatureV1,
    64
);
fixed_wire_bytes!(
    /// X25519 public key bytes.
    X25519PublicKeyV1,
    32
);
fixed_wire_bytes!(
    /// XChaCha20-Poly1305 packet nonce bytes.
    PacketNonceV1,
    24
);
fixed_wire_bytes!(
    /// HPKE encapsulated key bytes for one recipient slot.
    HpkeEncapsulationV1,
    32
);
fixed_wire_bytes!(
    /// HPKE-wrapped packet key ciphertext bytes.
    WrappedKeyCiphertextV1,
    48
);
secret_wire_bytes!(
    /// Write-only friend-request submission capability secret.
    FriendSubmissionSecretV1,
    16
);
secret_wire_bytes!(
    /// General bearer or pairing capability secret.
    CapabilitySecretV1,
    32
);
fixed_wire_bytes!(
    /// Per-stream correlation nonce for a signed V2 device-catalog request.
    CatalogRequestNonceV2,
    32
);
fixed_wire_bytes!(
    /// Per-stream correlation nonce for a signed V2 peer-governance request.
    PeerGovernanceRequestNonceV2,
    32
);
fixed_wire_bytes!(
    /// Domain-separated hash of one mailbox command's selected payload.
    MailboxPayloadHashV1,
    32
);
fixed_wire_bytes!(
    /// Root commitment to one device generation's relationship lane map.
    SparseMerkleRootV1,
    32
);

#[must_use]
pub fn derive_encryption_key_id(public_key: &X25519PublicKeyV1) -> EncryptionKeyId {
    EncryptionKeyId::from_bytes(blake3::derive_key(
        IdentifierDomain::EncryptionKey.as_str(),
        public_key.as_bytes(),
    ))
}

#[must_use]
pub fn derive_capability_id(secret: &CapabilitySecretV1) -> CapabilityId {
    CapabilityId::from_bytes(blake3::derive_key(
        IdentifierDomain::Capability.as_str(),
        secret.as_bytes(),
    ))
}

/// Frozen V1 protocol version field.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WireVersionV1(u16);

impl WireVersionV1 {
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

impl Default for WireVersionV1 {
    fn default() -> Self {
        Self::new()
    }
}

impl Serialize for WireVersionV1 {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u16(self.0)
    }
}

impl<'de> Deserialize<'de> for WireVersionV1 {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let code = u16::deserialize(deserializer)?;
        if code != Self::CODE {
            return Err(de::Error::custom(UnknownWireCode::new(
                "WireVersionV1",
                code,
            )));
        }
        Ok(Self::new())
    }
}

/// Exact V2 protocol version field.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WireVersionV2(u16);

impl WireVersionV2 {
    pub const CODE: u16 = 2;

    #[must_use]
    pub const fn new() -> Self {
        Self(Self::CODE)
    }

    #[must_use]
    pub const fn code(self) -> u16 {
        self.0
    }
}

impl Default for WireVersionV2 {
    fn default() -> Self {
        Self::new()
    }
}

impl Serialize for WireVersionV2 {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u16(self.0)
    }
}

impl<'de> Deserialize<'de> for WireVersionV2 {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let code = u16::deserialize(deserializer)?;
        if code != Self::CODE {
            return Err(de::Error::custom(UnknownWireCode::new(
                "WireVersionV2",
                code,
            )));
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
pub struct ContentTypeV1(String);

impl ContentTypeV1 {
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

impl TryFrom<String> for ContentTypeV1 {
    type Error = ContentTypeError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl AsRef<str> for ContentTypeV1 {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl Serialize for ContentTypeV1 {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for ContentTypeV1 {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_str(ContentTypeVisitor)
    }
}

struct ContentTypeVisitor;

impl<'de> Visitor<'de> for ContentTypeVisitor {
    type Value = ContentTypeV1;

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
        Ok(ContentTypeV1(value.to_owned()))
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
        ContentTypeV1::new(value).map_err(E::custom)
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
    const fn new(registry: &'static str, code: u16) -> Self {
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

macro_rules! closed_u16_registry {
    (
        $(#[$meta:meta])*
        $name:ident {
            $($constant:ident = $code:literal),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(u16);

        impl $name {
            $(pub const $constant: Self = Self($code);)+

            #[must_use]
            pub const fn code(self) -> u16 {
                self.0
            }

            pub const fn from_code(code: u16) -> Result<Self, UnknownWireCode> {
                match code {
                    $($code => Ok(Self::$constant),)+
                    _ => Err(UnknownWireCode::new(stringify!($name), code)),
                }
            }
        }

        impl Serialize for $name {
            fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
            where
                S: Serializer,
            {
                serializer.serialize_u16(self.0)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: Deserializer<'de>,
            {
                let code = u16::deserialize(deserializer)?;
                Self::from_code(code).map_err(de::Error::custom)
            }
        }
    };
}

closed_u16_registry!(
    /// Root-governance action registry.
    GovernanceActionKindV1 {
        AUTHORIZE = 1,
        REVOKE = 2,
        REVOKE_WITH_LANES = 3,
    }
);
closed_u16_registry!(
    /// Public peer-scoped relationship event registry.
    RelationshipEventKindV1 {
        CONTACT_REQUESTED = 1,
        CONTACT_ACCEPTED = 2,
        REQUEST_WITHDRAWN = 3,
        CONTACT_REMOVED = 4,
    }
);
closed_u16_registry!(
    /// Canonical sparse-Merkle sibling representation.
    SparseMerkleSiblingKindV1 {
        VALUE = 1,
        MERGE_WITH_ZERO = 2,
    }
);
closed_u16_registry!(
    /// Private account policy and denial-only overflow registry.
    PrivateRelationshipPolicyKindV2 {
        IGNORE = 1,
        BLOCK = 2,
        UNBLOCK = 3,
        EXPIRE = 4,
        LANE_OVERFLOW = 5,
        SELECTOR_OVERFLOW = 6,
    }
);
closed_u16_registry!(
    /// Device source-chain operation registry.
    DeviceOperationKindV1 {
        DOMAIN_OPERATION = 1,
    }
);
closed_u16_registry!(
    /// Account-domain operation registry.
    AccountOperationKindV1 {
        PROFILE_SET = 1,
        CONTACT_REQUESTED = 2,
        CONTACT_ACCEPTED = 3,
        REQUEST_IGNORED = 4,
        CONTACT_BLOCKED = 5,
        CONTACT_UNBLOCKED = 6,
        REQUEST_WITHDRAWN = 7,
        REQUEST_EXPIRED = 8,
        CONTACT_REMOVED = 9,
        ACTIVITY_PACKET = 10,
    }
);
closed_u16_registry!(
    /// Account packet-activity direction registry.
    ActivityDirectionV1 {
        SENT = 1,
        RECEIVED = 2,
    }
);
closed_u16_registry!(
    /// Materialized contact-state registry.
    ContactStateV1 {
        PENDING = 1,
        IGNORED = 2,
        ACCEPTED = 3,
        BLOCKED = 4,
    }
);
closed_u16_registry!(
    /// V2 relationship-lane contact-state registry.
    ContactStateV2 {
        PENDING = 1,
        IGNORED = 2,
        ACCEPTED = 3,
        BLOCKED = 4,
    }
);
closed_u16_registry!(
    /// Authorization and synchronization scope registry.
    ScopeKindV1 { ACCOUNT = 1 }
);
closed_u16_registry!(
    /// Account-document partition registry.
    DocumentKindV1 {
        ACCOUNT_CORE = 1,
        NOTE = 2,
        ACTIVITY = 3,
    }
);
closed_u16_registry!(
    /// V2 account and relationship document descriptor registry.
    SyncDocumentDescriptorKindV2 {
        ACCOUNT_V1 = 1,
        RELATIONSHIP_V1 = 2,
    }
);
closed_u16_registry!(
    /// V2 relationship-lane proof carrier registry.
    RelationshipLaneProofKindV2 {
        ACTIVE = 1,
        FROZEN = 2,
    }
);
closed_u16_registry!(
    /// Encrypted packet semantic registry.
    PacketKindV1 {
        GENERIC = 1,
        FRIEND_REQUEST = 2,
        FRIEND_DECISION = 3,
    }
);
closed_u16_registry!(
    /// Packet payload transport class registry.
    PayloadClassV1 {
        INLINE = 1,
        CONTENT_REF = 2,
        SESSION_CONTROL = 3,
    }
);
closed_u16_registry!(
    /// Delivery receipt status registry.
    ReceiptStatusV1 { RECEIVED = 1 }
);
closed_u16_registry!(
    /// Friendship decision registry for events disclosed to the peer.
    FriendDecisionKindV1 {
        ACCEPTED = 1,
        WITHDRAWN = 2,
        REMOVED = 3,
        UNBLOCKED = 4,
    }
);
closed_u16_registry!(
    /// V2 friendship decisions disclosed to the peer.
    FriendDecisionKindV2 {
        ACCEPTED = 1,
        WITHDRAWN = 2,
        REMOVED = 3,
    }
);
closed_u16_registry!(
    /// Device-sync outer-carrier registry.
    DeviceSyncCarrierKindV1 { OPAQUE_PAYLOAD = 1 }
);
closed_u16_registry!(
    /// Device-sync inner-record registry.
    DeviceSyncRecordKindV1 {
        SYNC_OPEN = 1,
        AUTOMERGE_MESSAGE = 2,
        SESSION_CLOSE = 3,
        SESSION_ERROR = 4,
    }
);
closed_u16_registry!(
    /// V2 device-sync outer-carrier registry.
    DeviceSyncCarrierKindV2 { OPAQUE_PAYLOAD = 1 }
);
closed_u16_registry!(
    /// V2 device-sync inner-record registry.
    DeviceSyncRecordKindV2 {
        SYNC_OPEN = 1,
        AUTOMERGE_MESSAGE = 2,
        SESSION_CLOSE = 3,
        SESSION_ERROR = 4,
    }
);
closed_u16_registry!(
    /// V2 device-catalog request/page registry.
    DeviceCatalogKindV2 {
        REQUEST = 1,
        PAGE = 2,
    }
);
closed_u16_registry!(
    /// V2 peer-governance request/page registry.
    PeerGovernanceKindV2 {
        REQUEST = 1,
        PAGE = 2,
    }
);
closed_u16_registry!(
    /// Device-sync session error registry.
    DeviceSyncErrorCodeV1 {
        INVALID_OPEN = 1,
        UNAUTHORIZED = 2,
        LIMIT_EXCEEDED = 3,
        PROTOCOL = 4,
        CONFLICT = 5,
        INTERNAL = 6,
    }
);
closed_u16_registry!(
    /// Pairing outer-carrier registry.
    PairingCarrierKindV1 { OPAQUE_PAYLOAD = 1 }
);
closed_u16_registry!(
    /// Mailbox-command outer-carrier registry.
    MailboxCommandCarrierKindV1 { OPAQUE_PAYLOAD = 1 }
);
closed_u16_registry!(
    /// Mailbox inner-record stream role registry.
    MailboxRecordRoleV1 {
        REQUEST = 1,
        RESPONSE = 2,
        ITEM = 3,
        COMPLETE = 4,
    }
);
closed_u16_registry!(
    /// Mailbox operation registry.
    MailboxOperationV1 {
        RESOLVE = 1,
        RESOLVER_UPDATE = 2,
        SUBMIT = 3,
        FETCH = 4,
        LEASE_ACK = 5,
        BLOCK = 6,
        REFRESH = 7,
        DELETE = 8,
    }
);
closed_u16_registry!(
    /// Mailbox queued-item registry.
    MailboxItemKindV1 {
        PACKET = 1,
        RECEIPT = 2,
    }
);
closed_u16_registry!(
    /// Mailbox bounded response registry.
    MailboxOutcomeV1 {
        ACCEPTED = 1,
        FOUND = 2,
        NOT_FOUND = 3,
        RETRY_LATER = 4,
        REJECTED = 5,
    }
);
closed_u16_registry!(
    /// Recipient mailbox sender-filter mutation registry.
    MailboxBlockActionV1 {
        BLOCK = 1,
        UNBLOCK = 2,
    }
);
closed_u16_registry!(
    /// Versioned opaque payload-descriptor registry.
    DescriptorCarrierKindV1 { OPAQUE_DESCRIPTOR = 1 }
);

/// Frozen HPKE KEM/KDF/AEAD identifiers for V1 recipient key slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct KeyWrapSuiteV1 {
    kem_id: u16,
    kdf_id: u16,
    aead_id: u16,
}

impl KeyWrapSuiteV1 {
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

impl Default for KeyWrapSuiteV1 {
    fn default() -> Self {
        Self::new()
    }
}

impl Serialize for KeyWrapSuiteV1 {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut state = serializer.serialize_struct("KeyWrapSuiteV1", 3)?;
        state.serialize_field("kem_id", &self.kem_id)?;
        state.serialize_field("kdf_id", &self.kdf_id)?;
        state.serialize_field("aead_id", &self.aead_id)?;
        state.end()
    }
}

impl<'de> Deserialize<'de> for KeyWrapSuiteV1 {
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
                "unsupported KeyWrapSuiteV1: kem={:#06x}, kdf={:#06x}, aead={:#06x}",
                value.kem_id, value.kdf_id, value.aead_id
            )));
        }
        Ok(Self::new())
    }
}
