//! Soundboard wire: the play body, its two carriers, the Space pack records
//! and the `SoundHave` notice.

use hub_core::{
    audio_media::MediaControlMessage,
    codec::{CanonicalWireError, UnknownPart, decode_canonical_body, encode_canonical_body},
    ids::{
        AccountId, AudioSessionId, ContentId, DeviceId, RoomChannelId, RoomId, RoomOperationId,
        RoomScopeId,
    },
    limits::{SOUNDBOARD_PLAY_BYTES, SPACE_PERSONAL_SOUNDS_SET_ACTION_BYTES},
    room_scoped_control::{
        RoomSoundClipRef, RoomSoundEmoji, RoomSoundFormat, RoomSoundName,
        RoomSpaceSoundAddedAction, RoomSpaceSoundRemovedAction, RoomSpaceSoundUpdatedAction,
        SpacePersonalSoundsSet,
    },
    room_scoped_session::{
        RoomScopedFrame, RoomScopedFrameKind, RoomScopedSoundHaveEntry, RoomScopedSoundHaves,
    },
    soundboard::{
        SoundPackRef, SoundRef, SoundboardPlay, SoundboardPlayUnsigned, SoundboardRunId,
        SoundboardScope,
    },
    voice_link::{VoiceLinkFrame, VoiceLinkFrameKind},
    wire::{Ed25519Signature, WireVersion},
};

fn play_unsigned() -> SoundboardPlayUnsigned {
    SoundboardPlayUnsigned {
        version: WireVersion::new(),
        scope: SoundboardScope::space(
            RoomId::from_bytes([1; 32]),
            RoomChannelId::from_bytes([2; 32]),
        ),
        sender_account_id: AccountId::from_bytes([3; 32]),
        sender_device_id: DeviceId::from_bytes([4; 32]),
        sender_device_generation: 1,
        run_id: SoundboardRunId::from_bytes([5; 16]),
        sequence: 1,
        created_at_ms: 1_790_000_000_000,
        pack: SoundPackRef::space(RoomId::from_bytes([1; 32])),
        sound: SoundRef::space(RoomOperationId::from_bytes([6; 32])),
        ext: Default::default(),
    }
}

fn play() -> SoundboardPlay {
    SoundboardPlay {
        version: WireVersion::new(),
        unsigned: play_unsigned(),
        device_signature: Ed25519Signature::from_bytes([7; 64]),
    }
}

#[test]
fn a_play_round_trips_and_stays_within_its_bounds() {
    let signed = play();
    let bytes = encode_canonical_body(&signed).unwrap();
    assert_eq!(
        decode_canonical_body::<SoundboardPlay>(&bytes).unwrap(),
        signed
    );
    assert!(bytes.len() <= SOUNDBOARD_PLAY_BYTES);

    let direct = SoundboardPlayUnsigned {
        scope: SoundboardScope::direct(AudioSessionId::from_bytes([8; 16])),
        pack: SoundPackRef::DEFAULT,
        sound: SoundRef::default_pack(2),
        ..play_unsigned()
    };
    let bytes = encode_canonical_body(&direct).unwrap();
    assert_eq!(
        decode_canonical_body::<SoundboardPlayUnsigned>(&bytes).unwrap(),
        direct
    );
}

#[test]
fn a_play_refuses_zero_selectors_and_mismatched_pack_refs() {
    for unsigned in [
        SoundboardPlayUnsigned {
            sequence: 0,
            ..play_unsigned()
        },
        SoundboardPlayUnsigned {
            created_at_ms: 0,
            ..play_unsigned()
        },
        SoundboardPlayUnsigned {
            sender_device_generation: 0,
            ..play_unsigned()
        },
        SoundboardPlayUnsigned {
            run_id: SoundboardRunId::from_bytes([0; 16]),
            ..play_unsigned()
        },
        SoundboardPlayUnsigned {
            pack: SoundPackRef::DEFAULT,
            ..play_unsigned()
        },
        SoundboardPlayUnsigned {
            sound: SoundRef::default_pack(1),
            ..play_unsigned()
        },
    ] {
        assert!(encode_canonical_body(&unsigned).is_err(), "{unsigned:?}");
    }
    assert!(
        encode_canonical_body(&SoundboardPlay {
            device_signature: Ed25519Signature::from_bytes([0; 64]),
            ..play()
        })
        .is_err()
    );
}

#[test]
fn a_play_keeps_unknown_even_extension_fields_and_refuses_critical_ones() {
    let unsigned = play_unsigned();
    let empty = encode_canonical_body(&unsigned).unwrap();
    // Field 2 is the personal sound's reference now; field 4 is the next unknown even one.
    let mut even = empty.clone();
    even.extend([3, 4, 1, 0xaa]);
    let decoded = decode_canonical_body::<SoundboardPlayUnsigned>(&even).unwrap();
    assert_eq!(
        decoded.ext.unknown.iter().collect::<Vec<_>>(),
        vec![(4, [0xaa].as_slice())]
    );
    assert_eq!(encode_canonical_body(&decoded).unwrap(), even);

    let mut critical = empty;
    critical.extend([3, 3, 1, 0xaa]);
    assert!(matches!(
        decode_canonical_body::<SoundboardPlayUnsigned>(&critical),
        Err(CanonicalWireError::Unknown(UnknownPart::CriticalField(3)))
    ));
}

#[test]
fn a_play_is_tag_twelve_on_a_voice_link_and_tag_four_on_a_direct_call() {
    let frame = hub_core::voice_link::VoiceLinkFrame {
        version: WireVersion::new(),
        kind: hub_core::voice_link::VoiceLinkFrameKind::Soundboard(play()),
    };
    let bytes = encode_canonical_body(&frame).unwrap();
    assert_eq!(
        decode_canonical_body::<hub_core::voice_link::VoiceLinkFrame>(&bytes).unwrap(),
        frame
    );
    assert_eq!(bytes[1], 12);

    let control = MediaControlMessage::Soundboard(play());
    let bytes = encode_canonical_body(&control).unwrap();
    assert_eq!(
        decode_canonical_body::<MediaControlMessage>(&bytes).unwrap(),
        control
    );
    assert_eq!(bytes[0], 4);

    // An old build's Unsupported answer may now name 12 only for a tag it
    // still does not know; a tag this build knows is refused.
    let unsupported = hub_core::voice_link::VoiceLinkFrameKind::Unsupported { tag: 12 };
    assert!(
        encode_canonical_body(&hub_core::voice_link::VoiceLinkFrame {
            version: WireVersion::new(),
            kind: unsupported,
        })
        .is_err()
    );
}

fn sound_clip() -> RoomSoundClipRef {
    RoomSoundClipRef {
        version: WireVersion::new(),
        format: RoomSoundFormat::OGG_OPUS,
        blob_hash: [9; 32],
        bytes: 20_000,
        duration_ms: 1_500,
    }
}

#[test]
fn sound_pack_records_round_trip_and_bound_their_text() {
    let added = RoomSpaceSoundAddedAction {
        version: WireVersion::new(),
        name: RoomSoundName::new("Airhorn".to_owned()).unwrap(),
        emoji: Some(RoomSoundEmoji::new("📣".to_owned()).unwrap()),
        clip: sound_clip(),
        ext: Default::default(),
    };
    let bytes = encode_canonical_body(&added).unwrap();
    assert_eq!(
        decode_canonical_body::<RoomSpaceSoundAddedAction>(&bytes).unwrap(),
        added
    );

    let updated = RoomSpaceSoundUpdatedAction {
        version: WireVersion::new(),
        sound_id: RoomOperationId::from_bytes([6; 32]),
        name: RoomSoundName::new("Airhorn (long)".to_owned()).unwrap(),
        emoji: None,
        ext: Default::default(),
    };
    let bytes = encode_canonical_body(&updated).unwrap();
    assert_eq!(
        decode_canonical_body::<RoomSpaceSoundUpdatedAction>(&bytes).unwrap(),
        updated
    );

    let removed = RoomSpaceSoundRemovedAction {
        version: WireVersion::new(),
        sound_id: RoomOperationId::from_bytes([6; 32]),
        ext: Default::default(),
    };
    let bytes = encode_canonical_body(&removed).unwrap();
    assert_eq!(
        decode_canonical_body::<RoomSpaceSoundRemovedAction>(&bytes).unwrap(),
        removed
    );

    for name in [
        String::new(),
        " padded".to_owned(),
        "control\u{7}".to_owned(),
        "x".repeat(129),
    ] {
        assert!(RoomSoundName::new(name).is_err());
    }
    for emoji in [
        String::new(),
        " padded".to_owned(),
        "ab".to_owned(),
        "🎉".to_owned(),
    ] {
        assert_eq!(
            RoomSoundEmoji::new(emoji.clone()).is_ok(),
            emoji == "🎉",
            "{emoji:?}"
        );
    }
    assert!(RoomSoundEmoji::new("👍🏽".to_owned()).is_ok());
}

#[test]
fn a_sound_record_refuses_clips_outside_its_bounds() {
    for clip in [
        RoomSoundClipRef {
            bytes: 0,
            ..sound_clip()
        },
        RoomSoundClipRef {
            bytes: hub_core::limits::SOUND_CLIP_MAX_BYTES + 1,
            ..sound_clip()
        },
        RoomSoundClipRef {
            duration_ms: hub_core::limits::SOUND_CLIP_MIN_MS - 1,
            ..sound_clip()
        },
        RoomSoundClipRef {
            duration_ms: hub_core::limits::SOUND_CLIP_MAX_MS + 1,
            ..sound_clip()
        },
        RoomSoundClipRef {
            blob_hash: [0; 32],
            ..sound_clip()
        },
    ] {
        assert!(
            encode_canonical_body(&RoomSpaceSoundAddedAction {
                version: WireVersion::new(),
                name: RoomSoundName::new("Ding".to_owned()).unwrap(),
                emoji: None,
                clip,
                ext: Default::default(),
            })
            .is_err()
        );
    }
    // A format this build does not know is a newer body, not a malformed one.
    let bytes = encode_canonical_body(&RoomSoundClipRef {
        format: RoomSoundFormat::OGG_OPUS,
        ..sound_clip()
    })
    .unwrap();
    let mut newer = bytes.clone();
    newer[1] = 9;
    assert!(matches!(
        decode_canonical_body::<RoomSoundClipRef>(&newer),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(9)))
    ));
}

#[test]
fn a_future_scope_is_unknown_on_both_play_carriers() {
    let frame = VoiceLinkFrame {
        version: WireVersion::new(),
        kind: VoiceLinkFrameKind::Soundboard(play()),
    };
    let mut frame_bytes = encode_canonical_body(&frame).unwrap();
    // frame version, frame tag, play version, unsigned version, scope tag.
    assert_eq!(frame_bytes[1], 12);
    assert_eq!(frame_bytes[4], 1);
    frame_bytes[4] = 3;
    assert!(matches!(
        decode_canonical_body::<VoiceLinkFrame>(&frame_bytes),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(3)))
    ));

    let message = MediaControlMessage::Soundboard(play());
    let mut message_bytes = encode_canonical_body(&message).unwrap();
    // message tag, play version, unsigned version, scope tag.
    assert_eq!(message_bytes[0], 4);
    assert_eq!(message_bytes[3], 1);
    message_bytes[3] = 3;
    assert!(matches!(
        decode_canonical_body::<MediaControlMessage>(&message_bytes),
        Err(CanonicalWireError::Unknown(UnknownPart::Kind(3)))
    ));
}

#[test]
fn a_sound_have_notice_round_trips_and_names_strictly_ascending_sounds() {
    let frame = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::SoundHave {
            topic: RoomScopeId::from_bytes([11; 32]),
            sounds: RoomScopedSoundHaves::new(vec![RoomScopedSoundHaveEntry {
                sound_id: RoomOperationId::from_bytes([6; 32]),
                content_id: ContentId::from_bytes([12; 32]),
            }])
            .unwrap(),
        },
    };
    let bytes = encode_canonical_body(&frame).unwrap();
    assert_eq!(
        decode_canonical_body::<RoomScopedFrame>(&bytes).unwrap(),
        frame
    );
    assert_eq!(bytes[1], 69);

    let duplicated = RoomScopedFrame {
        version: WireVersion::new(),
        kind: RoomScopedFrameKind::SoundHave {
            topic: RoomScopeId::from_bytes([11; 32]),
            sounds: RoomScopedSoundHaves::new(vec![
                RoomScopedSoundHaveEntry {
                    sound_id: RoomOperationId::from_bytes([6; 32]),
                    content_id: ContentId::from_bytes([12; 32]),
                },
                RoomScopedSoundHaveEntry {
                    sound_id: RoomOperationId::from_bytes([6; 32]),
                    content_id: ContentId::from_bytes([13; 32]),
                },
            ])
            .unwrap(),
        },
    };
    assert!(encode_canonical_body(&duplicated).is_err());
}

/// The three pack kinds decode into their actions through the governance
/// dispatch, so the evaluator folds them rather than storing them unknown.
#[test]
fn sound_pack_kinds_decode_through_the_dispatch() {
    use hub_core::room_scoped_control::{
        DecodedRoomScopedControlAction, RoomScopedControlAction, RoomScopedControlKind,
    };
    let added = RoomSpaceSoundAddedAction {
        version: WireVersion::new(),
        name: RoomSoundName::new("Ding".to_owned()).unwrap(),
        emoji: None,
        clip: sound_clip(),
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::space_sound_added(&added).unwrap();
    assert_eq!(control.kind, RoomScopedControlKind::SPACE_SOUND_ADDED);
    assert_eq!(
        control.decode().unwrap(),
        DecodedRoomScopedControlAction::SpaceSoundAdded(added)
    );
    let updated = RoomSpaceSoundUpdatedAction {
        version: WireVersion::new(),
        sound_id: RoomOperationId::from_bytes([6; 32]),
        name: RoomSoundName::new("Dong".to_owned()).unwrap(),
        emoji: None,
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::space_sound_updated(&updated).unwrap();
    assert_eq!(control.kind, RoomScopedControlKind::SPACE_SOUND_UPDATED);
    assert_eq!(
        control.decode().unwrap(),
        DecodedRoomScopedControlAction::SpaceSoundUpdated(updated)
    );
    let removed = RoomSpaceSoundRemovedAction {
        version: WireVersion::new(),
        sound_id: RoomOperationId::from_bytes([6; 32]),
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::space_sound_removed(&removed).unwrap();
    assert_eq!(control.kind, RoomScopedControlKind::SPACE_SOUND_REMOVED);
    assert_eq!(
        control.decode().unwrap(),
        DecodedRoomScopedControlAction::SpaceSoundRemoved(removed)
    );
}

/// The personal sounds setting matches its golden vector at its exact bound:
/// V1 byte and the allowed flag, the empty extension region absent. Its
/// wrapper is V1 byte, kind 78, the body's length prefix and the body. A flag
/// byte other than 0 or 1 and a trailing byte are refused.
#[test]
fn the_personal_sounds_setting_matches_its_golden_vector() {
    use hub_core::room_scoped_control::{
        DecodedRoomScopedControlAction, RoomScopedControlAction, RoomScopedControlKind,
    };
    let off = SpacePersonalSoundsSet {
        version: WireVersion::new(),
        allowed: false,
        ext: Default::default(),
    };
    let payload = vec![0x01, 0x00];
    assert_eq!(payload.len(), SPACE_PERSONAL_SOUNDS_SET_ACTION_BYTES);
    assert_eq!(encode_canonical_body(&off).unwrap(), payload);
    assert_eq!(
        decode_canonical_body::<SpacePersonalSoundsSet>(&payload).unwrap(),
        off
    );
    let on = SpacePersonalSoundsSet {
        allowed: true,
        ..off.clone()
    };
    assert_eq!(encode_canonical_body(&on).unwrap(), vec![0x01, 0x01]);

    let action = RoomScopedControlAction::space_personal_sounds_set(&off).unwrap();
    assert_eq!(
        action.kind,
        RoomScopedControlKind::SPACE_PERSONAL_SOUNDS_SET
    );
    assert_eq!(action.kind.code(), 78);
    assert_eq!(
        encode_canonical_body(&action).unwrap(),
        vec![0x01, 78, 0x02, 0x01, 0x00]
    );
    assert_eq!(
        action.decode().unwrap(),
        DecodedRoomScopedControlAction::SpacePersonalSoundsSet(off)
    );

    assert!(decode_canonical_body::<SpacePersonalSoundsSet>(&[0x01, 0x02]).is_err());
    assert!(decode_canonical_body::<SpacePersonalSoundsSet>(&[0x01, 0x01, 0x00]).is_err());
}

/// 0.0.2 does not know the personal sounds kind, so it stores one whatever
/// its body says. A body that does not read leaves the wrapper well formed
/// here too and reads as that unknown kind. One of a kind 0.0.2 knows stays
/// malformed.
#[test]
fn a_personal_sounds_body_that_does_not_read_is_unknown_not_malformed() {
    use hub_core::room_scoped_control::{RoomScopedControlAction, RoomScopedControlKind};

    let sounds = u8::try_from(RoomScopedControlKind::SPACE_PERSONAL_SOUNDS_SET.code()).unwrap();
    let removed = u8::try_from(RoomScopedControlKind::SPACE_SOUND_REMOVED.code()).unwrap();
    // Nothing, no flag, a flag that is neither 0 nor 1, and a trailing byte.
    let bodies: [&[u8]; 4] = [&[], &[0x01], &[0x01, 0x02], &[0x01, 0x01, 0x00]];
    for body in bodies {
        let wrapper = |kind: u8| {
            let mut bytes = vec![0x01, kind, u8::try_from(body.len()).unwrap()];
            bytes.extend_from_slice(body);
            bytes
        };
        let action: RoomScopedControlAction = decode_canonical_body(&wrapper(sounds))
            .unwrap_or_else(|error| panic!("{body:?}: {error:?}"));
        assert_eq!(encode_canonical_body(&action).unwrap(), wrapper(sounds));
        assert!(
            matches!(
                action.decode(),
                Err(CanonicalWireError::Unknown(UnknownPart::Kind(78)))
            ),
            "{body:?}"
        );
        assert!(
            decode_canonical_body::<RoomScopedControlAction>(&wrapper(removed)).is_err(),
            "{body:?}"
        );
    }
}
