//! One finite public RequestPut attempt uses exact persisted bytes and the existing shared session.
use hub_core::{
    codec::{CanonicalWireError, decode_canonical_body, encode_canonical_body},
    ids::AccountId,
    mailbox::{
        error::ErrorCode,
        ids::StoreId,
        replies::{PutReply, PutState},
        requests::RequestPut,
        service::StoreIntroduction,
        storage_types::client_request::{RequestDeliveryState, RequestIntentPhase},
    },
    wire::Ed25519PublicKey,
};
use hub_crypto::{
    EntropySource,
    mailbox::{PersistentDomain, verify_persistent},
};
use hub_net::protocols::mailbox::{ClientError, MailboxSession};
use hub_store::mailbox::MailboxError;
use std::sync::Arc;
use tokio::sync::Semaphore;
#[cfg(test)]
mod tests;

/// Existing-session request submission seam; implementations cannot mutate frozen request bytes.
pub trait RequestTransport: Sync {
    /// Stable already-pinned selected service identity.
    fn store(&self) -> StoreId;
    /// Sends one exact persisted fixed-class copy and replaceable admission.
    fn put(
        &self,
        id: [u8; 16],
        request: &RequestPut,
    ) -> impl std::future::Future<Output = Result<PutReply, ClientError>> + Send;
}
/// A signed introduction matched to the existing session and an application-owned service pin.
pub struct PinnedRequestTransport {
    session: MailboxSession,
    store: StoreId,
}
impl PinnedRequestTransport {
    /// Constructs without dialing; expired endpoint hints require a pinned Describe refresh first.
    pub fn new(
        session: MailboxSession,
        introduction: &StoreIntroduction,
        pin: Ed25519PublicKey,
        now: u64,
    ) -> Result<Self, RequestSendError> {
        let introduction: StoreIntroduction =
            decode_canonical_body(&encode_canonical_body(introduction)?)?;
        if introduction.service_key != pin.into_bytes()
            || introduction.endpoint != *session.binding().remote_endpoint()
            || introduction.expires_at < now
        {
            return Err(RequestSendError::Binding);
        }
        verify_persistent(
            pin,
            PersistentDomain::StoreIntroduction,
            &[],
            &introduction.unsigned_bytes()?,
            introduction.signature,
        )
        .map_err(ClientError::from)?;
        Ok(Self {
            session,
            store: introduction.store_id,
        })
    }
}
impl RequestTransport for PinnedRequestTransport {
    fn store(&self) -> StoreId {
        self.store
    }
    async fn put(&self, id: [u8; 16], request: &RequestPut) -> Result<PutReply, ClientError> {
        self.session.request_put(id, request).await
    }
}
/// No successful transport result proves friendship, recipient read or a displayed message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestSendTurn {
    /// Selected service durably admitted this exact request copy.
    Committed,
    /// Original retry time or terminal whole-intent state permits no current request.
    Waiting,
    /// A public-request-only bounded work challenge may be requested by the existing solver owner.
    NeedsWork,
    /// A root-verified higher request bootstrap may be obtained; no ordinary recipient roster is replayed.
    NeedsBootstrap,
    /// Transient failure retained immutable bytes and persisted bounded retry pacing.
    Retry,
    /// Future wire semantics retain the frozen copy without claiming custody.
    Unsupported,
}
/// Scoped request transport/repository errors retain exact durable intent state.
#[derive(Debug, thiserror::Error)]
pub enum RequestSendError {
    /// Bounded shared store work failed.
    #[error(transparent)]
    Repository(#[from] MailboxError),
    /// Exact canonical data is invalid or unsupported.
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    /// Existing shared transport failed.
    #[error(transparent)]
    Transport(#[from] ClientError),
    /// Fresh transport request ID failed.
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
    /// Selected source is not the pinned service on this session.
    #[error("public request source binding differs")]
    Binding,
    /// The bounded global request-send pool is occupied.
    #[error("public request send allowance exhausted")]
    Busy,
    /// Blocking store work was cancelled or failed.
    #[error("public request store task failed")]
    Blocking,
    /// The original admitted account opportunity ended; detached disk work keeps its lease.
    #[error("public request opportunity deadline elapsed")]
    Deadline,
    /// Only the original currently active creating device resumes this intent.
    #[error("public request intent belongs to another or inactive creating device")]
    Creator,
}
/// Application-owned bounded sender; it starts no task, timer, connection or solver by itself.
#[derive(Clone)]
pub struct RequestSendCoordinator {
    allowance: Arc<Semaphore>,
}
struct SenderAccount {
    account: AccountId,
    lease: Option<crate::mailbox::fetch::FetchLease>,
}
impl Default for RequestSendCoordinator {
    fn default() -> Self {
        Self {
            allowance: Arc::new(Semaphore::new(2)),
        }
    }
}
impl RequestSendCoordinator {
    /// Runs at most one fixed-copy submission on an existing foreground/setup opportunity.
    pub async fn opportunity(
        &self,
        store: Arc<hub_store::Store>,
        account: AccountId,
        request_id: [u8; 16],
        transport: &impl RequestTransport,
        now: u64,
        entropy: &mut impl EntropySource,
    ) -> Result<RequestSendTurn, RequestSendError> {
        self.run(
            store,
            SenderAccount {
                account,
                lease: None,
            },
            request_id,
            transport,
            now,
            entropy,
        )
        .await
    }

    /// Uses the existing account deadline and retains its single-flight lease
    /// through every detached disk job, including cancellation after a reply.
    pub async fn opportunity_admitted(
        &self,
        store: Arc<hub_store::Store>,
        request_id: [u8; 16],
        transport: &impl RequestTransport,
        now: u64,
        entropy: &mut impl EntropySource,
        opportunity: &crate::mailbox::fetch::FetchOpportunity,
    ) -> Result<RequestSendTurn, RequestSendError> {
        let admission = SenderAccount {
            account: opportunity.account(),
            lease: Some(opportunity.lease()),
        };
        tokio::time::timeout_at(
            opportunity.deadline(),
            self.run(store, admission, request_id, transport, now, entropy),
        )
        .await
        .map_err(|_| RequestSendError::Deadline)?
    }

    async fn run(
        &self,
        store: Arc<hub_store::Store>,
        admission: SenderAccount,
        request_id: [u8; 16],
        transport: &impl RequestTransport,
        now: u64,
        entropy: &mut impl EntropySource,
    ) -> Result<RequestSendTurn, RequestSendError> {
        let account = admission.account;
        let permit = Arc::new((
            Arc::clone(&self.allowance)
                .try_acquire_owned()
                .map_err(|_| RequestSendError::Busy)?,
            admission.lease,
        ));
        let db = Arc::clone(&store);
        let guard = Arc::clone(&permit);
        let row = tokio::task::spawn_blocking(move || {
            let _guard = guard;
            let row = db.mailbox().request_intent(account, request_id)?;
            if let Some(row) = &row {
                verify_creator(&db, account, row)?;
            }
            Ok::<_, RequestSendError>(row)
        })
        .await
        .map_err(|_| RequestSendError::Blocking)??
        .ok_or(MailboxError::NotFound)?;
        if row.phase != RequestIntentPhase::OPEN || now >= row.not_after {
            return Ok(RequestSendTurn::Waiting);
        }
        let selected = transport.store();
        let mut choices = row
            .destinations
            .as_slice()
            .iter()
            .map(|v| v.decode())
            .collect::<Result<Vec<_>, _>>()?;
        choices.retain(|d| d.store == selected);
        if choices
            .iter()
            .any(|d| d.state == RequestDeliveryState::COMMITTED)
        {
            return Ok(RequestSendTurn::Committed);
        }
        let destination = choices
            .into_iter()
            .map(|destination| {
                Ok::<_, CanonicalWireError>((
                    destination.copy.decode()?.header.decode()?.epoch,
                    destination,
                ))
            })
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .max_by_key(|(epoch, _)| *epoch)
            .map(|(_, destination)| destination)
            .ok_or(MailboxError::NotFound)?;
        if destination.state == RequestDeliveryState::UNSUPPORTED {
            return Ok(RequestSendTurn::Unsupported);
        }
        if destination.state == RequestDeliveryState::TERMINAL || destination.retry_at_ms > now {
            return Ok(RequestSendTurn::Waiting);
        }
        let copy = destination.copy.decode()?.header.decode()?.copy_id;
        let request = RequestPut {
            copy: destination.copy,
            admission: destination.admission,
            ext: Default::default(),
        };
        let mut id = [0; 16];
        entropy.fill(&mut id)?;
        if id == [0; 16] {
            return Err(ClientError::RequestIdentity.into());
        }
        let outcome = transport.put(id, &request).await;
        if let Err(ClientError::Refused { code, .. }) = &outcome {
            tracing::debug!(?code, "request copy refused by selected source");
        }
        let (state, turn, delay) = match outcome {
            Ok(reply) if reply.state == PutState::COMMITTED => (
                RequestDeliveryState::COMMITTED,
                RequestSendTurn::Committed,
                0,
            ),
            Ok(_)
            | Err(ClientError::Unsupported)
            | Err(ClientError::Canonical(CanonicalWireError::Unknown(_))) => (
                RequestDeliveryState::UNSUPPORTED,
                RequestSendTurn::Unsupported,
                0,
            ),
            Err(ClientError::Refused {
                code: ErrorCode::WORK_REQUIRED,
                retry_after_ms,
                ..
            }) => (
                RequestDeliveryState::RETRY,
                RequestSendTurn::NeedsWork,
                u64::from(retry_after_ms).max(30_000),
            ),
            Err(ClientError::Refused {
                code:
                    ErrorCode::ADMISSION_DENIED
                    | ErrorCode::STALE_CONTROL
                    | ErrorCode::CONTROL_REBUILD_REQUIRED,
                ..
            }) => (
                RequestDeliveryState::RETRY,
                RequestSendTurn::NeedsBootstrap,
                60_000,
            ),
            Err(ClientError::Refused {
                code: ErrorCode::EXPIRED,
                ..
            }) => (RequestDeliveryState::TERMINAL, RequestSendTurn::Waiting, 0),
            Err(ClientError::Refused {
                code: ErrorCode::UPDATE_REQUIRED | ErrorCode::UNSUPPORTED,
                ..
            }) => (
                RequestDeliveryState::UNSUPPORTED,
                RequestSendTurn::Unsupported,
                0,
            ),
            Err(ClientError::Refused { retry_after_ms, .. }) => (
                RequestDeliveryState::RETRY,
                RequestSendTurn::Retry,
                u64::from(retry_after_ms).clamp(30_000, 3_600_000),
            ),
            Err(_) => (RequestDeliveryState::RETRY, RequestSendTurn::Retry, 30_000),
        };
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            store.mailbox().record_request_result(
                account,
                request_id,
                selected,
                copy,
                state,
                now.saturating_add(delay),
            )
        })
        .await
        .map_err(|_| RequestSendError::Blocking)??;
        Ok(turn)
    }
}

fn verify_creator(
    store: &hub_store::Store,
    account: AccountId,
    row: &hub_core::mailbox::storage_types::client_request::ClientRequestIntent,
) -> Result<(), RequestSendError> {
    let identity = store
        .local_identity()
        .map_err(MailboxError::from)?
        .ok_or(RequestSendError::Creator)?;
    let request = row.request.decode()?;
    let certificate = request.mailbox()?.certificate.decode()?;
    if identity.account_id() != account
        || identity.device_id() != certificate.device_id
        || identity.device_generation() != certificate.device_generation
        || request.sender != account
        || request.recipient != row.peer
        || request.request_id != row.request_id
    {
        return Err(RequestSendError::Creator);
    }
    let current = store
        .mailbox()
        .control_authority_snapshot(
            account,
            account,
            certificate.device_id,
            certificate.device_generation,
        )?
        .ok_or(RequestSendError::Creator)?;
    let device = current.current_device().ok_or(RequestSendError::Creator)?;
    if !current.active()
        || current.known_revoked()
        || device.signing_public_key.as_bytes() != &certificate.signing_key
        || device.encryption_public_key.as_bytes() != &certificate.encryption_key
    {
        return Err(RequestSendError::Creator);
    }
    hub_crypto::mailbox::verify_request_author(&request, row.peer, &certificate)
        .map_err(MailboxError::from)?;
    Ok(())
}
