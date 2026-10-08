use hub_core::{
    codec::{CanonicalBody, decode_canonical_body, encode_canonical_body},
    frame::decode_frame,
};
/// Covers existing V1 body ceilings without accepting unbounded fuzzer input.
pub const MAX_INPUT: usize = 32 * 1024 * 1024;
pub fn body<T: CanonicalBody>(data: &[u8]) {
    if data.len() > MAX_INPUT {
        return;
    }
    if let Ok(value) = decode_canonical_body::<T>(data) {
        assert_eq!(
            encode_canonical_body(&value).expect("accepted canonical body re-encodes"),
            data
        );
    }
    if let Ok(frame) = decode_frame(data) {
        if let Ok(value) = decode_canonical_body::<T>(frame.body()) {
            assert_eq!(
                encode_canonical_body(&value).expect("accepted framed body re-encodes"),
                frame.body()
            );
        }
    }
}
pub fn input(data: &[u8], mut run: impl FnMut(&[u8])) {
    if data.len() > MAX_INPUT {
        return;
    }
    run(data);
    if let Some(hex) = data.strip_prefix(b"hex:") {
        let hex = hex.strip_suffix(b"\n").unwrap_or(hex);
        if hex.len() % 2 != 0 {
            return;
        }
        let mut bytes = Vec::with_capacity(hex.len() / 2);
        for pair in hex.chunks_exact(2) {
            let digit = |byte: u8| match byte {
                b'0'..=b'9' => Some(byte - b'0'),
                b'a'..=b'f' => Some(byte - b'a' + 10),
                b'A'..=b'F' => Some(byte - b'A' + 10),
                _ => None,
            };
            let (Some(a), Some(b)) = (digit(pair[0]), digit(pair[1])) else {
                return;
            };
            bytes.push((a << 4) | b);
        }
        run(&bytes);
    }
}
