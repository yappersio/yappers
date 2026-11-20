//! DM call ringing on a live-audio session's control stream
//! (`docs/design/dm-calls.md`).
//!
//! A DM call's live-audio session is authenticated before anyone answers:
//! the caller dials each of the callee's devices and the handshake admits
//! the ring. Until media starts, the control stream carries one-byte
//! [`CallSignal`]s instead of media control frames: the callee's `RINGING` or
//! `BUSY`, then its `ACCEPT` or `DECLINE`; the caller's `CONNECT` to the device
//! whose accept won, `ANSWERED_ELSEWHERE` to every other ringing device, or
//! `CANCEL`. After `CONNECT` both sides hand the stream to the media link.
//!
//! A [final](CallSignal::is_final) signal ends the ring: its reader closes the
//! connection, and its writer finishes its side and waits for that close.
//!
//! The first byte is the signal code. Codes 1 to 7 are known. Any other code
//! below `0x80` is ignored and the next signal follows; a code at or above
//! `0x80` carries a body: a postcard varint length and that many bytes, which
//! this build skips. A later signal therefore never makes a ring malformed.

use std::time::Duration;

use hub_core::limits::CALL_SIGNAL_BODY_BYTES;
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    time::timeout,
};

use crate::HubBiStream;

/// How long writing one signal may take.
pub const CALL_SIGNAL_WRITE_TIMEOUT: Duration = Duration::from_secs(2);

/// One signal of a ringing DM call (see the module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallSignal {
    /// Callee: this device rings.
    Ringing,
    /// Callee: this device is in a call already.
    Busy,
    /// Callee: the user accepted on this device.
    Accept,
    /// Callee: the user declined on this device.
    Decline,
    /// Caller: this device's accept won, media starts.
    Connect,
    /// Caller: the caller hung up, or the ring timed out.
    Cancel,
    /// Caller: another device of the callee accepted or declined.
    AnsweredElsewhere,
}

impl CallSignal {
    /// The signal's byte on the control stream.
    #[must_use]
    pub const fn code(self) -> u8 {
        match self {
            Self::Ringing => 1,
            Self::Busy => 2,
            Self::Accept => 3,
            Self::Decline => 4,
            Self::Connect => 5,
            Self::Cancel => 6,
            Self::AnsweredElsewhere => 7,
        }
    }

    #[must_use]
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Ringing),
            2 => Some(Self::Busy),
            3 => Some(Self::Accept),
            4 => Some(Self::Decline),
            5 => Some(Self::Connect),
            6 => Some(Self::Cancel),
            7 => Some(Self::AnsweredElsewhere),
            _ => None,
        }
    }

    /// Whether the signal ends the ring on its connection.
    #[must_use]
    pub const fn is_final(self) -> bool {
        matches!(
            self,
            Self::Busy | Self::Decline | Self::Cancel | Self::AnsweredElsewhere
        )
    }
}

/// Reads call signals from one control stream. It remembers a skipped body's
/// remaining bytes across calls, so it is cancel-safe inside `select!`: a read
/// dropped mid-skip resumes at the same byte in the next call.
#[derive(Debug, Default)]
pub struct CallSignalReader {
    state: ReadState,
}

#[derive(Debug, Default)]
enum ReadState {
    #[default]
    Code,
    Length {
        value: u32,
        shift: u8,
    },
    Body {
        remaining: usize,
    },
}

impl CallSignalReader {
    /// Reads the next signal. A code below `0x80` this build does not know is
    /// ignored; a code at or above `0x80` and its length-delimited body are
    /// skipped. The skip state survives a cancelled call.
    pub async fn read(&mut self, control: &mut HubBiStream) -> Result<CallSignal, CallSignalError> {
        self.read_from(control.recv_mut()).await
    }

    async fn read_from<R: AsyncRead + Unpin>(
        &mut self,
        control: &mut R,
    ) -> Result<CallSignal, CallSignalError> {
        loop {
            match self.state {
                ReadState::Code => {
                    let code = read_byte(control).await?;
                    if let Some(signal) = CallSignal::from_code(code) {
                        return Ok(signal);
                    }
                    if code >= 0x80 {
                        self.state = ReadState::Length { value: 0, shift: 0 };
                    }
                }
                ReadState::Length { value, shift } => {
                    let byte = read_byte(control).await?;
                    let value = value | (u32::from(byte & 0x7f) << shift);
                    if byte & 0x80 == 0 {
                        let remaining =
                            usize::try_from(value).map_err(|_| CallSignalError::BodyTooLarge)?;
                        if remaining > CALL_SIGNAL_BODY_BYTES {
                            return Err(CallSignalError::BodyTooLarge);
                        }
                        // A zero-length extension body carries nothing to skip: read the next
                        // signal instead of treating an empty read as the peer's close.
                        self.state = if remaining == 0 {
                            ReadState::Code
                        } else {
                            ReadState::Body { remaining }
                        };
                    } else {
                        let shift = shift + 7;
                        if shift >= 35 {
                            return Err(CallSignalError::MalformedBody);
                        }
                        self.state = ReadState::Length { value, shift };
                    }
                }
                ReadState::Body { remaining } => {
                    let mut buffer = [0_u8; 256];
                    let take = remaining.min(buffer.len());
                    match control.read(&mut buffer[..take]).await {
                        Ok(0) => return Err(CallSignalError::Finished),
                        Ok(read) => {
                            let remaining = remaining - read;
                            self.state = if remaining == 0 {
                                ReadState::Code
                            } else {
                                ReadState::Body { remaining }
                            };
                        }
                        Err(error) => return Err(CallSignalError::Read(error)),
                    }
                }
            }
        }
    }
}

/// Reads one byte; `read` is cancel-safe, so a dropped call consumes nothing.
async fn read_byte<R: AsyncRead + Unpin>(control: &mut R) -> Result<u8, CallSignalError> {
    let mut byte = [0_u8; 1];
    match control.read(&mut byte).await {
        Ok(1) => Ok(byte[0]),
        Ok(_) => Err(CallSignalError::Finished),
        Err(error) => Err(CallSignalError::Read(error)),
    }
}

/// Writes one signal within [`CALL_SIGNAL_WRITE_TIMEOUT`].
pub async fn write_call_signal(
    control: &mut HubBiStream,
    signal: CallSignal,
) -> Result<(), CallSignalError> {
    timeout(
        CALL_SIGNAL_WRITE_TIMEOUT,
        control.send_mut().write_all(&[signal.code()]),
    )
    .await
    .map_err(|_| CallSignalError::WriteTimeout)?
    .map_err(CallSignalError::Write)
}

#[derive(Debug, thiserror::Error)]
pub enum CallSignalError {
    #[error("call signal body length is malformed")]
    MalformedBody,
    #[error("call signal body exceeds the {CALL_SIGNAL_BODY_BYTES}-byte limit")]
    BodyTooLarge,
    #[error("the peer finished the call signal stream")]
    Finished,
    #[error("call signal read failed: {0}")]
    Read(std::io::Error),
    #[error("call signal write failed: {0}")]
    Write(iroh::endpoint::WriteError),
    #[error("call signal write timed out")]
    WriteTimeout,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        collections::VecDeque,
        pin::Pin,
        task::{Context, Poll},
    };
    use tokio::io::ReadBuf;

    const SIGNALS: [CallSignal; 7] = [
        CallSignal::Ringing,
        CallSignal::Busy,
        CallSignal::Accept,
        CallSignal::Decline,
        CallSignal::Connect,
        CallSignal::Cancel,
        CallSignal::AnsweredElsewhere,
    ];

    const GOLDEN: &str = include_str!("../../../../testdata/wire-v1/call-signal-vectors.txt");

    fn golden(name: &str) -> Vec<u8> {
        let line = GOLDEN
            .lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix('='))
            .expect("a golden row");
        line.split_whitespace()
            .map(|byte| u8::from_str_radix(byte, 16).unwrap())
            .collect()
    }

    /// ADR 0064: the ring's one-byte codes are constants of generation 1.
    #[test]
    fn the_call_signal_codes_are_pinned() {
        assert_eq!(
            SIGNALS.map(CallSignal::code),
            [1, 2, 3, 4, 5, 6, 7],
            "RINGING, BUSY, ACCEPT, DECLINE, CONNECT, CANCEL, ANSWERED_ELSEWHERE"
        );
    }

    #[test]
    fn every_call_signal_round_trips_its_code() {
        for (signal, name) in [
            (CallSignal::Ringing, "ringing"),
            (CallSignal::Busy, "busy"),
            (CallSignal::Accept, "accept"),
            (CallSignal::Decline, "decline"),
            (CallSignal::Connect, "connect"),
            (CallSignal::Cancel, "cancel"),
            (CallSignal::AnsweredElsewhere, "answered_elsewhere"),
        ] {
            assert_eq!(CallSignal::from_code(signal.code()), Some(signal));
            assert_eq!(signal.code(), golden(name)[0]);
        }
        let mut codes = SIGNALS.map(CallSignal::code);
        codes.sort_unstable();
        assert_eq!(codes, [1, 2, 3, 4, 5, 6, 7], "codes are distinct and dense");
    }

    #[test]
    fn unknown_call_signal_codes_are_ignored_not_refused() {
        for code in [0_u8, 8, 0x7f] {
            assert_eq!(CallSignal::from_code(code), None);
        }
        assert_eq!(golden("unknown-low"), [0x7f]);
        // A later signal carries a varint body after a code at or above 0x80;
        // the reader skips it and keeps the ring.
        assert_eq!(golden("extension-header"), [0x80]);
        assert_eq!(golden("extension-body"), [0x80, 3, 0xaa, 0xbb, 0xcc]);
        assert_eq!(CallSignal::from_code(0x80), None);
    }

    #[test]
    fn only_the_answers_that_end_a_ring_are_final() {
        let finals: Vec<CallSignal> = SIGNALS
            .into_iter()
            .filter(|signal| signal.is_final())
            .collect();
        assert_eq!(
            finals,
            [
                CallSignal::Busy,
                CallSignal::Decline,
                CallSignal::Cancel,
                CallSignal::AnsweredElsewhere,
            ]
        );
    }

    /// A scripted stream: each chunk is one read's worth of bytes, and a
    /// `None` parks the reader until the test resumes it.
    struct Scripted {
        reads: VecDeque<Option<Vec<u8>>>,
    }

    impl Scripted {
        fn new(reads: impl IntoIterator<Item = Option<Vec<u8>>>) -> Self {
            Self {
                reads: reads.into_iter().collect(),
            }
        }

        fn resume(&mut self, bytes: Vec<u8>) {
            if matches!(self.reads.front(), Some(None)) {
                self.reads.pop_front();
            }
            self.reads.push_back(Some(bytes));
        }
    }

    impl AsyncRead for Scripted {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _context: &mut Context<'_>,
            buffer: &mut ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            match self.reads.front_mut() {
                None => Poll::Ready(Ok(())),
                Some(None) => Poll::Pending,
                Some(Some(bytes)) => {
                    let take = bytes.len().min(buffer.remaining());
                    buffer.put_slice(&bytes[..take]);
                    bytes.drain(..take);
                    if bytes.is_empty() {
                        self.reads.pop_front();
                    }
                    Poll::Ready(Ok(()))
                }
            }
        }
    }

    #[tokio::test]
    async fn a_body_split_across_reads_survives_a_cancel_and_is_skipped_exactly() {
        let mut control = Scripted::new([Some(vec![0x80, 3, 0xaa]), None]);
        let mut reader = CallSignalReader::default();
        assert!(
            timeout(Duration::from_millis(20), reader.read_from(&mut control))
                .await
                .is_err(),
            "the reader must park mid-body"
        );
        control.resume(vec![0xbb, 0xcc, CallSignal::Connect.code()]);
        assert_eq!(
            reader.read_from(&mut control).await.unwrap(),
            CallSignal::Connect
        );
    }

    /// A known future signal with an empty body is a skipped extension, not the end of the
    /// ring: the next signal is read normally.
    #[tokio::test]
    async fn a_zero_length_extension_body_is_skipped() {
        let mut control = Scripted::new([Some(vec![0x80, 0, CallSignal::Connect.code()])]);
        let mut reader = CallSignalReader::default();
        assert_eq!(
            reader.read_from(&mut control).await.unwrap(),
            CallSignal::Connect
        );
    }

    #[tokio::test]
    async fn an_over_cap_body_is_refused() {
        // Code 0x80, then varint 1,025.
        let mut control = Scripted::new([Some(vec![0x80, 0x81, 0x08])]);
        let mut reader = CallSignalReader::default();
        assert!(matches!(
            reader.read_from(&mut control).await,
            Err(CallSignalError::BodyTooLarge)
        ));
    }
}
