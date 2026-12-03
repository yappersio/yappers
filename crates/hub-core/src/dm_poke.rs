//! Ephemeral, opt-in poke on an already-live FriendPacket connection.
//!
//! A poke is never a packet: it has no delivery, receipt, archive, mailbox or
//! durable-sync identifier, and it is sealed to the one connection it arrives
//! on exactly as a typing notice is.
use crate::{
    codec::{
        CanonicalBody, CanonicalShapeError, ExtensionRegion, OpaqueExtensions, WireBody, private,
    },
    ids::{AccountId, DeviceId},
    message::MessageType,
    wire::WireVersion,
};
use serde::{Deserialize, Serialize};

pub const DM_POKE_EXPORTER_LABEL: &[u8] = b"hub.dm-poke-connection.v1";
pub const DM_POKE_BODY_BYTES: usize = 512;
pub const DM_POKE_EXTENSION_BYTES: usize = 128;
// Conservative positional postcard maxima: WireVersion u16(3), two
// AccountIds(64), DeviceId(32), generation u32(5), sequence u64(10),
// at_ms u64(10), extension region. Fixed exporter proof: 32 bytes.
/// bound: object -- the size of one item; nothing accumulates.
const MAX_UNSIGNED_ENCODING: usize = 3 + 64 + 32 + 5 + 10 + 10 + DM_POKE_EXTENSION_BYTES;
const _: () = assert!(32 + MAX_UNSIGNED_ENCODING <= DM_POKE_BODY_BYTES);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmPokeUnsigned {
    pub version: WireVersion,
    pub from_account: AccountId,
    pub to_account: AccountId,
    pub from_device: DeviceId,
    pub device_generation: u32,
    pub sequence: u64,
    /// The sender's wall clock when the poke was made.
    pub at_ms: u64,
    pub ext: OpaqueExtensions,
}

impl private::Sealed for DmPokeUnsigned {}
impl CanonicalBody for DmPokeUnsigned {
    const BODY_NAME: &'static str = "dm-poke-unsigned-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = DM_POKE_BODY_BYTES - 32;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = DM_POKE_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.from_account == self.to_account
            || self.from_account.as_bytes() == &[0; 32]
            || self.to_account.as_bytes() == &[0; 32]
            || self.from_device.as_bytes() == &[0; 32]
            || self.device_generation == 0
            || self.sequence == 0
            || self.at_ms == 0
        {
            return Err(CanonicalShapeError::new("invalid DM poke scope"));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmPokeNotice {
    pub connection_proof: [u8; 32],
    pub unsigned: DmPokeUnsigned,
}

impl private::Sealed for DmPokeNotice {}
impl CanonicalBody for DmPokeNotice {
    const BODY_NAME: &'static str = "dm-poke-notice-v1";
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_BODY_BYTES: usize = DM_POKE_BODY_BYTES;
    /// bound: object -- the size of one item; nothing accumulates.
    const MAX_EXTENSION_BYTES: usize = DM_POKE_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.unsigned.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.unsigned.validate_shape()?;
        if self.connection_proof == [0; 32] {
            return Err(CanonicalShapeError::new("missing DM poke connection proof"));
        }
        Ok(())
    }
}

impl WireBody for DmPokeNotice {
    const MESSAGE_TYPE: MessageType = MessageType::DmPoke;
}
