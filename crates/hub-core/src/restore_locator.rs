//! Public, short-lived restore rendezvous; contains no recovery capability.
use crate::{
    codec::{CanonicalBody, CanonicalShapeError, private},
    ids::{AccountId, IrohEndpointId},
    manifest::{DirectAddresses, RelayUrls},
    wire::WireVersion,
};

/// A transport-authenticated dialing hint, never account authority. The receiver
/// must bind holder_endpoint_id to the actual connection peer and its pending
/// account/nonce before admitting a bounded candidate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryHolderHint {
    pub version: WireVersion,
    pub recovered_account_id: AccountId,
    pub restore_nonce: [u8; 32],
    pub holder_endpoint_id: IrohEndpointId,
    pub expires_at_ms: u64,
    pub direct_addresses: DirectAddresses,
    pub relay_urls: RelayUrls,
}
impl RecoveryHolderHint {
    pub fn validate_at(&self, now_ms: u64) -> Result<(), CanonicalShapeError> {
        CanonicalBody::validate_shape(self)?;
        if self.expires_at_ms <= now_ms || self.expires_at_ms - now_ms > RESTORE_LOCATOR_LIFETIME_MS
        {
            return Err(CanonicalShapeError::new(
                "expired or excessive recovery holder hint",
            ));
        }
        Ok(())
    }
}
impl private::Sealed for RecoveryHolderHint {}
impl CanonicalBody for RecoveryHolderHint {
    const BODY_NAME: &'static str = "account-recovery-holder-hint-v1";
    const MAX_BODY_BYTES: usize = RESTORE_LOCATOR_BODY_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.recovered_account_id.as_bytes() == &[0; 32]
            || self.holder_endpoint_id.as_bytes() == &[0; 32]
            || self.restore_nonce == [0; 32]
            || self.expires_at_ms == 0
            || self
                .direct_addresses
                .as_slice()
                .windows(2)
                .any(|w| w[0].as_str() >= w[1].as_str())
            || self
                .relay_urls
                .as_slice()
                .windows(2)
                .any(|w| w[0].as_str() >= w[1].as_str())
        {
            return Err(CanonicalShapeError::new("invalid recovery holder hint"));
        }
        Ok(())
    }
}
impl crate::codec::WireBody for RecoveryHolderHint {
    const MESSAGE_TYPE: crate::message::MessageType = crate::message::MessageType::AccountRecovery;
}
use serde::{Deserialize, Serialize};
pub const RESTORE_LOCATOR_RECORD_NAME: &str = "_hub-restore";
pub const RESTORE_LOCATOR_BODY_BYTES: usize = 512;
pub const RESTORE_LOCATOR_LIFETIME_MS: u64 = 5 * 60 * 1000;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreLocatorBody {
    pub version: WireVersion,
    pub account_id: AccountId,
    pub claimant_endpoint_id: IrohEndpointId,
    pub nonce: [u8; 32],
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    pub direct_addresses: DirectAddresses,
    pub relay_urls: RelayUrls,
}
impl RestoreLocatorBody {
    pub fn validate_at(&self, now_ms: u64) -> Result<(), CanonicalShapeError> {
        CanonicalBody::validate_shape(self)?;
        if now_ms < self.issued_at_ms || now_ms >= self.expires_at_ms {
            return Err(CanonicalShapeError::new(
                "expired or future restore locator",
            ));
        }
        Ok(())
    }
}
impl private::Sealed for RestoreLocatorBody {}
impl CanonicalBody for RestoreLocatorBody {
    const BODY_NAME: &'static str = "account-restore-locator-v1";
    const MAX_BODY_BYTES: usize = RESTORE_LOCATOR_BODY_BYTES;
    fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.account_id.as_bytes() == &[0; 32]
            || self.claimant_endpoint_id.as_bytes() == &[0; 32]
            || self.nonce == [0; 32]
            || self.expires_at_ms <= self.issued_at_ms
            || self.expires_at_ms - self.issued_at_ms > RESTORE_LOCATOR_LIFETIME_MS
            || self
                .direct_addresses
                .as_slice()
                .windows(2)
                .any(|w| w[0].as_str() >= w[1].as_str())
            || self
                .relay_urls
                .as_slice()
                .windows(2)
                .any(|w| w[0].as_str() >= w[1].as_str())
        {
            return Err(CanonicalShapeError::new("invalid restore locator"));
        }
        Ok(())
    }
}
