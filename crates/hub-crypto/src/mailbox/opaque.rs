//! Authentication for unknown Inner application kinds without application decoding.
//! No I/O or persistence. I04/I34: opaque bytes require certified signed authority;
//! authenticity alone does not establish addressing, durable parking or receipt eligibility.

use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body},
    ids::{AccountId, DeviceId},
    mailbox::{copy::InnerKind, inspect::inspect_inner, receipt::DeviceReceipt},
    packet::PacketEnvelope,
};

use super::{VerifiedOfflineAuthority, verify_offline_authority};
use crate::CryptoError;

/// Authenticates exact opaque Inner bytes for an expected account/device/generation.
/// `account` must be the writing grant's contact account. Known packet and receipt
/// kinds may use this path only when their artifact decoder reports Unknown;
/// understood artifacts still require their semantic verifier. Missing authority,
/// unknown Inner framing, revoked authors and mismatching hashes fail without effects.
/// OfflineAuthority authenticates only the artifact, not Inner.kind or Inner.not_after.
/// The app must still establish addressing and durably park the exact bytes before
/// deciding whether ACKs or persistence receipts are eligible.
pub fn verify_opaque_inner(
    account: AccountId,
    expected_device: DeviceId,
    expected_generation: u32,
    exact_inner: &[u8],
    is_revoked: impl Fn(DeviceId, u32) -> bool,
) -> Result<VerifiedOfflineAuthority, CryptoError> {
    let inspected = inspect_inner(exact_inner).map_err(crate::canonical::error)?;
    if !inspected.is_unknown_kind() {
        let decoded = match inspected.kind() {
            InnerKind::PACKET | InnerKind::OWN_HISTORY => {
                decode_canonical_body::<PacketEnvelope>(inspected.artifact()).map(|_| ())
            }
            InnerKind::RECEIPT => {
                decode_canonical_body::<DeviceReceipt>(inspected.artifact()).map(|_| ())
            }
            _ => return Err(CryptoError::InvalidProtocolBody),
        };
        match decoded {
            Err(CanonicalWireError::Unknown(_)) => {}
            Err(error) => return Err(crate::canonical::error(error)),
            Ok(()) => return Err(CryptoError::InvalidProtocolBody),
        }
    }
    let authority = inspected
        .authority()
        .ok_or(CryptoError::InvalidProtocolBody)?
        .decode()
        .map_err(crate::canonical::error)?;
    verify_offline_authority(
        account,
        expected_device,
        expected_generation,
        &authority,
        inspected.artifact(),
        is_revoked,
    )
}
