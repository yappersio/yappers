use hub_core::{
    codec::{decode_canonical_body, encode_canonical_body},
    direct_message::*,
    ids::DeliveryId,
    wire::WireVersion,
};

fn vector(name: &str) -> Vec<u8> {
    let hex = include_str!("../../../testdata/wire-v1/direct-message-reply-vectors.txt")
        .lines()
        .find_map(|line| {
            line.strip_prefix(name)
                .and_then(|rest| rest.strip_prefix('='))
        })
        .unwrap();
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

fn reply(target: u8, text: &str) -> DirectMessageReply {
    DirectMessageReply {
        version: WireVersion::new(),
        reply_to: DeliveryId::from_bytes([target; 16]),
        text: DirectMessageText::new(text.to_owned()).unwrap(),
    }
}

#[test]
fn reply_vectors_round_trip_and_maximum_hits_the_exact_bound() {
    let maximum = reply(6, &"d".repeat(DIRECT_MESSAGE_TEXT_BYTES));
    for (name, value) in [
        ("value", reply(5, "on my way")),
        ("maximum", maximum.clone()),
    ] {
        let encoded = encode_canonical_body(&value).unwrap();
        assert_eq!(encoded, vector(&format!("reply.{name}")));
        assert_eq!(
            decode_canonical_body::<DirectMessageReply>(&encoded).unwrap(),
            value
        );
    }
    assert_eq!(
        encode_canonical_body(&maximum).unwrap().len(),
        DIRECT_MESSAGE_REPLY_BYTES
    );
}

#[test]
fn reply_rejects_a_zero_target_and_an_empty_or_over_long_text() {
    assert!(encode_canonical_body(&reply(0, "hello")).is_err());
    let mut empty = reply(5, "hello");
    empty.text = DirectMessageText::new(String::new()).unwrap();
    assert!(encode_canonical_body(&empty).is_err());
    assert!(DirectMessageText::new("d".repeat(DIRECT_MESSAGE_TEXT_BYTES + 1)).is_err());
}

#[test]
fn reply_rejects_unknown_version_and_noncanonical_or_truncated_encodings() {
    let raw = vector("reply.value");
    let mut bad = raw.clone();
    bad[0] = 2;
    assert!(decode_canonical_body::<DirectMessageReply>(&bad).is_err());

    let mut bad = raw.clone();
    bad.push(0);
    assert!(decode_canonical_body::<DirectMessageReply>(&bad).is_err());

    let mut bad = raw.clone();
    bad[1..17].fill(0);
    assert!(decode_canonical_body::<DirectMessageReply>(&bad).is_err());

    for end in 0..raw.len() {
        assert!(decode_canonical_body::<DirectMessageReply>(&raw[..end]).is_err());
    }
}
