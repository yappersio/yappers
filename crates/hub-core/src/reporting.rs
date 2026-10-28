//! Private abuse reports. These carriers grant no Space or channel authority.
use crate::{
    bounded::{BoundedString, BoundedVec},
    codec::{
        CanonicalBody, CanonicalBytes, CanonicalShapeError, CanonicalWireError, ExtensionRegion,
        OpaqueExtensions, private,
    },
    ids::{AccountId, DeviceId, ManifestId, RoomChannelId, RoomId, RoomOperationId},
    wire::{Ed25519Signature, WireVersion},
};
use serde::{Deserialize, Serialize};

pub const REPORT_TEXT_BYTES: usize = 16_000;
pub const REPORT_EVIDENCE_BYTES: usize = 16_109;
pub const REPORT_STATEMENT_BYTES: usize = 99_174;
pub const SIGNED_REPORT_BYTES: usize = 99_529;
pub const REPORT_STATUS_STATEMENT_BYTES: usize = 433;
pub const SIGNED_REPORT_STATUS_BYTES: usize = 755;
pub const REPORT_RELAY_BYTES: usize = 100_591;
pub const REPORT_STATUS_RELAY_BYTES: usize = 13_171;
pub const REPORT_RECEIPT_BYTES: usize = 1_571;
pub const REPORT_ROW_BYTES: usize = 99_799;
pub const REPORT_STATUS_ROW_BYTES: usize = 1024;
pub const REPORT_RATE_ROW_BYTES: usize = 358;
pub const REPORT_TTL_MS: u64 = 30 * 24 * 60 * 60 * 1000;
pub const REPORT_RATE_WINDOW_MS: u64 = 60 * 60 * 1000;
pub type ReportBytes = CanonicalBytes<SignedReport, SIGNED_REPORT_BYTES>;
pub type ReportStatusBytes = CanonicalBytes<SignedReportStatus, SIGNED_REPORT_STATUS_BYTES>;
pub type ReportId = RoomOperationId;
crate::codec::extensions! {
    /// Receipt IDs name terminal status statements only when field 1 is true.
    /// Critical: an older reader must not interpret status IDs as report IDs.
    pub struct ReportReceiptExt {
        1 => status_receipt: bool,
        // Critical: older peers must never count a refusal as durable receipt.
        3 => retry_after_ms: u32,
    }
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportOffer {
    pub id: ReportId,
    pub reporter: AccountId,
    pub target: Option<AccountId>,
    pub status: Option<ReportId>,
}
impl std::fmt::Debug for ReportOffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ReportOffer([PRIVATE])")
    }
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportMeta {
    pub version: u8,
    pub reporter: AccountId,
    pub target_kind: u8,
    pub target_account: Option<AccountId>,
    pub channel_id: Option<RoomChannelId>,
    pub message_id: Option<RoomOperationId>,
    pub reason: u8,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
    pub state: u8,
    pub receipts: BoundedVec<AccountId, 8>,
    pub ext: OpaqueExtensions,
}
pub const REPORT_META_BYTES: usize = 668;
pub const REPORT_OFFERS: usize = 4;
pub const REPORT_WANTS: usize = 16;
pub const REPORT_EXCHANGE_BYTES: usize =
    2 + 32 + 1 + REPORT_OFFERS * 130 + 1 + REPORT_WANTS * 32 + 1024;
const _: () = assert!(REPORT_EXCHANGE_BYTES <= crate::limits::ROOM_SCOPED_SESSION_FRAME_BYTES);
impl std::fmt::Debug for ReportBytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ReportBytes([PRIVATE])")
    }
}
impl std::fmt::Debug for ReportStatusBytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ReportStatusBytes([PRIVATE])")
    }
}

const _: () = assert!(REPORT_RELAY_BYTES <= crate::limits::ROOM_SCOPED_SESSION_FRAME_BYTES);
const _: () = assert!(REPORT_STATUS_RELAY_BYTES <= crate::limits::ROOM_SCOPED_SESSION_FRAME_BYTES);
const _: () = assert!(REPORT_RECEIPT_BYTES <= crate::limits::ROOM_SCOPED_SESSION_FRAME_BYTES);

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportEvidence {
    pub channel_id: RoomChannelId,
    pub message_id: RoomOperationId,
    pub author_id: AccountId,
    pub created_at_ms: u64,
    pub text: BoundedString<REPORT_TEXT_BYTES>,
    pub truncated: bool,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportStatement {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub reporter: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub author_manifest_id: ManifestId,
    pub nonce: [u8; 16],
    pub created_at_ms: u64,
    /// 1 message, 2 person, 3 Space. Unknown codes confer no meaning.
    pub target_kind: u8,
    pub target_account: Option<AccountId>,
    pub channel_id: Option<RoomChannelId>,
    pub message_id: Option<RoomOperationId>,
    pub reason: u8,
    pub note: BoundedString<2000>,
    pub evidence: BoundedVec<ReportEvidence, 6>,
    pub ext: OpaqueExtensions,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedReport {
    pub report_id: ReportId,
    pub statement: CanonicalBytes<ReportStatement, REPORT_STATEMENT_BYTES>,
    pub signature: Ed25519Signature,
    pub ext: OpaqueExtensions,
}
impl std::fmt::Debug for SignedReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignedReport")
            .field("id", &self.report_id)
            .finish_non_exhaustive()
    }
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportStatusStatement {
    pub version: WireVersion,
    pub room_id: RoomId,
    pub report_id: ReportId,
    pub moderator: AccountId,
    pub device_id: DeviceId,
    pub device_generation: u32,
    pub author_manifest_id: ManifestId,
    pub state: u8,
    pub created_at_ms: u64,
    pub ext: OpaqueExtensions,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedReportStatus {
    pub statement: CanonicalBytes<ReportStatusStatement, REPORT_STATUS_STATEMENT_BYTES>,
    pub signature: Ed25519Signature,
    pub ext: OpaqueExtensions,
}
impl std::fmt::Debug for SignedReportStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SignedReportStatus([PRIVATE])")
    }
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportRow {
    pub version: u8,
    pub report: ReportBytes,
    pub expires_at_ms: u64,
    pub ext: OpaqueExtensions,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportStatusRow {
    pub version: u8,
    pub status: ReportStatusBytes,
    pub expires_at_ms: u64,
    pub ext: OpaqueExtensions,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportRateRow {
    pub version: u8,
    pub times: BoundedVec<u64, 10>,
    pub ext: OpaqueExtensions,
}

impl ReportBytes {
    /// The signed report id is the fixed-width first field of this opaque body.
    pub fn peek_id(&self) -> Result<ReportId, CanonicalWireError> {
        self.as_bytes()
            .get(..32)
            .and_then(|b| b.try_into().ok())
            .map(ReportId::from_bytes)
            .ok_or(CanonicalWireError::NonCanonical)
    }
}
pub fn report_id(statement: &[u8]) -> ReportId {
    let mut hash = blake3::Hasher::new_derive_key("hub.space-report-id.v1");
    hash.update(statement);
    ReportId::from_bytes(*hash.finalize().as_bytes())
}
pub fn report_status_id(statement: &[u8]) -> ReportId {
    let mut hash = blake3::Hasher::new_derive_key("hub.space-report-status-id.v1");
    hash.update(statement);
    ReportId::from_bytes(*hash.finalize().as_bytes())
}
pub fn report_fresh(time: u64, now: u64) -> bool {
    time > 0
        && time <= now.saturating_add(crate::limits::ALLOWED_CLOCK_SKEW_MS)
        && now
            <= time
                .saturating_add(REPORT_TTL_MS)
                .saturating_add(crate::limits::ALLOWED_CLOCK_SKEW_MS)
}
impl ReportStatement {
    pub fn check(&self) -> Result<(), CanonicalShapeError> {
        if !(1..=3).contains(&self.target_kind) || !(1..=7).contains(&self.reason) {
            return Err(CanonicalShapeError::unknown(
                u16::from(self.reason).max(u16::from(self.target_kind)),
            ));
        }
        let target_ok = match self.target_kind {
            1 => {
                self.target_account.is_some()
                    && self.channel_id.is_some()
                    && self.message_id.is_some()
            }
            2 => {
                self.target_account.is_some()
                    && self.channel_id.is_none()
                    && self.message_id.is_none()
            }
            3 => {
                self.target_account.is_none()
                    && self.channel_id.is_none()
                    && self.message_id.is_none()
            }
            _ => false,
        };
        if !target_ok
            || self.room_id.as_bytes() == &[0; 32]
            || self.reporter.as_bytes() == &[0; 32]
            || self.device_id.as_bytes() == &[0; 32]
            || self.author_manifest_id.as_bytes() == &[0; 32]
            || self.device_generation == 0
            || self.nonce == [0; 16]
            || self.created_at_ms == 0
            || self.note.as_str().chars().count() > 500
            || self.evidence.as_slice().iter().any(|e| {
                e.text.as_str().chars().count() > 4000
                    || Some(e.channel_id) != self.channel_id
                    || e.created_at_ms == 0
                    || e.created_at_ms
                        > self
                            .created_at_ms
                            .saturating_add(crate::limits::ALLOWED_CLOCK_SKEW_MS)
                    || e.message_id.as_bytes() == &[0; 32]
                    || e.author_id.as_bytes() == &[0; 32]
            })
            || self
                .target_account
                .is_some_and(|id| id.as_bytes() == &[0; 32])
            || self.channel_id.is_some_and(|id| id.as_bytes() == &[0; 32])
            || self.message_id.is_some_and(|id| id.as_bytes() == &[0; 32])
        {
            return Err(CanonicalShapeError::new("invalid report"));
        }
        if !self.evidence.is_empty() {
            let entries = self.evidence.as_slice();
            let last = entries
                .last()
                .ok_or(CanonicalShapeError::new("missing evidence"))?;
            if Some(last.message_id) != self.message_id
                || Some(last.author_id) != self.target_account
                || entries
                    .iter()
                    .enumerate()
                    .any(|(i, e)| entries[..i].iter().any(|p| p.message_id == e.message_id))
            {
                return Err(CanonicalShapeError::new("invalid report evidence anchor"));
            }
        }
        Ok(())
    }
}
impl SignedReport {
    pub fn check(&self) -> Result<(), CanonicalShapeError> {
        if self.report_id != report_id(self.statement.as_bytes())
            || self.signature.as_bytes() == &[0; 64]
        {
            return Err(CanonicalShapeError::new("invalid signed report"));
        }
        self.statement
            .decode()
            .map_err(|_| CanonicalShapeError::new("invalid report statement"))?
            .check()
    }
}
impl ReportStatusStatement {
    pub fn check(&self) -> Result<(), CanonicalShapeError> {
        if !(1..=2).contains(&self.state) {
            return Err(CanonicalShapeError::unknown(u16::from(self.state)));
        }
        if self.room_id.as_bytes() == &[0; 32]
            || self.report_id.as_bytes() == &[0; 32]
            || self.moderator.as_bytes() == &[0; 32]
            || self.device_id.as_bytes() == &[0; 32]
            || self.author_manifest_id.as_bytes() == &[0; 32]
            || self.device_generation == 0
            || self.created_at_ms == 0
        {
            return Err(CanonicalShapeError::new("invalid report status"));
        }
        Ok(())
    }
}
impl SignedReportStatus {
    pub fn check(&self) -> Result<(), CanonicalShapeError> {
        if self.signature.as_bytes() == &[0; 64] {
            return Err(CanonicalShapeError::new("unsigned report status"));
        }
        self.statement
            .decode()
            .map_err(|_| CanonicalShapeError::new("invalid status statement"))?
            .check()
    }
    pub fn wins_over(&self, held: &Self) -> Result<bool, CanonicalWireError> {
        let incoming = self.statement.decode()?;
        let previous = held.statement.decode()?;
        Ok(incoming.state > previous.state
            || (incoming.state == previous.state
                && report_status_id(self.statement.as_bytes())
                    < report_status_id(held.statement.as_bytes())))
    }
}
macro_rules! body {
    ($ty:ty, $name:literal, $cap:expr, $check:expr $(, $nested:expr)?) => {
        impl private::Sealed for $ty {}
        impl CanonicalBody for $ty {
            const BODY_NAME: &'static str = $name;
            const MAX_BODY_BYTES: usize = $cap;
            const MAX_EXTENSION_BYTES: usize = 256;
            fn extensions(&self) -> Option<&dyn ExtensionRegion> { Some(&self.ext) }
            fn validate_shape(&self) -> Result<(), CanonicalShapeError> { ($check)(self) }
            fn validate_nested_regions(&self) -> Result<(), CanonicalWireError> { $(($nested)(self)?;)? Ok(()) }
        }
    }
}
body!(
    ReportStatement,
    "space-report-statement-v1",
    REPORT_STATEMENT_BYTES,
    ReportStatement::check
);
body!(
    SignedReport,
    "space-report-v1",
    SIGNED_REPORT_BYTES,
    SignedReport::check,
    |s: &SignedReport| {
        s.statement.decode()?;
        Ok::<(), CanonicalWireError>(())
    }
);
body!(
    ReportStatusStatement,
    "space-report-status-statement-v1",
    REPORT_STATUS_STATEMENT_BYTES,
    ReportStatusStatement::check
);
body!(
    SignedReportStatus,
    "space-report-status-v1",
    SIGNED_REPORT_STATUS_BYTES,
    SignedReportStatus::check,
    |s: &SignedReportStatus| {
        s.statement.decode()?;
        Ok::<(), CanonicalWireError>(())
    }
);
body!(
    ReportRow,
    "space-report-row-v1",
    REPORT_ROW_BYTES,
    |s: &ReportRow| if s.version == 1 {
        Ok(())
    } else {
        Err(CanonicalShapeError::new("report row version"))
    }
);
body!(
    ReportStatusRow,
    "space-report-status-row-v1",
    REPORT_STATUS_ROW_BYTES,
    |s: &ReportStatusRow| if s.version == 1 {
        Ok(())
    } else {
        Err(CanonicalShapeError::new("status row version"))
    }
);
body!(
    ReportRateRow,
    "space-report-rate-row-v1",
    REPORT_RATE_ROW_BYTES,
    |s: &ReportRateRow| if s.version == 1 {
        Ok(())
    } else {
        Err(CanonicalShapeError::new("rate row version"))
    }
);

#[cfg(test)]
mod tests;

body!(
    ReportMeta,
    "space-report-metadata-v1",
    REPORT_META_BYTES,
    |s: &ReportMeta| if s.version == 1 {
        Ok(())
    } else {
        Err(CanonicalShapeError::new("report metadata version"))
    }
);

impl std::fmt::Debug for ReportEvidence {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ReportEvidence([PRIVATE])")
    }
}

impl std::fmt::Debug for ReportStatement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ReportStatement([PRIVATE])")
    }
}

impl std::fmt::Debug for ReportStatusStatement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ReportStatusStatement([PRIVATE])")
    }
}
