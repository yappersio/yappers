use super::*;

const GOLDEN: &str = include_str!("../../../../testdata/wire-protocol/link-text-vectors.txt");

fn golden(name: &str) -> String {
    let hex = GOLDEN
        .lines()
        .find_map(|line| line.split_once('=').filter(|(found, _)| *found == name))
        .expect("the golden vector")
        .1;
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
        .collect::<Vec<_>>();
    String::from_utf8(bytes).unwrap()
}

/// One link kind: its golden links, and what parsing says, as the re-encoded text or the error's
/// name. Both error types name the same faults the same way.
struct Kind {
    golden: &'static str,
    prefix: &'static str,
    context: &'static str,
    visible_chars: usize,
    /// Where the endpoint hint starts.
    head: usize,
    parse: fn(&str) -> Result<String, String>,
}

const INVITE: Kind = Kind {
    golden: "INVITE_LINK_TEXT",
    prefix: SCOPED_INVITE_LINK_PREFIX,
    context: INVITE_CHECKSUM_CONTEXT,
    visible_chars: SCOPED_INVITE_LINK_VISIBLE_CHARS,
    head: 1 + RoomId::BYTE_LEN,
    parse: |text| {
        InviteLinkParts::parse(text)
            .map(|parts| parts.encode().unwrap())
            .map_err(|error| format!("{error:?}"))
    },
};
const JOIN: Kind = Kind {
    golden: "JOIN_LINK_TEXT",
    prefix: SCOPED_JOIN_LINK_PREFIX,
    context: JOIN_CHECKSUM_CONTEXT,
    visible_chars: SCOPED_JOIN_LINK_VISIBLE_CHARS,
    head: 1 + RoomId::BYTE_LEN + RoomOperationId::BYTE_LEN + JOIN_LINK_SEED_BYTES,
    parse: |text| {
        JoinLinkParts::parse(text)
            .map(|parts| parts.encode().unwrap())
            .map_err(|error| format!("{error:?}"))
    },
};

/// A golden link's bytes, split where the layout splits them.
struct Split {
    head: Vec<u8>,
    hint: Vec<u8>,
    /// What follows the endpoint hint, the display hint (none) and the extension (empty).
    tail: Vec<u8>,
}

impl Kind {
    fn binary(&self) -> Vec<u8> {
        let text = golden(self.golden);
        let body = text.strip_prefix(self.prefix).unwrap();
        BASE64URL_NOPAD.decode(body.as_bytes()).unwrap()
    }

    fn text(&self, binary: &[u8]) -> String {
        format!("{}{}", self.prefix, BASE64URL_NOPAD.encode(binary))
    }

    fn split(&self) -> Split {
        let binary = self.binary();
        let fields = strip_checksum(self.context, &binary).unwrap();
        let (head, rest) = fields.split_at(self.head);
        let (hint, rest) = LinkEndpointHint::decode(rest).unwrap();
        assert_eq!(rest[..2], [0, 0], "no display hint, an empty extension");
        Split {
            head: head.to_vec(),
            hint: hint.encode().unwrap(),
            tail: rest[2..].to_vec(),
        }
    }

    /// Parses the link whose fields are `parts` one after another, behind a checksum that
    /// matches them, so a case can only fail on the fields.
    fn parse_fields(&self, parts: &[&[u8]]) -> Result<String, String> {
        let mut binary = parts.concat();
        let sum = checksum(self.context, &binary);
        binary.extend_from_slice(&sum);
        (self.parse)(&self.text(&binary))
    }
}

fn fault(name: &str) -> Result<String, String> {
    Err(name.to_owned())
}

/// Hint bytes laid out exactly like [`LinkEndpointHint::encode`]'s, but from unchecked parts, so
/// a test can write what `encode` never would.
fn raw_hint(direct: &[&str], relays: &[&str]) -> Vec<u8> {
    postcard::to_allocvec(&(IrohEndpointId::from_bytes([0x76; 32]), direct, relays)).unwrap()
}

#[test]
fn golden_links_parse_to_their_parts_and_encode_back_unchanged() {
    for (suffix, name) in [("", None), ("_WITH_DISPLAY_HINT", Some("Yappers"))] {
        let text = golden(&format!("INVITE_LINK_TEXT{suffix}"));
        let parts = InviteLinkParts::parse(&text).unwrap();
        assert_eq!(parts.room_id, RoomId::from_bytes([0x11; 32]));
        assert_eq!(
            parts.display_hint.as_ref().map(LinkDisplayHint::space_name),
            name
        );
        assert_eq!(parts.encode().unwrap(), text);

        let text = golden(&format!("JOIN_LINK_TEXT{suffix}"));
        let parts = JoinLinkParts::parse(&text).unwrap();
        assert_eq!(parts.room_id, RoomId::from_bytes([0x11; 32]));
        assert_eq!(
            parts.link_operation_id,
            RoomOperationId::from_bytes([0x33; 32])
        );
        assert_eq!(*parts.link_key_seed, [0x44; 32]);
        assert_eq!(
            parts.display_hint.as_ref().map(LinkDisplayHint::space_name),
            name
        );
        assert_eq!(parts.encode().unwrap(), text);
    }
}

#[test]
fn malformed_and_tampered_texts_are_refused() {
    for kind in [INVITE, JOIN] {
        let parse = kind.parse;
        let valid = golden(kind.golden);
        assert_eq!(parse(&valid), Ok(valid.clone()));
        for (text, expected) in [
            (valid.replacen("yap", "hub", 1), "InvalidPrefix"),
            (valid.replacen("1:", "2:", 1), "InvalidPrefix"),
            (format!("{}\u{015f}", kind.prefix), "NonAscii"),
            ("a".repeat(kind.visible_chars + 1), "InputTooLong"),
            (format!("{valid}="), "InvalidEncoding"),
            (kind.prefix.to_owned(), "InvalidEncoding"),
        ] {
            assert_eq!(parse(&text), fault(expected), "{}", kind.prefix);
        }

        let mut binary = kind.binary();
        for index in [kind.head - 1, kind.head, binary.len() - CHECKSUM_BYTES - 1] {
            binary[index] ^= 1;
            assert_eq!(parse(&kind.text(&binary)), fault("ChecksumMismatch"));
            binary[index] ^= 1;
        }
        // Another version is refused before the checksum is even consulted.
        binary[0] += 1;
        assert_eq!(parse(&kind.text(&binary)), fault("UnsupportedVersion"));
    }

    // Truncated below the fixed fields: nothing left to hold a hint. Another version is refused
    // by its version even then.
    let mut short = JOIN.binary();
    short.truncate(JOIN_FIXED_BYTES - 1);
    assert_eq!((JOIN.parse)(&JOIN.text(&short)), fault("InvalidEncoding"));
    short[0] += 1;
    assert_eq!(
        (JOIN.parse)(&JOIN.text(&short)),
        fault("UnsupportedVersion")
    );
}

#[test]
fn the_extension_keeps_even_fields_and_refuses_critical_oversized_and_truncated_ones() {
    let mut oversized = vec![0x83, 0x04];
    oversized.extend(std::iter::repeat_n(0, 515));
    for kind in [INVITE, JOIN] {
        let Split { head, hint, tail } = kind.split();
        // Field 2, three bytes: an unknown even field is ignored and kept.
        let kept = kind.parse_fields(&[&head, &hint, &[0], &[5, 2, 3, 7, 8, 9], &tail]);
        assert!(kept.unwrap().len() > golden(kind.golden).len());

        for (extension, expected) in [
            (&[3, 5, 1, 0][..], "UnknownCriticalExtension { field: 5 }"),
            (&oversized, "ExtensionTooLarge"),
            (&[0xFF, 0xFF, 0xFF, 0xFF, 0x0F], "InvalidEncoding"),
        ] {
            assert_eq!(
                kind.parse_fields(&[&head, &hint, &[0], extension, &tail]),
                fault(expected),
                "{}",
                kind.prefix
            );
        }
    }
    let Split { head, hint, .. } = JOIN.split();
    assert_eq!(
        JOIN.parse_fields(&[&head, &hint, &[0], &[5, 2, 3, 1]]),
        fault("InvalidEncoding"),
        "a truncated extension"
    );
    assert_eq!(
        JOIN.parse_fields(&[&head, &hint, &[0, 0], &[0]]),
        fault("InvalidEncoding"),
        "a byte after the hints"
    );
}

/// ADR 0055 plan slice S17b: the hint is checked like the rest of the link.
#[test]
fn a_malformed_or_oversized_hint_refuses_the_link() {
    let too_many = (0..=ENDPOINT_DIRECT_ADDRESSES)
        .map(|offset| format!("127.0.0.1:{}", 9_000 + offset))
        .collect::<Vec<_>>();
    let too_many = too_many.iter().map(String::as_str).collect::<Vec<_>>();
    let too_long = "1".repeat(DIRECT_ADDRESS_STRING_BYTES + 1);
    for kind in [INVITE, JOIN] {
        let Split { head, hint, tail } = kind.split();
        assert_eq!(
            kind.parse_fields(&[&head, &hint, &[0], &[0], &tail]),
            Ok(golden(kind.golden)),
            "the documented layout is exactly what the encoder writes"
        );
        for bad in [
            raw_hint(&[], &[]),
            raw_hint(&["127.0.0.1:9002", "127.0.0.1:9001"], &[]),
            raw_hint(&too_many, &[]),
            raw_hint(&[too_long.as_str()], &[]),
            raw_hint(&["not an address"], &[]),
            raw_hint(&[], &["not a url"]),
        ] {
            assert_eq!(
                kind.parse_fields(&[&head, &bad, &[0], &[0], &tail]),
                fault("InvalidEndpointHint"),
                "{bad:?}"
            );
        }
        assert_eq!(
            kind.parse_fields(&[&head, &hint, &[1], &[0]]),
            fault("InvalidDisplayHint"),
            "the old presence byte is no longer a hint"
        );
    }
}

#[test]
fn an_invite_link_for_another_room_than_its_operations_is_refused() {
    let Split {
        mut head,
        hint,
        tail,
    } = INVITE.split();
    head[1] ^= 1;
    assert_eq!(
        INVITE.parse_fields(&[&head, &hint, &[0], &[0], &tail]),
        fault("RoomIdMismatch")
    );
}

#[test]
fn a_join_link_without_its_operation_is_refused() {
    let Split { mut head, hint, .. } = JOIN.split();
    head[33..65].fill(0);
    assert_eq!(
        JOIN.parse_fields(&[&head, &hint, &[0], &[0]]),
        fault("InvalidEncoding")
    );
}

#[test]
fn text_over_its_limit_is_not_returned() {
    let binary = || Zeroizing::new(vec![0; 3]);
    let text = visible_text("p:", "context", binary(), 12).unwrap();
    assert_eq!(text.len(), 12);
    assert_eq!(visible_text("p:", "context", binary(), 11), None);
    // Mirrored by hand as the desktop frontend's `SCOPED_JOIN_LINK_MAX_CHARS`: a change here
    // must change it too.
    assert_eq!(SCOPED_JOIN_LINK_VISIBLE_CHARS, 6_971);
}

#[test]
fn an_encoded_hint_round_trips_and_leaves_what_follows_it() {
    let hint = raw_hint(&["127.0.0.1:9001"], &["https://relay.example/"]);
    let bytes = [&hint[..], b"rest"].concat();
    let (decoded, rest) = LinkEndpointHint::decode(&bytes).unwrap();
    assert_eq!(decoded.encode().unwrap(), hint);
    assert_eq!(decoded.direct_addresses().len(), 1);
    assert_eq!(decoded.relay_urls().len(), 1);
    assert_eq!(rest, b"rest");
}

#[test]
fn max_encoded_bytes_is_the_encoding_at_every_bound() {
    let direct = BoundedString::new("a".repeat(DIRECT_ADDRESS_STRING_BYTES)).unwrap();
    let directs = DirectAddresses::new(vec![direct; ENDPOINT_DIRECT_ADDRESSES]).unwrap();
    let relay = BoundedString::new("a".repeat(RELAY_URL_BYTES)).unwrap();
    let relays = RelayUrls::new(vec![relay; RELAY_URLS]).unwrap();
    let encoded =
        encode_endpoint_hint(IrohEndpointId::from_bytes([0x75; 32]), &directs, &relays).unwrap();
    assert_eq!(encoded.len(), LinkEndpointHint::MAX_ENCODED_BYTES);
    assert_eq!(LinkEndpointHint::MAX_ENCODED_BYTES, 4_154);
}

#[test]
fn a_hint_encode_could_not_have_produced_does_not_decode() {
    for (bytes, expected) in [
        (raw_hint(&[], &[]), ScopedEndpointHintError::NoAddress),
        (
            raw_hint(&["127.0.0.1:9002", "127.0.0.1:9001"], &[]),
            ScopedEndpointHintError::Malformed,
        ),
        (
            raw_hint(&["127.0.0.1:9001", "127.0.0.1:9001"], &[]),
            ScopedEndpointHintError::Malformed,
        ),
        (
            raw_hint(&["not an address"], &[]),
            ScopedEndpointHintError::Undialable,
        ),
        (
            raw_hint(&[], &["not a url"]),
            ScopedEndpointHintError::Undialable,
        ),
    ] {
        assert_eq!(LinkEndpointHint::decode(&bytes), Err(expected), "{bytes:?}");
    }

    let valid = raw_hint(&["127.0.0.1:9001"], &[]);
    assert_eq!(
        LinkEndpointHint::decode(&valid[..valid.len() - 1]),
        Err(ScopedEndpointHintError::Malformed),
        "a truncated hint"
    );
    // The direct-address count (1, right after the 32-byte id) as a two-byte varint postcard
    // still reads as 1: only the re-encoding check catches it.
    let overlong = [&valid[..32], &[0x81, 0x00], &valid[33..]].concat();
    assert_eq!(
        LinkEndpointHint::decode(&overlong),
        Err(ScopedEndpointHintError::Malformed),
        "a non-minimal count prefix"
    );
}

#[test]
fn malformed_display_hints_do_not_decode() {
    let room_id = RoomId::from_bytes([1; 32]);
    let unnamed = RoomName::new(String::new()).unwrap();
    assert!(
        LinkDisplayHint::signed_with(room_id, unnamed, Default::default(), |_| [0; 64]).is_none()
    );
    let signature = [7_u8; HINT_SIGNATURE_BYTES];
    let with = |presence: u8, name: &[u8], extension: &[u8], signature: &[u8]| {
        let mut bytes = vec![presence, u8::try_from(name.len()).unwrap()];
        bytes.extend_from_slice(name);
        bytes.extend_from_slice(extension);
        bytes.extend_from_slice(signature);
        bytes
    };
    for bytes in [
        Vec::new(),
        vec![1],
        vec![2],
        with(2, b"Space", &[0], &signature),
        with(1, b"", &[0], &signature),
        with(1, &[0xFF, 0xFE], &[0], &signature),
        with(1, &[b'n'; ROOM_NAME_BYTES + 1], &[0], &signature),
        with(1, b"Space", &[2, 6], &signature),
        with(1, b"Space", &[0], &signature[..HINT_SIGNATURE_BYTES - 1]),
    ] {
        assert_eq!(
            LinkDisplayHint::decode_optional(&bytes),
            Err(LinkDisplayHintError::Malformed),
            "{bytes:?}"
        );
    }
    assert_eq!(
        LinkDisplayHint::decode_optional(&with(1, b"Space", &[3, 5, 1, 0], &signature)),
        Err(LinkDisplayHintError::UnknownCritical(5))
    );
}
