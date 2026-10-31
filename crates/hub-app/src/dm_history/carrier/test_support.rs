//! Existing carrier tests observe exact current artifacts without constructing a network service.
#![allow(clippy::unwrap_used)]
use super::worker::{CarrierError, Worker};
use super::*;
use crate::mailbox::own_send::OwnSendReport;
use hub_core::{
    codec::decode_canonical_body,
    mailbox::{
        copy::{CopyHeader, Inner},
        ids::StoreId,
    },
    packet::PacketEnvelope,
};
use hub_store::mailbox::{MailboxError, send_intent::SendKey};

/// Exact current own-history packet and copy metadata seen by the test transport.
#[derive(Clone)]
pub(in crate::dm_history) struct SubmittedCopy {
    /// Original sealed packet, without the author in its recipient slots.
    pub(in crate::dm_history) envelope: PacketEnvelope,
    /// Exact configured store whose own copy was selected.
    pub(in crate::dm_history) store: StoreId,
    /// Original grant-zero authenticated header and deadline.
    pub(in crate::dm_history) header: CopyHeader,
}
/// Scripted observations of the exact selected copy, independent of recipient delivery.
#[derive(Clone, Copy)]
pub(in crate::dm_history) enum SubmitOutcome {
    /// This named store reports durable custody.
    Committed,
    /// This named store returns the current transient scheduling refusal.
    RetryLater,
    /// This exact transmission is malformed and remains retained for diagnosis.
    Refused,
    /// The response is lost; the original copy's custody stays uncertain.
    Uncertain,
}
/// Existing scripted transport seam; no real server is contacted.
pub(in crate::dm_history) type SubmitHook = Arc<
    dyn Fn(
            SubmittedCopy,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = SubmitOutcome> + Send>>
        + Send
        + Sync,
>;
/// Clock and scripted I/O for the next worker created by a test.
pub(in crate::dm_history) struct CarrierTestConfig {
    /// Corrected clock bound to paused tokio time.
    pub(in crate::dm_history) clock: CarrierClock,
    /// Scripted current transport observation.
    pub(in crate::dm_history) hook: SubmitHook,
}
static CONFIGS: std::sync::OnceLock<Mutex<BTreeMap<usize, CarrierTestConfig>>> =
    std::sync::OnceLock::new();
/// Configures only the next worker for this exact app instance.
pub(in crate::dm_history) fn configure_for_test(app: &Arc<HubApp>, config: CarrierTestConfig) {
    CONFIGS
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .insert(Arc::as_ptr(app) as usize, config);
}
/// Consumes only this app instance's next-worker configuration.
pub(super) fn take(app: &Arc<HubApp>) -> Option<CarrierTestConfig> {
    CONFIGS
        .get_or_init(Default::default)
        .lock()
        .unwrap()
        .remove(&(Arc::as_ptr(app) as usize))
}
/// Observes the exact frozen own packet and commits the scripted store result.
pub(super) async fn send(
    worker: &Worker,
    key: SendKey,
    hook: &SubmitHook,
    now_ms: u64,
) -> Result<OwnSendReport, CarrierError> {
    crate::mailbox::send::materialize::own_history(
        worker.app.store(),
        &worker.device,
        key,
        |_| Some(hub_store::mailbox::test_support::owner_service().public_key()),
        now_ms,
    )
    .map_err(|error| CarrierError::Send(error.into()))?;
    let intent = worker
        .app
        .store()
        .mailbox()
        .load_send(key)?
        .ok_or(MailboxError::NotFound)?;
    use crate::mailbox::send::{SendOpportunity, SendWork, next_work};
    let facts = SendOpportunity {
        now_ms,
        live_link: false,
        live_started_at_ms: None,
        authority_ready: 3,
    };
    let actions = next_work(&intent.row, facts)?;
    let work = actions.iter().copied().find(|work| {
        matches!(
            work,
            SendWork::Put(_) | SendWork::Status(_) | SendWork::StatusVariant { .. }
        )
    });
    let Some(work) = work else {
        return Ok(OwnSendReport {
            reconcile: false,
            committed: false,
            copy: None,
            due_at_ms: actions
                .into_iter()
                .filter_map(|work| match work {
                    SendWork::WaitUntil(at) => Some(at),
                    _ => None,
                })
                .min(),
        });
    };
    use crate::mailbox::send::attempt::{ContactObservation, PreparedOwnAttempt};
    let attempt = PreparedOwnAttempt::prepare(
        worker.app.store(),
        &worker.device,
        key,
        work,
        facts,
        now_ms.saturating_add(30_000),
    )?;
    let service = attempt.store_id();
    let destination = intent
        .row
        .destinations
        .as_slice()
        .iter()
        .find_map(|exact| {
            let destination = exact.decode().ok()?;
            (destination.ticket.decode().ok()?.store_id == service).then_some(destination)
        })
        .ok_or(MailboxError::NotFound)?;
    let copy_id = attempt.copy_id();
    let header = destination
        .header
        .into_iter()
        .chain(
            destination
                .prior
                .as_slice()
                .iter()
                .map(|prior| prior.decode().map(|prior| prior.header))
                .collect::<Result<Vec<_>, _>>()?,
        )
        .map(|header| header.decode())
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .find(|header| header.copy_id == copy_id)
        .ok_or(MailboxError::NotFound)?;
    let inner: Inner =
        decode_canonical_body(intent.inner.as_deref().ok_or(MailboxError::NotFound)?)?;
    let envelope = decode_canonical_body(inner.artifact.as_slice())?;
    let outcome = hook(SubmittedCopy {
        envelope,
        store: service,
        header,
    })
    .await;
    let repository = worker.app.store().mailbox();
    let row = match outcome {
        SubmitOutcome::Committed => {
            attempt.observe(worker.app.store(), ContactObservation::Committed, now_ms)?
        }
        SubmitOutcome::Uncertain => {
            repository
                .load_send(key)?
                .ok_or(MailboxError::NotFound)?
                .row
        }
        SubmitOutcome::RetryLater | SubmitOutcome::Refused => {
            use hub_core::mailbox::{
                error::{ErrorCode, ErrorReply},
                ops::FrameKind,
            };
            let error = ErrorReply {
                code: match outcome {
                    SubmitOutcome::RetryLater => ErrorCode::RETRY_LATER,
                    _ => ErrorCode::MALFORMED,
                },
                retry_after_ms: 0,
                current_revision: 0,
                unsupported_kind: FrameKind::NONE,
                ext: Default::default(),
            };
            attempt
                .refuse(worker.app.store(), &error, now_ms, 30_000)?
                .row
        }
    };
    Ok(OwnSendReport {
        reconcile: false,
        committed: matches!(outcome, SubmitOutcome::Committed),
        copy: Some(copy_id),
        due_at_ms: (row.due_at_ms != u64::MAX).then_some(row.due_at_ms),
    })
}
