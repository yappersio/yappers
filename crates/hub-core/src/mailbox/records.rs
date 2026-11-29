//! Signed record heads, recovery plaintext and request-policy bodies.

use crate::{
    bounded::{BoundedBytes, BoundedVec},
    codec::{CanonicalBody, CanonicalShapeError, decode_canonical_body},
    ids::AccountId,
    wire::Ed25519Signature,
};

use super::ids::SlotId;
use super::mailbox_body;
use super::request::RequestBootstrap;
use super::sync_types::MailboxSyncState;
use super::ticket::DeviceCertificate;
use crate::codec::CanonicalBytes;

/// Maximum encrypted bytes in one declared record page.
pub const MAX_RECORD_PAGE_BYTES: usize = 262_000;
/// Maximum total encrypted bytes in a recovery record.
pub const MAX_RECORD_BYTES: usize = 128 * 1024 * 1024;
/// The most bytes the account's Space directory adds to the recovery metadata's extension
/// region: the canonical directory, its length prefix, the entry's field and length varints
/// and the region's longer length prefix.
pub const RECOVERY_SPACES_EXT_BYTES: usize =
    crate::space_recovery::SPACE_RECOVERY_DIRECTORY_BYTES + 16;
/// The extension bytes [`RecoveryMetadata`] keeps besides its Space directory. Raised from
/// the former 256-byte base before the 0.0.2 tag, so a later field needs no cap change:
/// ADR 0064 forbids raising it afterwards.
pub const RECOVERY_METADATA_EXT_BASE_BYTES: usize = 4 * 1024;
/// The whole [`RecoveryMetadata`] extension region: the non-directory headroom plus a
/// full Space directory.
pub const RECOVERY_METADATA_EXT_BYTES: usize =
    RECOVERY_METADATA_EXT_BASE_BYTES + RECOVERY_SPACES_EXT_BYTES;
/// Maximum canonical [`RecoveryMetadata`]: the non-extension fields (85,558,286 bytes) plus
/// the extension region. It stays below [`MAX_RECORD_BYTES`].
pub const RECOVERY_METADATA_BYTES: usize = 85_558_286 + RECOVERY_METADATA_EXT_BYTES;
/// Maximum canonical [`RecoveryStart`]: its metadata's length prefix stays four bytes. It
/// stays below [`MAX_RECORD_BYTES`].
pub const RECOVERY_START_BYTES: usize = 85_558_724 + RECOVERY_METADATA_EXT_BYTES;
const _: () = assert!(RECOVERY_METADATA_BYTES <= MAX_RECORD_BYTES);
const _: () = assert!(RECOVERY_START_BYTES <= MAX_RECORD_BYTES);
const _: () = assert!(RECOVERY_METADATA_BYTES < RECOVERY_START_BYTES);

crate::wire::open_u16_registry!(
    /// Encrypted record publication families.
    RecordKind { RECOVERY = 0, REQUEST_POLICY = 1, ACCOUNT_AUTHORITY = 2 }
);
crate::wire::open_u16_registry!(
    /// Recoverable contact state; unknown values grant no contact rights.
    RecoveryContactState { ACTIVE = 0, PENDING = 1 }
);
crate::wire::open_u16_registry!(
    /// Retained contact retirement evidence.
    RetiredContactState { REMOVED = 0, BLOCKED = 1 }
);
crate::wire::open_u16_registry!(
    /// Request admission policy enablement.
    RecoveryEnabled { DISABLED = 0, ENABLED = 1 }
);
impl crate::codec::ValidateField for RecordKind {}
impl crate::codec::ValidateField for RecoveryContactState {}
impl crate::codec::ValidateField for RetiredContactState {}
impl crate::codec::ValidateField for RecoveryEnabled {}

mailbox_body! {
    /// Slot-signed publication commitment with compare-and-swap predecessor.
    RecordHead, max = 296, ext = 64, {
        /// Open kind: 0 recovery, 1 request policy, 2 account authority.
        kind: RecordKind,
        /// Publisher-assigned monotonic record revision.
        revision: u64,
        /// Publisher-chosen identity frozen before page sealing.
        record_id: [u8; 32],
        /// Number of encrypted pages committed by the digest.
        page_count: u32,
        /// Exact declared sum of encrypted page bytes.
        total_bytes: u32,
        /// BLAKE3 of ordered, u32BE-length-prefixed encrypted pages.
        digest: [u8; 32],
        /// Hash of the complete canonical plaintext stream.
        plaintext_hash: [u8; 32],
        /// Authorized slot whose key signs this head.
        publisher_slot: SlotId,
        /// Current record identity required for atomic activation.
        expected_current: Option<[u8; 32]>,
        /// Signature binding StoreId, AllocationId and the complete head.
        signature: Ed25519Signature,
    }; signature = signature; validate = validate_record_head
}

mailbox_body! {
    /// Recoverable contact identity and request-bootstrap state.
    RecoveryContactSummary, max = 688, ext = 64, {
        /// Contact account identity.
        peer: AccountId,
        /// User-facing contact name bytes.
        name: BoundedBytes<128>,
        /// Available authenticated first-contact bootstrap.
        bootstrap: Option<CanonicalBytes<RequestBootstrap, 456>>,
        /// Open state: 0 active, 1 pending.
        state: RecoveryContactState,
    }; validate = validate_contact; retain_unknown = true
}

mailbox_body! {
    /// Retained contact revocation decision used during recovery.
    RetiredContact, max = 104, ext = 64, {
        /// Removed or blocked contact account.
        account: AccountId,
        /// Grant revision floor associated with retirement.
        grant_revision: u32,
        /// Open state: 0 removed, 1 blocked.
        state: RetiredContactState,
    }; validate = validate_retired; retain_unknown = true
}

crate::codec::extensions! {
    /// The recovery metadata's optional fields.
    pub struct RecoveryMetadataExtensions {
        /// Rank 35: the account's Space directory, so a device restored from the recovery
        /// words alone gets its Spaces back. The field is ignorable; the region keeps a
        /// 4 KiB non-directory headroom plus the directory's own bound, so a later field
        /// needs no cap raise. Field 2 stays unassigned: earlier golden records hold opaque
        /// bytes there.
        4 => spaces: CanonicalBytes<
            crate::space_recovery::SpaceRecoveryDirectory,
            { crate::space_recovery::SPACE_RECOVERY_DIRECTORY_BYTES },
        >,
    }
}

impl std::fmt::Debug
    for CanonicalBytes<
        crate::space_recovery::SpaceRecoveryDirectory,
        { crate::space_recovery::SPACE_RECOVERY_DIRECTORY_BYTES },
    >
{
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("SpaceRecoveryDirectory([REDACTED])")
    }
}

mailbox_body! {
    /// Bounded account recovery metadata, excluding the governance page stream.
    RecoveryMetadata, max = RECOVERY_METADATA_BYTES, ext = RECOVERY_METADATA_EXT_BYTES,
        ext_type = RecoveryMetadataExtensions, {
        /// Exact synchronized mailbox state, including secrets and grant decisions.
        mailbox: CanonicalBytes<MailboxSyncState, 67108864>,
        /// Canonical current manifest bytes validated by the account consumer.
        manifest: BoundedBytes<262144>,
        /// Accepted governance closure heads.
        governance_heads: BoundedVec<[u8; 32], 32>,
        /// Current and pending contact summaries: one per relationship peer, so a full friend
        /// list fits.
        contacts: BoundedVec<
            CanonicalBytes<RecoveryContactSummary, 688>,
            { crate::limits::MAX_RELATIONSHIP_PEERS },
        >,
        /// Removed and blocked contact evidence. Current devices write none: blocks are
        /// uncapped account records and retired peers have their own store, so no bounded copy
        /// of them belongs here, and no restore step reads it.
        retired: BoundedVec<CanonicalBytes<RetiredContact, 104>, 65536>,
    }
}

mailbox_body! {
    /// Account-device-signed start of a sealed recovery plaintext stream.
    RecoveryStart, max = RECOVERY_START_BYTES, ext = 64, {
        /// Exact canonical RecoveryMetadata, including extension bytes.
        metadata: BoundedBytes<RECOVERY_METADATA_BYTES>,
        /// Number of following bounded governance pages.
        governance_pages: u32,
        /// Total governance stream bytes, at most 64 MiB.
        governance_bytes: u32,
        /// Digest authenticating the complete governance stream.
        governance_digest: [u8; 32],
        /// Root-certified publishing account device.
        publisher: CanonicalBytes<DeviceCertificate, 262>,
        /// Account-device signature binding the record context and plaintext.
        signature: Ed25519Signature,
    }; signature = signature; validate = validate_recovery_start
}

mailbox_body! {
    /// Single-page request admission policy, stored as record kind 1.
    RequestPolicy, max = 547, ext = 64, ext_type=super::allocation_binding::AllocationBindingExtensions, {
        /// Request entry whose admission this policy controls.
        entry_id: [u8; 16],
        /// Root-signed request keys and authority-access binding.
        bootstrap: CanonicalBytes<RequestBootstrap, 456>,
        /// Open state: 0 disabled, 1 enabled.
        enabled: RecoveryEnabled,
        /// Separate public stranger hourly admission ceiling.
        stranger_per_hour: u16,
        /// Separate invitation-token hourly admission ceiling.
        invitation_per_hour: u16,
    }; validate = validate_request_policy
}

fn validate_open_state(known: bool, state: u16) -> Result<(), CanonicalShapeError> {
    if !known {
        return Err(CanonicalShapeError::unknown(state));
    }
    Ok(())
}

fn validate_contact(value: &RecoveryContactSummary) -> Result<(), CanonicalShapeError> {
    validate_open_state(value.state.is_known(), value.state.code())
}

fn validate_retired(value: &RetiredContact) -> Result<(), CanonicalShapeError> {
    validate_open_state(value.state.is_known(), value.state.code())
}

fn validate_request_policy(value: &RequestPolicy) -> Result<(), CanonicalShapeError> {
    validate_open_state(value.enabled.is_known(), value.enabled.code())
}

fn validate_record_head(head: &RecordHead) -> Result<(), CanonicalShapeError> {
    if !head.kind.is_known() {
        return Err(CanonicalShapeError::unknown(head.kind.code()));
    }
    let ceiling = match head.kind {
        RecordKind::RECOVERY => MAX_RECORD_BYTES,
        RecordKind::REQUEST_POLICY => RequestPolicy::MAX_BODY_BYTES,
        _ => 65 * 1024 * 1024,
    };
    if head.page_count == 0
        || head.total_bytes == 0
        || usize::try_from(head.total_bytes).map_or(true, |total| total > ceiling)
    {
        return Err(CanonicalShapeError::new(
            "invalid record page count or byte total",
        ));
    }
    let maximum = u64::from(head.page_count)
        .checked_mul(u64::try_from(MAX_RECORD_PAGE_BYTES).map_err(|_| {
            CanonicalShapeError::new("record page capacity exceeds arithmetic bound")
        })?)
        .ok_or_else(|| CanonicalShapeError::new("record page capacity overflow"))?;
    if head.page_count > head.total_bytes || u64::from(head.total_bytes) > maximum {
        return Err(CanonicalShapeError::new(
            "record bytes cannot fit the declared nonempty pages",
        ));
    }
    if head.kind == RecordKind::REQUEST_POLICY && head.page_count != 1 {
        return Err(CanonicalShapeError::new("request policy requires one page"));
    }
    Ok(())
}

fn validate_recovery_start(start: &RecoveryStart) -> Result<(), CanonicalShapeError> {
    if start.governance_bytes > 64 * 1024 * 1024 {
        return Err(CanonicalShapeError::new(
            "recovery governance exceeds byte ceiling",
        ));
    }
    decode_canonical_body::<RecoveryMetadata>(start.metadata.as_slice())
        .map(|_| ())
        .map_err(super::validation::child_error)
}

#[cfg(test)]
mod forward_tests;
