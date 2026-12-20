//! "My sounds": the record that turns members' own sounds off or on is of a
//! kind 0.0.2 does not know. Its devices store one by any member without
//! effect, whatever it says, and what they sign next rests on it. A build
//! that knows the kind must store each of those too: refusing one leaves
//! every record resting on it waiting for good.
use super::{
    rules_table_tests::{accept_control, assign_control, invite_control, role_control},
    *,
};
use hub_core::{
    limits::{GOVERNANCE_CHECKPOINT_DUE_RECORDS, GOVERNANCE_NAMED_IDS},
    room_scoped_control::{RoomSpaceUpdatedAction, SpacePersonalSoundsSet},
    room_scoped_governance::GovernanceRecord,
};

fn setting(allowed: bool) -> RoomScopedControlAction {
    RoomScopedControlAction::space_personal_sounds_set(&SpacePersonalSoundsSet {
        version: WireVersion::new(),
        allowed,
        ext: Default::default(),
    })
    .unwrap()
}

/// A record of the setting's kind whose flag is neither on nor off.
fn unreadable_setting() -> RoomScopedControlAction {
    let mut bytes = encode_canonical_body(&setting(true)).unwrap();
    *bytes.last_mut().unwrap() = 2;
    decode_canonical_body(&bytes).unwrap()
}

fn rename_space() -> RoomScopedControlAction {
    RoomScopedControlAction::space_updated(&RoomSpaceUpdatedAction {
        version: WireVersion::new(),
        name: Some(RoomName::new("Renamed".to_owned()).unwrap()),
        description: None,
        ext: Default::default(),
    })
    .unwrap()
}

fn rename_channel() -> RoomScopedControlAction {
    RoomScopedControlAction::channel_updated(&RoomChannelUpdatedAction {
        version: WireVersion::new(),
        name: Some(RoomChannelName::new("renamed".to_owned()).unwrap()),
        topic: None,
        icon: None,
        ext: Default::default(),
    })
    .unwrap()
}

/// A Space whose owner turned members' own sounds off. MEMBER and THIRD
/// joined without `manage_sounds`, and the owner then kicked THIRD.
struct Space<'a> {
    history: SignedPermissionStory<'a>,
    channel: RoomChannelId,
    member: RoomOperationId,
    kicked: RoomOperationId,
    off: RoomOperationId,
}

impl<'a> Space<'a> {
    fn new(cast: &'a [Author]) -> Self {
        let mut history = SignedPermissionStory::new(cast, 1_187, plain_member_bits());
        let member = history.join(2);
        let kicked = history.join(4);
        let channel = history.channel();
        let kick = RoomScopedControlAction::denial(&RoomScopedDenialAction {
            version: WireVersion::new(),
            kind: RoomScopedDenialKind::GRANT_REVOKED,
            subject_account_id: THIRD,
            grant_operation_id: Some(kicked),
            ext: Default::default(),
        })
        .unwrap();
        history.control(0, None, kick);
        let off = history.control(0, None, setting(false));
        assert_eq!(
            verdict(&history.evaluator, off),
            GovernanceVerdict::Effective
        );
        Self {
            history,
            channel,
            member,
            kicked,
            off,
        }
    }

    /// The header of a setting over the owner's, under `authority`.
    fn setting_header(&self, authority: RoomOperationId) -> GovernanceHeader {
        GovernanceHeader {
            writes: BoundedVec::new(vec![SubjectWrite {
                subject: SubjectKey::SpaceField(SpaceField::PersonalSounds),
                supersedes: BoundedVec::new(vec![self.off]).unwrap(),
            }])
            .unwrap(),
            ..Self::bare_header(authority)
        }
    }

    /// A header that writes and reads nothing.
    fn bare_header(authority: RoomOperationId) -> GovernanceHeader {
        GovernanceHeader {
            writes: BoundedVec::new(vec![]).unwrap(),
            reads: BoundedVec::new(vec![]).unwrap(),
            authority: BoundedVec::new(vec![authority]).unwrap(),
            ext: Default::default(),
        }
    }

    /// Signs `control` under `header` exactly as they are, as a modified
    /// client may, resting on every device's newest record of its scope.
    fn sign(
        &mut self,
        author: usize,
        channel: Option<RoomChannelId>,
        control: RoomScopedControlAction,
        header: GovernanceHeader,
    ) -> RoomOperationId {
        self.history.story.tick();
        let control = if channel.is_some() {
            control.anchored(self.history.space_heads_anchor())
        } else {
            control
        };
        let story = &mut self.history.story;
        let mut draft = match channel {
            Some(channel) => story.builder.channel_draft(channel, &control),
            None => story.builder.space_draft(&control),
        };
        draft.payload = encode_canonical_body(&GovernanceRecord {
            header,
            action: control,
        })
        .unwrap();
        let mut heads = BTreeMap::new();
        for operation in story.history() {
            let body = &operation.unsigned.id_body;
            if body.scope == draft.scope {
                heads.insert(body.author_device_id, operation.unsigned.operation_id);
            }
        }
        let id = story.sign(author, draft, heads.into_values().collect(), None);
        let operation = story.history().last().unwrap().clone();
        self.history.evaluator.insert(vec![
            GovernanceInput::from_operation(Arc::new(operation)).unwrap(),
        ]);
        id
    }

    /// `kept` is stored with `expected`, and `next`, the owner's record
    /// after it in its scope, has effect although it rests on it, whatever
    /// order a device receives them in. The setting stays the owner's.
    fn assert_passed(
        &self,
        kept: RoomOperationId,
        next: RoomOperationId,
        expected: &GovernanceVerdict,
    ) {
        let last = &self.history.story.history().last().unwrap().unsigned;
        assert_eq!(last.operation_id, next);
        assert!(last.id_body.causal_parents.as_slice().contains(&kept));
        let inputs = self.history.inputs();
        let mut reversed = inputs.clone();
        reversed.reverse();
        let mut evaluators = vec![evaluate(&inputs), evaluate(&reversed)];
        let mut rng = SplitMix64(1_187);
        for _ in 0..4 {
            evaluators.push(evaluate_shuffled(&inputs, &mut rng));
        }
        for evaluator in &evaluators {
            assert_eq!(verdict(evaluator, kept), *expected);
            assert_eq!(verdict(evaluator, next), GovernanceVerdict::Effective);
            assert!(!evaluator.state().personal_sounds_allowed());
        }
    }
}

#[test]
fn a_setting_by_a_member_without_the_right_is_kept_without_effect() {
    let cast = cast();
    let mut space = Space::new(&cast);
    let header = space.setting_header(space.member);
    let kept = space.sign(2, None, setting(true), header);
    let next = space.history.control(0, None, rename_space());
    space.assert_passed(
        kept,
        next,
        &no_effect(ScopedRejectReason::SoundPermissionDenied),
    );
}

#[test]
fn a_setting_this_build_cannot_read_is_kept_without_effect() {
    let cast = cast();
    let mut space = Space::new(&cast);
    let header = space.setting_header(space.member);
    let kept = space.sign(2, None, unreadable_setting(), header);
    let next = space.history.control(0, None, rename_space());
    space.assert_passed(
        kept,
        next,
        &no_effect(ScopedRejectReason::UnknownToThisBuild),
    );
}

#[test]
fn a_setting_in_a_channels_scope_is_kept_without_effect() {
    let cast = cast();
    let mut space = Space::new(&cast);
    let channel = space.channel;
    let header = Space::bare_header(space.member);
    let kept = space.sign(2, Some(channel), setting(true), header);
    let next = space.history.control(0, Some(channel), rename_channel());
    space.assert_passed(
        kept,
        next,
        &no_effect(ScopedRejectReason::UnknownToThisBuild),
    );
}

#[test]
fn a_setting_whose_header_does_not_write_it_is_kept_without_effect() {
    let cast = cast();
    let mut space = Space::new(&cast);
    let header = Space::bare_header(space.member);
    let kept = space.sign(2, None, setting(true), header);
    let next = space.history.control(0, None, rename_space());
    space.assert_passed(
        kept,
        next,
        &no_effect(ScopedRejectReason::UnknownToThisBuild),
    );
}

/// 0.0.2 does not know the setting's field either, so it stores a record of a
/// kind it does know that also names the field, here a rename reading it.
#[test]
fn a_rename_naming_the_setting_is_kept_without_effect() {
    let cast = cast();
    let mut space = Space::new(&cast);
    let header = GovernanceHeader {
        writes: BoundedVec::new(vec![SubjectWrite {
            subject: SubjectKey::SpaceField(SpaceField::Name),
            supersedes: BoundedVec::new(vec![]).unwrap(),
        }])
        .unwrap(),
        reads: BoundedVec::new(vec![SubjectRead {
            subject: SubjectKey::SpaceField(SpaceField::PersonalSounds),
            seen: BoundedVec::new(vec![]).unwrap(),
        }])
        .unwrap(),
        ..Space::bare_header(space.member)
    };
    let kept = space.sign(2, None, rename_space(), header);
    let next = space.history.control(0, None, rename_space());
    space.assert_passed(
        kept,
        next,
        &no_effect(ScopedRejectReason::UnknownToThisBuild),
    );
}

/// A kind this build does not know stands for how 0.0.2 sees the setting:
/// whoever signs it, this build stores the one exactly when it stores the
/// other.
#[test]
fn a_setting_is_stored_exactly_when_an_unknown_kind_is() {
    let cast = cast_with_fourth();
    for (author, name) in [
        (0, "owner"),
        (2, "member"),
        (4, "kicked member"),
        (5, "stranger"),
    ] {
        let stored = |control: RoomScopedControlAction| {
            let mut space = Space::new(&cast);
            let authority = match author {
                2 => space.member,
                4 => space.kicked,
                _ => space.history.story.genesis,
            };
            let header = space.setting_header(authority);
            let id = space.sign(author, None, control, header);
            verdict(&space.history.evaluator, id).is_admitted()
        };
        assert_eq!(
            stored(setting(true)),
            stored(unknown_control(100)),
            "{name}"
        );
    }
}

/// Eight members without `manage_sounds` each sign a setting that replaces
/// nothing, later than the owner's. A sound manager who holds them all still
/// replaces the setting that stands: what it signs is what the Space does.
#[test]
fn a_sound_manager_replaces_the_standing_setting_past_ones_without_effect() {
    let mut cast = cast_with_fourth();
    let crowd = cast.len()..cast.len() + GOVERNANCE_NAMED_IDS;
    for author in crowd.clone() {
        let seed = u8::try_from(0x60 + author).unwrap();
        cast.push(Author {
            key: DeviceKeyBundle::generate(1, &mut Entropy(seed)).unwrap(),
            account: AccountId::from_bytes([seed; 32]),
            manifest: ManifestId::from_bytes([seed; 32]),
        });
    }
    let mut space = Space::new(&cast);
    let role = space
        .history
        .control(0, None, role_control(RoomPermissions::MANAGE_SOUNDS));
    let assign = assign_control(role, MEMBER, space.member);
    space.history.control(0, None, assign);
    let standing = space.history.control(0, None, setting(true));
    let mut last = standing;
    let mut memberships = Vec::new();
    for author in crowd {
        let invite = invite_control(&mut space.history, cast[author].account);
        space.history.parents = Some(vec![last]);
        let invite = space.history.control(0, None, invite);
        let accept = accept_control(&space.history, author, invite);
        space.history.parents = Some(vec![invite]);
        last = space.history.control(author, None, accept);
        memberships.push((author, last));
    }
    for (author, membership) in memberships {
        let header = GovernanceHeader {
            writes: BoundedVec::new(vec![SubjectWrite {
                subject: SubjectKey::SpaceField(SpaceField::PersonalSounds),
                supersedes: BoundedVec::new(vec![]).unwrap(),
            }])
            .unwrap(),
            ..Space::bare_header(membership)
        };
        let ignored = space.sign(author, None, setting(false), header);
        assert_eq!(
            verdict(&space.history.evaluator, ignored),
            no_effect(ScopedRejectReason::SoundPermissionDenied)
        );
        last = ignored;
    }
    assert!(space.history.evaluator.state().personal_sounds_allowed());

    space.history.parents = Some(vec![last]);
    let off = space.history.control(2, None, setting(false));
    let signed = space.history.inputs().pop().unwrap().header;
    let named = signed.writes.as_slice()[0].supersedes.as_slice();
    assert_eq!(named.len(), GOVERNANCE_NAMED_IDS);
    assert!(named.contains(&standing), "the standing setting is named");
    let inputs = space.history.inputs();
    let mut reversed = inputs.clone();
    reversed.reverse();
    for evaluator in [evaluate(&inputs), evaluate(&reversed)] {
        assert_eq!(verdict(&evaluator, off), GovernanceVerdict::Effective);
        assert!(!evaluator.state().personal_sounds_allowed());
    }
}

/// A setting whose header names the checkpoint subject is no checkpoint: it
/// is kept without effect and delays the account's first one by nothing.
#[test]
fn a_setting_naming_the_checkpoint_subject_delays_no_checkpoint() {
    let cast = cast();
    let mut space = Space::new(&cast);
    let mut invites = 0_u64;
    while space
        .history
        .evaluator
        .checkpoint_due(None, OWNER)
        .is_none()
    {
        assert!(invites < GOVERNANCE_CHECKPOINT_DUE_RECORDS, "never due");
        invites += 1;
        let mut target = [0xc7; 32];
        target[..8].copy_from_slice(&invites.to_be_bytes());
        let invite = invite_control(&mut space.history, AccountId::from_bytes(target));
        space.history.control(0, None, invite);
    }
    let header = GovernanceHeader {
        writes: BoundedVec::new(vec![SubjectWrite {
            subject: SubjectKey::SpaceField(SpaceField::Checkpoint),
            supersedes: BoundedVec::new(vec![]).unwrap(),
        }])
        .unwrap(),
        ..Space::bare_header(space.history.story.genesis)
    };
    let mislabelled = space.sign(0, None, setting(true), header);
    assert_eq!(
        verdict(&space.history.evaluator, mislabelled),
        no_effect(ScopedRejectReason::UnknownToThisBuild)
    );
    assert_eq!(
        space.history.evaluator.checkpoint_due(None, OWNER),
        Some(None)
    );
}
