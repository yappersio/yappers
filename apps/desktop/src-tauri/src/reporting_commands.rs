//! Commands for private Space reports; no e-mail is sent by the backend.
use crate::{
    commands::CommandError,
    state::{DesktopState, ReportInput, ReportReceiptResponse, ReportsResponse},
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
fn validate_report_mailto(uri: &str) -> Result<(), CommandError> {
    let fail = || CommandError::from_code("scoped_invalid_input");
    if uri.len() > 8192
        || uri.bytes().any(|b| b.is_ascii_control())
        || !uri.starts_with("mailto:abuse@yappers.io?subject=")
    {
        return Err(fail());
    }
    let url = tauri::Url::parse(uri).map_err(|_| fail())?;
    let pairs: Vec<_> = url.query_pairs().collect();
    if url.path() != "abuse@yappers.io"
        || url.fragment().is_some()
        || pairs.len() != 2
        || pairs[0].0 != "subject"
        || pairs[1].0 != "body"
        || pairs[0].1.contains(['\r', '\n'])
    {
        return Err(fail());
    }
    Ok(())
}
#[tauri::command]
pub fn compose_report_email(uri: String, app: tauri::AppHandle) -> Result<(), CommandError> {
    use tauri_plugin_opener::OpenerExt;
    validate_report_mailto(&uri)?;
    app.opener()
        .open_url(uri, None::<&str>)
        .map_err(|_| CommandError::from_code("report_mail_client_unavailable"))
}
#[cfg(test)]
mod mail_tests {
    use super::*;
    #[test]
    fn fixed_recipient_mail_scope_rejects_extra_headers_without_opening_any_app() {
        assert!(validate_report_mailto("mailto:abuse@yappers.io?subject=Spam&body=hello").is_ok());
        for uri in [
            "mailto:other@example.test?subject=x&body=y",
            "mailto:abuse@yappers.io?subject=x&body=y&cc=other",
            "mailto:abuse@yappers.io?subject=x%0Abcc%3Ay&body=z",
            "mailto:abuse@yappers.io?subject=x\r\nbcc:y&body=z",
        ] {
            assert!(validate_report_mailto(uri).is_err());
        }
    }
}
#[tauri::command]
pub async fn private_report_facts(
    space_id: String,
    cursor: Option<String>,
    state: State<'_, DesktopState>,
) -> Result<crate::state::ReportFactsResponse, CommandError> {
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
    terminal: u8,
    state: State<'_, DesktopState>,
) -> Result<(), CommandError> {
    state
        .resolve_private_report(space_id, report_id, terminal)
        .await
        .map_err(Into::into)
}
