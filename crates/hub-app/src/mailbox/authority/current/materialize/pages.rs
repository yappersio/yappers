//! Deterministic house CB governance pages reserve their own complete E64 region.
use super::*;
use hub_core::{
    bounded::BoundedVec,
    codec::write_canonical_child,
    governance::GovernanceEnvelope,
    mailbox::{
        authority::GovernancePage,
        record_stream::{GovernancePageBytes, RecordFramingError, RecordStreamError},
    },
};

/// Packs known canonical operations into deterministic independently bounded pages.
pub(crate) fn build(
    operations: &[GovernanceEnvelope],
) -> Result<Vec<GovernancePageBytes>, AuthorityPublishError> {
    let mut pages = Vec::new();
    let mut batch = Vec::new();
    let mut bytes = 0_usize;
    for operation in operations {
        let exact = CanonicalBytes::from_value(operation)?;
        let count = write_canonical_child(&mut std::io::sink(), &exact).map_err(|error| {
            AuthorityError::Stream(RecordStreamError::Framing(RecordFramingError::Child(error)))
        })?;
        // u32 index, vector length, last flag and the full future E64 region
        // fit this conservative fixed margin; operation lengths use the house CB writer.
        if !batch.is_empty() && (batch.len() == 512 || bytes.saturating_add(count) > 262000 - 128) {
            let index = u32::try_from(pages.len()).map_err(|_| AuthorityError::Capacity)?;
            pages.push(CanonicalBytes::from_value(&GovernancePage {
                index,
                operations: BoundedVec::new(std::mem::take(&mut batch))
                    .map_err(|_| AuthorityError::Capacity)?,
                last: false,
                ext: Default::default(),
            })?);
            bytes = 0;
        }
        bytes = bytes
            .checked_add(count)
            .filter(|bytes| *bytes <= 262000 - 128)
            .ok_or(AuthorityError::Capacity)?;
        batch.push(exact);
    }
    if !batch.is_empty() {
        let index = u32::try_from(pages.len()).map_err(|_| AuthorityError::Capacity)?;
        pages.push(CanonicalBytes::from_value(&GovernancePage {
            index,
            operations: BoundedVec::new(batch).map_err(|_| AuthorityError::Capacity)?,
            last: true,
            ext: Default::default(),
        })?);
    }
    Ok(pages)
}
