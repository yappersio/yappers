//! Streaming CB boundaries reuse the house prefix and canonical-child validators.
//! Unknown fields remain byte-exact; callers decide whether unknown semantics permit use.

#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::{CanonicalBody, CanonicalBytes, CanonicalWireError, read_varint, write_varint};
use std::io::{Read, Write};

/// A bounded canonical child could not be read or written in full.
#[derive(Debug, thiserror::Error)]
pub enum CanonicalChildIoError {
    /// Underlying stream failure, including a truncated prefix or body.
    #[error("canonical child I/O failed")]
    Io(#[from] std::io::Error),
    /// The house child boundary or its exact contents are invalid.
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    /// A length cannot be represented on this platform.
    #[error("canonical child length cannot be represented")]
    Length,
    /// The bounded child allocation could not be reserved.
    #[error("canonical child allocation failed")]
    Allocation,
}

/// Reads one complete CB using the house canonical Postcard length prefix.
/// Bounds and prefix minimality are checked before allocating its body. Exact
/// unknown child fields remain retained; `decode()` still reports typed Unknown.
pub fn read_canonical_child<T: CanonicalBody, const N: usize>(
    reader: &mut (impl Read + ?Sized),
) -> Result<CanonicalBytes<T, N>, CanonicalChildIoError> {
    let length = read_length::<T, N>(reader)?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(length)
        .map_err(|_| CanonicalChildIoError::Allocation)?;
    bytes.resize(length, 0);
    reader.read_exact(&mut bytes)?;
    Ok(CanonicalBytes::from_bytes_preserving_unknown(bytes)?)
}

/// Writes one validated CB without changing its retained canonical bytes.
/// Returns complete bytes written, including the house length prefix. Unknown
/// child semantics remain opaque; this function grants no authority to use them.
pub fn write_canonical_child<T: CanonicalBody, const N: usize>(
    writer: &mut (impl Write + ?Sized),
    child: &CanonicalBytes<T, N>,
) -> Result<usize, CanonicalChildIoError> {
    child.decode_preserving_unknown()?;
    let mut prefix = Vec::new();
    write_varint(
        &mut prefix,
        u64::try_from(child.as_bytes().len()).map_err(|_| CanonicalChildIoError::Length)?,
    );
    let length = prefix
        .len()
        .checked_add(child.as_bytes().len())
        .ok_or(CanonicalChildIoError::Length)?;
    writer.write_all(&prefix)?;
    writer.write_all(child.as_bytes())?;
    Ok(length)
}

fn read_length<T: CanonicalBody, const N: usize>(
    reader: &mut (impl Read + ?Sized),
) -> Result<usize, CanonicalChildIoError> {
    let mut prefix = Vec::new();
    // A Postcard collection length is usize; no current target needs more than
    // ten bytes. The house decoder and re-encoder reject overflow/nonminimal forms.
    for _ in 0..10 {
        let mut byte = [0_u8; 1];
        reader.read_exact(&mut byte)?;
        let value = *byte.first().ok_or(CanonicalChildIoError::Length)?;
        prefix.push(value);
        if value & 0x80 == 0 {
            let (value, _) =
                read_varint(&prefix, 10).map_err(|_| CanonicalWireError::NonCanonical)?;
            let mut canonical = Vec::new();
            write_varint(&mut canonical, value);
            if canonical != prefix {
                return Err(CanonicalWireError::NonCanonical.into());
            }
            let length = usize::try_from(value).map_err(|_| CanonicalChildIoError::Length)?;
            let maximum = N.min(T::MAX_BODY_BYTES);
            if length > maximum {
                return Err(CanonicalWireError::BodyTooLarge {
                    body_name: T::BODY_NAME,
                    actual: length,
                    max: maximum,
                }
                .into());
            }
            return Ok(length);
        }
    }
    Err(CanonicalWireError::NonCanonical.into())
}

#[cfg(test)]
mod tests;
