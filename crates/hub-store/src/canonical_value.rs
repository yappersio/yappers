//! Checked framing for stored rows: a big-endian `version (2) ++ body length (4) ++ body`, so a
//! row whose layout changes is told apart by its version, never misread; no decoding or
//! authority effects.
#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

/// Invalid current row framing, independently of its canonical body's semantics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ValueLayoutError {
    /// The fixed version or length prefix is incomplete.
    Truncated,
    /// The row uses a different internal layout.
    Version,
    /// The declared body exceeds the owning repository's bound.
    Size,
    /// The declared length does not consume exactly the stored value.
    Length,
}

/// Frames `body` under `version` with the fixed prefix [`body`] checks. A body over `maximum`
/// is refused here, so a row that frames always reads back.
pub(crate) fn frame(
    version: u16,
    body: &[u8],
    maximum: usize,
) -> Result<Vec<u8>, ValueLayoutError> {
    if body.len() > maximum {
        return Err(ValueLayoutError::Size);
    }
    let length = u32::try_from(body.len()).map_err(|_| ValueLayoutError::Size)?;
    let mut encoded = Vec::with_capacity(size_of::<u16>() + size_of::<u32>() + body.len());
    encoded.extend_from_slice(&version.to_be_bytes());
    encoded.extend_from_slice(&length.to_be_bytes());
    encoded.extend_from_slice(body);
    Ok(encoded)
}

/// Borrows one exact bounded body after checking its fixed big-endian prefix.
pub(crate) fn body(
    encoded: &[u8],
    expected_version: u16,
    maximum: usize,
) -> Result<&[u8], ValueLayoutError> {
    let (version, rest) = encoded
        .split_at_checked(size_of::<u16>())
        .ok_or(ValueLayoutError::Truncated)?;
    let version = u16::from_be_bytes(
        version
            .try_into()
            .map_err(|_| ValueLayoutError::Truncated)?,
    );
    if version != expected_version {
        return Err(ValueLayoutError::Version);
    }
    let (length, body) = rest
        .split_at_checked(size_of::<u32>())
        .ok_or(ValueLayoutError::Truncated)?;
    let declared = usize::try_from(u32::from_be_bytes(
        length.try_into().map_err(|_| ValueLayoutError::Truncated)?,
    ))
    .map_err(|_| ValueLayoutError::Size)?;
    if declared > maximum {
        return Err(ValueLayoutError::Size);
    }
    if declared != body.len() {
        return Err(ValueLayoutError::Length);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    //! Physical framing refuses malformed lengths before a body decoder can allocate.
    use super::*;

    #[test]
    fn exact_boundaries_reject_truncation_tail_and_exaggerated_lengths() {
        let exact = [0, 1, 0, 0, 0, 2, 17, 23];
        assert_eq!(body(&exact, 1, 2), Ok([17, 23].as_slice()));
        for length in 0..exact.len() {
            assert!(body(exact.get(..length).unwrap_or_default(), 1, 2).is_err());
        }
        assert_eq!(body(&exact, 2, 2), Err(ValueLayoutError::Version));
        assert_eq!(body(&exact, 1, 1), Err(ValueLayoutError::Size));
        assert_eq!(
            body(&[0, 1, 0, 0, 0, 0, 17], 1, 2),
            Err(ValueLayoutError::Length)
        );
        assert_eq!(
            body(&[0, 1, 255, 255, 255, 255], 1, 2),
            Err(ValueLayoutError::Size)
        );
        assert_eq!(body(&[0, 1, 0, 0, 0, 0], 1, 0), Ok([].as_slice()));
    }

    #[test]
    fn frame_is_the_prefix_body_reads_and_refuses_an_oversized_body() {
        assert_eq!(frame(1, &[17, 23], 2), Ok(vec![0, 1, 0, 0, 0, 2, 17, 23]));
        assert_eq!(frame(1, &[17, 23], 1), Err(ValueLayoutError::Size));
        assert_eq!(frame(258, &[], 0), Ok(vec![1, 2, 0, 0, 0, 0]));
    }
}
