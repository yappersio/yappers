//! A bot's slash commands (docs/design/bot-accounts.md, "Commands"): the canonical command list a
//! profile names by reference, the reference in the profile and both cards, and the invocation a
//! command message carries. Byte vectors are assembled by hand from postcard's rules.

use hub_core::{
    bot_commands::*,
    bounded::{BoundedBytes, BoundedString, BoundedVec},
    channel_message_payload::{ChannelMessagePayload, ChannelMessagePayloadExt},
    codec::{decode_canonical_body, encode_canonical_body},
    domain::{OperationCausalParents, ProfileDisplayName, ProfileSet, ProfileSetExt},
    ids::{AccountId, CiphertextBlobHash},
    wire::WireVersion,
};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn name(value: &str) -> BotCommandName {
    BotCommandName::new(value).unwrap()
}

fn text(value: &str) -> BotCommandText {
    BoundedString::new(value.to_owned()).unwrap()
}

/// `/roll sides:<integer>`.
fn roll() -> BotCommandList {
    BotCommandList {
        version: WireVersion::new(),
        commands: BoundedVec::new(vec![BotCommand {
            name: name("roll"),
            description: text("Roll dice"),
            options: BoundedVec::new(vec![BotCommandOption {
                name: name("sides"),
                description: text("Sides"),
                kind: BotOptionKind::INTEGER,
                required: true,
                choices: BoundedVec::default(),
                ext: BotCommandOptionExt::default(),
            }])
            .unwrap(),
            ext: BotCommandExt::default(),
        }])
        .unwrap(),
        ext: BotCommandListExt::default(),
    }
}

/// The list's exact bytes: version, one command ("roll", "Roll dice"), one option ("sides",
/// "Sides", integer, required, no choices), then the option's, the command's and the list's empty
/// extension regions.
const ROLL: &[u8] = &[
    1, // version
    1, // one command
    4, b'r', b'o', b'l', b'l', //
    9, b'R', b'o', b'l', b'l', b' ', b'd', b'i', b'c', b'e', //
    1,    // one option
    5, b's', b'i', b'd', b'e', b's', //
    5, b'S', b'i', b'd', b'e', b's', //
    2,    // integer
    1,    // required
    0,    // no choices
    0,    // the option's empty region
    0,    // the command's empty region
];

#[test]
fn a_command_list_matches_its_hand_assembled_bytes() {
    let encoded = encode_canonical_body(&roll()).unwrap();
    assert_eq!(hex(&encoded), hex(ROLL));
    assert_eq!(
        decode_canonical_body::<BotCommandList>(ROLL).unwrap(),
        roll()
    );
    let (bytes, reference) = roll().reference().unwrap();
    assert_eq!(bytes, ROLL);
    assert_eq!(reference.hash.as_bytes(), blake3::hash(ROLL).as_bytes());
    assert_eq!(reference.bytes as usize, ROLL.len());
    assert!(reference.names(ROLL));
    assert!(!reference.names(&ROLL[1..]));
}

#[test]
fn a_command_list_refuses_what_a_client_could_not_run() {
    let refused = |mut list: BotCommandList, change: &dyn Fn(&mut BotCommandList)| {
        change(&mut list);
        encode_canonical_body(&list).is_err()
    };
    let commands =
        |list: &mut BotCommandList| -> Vec<BotCommand> { list.commands.as_slice().to_vec() };
    assert!(
        refused(roll(), &|list| {
            let mut all = commands(list);
            all.push(all[0].clone());
            list.commands = BoundedVec::new(all).unwrap();
        }),
        "a duplicate command"
    );
    assert!(
        refused(roll(), &|list| {
            let mut all = commands(list);
            let mut options = all[0].options.as_slice().to_vec();
            options.push(BotCommandOption {
                required: false,
                name: name("extra"),
                ..options[0].clone()
            });
            options.push(BotCommandOption {
                required: true,
                name: name("late"),
                ..options[0].clone()
            });
            all[0].options = BoundedVec::new(options).unwrap();
            list.commands = BoundedVec::new(all).unwrap();
        }),
        "a required option after an optional one"
    );
    assert!(
        refused(roll(), &|list| {
            let mut all = commands(list);
            all[0].description = text("   ");
            list.commands = BoundedVec::new(all).unwrap();
        }),
        "an empty description"
    );
    assert!(
        refused(roll(), &|list| {
            let mut all = commands(list);
            let mut options = all[0].options.as_slice().to_vec();
            options[0].choices = BoundedVec::new(vec![BotOptionChoice {
                name: text("Six"),
                value: BoundedString::new("six".to_owned()).unwrap(),
            }])
            .unwrap();
            all[0].options = BoundedVec::new(options).unwrap();
            list.commands = BoundedVec::new(all).unwrap();
        }),
        "an integer choice that is no integer"
    );
    assert!(
        refused(roll(), &|list| {
            let mut all = commands(list);
            let mut options = all[0].options.as_slice().to_vec();
            options[0].kind = BotOptionKind::BOOLEAN;
            options[0].choices = BoundedVec::new(vec![BotOptionChoice {
                name: text("Yes"),
                value: BoundedString::new("1".to_owned()).unwrap(),
            }])
            .unwrap();
            all[0].options = BoundedVec::new(options).unwrap();
            list.commands = BoundedVec::new(all).unwrap();
        }),
        "choices on a boolean"
    );
    assert!(BotCommandName::new("Roll").is_none());
    assert!(BotCommandName::new("").is_none());
    assert!(BotCommandName::new(&"a".repeat(33)).is_none());
    assert!(BotCommandName::new("dice_roll-2").is_some());
}

#[test]
fn an_option_kind_this_build_does_not_know_keeps_the_list() {
    let mut list = roll();
    let mut all = list.commands.as_slice().to_vec();
    let mut options = all[0].options.as_slice().to_vec();
    options[0].kind = BotOptionKind(40);
    all[0].options = BoundedVec::new(options).unwrap();
    list.commands = BoundedVec::new(all).unwrap();
    let encoded = encode_canonical_body(&list).unwrap();
    let decoded = decode_canonical_body::<BotCommandList>(&encoded).unwrap();
    assert!(
        !decoded.commands.as_slice()[0].options.as_slice()[0]
            .kind
            .is_known()
    );
}

#[test]
fn the_profile_names_its_command_list_as_even_field_6() {
    let (_, reference) = roll().reference().unwrap();
    let profile = ProfileSet {
        version: WireVersion::new(),
        revision: 1,
        profile_parents: OperationCausalParents::new(Vec::new()).unwrap(),
        display_name: ProfileDisplayName::new("Ada".to_owned()).unwrap(),
        about: None,
        status: None,
        banner: None,
        ext: ProfileSetExt {
            commands: Some(reference),
            ..ProfileSetExt::default()
        },
    };
    // The region: its length, then one entry: field 6 and its 33-byte value (the 32-byte hash,
    // then ROLL's length as a one-byte varint).
    let mut entry = vec![6, 33];
    entry.extend_from_slice(reference.hash.as_bytes());
    entry.push(u8::try_from(ROLL.len()).unwrap());
    let mut exact = vec![
        1,
        1,
        0,
        3,
        b'A',
        b'd',
        b'a',
        0,
        0,
        0,
        u8::try_from(entry.len()).unwrap(),
    ];
    exact.extend_from_slice(&entry);
    assert_eq!(hex(&encode_canonical_body(&profile).unwrap()), hex(&exact));
    assert_eq!(
        decode_canonical_body::<ProfileSet>(&exact).unwrap(),
        profile
    );

    let mut zero = profile.clone();
    zero.ext.commands = Some(BotCommandsRef {
        hash: CiphertextBlobHash::from_bytes([0; 32]),
        bytes: 9,
    });
    assert!(encode_canonical_body(&zero).is_err());
}

fn invocation() -> BotInvocation {
    BotInvocation {
        bot: AccountId::from_bytes([7; 32]),
        name: name("roll"),
        options: BoundedVec::new(vec![BotInvocationOption {
            name: name("sides"),
            value: BotOptionValue::new(&TypedBotOptionValue::Integer(20)).unwrap(),
        }])
        .unwrap(),
    }
}

fn payload(invocation: Option<BotInvocation>, text: Option<&str>) -> ChannelMessagePayload {
    ChannelMessagePayload {
        version: WireVersion::new(),
        text: text.map(|text| BoundedString::new(text.to_owned()).unwrap()),
        attachments: BoundedVec::default(),
        ext: ChannelMessagePayloadExt {
            bot_command: invocation,
            ..ChannelMessagePayloadExt::default()
        },
    }
}

#[test]
fn an_invocation_rides_even_field_26_and_an_older_build_reads_its_text() {
    let invocation = invocation();
    // bot (32 bytes of 7), "roll", one option: "sides", integer kind 2, the value "20".
    let mut value = vec![7; 32];
    value.extend_from_slice(&[
        4, b'r', b'o', b'l', b'l', 1, 5, b's', b'i', b'd', b'e', b's', 2, 2, b'2', b'0',
    ]);
    assert_eq!(
        hex(&postcard::to_allocvec(&invocation).unwrap()),
        hex(&value)
    );
    assert_eq!(invocation.fallback_text(|_| None), "/roll sides:20");

    let message = payload(Some(invocation.clone()), Some("/roll sides:20"));
    let encoded = encode_canonical_body(&message).unwrap();
    let without = encode_canonical_body(&payload(None, Some("/roll sides:20"))).unwrap();
    // The message with the invocation is the message without it plus one region entry: field 26
    // and the invocation's bytes.
    let mut entry = vec![26, u8::try_from(value.len()).unwrap()];
    entry.extend_from_slice(&value);
    let region = |entries: &[u8]| {
        let mut out = vec![u8::try_from(entries.len()).unwrap()];
        out.extend_from_slice(entries);
        out
    };
    assert_eq!(
        hex(&encoded),
        hex(&[without.as_slice(), &region(&entry)].concat())
    );
    let decoded = decode_canonical_body::<ChannelMessagePayload>(&encoded).unwrap();
    assert_eq!(decoded.ext.bot_command, Some(invocation.clone()));

    // An older build: the same entry under a field it does not know (even 40) is skipped, and
    // the text stays.
    let mut older = vec![40, u8::try_from(value.len()).unwrap()];
    older.extend_from_slice(&value);
    let older = [without.as_slice(), &region(&older)].concat();
    let decoded = decode_canonical_body::<ChannelMessagePayload>(&older).unwrap();
    assert_eq!(decoded.ext.bot_command, None);
    assert_eq!(decoded.text.unwrap().as_str(), "/roll sides:20");

    // A command message always carries its text fallback.
    assert!(encode_canonical_body(&payload(Some(invocation), None)).is_err());
}

#[test]
fn an_invocation_value_is_its_kind_s_canonical_form() {
    let typed = [
        TypedBotOptionValue::String("hello there".into()),
        TypedBotOptionValue::Integer(-3),
        TypedBotOptionValue::Number(2.5),
        TypedBotOptionValue::Boolean(true),
        TypedBotOptionValue::User(AccountId::from_bytes([1; 32])),
    ];
    for value in &typed {
        assert_eq!(
            BotOptionValue::new(value).unwrap().typed().as_ref(),
            Some(value)
        );
    }
    assert!(BotOptionValue::new(&TypedBotOptionValue::Number(f64::NAN)).is_none());
    assert!(BotOptionValue::new(&TypedBotOptionValue::String(String::new())).is_none());
    let padded = BotOptionValue {
        kind: BotOptionKind::INTEGER,
        raw: BoundedBytes::new(b"020".to_vec()).unwrap(),
    };
    assert!(padded.typed().is_none());
    let mut invocation = invocation();
    let mut options = invocation.options.as_slice().to_vec();
    options.push(options[0].clone());
    invocation.options = BoundedVec::new(options).unwrap();
    assert_eq!(
        invocation.validate_shape(),
        Err(BotInvocationShapeError::DuplicateOption)
    );

    let quoted = BotInvocation {
        options: BoundedVec::new(vec![BotInvocationOption {
            name: name("text"),
            value: BotOptionValue::new(&TypedBotOptionValue::String("two words".into())).unwrap(),
        }])
        .unwrap(),
        ..self::invocation()
    };
    assert_eq!(quoted.fallback_text(|_| None), "/roll text:\"two words\"");
}
