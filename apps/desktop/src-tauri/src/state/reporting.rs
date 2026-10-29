//! Private report bridge. Validate before unlock; never log report payloads.
use super::scoped_spaces::{
    parse_scoped_account_id, parse_scoped_channel_id, parse_scoped_operation_id,
    parse_scoped_room_id, scoped_invalid_input, scoped_stale_binding,
};
use super::{DesktopState, DesktopStateError, ScopedErrorKind, encode_id, now_ms};
use hub_core::{
    bounded::{BoundedString, BoundedVec},
    ids::{AccountId, RoomOperationId},
    reporting::*,
    wire::WireVersion,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReportEvidenceInput {
    pub channel_id: String,
    pub message_id: String,
    pub author_id: String,
    pub created_at_ms: u64,
    pub text: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReportInput {
    pub space_id: String,
    pub nonce: String,
    pub created_at_ms: u64,
    pub target_kind: u8,
    pub target_account: Option<String>,
    pub channel_id: Option<String>,
    pub message_id: Option<String>,
    pub reason: u8,
    pub note: String,
    pub evidence: Vec<ReportEvidenceInput>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportReceiptResponse {
    report_id: String,
    received: bool,
    has_recipients: bool,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportEvidenceDto {
    #[serde(flatten)]
    evidence: ReportEvidenceInput,
    check: &'static str,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportDto {
    report_id: String,
    reporter: String,
    can_open_message: bool,
    created_at_ms: u64,
    target_account: Option<String>,
    channel_id: Option<String>,
    message_id: Option<String>,
    reason: u8,
    note: String,
    evidence: Vec<ReportEvidenceDto>,
    state: ReportState,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportsResponse {
    account_id: String,
    space_id: String,
    rows: Vec<ReportDto>,
    next_cursor: Option<String>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportFactDto {
    report_id: String,
    created_at_ms: u64,
    state: ReportState,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportFactsResponse {
    account_id: String,
    space_id: String,
    rows: Vec<ReportFactDto>,
    next_cursor: Option<String>,
}
fn mapped(error: hub_app::ReportError) -> DesktopStateError {
    use hub_app::ReportError as E;
    DesktopStateError::Scoped(match error {
        E::Denied => ScopedErrorKind::Rejected,
        E::Store(hub_store::reporting::ReportStoreError::RateLimited) => ScopedErrorKind::SendPaced,
        E::Store(hub_store::reporting::ReportStoreError::Full) => ScopedErrorKind::SpaceFull,
        E::Codec(_) | E::Store(hub_store::reporting::ReportStoreError::Invalid) => {
            ScopedErrorKind::InvalidInput
        }
        _ => ScopedErrorKind::Internal,
    })
}

/// Pure comparison. The caller obtains the exact message through the normal
/// scoped/channel read path; this function cannot fetch or grant access.
fn evidence_verdict(
    snapshot: &ReportEvidence,
    canonical: Option<(RoomOperationId, AccountId, u64, &str)>,
) -> &'static str {
    let Some((message, author, time, text)) = canonical else {
        return "notCheckable";
    };
    if snapshot.message_id == message
        && snapshot.author_id == author
        && snapshot.created_at_ms == time
        && snapshot.text.as_str() == text
    {
        "matches"
    } else {
        "differs"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reporting_evidence_distinguishes_matches_differences_and_unavailable_canonical_content() {
        let snapshot = ReportEvidence {
            channel_id: hub_core::ids::RoomChannelId::from_bytes([1; 32]),
            message_id: RoomOperationId::from_bytes([2; 32]),
            author_id: AccountId::from_bytes([3; 32]),
            created_at_ms: 1000,
            text: BoundedString::new("hello".into()).unwrap(),
        };
        assert_eq!(evidence_verdict(&snapshot, None), "notCheckable");
        assert_eq!(
            evidence_verdict(
                &snapshot,
                Some((snapshot.message_id, snapshot.author_id, 1000, "hello"))
            ),
            "matches"
        );
        assert_eq!(
            evidence_verdict(
                &snapshot,
                Some((snapshot.message_id, snapshot.author_id, 1000, "hello world"))
            ),
            "differs"
        );
        assert_eq!(
            evidence_verdict(
                &snapshot,
                Some((snapshot.message_id, snapshot.author_id, 1000, "edited"))
            ),
            "differs"
        );
        assert_eq!(
            evidence_verdict(
                &snapshot,
                Some((
                    snapshot.message_id,
                    AccountId::from_bytes([9; 32]),
                    1000,
                    "hello"
                ))
            ),
            "differs"
        );
        assert_eq!(
            evidence_verdict(
                &snapshot,
                Some((snapshot.message_id, snapshot.author_id, 1001, "hello"))
            ),
            "differs"
        );
    }
    #[cfg(windows)]
    #[tokio::test]
    async fn reporting_forged_target_cannot_open_or_delete_another_authors_message() {
        let dir = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(dir.path())).unwrap();
        state.create_account().await.unwrap();
        let device = state.app.unlock_local_device_windows().unwrap();
        let key = device.signing_device();
        let uc = state.app.scoped_rooms();
        let at = now_ms().unwrap();
        let room = uc.create_space(key, "Reports", at).unwrap().room_id;
        let channel = uc.create_channel(key, room, "general", at + 1).unwrap();
        let message = uc
            .send_text(key, room, channel, "canonical author", at + 2)
            .unwrap();
        let account = state.app.devices().list_readonly().unwrap().account_id;
        let report = key
            .sign_space_report(ReportStatement {
                version: WireVersion::new(),
                room_id: room,
                reporter: account,
                device_id: key.device_id(),
                device_generation: key.generation(),
                author_manifest_id: state
                    .app
                    .current_manifest_authority(account)
                    .unwrap()
                    .manifest()
                    .manifest_id,
                nonce: [1; 16],
                created_at_ms: at + 3,
                target_kind: 1,
                target_account: Some(AccountId::from_bytes([99; 32])),
                channel_id: Some(channel),
                message_id: Some(message.operation_id),
                reason: 1,
                note: BoundedString::new(String::new()).unwrap(),
                evidence: BoundedVec::new(vec![]).unwrap(),
                ext: Default::default(),
            })
            .unwrap();
        state
            .app
            .store()
            .admit_private_report_from(&report, at + 3, false)
            .unwrap();
        device.lock();
        let rows = state
            .private_reports(encode_id(room.as_bytes()), None)
            .await
            .unwrap()
            .rows;
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].can_open_message);
    }
    #[test]
    fn reporting_input_refuses_unknown_fields_and_noncanonical_ids() {
        assert!(
            serde_json::from_value::<ReportInput>(
                serde_json::json!({"spaceId":"invalid","untrusted":"field"})
            )
            .is_err()
        );
        assert!(
            evidence(ReportEvidenceInput {
                channel_id: "bad".into(),
                message_id: "bad".into(),
                author_id: "bad".into(),
                created_at_ms: 1,
                text: "private".into(),
            })
            .is_err()
        );
    }
    #[cfg(windows)]
    #[tokio::test]
    async fn reporting_private_bridge_round_trips_and_resolves_without_network() {
        let dir = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(dir.path())).unwrap();
        state.create_account().await.unwrap();
        let device = state.app.unlock_local_device_windows().unwrap();
        let room = state
            .app
            .scoped_rooms()
            .create_space(device.signing_device(), "Reports", now_ms().unwrap())
            .unwrap()
            .room_id;
        device.lock();
        let space_id = encode_id(room.as_bytes());
        let input = ReportInput {
            space_id: space_id.clone(),
            nonce: "01".repeat(16),
            created_at_ms: now_ms().unwrap(),
            target_kind: 3,
            target_account: None,
            channel_id: None,
            message_id: None,
            reason: 1,
            note: "private note".into(),
            evidence: vec![],
        };
        let receipt = state.submit_private_report(input).await.unwrap();
        assert!(!receipt.received);
        let revision = state.revision.load(std::sync::atomic::Ordering::Acquire);
        let network = state.network.lock().await;
        let facts = state
            .private_report_facts(space_id.clone(), None)
            .await
            .unwrap();
        drop(network);
        assert!(
            facts.rows.is_empty(),
            "a moderator is not notified of their own report"
        );
        let facts_json = serde_json::to_value(&facts).unwrap();

        assert!(!facts_json.to_string().contains("private note"));
        assert!(!facts_json.to_string().contains("evidence"));
        assert_eq!(
            revision,
            state.revision.load(std::sync::atomic::Ordering::Acquire)
        );
        let page = state.private_reports(space_id.clone(), None).await.unwrap();
        assert_eq!(page.rows.len(), 1);
        assert_eq!(page.rows[0].report_id, receipt.report_id);
        assert_eq!(page.rows[0].note, "private note");
        state
            .resolve_private_report(space_id.clone(), receipt.report_id, ReportState::Resolved)
            .await
            .unwrap();
        assert_eq!(
            state.private_reports(space_id, None).await.unwrap().rows[0].state,
            ReportState::Resolved
        );
    }
}
fn evidence(input: ReportEvidenceInput) -> Result<ReportEvidence, DesktopStateError> {
    Ok(ReportEvidence {
        channel_id: parse_scoped_channel_id(&input.channel_id)?,
        message_id: parse_scoped_operation_id(&input.message_id)?,
        author_id: parse_scoped_account_id(&input.author_id)?,
        created_at_ms: input.created_at_ms,
        text: BoundedString::new(input.text).map_err(|_| scoped_invalid_input())?,
    })
}
enum ReportOperation {
    Read,
    Write,
}
impl DesktopState {
    /// Background notifications receive no note/evidence/reporter projection and
    /// never unlock a signing device or read canonical conversation content.
    pub async fn private_report_facts(
        &self,
        space_id: String,
        cursor: Option<String>,
    ) -> Result<ReportFactsResponse, DesktopStateError> {
        let room = parse_scoped_room_id(&space_id)?;
        let after = cursor
            .as_deref()
            .map(parse_scoped_operation_id)
            .transpose()?;
        let context = self
            .capture_network_operation_context(DesktopStateError::FriendNetworkUnavailable)
            .await?;
        let app = self.app.clone();
        let at = now_ms()?;
        let mut rows = tokio::task::spawn_blocking(move || {
            report_reader(&app, context)?;
            let result = app
                .scoped_rooms()
                .report_facts(room, after, at)
                .map_err(mapped)?;
            report_reader(&app, context)?;
            Ok::<_, DesktopStateError>(result)
        })
        .await
        .map_err(|_| DesktopStateError::StateUnavailable)??;
        if !self.network_operation_is_current(context) {
            return Err(scoped_stale_binding());
        }
        let next_cursor = if rows.len() > REPORT_PAGE_SIZE {
            rows.pop();
            rows.last().map(|(id, _)| encode_id(id.as_bytes()))
        } else {
            None
        };
        Ok(ReportFactsResponse {
            account_id: encode_id(context.identity.account_id().as_bytes()),
            space_id: encode_id(room.as_bytes()),
            rows: rows
                .into_iter()
                .map(|(id, m)| ReportFactDto {
                    report_id: encode_id(id.as_bytes()),
                    created_at_ms: m.created_at_ms,
                    state: m.state,
                })
                .collect(),
            next_cursor,
        })
    }
    pub async fn report_delivery_status(
        &self,
        space_id: String,
        report_id: String,
    ) -> Result<ReportReceiptResponse, DesktopStateError> {
        let room = parse_scoped_room_id(&space_id)?;
        let id = parse_scoped_operation_id(&report_id)?;
        let context = self
            .capture_network_operation_context(DesktopStateError::FriendNetworkUnavailable)
            .await?;
        let app = self.app.clone();
        let (received, has_recipients) = tokio::task::spawn_blocking(move || {
            report_reader(&app, context)?;
            let result = app
                .scoped_rooms()
                .report_delivery(room, id)
                .map_err(mapped)?;
            report_reader(&app, context)?;
            Ok::<_, DesktopStateError>(result)
        })
        .await
        .map_err(|_| DesktopStateError::StateUnavailable)??;
        if !self.network_operation_is_current(context) {
            return Err(scoped_stale_binding());
        }
        Ok(ReportReceiptResponse {
            report_id,
            received,
            has_recipients,
        })
    }

    async fn with_report_device<T: Send + 'static>(
        &self,
        operation: ReportOperation,
        run: impl FnOnce(&hub_crypto::DeviceKeyBundle, u64) -> Result<T, DesktopStateError>
        + Send
        + 'static,
    ) -> Result<T, DesktopStateError> {
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operations = if matches!(operation, ReportOperation::Write) {
            Some(self.operations.lock().await)
        } else {
            None
        };
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            return Err(scoped_stale_binding());
        }
        let (result, device) = tokio::task::spawn_blocking(move || {
            let result = now_ms().and_then(|now| run(device.signing_device(), now));
            (result, device)
        })
        .await
        .map_err(|_| DesktopStateError::StateUnavailable)?;
        let current = self.device_binding_is_current(&binding, &device);
        device.lock();
        if !current {
            return Err(scoped_stale_binding());
        }
        result
    }
    pub async fn submit_private_report(
        &self,
        input: ReportInput,
    ) -> Result<ReportReceiptResponse, DesktopStateError> {
        let room = parse_scoped_room_id(&input.space_id)?;
        let nonce: [u8; 16] = data_encoding::HEXLOWER
            .decode(input.nonce.as_bytes())
            .ok()
            .and_then(|b| b.try_into().ok())
            .ok_or_else(scoped_invalid_input)?;
        let identity = self
            .capture_network_operation_context(DesktopStateError::DeviceProjection)
            .await?
            .identity;
        let reporter = identity.account_id();
        let statement = ReportStatement {
            version: WireVersion::new(),
            room_id: room,
            reporter,
            device_id: identity.device_id(),
            device_generation: identity.device_generation(),
            author_manifest_id: self
                .app
                .current_manifest_authority(reporter)
                .map_err(|_| DesktopStateError::DeviceProjection)?
                .manifest()
                .manifest_id,
            nonce,
            created_at_ms: input.created_at_ms,
            target_kind: input.target_kind,
            target_account: input
                .target_account
                .as_deref()
                .map(parse_scoped_account_id)
                .transpose()?,
            channel_id: input
                .channel_id
                .as_deref()
                .map(parse_scoped_channel_id)
                .transpose()?,
            message_id: input
                .message_id
                .as_deref()
                .map(parse_scoped_operation_id)
                .transpose()?,
            reason: input.reason,
            note: BoundedString::new(input.note).map_err(|_| scoped_invalid_input())?,
            evidence: BoundedVec::new(
                input
                    .evidence
                    .into_iter()
                    .map(evidence)
                    .collect::<Result<Vec<_>, _>>()?,
            )
            .map_err(|_| scoped_invalid_input())?,
            ext: Default::default(),
        };
        statement.check().map_err(|_| scoped_invalid_input())?;
        let app = self.app.clone();
        self.with_report_device(ReportOperation::Write, move |device, now| {
            let report_id = app
                .scoped_rooms()
                .submit_report(device, statement, now)
                .map_err(mapped)?;
            let (received, has_recipients) = app
                .scoped_rooms()
                .report_delivery(room, report_id)
                .map_err(mapped)?;
            Ok(ReportReceiptResponse {
                report_id: encode_id(report_id.as_bytes()),
                received,
                has_recipients,
            })
        })
        .await
    }
    pub async fn private_reports(
        &self,
        space_id: String,
        cursor: Option<String>,
    ) -> Result<ReportsResponse, DesktopStateError> {
        let room = parse_scoped_room_id(&space_id)?;
        let after = cursor
            .as_deref()
            .map(parse_scoped_operation_id)
            .transpose()?;
        let app = self.app.clone();
        self.with_report_device(ReportOperation::Read, move |device, now| {
            let uc = app.scoped_rooms();
            let page = uc.reports(room, after, now).map_err(mapped)?;
            let mut rows = Vec::new();
            for row in page.rows {
                let s = row.meta;
                let can_open_message = match (s.channel_id, s.message_id) {
                    (Some(channel), Some(message)) => uc
                        .scoped_message_view(device, room, channel, message)
                        .ok()
                        .flatten()
                        .is_some_and(|view| Some(view.author_account_id) == s.target_account),
                    _ => false,
                };
                let mut evidence = Vec::new();
                for e in row
                    .statement
                    .as_ref()
                    .map_or(&[][..], |s| s.evidence.as_slice())
                {
                    let current = uc
                        .scoped_message_view(device, room, e.channel_id, e.message_id)
                        .ok()
                        .flatten();
                    let canonical = current.as_ref().and_then(|message| match &message.content {
                        hub_app::ScopedMessageContent::Available { text, .. } => Some((
                            message.create_operation_id,
                            message.author_account_id,
                            message.created_at_ms,
                            text.as_deref().unwrap_or(""),
                        )),
                        _ => None,
                    });
                    let check = evidence_verdict(&e, canonical);
                    evidence.push(ReportEvidenceDto {
                        evidence: ReportEvidenceInput {
                            channel_id: encode_id(e.channel_id.as_bytes()),
                            message_id: encode_id(e.message_id.as_bytes()),
                            author_id: encode_id(e.author_id.as_bytes()),
                            created_at_ms: e.created_at_ms,
                            text: e.text.as_str().to_owned(),
                        },
                        check,
                    });
                }
                rows.push(ReportDto {
                    report_id: encode_id(row.report_id.as_bytes()),
                    reporter: encode_id(s.reporter.as_bytes()),
                    can_open_message,
                    created_at_ms: s.created_at_ms,
                    target_account: s.target_account.map(|id| encode_id(id.as_bytes())),
                    channel_id: s.channel_id.map(|id| encode_id(id.as_bytes())),
                    message_id: s.message_id.map(|id| encode_id(id.as_bytes())),
                    reason: s.reason,
                    note: row
                        .statement
                        .map(|s| s.note.into_inner())
                        .unwrap_or_default(),
                    evidence,
                    state: s.state,
                });
            }
            // Recheck after canonical message reads; no stale authority disclosure.
            if !uc.is_report_moderator(room).map_err(mapped)? {
                return Err(DesktopStateError::Scoped(ScopedErrorKind::Rejected));
            }
            let account = app
                .devices()
                .list_readonly()
                .map_err(|_| DesktopStateError::DeviceProjection)?
                .account_id;
            Ok(ReportsResponse {
                account_id: encode_id(account.as_bytes()),
                space_id: encode_id(room.as_bytes()),
                rows,
                next_cursor: page.next.map(|id| encode_id(id.as_bytes())),
            })
        })
        .await
    }
    pub async fn resolve_private_report(
        &self,
        space_id: String,
        report_id: String,
        state: ReportState,
    ) -> Result<(), DesktopStateError> {
        let room = parse_scoped_room_id(&space_id)?;
        let id = parse_scoped_operation_id(&report_id)?;
        if !state.is_terminal() {
            return Err(scoped_invalid_input());
        }
        let app = self.app.clone();
        self.with_report_device(ReportOperation::Write, move |device, now| {
            app.scoped_rooms()
                .resolve_report(device, room, id, state, now)
                .map_err(mapped)
        })
        .await
    }
}

fn report_reader(
    app: &hub_app::HubApp,
    context: super::NetworkOperationContext,
) -> Result<(), DesktopStateError> {
    let devices = app
        .devices()
        .list_readonly()
        .map_err(|_| DesktopStateError::DeviceProjection)?;
    if devices.account_id != context.identity.account_id()
        || !devices.devices.iter().any(|d| {
            d.is_local
                && d.status == hub_app::DeviceAuthorityStatus::Active
                && d.device_id == context.identity.device_id()
                && d.device_generation == context.identity.device_generation()
        })
    {
        return Err(scoped_stale_binding());
    }
    Ok(())
}
