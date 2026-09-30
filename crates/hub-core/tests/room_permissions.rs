use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    room_permissions::{RoomHistoryEntitlement, RoomPermissionShapeError, RoomPermissions},
};

#[test]
fn permission_registry_matches_fixed_bit_and_byte_vectors() {
    let vectors: [(RoomPermissions, u16, &[u8]); 16] = [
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
        // ADR 0055 plan slice S42a: bit 12.
        (RoomPermissions::ADD_REACTIONS, 4096, &[0x80, 32]),
        // Test round 1, T34: bit 13.
        (RoomPermissions::MODERATE_MESSAGES, 8192, &[0x80, 64]),
        (RoomPermissions::ALL_ASSIGNABLE, 16383, &[0xff, 0x7f]),
    ];
    for (permission, bits, encoded) in vectors {
        assert_eq!(permission.bits(), bits);
        assert_eq!(RoomPermissions::from_bits(bits).unwrap(), permission);
        assert_eq!(encode_canonical_body(&permission).unwrap(), encoded);
        assert_eq!(
            decode_canonical_body::<RoomPermissions>(encoded).unwrap(),
            permission
        );
    }
    let chat = RoomPermissions::from_bits(3).unwrap();
    assert!(chat.contains(RoomPermissions::VIEW_CHANNEL));
    assert!(chat.contains(RoomPermissions::SEND_MESSAGE));
    assert!(!chat.contains(RoomPermissions::SPEAK));
}

/// ADR 0055 plan slice S42a: `add_reactions` is the thirteenth assignable
/// bit, and test round 1, T34's `moderate_messages` the fourteenth; a full
/// mask holds both.
#[test]
fn full_permission_mask_includes_add_reactions_and_moderate_messages() {
    let full = RoomPermissions::from_bits(0x3fff).unwrap();
    assert_eq!(full, RoomPermissions::ALL_ASSIGNABLE);
    assert!(full.contains(RoomPermissions::ADD_REACTIONS));
    assert!(full.contains(RoomPermissions::MODERATE_MESSAGES));
    assert_eq!(
        RoomPermissions::from_bits(0x4000),
        Err(RoomPermissionShapeError::UnknownPermissionBits)
    );
}

#[test]
fn permission_mask_rejects_every_unassigned_bit_and_noncanonical_encoding() {
    for bit in 14..16 {
        for known in [0, RoomPermissions::ALL_ASSIGNABLE.bits()] {
            let bits = (1 << bit) | known;
            assert_eq!(
                RoomPermissions::from_bits(bits),
                Err(RoomPermissionShapeError::UnknownPermissionBits)
            );
            let encoded = postcard::to_allocvec(&bits).unwrap();
            assert!(decode_canonical_body::<RoomPermissions>(&encoded).is_err());
        }
    }
    assert!(matches!(
        decode_canonical_body::<RoomPermissions>(&[0x81, 0]),
        Err(CanonicalWireError::NonCanonical)
    ));
    assert!(matches!(
        decode_canonical_body::<RoomPermissions>(&[1, 0]),
        Err(CanonicalWireError::TrailingBytes { .. })
    ));
    assert!(matches!(
        decode_canonical_body::<RoomPermissions>(&[0; 4]),
        Err(CanonicalWireError::BodyTooLarge { .. })
    ));
    assert!(decode_canonical_body::<RoomPermissions>(&[]).is_err());
}

#[test]
fn history_registry_has_exact_tags_and_rejects_unknown_or_noncanonical_values() {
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
        assert_eq!(
            RoomHistoryEntitlement::from_code(code),
            Err(RoomPermissionShapeError::UnknownHistoryEntitlement)
        );
        assert!(
            decode_canonical_body::<RoomHistoryEntitlement>(&postcard::to_allocvec(&code).unwrap())
                .is_err()
        );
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
