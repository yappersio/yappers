//! Approved recovery/authority plaintext framing (I21, I34), without authority effects.
//! Callbacks may only stage pages. Signatures, complete governance reduction and
//! record/plaintext hash verification remain mandatory before installing any state.

mod error;
mod state;
pub use error::{RecordFramingError, RecordStreamError};

use super::{
    authority::{AccountAuthorityStart, GovernancePage},
    records::RecoveryStart,
};
use crate::codec::{CanonicalBody, CanonicalBytes, read_canonical_child, write_canonical_child};
use state::State;
use std::io::{Read, Write};

/// Complete governance CB concatenation ceiling, including each canonical prefix.
///
/// bound: history-pending:gov-checkpoint -- L6: root governance grows with every device add,
/// revoke and rotation for life; a ceiling far past real use only postpones the wall. The
/// governance checkpoint lane (after m19-epochs) removes it.
pub const MAX_GOVERNANCE_BYTES: usize = crate::limits::GOVERNANCE_BYTES_CEILING;
/// Existing account governance closure operation ceiling.
///
/// bound: history-pending:gov-checkpoint -- L6: root governance grows with every device add,
/// revoke and rotation for life; a ceiling far past real use only postpones the wall. The
/// governance checkpoint lane (after m19-epochs) removes it.
pub const MAX_GOVERNANCE_OPERATIONS: usize = crate::limits::GOVERNANCE_OPERATIONS_CEILING;
/// One separately bounded governance page, retaining exact signed child bytes.
pub type GovernancePageBytes = CanonicalBytes<GovernancePage, 262000>;

/// Exact framing commitment copied into the signed RecoveryStart/AccountAuthorityStart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GovernanceSummary {
    /// Number of following governance pages, including zero for an empty stream.
    pub pages: u32,
    /// Sum of encoded CB page bytes, including every canonical length prefix.
    pub bytes: u32,
    /// BLAKE3 of that exact CB concatenation; the empty stream hashes empty bytes.
    pub digest: [u8; 32],
}
impl GovernanceSummary {
    fn validate(self) -> Result<(), RecordFramingError> {
        if usize::try_from(self.bytes).map_or(true, |bytes| bytes > MAX_GOVERNANCE_BYTES)
            || self.pages > self.bytes
        {
            return Err(RecordFramingError::Bounds);
        }
        if (self.pages == 0) != (self.bytes == 0) {
            return Err(RecordFramingError::Commitment);
        }
        if self.pages == 0 && self.digest != *blake3::hash(&[]).as_bytes() {
            return Err(RecordFramingError::Commitment);
        }
        Ok(())
    }
}

/// Computes a stream commitment one bounded page at a time, before signing its start.
/// Pages must have consecutive indices and exactly one final last flag when nonempty.
pub fn governance_summary<'a>(
    pages: impl IntoIterator<Item = &'a GovernancePageBytes>,
) -> Result<GovernanceSummary, RecordFramingError> {
    let mut state = State::default();
    for page in pages {
        state.push(page, None)?;
    }
    state.finish()
}

/// Writes CB<RecoveryStart> followed by its declared governance CB pages.
/// Only a successful return completes a candidate; discard partial output on failure.
pub fn write_recovery_stream<'a>(
    start: &RecoveryStart,
    pages: impl IntoIterator<Item = &'a GovernancePageBytes>,
    writer: &mut (impl Write + ?Sized),
) -> Result<usize, RecordFramingError> {
    write_stream::<RecoveryStart, { crate::mailbox::records::RECOVERY_START_BYTES }>(
        start, pages, writer,
    )
}

/// Writes CB<AccountAuthorityStart> followed by its declared governance CB pages.
/// The existing start validator requires a compact HubCard without inline proof.
pub fn write_authority_stream<'a>(
    start: &AccountAuthorityStart,
    pages: impl IntoIterator<Item = &'a GovernancePageBytes>,
    writer: &mut (impl Write + ?Sized),
) -> Result<usize, RecordFramingError> {
    write_stream::<AccountAuthorityStart, 328162>(start, pages, writer)
}

/// Reads a complete recovery stream, staging each bounded page before final validation.
/// Callback data is provisional. Success validates framing only, not publisher authority.
/// The caller also enforces encrypted-record limits including sealing overhead.
pub fn read_recovery_stream<E>(
    reader: &mut (impl Read + ?Sized),
    stage: impl FnMut(&GovernancePageBytes) -> Result<(), E>,
) -> Result<RecoveryStart, RecordStreamError<E>> {
    read_stream::<RecoveryStart, { crate::mailbox::records::RECOVERY_START_BYTES }, E>(
        reader, stage,
    )
}

/// Reads a complete authority stream, staging pages without installing account state.
/// Exact count, CB bytes, digest and EOF must all validate before this returns a start.
/// The caller separately enforces encrypted-record limits including sealing overhead.
pub fn read_authority_stream<E>(
    reader: &mut (impl Read + ?Sized),
    stage: impl FnMut(&GovernancePageBytes) -> Result<(), E>,
) -> Result<AccountAuthorityStart, RecordStreamError<E>> {
    read_stream::<AccountAuthorityStart, 328162, E>(reader, stage)
}

trait Start: CanonicalBody {
    fn summary(&self) -> GovernanceSummary;
}
impl Start for RecoveryStart {
    fn summary(&self) -> GovernanceSummary {
        GovernanceSummary {
            pages: self.governance_pages,
            bytes: self.governance_bytes,
            digest: self.governance_digest,
        }
    }
}
impl Start for AccountAuthorityStart {
    fn summary(&self) -> GovernanceSummary {
        GovernanceSummary {
            pages: self.governance_pages,
            bytes: self.governance_bytes,
            digest: self.governance_digest,
        }
    }
}

fn write_stream<'a, T: Start, const N: usize>(
    start: &T,
    pages: impl IntoIterator<Item = &'a GovernancePageBytes>,
    writer: &mut (impl Write + ?Sized),
) -> Result<usize, RecordFramingError> {
    let declared = start.summary();
    declared.validate()?;
    let child = CanonicalBytes::<T, N>::from_value(start)?;
    let head_bytes = write_canonical_child(writer, &child)?;
    let mut state = State::default();
    for page in pages {
        state.push(page, Some(declared.pages))?;
        state.within(&declared)?;
        write_canonical_child(writer, page)?;
    }
    let actual = state.finish()?;
    compare(actual, declared)?;
    head_bytes
        .checked_add(usize::try_from(actual.bytes).map_err(|_| RecordFramingError::Bounds)?)
        .ok_or(RecordFramingError::Bounds)
}

fn read_stream<T: Start, const N: usize, E>(
    reader: &mut (impl Read + ?Sized),
    mut stage: impl FnMut(&GovernancePageBytes) -> Result<(), E>,
) -> Result<T, RecordStreamError<E>> {
    let child = read_canonical_child::<T, N>(reader).map_err(RecordFramingError::from)?;
    let start = child.decode().map_err(RecordFramingError::from)?;
    drop(child);
    let declared = start.summary();
    declared.validate()?;
    let mut state = State::default();
    for _ in 0..declared.pages {
        let page = read_canonical_child::<GovernancePage, 262000>(reader)
            .map_err(RecordFramingError::from)?;
        state.push(&page, Some(declared.pages))?;
        state.within(&declared)?;
        stage(&page).map_err(RecordStreamError::Stage)?;
    }
    compare(state.finish()?, declared)?;
    let mut trailing = [0_u8; 1];
    if reader
        .read(&mut trailing)
        .map_err(RecordFramingError::from)?
        != 0
    {
        return Err(RecordFramingError::Trailing.into());
    }
    Ok(start)
}

fn compare(
    actual: GovernanceSummary,
    declared: GovernanceSummary,
) -> Result<(), RecordFramingError> {
    if actual.pages != declared.pages {
        return Err(RecordFramingError::Pagination);
    }
    if actual.bytes != declared.bytes || actual.digest != declared.digest {
        return Err(RecordFramingError::Commitment);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
