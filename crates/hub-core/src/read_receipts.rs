//! Account-wide read-receipt consent. The latest signed record wins across the account's
//! devices, so one device's switch reaches every device after own-account sync.

use crate::{
    codec::CanonicalBody, codec::CanonicalShapeError, codec::extensions, codec::private,
    wire::WireVersion,
};
use serde::{Deserialize, Serialize};

extensions! {
    pub struct ReadReceiptsExt {}
}

/// The account's current read-receipt choice.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadReceipts {
    pub version: WireVersion,
    pub enabled: bool,
    pub ext: ReadReceiptsExt,
}

impl private::Sealed for ReadReceipts {}
impl CanonicalBody for ReadReceipts {
    const BODY_NAME: &'static str = "read-receipts-v1";
    const MAX_BODY_BYTES: usize = 64;
    const MAX_EXTENSION_BYTES: usize = crate::limits::SMALL_EXTENSION_BYTES;

    fn extensions(&self) -> Option<&dyn crate::codec::ExtensionRegion> {
        Some(&self.ext)
    }

    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        Ok(())
    }
}
