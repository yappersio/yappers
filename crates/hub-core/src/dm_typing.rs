//! Ephemeral one-way notice on an already-live FriendPacket connection.
//! Sequence and exporter proof belong only to that connection; never packet,
//! delivery, receipt, archive, mailbox, or durable-sync identifiers.
use crate::{
    codec::{
        CanonicalBody, CanonicalShapeError, ExtensionRegion, OpaqueExtensions, WireBody, private,
    },
    ids::{AccountId, DeviceId},
    message::MessageType,
    wire::{Ed25519Signature, WireVersion},
};
use serde::{Deserialize, Serialize};
pub const DM_TYPING_EXPORTER_LABEL: &[u8] = b"hub.dm-typing-connection.v1";
pub const DM_TYPING_BODY_BYTES: usize = 512;
pub const DM_TYPING_EXTENSION_BYTES: usize = 128;
// Conservative positional postcard maxima: WireVersion u16(3), two
// AccountIds(64), DeviceId(32), generation u32(5), sequence u64(10), bool(1).
// The128-byte region includes its own prefix. Fixed proof32 + signature64.
const MAX_UNSIGNED_ENCODING: usize = 3 + 64 + 32 + 5 + 10 + 1 + DM_TYPING_EXTENSION_BYTES;
const _: () = assert!(MAX_UNSIGNED_ENCODING <= DM_TYPING_BODY_BYTES - 96);
const _: () = assert!(96 + MAX_UNSIGNED_ENCODING <= DM_TYPING_BODY_BYTES);
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmTypingUnsigned {
    pub version: WireVersion,
    pub from_account: AccountId,
    pub to_account: AccountId,
    pub from_device: DeviceId,
    pub device_generation: u32,
    pub sequence: u64,
    pub active: bool,
    pub ext: OpaqueExtensions,
}
impl private::Sealed for DmTypingUnsigned {}
impl CanonicalBody for DmTypingUnsigned {
    const BODY_NAME: &'static str = "dm-typing-unsigned-v1";
    const MAX_BODY_BYTES: usize = DM_TYPING_BODY_BYTES - 96;
    const MAX_EXTENSION_BYTES: usize = DM_TYPING_EXTENSION_BYTES;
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
        {
            return Err(CanonicalShapeError::new("invalid DM typing scope"));
        }
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmTypingNotice {
    pub connection_proof: [u8; 32],
    pub device_signature: Ed25519Signature,
    pub unsigned: DmTypingUnsigned,
}
impl private::Sealed for DmTypingNotice {}
impl CanonicalBody for DmTypingNotice {
    const BODY_NAME: &'static str = "dm-typing-notice-v1";
    const MAX_BODY_BYTES: usize = DM_TYPING_BODY_BYTES;
    const MAX_EXTENSION_BYTES: usize = DM_TYPING_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.unsigned.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.unsigned.validate_shape()?;
        if self.connection_proof == [0; 32] || self.device_signature.as_bytes() == &[0; 64] {
            return Err(CanonicalShapeError::new(
                "missing DM typing connection proof",
            ));
        }
        Ok(())
    }
}
impl WireBody for DmTypingNotice {
    const MESSAGE_TYPE: MessageType = MessageType::DmTyping;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmTypingSignable {
    pub connection_proof: [u8; 32],
    pub unsigned: DmTypingUnsigned,
}
impl private::Sealed for DmTypingSignable {}
impl CanonicalBody for DmTypingSignable {
    const BODY_NAME: &'static str = "dm-typing-signable-v1";
    const MAX_BODY_BYTES: usize = DM_TYPING_BODY_BYTES - 64;
    const MAX_EXTENSION_BYTES: usize = DM_TYPING_EXTENSION_BYTES;
    fn extensions(&self) -> Option<&dyn ExtensionRegion> {
        Some(&self.unsigned.ext)
    }
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        self.unsigned.validate_shape()?;
        if self.connection_proof == [0; 32] {
            return Err(CanonicalShapeError::new(
                "missing DM typing connection proof",
            ));
        }
        Ok(())
    }
}
