//! Commands for private Space reports.
use crate::{
    commands::CommandError,
    state::{
        DesktopState, ReportFactsResponse, ReportInput, ReportReceiptResponse, ReportsResponse,
    },
};
use tauri::State;
#[tauri::command]
pub async fn report_delivery_status(
    space_id: String,
    report_id: String,
    state: State<'_, DesktopState>,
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
    state: State<'_, DesktopState>,
) -> Result<ReportFactsResponse, CommandError> {
    state
        .private_report_facts(space_id, cursor)
        .await
        .map_err(Into::into)
}
#[tauri::command]
pub async fn submit_private_report(
    input: ReportInput,
    state: State<'_, DesktopState>,
) -> Result<ReportReceiptResponse, CommandError> {
    state.submit_private_report(input).await.map_err(Into::into)
}
#[tauri::command]
pub async fn private_reports(
    space_id: String,
    cursor: Option<String>,
    state: State<'_, DesktopState>,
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
    state: State<'_, DesktopState>,
) -> Result<(), CommandError> {
    state
        .resolve_private_report(space_id, report_id, terminal)
        .await
        .map_err(Into::into)
}
