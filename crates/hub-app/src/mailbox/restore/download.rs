//! One explicit bounded recovery turn over Recovery Auth and encrypted RecordGet.
//! Completed candidates contribute evidence only; gathered publisher checks precede install.
#![deny(missing_docs, warnings)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use super::{RecoveryCandidate, read_recovery_staged_with_root};
use crate::{
    HubApp,
    mailbox::{
        acquisition::{
            AcquisitionError, AcquisitionFamily, AcquisitionMode, AcquisitionRequest,
            AcquisitionState,
        },
        authority::AuthorityError,
        connections::recovery::{self, RecoveryConnect, RecoveryConnectError},
        fetch::FetchError,
    },
};
use hub_core::mailbox::ids::StoreId;
use hub_crypto::{OsEntropy, RootVaultSession};
use hub_net::IrohEndpoint;
use std::sync::Arc;

/// Durable caller-owned selection for one explicitly initiated recovery attempt.
pub struct RecoveryDownload<'a> {
    /// Already unlocked root vault; words are never exported by this transport.
    pub root: &'a RootVaultSession,
    /// Stable nonzero explicit retry identity; reconnect/restart retain its allowance.
    pub attempt: [u8; 16],
    /// Exact staging continuation returned by the previous turn at this source.
    pub resume: Option<[u8; 16]>,
    /// Installed/configured source; an arbitrary endpoint or introduction is insufficient.
    pub store: StoreId,
    /// Corrected time at turn admission, in Unix milliseconds.
    pub now_ms: u64,
}

/// One turn never drains a full batch or installs authority, keys or membership.
pub struct RecoveryDownloadTurn {
    /// Durable encrypted page staging identity to retain for the next opportunity.
    pub job: [u8; 16],
    /// Complete opened candidate, still subject to gathered-source publisher checks.
    pub candidate: Option<RecoveryCandidate>,
}

/// Scoped recovery failures leave exact encrypted staging available for review/retry.
#[derive(Debug, thiserror::Error)]
pub enum RecoveryDownloadError {
    /// Original account admission, local capacity or setup failed.
    #[error(transparent)]
    Opportunity(#[from] Box<FetchError>),
    /// A bounded page acquisition/continuation failed.
    #[error(transparent)]
    Acquisition(#[from] Box<AcquisitionError>),
    /// Root derivation or complete recovery record verification failed.
    #[error(transparent)]
    Record(#[from] Box<AuthorityError>),
    /// Expected account, configured source or completed record family disagrees.
    #[error("recovery download scope is invalid")]
    Binding,
    /// A bounded verification worker could not finish.
    #[error("recovery verification worker failed")]
    Blocking,
}

/// Downloads at most one coordinator turn from one configured recovery source.
/// Setup and encrypted pages share the original account deadline and one-MiB
/// budget. A separate recovery-role pool avoids reusing a slot-authenticated TLS
/// identity. Only an existing foreground/restore trigger may start another turn.
pub async fn download_recovery(
    app: &HubApp,
    endpoint: &IrohEndpoint,
    input: RecoveryDownload<'_>,
) -> Result<RecoveryDownloadTurn, RecoveryDownloadError> {
    if input.attempt == [0; 16] {
        return Err(RecoveryDownloadError::Binding);
    }
    let account = input.root.root().account_id();
    let resources = app.mailbox_resources.get(account).map_err(Box::new)?;
    let opportunity = resources.fetch.begin_wait().await.map_err(Box::new)?;
    let lease = app
        .mailbox_acquisition
        .enter_fetch(&opportunity, account)
        .map_err(Box::new)?;
    let catalog = app
        .mailbox_catalog()
        .map_err(FetchError::from)
        .map_err(Box::new)?;
    let configured = catalog
        .get(input.store)
        .ok_or(RecoveryDownloadError::Binding)?;
    let root = input
        .root
        .mailbox_root(input.store)
        .map_err(AuthorityError::from)
        .map_err(Box::new)?;
    let source = recovery::connect(
        opportunity,
        &resources.recovery_client,
        RecoveryConnect {
            account,
            endpoint,
            configured,
            root: &root,
            now_ms: input.now_ms,
        },
        &mut OsEntropy,
    )
    .await
    .map_err(|error| match error {
        RecoveryConnectError::Fetch(error) => RecoveryDownloadError::Opportunity(Box::new(error)),
        RecoveryConnectError::Source(error) => RecoveryDownloadError::Acquisition(Box::new(error)),
    })?;
    let request = AcquisitionRequest {
        account: source.opportunity().account(),
        peer: account,
        // Reuse exact encrypted pages across attended runs; each run keeps its own byte allowance.
        attempt: hub_store::mailbox::acquisition::recovery_attempt(account.as_bytes()),
        resume: input.resume,
        family: AcquisitionFamily::Recovery { record_id: None },
        mode: AcquisitionMode::ExplicitRecovery(input.attempt),
    };
    let read_lease = lease.clone();
    let turn = app
        .mailbox_acquisition
        .opportunity_limited(
            app.shared_store(),
            request,
            std::slice::from_ref(&source),
            input.now_ms,
            &mut OsEntropy,
            lease,
            // Three maximum encrypted replies plus setup fit the shared one-MiB
            // allowance. A final latest-head recheck may require the next turn.
            3,
        )
        .await
        .map_err(Box::new)?;
    match turn.state {
        AcquisitionState::Pending => Ok(RecoveryDownloadTurn {
            job: turn.job,
            candidate: None,
        }),
        AcquisitionState::Latest(_) => Err(RecoveryDownloadError::Binding),
        AcquisitionState::Staged => {
            let permit = Arc::clone(&resources.setup)
                .try_acquire_owned()
                .map_err(|_| RecoveryDownloadError::Opportunity(Box::new(FetchError::Busy)))?;
            let lease = source.opportunity().lease();
            let store = app.shared_store();
            let job = turn.job;
            let job_work = tokio::task::spawn_blocking(move || {
                let (_permit, _lease, _global) = (permit, lease, read_lease);
                read_recovery_staged_with_root(&store, account, job, &root, |store| {
                    catalog.pin(store).map(|pin| pin.service_key())
                })
            });
            let candidate = tokio::time::timeout_at(source.opportunity().deadline(), job_work)
                .await
                .map_err(|_| RecoveryDownloadError::Opportunity(Box::new(FetchError::Deadline)))?
                .map_err(|_| RecoveryDownloadError::Blocking)?
                .map_err(Box::new)?;
            Ok(RecoveryDownloadTurn {
                job,
                candidate: Some(candidate),
            })
        }
    }
}
