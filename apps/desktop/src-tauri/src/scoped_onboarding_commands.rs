//! Space onboarding desktop commands (docs/design/space-onboarding.md). Each
//! forwards straight to its `DesktopState` method; see
//! `state/scoped_onboarding.rs` for the DTOs and error mapping.

use crate::account_host::Active;
use crate::command_error::CommandError;
use crate::state::{
    ScopedOnboardingDraftInput, ScopedOnboardingStatusResponse, ScopedOperationResponse,
};

#[tauri::command]
pub async fn scoped_space_onboarding(
    space_id: String,
    state: Active,
) -> Result<ScopedOnboardingStatusResponse, CommandError> {
    state
        .scoped_space_onboarding(space_id)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_set_space_onboarding(
    space_id: String,
    draft: ScopedOnboardingDraftInput,
    state: Active,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_set_space_onboarding(space_id, draft)
        .await
        .map_err(Into::into)
}

#[tauri::command]
pub async fn scoped_accept_space_onboarding(
    space_id: String,
    accepted_version: u32,
    answers: Vec<Vec<u16>>,
    state: Active,
) -> Result<ScopedOperationResponse, CommandError> {
    state
        .scoped_accept_space_onboarding(space_id, accepted_version, answers)
        .await
        .map_err(Into::into)
}
