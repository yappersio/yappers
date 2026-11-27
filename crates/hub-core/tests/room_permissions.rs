use hub_core::{
    codec::UnknownPart,
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    room_permissions::{RoomHistoryEntitlement, RoomPermissions},
};

#[test]
fn permission_registry_matches_fixed_bit_and_byte_vectors() {
    let vectors: [(RoomPermissions, u64, &[u8]); 30] = [
        (RoomPermissions::NONE, 0, &[0]),
        (RoomPermissions::VIEW_CHANNEL, 1, &[1]),
        (RoomPermissions::SEND_MESSAGE, 2, &[2]),
        (RoomPermissions::JOIN_VOICE, 4, &[4]),
        (RoomPermissions::SPEAK, 8, &[8]),
        (RoomPermissions::DELETE_OTHERS_MESSAGES, 16, &[16]),
        (RoomPermissions::INVITE, 32, &[32]),
        (RoomPermissions::KICK, 64, &[64]),
        (RoomPermissions::BAN, 128, &[0x80, 1]),
        (RoomPermissions::UNBAN, 256, &[0x80, 2]),
        (RoomPermissions::MANAGE_CHANNELS, 512, &[0x80, 4]),
        (RoomPermissions::MANAGE_ROLES, 1024, &[0x80, 8]),
        (RoomPermissions::MANAGE_SPACE, 2048, &[0x80, 16]),
        (RoomPermissions::ADD_REACTIONS, 4096, &[0x80, 32]),
        (RoomPermissions::MODERATE_MESSAGES, 8192, &[0x80, 64]),
        (RoomPermissions::from_bits(0x3fff), 16383, &[0xff, 0x7f]),
        (RoomPermissions::ATTACH_FILES, 16384, &[0x80, 0x80, 1]),
        (RoomPermissions::PIN_MESSAGES, 32768, &[0x80, 0x80, 2]),
        (RoomPermissions::STREAM, 65536, &[0x80, 0x80, 4]),
        (RoomPermissions::EDIT_INFO, 131072, &[0x80, 0x80, 8]),
        (RoomPermissions::MIRROR_SPACE, 262144, &[0x80, 0x80, 16]),
        (RoomPermissions::INSTALL_APP, 1 << 19, &[0x80, 0x80, 32]),
        (RoomPermissions::USE_SOUNDBOARD, 1 << 20, &[0x80, 0x80, 64]),
        (
            RoomPermissions::MANAGE_SOUNDS,
            1 << 21,
            &[0x80, 0x80, 0x80, 1],
        ),
        (
            RoomPermissions::MANAGE_EXPRESSIONS,
            1 << 22,
            &[0x80, 0x80, 0x80, 2],
        ),
        (
            RoomPermissions::MODERATE_MEMBERS,
            1 << 23,
            &[0x80, 0x80, 0x80, 4],
        ),
        (
            RoomPermissions::CREATE_THREADS,
            1 << 24,
            &[0x80, 0x80, 0x80, 8],
        ),
        (
            RoomPermissions::SEND_IN_THREADS,
            1 << 25,
            &[0x80, 0x80, 0x80, 16],
        ),
        (
            RoomPermissions::MANAGE_THREADS,
            1 << 26,
            &[0x80, 0x80, 0x80, 32],
        ),
        (
            RoomPermissions::ALL_ASSIGNABLE,
            0x7ff_ffff,
            &[0xff, 0xff, 0xff, 0x3f],
        ),
    ];
    for (permission, bits, encoded) in vectors {
        assert_eq!(permission.bits(), bits);
        assert_eq!(RoomPermissions::from_bits(bits), permission);
        assert_eq!(encode_canonical_body(&permission).unwrap(), encoded);
        assert_eq!(
            decode_canonical_body::<RoomPermissions>(encoded).unwrap(),
            permission
        );
    }
    let chat = RoomPermissions::from_bits(3);
    assert!(chat.contains(RoomPermissions::VIEW_CHANNEL));
    assert!(chat.contains(RoomPermissions::SEND_MESSAGE));
    assert!(!chat.contains(RoomPermissions::SPEAK));
}

/// P-FORWARD-COMPAT D8: a mask keeps every bit a newer build set, so a
/// mask a `u16` wrote reads unchanged and one with a bit this build does not
/// know re-encodes byte for byte; containment reads the known bits only, so
/// such a bit grants nothing and asks for nothing.
#[test]
fn permission_mask_keeps_unknown_bits_which_grant_nothing() {
    for bit in [27, 40, 63] {
        for known in [0, RoomPermissions::ALL_ASSIGNABLE.bits()] {
            let bits = (1_u64 << bit) | known;
            let mask = RoomPermissions::from_bits(bits);
            let encoded = postcard::to_allocvec(&bits).unwrap();
            assert_eq!(encode_canonical_body(&mask).unwrap(), encoded);
            assert_eq!(
                decode_canonical_body::<RoomPermissions>(&encoded).unwrap(),
                mask
            );
            let unknown_only = RoomPermissions::from_bits(1 << bit);
            assert!(!unknown_only.contains(RoomPermissions::VIEW_CHANNEL));
            assert!(RoomPermissions::NONE.contains(unknown_only));
            assert!(RoomPermissions::ALL_ASSIGNABLE.contains(mask));
            assert_eq!(
                mask.contains(RoomPermissions::ALL_ASSIGNABLE),
                known == RoomPermissions::ALL_ASSIGNABLE.bits()
            );
        }
    }
    // A role edit copies unknown bits through, and they still grant nothing.
    let edited = RoomPermissions::from_bits(1 << 40)
        .difference(RoomPermissions::KICK)
        .union(RoomPermissions::SEND_MESSAGE);
    assert_eq!(
        edited.bits(),
        (1 << 40) | RoomPermissions::SEND_MESSAGE.bits()
    );
    assert!(edited.contains(RoomPermissions::SEND_MESSAGE));
    // INSTALL_APP and the soundboard bits are this build's.
    assert!(RoomPermissions::ALL_ASSIGNABLE.contains(RoomPermissions::INSTALL_APP));
    assert!(RoomPermissions::ALL_ASSIGNABLE.contains(RoomPermissions::USE_SOUNDBOARD));
    assert!(RoomPermissions::ALL_ASSIGNABLE.contains(RoomPermissions::MANAGE_SOUNDS));
    // A mask a `u16` wrote reads unchanged.
    let stored = postcard::to_allocvec(&0x3fff_u16).unwrap();
    assert_eq!(
        decode_canonical_body::<RoomPermissions>(&stored).unwrap(),
        RoomPermissions::from_bits(0x3fff)
    );
}

#[test]
fn permission_mask_rejects_noncanonical_and_overbound_encodings() {
    assert!(matches!(
        decode_canonical_body::<RoomPermissions>(&[0x81, 0]),
        Err(CanonicalWireError::NonCanonical)
    ));
    assert!(matches!(
        decode_canonical_body::<RoomPermissions>(&[1, 0]),
        Err(CanonicalWireError::TrailingBytes { .. })
    ));
    assert!(matches!(
        decode_canonical_body::<RoomPermissions>(&[0; 11]),
        Err(CanonicalWireError::BodyTooLarge { .. })
    ));
    assert!(decode_canonical_body::<RoomPermissions>(&[]).is_err());
}

#[test]
fn history_registry_has_exact_tags_and_reports_unknown_values() {
    for (entitlement, code) in [
        (RoomHistoryEntitlement::ALL_RETAINED, 1),
        (RoomHistoryEntitlement::FROM_GRANT, 2),
    ] {
        assert_eq!(entitlement.code(), code);
        assert_eq!(encode_canonical_body(&entitlement).unwrap(), [code as u8]);
        assert_eq!(
            decode_canonical_body::<RoomHistoryEntitlement>(&[code as u8]).unwrap(),
            entitlement
        );
    }
    for code in [0, 3, u16::MAX] {
        let encoded = postcard::to_allocvec(&code).unwrap();
        assert!(matches!(
            decode_canonical_body::<RoomHistoryEntitlement>(&encoded),
            Err(CanonicalWireError::Unknown(UnknownPart::Kind(found))) if found == code
        ));
    }
    assert!(matches!(
        decode_canonical_body::<RoomHistoryEntitlement>(&[0x81, 0]),
        Err(CanonicalWireError::NonCanonical)
    ));
    assert!(matches!(
        decode_canonical_body::<RoomHistoryEntitlement>(&[1, 0]),
        Err(CanonicalWireError::TrailingBytes { .. })
    ));
    assert!(matches!(
        decode_canonical_body::<RoomHistoryEntitlement>(&[0; 4]),
        Err(CanonicalWireError::BodyTooLarge { .. })
    ));
    assert!(decode_canonical_body::<RoomHistoryEntitlement>(&[]).is_err());
}

/// The Space mirror: MANAGE_SPACE or MIRROR_SPACE lets a mask's holder mirror,
/// no other bit does, and the full mask (the owner's and an Admin's) does.
#[test]
fn mirroring_needs_manage_space_or_mirror_space() {
    assert!(RoomPermissions::MIRROR_SPACE.grants_mirror());
    assert!(RoomPermissions::MANAGE_SPACE.grants_mirror());
    assert!(RoomPermissions::ALL_ASSIGNABLE.grants_mirror());
    assert!(!RoomPermissions::NONE.grants_mirror());
    let everything_else = RoomPermissions::ALL_ASSIGNABLE
        .difference(RoomPermissions::MANAGE_SPACE)
        .difference(RoomPermissions::MIRROR_SPACE);
    assert!(!everything_else.grants_mirror());
    assert!(!RoomPermissions::from_bits(1 << 40).grants_mirror());
}
