#![no_main]
mod bounded;
use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    frame::decode_frame,
    mailbox::{dispatch::validate_payload, ops::{FrameKind, MailboxFrame, OPERATION_COUNT}},
};

// Exercise the real registry dispatch, including bare request/reply payloads and framed input.
libfuzzer_sys::fuzz_target!(|data: &[u8]| bounded::input(data, |bytes| {
    bounded::body::<MailboxFrame>(bytes);
    for payload in [Some(bytes), decode_frame(bytes).ok().map(|frame| frame.body)]
        .into_iter().flatten()
    {
        if let Ok(frame) = decode_canonical_body::<MailboxFrame>(payload) {
            assert_eq!(encode_canonical_body(&frame).unwrap(), payload);
            let _ = validate_payload(frame.kind, frame.payload.as_slice());
        }
        for code in 1..=OPERATION_COUNT as u16 {
            let _ = validate_payload(FrameKind::from_code(code).unwrap(), payload);
            let _ = validate_payload(FrameKind::from_code(code | 0x80).unwrap(), payload);
        }
        let _ = validate_payload(FrameKind::ERROR, payload);
    }
}));
