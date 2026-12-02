//! Space onboarding (docs/design/space-onboarding.md): the two record kinds'
//! codes, bounds, shape rules and the governance subjects they write.

use hub_core::{
    bounded::{BoundedString, BoundedVec},
    codec::{CanonicalBody, decode_canonical_body, encode_canonical_body},
    ids::RoomOperationId,
    room_onboarding::*,
    room_scoped_control::{
        DecodedRoomScopedControlAction, RoomScopedControlAction, RoomScopedControlKind,
    },
    room_scoped_governance::{SpaceField, SubjectKey},
    wire::WireVersion,
};

fn text<const N: usize>(value: &str) -> BoundedString<N> {
    BoundedString::new(value.to_owned()).unwrap()
}

fn role(byte: u8) -> RoomOperationId {
    RoomOperationId::from_bytes([byte; 32])
}

fn onboarding(self_roles: Vec<RoomOperationId>, option_roles: u16) -> RoomOnboardingSetAction {
    RoomOnboardingSetAction {
        version: WireVersion::new(),
        enabled: true,
        required_version: 1,
        applies_from_ms: 1_000,
        welcome: text("Welcome!\nRead the rules."),
        rules: BoundedVec::new(vec![text("Be kind."), text("No spoilers.")]).unwrap(),
        questions: BoundedVec::new(vec![RoomOnboardingQuestion {
            title: text("Choose your race"),
            multiple: false,
            required: true,
            options: BoundedVec::new(vec![RoomOnboardingOption {
                label: text("Elf"),
                roles: option_roles,
            }])
            .unwrap(),
        }])
        .unwrap(),
        self_roles: BoundedVec::new(self_roles).unwrap(),
        ext: Default::default(),
    }
}

#[test]
fn kinds_and_subjects_are_the_allocated_odd_codes() {
    assert_eq!(
        RoomScopedControlKind::ONBOARDING_SET.code(),
        ONBOARDING_SET_KIND_CODE
    );
    assert_eq!(
        RoomScopedControlKind::ONBOARDING_ACCEPTED.code(),
        ONBOARDING_ACCEPTED_KIND_CODE
    );
    assert_eq!(ONBOARDING_SET_KIND_CODE % 2, 1);
    assert_eq!(ONBOARDING_ACCEPTED_KIND_CODE % 2, 1);
    assert_eq!(SpaceField::Onboarding.code(), 15);
    let subject = SubjectKey::Onboarded(role(7));
    let bytes = postcard::to_allocvec(&subject).unwrap();
    assert_eq!(postcard::from_bytes::<SubjectKey>(&bytes).unwrap(), subject);
    assert_eq!(subject.unknown_code(), None);
}

#[test]
fn an_onboarding_round_trips_through_its_control() {
    let action = onboarding(vec![role(1), role(2)], 0b10);
    let control = RoomScopedControlAction::onboarding_set(&action).unwrap();
    match control.decode().unwrap() {
        DecodedRoomScopedControlAction::OnboardingSet(decoded) => {
            assert_eq!(*decoded, action);
            assert_eq!(decoded.option_roles(0, 0), vec![role(2)]);
            assert!(decoded.self_assignable(role(1)));
            assert!(!decoded.self_assignable(role(3)));
        }
        other => panic!("expected OnboardingSet, got {other:?}"),
    }
    let accepted = RoomOnboardingAcceptedAction {
        version: WireVersion::new(),
        membership_operation_id: role(9),
        accepted_version: 2,
        ext: Default::default(),
    };
    let control = RoomScopedControlAction::onboarding_accepted(&accepted).unwrap();
    assert_eq!(
        control.decode().unwrap(),
        DecodedRoomScopedControlAction::OnboardingAccepted(accepted)
    );
}

#[test]
fn the_largest_onboarding_fits_one_control_body() {
    let long = |bytes: usize| "x".repeat(bytes);
    let roles: Vec<_> = (1..=ONBOARDING_SELF_ROLES as u8).map(role).collect();
    let option = RoomOnboardingOption {
        label: text(&long(ONBOARDING_OPTION_BYTES)),
        roles: u16::MAX,
    };
    let question = RoomOnboardingQuestion {
        title: text(&long(ONBOARDING_QUESTION_BYTES)),
        multiple: true,
        required: true,
        options: BoundedVec::new(vec![option; ONBOARDING_OPTIONS]).unwrap(),
    };
    let action = RoomOnboardingSetAction {
        version: WireVersion::new(),
        enabled: true,
        required_version: u32::MAX,
        applies_from_ms: u64::MAX,
        welcome: text(&long(ONBOARDING_WELCOME_BYTES)),
        rules: BoundedVec::new(vec![text(&long(ONBOARDING_RULE_BYTES)); ONBOARDING_RULES]).unwrap(),
        questions: BoundedVec::new(vec![question; ONBOARDING_QUESTIONS]).unwrap(),
        self_roles: BoundedVec::new(roles).unwrap(),
        ext: Default::default(),
    };
    let bytes = encode_canonical_body(&action).unwrap();
    assert!(bytes.len() <= RoomOnboardingSetAction::MAX_BODY_BYTES);
    assert!(RoomScopedControlAction::onboarding_set(&action).is_ok());
    assert_eq!(
        decode_canonical_body::<RoomOnboardingSetAction>(&bytes).unwrap(),
        action
    );
}

#[test]
fn malformed_onboarding_records_are_refused() {
    let refused = |action: RoomOnboardingSetAction| encode_canonical_body(&action).is_err();
    let mut zero = onboarding(vec![role(1)], 1);
    zero.required_version = 0;
    assert!(refused(zero));
    // An option naming a role past the list.
    assert!(refused(onboarding(vec![role(1)], 0b10)));
    // Roles not ascending, or zero.
    assert!(refused(onboarding(vec![role(2), role(1)], 1)));
    assert!(refused(onboarding(vec![role(0)], 1)));
    let mut newline = onboarding(vec![role(1)], 1);
    newline.questions = BoundedVec::new(vec![RoomOnboardingQuestion {
        title: text("two\nlines"),
        multiple: false,
        required: false,
        options: BoundedVec::new(vec![RoomOnboardingOption {
            label: text("a"),
            roles: 0,
        }])
        .unwrap(),
    }])
    .unwrap();
    assert!(refused(newline));
    let mut no_options = onboarding(vec![], 0);
    no_options.questions = BoundedVec::new(vec![RoomOnboardingQuestion {
        title: text("Empty"),
        multiple: false,
        required: false,
        options: BoundedVec::default(),
    }])
    .unwrap();
    assert!(refused(no_options));
    let mut empty_rule = onboarding(vec![], 0);
    empty_rule.questions = BoundedVec::default();
    empty_rule.rules = BoundedVec::new(vec![text("")]).unwrap();
    assert!(refused(empty_rule));
    let accepted = |membership: u8, version: u32| RoomOnboardingAcceptedAction {
        version: WireVersion::new(),
        membership_operation_id: role(membership),
        accepted_version: version,
        ext: Default::default(),
    };
    assert!(encode_canonical_body(&accepted(0, 1)).is_err());
    assert!(encode_canonical_body(&accepted(1, 0)).is_err());
    assert!(encode_canonical_body(&accepted(1, 1)).is_ok());
}

#[test]
fn self_assignable_roles_never_carry_management() {
    use hub_core::room_permissions::RoomPermissions;
    for bit in [
        RoomPermissions::MANAGE_SPACE,
        RoomPermissions::MANAGE_ROLES,
        RoomPermissions::MANAGE_CHANNELS,
        RoomPermissions::KICK,
        RoomPermissions::BAN,
        RoomPermissions::MODERATE_MESSAGES,
        RoomPermissions::MODERATE_MEMBERS,
        RoomPermissions::DELETE_OTHERS_MESSAGES,
        RoomPermissions::INVITE,
    ] {
        assert!(!ONBOARDING_SELF_ROLE_PERMISSIONS.contains(bit));
    }
    assert!(ONBOARDING_SELF_ROLE_PERMISSIONS.contains(RoomPermissions::SEND_MESSAGE));
}
