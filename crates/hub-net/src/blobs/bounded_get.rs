//! Reject the raw blob size header before iroh can create an import.
//! Existing partial/complete blobs are untouched on a descriptor mismatch.
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use bytes::Bytes;
use iroh::endpoint::{Connection, VarInt};
use iroh_blobs::{
    api::remote::GetStreamPair,
    get::StreamPair,
    util::{RecvStream, SendStream},
};

pub(super) struct BoundedGet {
    pub connection: Connection,
    pub expected_bytes: u64,
    /// Set when the connection would not open a stream. iroh-blobs reports that as a local
    /// failure, as it does a full disk.
    pub unopened: Arc<AtomicBool>,
}

impl GetStreamPair for BoundedGet {
    async fn open_stream_pair(self) -> io::Result<StreamPair<impl RecvStream, impl SendStream>> {
        let (send, recv) = self
            .connection
            .open_bi()
            .await
            .inspect_err(|_| self.unopened.store(true, Ordering::Release))?;
        Ok(StreamPair::new(
            self.connection.stable_id() as u64,
            CheckedReader {
                inner: recv,
                expected: self.expected_bytes,
                header: None,
                // A full binary Bao tree has fewer internal nodes than leaves.
                // Each node contributes a pair of 32-byte hashes. This also covers
                // partial GET proofs, the final chunk, and the 8-byte size header.
                remaining: self.expected_bytes + self.expected_bytes.div_ceil(1024) * 64 + 8,
            },
            send,
        ))
    }
}

struct CheckedReader<R> {
    inner: R,
    expected: u64,
    header: Option<Bytes>,
    remaining: u64,
}

impl<R: RecvStream> CheckedReader<R> {
    async fn read(&mut self, len: usize) -> io::Result<Bytes> {
        if self.header.is_none() {
            let mut header = [0; 8];
            self.inner.recv_exact(&mut header).await?;
            if u64::from_le_bytes(header) != self.expected {
                let _ = self.inner.stop(1_u8.into());
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "blob size differs from descriptor",
                ));
            }
            self.header = Some(Bytes::copy_from_slice(&header));
        }
        if len as u64 > self.remaining {
            let _ = self.inner.stop(1_u8.into());
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "blob response exceeds byte budget",
            ));
        }
        let mut result = Vec::with_capacity(len);
        if let Some(header) = self.header.as_mut() {
            let prefix = header.split_to(len.min(header.len()));
            result.extend_from_slice(&prefix);
        }
        if result.len() < len {
            result.extend_from_slice(&self.inner.recv_bytes(len - result.len()).await?);
        }
        self.remaining -= result.len() as u64;
        Ok(result.into())
    }
}

impl<R: RecvStream> RecvStream for CheckedReader<R> {
    async fn recv_bytes(&mut self, len: usize) -> io::Result<Bytes> {
        self.read(len).await
    }
    async fn recv_bytes_exact(&mut self, len: usize) -> io::Result<Bytes> {
        let bytes = self.read(len).await?;
        if bytes.len() != len {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(bytes)
    }
    async fn recv_exact(&mut self, target: &mut [u8]) -> io::Result<()> {
        target.copy_from_slice(&self.recv_bytes_exact(target.len()).await?);
        Ok(())
    }
    fn stop(&mut self, code: VarInt) -> io::Result<()> {
        self.inner.stop(code)
    }
    fn id(&self) -> u64 {
        self.inner.id()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mismatched_header_is_rejected_without_reading_payload() {
        let mut wire = 8_000_000_u64.to_le_bytes().to_vec();
        wire.extend_from_slice(&[7; 1024]);
        let mut reader = CheckedReader {
            inner: Bytes::from(wire),
            expected: 1024,
            header: None,
            remaining: 1096,
        };
        assert!(reader.recv_bytes_exact(8).await.is_err());
        assert_eq!(
            reader.inner.len(),
            1024,
            "only the size header was consumed"
        );
    }

    #[tokio::test]
    async fn checked_header_replays_and_budget_refuses_before_reading_extra_bytes() {
        let mut wire = 4_u64.to_le_bytes().to_vec();
        wire.extend_from_slice(&[1, 2, 3, 4, 5]);
        let mut reader = CheckedReader {
            inner: Bytes::from(wire),
            expected: 4,
            header: None,
            remaining: 12,
        };
        assert_eq!(
            reader.recv_bytes_exact(3).await.unwrap().as_ref(),
            &[4, 0, 0]
        );
        let mut rest = [0; 9];
        reader.recv_exact(&mut rest).await.unwrap();
        assert_eq!(rest, [0, 0, 0, 0, 0, 1, 2, 3, 4]);
        assert!(reader.recv_bytes(1).await.is_err());
        assert_eq!(reader.inner.as_ref(), &[5]);
    }
}
