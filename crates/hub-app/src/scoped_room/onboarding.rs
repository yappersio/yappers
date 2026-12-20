//! Space onboarding (docs/design/space-onboarding.md) as an honest client
//! authors and reads it.
//!
//! **Admin side.** [`ScopedRoomUseCases::set_onboarding`] authors one
//! `ONBOARDING_SET` (`manage_space`) from a [`ScopedOnboardingDraft`]: the
//! welcome, the rules and the questions, each option naming the roles it
//! gives. Every role an option names becomes self-assignable; one carrying
//! more than [`ONBOARDING_SELF_ROLE_PERMISSIONS`] is refused. The version and
//! the join time the gate asks from follow the previous record:
//!
//! - turning onboarding on (from off or none) asks members who join from now
//!   (`applies_from_ms` = now): existing members are never locked out;
//! - an edit keeps both, so nobody is asked again;
//! - "ask everyone again" raises the required version and asks every member
//!   (`applies_from_ms` 0);
//! - turning it off lifts the gate at once.
//!
//! **Member side.** [`ScopedRoomUseCases::onboarding_status`] says whether
//! the local account is held, which the desktop answers with the full-screen
//! flow, and [`ScopedRoomUseCases::accept_onboarding`] authors the account's
//! `ONBOARDING_ACCEPTED` for its current membership and one `ROLE_ASSIGNED`
//! per chosen role it does not hold yet, in one batch. Every device of the
//! account reads the acceptance, so the gate lifts on all of them; a rejoin
//! is a new membership, which onboards again.
//!
//! **Gate.** A held member's messages have no effect on any device
//! (`ModerationCover::OnboardingPending`), and its reactions, votes, voice,
//! app writes and soundboard plays are refused as a timeout's are
//! (`member_moderation::timed_out_until`). Reading is gated by the desktop
//! only: a member holds the channel keys.
//!
//! [`ONBOARDING_SELF_ROLE_PERMISSIONS`]: hub_core::room_onboarding::ONBOARDING_SELF_ROLE_PERMISSIONS

use std::{collections::BTreeMap, sync::PoisonError};

use hub_core::{
    bounded::{BoundedString, BoundedVec},
    ids::{RoomId, RoomOperationId},
    room_onboarding::{
        ONBOARDING_SELF_ROLE_PERMISSIONS, ONBOARDING_SELF_ROLES, RoomOnboardingAcceptedAction,
        RoomOnboardingOption, RoomOnboardingQuestion, RoomOnboardingSetAction,
    },
    room_permissions::RoomPermissions,
    room_scoped_control::{RoomRoleAssignedAction, RoomScopedControlAction},
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_room::ScopedRejectReason;

use super::{ScopedRoomError, ScopedRoomUseCases, authoring, governance, projection};
use crate::StateInvalidationScope;

/// One answer of a question as the editor writes it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScopedOnboardingOption {
    pub label: String,
    /// The roles the answer gives; each becomes self-assignable.
    pub role_ids: Vec<RoomOperationId>,
}

/// One question as the editor writes it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScopedOnboardingQuestion {
    pub title: String,
    pub multiple: bool,
    pub required: bool,
    pub options: Vec<ScopedOnboardingOption>,
}

/// What the admin saves.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScopedOnboardingDraft {
    pub enabled: bool,
    pub welcome: String,
    pub rules: Vec<String>,
    pub questions: Vec<ScopedOnboardingQuestion>,
    /// Raise the required version and ask every member again.
    pub ask_everyone_again: bool,
}

/// The Space's current onboarding, as the flow and the editor show it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedOnboarding {
    pub operation_id: RoomOperationId,
    pub enabled: bool,
    pub required_version: u32,
    pub applies_from_ms: u64,
    pub welcome: String,
    pub rules: Vec<String>,
    pub questions: Vec<ScopedOnboardingQuestion>,
}

/// The local account's view of a Space's onboarding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedOnboardingStatus {
    /// The current record, on or off; `None` while the Space never set one.
    pub onboarding: Option<ScopedOnboarding>,
    /// Whether the gate holds the local account now: the desktop shows the
    /// flow before the channel view.
    pub pending: bool,
    /// The highest version the local membership accepted.
    pub accepted_version: Option<u32>,
    /// Whether the local account may edit the onboarding (`manage_space`).
    pub can_manage: bool,
}

/// The honest inviter's refusal: a member the onboarding gate holds mints
/// no invite or join link. This check is the only thing that stops it: the
/// governance rules, the same as 0.0.2's, count both once signed. Changing
/// that changes who is a member of existing Spaces, so it needs a way for
/// devices of both builds to agree first.
pub(super) fn refuse_held(
    state: &hub_room::GovernanceState,
    account_id: hub_core::ids::AccountId,
    now_ms: u64,
) -> Result<(), ScopedRoomError> {
    #[cfg(test)]
    if super::pacing::MODIFIED_CLIENT.with(std::cell::Cell::get) {
        return Ok(());
    }
    if state.onboarding_pending(account_id, now_ms) {
        return Err(ScopedRoomError::Rejected(
            ScopedRejectReason::OnboardingPending,
        ));
    }
    Ok(())
}

fn text<const N: usize>(value: &str) -> Result<BoundedString<N>, ScopedRoomError> {
    Ok(BoundedString::new(value.trim().to_owned())?)
}

/// The record `draft` makes, given the previous one, signed at `now_ms`.
fn onboarding_action(
    draft: &ScopedOnboardingDraft,
    previous: Option<&RoomOnboardingSetAction>,
    now_ms: u64,
) -> Result<RoomOnboardingSetAction, ScopedRoomError> {
    let mut self_roles: Vec<RoomOperationId> = draft
        .questions
        .iter()
        .flat_map(|question| question.options.iter())
        .flat_map(|option| option.role_ids.iter().copied())
        .collect();
    self_roles.sort_unstable();
    self_roles.dedup();
    if self_roles.len() > ONBOARDING_SELF_ROLES {
        return Err(ScopedRoomError::Limit(
            hub_core::bounded::LimitError::Items {
                actual: self_roles.len(),
                limit: ONBOARDING_SELF_ROLES,
            },
        ));
    }
    let bit = |role: &RoomOperationId| {
        self_roles
            .binary_search(role)
            .map_or(0, |index| 1_u16 << index)
    };
    let mut questions = Vec::with_capacity(draft.questions.len());
    for question in &draft.questions {
        let mut options = Vec::with_capacity(question.options.len());
        for option in &question.options {
            options.push(RoomOnboardingOption {
                label: text(&option.label)?,
                roles: option
                    .role_ids
                    .iter()
                    .map(bit)
                    .fold(0, |all, one| all | one),
            });
        }
        questions.push(RoomOnboardingQuestion {
            title: text(&question.title)?,
            multiple: question.multiple,
            required: question.required,
            options: BoundedVec::new(options)?,
        });
    }
    let rules = draft
        .rules
        .iter()
        .map(|rule| rule.trim())
        .filter(|rule| !rule.is_empty())
        .map(text)
        .collect::<Result<Vec<_>, _>>()?;
    let (required_version, applies_from_ms) = match previous {
        None if draft.ask_everyone_again => (1, 0),
        None => (1, now_ms),
        Some(previous) if draft.ask_everyone_again => {
            (previous.required_version.saturating_add(1), 0)
        }
        Some(previous) if previous.enabled => (previous.required_version, previous.applies_from_ms),
        // Turned on again: only members who join from now are asked.
        Some(previous) => (previous.required_version, now_ms),
    };
    let action = RoomOnboardingSetAction {
        version: WireVersion::new(),
        enabled: draft.enabled,
        required_version,
        applies_from_ms,
        welcome: text(&draft.welcome)?,
        rules: BoundedVec::new(rules)?,
        questions: BoundedVec::new(questions)?,
        self_roles: BoundedVec::new(self_roles)?,
        ext: Default::default(),
    };
    action
        .validate_shape()
        .map_err(|_| ScopedRoomError::OnboardingInvalid)?;
    Ok(action)
}

/// The roles `answers` give under `set` (see
/// [`ScopedRoomUseCases::accept_onboarding`]), sorted and unique; refused
/// for answers the questions do not take.
fn answer_roles(
    set: &RoomOnboardingSetAction,
    answers: &[Vec<u16>],
) -> Result<Vec<RoomOperationId>, ScopedRoomError> {
    let questions = set.questions.as_slice();
    if answers.len() > questions.len() {
        return Err(ScopedRoomError::OnboardingInvalid);
    }
    let mut roles = Vec::new();
    for (index, question) in questions.iter().enumerate() {
        let chosen: &[u16] = answers.get(index).map_or(&[], Vec::as_slice);
        let mut seen = std::collections::BTreeSet::new();
        let bad_option = chosen
            .iter()
            .any(|option| usize::from(*option) >= question.options.len() || !seen.insert(*option));
        if bad_option
            || (!question.multiple && chosen.len() > 1)
            || (question.required && chosen.is_empty())
        {
            return Err(ScopedRoomError::OnboardingInvalid);
        }
        for option in chosen {
            roles.extend(set.option_roles(index, usize::from(*option)));
        }
    }
    roles.sort_unstable();
    roles.dedup();
    Ok(roles)
}

/// `set` as the flow and the editor show it.
fn onboarding_view(
    operation_id: RoomOperationId,
    set: &RoomOnboardingSetAction,
) -> ScopedOnboarding {
    let questions = set
        .questions
        .as_slice()
        .iter()
        .enumerate()
        .map(|(question_index, question)| ScopedOnboardingQuestion {
            title: question.title.as_str().to_owned(),
            multiple: question.multiple,
            required: question.required,
            options: question
                .options
                .as_slice()
                .iter()
                .enumerate()
                .map(|(option_index, option)| ScopedOnboardingOption {
                    label: option.label.as_str().to_owned(),
                    role_ids: set.option_roles(question_index, option_index),
                })
                .collect(),
        })
        .collect();
    ScopedOnboarding {
        operation_id,
        enabled: set.enabled,
        required_version: set.required_version,
        applies_from_ms: set.applies_from_ms,
        welcome: set.welcome.as_str().to_owned(),
        rules: set
            .rules
            .as_slice()
            .iter()
            .map(|rule| rule.as_str().to_owned())
            .collect(),
        questions,
    }
}

impl ScopedRoomUseCases {
    /// The local account's view of `room_id`'s onboarding at `now_ms`.
    pub fn onboarding_status(
        &self,
        room_id: RoomId,
        now_ms: u64,
    ) -> Result<ScopedOnboardingStatus, ScopedRoomError> {
        let account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        let accepted_version = state.membership(account_id).and_then(|membership| {
            state
                .moderation()
                .onboarding_acceptances(membership)
                .iter()
                .map(|acceptance| acceptance.accepted_version)
                .max()
        });
        Ok(ScopedOnboardingStatus {
            onboarding: state
                .onboarding()
                .map(|(operation_id, set)| onboarding_view(operation_id, set)),
            pending: state.onboarding_pending(account_id, now_ms),
            accepted_version,
            can_manage: state
                .permission_of(account_id)
                .is_some_and(|held| held.contains(RoomPermissions::MANAGE_SPACE)),
        })
    }

    /// Saves `room_id`'s onboarding from `draft` (see the module doc):
    /// refused without `manage_space`, for a role that is not a standing
    /// role of the Space or carries more than taking part, and for a draft
    /// past the record's bounds. Returns the record's operation id.
    pub fn set_onboarding(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        draft: &ScopedOnboardingDraft,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if !state
            .permission_of(account_id)
            .is_some_and(|held| held.contains(RoomPermissions::MANAGE_SPACE))
        {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::OnboardingPermissionDenied,
            ));
        }
        let action = onboarding_action(draft, state.onboarding().map(|(_, set)| set), now_ms)?;
        // Offering a role is granting it (hostile audit of land/c2): the
        // author needs `manage_roles` and every bit the role carries, its
        // override allows included, and `manage_channels` for a role an access
        // grant names, as the governance rule asks.
        let held = state
            .permission_of(account_id)
            .unwrap_or(RoomPermissions::NONE);
        let mut granted = RoomPermissions::NONE;
        for role_id in action.self_roles.as_slice() {
            let Some(role) = state.role(*role_id) else {
                return Err(ScopedRoomError::OnboardingInvalid);
            };
            let (allow, access) = state.role_channel_extras(*role_id);
            if !ONBOARDING_SELF_ROLE_PERMISSIONS.contains(role.permissions.union(allow)) {
                return Err(ScopedRoomError::OnboardingInvalid);
            }
            granted = granted.union(role.permissions).union(allow);
            if access {
                granted = granted.union(RoomPermissions::MANAGE_CHANNELS);
            }
        }
        if !action.self_roles.as_slice().is_empty() {
            if !held.contains(RoomPermissions::MANAGE_ROLES) {
                return Err(ScopedRoomError::Rejected(
                    ScopedRejectReason::RolePermissionDenied,
                ));
            }
            if !held.contains(granted) {
                return Err(ScopedRoomError::Rejected(
                    ScopedRejectReason::RoleGrantExceedsAuthor,
                ));
            }
        }
        let control = RoomScopedControlAction::onboarding_set(&action)?;
        self.author_space_setting(
            device,
            room_id,
            &control,
            self.onboarding_invalidations(room_id)?,
            now_ms,
        )
    }

    /// Accepts `room_id`'s current onboarding of `accepted_version` for the
    /// local account's current membership with `answers`: for each
    /// question, in order, the chosen option indexes. The roles the chosen
    /// options give are self-assigned in the same batch. Refused with
    /// [`ScopedRoomError::OnboardingChanged`] when the onboarding is off or
    /// asks a newer version than the one shown, and with
    /// [`ScopedRoomError::OnboardingInvalid`] for answers the questions do
    /// not take: more answers than questions, an index out of range or
    /// repeated, more than one answer to a single-choice question, none to a
    /// required one, or a role that is gone or carries more than taking
    /// part. A membership that already accepted this version writes no
    /// second acceptance. Returns the acceptance's operation id, or the
    /// earlier one's.
    pub fn accept_onboarding(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        accepted_version: u32,
        answers: &[Vec<u16>],
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        self.author_acceptance(device, room_id, accepted_version, Some(answers), now_ms)
    }

    /// [`Self::accept_onboarding`]'s body; `None` answers (a bot's host)
    /// accept with no role and skip the required questions.
    fn author_acceptance(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        accepted_version: u32,
        answers: Option<&[Vec<u16>]>,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        super::channel_settings::require_live_space(&state)?;
        let membership = state
            .membership(account_id)
            .ok_or(ScopedRoomError::OnboardingChanged)?;
        let Some((_, onboarding)) = state.onboarding() else {
            return Err(ScopedRoomError::OnboardingChanged);
        };
        // An acceptance names exactly the version asked: an older one does
        // not finish it, and one past it has no effect (hostile audit of
        // land/c2).
        if !onboarding.enabled || accepted_version != onboarding.required_version {
            return Err(ScopedRoomError::OnboardingChanged);
        }
        let roles = match answers {
            Some(answers) => answer_roles(onboarding, answers)?,
            None => Vec::new(),
        };
        for role_id in &roles {
            let allowed = state.role(*role_id).is_some_and(|role| {
                ONBOARDING_SELF_ROLE_PERMISSIONS.contains(
                    role.permissions
                        .union(state.role_channel_extras(*role_id).0),
                )
            });
            if !allowed {
                return Err(ScopedRoomError::OnboardingInvalid);
            }
        }
        // One acceptance per version: a membership that accepted this one
        // (or a later one) writes no second record.
        let earlier = state
            .moderation()
            .onboarding_acceptances(membership)
            .iter()
            .filter(|acceptance| acceptance.accepted_version >= accepted_version)
            .map(|acceptance| acceptance.operation_id)
            .next_back();
        let held = state.member_roles(account_id);
        let mut controls = Vec::new();
        if earlier.is_none() {
            controls.push(RoomScopedControlAction::onboarding_accepted(
                &RoomOnboardingAcceptedAction {
                    version: WireVersion::new(),
                    membership_operation_id: membership,
                    accepted_version,
                    ext: Default::default(),
                },
            )?);
        }
        for role_id in roles.into_iter().filter(|role_id| !held.contains(role_id)) {
            controls.push(RoomScopedControlAction::role_assigned(
                &RoomRoleAssignedAction {
                    version: WireVersion::new(),
                    role_id,
                    subject_account_id: account_id,
                    subject_membership_operation_id: membership,
                    ext: Default::default(),
                },
            )?);
        }
        if controls.is_empty() {
            return earlier.ok_or(ScopedRoomError::OnboardingChanged);
        }
        let space = authoring::space_scope(room_id);
        let mut operations = Vec::with_capacity(controls.len());
        for control in &controls {
            let operation = governance::sign(
                &self.app,
                device,
                space,
                &local_authority,
                control,
                &operations,
                now_ms,
            )?;
            operations.push(operation);
        }
        let accepted = earlier.unwrap_or(operations[0].unsigned.operation_id);
        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        let mut invalidations = self.onboarding_invalidations(room_id)?;
        invalidations.push(StateInvalidationScope::SpaceRoles { room_id });
        invalidations.push(StateInvalidationScope::SpaceMember {
            room_id,
            account_id,
        });
        self.commit_operations(room_id, operations, Vec::new(), &authorities, invalidations)?;
        Ok(accepted)
    }

    /// A bot is never held (docs/design/space-onboarding.md): a bot's host
    /// accepts the current onboarding for it, with no role, whenever the
    /// gate holds it. `Ok(None)` when it is not held.
    pub fn accept_onboarding_as_bot(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        now_ms: u64,
    ) -> Result<Option<RoomOperationId>, ScopedRoomError> {
        let account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        if !state.onboarding_pending(account_id, now_ms) {
            return Ok(None);
        }
        let Some((_, onboarding)) = state.onboarding() else {
            return Ok(None);
        };
        let version = onboarding.required_version;
        drop(state);
        self.author_acceptance(device, room_id, version, None, now_ms)
            .map(Some)
    }

    /// The gate shows in the Space, every channel's composer and the member
    /// list.
    fn onboarding_invalidations(
        &self,
        room_id: RoomId,
    ) -> Result<Vec<StateInvalidationScope>, ScopedRoomError> {
        let mut invalidations = vec![StateInvalidationScope::Space { room_id }];
        invalidations.extend(
            projection::known_channel_ids(&self.app, room_id)?
                .into_iter()
                .map(|channel_id| StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id,
                }),
        );
        Ok(invalidations)
    }
}
