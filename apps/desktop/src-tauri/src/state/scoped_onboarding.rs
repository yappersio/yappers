//! Space onboarding (docs/design/space-onboarding.md): the desktop commands'
//! state methods -- the local account's view of a Space's onboarding, the
//! admin's save, the member's acceptance, and a bot host's acceptance for its
//! bot. Reuses `scoped_spaces.rs`'s id parsers and error mapping and
//! `scoped_moderation.rs`'s write order.

use hub_app::{
    ScopedOnboarding, ScopedOnboardingDraft, ScopedOnboardingOption, ScopedOnboardingQuestion,
    ScopedOnboardingStatus,
};
use hub_core::ids::RoomId;
use serde::{Deserialize, Serialize};

use super::scoped_space_settings::ScopedOperationResponse;
use super::scoped_spaces::{
    map_scoped_room_error, parse_scoped_operation_id, parse_scoped_room_id,
};
use super::{DesktopState, DesktopStateError, encode_id, now_ms};

/// One answer of a question; `roleIds` are lowercase hex role ids.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedOnboardingOptionDto {
    pub label: String,
    pub role_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedOnboardingQuestionDto {
    pub title: String,
    pub multiple: bool,
    pub required: bool,
    pub options: Vec<ScopedOnboardingOptionDto>,
}

/// What the editor saves.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedOnboardingDraftInput {
    pub enabled: bool,
    pub welcome: String,
    pub rules: Vec<String>,
    pub questions: Vec<ScopedOnboardingQuestionDto>,
    pub ask_everyone_again: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedOnboardingDto {
    operation_id: String,
    enabled: bool,
    required_version: u32,
    applies_from_ms: u64,
    welcome: String,
    rules: Vec<String>,
    questions: Vec<ScopedOnboardingQuestionDto>,
}

/// Mirrors [`ScopedOnboardingStatus`].
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedOnboardingStatusResponse {
    onboarding: Option<ScopedOnboardingDto>,
    pending: bool,
    accepted_version: Option<u32>,
    can_manage: bool,
}

fn question_dto(question: ScopedOnboardingQuestion) -> ScopedOnboardingQuestionDto {
    ScopedOnboardingQuestionDto {
        title: question.title,
        multiple: question.multiple,
        required: question.required,
        options: question
            .options
            .into_iter()
            .map(|option| ScopedOnboardingOptionDto {
                label: option.label,
                role_ids: option
                    .role_ids
                    .iter()
                    .map(|role_id| encode_id(role_id.as_bytes()))
                    .collect(),
            })
            .collect(),
    }
}

fn onboarding_dto(onboarding: ScopedOnboarding) -> ScopedOnboardingDto {
    ScopedOnboardingDto {
        operation_id: encode_id(onboarding.operation_id.as_bytes()),
        enabled: onboarding.enabled,
        required_version: onboarding.required_version,
        applies_from_ms: onboarding.applies_from_ms,
        welcome: onboarding.welcome,
        rules: onboarding.rules,
        questions: onboarding.questions.into_iter().map(question_dto).collect(),
    }
}

fn status_response(status: ScopedOnboardingStatus) -> ScopedOnboardingStatusResponse {
    ScopedOnboardingStatusResponse {
        onboarding: status.onboarding.map(onboarding_dto),
        pending: status.pending,
        accepted_version: status.accepted_version,
        can_manage: status.can_manage,
    }
}

fn draft_of(input: ScopedOnboardingDraftInput) -> Result<ScopedOnboardingDraft, DesktopStateError> {
    let mut questions = Vec::with_capacity(input.questions.len());
    for question in input.questions {
        let mut options = Vec::with_capacity(question.options.len());
        for option in question.options {
            options.push(ScopedOnboardingOption {
                label: option.label,
                role_ids: option
                    .role_ids
                    .iter()
                    .map(|role_id| parse_scoped_operation_id(role_id))
                    .collect::<Result<_, _>>()?,
            });
        }
        questions.push(ScopedOnboardingQuestion {
            title: question.title,
            multiple: question.multiple,
            required: question.required,
            options,
        });
    }
    Ok(ScopedOnboardingDraft {
        enabled: input.enabled,
        welcome: input.welcome,
        rules: input.rules,
        questions,
        ask_everyone_again: input.ask_everyone_again,
    })
}

impl DesktopState {
    /// The local account's view of the Space's onboarding.
    pub async fn scoped_space_onboarding(
        &self,
        space_id: String,
    ) -> Result<ScopedOnboardingStatusResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let now = now_ms();
        let _operation = self.operations.read().await;
        self.ready_account()?;
        self.app
            .scoped_rooms()
            .onboarding_status(room_id, now)
            .map(status_response)
            .map_err(map_scoped_room_error)
    }

    /// Saves the Space's onboarding; needs `manage_space`.
    pub async fn scoped_set_space_onboarding(
        &self,
        space_id: String,
        draft: ScopedOnboardingDraftInput,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let draft = draft_of(draft)?;
        let scoped = self.app.scoped_rooms();
        self.scoped_moderation_write(move |device, now| {
            scoped.set_onboarding(device, room_id, &draft, now)
        })
        .await
    }

    /// Accepts the Space's onboarding of `accepted_version` with `answers`
    /// (for each question, the chosen option indexes); the chosen options'
    /// roles are self-assigned.
    pub async fn scoped_accept_space_onboarding(
        &self,
        space_id: String,
        accepted_version: u32,
        answers: Vec<Vec<u16>>,
    ) -> Result<ScopedOperationResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let scoped = self.app.scoped_rooms();
        self.scoped_moderation_write(move |device, now| {
            scoped.accept_onboarding(device, room_id, accepted_version, &answers, now)
        })
        .await
    }

    /// A join greeting may precede admission. Send the bot's signed card
    /// to the joined Space again once its own membership has landed.
    #[cfg(desktop)]
    pub(crate) async fn announce_joined_bot(&self, room_id: RoomId) {
        let scoped = self.app.scoped_rooms();
        if let Ok(device) = self
            .bind_device_for_read(
                DesktopStateError::DeviceUnlock,
                super::scoped_spaces::scoped_stale_binding,
            )
            .await
            && scoped
                .is_member(room_id, device.identity().account_id())
                .unwrap_or(false)
        {
            scoped.announce_member_profile_in(room_id, device.signing_device());
        }
    }

    /// A bot is never held by onboarding: its host accepts for it, with no
    /// role, whenever the gate holds it in `room_id`. Best effort; a refusal
    /// is logged and retried on the next change.
    pub async fn accept_space_onboarding_as_bot(&self, room_id: RoomId) {
        let now = now_ms();
        let pending = {
            let _operation = self.operations.read().await;
            self.app
                .scoped_rooms()
                .onboarding_status(room_id, now)
                .is_ok_and(|status| status.pending)
        };
        if !pending {
            return;
        }
        let scoped = self.app.scoped_rooms();
        let result = self
            .scoped_moderation_write(move |device, now| {
                scoped
                    .accept_onboarding_as_bot(device, room_id, now)?
                    .ok_or(hub_app::ScopedRoomError::OnboardingChanged)
            })
            .await;
        if let Err(error) = result {
            tracing::info!(?error, "bot onboarding: the acceptance was not authored");
        }
    }
}
