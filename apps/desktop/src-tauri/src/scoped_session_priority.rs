//! Unlinked B2 native adapter. Mount as a child of `state` after the app API lands:
//! `#[path = "scoped_session_priority.rs"] pub(crate) mod scoped_session_priority;`
//! This keeps the existing private operation-context guard authoritative.

use std::collections::BTreeSet;

use super::scoped_spaces::{
    parse_scoped_channel_id, parse_scoped_room_id, scoped_invalid_input, scoped_stale_binding,
};
use super::{DesktopState, DesktopStateError, LocalDeviceBinding, NetworkOperationContext};
#[cfg(feature = "gui")]
use crate::account_host::Active;
#[cfg(feature = "gui")]
use crate::command_error::CommandError;
use hub_app::{
    ScopedSessionNotificationLevel, ScopedSessionPriorityChannel, ScopedSessionPriorityChannelMute,
    ScopedSessionPriorityChoice, ScopedSessionPriorityChoiceDelta, ScopedSessionPriorityError,
    ScopedSessionPrioritySpaceMute, ScopedSessionPriorityUpdate,
};
use hub_core::ids::{RoomChannelId, RoomId};
use serde::{Deserialize, Serialize};

const MAX_CHOICES: usize = 256;
const MAX_SPACE_MUTES: usize = hub_core::sibling_wake::MAX_WAKE_MUTED_SPACES;
const MAX_CHANNEL_MUTES: usize = 512;

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum LevelInput {
    All,
    Mentions,
}

impl From<LevelInput> for ScopedSessionNotificationLevel {
    fn from(level: LevelInput) -> Self {
        match level {
            LevelInput::All => Self::All,
            LevelInput::Mentions => Self::Mentions,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ChoiceInput {
    space_id: String,
    level: LevelInput,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ChoiceDeltaInput {
    space_id: String,
    // Null removes an explicit override; omitting the field is not a removal.
    #[serde(deserialize_with = "required_nullable_level")]
    level: Option<LevelInput>,
}
fn required_nullable_level<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<LevelInput>, D::Error> {
    Option::deserialize(deserializer)
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ChannelInput {
    space_id: String,
    channel_id: String,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SpaceMuteInput {
    space_id: String,
    muted: bool,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ChannelMuteInput {
    space_id: String,
    channel_id: String,
    muted: bool,
}

#[derive(Debug, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "lowercase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum UpdateInput {
    Snapshot {
        choices: Vec<ChoiceInput>,
        muted_spaces: Vec<String>,
        muted_channels: Vec<ChannelInput>,
    },
    Delta {
        choices: Vec<ChoiceDeltaInput>,
        muted_spaces: Vec<SpaceMuteInput>,
        muted_channels: Vec<ChannelMuteInput>,
    },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScopedSessionPriorityInput {
    binding: LocalDeviceBinding,
    update: UpdateInput,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedSessionPriorityResponse {
    binding: LocalDeviceBinding,
}

fn room(value: &str) -> Result<RoomId, DesktopStateError> {
    let room = parse_scoped_room_id(value)?;
    if room.as_bytes() == &[0; 32] {
        return Err(scoped_invalid_input());
    }
    Ok(room)
}
fn channel(value: &str) -> Result<RoomChannelId, DesktopStateError> {
    let channel = parse_scoped_channel_id(value)?;
    if channel.as_bytes() == &[0; 32] {
        return Err(scoped_invalid_input());
    }
    Ok(channel)
}
fn bounded(lengths: (usize, usize, usize)) -> Result<(), DesktopStateError> {
    if lengths.0 > MAX_CHOICES || lengths.1 > MAX_SPACE_MUTES || lengths.2 > MAX_CHANNEL_MUTES {
        return Err(scoped_invalid_input());
    }
    Ok(())
}
fn unique<T: Ord>(seen: &mut BTreeSet<T>, key: T) -> Result<(), DesktopStateError> {
    if !seen.insert(key) {
        return Err(scoped_invalid_input());
    }
    Ok(())
}

impl UpdateInput {
    fn validated(self) -> Result<ScopedSessionPriorityUpdate, DesktopStateError> {
        let mut chosen = BTreeSet::new();
        let mut spaces = BTreeSet::new();
        let mut channels = BTreeSet::new();
        match self {
            Self::Snapshot {
                choices,
                muted_spaces,
                muted_channels,
            } => {
                bounded((choices.len(), muted_spaces.len(), muted_channels.len()))?;
                let choices = choices
                    .into_iter()
                    .map(|choice| {
                        let space_id = room(&choice.space_id)?;
                        unique(&mut chosen, space_id)?;
                        Ok(ScopedSessionPriorityChoice {
                            space_id,
                            level: choice.level.into(),
                        })
                    })
                    .collect::<Result<_, DesktopStateError>>()?;
                let muted_spaces = muted_spaces
                    .into_iter()
                    .map(|value| {
                        let space_id = room(&value)?;
                        unique(&mut spaces, space_id)?;
                        Ok(space_id)
                    })
                    .collect::<Result<_, DesktopStateError>>()?;
                let muted_channels = muted_channels
                    .into_iter()
                    .map(|item| {
                        let (space_id, channel_id) =
                            (room(&item.space_id)?, channel(&item.channel_id)?);
                        unique(&mut channels, (space_id, channel_id))?;
                        Ok(ScopedSessionPriorityChannel {
                            space_id,
                            channel_id,
                        })
                    })
                    .collect::<Result<_, DesktopStateError>>()?;
                Ok(ScopedSessionPriorityUpdate::Snapshot {
                    choices,
                    muted_spaces,
                    muted_channels,
                })
            }
            Self::Delta {
                choices,
                muted_spaces,
                muted_channels,
            } => {
                bounded((choices.len(), muted_spaces.len(), muted_channels.len()))?;
                let choices = choices
                    .into_iter()
                    .map(|choice| {
                        let space_id = room(&choice.space_id)?;
                        unique(&mut chosen, space_id)?;
                        Ok(ScopedSessionPriorityChoiceDelta {
                            space_id,
                            level: choice.level.map(Into::into),
                        })
                    })
                    .collect::<Result<_, DesktopStateError>>()?;
                let muted_spaces = muted_spaces
                    .into_iter()
                    .map(|item| {
                        let space_id = room(&item.space_id)?;
                        unique(&mut spaces, space_id)?;
                        Ok(ScopedSessionPrioritySpaceMute {
                            space_id,
                            muted: item.muted,
                        })
                    })
                    .collect::<Result<_, DesktopStateError>>()?;
                let muted_channels = muted_channels
                    .into_iter()
                    .map(|item| {
                        let (space_id, channel_id) =
                            (room(&item.space_id)?, channel(&item.channel_id)?);
                        unique(&mut channels, (space_id, channel_id))?;
                        Ok(ScopedSessionPriorityChannelMute {
                            space_id,
                            channel_id,
                            muted: item.muted,
                        })
                    })
                    .collect::<Result<_, DesktopStateError>>()?;
                Ok(ScopedSessionPriorityUpdate::Delta {
                    choices,
                    muted_spaces,
                    muted_channels,
                })
            }
        }
    }
}

fn invalid_priority(error: ScopedSessionPriorityError) -> DesktopStateError {
    match error {
        ScopedSessionPriorityError::InvalidId
        | ScopedSessionPriorityError::Duplicate
        | ScopedSessionPriorityError::Capacity { .. } => scoped_invalid_input(),
    }
}

impl DesktopState {
    fn apply_scoped_session_priorities_at(
        &self,
        context: NetworkOperationContext,
        expected: &LocalDeviceBinding,
        update: ScopedSessionPriorityUpdate,
    ) -> Result<ScopedSessionPriorityResponse, DesktopStateError> {
        // Caller holds operations. Nothing awaits or performs network/store I/O
        // after this guard and before the app receiver's atomic local update.
        if !self.network_operation_is_current(context)
            || *expected != LocalDeviceBinding::from_context(context)
            || self
                .app
                .store()
                .local_identity()
                .map_err(|_| DesktopStateError::StateUnavailable)?
                != Some(context.identity)
        {
            return Err(scoped_stale_binding());
        }
        self.app
            .update_scoped_session_priorities(update)
            .map_err(invalid_priority)?;
        Ok(ScopedSessionPriorityResponse {
            binding: LocalDeviceBinding::from_context(context),
        })
    }

    async fn update_scoped_session_priorities(
        &self,
        input: ScopedSessionPriorityInput,
    ) -> Result<ScopedSessionPriorityResponse, DesktopStateError> {
        let update = input.update.validated()?;
        let context = self
            .capture_network_operation_context(scoped_stale_binding())
            .await?;
        let _operation = self.operations.write().await;
        self.apply_scoped_session_priorities_at(context, &input.binding, update)
    }
}

#[cfg(feature = "gui")]
#[tauri::command]
pub async fn scoped_update_session_priorities(
    request: ScopedSessionPriorityInput,
    state: Active,
) -> Result<ScopedSessionPriorityResponse, CommandError> {
    state
        .update_scoped_session_priorities(request)
        .await
        .map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;
    const SEED: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    fn empty() -> UpdateInput {
        UpdateInput::Snapshot {
            choices: vec![],
            muted_spaces: vec![],
            muted_channels: vec![],
        }
    }

    #[test]
    fn priority_input_rejects_duplicate_zero_invalid_and_oversized_entries() {
        let id = "1".repeat(64);
        assert!(
            UpdateInput::Snapshot {
                choices: vec![
                    ChoiceInput {
                        space_id: id.clone(),
                        level: LevelInput::All
                    },
                    ChoiceInput {
                        space_id: id,
                        level: LevelInput::Mentions
                    }
                ],
                muted_spaces: vec![],
                muted_channels: vec![]
            }
            .validated()
            .is_err()
        );
        for id in ["0".repeat(64), "invalid".to_string()] {
            assert!(
                UpdateInput::Snapshot {
                    choices: vec![],
                    muted_spaces: vec![id],
                    muted_channels: vec![]
                }
                .validated()
                .is_err()
            );
        }
        assert!(
            UpdateInput::Snapshot {
                choices: vec![],
                muted_spaces: vec!["1".repeat(64); MAX_SPACE_MUTES + 1],
                muted_channels: vec![]
            }
            .validated()
            .is_err()
        );
        assert!(
            UpdateInput::Delta {
                choices: vec![],
                muted_spaces: vec![],
                muted_channels: vec![ChannelMuteInput {
                    space_id: "1".repeat(64),
                    channel_id: "0".repeat(64),
                    muted: true
                }]
            }
            .validated()
            .is_err()
        );
    }

    #[test]
    fn a_delta_removal_requires_an_explicit_null_and_accepts_no_default_fields() {
        let id = "1".repeat(64);
        let valid = serde_json::json!({"kind":"delta","choices":[{"spaceId":id,"level":null}],"mutedSpaces":[],"mutedChannels":[]});
        assert!(
            serde_json::from_value::<UpdateInput>(valid)
                .unwrap()
                .validated()
                .is_ok()
        );
        let missing = serde_json::json!({"kind":"delta","choices":[{"spaceId":id}],"mutedSpaces":[],"mutedChannels":[]});
        assert!(serde_json::from_value::<UpdateInput>(missing).is_err());
        let invented_default = serde_json::json!({"kind":"snapshot","choices":[],"mutedSpaces":[],"mutedChannels":[],"memberCount":100});
        assert!(serde_json::from_value::<UpdateInput>(invented_default).is_err());
    }

    #[tokio::test]
    async fn stale_session_or_network_context_never_applies_priority_preferences() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state
            .create_seeded_account_fixture(SEED.to_string())
            .await
            .unwrap();
        let context = state
            .capture_network_operation_context(scoped_stale_binding())
            .await
            .unwrap();
        let binding = LocalDeviceBinding::from_context(context);
        let _operation = state.operations.write().await;
        let mut wrong = binding.clone();
        wrong.session_id = "0".to_string();
        assert!(
            state
                .apply_scoped_session_priorities_at(context, &wrong, empty().validated().unwrap())
                .is_err()
        );
        state.begin_network_generation();
        assert!(
            state
                .apply_scoped_session_priorities_at(context, &binding, empty().validated().unwrap())
                .is_err()
        );
    }
}
