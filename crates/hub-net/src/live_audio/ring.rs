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

use tokio::time::timeout;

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

/// Reads the next signal. A code below `0x80` this build does not know is
/// ignored; a code at or above `0x80` and its length-delimited body are
/// skipped. It is not cancel-safe across an ignored frame: a read dropped
/// after its first byte can leave the rest of that frame unread.
pub async fn read_call_signal(control: &mut HubBiStream) -> Result<CallSignal, CallSignalError> {
    loop {
        let mut byte = [0_u8; 1];
        match control.recv_mut().read(&mut byte).await {
            Ok(Some(1)) => {
                if let Some(signal) = CallSignal::from_code(byte[0]) {
                    return Ok(signal);
                }
                if byte[0] < 0x80 {
                    continue;
                }
                let body_len = read_varint_u32(control).await?;
                skip_body(control, body_len).await?;
            }
            Ok(_) => return Err(CallSignalError::Finished),
            Err(error) => return Err(CallSignalError::Read(error)),
        }
    }
}

/// Reads a postcard varint `u32`.
async fn read_varint_u32(control: &mut HubBiStream) -> Result<u32, CallSignalError> {
    let mut value = 0_u32;
    for shift in (0..35).step_by(7) {
        let mut byte = [0_u8; 1];
        match control.recv_mut().read(&mut byte).await {
            Ok(Some(1)) => {}
            Ok(_) => return Err(CallSignalError::Finished),
            Err(error) => return Err(CallSignalError::Read(error)),
        }
        value |= u32::from(byte[0] & 0x7f) << shift;
        if byte[0] & 0x80 == 0 {
            return Ok(value);
        }
    }
    Err(CallSignalError::MalformedBody)
}

/// Skips exactly `len` bytes of a signal body.
async fn skip_body(control: &mut HubBiStream, len: u32) -> Result<(), CallSignalError> {
    let mut remaining = usize::try_from(len).unwrap_or(usize::MAX);
    let mut buffer = [0_u8; 4096];
    while remaining > 0 {
        let take = remaining.min(buffer.len());
        match control.recv_mut().read(&mut buffer[..take]).await {
            Ok(Some(read)) if read > 0 => remaining -= read,
            Ok(_) => return Err(CallSignalError::Finished),
            Err(error) => return Err(CallSignalError::Read(error)),
        }
    }
    Ok(())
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
    #[error("the peer finished the call signal stream")]
    Finished,
    #[error("call signal read failed: {0}")]
    Read(iroh::endpoint::ReadError),
    #[error("call signal write failed: {0}")]
    Write(iroh::endpoint::WriteError),
    #[error("call signal write timed out")]
    WriteTimeout,
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
