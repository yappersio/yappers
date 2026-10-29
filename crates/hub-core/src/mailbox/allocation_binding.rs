//! Allocation-bound public IDs prevent another allocation from registering them.
//! The E64 tag is private control metadata; public tickets/codes carry only IDs.

use super::{
    ids::{AllocationId, GrantId},
    transcript::{TranscriptError, transcript},
};

crate::codec::extensions! {
    /// Registration binding in critical field 1, within the carrier's existing E64.
    /// Absent is decodable for retained data; registration requires Some(tag).
    pub struct AllocationBindingExtensions {
        /// Client-held 32-byte tag used with the authenticated owning allocation.
        1 => allocation_tag: [u8; 32],
    }
}

impl AllocationBindingExtensions {
    /// Creates the mandatory registration binding while reserving the rest of E64.
    pub fn new(tag: [u8; 32]) -> Self {
        Self {
            allocation_tag: Some(tag),
            unknown: Default::default(),
        }
    }
}

/// Derives a non-implicit grant ID for the allocation and stable client-held tag.
/// Write and authority-read families share this binding but remain separate keys.
pub fn grant_id(allocation: AllocationId, tag: &[u8; 32]) -> Result<GrantId, TranscriptError> {
    derive("hub.mailbox.grant-id.v1", allocation, tag).map(GrantId::from_bytes)
}

/// Derives the request-policy entry ID without exposing the allocation in a code.
pub fn request_entry_id(
    allocation: AllocationId,
    tag: &[u8; 32],
) -> Result<[u8; 16], TranscriptError> {
    derive("hub.mailbox.request-entry-id.v1", allocation, tag)
}

fn derive(
    domain: &str,
    allocation: AllocationId,
    tag: &[u8; 32],
) -> Result<[u8; 16], TranscriptError> {
    let digest = blake3::hash(&transcript(domain, &[allocation.as_bytes(), tag])?);
    let mut result = [0; 16];
    let prefix = digest.as_bytes().get(..16).ok_or(TranscriptError::Bound)?;
    result.copy_from_slice(prefix);
    Ok(result)
}

#[cfg(test)]
mod tests;
