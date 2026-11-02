//! Event-driven current own-history worker; every pass is bounded and failures back off.
use super::*;
use crate::{
    StateInvalidationScope,
    mailbox::{
        fetch::{FetchError, FetchOpportunity},
        own_send::{OwnSendReport, OwnSendRuntime},
        resources::AccountResources,
    },
};
use hub_crypto::DeviceKeyBundle;
use hub_net::IrohEndpoint;
use hub_store::{
    LocalIdentity,
    mailbox::{MailboxError, send_intent::SendKey},
};
use std::collections::VecDeque;
use tokio::{sync::broadcast, task::JoinHandle, time::timeout_at};
use tokio_util::sync::CancellationToken;

/// Starts one account carrier under the existing history runtime and cancellation owner.
pub(in crate::dm_history) fn spawn(
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    identity: LocalIdentity,
    device: Arc<DeviceKeyBundle>,
    cancel: CancellationToken,
) -> JoinHandle<()> {
    #[cfg(test)]
    let configured = super::test_support::take(&app);
    let clock = CarrierClock::System;
    #[cfg(test)]
    let clock = configured.as_ref().map_or(clock, |config| config.clock);
    let worker = Worker {
        app,
        endpoint,
        identity,
        device,
        clock,
        scan: Default::default(),
        puts: VecDeque::new(),
        failures: 0,
        selection: None,
        #[cfg(test)]
        hook: configured.map(|config| config.hook),
    };
    tokio::spawn(worker.run(cancel))
}

/// Existing history runtime's bounded own-carrier owner.
pub(super) struct Worker {
    /// Current shared application.
    pub(super) app: Arc<HubApp>,
    /// Existing account endpoint.
    pub(super) endpoint: IrohEndpoint,
    /// Exact local identity captured at runtime start.
    pub(super) identity: LocalIdentity,
    /// Existing unlocked active device.
    pub(super) device: Arc<DeviceKeyBundle>,
    /// Corrected source clock.
    pub(super) clock: CarrierClock,
    scan: super::turn::Scan,
    puts: VecDeque<Instant>,
    failures: u32,
    // Cancellation may stop awaiting a disk job; shutdown still owns its join.
    selection: Option<JoinHandle<Result<super::turn::Batch, CarrierError>>>,
    #[cfg(test)]
    /// Scripted transport for a focused worker test.
    pub(super) hook: Option<super::test_support::SubmitHook>,
}
impl Worker {
    async fn run(mut self, cancel: CancellationToken) {
        let mut events = self.app.subscribe_state_invalidations();
        let mut open = true;
        let mut wake = Some(Instant::now());
        loop {
            if wake.is_some_and(|at| at <= Instant::now()) {
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => break,
                    next = self.step() => wake = next,
                }
            }
            tokio::select! {
                () = cancel.cancelled() => break,
                () = deadline(wake) => {},
                event = events.recv(), if open => match event {
                    Ok(event) if event.account_id == self.identity.account_id() => {
                        if event.scopes.as_slice().iter().any(|scope| matches!(scope,
                            StateInvalidationScope::DmHistory | StateInvalidationScope::Conversation {..}
                            | StateInvalidationScope::Activity | StateInvalidationScope::AccountProjection
                            | StateInvalidationScope::NetworkRoutes)) {
                            self.scan.wake_at_ms = Some(self.clock.now_ms(&self.app).unwrap_or(0)); wake = Some(Instant::now());
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {self.scan.wake_at_ms = Some(self.clock.now_ms(&self.app).unwrap_or(0)); wake = Some(Instant::now());}
                    Err(broadcast::error::RecvError::Closed) => open = false,
                    _ => {},
                }
            }
        }
        // Phase 6 attaches the separate bounded secondary top-up selection here.
        let _ = tokio::time::timeout(SHUTDOWN_FLUSH, async {
            if let Some(selection) = self.selection.take() {
                let _ = selection.await;
            }
            for _ in 0..PACE_SUBMITS {
                if self.step().await.is_none_or(|next| next > Instant::now()) {
                    break;
                }
            }
        })
        .await;
    }
    async fn step(&mut self) -> Option<Instant> {
        match self.turn().await {
            Ok(next) => {
                self.failures = 0;
                next
            }
            Err(CarrierError::Fetch(FetchError::Busy)) => {
                Some(Instant::now() + Duration::from_secs(1))
            }
            Err(error) => {
                tracing::debug!(?error, "own history placement remains pending");
                self.failures = self.failures.saturating_add(1);
                let delay = crate::RetryPolicy::default().next_retry_at_with_entropy(
                    0,
                    self.failures.saturating_sub(1),
                    hub_core::ids::DeliveryId::from_bytes([0; 16]),
                    &mut hub_crypto::OsEntropy,
                );
                Some(Instant::now() + Duration::from_millis(delay))
            }
        }
    }
    async fn turn(&mut self) -> Result<Option<Instant>, CarrierError> {
        let now = self.clock.now_ms(&self.app).ok_or(CarrierError::Clock)?;
        let resources = self.app.mailbox_resources.get(self.identity.account_id())?;
        let until = Instant::now() + crate::mailbox::fetch::MAX_FETCH_TIME;
        let permit = timeout_at(until, Arc::clone(&resources.setup).acquire_owned())
            .await
            .map_err(|_| FetchError::Busy)?
            .map_err(|_| FetchError::Poisoned)?;
        let app = Arc::downgrade(&self.app);
        let device = Arc::clone(&self.device);
        let identity = self.identity;
        let scan = self.scan.clone();
        let select = move || {
            let _permit = permit;
            let app = app.upgrade().ok_or(MailboxError::StateChanged)?;
            super::turn::select(&app, &device, identity, scan, now)
        };
        // Scripted virtual-time tests finish disk selection before advancing timers.
        #[cfg(test)]
        let inline = self.hook.is_some();
        #[cfg(not(test))]
        let inline = false;
        let batch = if inline {
            select()?
        } else {
            let selection = self.selection.insert(tokio::task::spawn_blocking(select));
            let completed = timeout_at(until, selection)
                .await
                .map_err(|_| FetchError::Deadline)?;
            self.selection = None;
            completed.map_err(|_| FetchError::Poisoned)??
        };
        if batch.key.is_some() {
            while self
                .puts
                .front()
                .is_some_and(|at| at.elapsed() >= PACE_WINDOW)
            {
                self.puts.pop_front();
            }
            if self.puts.len() >= PACE_SUBMITS {
                return Ok(self.puts.front().map(|at| *at + PACE_WINDOW));
            }
        }
        self.scan = batch.scan;
        let mut next = batch.wake_at_ms;
        if let Some(key) = batch.key {
            let opportunity = resources.fetch.begin_until(until).await?;
            let current = self.clock.now_ms(&self.app).ok_or(CarrierError::Clock)?;
            let result = timeout_at(
                until,
                self.send(key, Arc::clone(&resources), current, opportunity),
            )
            .await
            .map_err(|_| CarrierError::from(FetchError::Deadline))
            .and_then(|result| result);
            if !result.as_ref().is_ok_and(|report| report.copy.is_none()) {
                self.puts.push_back(Instant::now());
            }
            if let Some(at) = result?.due_at_ms {
                self.scan.wake_at_ms = super::turn::earlier(self.scan.wake_at_ms, at);
                next = Some(next.map_or(at, |old| old.min(at)));
            }
        }
        let current = self.clock.now_ms(&self.app).ok_or(CarrierError::Clock)?;
        Ok(next.map(|at| Instant::now() + Duration::from_millis(at.saturating_sub(current))))
    }
    async fn send(
        &self,
        key: SendKey,
        resources: Arc<AccountResources>,
        now_ms: u64,
        opportunity: FetchOpportunity,
    ) -> Result<OwnSendReport, CarrierError> {
        #[cfg(test)]
        if let Some(hook) = &self.hook {
            return super::test_support::send(self, key, hook, now_ms).await;
        }
        let report = OwnSendRuntime {
            store: self.app.shared_store(),
            device: Arc::clone(&self.device),
            resources,
            endpoint: &self.endpoint,
            catalog: self.app.mailbox_catalog()?,
        }
        .opportunity(key, now_ms, opportunity)
        .await?;
        if report.reconcile {
            self.app.wake_account_sync_for_unverified_copy(key.account);
            let _ = self.app.publish_state_invalidation(
                key.account,
                [crate::StateInvalidationScope::NetworkRoutes],
            );
        }
        tracing::debug!(
            committed = report.committed,
            copy_observed = report.copy.is_some(),
            "own history placement turn ended"
        );
        Ok(report)
    }
}
async fn deadline(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}
/// Local carrier failures retain current source or exact send work for its next opportunity.
#[derive(Debug, thiserror::Error)]
pub(in crate::dm_history) enum CarrierError {
    /// The shared account opportunity is unavailable or ended.
    #[error(transparent)]
    Fetch(#[from] FetchError),
    /// Current immutable repository evidence changed or could not commit.
    #[error(transparent)]
    Repository(#[from] MailboxError),
    /// Current own source could not be read.
    #[error(transparent)]
    Archive(#[from] hub_store::MessageArchiveStoreError),
    /// Current canonical metadata is malformed or unknown.
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    /// Current slot/Put/Status operation failed under its existing allowance.
    #[error(transparent)]
    Send(#[from] crate::mailbox::own_send::OwnSendError),
    /// The corrected source clock is unavailable.
    #[error("own history clock unavailable")]
    Clock,
}
