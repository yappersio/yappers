//! A zero-byte response is absence of a signal, never persistence evidence.
//! Partial headers and all other framing failures remain transport errors.
#![deny(warnings, missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::{FrameIoError, FriendPacketClientError};
use iroh::endpoint::ReadExactError;

/// Classifies only the first expected receipt frame's exact clean-EOF condition.
pub(super) fn receipt_frame_error(error: FrameIoError) -> FriendPacketClientError {
    match error {
        FrameIoError::ReadHeader(ReadExactError::FinishedEarly(0)) => {
            FriendPacketClientError::NoReceipt
        }
        error => FriendPacketClientError::Frame(error),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clean_eof_is_no_signal_and_partial_headers_are_not() {
        assert!(matches!(
            receipt_frame_error(FrameIoError::ReadHeader(ReadExactError::FinishedEarly(0))),
            FriendPacketClientError::NoReceipt
        ));
        for bytes in [1, 8, hub_core::frame::FRAME_HEADER_LEN - 1] {
            assert!(
                matches!(receipt_frame_error(FrameIoError::ReadHeader(ReadExactError::FinishedEarly(bytes))), FriendPacketClientError::Frame(FrameIoError::ReadHeader(ReadExactError::FinishedEarly(n))) if n == bytes)
            );
        }
        assert!(matches!(
            receipt_frame_error(FrameIoError::ReadTimeout),
            FriendPacketClientError::Frame(FrameIoError::ReadTimeout)
        ));
    }
}
