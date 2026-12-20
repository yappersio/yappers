//! `GOVERNANCE_RULES_VERSION` on both sides of a raise. Every record is
//! judged with the header its author drafted and signed.
use super::*;
use crate::governance::with_rules_version;

/// The records a checkpoint must lie above its account's last one.
const DUE: u32 = hub_core::limits::GOVERNANCE_CHECKPOINT_DUE_RECORDS as u32;
const VERSION: u16 = hub_core::room_scoped_control::GOVERNANCE_RULES_VERSION;

/// A Space whose owner invites strangers until a checkpoint is due.
struct Space<'a> {
    history: SignedPermissionStory<'a>,
    strangers: u32,
    last: RoomOperationId,
}

impl<'a> Space<'a> {
    fn new(cast: &'a [Author], seed: u64) -> Self {
        let history = SignedPermissionStory::new(cast, seed, member_bits());
        let last = history.story.genesis;
        Self {
            history,
            strangers: 0,
            last,
        }
    }

    /// Enough records of the owner for the next checkpoint. The first rests
    /// on every device's newest record.
    fn grow(&mut self) {
        for index in 0..DUE {
            self.strangers += 1;
            let mut target = [0xf7; 32];
            target[..4].copy_from_slice(&self.strangers.to_be_bytes());
            let builder = &mut self.history.story.builder;
            let control = RoomScopedControlAction::target_invite_created(&RoomTargetInviteAction {
                version: WireVersion::new(),
                target_account_id: AccountId::from_bytes(target),
                invite_nonce: builder.nonce(),
                expires_at_ms: default_room_target_invite_expiry(builder.clock()).unwrap(),
                ext: Default::default(),
            })
            .unwrap();
            self.history.parents = (index > 0).then(|| vec![self.last]);
            self.last = self.history.control(0, None, control);
        }
    }

    /// `author`'s checkpoint of `rules` over everything the Space holds,
    /// naming `previous`, with a wrong covered root when `forged`.
    fn checkpoint(
        &mut self,
        author: usize,
        rules: u16,
        previous: Option<RoomOperationId>,
        forged: bool,
    ) -> RoomOperationId {
        let space = self.history.story.space();
        let mut digest = self
            .history
            .evaluator
            .checkpoint_digest_at_naming(space, &[self.last], previous)
            .unwrap();
        if forged {
            digest.covered_root = [0x5a; 32];
        }
        let control = checkpoint_control_with_rules(&digest, previous, rules);
        self.history.parents = Some(vec![self.last]);
        self.last = self.history.control(author, None, control);
        self.last
    }

    /// The evaluators of devices that learn the signed records in another
    /// order each.
    fn devices(&self) -> Vec<GovernanceEvaluator> {
        let inputs = self.history.inputs();
        let mut reversed = inputs.clone();
        reversed.reverse();
        let mut rng = SplitMix64(u64::from(self.strangers));
        vec![
            evaluate(&inputs),
            evaluate(&reversed),
            evaluate_shuffled(&inputs, &mut rng),
        ]
    }

    /// Judges what the Space holds again, as a device does when it starts
    /// another build.
    fn restart(&mut self) {
        self.history.evaluator = evaluate(&self.history.inputs());
    }
}

/// One account on both sides of a raise: its device of the older version
/// wrote two checkpoints that had effect. Under the next version they have
/// none, and the account's first checkpoint of that version names no previous
/// one, as its very first did. It has effect and is the newest one verified.
/// The older ones still count toward what it is due above, and a second one
/// naming none repeats it.
#[test]
fn an_account_starts_its_checkpoints_again_after_a_rules_version_raise() {
    let cast = cast();
    let mut space = Space::new(&cast, 1_301);
    space.grow();
    let first = space.checkpoint(0, VERSION, None, false);
    space.grow();
    let second = space.checkpoint(0, VERSION, Some(first), false);
    for device in space.devices() {
        for checkpoint in [first, second] {
            assert_eq!(verdict(&device, checkpoint), GovernanceVerdict::Effective);
        }
    }
    with_rules_version(VERSION + 1, || {
        space.restart();
        for checkpoint in [first, second] {
            assert_eq!(
                verdict(&space.history.evaluator, checkpoint),
                no_effect(ScopedRejectReason::CheckpointRulesVersion)
            );
        }
        // Not due yet, though nothing of this version exists.
        assert_eq!(space.history.evaluator.checkpoint_due(None, OWNER), None);
        space.grow();
        assert_eq!(
            space.history.evaluator.checkpoint_due(None, OWNER),
            Some(None)
        );
        let again = space.checkpoint(0, VERSION + 1, None, false);
        for device in space.devices() {
            assert_eq!(verdict(&device, again), GovernanceVerdict::Effective);
            assert_eq!(
                device.newest_checkpoint(None).map(|(id, _)| id),
                Some(again)
            );
            assert_eq!(
                device.checkpoint_seen_kept(again),
                device.checkpoint_seen_pairwise(again)
            );
        }
        space.grow();
        assert_eq!(
            space.history.evaluator.checkpoint_due(None, OWNER),
            Some(Some(again))
        );
        let repeat = space.checkpoint(0, VERSION + 1, None, false);
        assert_eq!(
            verdict(&space.history.evaluator, repeat),
            no_effect(ScopedRejectReason::CheckpointNotLatest)
        );
    });
}

/// The account's other device already wrote a checkpoint of the next version.
/// One of this version naming the same previous one repeats it, as on 0.0.2:
/// it is stored without effect before its roots are read, right or wrong. So
/// what a 0.0.2 device signed on top of it has effect here too.
#[test]
fn a_checkpoint_after_one_of_a_newer_version_is_judged_as_by_0_0_2() {
    let cast = cast();
    for forged in [false, true] {
        let mut space = Space::new(&cast, 1_302);
        space.grow();
        let newer = space.checkpoint(0, VERSION + 1, None, false);
        space.grow();
        let late = space.checkpoint(0, VERSION, None, forged);
        let rename = RoomScopedControlAction::space_updated(
            &hub_core::room_scoped_control::RoomSpaceUpdatedAction {
                version: WireVersion::new(),
                name: Some(RoomName::new("Renamed".to_owned()).unwrap()),
                description: None,
                ext: Default::default(),
            },
        )
        .unwrap();
        let next = space.history.control(0, None, rename);
        for device in space.devices() {
            assert_eq!(
                verdict(&device, newer),
                no_effect(ScopedRejectReason::CheckpointRulesVersion)
            );
            assert_eq!(
                verdict(&device, late),
                no_effect(ScopedRejectReason::CheckpointNotLatest),
                "forged: {forged}"
            );
            assert_eq!(verdict(&device, next), GovernanceVerdict::Effective);
            assert_eq!(
                device.checkpoint_seen_kept(late),
                device.checkpoint_seen_pairwise(late)
            );
        }
    }
}

/// A checkpoint repeats an earlier one of its account and version even when
/// that one never had effect: a kicked member's, and then one it writes after
/// it joined again, neither naming a previous one. 0.0.2 judges it so.
#[test]
fn a_checkpoint_repeats_an_admitted_one_without_effect() {
    let cast = cast();
    let mut space = Space::new(&cast, 1_303);
    let member = space.history.join(2);
    let kick = RoomScopedControlAction::denial(&RoomScopedDenialAction {
        version: WireVersion::new(),
        kind: RoomScopedDenialKind::GRANT_REVOKED,
        subject_account_id: MEMBER,
        grant_operation_id: Some(member),
        ext: Default::default(),
    })
    .unwrap();
    space.history.control(0, None, kick);
    space.grow();
    // Its own device had not heard of the kick's effect on it.
    space.history.names = Some(Box::new(move |_| vec![member]));
    let first = space.checkpoint(2, VERSION, None, false);
    assert_eq!(
        verdict(&space.history.evaluator, first),
        no_effect(ScopedRejectReason::AfterDenialCutoff)
    );
    space.history.join(2);
    space.grow();
    assert_eq!(
        space.history.evaluator.checkpoint_due(None, MEMBER),
        Some(None)
    );
    let repeat = space.checkpoint(2, VERSION, None, false);
    for device in space.devices() {
        assert_eq!(
            verdict(&device, repeat),
            no_effect(ScopedRejectReason::CheckpointNotLatest)
        );
    }
}
