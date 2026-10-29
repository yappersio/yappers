//! One-page-at-a-time accounting hashes exact canonical CB bytes and their prefixes.

use super::{
    GovernancePageBytes, GovernanceSummary, MAX_GOVERNANCE_BYTES, MAX_GOVERNANCE_OPERATIONS,
    RecordFramingError,
};
use crate::codec::write_canonical_child;
use std::io::Write;

#[derive(Default)]
pub(super) struct State {
    pages: u32,
    bytes: u32,
    operations: usize,
    ended: bool,
    hasher: blake3::Hasher,
}
impl State {
    pub(super) fn push(
        &mut self,
        bytes: &GovernancePageBytes,
        expected: Option<u32>,
    ) -> Result<(), RecordFramingError> {
        let page = bytes.decode()?;
        let next = self
            .pages
            .checked_add(1)
            .ok_or(RecordFramingError::Bounds)?;
        if self.ended
            || page.index != self.pages
            || expected.is_some_and(|count| page.last != (next == count))
        {
            return Err(RecordFramingError::Pagination);
        }
        let operations = self
            .operations
            .checked_add(page.operations.len())
            .filter(|total| *total <= MAX_GOVERNANCE_OPERATIONS)
            .ok_or(RecordFramingError::Bounds)?;
        let encoded = write_canonical_child(&mut HashWriter(&mut self.hasher), bytes)?;
        let total = usize::try_from(self.bytes)
            .ok()
            .and_then(|value| value.checked_add(encoded))
            .filter(|total| *total <= MAX_GOVERNANCE_BYTES)
            .ok_or(RecordFramingError::Bounds)?;
        self.pages = next;
        self.bytes = u32::try_from(total).map_err(|_| RecordFramingError::Bounds)?;
        self.operations = operations;
        self.ended = page.last;
        Ok(())
    }
    pub(super) fn finish(self) -> Result<GovernanceSummary, RecordFramingError> {
        if self.pages != 0 && !self.ended {
            return Err(RecordFramingError::Pagination);
        }
        Ok(GovernanceSummary {
            pages: self.pages,
            bytes: self.bytes,
            digest: *self.hasher.finalize().as_bytes(),
        })
    }
    pub(super) fn within(&self, declared: &GovernanceSummary) -> Result<(), RecordFramingError> {
        if self.pages > declared.pages {
            return Err(RecordFramingError::Pagination);
        }
        if self.bytes > declared.bytes {
            return Err(RecordFramingError::Commitment);
        }
        Ok(())
    }
}

struct HashWriter<'a>(&'a mut blake3::Hasher);
impl Write for HashWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
