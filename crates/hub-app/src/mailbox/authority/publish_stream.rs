//! Two bounded passes hash the canonical stream and seal one plaintext chunk at a time.
use super::{AuthorityError, RecordFramingError, RecordStreamError};
use std::io::{self, Write};
use zeroize::Zeroizing;
#[cfg(test)]
mod tests;
pub(in crate::mailbox) struct Measurement {
    pub bytes: usize,
    pub hash: [u8; 32],
}
struct Measure {
    bytes: usize,
    maximum: usize,
    hash: blake3::Hasher,
}
impl Write for Measure {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.bytes = self
            .bytes
            .checked_add(bytes.len())
            .filter(|n| *n <= self.maximum)
            .ok_or_else(|| io::Error::from(io::ErrorKind::OutOfMemory))?;
        self.hash.update(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
pub(in crate::mailbox) fn measure(
    maximum: usize,
    write: impl FnOnce(&mut dyn Write) -> Result<usize, RecordFramingError>,
) -> Result<Measurement, AuthorityError> {
    let mut writer = Measure {
        bytes: 0,
        maximum,
        hash: blake3::Hasher::new(),
    };
    let count = write(&mut writer)
        .map_err(|error| AuthorityError::Stream(RecordStreamError::Framing(error)))?;
    if count != writer.bytes || count == 0 {
        return Err(AuthorityError::Binding);
    }
    Ok(Measurement {
        bytes: count,
        hash: *writer.hash.finalize().as_bytes(),
    })
}
struct Chunks<F> {
    seal: F,
    chunk: usize,
    maximum: usize,
    bytes: usize,
    plaintext: usize,
    hash: blake3::Hasher,
    buffer: Zeroizing<Vec<u8>>,
    pages: Vec<Vec<u8>>,
    failure: Option<AuthorityError>,
}
impl<F: FnMut(u32, &[u8]) -> Result<Vec<u8>, AuthorityError>> Chunks<F> {
    fn emit(&mut self) -> Result<(), AuthorityError> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        let index = u32::try_from(self.pages.len()).map_err(|_| AuthorityError::Capacity)?;
        let page = (self.seal)(index, &self.buffer)?;
        if page.is_empty() || page.len() > 262000 {
            return Err(AuthorityError::Capacity);
        }
        self.bytes = self
            .bytes
            .checked_add(page.len())
            .filter(|n| *n <= self.maximum)
            .ok_or(AuthorityError::Capacity)?;
        self.pages.push(page);
        self.buffer.fill(0);
        self.buffer.clear();
        Ok(())
    }
}
impl<F: FnMut(u32, &[u8]) -> Result<Vec<u8>, AuthorityError>> Write for Chunks<F> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.failure.is_some() {
            return Err(io::Error::from(io::ErrorKind::InvalidData));
        }
        let total = bytes.len();
        let mut rest = bytes;
        while !rest.is_empty() {
            let count = self.chunk.saturating_sub(self.buffer.len()).min(rest.len());
            let Some((piece, tail)) = rest.split_at_checked(count) else {
                return Err(io::Error::from(io::ErrorKind::InvalidData));
            };
            self.hash.update(piece);
            self.plaintext = self.plaintext.saturating_add(piece.len());
            self.buffer.extend_from_slice(piece);
            rest = tail;
            if self.buffer.len() == self.chunk
                && let Err(error) = self.emit()
            {
                self.failure = Some(error);
                return Err(io::Error::from(io::ErrorKind::InvalidData));
            }
        }
        Ok(total)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
pub(in crate::mailbox) fn seal(
    measurement: &Measurement,
    chunk: usize,
    maximum: usize,
    seal: impl FnMut(u32, &[u8]) -> Result<Vec<u8>, AuthorityError>,
    write: impl FnOnce(&mut dyn Write) -> Result<usize, RecordFramingError>,
) -> Result<Vec<Vec<u8>>, AuthorityError> {
    if chunk == 0 || chunk > 262000 || measurement.bytes > maximum {
        return Err(AuthorityError::Capacity);
    }
    let mut writer = Chunks {
        seal,
        chunk,
        maximum,
        bytes: 0,
        plaintext: 0,
        hash: blake3::Hasher::new(),
        buffer: Zeroizing::new(Vec::with_capacity(chunk)),
        pages: Vec::new(),
        failure: None,
    };
    let result = write(&mut writer);
    if let Some(error) = writer.failure.take() {
        return Err(error);
    }
    let count =
        result.map_err(|error| AuthorityError::Stream(RecordStreamError::Framing(error)))?;
    writer.emit()?;
    if count != measurement.bytes
        || writer.plaintext != count
        || writer.hash.finalize().as_bytes() != &measurement.hash
    {
        return Err(AuthorityError::Binding);
    }
    Ok(writer.pages)
}
