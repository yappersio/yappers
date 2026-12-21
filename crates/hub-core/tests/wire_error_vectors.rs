use std::collections::BTreeSet;

use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body},
    device_sync::DeviceSyncBody,
    frame::{FrameError, decode_frame},
    room_scoped_session::RoomScopedFrame,
};

const ERROR_VECTORS: &str = include_str!("../../../testdata/wire/error-vectors.txt");

#[test]
fn checked_in_error_vectors_fail_closed() {
    let mut previous_name = None;
    let mut names = BTreeSet::new();
    let mut count = 0;

    for line in ERROR_VECTORS.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split('|');
        let name = fields.next().expect("vector name");
        let decoder = fields.next().expect("decoder name");
        let expected = fields.next().expect("expected error");
        let input = fields.next().expect("input specification");
        assert!(fields.next().is_none(), "extra field in {name}");
        assert!(names.insert(name), "duplicate vector {name}");
        if let Some(previous) = previous_name {
            assert!(
                previous < name,
                "vectors must be sorted: {previous} then {name}"
            );
        }
        previous_name = Some(name);

        let bytes = parse_input(input);
        let actual = match decoder {
            "frame" => classify_frame(decode_frame(&bytes).unwrap_err()),
            "device_sync" => {
                classify_body(decode_canonical_body::<DeviceSyncBody>(&bytes).unwrap_err())
            }
            "room_scoped_frame" => {
                classify_body(decode_canonical_body::<RoomScopedFrame>(&bytes).unwrap_err())
            }
            other => panic!("unknown decoder {other} in {name}"),
        };
        assert_eq!(actual, expected, "wrong error classification for {name}");
        count += 1;
    }

    // scripts/fuzz-smoke.sh and scripts/fuzz-smoke.ps1 expect the same number of seeds.
    assert_eq!(count, 17);
}

fn parse_input(input: &str) -> Vec<u8> {
    if let Some(hex) = input.strip_prefix("hex:") {
        assert_eq!(hex.len() % 2, 0, "hex input must contain full bytes");
        return (0..hex.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
            .collect();
    }

    if let Some(repeat) = input.strip_prefix("repeat:") {
        let (byte, length) = repeat.split_once(':').expect("repeat byte and length");
        let byte = u8::from_str_radix(byte, 16).expect("repeat byte is hex");
        let length = length.parse::<usize>().expect("repeat length is usize");
        return vec![byte; length];
    }

    panic!("unknown input specification");
}

fn classify_frame(error: FrameError) -> &'static str {
    match error {
        FrameError::HeaderTooShort { .. } => "HEADER_TOO_SHORT",
        FrameError::InvalidMagic => "INVALID_MAGIC",
        FrameError::UnsupportedVersion(_) => "UNSUPPORTED_VERSION",
        FrameError::UnknownMessageType(_) => "UNKNOWN_MESSAGE_TYPE",
        FrameError::ReservedMessageType(_) => "RESERVED_MESSAGE_TYPE",
        FrameError::TranscriptOnlyMessageType(_) => "TRANSCRIPT_ONLY_MESSAGE_TYPE",
        FrameError::UnsupportedFlags(_) => "UNSUPPORTED_FLAGS",
        FrameError::BodyTooLarge { .. } => "BODY_TOO_LARGE",
        FrameError::BodyLengthOverflow { .. } => "BODY_LENGTH_OVERFLOW",
        FrameError::BodyLengthMismatch { .. } => "BODY_LENGTH_MISMATCH",
    }
}

fn classify_body(error: CanonicalWireError) -> &'static str {
    match error {
        CanonicalWireError::BodyTooLarge { .. } => "BODY_TOO_LARGE",
        CanonicalWireError::Encode(_) => "ENCODE",
        CanonicalWireError::Decode(_) => "DECODE",
        CanonicalWireError::InvalidShape { .. } => "INVALID_SHAPE",
        CanonicalWireError::InconsistentEncodedLength { .. } => "INCONSISTENT_LENGTH",
        CanonicalWireError::TrailingBytes { .. } => "TRAILING_BYTES",
        CanonicalWireError::NonCanonical => "NON_CANONICAL",
        CanonicalWireError::ExtensionTooLarge { .. } => "EXTENSION_TOO_LARGE",
        CanonicalWireError::Unknown(_) => "UNKNOWN",
        CanonicalWireError::UnexpectedMessageType { .. } => "UNEXPECTED_MESSAGE_TYPE",
        CanonicalWireError::Frame(_) => "FRAME",
        CanonicalWireError::RegionNotTrailing { .. } => "REGION_NOT_TRAILING",
    }
}
