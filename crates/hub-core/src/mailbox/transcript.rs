//! Length-delimited ASCII-domain transcripts for mailbox signatures and KDFs.

/// A transcript cannot be represented by the specified fixed-width framing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TranscriptError {
    /// Domains must contain ASCII bytes and fit a u16 byte length.
    #[error("invalid mailbox transcript domain")]
    Domain,
    /// The field count exceeds u16 or a field length exceeds u32.
    #[error("mailbox transcript field bound exceeded")]
    Bound,
    /// Length arithmetic or a bounded allocation failed.
    #[error("mailbox transcript allocation failed")]
    Capacity,
}

/// Encodes TX(domain, fields) exactly; all framing lengths are big endian.
///
/// Numeric field values must already be encoded canonically by their caller,
/// except fields explicitly specified as big endian by the protocol.
pub fn transcript(domain: &str, fields: &[&[u8]]) -> Result<Vec<u8>, TranscriptError> {
    if !domain.is_ascii() {
        return Err(TranscriptError::Domain);
    }
    let domain_len = u16::try_from(domain.len()).map_err(|_| TranscriptError::Domain)?;
    let count = u16::try_from(fields.len()).map_err(|_| TranscriptError::Bound)?;
    let mut length = domain
        .len()
        .checked_add(4)
        .ok_or(TranscriptError::Capacity)?;
    for field in fields {
        u32::try_from(field.len()).map_err(|_| TranscriptError::Bound)?;
        length = length
            .checked_add(4)
            .and_then(|n| n.checked_add(field.len()))
            .ok_or(TranscriptError::Capacity)?;
    }
    let mut output = Vec::new();
    output
        .try_reserve_exact(length)
        .map_err(|_| TranscriptError::Capacity)?;
    output.extend_from_slice(&domain_len.to_be_bytes());
    output.extend_from_slice(domain.as_bytes());
    output.extend_from_slice(&count.to_be_bytes());
    for field in fields {
        let len = u32::try_from(field.len()).map_err(|_| TranscriptError::Bound)?;
        output.extend_from_slice(&len.to_be_bytes());
        output.extend_from_slice(field);
    }
    Ok(output)
}
