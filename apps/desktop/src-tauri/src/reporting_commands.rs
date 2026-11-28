//! Commands for private Space reports.
use crate::account_host::Active;
use crate::{
    command_error::CommandError,
    state::{ReportFactsResponse, ReportInput, ReportReceiptResponse, ReportsResponse},
};
#[tauri::command]
pub async fn report_delivery_status(
    space_id: String,
    report_id: String,
    state: Active,
) -> Result<ReportReceiptResponse, CommandError> {
    state
        .report_delivery_status(space_id, report_id)
        .await
        .map_err(Into::into)
}
#[tauri::command]
pub async fn private_report_facts(
    space_id: String,
    cursor: Option<String>,
    state: Active,
) -> Result<ReportFactsResponse, CommandError> {
    state
        .private_report_facts(space_id, cursor)
        .await
        .map_err(Into::into)
}
#[tauri::command]
pub async fn submit_private_report(
    input: ReportInput,
    state: Active,
) -> Result<ReportReceiptResponse, CommandError> {
    state.submit_private_report(input).await.map_err(Into::into)
}
#[tauri::command]
pub async fn private_reports(
    space_id: String,
    cursor: Option<String>,
    state: Active,
) -> Result<ReportsResponse, CommandError> {
    state
        .private_reports(space_id, cursor)
        .await
        .map_err(Into::into)
}
#[tauri::command]
pub async fn resolve_private_report(
    space_id: String,
    report_id: String,
    terminal: hub_core::reporting::ReportState,
    state: Active,
) -> Result<(), CommandError> {
    state
        .resolve_private_report(space_id, report_id, terminal)
        .await
        .map_err(Into::into)
}
