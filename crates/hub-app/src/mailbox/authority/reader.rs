//! One encrypted page at a time feeds the canonical stream parser and both whole-record hashes.

use super::{AuthorityError, RecordHead};
use std::io::{self, Read};
use zeroize::Zeroizing;

pub(in crate::mailbox) struct RecordReader<S, O> {
    source: S,
    open: O,
    head: RecordHead,
    index: u32,
    encrypted_bytes: u64,
    encrypted: blake3::Hasher,
    plaintext: blake3::Hasher,
    buffer: Zeroizing<Vec<u8>>,
    position: usize,
    verified: bool,
    failure: Option<AuthorityError>,
}
impl<S, O> RecordReader<S, O>
where
    S: FnMut(u32) -> Result<Vec<u8>, AuthorityError>,
    O: FnMut(u32, &[u8]) -> Result<Zeroizing<Vec<u8>>, AuthorityError>,
{
    pub(in crate::mailbox) fn new(head: RecordHead, source: S, open: O) -> Self {
        Self {
            source,
            open,
            head,
            index: 0,
            encrypted_bytes: 0,
            encrypted: blake3::Hasher::new(),
            plaintext: blake3::Hasher::new(),
            buffer: Zeroizing::new(Vec::new()),
            position: 0,
            verified: false,
            failure: None,
        }
    }
    pub(in crate::mailbox) fn finish<T>(
        &mut self,
        result: Result<T, AuthorityError>,
    ) -> Result<T, AuthorityError> {
        if let Some(error) = self.failure.take() {
            return Err(error);
        }
        let value = result?;
        if !self.verified {
            return Err(AuthorityError::Binding);
        }
        Ok(value)
    }
    fn next(&mut self) -> Result<bool, AuthorityError> {
        if self.index == self.head.page_count {
            if self.encrypted_bytes != u64::from(self.head.total_bytes)
                || self.encrypted.finalize().as_bytes() != &self.head.digest
                || self.plaintext.finalize().as_bytes() != &self.head.plaintext_hash
            {
                return Err(AuthorityError::Binding);
            }
            self.verified = true;
            return Ok(false);
        }
        let page = (self.source)(self.index)?;
        if page.is_empty() || page.len() > 262000 {
            return Err(AuthorityError::Binding);
        }
        self.encrypted_bytes = self
            .encrypted_bytes
            .checked_add(u64::try_from(page.len()).map_err(|_| AuthorityError::Capacity)?)
            .filter(|bytes| *bytes <= u64::from(self.head.total_bytes))
            .ok_or(AuthorityError::Capacity)?;
        let length = u32::try_from(page.len()).map_err(|_| AuthorityError::Capacity)?;
        self.encrypted.update(&length.to_be_bytes());
        self.encrypted.update(&page);
        let plaintext = (self.open)(self.index, &page)?;
        if plaintext.is_empty() || plaintext.len() > 262000 {
            return Err(AuthorityError::Binding);
        }
        self.plaintext.update(&plaintext);
        self.buffer = plaintext;
        self.position = 0;
        self.index += 1;
        Ok(true)
    }
}
impl<S, O> Read for RecordReader<S, O>
where
    S: FnMut(u32) -> Result<Vec<u8>, AuthorityError>,
    O: FnMut(u32, &[u8]) -> Result<Zeroizing<Vec<u8>>, AuthorityError>,
{
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        if self.failure.is_some() {
            return Err(io::Error::from(io::ErrorKind::InvalidData));
        }
        if self.position == self.buffer.len() {
            match self.next() {
                Ok(false) => return Ok(0),
                Ok(true) => {}
                Err(error) => {
                    self.failure = Some(error);
                    return Err(io::Error::from(io::ErrorKind::InvalidData));
                }
            }
        }
        let available = self
            .buffer
            .get(self.position..)
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))?;
        let count = available.len().min(out.len());
        let source = available
            .get(..count)
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))?;
        let target = out
            .get_mut(..count)
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidData))?;
        target.copy_from_slice(source);
        self.position += count;
        Ok(count)
    }
}
