//! Account-wide read-receipt consent. The latest signed record wins across the account's
//! devices, so one device's switch reaches every device after own-account sync. "Latest" is
//! causal (A8): each choice carries one more than the highest revision its device held, and
//! the highest revision wins, then the later signed time, then the greater operation id. A
//! sibling whose clock was far ahead therefore never outranks the choices made after its own.

use crate::{
    codec::CanonicalBody, codec::CanonicalShapeError, codec::extensions, codec::private,
    wire::WireVersion,
};
use serde::{Deserialize, Serialize};

extensions! {
    pub struct ReadReceiptsExt {
        /// One more than the highest revision of the choices the signing device held: the
        /// causal order of the account's choices ([`ReadReceipts::rank`]).
        2 => revision: u64,
    }
}

/// The account's current read-receipt choice.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadReceipts {
    pub version: WireVersion,
    pub enabled: bool,
    pub ext: ReadReceiptsExt,
}

impl ReadReceipts {
    /// This choice's causal revision; a choice without one counts as revision 0.
    #[must_use]
    pub fn revision(&self) -> u64 {
        self.ext.revision.unwrap_or(0)
    }

    /// How this choice, signed at `created_at_ms` as operation `operation_id`, ranks among
    /// the account's choices: the greatest rank is the account's setting.
    #[must_use]
    pub fn rank<Id: Ord>(&self, created_at_ms: u64, operation_id: Id) -> (u64, u64, Id) {
        (self.revision(), created_at_ms, operation_id)
    }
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
