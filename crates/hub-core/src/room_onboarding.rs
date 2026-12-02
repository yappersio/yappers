//! Space onboarding (docs/design/space-onboarding.md): the Space's welcome,
//! rules and questions, and a member's acceptance of them.
//!
//! - `ONBOARDING_SET` (Space scope, `manage_space`): one latest-state record,
//!   the subject `SPACE_FIELD(onboarding)`. It carries everything a member
//!   sees in the flow, the roles a member may give itself
//!   (`self_roles`, "self-assignable"), the version a member must have
//!   accepted (`required_version`) and the join time from which members are
//!   asked (`applies_from_ms`): a member whose membership began before it is
//!   never gated, so turning onboarding on never locks existing members out,
//!   and "ask everyone again" is `applies_from_ms` 0 with a raised version.
//! - `ONBOARDING_ACCEPTED` (Space scope, the member itself): one latest-state
//!   record per membership incarnation, the subject `ONBOARDED(incarnation)`,
//!   naming the version accepted. A rejoin is a new incarnation, so it
//!   onboards again; every device of the account shares it.
//!
//! A member's chosen roles are ordinary `ROLE_ASSIGNED` records it authors
//! for itself, valid only for a role the onboarding in force lists in
//! `self_roles` (and whose permissions stay within
//! [`ONBOARDING_SELF_ROLE_PERMISSIONS`]).
//!
//! Both kinds are critical (odd codes): they change what content counts.
use crate::codec::canonical_body;
use crate::{
    bounded::{BoundedString, BoundedVec},
    codec::{CanonicalShapeError, OpaqueExtensions},
    ids::RoomOperationId,
    limits::SMALL_EXTENSION_BYTES,
    room_permissions::RoomPermissions,
    wire::WireVersion,
};
use serde::{Deserialize, Serialize};

pub const ONBOARDING_SET_KIND_CODE: u16 = 73;
pub const ONBOARDING_ACCEPTED_KIND_CODE: u16 = 75;

/// The longest welcome text, in bytes.
pub const ONBOARDING_WELCOME_BYTES: usize = 1_000;
/// The most rules.
pub const ONBOARDING_RULES: usize = 10;
/// The longest rule, in bytes.
pub const ONBOARDING_RULE_BYTES: usize = 300;
/// The most questions.
pub const ONBOARDING_QUESTIONS: usize = 4;
/// The longest question title, in bytes.
pub const ONBOARDING_QUESTION_BYTES: usize = 120;
/// The most options of one question.
pub const ONBOARDING_OPTIONS: usize = 8;
/// The longest option label, in bytes.
pub const ONBOARDING_OPTION_BYTES: usize = 60;
/// The most self-assignable roles; an option names them by a bit each.
pub const ONBOARDING_SELF_ROLES: usize = 16;

/// The permissions a self-assignable role may carry: taking part, never
/// managing or moderating. A role with more is never self-assigned.
pub const ONBOARDING_SELF_ROLE_PERMISSIONS: RoomPermissions = RoomPermissions::VIEW_CHANNEL
    .union(RoomPermissions::SEND_MESSAGE)
    .union(RoomPermissions::JOIN_VOICE)
    .union(RoomPermissions::SPEAK)
    .union(RoomPermissions::ADD_REACTIONS)
    .union(RoomPermissions::ATTACH_FILES)
    .union(RoomPermissions::STREAM)
    .union(RoomPermissions::USE_SOUNDBOARD)
    .union(RoomPermissions::CREATE_THREADS)
    .union(RoomPermissions::SEND_IN_THREADS);

const OPTION_BYTES: usize = 1 + ONBOARDING_OPTION_BYTES + 3;
const QUESTION_BYTES: usize =
    2 + ONBOARDING_QUESTION_BYTES + 1 + 1 + 1 + ONBOARDING_OPTIONS * OPTION_BYTES;
/// Version byte, the flag, a `u32` and a `u64` varint, the welcome, the
/// rules, the questions and the self-assignable roles.
pub const ONBOARDING_SET_ACTION_BYTES: usize = 1
    + 1
    + 5
    + 10
    + (2 + ONBOARDING_WELCOME_BYTES)
    + 1
    + ONBOARDING_RULES * (2 + ONBOARDING_RULE_BYTES)
    + 1
    + ONBOARDING_QUESTIONS * QUESTION_BYTES
    + 1
    + ONBOARDING_SELF_ROLES * 32
    + SMALL_EXTENSION_BYTES;
/// Version byte, the incarnation, a `u32` varint and the extension region.
pub const ONBOARDING_ACCEPTED_ACTION_BYTES: usize = 1 + 32 + 5 + SMALL_EXTENSION_BYTES;
const _: () = assert!(
    ONBOARDING_SET_ACTION_BYTES <= crate::limits::ROOM_SCOPED_CONTROL_BODY_BYTES
        && ONBOARDING_SELF_ROLES <= 16
);

/// One answer of a question: its label and the self-assignable roles it
/// gives, one bit per index into the record's `self_roles`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomOnboardingOption {
    pub label: BoundedString<ONBOARDING_OPTION_BYTES>,
    pub roles: u16,
}

/// One question of the flow: single or multiple choice, required or not.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomOnboardingQuestion {
    pub title: BoundedString<ONBOARDING_QUESTION_BYTES>,
    pub multiple: bool,
    pub required: bool,
    pub options: BoundedVec<RoomOnboardingOption, ONBOARDING_OPTIONS>,
}

/// `ONBOARDING_SET`, in the Space scope (see the module doc).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomOnboardingSetAction {
    pub version: WireVersion,
    pub enabled: bool,
    /// The version an acceptance must name at least.
    pub required_version: u32,
    /// Members whose membership began before this signed time are not asked;
    /// 0 asks everyone.
    pub applies_from_ms: u64,
    pub welcome: BoundedString<ONBOARDING_WELCOME_BYTES>,
    pub rules: BoundedVec<BoundedString<ONBOARDING_RULE_BYTES>, ONBOARDING_RULES>,
    pub questions: BoundedVec<RoomOnboardingQuestion, ONBOARDING_QUESTIONS>,
    /// The roles a member may give itself, ascending `ROLE_DEFINED` ids.
    pub self_roles: BoundedVec<RoomOperationId, ONBOARDING_SELF_ROLES>,
    pub ext: OpaqueExtensions,
}

fn clean(text: &str, allow_newlines: bool) -> bool {
    text.trim() == text
        && !text
            .chars()
            .any(|c| c.is_control() && !(allow_newlines && c == '\n'))
}

impl RoomOnboardingSetAction {
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        let invalid = |what| Err(CanonicalShapeError::new(what));
        if self.required_version == 0 {
            return invalid("onboarding version is zero");
        }
        if !clean(self.welcome.as_str(), true) {
            return invalid("onboarding welcome is not clean text");
        }
        for rule in self.rules.as_slice() {
            if rule.as_str().is_empty() || !clean(rule.as_str(), true) {
                return invalid("onboarding rule is empty or not clean text");
            }
        }
        let roles = self.self_roles.as_slice();
        if roles.iter().any(|id| id.as_bytes() == &[0; 32])
            || roles.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return invalid("onboarding roles are zero or not ascending");
        }
        let known = if roles.len() >= 16 {
            u16::MAX
        } else {
            (1_u16 << roles.len()) - 1
        };
        for question in self.questions.as_slice() {
            if question.title.as_str().is_empty() || !clean(question.title.as_str(), false) {
                return invalid("onboarding question is empty or not clean text");
            }
            if question.options.is_empty() {
                return invalid("onboarding question has no options");
            }
            for option in question.options.as_slice() {
                if option.label.as_str().is_empty() || !clean(option.label.as_str(), false) {
                    return invalid("onboarding option is empty or not clean text");
                }
                if option.roles & !known != 0 {
                    return invalid("onboarding option names an unknown role");
                }
            }
        }
        Ok(())
    }

    /// The self-assignable roles `option` of `question` gives, in record
    /// order; empty for an index out of range.
    #[must_use]
    pub fn option_roles(&self, question: usize, option: usize) -> Vec<RoomOperationId> {
        let Some(option) = self
            .questions
            .as_slice()
            .get(question)
            .and_then(|question| question.options.as_slice().get(option))
        else {
            return Vec::new();
        };
        self.self_roles
            .as_slice()
            .iter()
            .enumerate()
            .filter(|(index, _)| option.roles & (1 << index) != 0)
            .map(|(_, role)| *role)
            .collect()
    }

    /// Whether `role_id` is self-assignable under this record.
    #[must_use]
    pub fn self_assignable(&self, role_id: RoomOperationId) -> bool {
        self.self_roles.as_slice().binary_search(&role_id).is_ok()
    }
}

/// `ONBOARDING_ACCEPTED`, in the Space scope, by the member itself: its
/// membership incarnation `membership_operation_id` accepted the onboarding
/// of `accepted_version`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomOnboardingAcceptedAction {
    pub version: WireVersion,
    pub membership_operation_id: RoomOperationId,
    pub accepted_version: u32,
    pub ext: OpaqueExtensions,
}

impl RoomOnboardingAcceptedAction {
    pub fn validate_shape(&self) -> Result<(), CanonicalShapeError> {
        if self.membership_operation_id.as_bytes() == &[0; 32] {
            return Err(CanonicalShapeError::new("onboarding incarnation is zero"));
        }
        if self.accepted_version == 0 {
            return Err(CanonicalShapeError::new(
                "accepted onboarding version is zero",
            ));
        }
        Ok(())
    }
}

canonical_body!(
    RoomOnboardingSetAction,
    "room-onboarding-set-action-v1",
    ONBOARDING_SET_ACTION_BYTES,
    RoomOnboardingSetAction::validate_shape => std::convert::identity;
    ext = SMALL_EXTENSION_BYTES
);
canonical_body!(
    RoomOnboardingAcceptedAction,
    "room-onboarding-accepted-action-v1",
    ONBOARDING_ACCEPTED_ACTION_BYTES,
    RoomOnboardingAcceptedAction::validate_shape => std::convert::identity;
    ext = SMALL_EXTENSION_BYTES
);
