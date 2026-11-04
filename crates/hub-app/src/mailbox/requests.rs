//! First-contact authority work runs only in explicit foreground opportunities, outside wakes.
use super::acquisition::{
    AcquisitionCoordinator, AcquisitionError, AcquisitionFamily, AcquisitionMode,
    AcquisitionRequest, AcquisitionState, RecordSource,
};
use hub_core::{
    codec::CanonicalWireError,
    mailbox::{
        ids::StoreId,
        request::{RequestPlain, TicketExchange},
        storage_types::client_ticket::{ClientControlJob, ClientControlKind},
    },
    wire::Ed25519PublicKey,
};
use std::sync::Arc;
use tokio::sync::Semaphore;
mod author;
pub(crate) mod eligibility;
mod foreground;
pub use foreground::ControlCompletion;
mod live;
pub(crate) mod network;
pub use author::{AuthoredMailboxRequest, RequestAuthorError, RequestAuthorInput, author_request};
pub use network::RequestNetworkError;
mod send;
mod trust;
pub(crate) use live::LiveControlRequest;
pub use send::{
    PinnedRequestTransport, RequestSendCoordinator, RequestSendError, RequestSendTurn,
    RequestTransport,
};

/// One claimed mailbox control and its original shared record-acquisition admission.
pub(crate) struct MailboxControlRequest {
    pub(crate) admission: super::acquisition::Lease,
    pub(crate) job: ClientControlJob,
    pub(crate) now_ms: u64,
}

/// One finite control turn; verified requests remain local evidence until document admission.
pub enum ControlTurn {
    /// Complete authority requires another existing foreground opportunity.
    Pending,
    /// Authority, logical control evidence and source-copy ACK committed together.
    /// A pending request's reply ticket remains inert until acceptance.
    Installed,
    /// Signed original deadline passed; exact evidence remains retained without an ACK.
    Expired,
}
/// Scoped control failure; callers continue other due jobs and retain exact evidence.
#[derive(Debug, thiserror::Error)]
pub enum ControlError {
    /// Root-bound public discovery did not validate against configured pins.
    #[error(transparent)]
    Discovery(#[from] Box<super::codes::CodeError>),
    /// Current verified evidence could not enter the relationship document.
    #[error(transparent)]
    Admission(#[from] Box<super::request_admission::RequestAdmissionError>),
    /// Latest authority could not be acquired in this opportunity.
    #[error(transparent)]
    Acquisition(#[from] Box<AcquisitionError>),
    /// Local durable control/evidence transaction failed.
    #[error(transparent)]
    Repository(#[from] Box<hub_store::mailbox::MailboxError>),
    /// The exact staged control is malformed or has future critical semantics.
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    /// A carried route or connected source conflicts with the application's trusted service pins.
    #[error("control authority route has no matching trusted local service pin")]
    TrustBinding,
    /// Two completed-control verification jobs already occupy the local bounded pool.
    #[error("control verification allowance exhausted")]
    Busy,
    /// The bounded blocking verification task failed.
    #[error("control verification task failed")]
    Blocking,
}
impl From<AcquisitionError> for ControlError {
    fn from(error: AcquisitionError) -> Self {
        Self::Acquisition(Box::new(error))
    }
}
impl From<hub_store::mailbox::MailboxError> for ControlError {
    fn from(error: hub_store::mailbox::MailboxError) -> Self {
        Self::Repository(Box::new(error))
    }
}
/// Shared control coordinator reuses the foreground acquisition budget and never starts a timer.
#[derive(Clone)]
pub struct ControlCoordinator {
    acquisition: AcquisitionCoordinator,
    verification: Arc<Semaphore>,
}
impl ControlCoordinator {
    /// Uses the same application-owned acquisition coordinator as ordinary outbound setup.
    pub fn new(acquisition: AcquisitionCoordinator) -> Self {
        Self {
            acquisition,
            verification: Arc::new(Semaphore::new(2)),
        }
    }
    /// Processes one already claimed, signed control over existing privacy-routed sessions.
    /// `pins` is the complete trusted local service registry, independently of
    /// which sources are currently connected; carried introductions never add trust.
    pub(crate) async fn opportunity<S: RecordSource>(
        &self,
        store: Arc<hub_store::Store>,
        input: MailboxControlRequest,
        sources: &[S],
        pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
        entropy: &mut impl hub_crypto::EntropySource,
    ) -> Result<ControlTurn, ControlError> {
        let MailboxControlRequest {
            admission,
            job,
            now_ms,
        } = input;
        if !self.acquisition.owns(&admission, job.account, job.peer) {
            return Err(ControlError::TrustBinding);
        }
        let db = Arc::clone(&store);
        let claimed = job.clone();
        let held = admission.clone();
        let guard = Arc::clone(&self.verification)
            .try_acquire_owned()
            .map_err(|_| ControlError::Busy)?;
        let job = tokio::task::spawn_blocking(move || {
            let (_guard, _held) = (guard, held);
            let actual = db
                .mailbox()
                .control_job(claimed.account, claimed.store, claimed.copy_id)?
                .ok_or(hub_store::mailbox::MailboxError::NotFound)?;
            let staged =
                hub_core::mailbox::storage_types::client_ticket::ClientControlState::STAGED;
            if actual != claimed || actual.state != staged {
                return Err(hub_store::mailbox::MailboxError::StateChanged);
            }
            Ok::<_, hub_store::mailbox::MailboxError>(actual)
        })
        .await
        .map_err(|_| ControlError::Blocking)??;
        if job.not_after <= now_ms {
            let held = admission.clone();
            tokio::task::spawn_blocking(move || {
                let _held = held;
                store
                    .mailbox()
                    .expire_control(job.account, job.store, job.copy_id, now_ms)
            })
            .await
            .map_err(|_| ControlError::Blocking)??;
            return Ok(ControlTurn::Expired);
        }
        let result = self
            .run(
                Arc::clone(&store),
                job.clone(),
                sources,
                pins,
                now_ms,
                entropy,
                admission.clone(),
            )
            .await;
        let unknown = result.as_ref().is_err_and(is_unknown);
        let changed = matches!(
            &result,
            Err(ControlError::Acquisition(error)) if matches!(error.as_ref(), AcquisitionError::Binding)
        );
        if unknown || changed {
            let held = admission.clone();
            tokio::task::spawn_blocking(move || {
                let _held = held;
                if unknown {
                    store
                        .mailbox()
                        .retain_control_unknown(job.account, job.store, job.copy_id)
                } else {
                    store
                        .mailbox()
                        .clear_control_authority_job(job.account, job.store, job.copy_id)
                }
            })
            .await
            .map_err(|_| ControlError::Blocking)??;
        }
        result
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "Request acquisition binds immutable job evidence, source pins and entropy to the original admitted lease."
    )]
    async fn run<S: RecordSource>(
        &self,
        store: Arc<hub_store::Store>,
        job: ClientControlJob,
        sources: &[S],
        pins: impl Fn(StoreId) -> Option<Ed25519PublicKey>,
        now_ms: u64,
        entropy: &mut impl hub_crypto::EntropySource,
        admission: super::acquisition::Lease,
    ) -> Result<ControlTurn, ControlError> {
        let started = std::time::Instant::now();
        let locator = if job.kind == ClientControlKind::REQUEST {
            hub_core::codec::decode_canonical_body::<RequestPlain>(job.body.as_slice())?
                .mailbox()?
                .authority
                .decode()?
        } else {
            hub_core::codec::decode_canonical_body::<TicketExchange>(job.body.as_slice())?
                .authority
                .decode()?
        };
        let pins = trust::pinned_sources(&locator, sources, pins)?;
        let mut attempt = [0; 16];
        attempt.copy_from_slice(job.identity.get(..16).ok_or(
            hub_store::mailbox::MailboxError::Integrity("control attempt identity"),
        )?);
        if attempt == [0; 16] {
            return Err(
                hub_store::mailbox::MailboxError::Integrity("control attempt identity").into(),
            );
        }
        let request = AcquisitionRequest {
            account: job.account,
            peer: job.peer,
            attempt,
            resume: job.authority_job,
            family: AcquisitionFamily::LatestAuthority(locator),
            mode: AcquisitionMode::Automatic,
        };
        let acquired = self
            .acquisition
            .opportunity_admitted(
                Arc::clone(&store),
                request,
                sources,
                now_ms,
                entropy,
                admission.clone(),
            )
            .await;
        let turn = acquired?;
        let permit = Arc::clone(&self.verification)
            .try_acquire_owned()
            .map_err(|_| ControlError::Busy)?;
        tokio::task::spawn_blocking(move || {
            let (_permit, _admission) = (permit, admission);
            let current = now_ms
                .saturating_add(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
            if current >= job.not_after {
                store
                    .mailbox()
                    .expire_control(job.account, job.store, job.copy_id, current)?;
                return Ok(ControlTurn::Expired);
            }
            store.mailbox().set_control_authority_job(
                job.account,
                job.store,
                job.copy_id,
                turn.job,
            )?;
            match turn.state {
                AcquisitionState::Latest(latest) => {
                    let prepared = store.mailbox().prepare_staged_control(
                        job.account,
                        job.store,
                        job.copy_id,
                        latest.into_authority(),
                        current,
                        |source| {
                            pins.iter()
                                .find(|(id, _)| *id == source)
                                .map(|(_, pin)| *pin)
                        },
                    )?;
                    store.mailbox().commit_staged_control(prepared)?;
                    Ok::<_, ControlError>(ControlTurn::Installed)
                }
                AcquisitionState::Pending | AcquisitionState::Staged => Ok(ControlTurn::Pending),
            }
        })
        .await
        .map_err(|_| ControlError::Blocking)?
    }
}
#[cfg(test)]
mod tests;

fn is_unknown(error: &ControlError) -> bool {
    match error {
        ControlError::Canonical(CanonicalWireError::Unknown(_)) => true,
        ControlError::Repository(error) => repository_unknown(error),
        ControlError::Acquisition(error) => match error.as_ref() {
            AcquisitionError::Repository(error) => repository_unknown(error),
            AcquisitionError::Canonical(CanonicalWireError::Unknown(_))
            | AcquisitionError::Unsupported => true,
            AcquisitionError::Authority(error) => error.is_unknown(),
            _ => false,
        },
        _ => false,
    }
}

fn repository_unknown(error: &hub_store::mailbox::MailboxError) -> bool {
    use hub_store::mailbox::MailboxError;
    matches!(
        error,
        MailboxError::Canonical(CanonicalWireError::Unknown(_))
            | MailboxError::Unsupported(_)
            | MailboxError::Crypto(hub_crypto::CryptoError::UnsupportedMailboxBody)
    )
}
