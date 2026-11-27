//! The Space template commands: fetch a shared template through the safe
//! link fetcher, then build a Space from the validated plan. The renderer
//! parses and bounds the file; the build uses the same blueprint applier as
//! the Discord import.

use crate::account_host::Active;
use crate::commands::CommandError;
use crate::space_template_link::{SpaceTemplateLink, fetch_template};
use crate::state::{SpaceTemplateCreated, SpaceTemplatePlan};

#[tauri::command]
pub(crate) async fn space_template_link_fetch(
    link: String,
) -> Result<SpaceTemplateLink, CommandError> {
    fetch_template(&link)
        .await
        .map_err(|error| CommandError::from_code(error.code()))
}

#[tauri::command]
pub(crate) async fn scoped_create_space_from_template_plan(
    plan: SpaceTemplatePlan,
    state: Active,
) -> Result<SpaceTemplateCreated, CommandError> {
    state
        .scoped_create_space_from_template_plan(plan)
        .await
        .map_err(Into::into)
}
