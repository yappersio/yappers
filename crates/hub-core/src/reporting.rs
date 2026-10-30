//! Private abuse reports. These carriers grant no Space or channel authority.
use crate::{
    bounded::{BoundedString, BoundedVec},
    codec::{CanonicalBytes, CanonicalShapeError, CanonicalWireError, OpaqueExtensions},
    domains::IdentifierDomain,
    ids::{AccountId, DeviceId, ManifestId, RoomChannelId, RoomId, RoomOperationId},
    wire::{Ed25519Signature, WireVersion},
};
use serde::{Deserialize, Serialize};

const EXT: usize = 256;
const FRAME_EXT: usize = 1024;
/// version/tag, topic and vector count of a report frame.
const FRAME_HEAD: usize = 2 + 32 + 1;
pub const REPORT_TEXT_BYTES: usize = 16_000;
pub const REPORT_NOTE_BYTES: usize = 2_000;
/// channel, message and author ids, time, text.
pub const REPORT_EVIDENCE_BYTES: usize = 96 + 10 + 2 + REPORT_TEXT_BYTES;
/// version, room/reporter/device, generation, manifest, nonce, time, target kind, three optional
/// ids, reason, note, six evidence entries, ext.
pub const REPORT_STATEMENT_BYTES: usize = 1
    + 96
    + 5
    + 32
    + 16
    + 10
    + 1
    + 3 * 33
    + 1
    + (2 + REPORT_NOTE_BYTES)
    + (1 + 6 * REPORT_EVIDENCE_BYTES)
    + EXT;
pub const SIGNED_REPORT_BYTES: usize = 32 + (3 + REPORT_STATEMENT_BYTES) + 64;
/// version, room/report/moderator/device ids, generation, manifest, decision, time, ext.
pub const REPORT_STATUS_STATEMENT_BYTES: usize = 1 + 128 + 5 + 32 + 1 + 10 + EXT;
pub const SIGNED_REPORT_STATUS_BYTES: usize = (2 + REPORT_STATUS_STATEMENT_BYTES) + 64;
pub const REPORT_RELAY_BYTES: usize = FRAME_HEAD + (3 + SIGNED_REPORT_BYTES) + FRAME_EXT;
pub const REPORT_STATUS_RELAY_BYTES: usize =
    FRAME_HEAD + REPORT_WANTS * (2 + SIGNED_REPORT_STATUS_BYTES) + FRAME_EXT;
pub const REPORT_RECEIPT_BYTES: usize = FRAME_HEAD + REPORT_WANTS * 32 + FRAME_EXT;
/// version, count, ten times, ext.
pub const REPORT_RATE_ROW_BYTES: usize = 1 + 1 + 10 * 10 + EXT;
/// Session frame tags 62 to 65: relay, status relay, receipt and exchange.
pub const REPORT_FRAME_TAGS: std::ops::RangeInclusive<u16> = 62..=65;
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
/// A row's local state; only the two decisions travel, as [`ReportDecision`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReportState {
    Open,
    Dismissed,
    Resolved,
    Delivered,
}
/// A moderator's signed decision; a code this build does not know is unknown, never malformed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ReportDecision(u8);
impl ReportDecision {
    pub const DISMISSED: Self = Self(1);
    pub const RESOLVED: Self = Self(2);
    pub const fn code(self) -> u8 {
        self.0
    }
    /// The row state a known decision sets.
    pub fn state(self) -> Option<ReportState> {
        match self {
            Self::DISMISSED => Some(ReportState::Dismissed),
            Self::RESOLVED => Some(ReportState::Resolved),
            _ => None,
        }
    }
}
crate::codec::redacted_debug!(
    ReportOffer,
    ReportBytes,
    ReportStatusBytes,
    SignedReportStatus,
    SignedReport,
    ReportEvidence,
    ReportStatement,
    ReportStatusStatement,
    ReportMeta
);
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportMeta {
    pub version: WireVersion,
    pub reporter: AccountId,
    pub target_kind: u8,
    pub target_account: Option<AccountId>,
    pub channel_id: Option<RoomChannelId>,
    pub message_id: Option<RoomOperationId>,
    pub reason: u8,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
    pub state: ReportState,
    pub receipts: BoundedVec<AccountId, 8>,
    pub ext: OpaqueExtensions,
}
/// version, reporter, target kind, optional ids, reason, creation/expiry, state, eight receipts,
/// ext.
pub const REPORT_META_BYTES: usize = 1 + 32 + 1 + 3 * 33 + 1 + 20 + 1 + (1 + 8 * 32) + EXT;
pub const REPORT_OFFERS: usize = 4;
pub const REPORT_WANTS: usize = 16;
pub const REPORT_EXCHANGE_BYTES: usize =
    FRAME_HEAD + REPORT_OFFERS * 130 + 1 + REPORT_WANTS * 32 + FRAME_EXT;
const _: () = assert!(REPORT_EXCHANGE_BYTES <= crate::limits::ROOM_SCOPED_SESSION_FRAME_BYTES);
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
    pub note: BoundedString<REPORT_NOTE_BYTES>,
    pub evidence: BoundedVec<ReportEvidence, 6>,
    pub ext: OpaqueExtensions,
}
/// The signature covers the statement bytes, extensions included; the envelope has no region.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedReport {
    pub report_id: ReportId,
    pub statement: CanonicalBytes<ReportStatement, REPORT_STATEMENT_BYTES>,
    pub signature: Ed25519Signature,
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
    pub decision: ReportDecision,
    pub created_at_ms: u64,
    pub ext: OpaqueExtensions,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedReportStatus {
    pub statement: CanonicalBytes<ReportStatusStatement, REPORT_STATUS_STATEMENT_BYTES>,
    pub signature: Ed25519Signature,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportRateRow {
    pub version: WireVersion,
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
fn derived_id(domain: IdentifierDomain, statement: &[u8]) -> ReportId {
    let mut hash = blake3::Hasher::new_derive_key(domain.as_str());
    hash.update(statement);
    ReportId::from_bytes(*hash.finalize().as_bytes())
}
pub fn report_id(statement: &[u8]) -> ReportId {
    derived_id(IdentifierDomain::SpaceReport, statement)
}
pub fn report_status_id(statement: &[u8]) -> ReportId {
    derived_id(IdentifierDomain::SpaceReportStatus, statement)
}
pub fn report_fresh(time: u64, now: u64) -> bool {
    time > 0
        && time <= now.saturating_add(crate::limits::ALLOWED_CLOCK_SKEW_MS)
        && now
            <= time
                .saturating_add(REPORT_TTL_MS)
                .saturating_add(crate::limits::ALLOWED_CLOCK_SKEW_MS)
}
fn zero(id: &[u8; 32]) -> bool {
    id == &[0; 32]
}
impl ReportStatement {
    pub fn check(&self) -> Result<(), CanonicalShapeError> {
        if self.target_kind == 0 || self.reason == 0 {
            return Err(CanonicalShapeError::new("invalid report code"));
        }
        let unknown = if self.target_kind > 3 {
            self.target_kind
        } else {
            self.reason
        };
        if self.target_kind > 3 || self.reason > 7 {
            return Err(CanonicalShapeError::unknown(u16::from(unknown)));
        }
        let ids = (
            self.target_account.is_some(),
            self.channel_id.is_some(),
            self.message_id.is_some(),
        );
        let target_ok = match self.target_kind {
            1 => ids == (true, true, true),
            2 => ids == (true, false, false),
            _ => ids == (false, false, false),
        };
        let skew = crate::limits::ALLOWED_CLOCK_SKEW_MS;
        if !target_ok
            || self.target_account == Some(self.reporter)
            || [
                self.room_id.as_bytes(),
                self.reporter.as_bytes(),
                self.device_id.as_bytes(),
                self.author_manifest_id.as_bytes(),
            ]
            .into_iter()
            .chain(self.target_account.as_ref().map(AccountId::as_bytes))
            .chain(self.channel_id.as_ref().map(RoomChannelId::as_bytes))
            .chain(self.message_id.as_ref().map(RoomOperationId::as_bytes))
            .any(zero)
            || self.device_generation == 0
            || self.nonce == [0; 16]
            || self.created_at_ms == 0
            || self.note.as_str().chars().count() > 500
            || self.evidence.as_slice().iter().any(|e| {
                e.text.as_str().chars().count() > 4000
                    || Some(e.channel_id) != self.channel_id
                    || e.created_at_ms == 0
                    || e.created_at_ms > self.created_at_ms.saturating_add(skew)
                    || zero(e.message_id.as_bytes())
                    || zero(e.author_id.as_bytes())
            })
        {
            return Err(CanonicalShapeError::new("invalid report"));
        }
        let entries = self.evidence.as_slice();
        if let Some(last) = entries.last()
            && (Some(last.message_id) != self.message_id
                || Some(last.author_id) != self.target_account
                || entries
                    .iter()
                    .enumerate()
                    .any(|(i, e)| entries[..i].iter().any(|p| p.message_id == e.message_id)))
        {
            return Err(CanonicalShapeError::new("invalid report evidence anchor"));
        }
        Ok(())
    }
}
impl SignedReport {
    /// The statement itself is checked when its nested bytes decode.
    pub fn check(&self) -> Result<(), CanonicalShapeError> {
        if self.report_id != report_id(self.statement.as_bytes())
            || self.signature.as_bytes() == &[0; 64]
        {
            return Err(CanonicalShapeError::new("invalid signed report"));
        }
        Ok(())
    }
}
impl ReportStatusStatement {
    pub fn check(&self) -> Result<(), CanonicalShapeError> {
        if self.decision.code() == 0 {
            return Err(CanonicalShapeError::new("invalid report decision"));
        }
        if self.decision.state().is_none() {
            return Err(CanonicalShapeError::unknown(u16::from(
                self.decision.code(),
            )));
        }
        if [
            self.room_id.as_bytes(),
            self.report_id.as_bytes(),
            self.moderator.as_bytes(),
            self.device_id.as_bytes(),
            self.author_manifest_id.as_bytes(),
        ]
        .into_iter()
        .any(zero)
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
        Ok(())
    }
    /// Resolved beats dismissed; equal decisions keep the smallest statement hash.
    pub fn wins_over(&self, held: &Self) -> Result<bool, CanonicalWireError> {
        let incoming = self.statement.decode()?.decision;
        let previous = held.statement.decode()?.decision;
        Ok(incoming > previous
            || (incoming == previous
                && report_status_id(self.statement.as_bytes())
                    < report_status_id(held.statement.as_bytes())))
    }
}
crate::codec::canonical_body!(
    ReportStatement, "space-report-statement-v1", REPORT_STATEMENT_BYTES,
    ReportStatement::check => std::convert::identity; ext = EXT
);
crate::codec::canonical_body!(
    SignedReport, "space-report-v1", SIGNED_REPORT_BYTES, SignedReport::check;
    nested = |r: &SignedReport| r.statement.decode().map(drop)
);
crate::codec::canonical_body!(
    ReportStatusStatement, "space-report-status-statement-v1", REPORT_STATUS_STATEMENT_BYTES,
    ReportStatusStatement::check => std::convert::identity; ext = EXT
);
crate::codec::canonical_body!(
    SignedReportStatus, "space-report-status-v1", SIGNED_REPORT_STATUS_BYTES,
    SignedReportStatus::check;
    nested = |s: &SignedReportStatus| s.statement.decode().map(drop)
);
crate::codec::canonical_body!(
    ReportRateRow, "space-report-rate-row-v1", REPORT_RATE_ROW_BYTES; ext = EXT
);
crate::codec::canonical_body!(
    ReportMeta, "space-report-metadata-v1", REPORT_META_BYTES; ext = EXT
);

#[cfg(test)]
mod tests;
