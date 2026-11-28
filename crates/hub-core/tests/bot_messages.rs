//! Rich bot messages and bot interactions (docs/design/bot-accounts.md, "Embeds and components",
//! "Interactions", "Yapp host calls"): embeds at even payload field 28, components at 30, the
//! signed interaction (scoped frame 76), its reply (frame 77) and the canonical host values a
//! Yapp call carries. Byte vectors are assembled by hand from postcard's rules.

use hub_core::{
    bot_host_value::*,
    bot_interaction::*,
    bot_messages::*,
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    channel_message_payload::{
        ChannelMessagePayload, ChannelMessagePayloadError, ChannelMessagePayloadExt,
    },
    codec::{OpaqueExtensions, decode_canonical_body, encode_canonical_body},
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId},
    room_scoped_session::{RoomScopedFrame, RoomScopedFrameKind},
    wire::{Ed25519Signature, WireVersion},
};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn text<const N: usize>(value: &str) -> BoundedString<N> {
    BoundedString::new(value.to_owned()).unwrap()
}

/// An embed titled "Hi" in accent 3 with one inline field a: b and timestamp 1.
fn embed() -> BotEmbed {
    BotEmbed {
        title: Some(text("Hi")),
        description: None,
        url: None,
        color: Some(BotEmbedColor {
            kind: BotEmbedColor::ACCENT,
            value: 3,
        }),
        fields: BoundedVec::new(vec![BotEmbedField {
            name: text("a"),
            value: text("b"),
            inline: true,
        }])
        .unwrap(),
        footer: None,
        thumbnail: None,
        timestamp_ms: Some(1),
        ext: BotEmbedExt::default(),
    }
}

const EMBEDS: &[u8] = &[
    1, // one embed
    1, 2, b'H', b'i', // title
    0,    // no description
    0,    // no url
    1, 1, 3, // accent 3
    1, 1, b'a', 1, b'b', 1, // one field, inline
    0, // no footer
    0, // no thumbnail
    1, 1, // timestamp 1
    0, // the embed's empty region
];

fn button(label: &str, id: &str) -> BotButton {
    BotButton {
        style: BotButtonStyle::PRIMARY,
        label: text(label),
        custom_id: Some(text(id)),
        url: None,
        disabled: false,
        ext: BotButtonExt::default(),
    }
}

fn row(buttons: Vec<BotButton>) -> BotComponentRow {
    BotComponentRow {
        buttons: BoundedVec::new(buttons).unwrap(),
        select: None,
        ext: BotComponentRowExt::default(),
    }
}

const COMPONENTS: &[u8] = &[
    1, // one row
    1, // one button
    1, // primary
    2, b'G', b'o', // label
    1, 2, b'g', b'o', // custom id
    0,    // no url
    0,    // enabled
    0,    // the button's empty region
    0,    // no select
    0,    // the row's empty region
];

fn payload(embeds: Option<BotEmbeds>, components: Option<BotComponents>) -> ChannelMessagePayload {
    ChannelMessagePayload {
        version: WireVersion::new(),
        text: Some(text("hello")),
        attachments: BoundedVec::default(),
        ext: ChannelMessagePayloadExt {
            embeds,
            components,
            ..ChannelMessagePayloadExt::default()
        },
    }
}

fn region(entries: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut length = entries.len();
    loop {
        let byte = u8::try_from(length & 0x7f).unwrap();
        length >>= 7;
        if length == 0 {
            out.push(byte);
            break;
        }
        out.push(byte | 0x80);
    }
    out.extend_from_slice(entries);
    out
}

#[test]
fn embeds_and_components_ride_fields_28_and_30_and_match_their_bytes() {
    let embeds = BoundedVec::new(vec![embed()]).unwrap();
    let components = BoundedVec::new(vec![row(vec![button("Go", "go")])]).unwrap();
    assert_eq!(hex(&postcard::to_allocvec(&embeds).unwrap()), hex(EMBEDS));
    assert_eq!(
        hex(&postcard::to_allocvec(&components).unwrap()),
        hex(COMPONENTS)
    );

    let message = payload(Some(embeds.clone()), Some(components.clone()));
    let encoded = encode_canonical_body(&message).unwrap();
    let without = encode_canonical_body(&payload(None, None)).unwrap();
    let mut entries = vec![28, u8::try_from(EMBEDS.len()).unwrap()];
    entries.extend_from_slice(EMBEDS);
    entries.extend_from_slice(&[30, u8::try_from(COMPONENTS.len()).unwrap()]);
    entries.extend_from_slice(COMPONENTS);
    assert_eq!(
        hex(&encoded),
        hex(&[without.as_slice(), &region(&entries)].concat())
    );
    let decoded = decode_canonical_body::<ChannelMessagePayload>(&encoded).unwrap();
    assert_eq!(decoded.ext.embeds, Some(embeds));
    assert_eq!(decoded.ext.components, Some(components));

    // An older build that knows neither field skips both and shows the text.
    let mut older = vec![40, u8::try_from(EMBEDS.len()).unwrap()];
    older.extend_from_slice(EMBEDS);
    let older = [without.as_slice(), &region(&older)].concat();
    let decoded = decode_canonical_body::<ChannelMessagePayload>(&older).unwrap();
    assert_eq!(decoded.text.unwrap().as_str(), "hello");
}

fn refused(message: &ChannelMessagePayload) -> Option<BotMessageShapeError> {
    match message.validate_shape() {
        Err(ChannelMessagePayloadError::InvalidBotMessage(error)) => Some(error),
        Err(other) => panic!("unexpected {other:?}"),
        Ok(()) => {
            assert!(encode_canonical_body(message).is_ok());
            None
        }
    }
}

fn with_embed(change: impl FnOnce(&mut BotEmbed)) -> ChannelMessagePayload {
    let mut embed = embed();
    change(&mut embed);
    payload(Some(BoundedVec::new(vec![embed]).unwrap()), None)
}

#[test]
fn every_embed_bound_and_hostile_shape_is_refused() {
    use BotMessageShapeError::*;
    assert_eq!(refused(&with_embed(|_| {})), None);
    assert_eq!(
        refused(&with_embed(|embed| {
            embed.title = None;
            embed.fields = BoundedVec::default();
        })),
        Some(EmptyEmbed)
    );
    assert_eq!(
        refused(&with_embed(|embed| embed.title = Some(text("a\u{1b}[31m")))),
        Some(InvalidText)
    );
    assert_eq!(
        refused(&with_embed(|embed| embed.title = Some(text("   ")))),
        Some(InvalidText)
    );
    assert_eq!(
        refused(&with_embed(
            |embed| embed.description = Some(text("line\nnext\tok"))
        )),
        None
    );
    assert_eq!(
        refused(&with_embed(|embed| embed.footer = Some(text("two\nlines")))),
        Some(InvalidText)
    );
    for url in [
        "javascript:alert(1)",
        "file:///etc/passwd",
        "https://",
        "https:///path",
        "https://a b",
        "data:text/html,x",
        "HTTPS://upper.example",
    ] {
        assert_eq!(
            refused(&with_embed(|embed| embed.url = Some(text(url)))),
            Some(InvalidLink),
            "{url}"
        );
    }
    assert_eq!(
        refused(&with_embed(
            |embed| embed.url = Some(text("https://example.com/x?y"))
        )),
        None
    );
    for color in [
        BotEmbedColor { kind: 1, value: 8 },
        BotEmbedColor {
            kind: 2,
            value: 0x0100_0000,
        },
        BotEmbedColor { kind: 0, value: 0 },
        BotEmbedColor { kind: 3, value: 1 },
    ] {
        assert_eq!(
            refused(&with_embed(|embed| embed.color = Some(color))),
            Some(InvalidColor)
        );
    }
    // A thumbnail names one of the message's own attachments, never a remote image.
    assert_eq!(
        refused(&with_embed(|embed| embed.thumbnail = Some(0))),
        Some(InvalidThumbnail)
    );
    // Over the type bounds: the carrier refuses to hold them at all.
    assert!(BoundedString::<BOT_EMBED_TITLE_BYTES>::new("x".repeat(257)).is_err());
    assert!(BoundedString::<BOT_EMBED_DESCRIPTION_BYTES>::new("x".repeat(2_049)).is_err());
    assert!(BoundedString::<BOT_EMBED_FIELD_NAME_BYTES>::new("x".repeat(65)).is_err());
    assert!(BoundedString::<BOT_EMBED_FIELD_VALUE_BYTES>::new("x".repeat(513)).is_err());
    assert!(BoundedString::<BOT_EMBED_FOOTER_BYTES>::new("x".repeat(129)).is_err());
    assert!(
        BoundedVec::<BotEmbedField, BOT_EMBED_FIELDS>::new(vec![
            embed().fields.as_slice()[0]
                .clone();
            11
        ])
        .is_err()
    );
    assert!(BoundedVec::<BotEmbed, BOT_EMBEDS>::new(vec![embed(); 4]).is_err());
    // Three full embeds are larger than the embeds' byte bound.
    let full = BotEmbed {
        description: Some(text(&"d".repeat(BOT_EMBED_DESCRIPTION_BYTES))),
        ..embed()
    };
    let message = payload(Some(BoundedVec::new(vec![full; 3]).unwrap()), None);
    assert_eq!(refused(&message), Some(TooLarge));
}

#[test]
fn every_component_bound_and_hostile_shape_is_refused() {
    use BotMessageShapeError::*;
    let with = |rows: Vec<BotComponentRow>| payload(None, Some(BoundedVec::new(rows).unwrap()));
    assert_eq!(refused(&with(vec![row(vec![button("Go", "go")])])), None);
    // A row holds buttons or one select, never neither or both.
    assert_eq!(refused(&with(vec![row(Vec::new())])), Some(InvalidRow));
    let select = BotSelect {
        custom_id: text("pick"),
        placeholder: Some(text("Pick one")),
        options: BoundedVec::new(vec![
            BotSelectOption {
                label: text("A"),
                value: text("a"),
                description: None,
            },
            BotSelectOption {
                label: text("B"),
                value: text("b"),
                description: Some(text("bee")),
            },
        ])
        .unwrap(),
        min: 1,
        max: 1,
        disabled: false,
        ext: BotSelectExt::default(),
    };
    let select_row = |select: BotSelect| BotComponentRow {
        buttons: BoundedVec::default(),
        select: Some(select),
        ext: BotComponentRowExt::default(),
    };
    assert_eq!(refused(&with(vec![select_row(select.clone())])), None);
    let mut both = select_row(select.clone());
    both.buttons = BoundedVec::new(vec![button("Go", "go")]).unwrap();
    assert_eq!(refused(&with(vec![both])), Some(InvalidRow));
    // Select bounds: max over the options, min over max, no options, duplicate values.
    for change in [
        (|select: &mut BotSelect| select.max = 3) as fn(&mut BotSelect),
        |select| {
            select.min = 2;
            select.max = 1;
        },
        |select| select.max = 0,
        |select| select.options = BoundedVec::default(),
        |select| {
            let mut options = select.options.as_slice().to_vec();
            options[1].value = text("a");
            select.options = BoundedVec::new(options).unwrap();
        },
        |select| select.custom_id = text(" "),
    ] {
        let mut changed = select.clone();
        change(&mut changed);
        assert_eq!(
            refused(&with(vec![select_row(changed)])),
            Some(InvalidSelect)
        );
    }
    // Buttons: a link button carries a safe url and no custom id; others the reverse.
    let mut link = button("Docs", "x");
    link.style = BotButtonStyle::LINK;
    assert_eq!(
        refused(&with(vec![row(vec![link.clone()])])),
        Some(InvalidButton)
    );
    link.custom_id = None;
    link.url = Some(text("https://example.com"));
    assert_eq!(refused(&with(vec![row(vec![link.clone()])])), None);
    link.url = Some(text("javascript:x"));
    assert_eq!(refused(&with(vec![row(vec![link])])), Some(InvalidButton));
    let mut no_id = button("Go", "go");
    no_id.custom_id = None;
    assert_eq!(refused(&with(vec![row(vec![no_id])])), Some(InvalidButton));
    let mut bad_style = button("Go", "go");
    bad_style.style = BotButtonStyle(6);
    assert_eq!(
        refused(&with(vec![row(vec![bad_style])])),
        Some(InvalidButton)
    );
    // Custom ids are unique across the message's rows.
    assert_eq!(
        refused(&with(vec![
            row(vec![button("A", "same")]),
            row(vec![button("B", "same")])
        ])),
        Some(DuplicateCustomId)
    );
    assert!(BoundedVec::<BotButton, BOT_ROW_BUTTONS>::new(vec![button("A", "a"); 6]).is_err());
    assert!(BoundedVec::<BotComponentRow, BOT_COMPONENT_ROWS>::new(vec![row(vec![]); 4]).is_err());
    assert!(BoundedString::<BOT_CUSTOM_ID_BYTES>::new("x".repeat(65)).is_err());
    assert!(BoundedString::<BOT_BUTTON_LABEL_BYTES>::new("x".repeat(41)).is_err());
    assert!(
        BoundedVec::<BotSelectOption, BOT_SELECT_OPTIONS>::new(vec![
            select.options.as_slice()[0]
                .clone();
            26
        ])
        .is_err()
    );

    // Only enabled, non-link components are interactive.
    let mut disabled = button("Off", "off");
    disabled.disabled = true;
    let components: BotComponents =
        BoundedVec::new(vec![row(vec![button("Go", "go"), disabled])]).unwrap();
    assert!(matches!(
        interactive_component(&components, "go"),
        Some(InteractiveComponent::Button(_))
    ));
    assert!(interactive_component(&components, "off").is_none());
    assert!(interactive_component(&components, "missing").is_none());
}

#[test]
fn a_full_message_body_with_embeds_and_components_fits_one_channel_object() {
    let full_payload = encode_canonical_body(&payload(
        Some(BoundedVec::new(vec![embed()]).unwrap()),
        Some(BoundedVec::new(vec![row(vec![button("Go", "go")])]).unwrap()),
    ))
    .unwrap();
    assert!(full_payload.len() <= hub_core::limits::CHANNEL_OBJECT_PLAINTEXT_BYTES);
    const _: () = assert!(
        BOT_EMBEDS_BYTES + BOT_COMPONENTS_BYTES < hub_core::limits::CHANNEL_MESSAGE_EXTENSION_BYTES
    );
}

#[test]
fn an_embed_time_past_what_a_reader_can_show_is_refused_on_encode_and_decode() {
    let at = |timestamp_ms: u64| {
        payload(
            Some(
                BoundedVec::new(vec![BotEmbed {
                    timestamp_ms: Some(timestamp_ms),
                    ..embed()
                }])
                .unwrap(),
            ),
            None,
        )
    };
    assert!(encode_canonical_body(&at(BOT_EMBED_LATEST_TIMESTAMP_MS)).is_ok());
    for late in [BOT_EMBED_LATEST_TIMESTAMP_MS + 1, u64::MAX] {
        assert_eq!(
            at(late).validate_shape(),
            Err(ChannelMessagePayloadError::InvalidBotMessage(
                BotMessageShapeError::InvalidTimestamp
            ))
        );
        assert!(encode_canonical_body(&at(late)).is_err());
        // The same bytes a hostile bot writes by hand: field 28 with the late time.
        let without = encode_canonical_body(&payload(None, None)).unwrap();
        let embeds = postcard::to_allocvec(at(late).ext.embeds.as_ref().unwrap()).unwrap();
        let mut entry = vec![28, u8::try_from(embeds.len()).unwrap()];
        entry.extend_from_slice(&embeds);
        let bytes = [without.as_slice(), &region(&entry)].concat();
        assert!(decode_canonical_body::<ChannelMessagePayload>(&bytes).is_err());
    }
}

// ---- host values ----

#[test]
fn a_host_value_matches_its_hand_assembled_bytes() {
    let value = HostValue::Map(vec![
        ("a".to_owned(), HostValue::Integer(1)),
        (
            "b".to_owned(),
            HostValue::List(vec![
                HostValue::Bool(true),
                HostValue::Null,
                HostValue::String("x".to_owned()),
                HostValue::Integer(-2),
                HostValue::Float(1.5),
            ]),
        ),
    ]);
    let mut bytes = vec![
        7, 2, // a map of two
        1, b'a', 3, 2, // "a": 1 (zigzag 2)
        1, b'b', 6, 5, // "b": a list of five
        2, 0, 5, 1, b'x', 3, 3, // true, null, "x", -2 (zigzag 3)
        4, // 1.5
    ];
    bytes.extend_from_slice(&1.5_f64.to_le_bytes());
    assert_eq!(hex(&value.encode(YAPP_PARAMS_BYTES).unwrap()), hex(&bytes));
    assert_eq!(HostValue::decode(&bytes, YAPP_PARAMS_BYTES).unwrap(), value);
}

fn nested_lists(depth: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    for _ in 0..depth {
        bytes.extend_from_slice(&[6, 1]);
    }
    bytes.push(0);
    bytes
}

#[test]
fn every_host_value_bound_and_hostile_input_is_refused() {
    use HostValueError::*;
    let decode = |bytes: &[u8]| HostValue::decode(bytes, YAPP_PARAMS_BYTES);
    // The size is checked before anything is read.
    assert_eq!(
        HostValue::decode(&vec![0; YAPP_PARAMS_BYTES + 1], YAPP_PARAMS_BYTES),
        Err(TooLarge)
    );
    // Depth 8 holds; depth 9 is refused before it recurses further.
    assert!(decode(&nested_lists(8)).is_ok());
    assert_eq!(decode(&nested_lists(9)), Err(TooDeep));
    assert_eq!(decode(&nested_lists(4_000)), Err(TooDeep));
    // 64 keys hold; 65 do not, across nested maps too.
    let keys = |count: usize| {
        let mut bytes = vec![7, u8::try_from(count).unwrap()];
        for index in 0..count {
            let index = u8::try_from(index).unwrap();
            bytes.extend_from_slice(&[2, b'A' + index / 26, b'a' + index % 26]);
            bytes.push(0);
        }
        bytes
    };
    assert!(decode(&keys(64)).is_ok());
    assert_eq!(decode(&keys(65)), Err(TooManyKeys));
    let nested = [vec![7, 1, 1, b'x'], keys(64)].concat();
    assert_eq!(decode(&nested), Err(TooManyKeys));
    // Keys are unique and ascending.
    assert_eq!(decode(&[7, 2, 1, b'a', 0, 1, b'a', 0]), Err(KeyOrder));
    assert_eq!(decode(&[7, 2, 1, b'b', 0, 1, b'a', 0]), Err(KeyOrder));
    // Prototype keys are refused.
    for key in ["__proto__", "constructor", "prototype"] {
        let mut bytes = vec![7, 1, u8::try_from(key.len()).unwrap()];
        bytes.extend_from_slice(key.as_bytes());
        bytes.push(0);
        assert_eq!(decode(&bytes), Err(ForbiddenKey), "{key}");
    }
    // No NaN, no infinity.
    for float in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let bytes = [&[4][..], &float.to_le_bytes()].concat();
        assert_eq!(decode(&bytes), Err(NotFinite));
        assert_eq!(
            HostValue::Float(float).encode(YAPP_PARAMS_BYTES),
            Err(NotFinite)
        );
    }
    // Strings are UTF-8.
    assert_eq!(decode(&[5, 2, 0xc3, 0x28]), Err(Malformed));
    // A hostile count allocates nothing and is refused.
    assert_eq!(decode(&[6, 0xff, 0xff, 0xff, 0xff, 0x0f]), Err(Malformed));
    assert_eq!(decode(&[5, 0xff, 0xff, 0xff, 0xff, 0x0f]), Err(Malformed));
    // Trailing bytes, unknown tags, non-canonical and overlong varints, truncation.
    assert_eq!(decode(&[0, 0]), Err(Malformed));
    assert_eq!(decode(&[8]), Err(Malformed));
    assert_eq!(decode(&[3, 0x80, 0x00]), Err(Malformed));
    assert_eq!(
        decode(&[
            3, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x02
        ]),
        Err(Malformed)
    );
    assert_eq!(decode(&[4, 0, 0]), Err(Malformed));
    assert_eq!(decode(&[]), Err(Malformed));
    // A hostile count reserves at most the initial capacity at any level.
    assert_eq!(initial_capacity(8_000), HOST_VALUE_INITIAL_CAPACITY);
    assert_eq!(initial_capacity(3), 3);
    // The extremes of an integer round-trip.
    for integer in [i64::MIN, i64::MAX, 0, -1] {
        let bytes = HostValue::Integer(integer)
            .encode(YAPP_PARAMS_BYTES)
            .unwrap();
        assert_eq!(decode(&bytes).unwrap(), HostValue::Integer(integer));
    }
    // The writer refuses what the reader refuses.
    let unsorted = HostValue::Map(vec![
        ("b".to_owned(), HostValue::Null),
        ("a".to_owned(), HostValue::Null),
    ]);
    assert_eq!(unsorted.encode(YAPP_PARAMS_BYTES), Err(KeyOrder));
    assert_eq!(HostValue::String("x".repeat(100)).encode(16), Err(TooLarge));
}

// ---- interactions ----

fn component_interaction() -> BotInteractionUnsigned {
    BotInteractionUnsigned {
        version: WireVersion::new(),
        room_id: RoomId::from_bytes([1; 32]),
        channel_id: RoomChannelId::from_bytes([2; 32]),
        bot_account_id: AccountId::from_bytes([3; 32]),
        sender_account_id: AccountId::from_bytes([4; 32]),
        sender_device_id: DeviceId::from_bytes([5; 32]),
        sender_device_generation: 1,
        call_id: [6; 16],
        sent_at_ms: 1_000,
        target: BotInteractionTarget::Component {
            message: RoomOperationId::from_bytes([7; 32]),
            custom_id: text("go"),
            values: BoundedVec::default(),
        },
        ext: OpaqueExtensions::default(),
    }
}

fn head() -> Vec<u8> {
    let mut bytes = vec![1]; // version
    for fill in 1..=5 {
        bytes.extend_from_slice(&[fill; 32]); // room, channel, bot, sender, device
    }
    bytes.push(1); // generation
    bytes.extend_from_slice(&[6; 16]); // call id
    bytes.extend_from_slice(&[0xe8, 0x07]); // 1000 ms
    bytes
}

#[test]
fn an_interaction_and_its_frame_match_their_hand_assembled_bytes() {
    let mut component = head();
    component.push(0); // a component
    component.extend_from_slice(&[7; 32]);
    component.extend_from_slice(&[2, b'g', b'o', 0]); // "go", no values
    assert_eq!(
        hex(&encode_canonical_body(&component_interaction()).unwrap()),
        hex(&component)
    );

    let mut call = component_interaction();
    call.target = BotInteractionTarget::YappCall {
        message: RoomOperationId::from_bytes([7; 32]),
        instance: [8; 16],
        method: text("score.get"),
        params: BoundedBytes::new(vec![0]).unwrap(),
    };
    let mut call_bytes = head();
    call_bytes.push(1); // a Yapp call
    call_bytes.extend_from_slice(&[7; 32]);
    call_bytes.extend_from_slice(&[8; 16]);
    call_bytes.push(9);
    call_bytes.extend_from_slice(b"score.get");
    call_bytes.extend_from_slice(&[1, 0]); // params: null
    assert_eq!(
        hex(&encode_canonical_body(&call).unwrap()),
        hex(&call_bytes)
    );

    let signed = BotInteraction {
        version: WireVersion::new(),
        unsigned: call,
        device_signature: Ed25519Signature::from_bytes([9; 64]),
    };
    // Nested in the signed body, the unsigned body's empty region is one zero byte.
    let signed_bytes = [&[1][..], &call_bytes, &[0], &[9; 64]].concat();
    assert_eq!(
        hex(&encode_canonical_body(&signed).unwrap()),
        hex(&signed_bytes)
    );
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::BotInteraction(signed.clone()),
    };
    let frame_bytes = encode_canonical_body(&frame).unwrap();
    assert_eq!(
        hex(&frame_bytes),
        hex(&[&[1, 76][..], &signed_bytes].concat())
    );
    assert_eq!(
        decode_canonical_body::<RoomScopedFrame>(&frame_bytes).unwrap(),
        frame
    );
}

#[test]
fn every_interaction_bound_and_hostile_shape_is_refused() {
    let refused = |change: fn(&mut BotInteractionUnsigned)| {
        let mut body = component_interaction();
        change(&mut body);
        encode_canonical_body(&body).is_err()
    };
    assert!(!refused(|_| {}));
    assert!(refused(|body| body.call_id = [0; 16]));
    assert!(refused(|body| body.sent_at_ms = 0));
    assert!(refused(|body| body.sender_device_generation = 0));
    assert!(refused(|body| body.bot_account_id = body.sender_account_id));
    assert!(refused(|body| body.room_id = RoomId::from_bytes([0; 32])));
    assert!(refused(|body| {
        body.target = BotInteractionTarget::Component {
            message: RoomOperationId::from_bytes([0; 32]),
            custom_id: text("go"),
            values: BoundedVec::default(),
        }
    }));
    assert!(refused(|body| {
        body.target = BotInteractionTarget::Component {
            message: RoomOperationId::from_bytes([7; 32]),
            custom_id: text("go"),
            values: BoundedVec::new(vec![text("a"), text("a")]).unwrap(),
        }
    }));
    for method in ["", "Score", "a b", "x/y", "ü", &"m".repeat(33)] {
        assert!(!valid_yapp_method(method), "{method}");
    }
    assert!(valid_yapp_method("score.get_v2-x"));
    let mut call = component_interaction();
    call.target = BotInteractionTarget::YappCall {
        message: RoomOperationId::from_bytes([7; 32]),
        instance: [8; 16],
        method: text("Bad"),
        params: BoundedBytes::new(vec![0]).unwrap(),
    };
    assert!(encode_canonical_body(&call).is_err());
    call.target = BotInteractionTarget::YappCall {
        message: RoomOperationId::from_bytes([7; 32]),
        instance: [0; 16],
        method: text("ok"),
        params: BoundedBytes::new(vec![0]).unwrap(),
    };
    assert!(encode_canonical_body(&call).is_err());
    assert!(BoundedBytes::<YAPP_PARAMS_BYTES>::new(vec![0; YAPP_PARAMS_BYTES + 1]).is_err());
    assert!(BoundedString::<YAPP_METHOD_BYTES>::new("m".repeat(33)).is_err());
    // An unsigned interaction is refused.
    let unsigned = BotInteraction {
        version: WireVersion::new(),
        unsigned: component_interaction(),
        device_signature: Ed25519Signature::from_bytes([0; 64]),
    };
    assert!(encode_canonical_body(&unsigned).is_err());
    // The largest interaction fits its bound and its signature transcript.
    let mut largest = component_interaction();
    largest.target = BotInteractionTarget::YappCall {
        message: RoomOperationId::from_bytes([7; 32]),
        instance: [8; 16],
        method: text(&"m".repeat(YAPP_METHOD_BYTES)),
        params: BoundedBytes::new(vec![0; YAPP_PARAMS_BYTES]).unwrap(),
    };
    let bytes = encode_canonical_body(&largest).unwrap();
    assert!(bytes.len() <= BOT_INTERACTION_UNSIGNED_BYTES);
    assert!(
        hub_core::domains::signature_preimage(
            hub_core::domains::SignatureDomain::BotInteraction,
            &bytes
        )
        .is_ok()
    );
}

fn reply(body: BotReplyBody) -> BotInteractionReply {
    BotInteractionReply {
        version: WireVersion::new(),
        call_id: [6; 16],
        body,
        ext: OpaqueExtensions::default(),
    }
}

#[test]
fn replies_match_their_hand_assembled_bytes() {
    let prefix = [&[1][..], &[6; 16]].concat();
    let cases: Vec<(BotReplyBody, Vec<u8>)> = vec![
        (BotReplyBody::Ack, vec![0]),
        (
            BotReplyBody::Ephemeral(BotEphemeral {
                text: Some(text("only you")),
                embeds: BoundedVec::default(),
                ext: BotEphemeralExt::default(),
            }),
            [&[1, 1, 8][..], b"only you", &[0, 0]].concat(),
        ),
        (
            BotReplyBody::YappResult(BoundedBytes::new(vec![3, 84]).unwrap()),
            vec![2, 2, 3, 84],
        ),
        (
            BotReplyBody::Error(BotReplyError::HOST_UNAVAILABLE),
            vec![3, 5],
        ),
    ];
    for (body, tail) in cases {
        let reply = reply(body);
        let bytes = encode_canonical_body(&reply).unwrap();
        assert_eq!(hex(&bytes), hex(&[prefix.as_slice(), &tail].concat()));
        assert_eq!(
            decode_canonical_body::<BotInteractionReply>(&bytes).unwrap(),
            reply
        );
        let frame = encode_canonical_body(&RoomScopedFrame {
            version: WireVersion::new(),
            kind: RoomScopedFrameKind::BotInteractionReply(reply),
        })
        .unwrap();
        assert_eq!(hex(&frame[..2]), hex(&[1, 77]));
    }
}

#[test]
fn the_error_set_is_closed_and_replies_are_bounded() {
    let names: Vec<&str> = BotReplyError::ALL.iter().map(|code| code.name()).collect();
    assert_eq!(
        names,
        [
            "unknown_method",
            "invalid_params",
            "forbidden",
            "rate_limited",
            "host_unavailable",
            "timeout",
            "internal"
        ]
    );
    assert_eq!(BotReplyError::from_code(0), None);
    assert_eq!(BotReplyError::from_code(8), None);
    // A code outside the set does not decode.
    let bytes = [&[1][..], &[6; 16], &[3, 8]].concat();
    assert!(decode_canonical_body::<BotInteractionReply>(&bytes).is_err());
    // An empty or hostile ephemeral is refused.
    for ephemeral in [
        BotEphemeral {
            text: None,
            embeds: BoundedVec::default(),
            ext: BotEphemeralExt::default(),
        },
        BotEphemeral {
            text: Some(text("\u{7}")),
            embeds: BoundedVec::default(),
            ext: BotEphemeralExt::default(),
        },
        BotEphemeral {
            text: None,
            embeds: BoundedVec::new(vec![BotEmbed {
                thumbnail: Some(0),
                ..embed()
            }])
            .unwrap(),
            ext: BotEphemeralExt::default(),
        },
    ] {
        assert!(encode_canonical_body(&reply(BotReplyBody::Ephemeral(ephemeral))).is_err());
    }
    assert!(encode_canonical_body(&reply(BotReplyBody::Ack)).is_ok());
    let mut zero = reply(BotReplyBody::Ack);
    zero.call_id = [0; 16];
    assert!(encode_canonical_body(&zero).is_err());
    // The largest result fits.
    let largest = reply(BotReplyBody::YappResult(
        BoundedBytes::new(vec![0; YAPP_RESULT_BYTES]).unwrap(),
    ));
    assert!(encode_canonical_body(&largest).unwrap().len() <= BOT_INTERACTION_REPLY_BYTES);
    assert!(BoundedBytes::<YAPP_RESULT_BYTES>::new(vec![0; YAPP_RESULT_BYTES + 1]).is_err());
}
