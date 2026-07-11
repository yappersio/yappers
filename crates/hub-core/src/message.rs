//! Closed message-type registries for each wire generation.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

/// Validated numeric message type carried in the fixed frame header.
///
/// Every discriminant is explicit and serialization delegates to [`Self::code`],
/// so Rust variant order is not a wire contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u16)]
pub enum MessageType {
    RootGovernance = 0x0001,
    DeviceOperation = 0x0002,
    TransportBinding = 0x0003,
    DeviceManifest = 0x0004,
    HubCard = 0x0005,
    FriendRequest = 0x0006,
    FriendDecision = 0x0007,
    Packet = 0x0008,
    Receipt = 0x0009,
    DeviceSync = 0x000a,
    Pairing = 0x000b,
    MailboxCommand = 0x000c,
}

impl MessageType {
    /// Returns the registered type for a raw header code.
    #[must_use]
    pub const fn from_code(code: u16) -> Option<Self> {
        match code {
            0x0001 => Some(Self::RootGovernance),
            0x0002 => Some(Self::DeviceOperation),
            0x0003 => Some(Self::TransportBinding),
            0x0004 => Some(Self::DeviceManifest),
            0x0005 => Some(Self::HubCard),
            0x0006 => Some(Self::FriendRequest),
            0x0007 => Some(Self::FriendDecision),
            0x0008 => Some(Self::Packet),
            0x0009 => Some(Self::Receipt),
            0x000a => Some(Self::DeviceSync),
            0x000b => Some(Self::Pairing),
            0x000c => Some(Self::MailboxCommand),
            _ => None,
        }
    }

    /// Returns the explicit V1 wire code.
    #[must_use]
    pub const fn code(self) -> u16 {
        self as u16
    }
}

impl Serialize for MessageType {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u16(self.code())
    }
}

impl<'de> Deserialize<'de> for MessageType {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let code = u16::deserialize(deserializer)?;
        Self::from_code(code).ok_or_else(|| de::Error::custom("unknown Hub V1 message type"))
    }
}

/// Validated numeric message type carried in a V2 frame header.
///
/// V1 stays frozen. V2 repeats its existing codes and adds catalog and
/// peer-governance messages used by relationship synchronization.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u16)]
pub enum MessageTypeV2 {
    RootGovernance = 0x0001,
    DeviceOperation = 0x0002,
    TransportBinding = 0x0003,
    DeviceManifest = 0x0004,
    HubCard = 0x0005,
    FriendRequest = 0x0006,
    FriendDecision = 0x0007,
    Packet = 0x0008,
    Receipt = 0x0009,
    DeviceSync = 0x000a,
    Pairing = 0x000b,
    MailboxCommand = 0x000c,
    DeviceCatalog = 0x000d,
    PeerGovernance = 0x000e,
}

impl MessageTypeV2 {
    #[must_use]
    pub const fn from_code(code: u16) -> Option<Self> {
        match code {
            0x0001 => Some(Self::RootGovernance),
            0x0002 => Some(Self::DeviceOperation),
            0x0003 => Some(Self::TransportBinding),
            0x0004 => Some(Self::DeviceManifest),
            0x0005 => Some(Self::HubCard),
            0x0006 => Some(Self::FriendRequest),
            0x0007 => Some(Self::FriendDecision),
            0x0008 => Some(Self::Packet),
            0x0009 => Some(Self::Receipt),
            0x000a => Some(Self::DeviceSync),
            0x000b => Some(Self::Pairing),
            0x000c => Some(Self::MailboxCommand),
            0x000d => Some(Self::DeviceCatalog),
            0x000e => Some(Self::PeerGovernance),
            _ => None,
        }
    }

    #[must_use]
    pub const fn code(self) -> u16 {
        self as u16
    }
}

impl Serialize for MessageTypeV2 {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u16(self.code())
    }
}

impl<'de> Deserialize<'de> for MessageTypeV2 {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let code = u16::deserialize(deserializer)?;
        Self::from_code(code).ok_or_else(|| de::Error::custom("unknown Hub V2 message type"))
    }
}
