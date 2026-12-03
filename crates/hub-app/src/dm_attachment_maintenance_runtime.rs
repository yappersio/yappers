//! Current DM source-pin maintenance. No legacy offer/provider-book traffic.
//!
//! Code review app-sync-dm #11 / app-runtimes #17: no timer. A DM removal's request wakes it; a
//! pass that found a source not settled yet retries with a capped backoff, and after
//! [`MAX_RETRIES`] waits for the next request. The file-index repair runs to its end at start and
//! on each wake, then costs nothing until the next one (B1: it no longer ticks every 250 ms).
use crate::{ContentResourceSignals, HubApp, dm_pin_reconciliation::Reconciled};
use hub_crypto::DeviceKeyBundle;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    time::Instant,
};

/// Retries of a pass that stays pending before the runtime waits for the next request.
const MAX_RETRIES: u32 = 6;
const RETRY_CAP: Duration = Duration::from_secs(30 * 60);

pub(crate) struct DmAttachmentMaintenanceRuntimeConfig {
    /// The first retry of a pending pass; later ones double up to [`RETRY_CAP`].
    pub(crate) retry_base: Duration,
}
impl Default for DmAttachmentMaintenanceRuntimeConfig {
    fn default() -> Self {
        Self {
            retry_base: Duration::from_secs(60),
        }
    }
}
pub(crate) struct DmAttachmentMaintenanceRuntime {
    actor: crate::runtime_actor::ActorHandle<
        oneshot::Sender<()>,
        Result<usize, DmAttachmentMaintenanceRuntimeError>,
    >,
    /// P5: the startup repair reads it between pages, so a shutdown never waits for a whole index.
    shutdown: Arc<AtomicBool>,
}
impl DmAttachmentMaintenanceRuntime {
    pub(crate) fn spawn(
        app: Arc<HubApp>,
        device: Arc<DeviceKeyBundle>,
        signals: watch::Receiver<ContentResourceSignals>,
        config: DmAttachmentMaintenanceRuntimeConfig,
    ) -> Result<Self, DmAttachmentMaintenanceRuntimeError> {
        if config.retry_base.is_zero() {
            return Err(DmAttachmentMaintenanceRuntimeError::InvalidConfig);
        }
        let (commands, rx) = mpsc::channel(1);
        let (startup_tx, startup) = oneshot::channel();
        let shutdown = Arc::new(AtomicBool::new(false));
        let join = tokio::spawn(run(
            app,
            device,
            signals,
            config,
            rx,
            startup_tx,
            Arc::clone(&shutdown),
        ));
        Ok(Self {
            actor: crate::runtime_actor::ActorHandle::new(commands, Some(startup), join),
            shutdown,
        })
    }
    pub(crate) async fn wait_startup(
        &mut self,
    ) -> Result<usize, DmAttachmentMaintenanceRuntimeError> {
        self.actor.wait_startup().await?
    }
    pub(crate) async fn shutdown(mut self) -> Result<(), DmAttachmentMaintenanceRuntimeError> {
        self.shutdown.store(true, Ordering::Release);
        Ok(self.actor.shutdown(|reply| reply).await?)
    }
}
impl From<crate::runtime_actor::ActorError> for DmAttachmentMaintenanceRuntimeError {
    fn from(error: crate::runtime_actor::ActorError) -> Self {
        use crate::runtime_actor::ActorError;
        match error {
            ActorError::Closed => Self::RuntimeClosed,
            ActorError::StartupAlreadyObserved => Self::StartupAlreadyObserved,
            ActorError::Join => Self::RuntimeJoin,
        }
    }
}
async fn run(
    app: Arc<HubApp>,
    device: Arc<DeviceKeyBundle>,
    signals: watch::Receiver<ContentResourceSignals>,
    config: DmAttachmentMaintenanceRuntimeConfig,
    mut commands: mpsc::Receiver<oneshot::Sender<()>>,
    startup: oneshot::Sender<Result<usize, DmAttachmentMaintenanceRuntimeError>>,
    shutdown: Arc<AtomicBool>,
) {
    let _ = repair(Arc::clone(&app), Arc::clone(&device), &shutdown).await;
    let first = reconcile(Arc::clone(&app), Arc::clone(&device), true, true).await;
    let mut attempts = 0;
    let mut retry_at = next_retry(first.as_ref().ok(), &mut attempts, config.retry_base);
    let _ = startup.send(settle_startup_result(
        first.map(|reconciled| reconciled.removed),
    ));
    // Resource signals (network, battery) change nothing about which DM names a file.
    drop(signals);
    loop {
        tokio::select! {
            shutdown = commands.recv() => {
                if let Some(reply) = shutdown {
                    let _ = reply.send(());
                }
                break;
            },
            () = app.dm_pin_cleanup_requested() => {
                attempts = 0;
                let _ = repair(Arc::clone(&app), Arc::clone(&device), &shutdown).await;
            },
            () = sleep_until(retry_at) => {}
        }
        let result = reconcile(Arc::clone(&app), Arc::clone(&device), true, false).await;
        if let Err(error) = &result {
            tracing::warn!(?error, "DM attachment pin maintenance deferred");
        }
        retry_at = next_retry(result.as_ref().ok(), &mut attempts, config.retry_base);
    }
}

/// When a pass that is pending or failed (`None`) runs again: doubling from `base` up to
/// [`RETRY_CAP`], and not at all after [`MAX_RETRIES`] until the next request.
fn next_retry(
    reconciled: Option<&Reconciled>,
    attempts: &mut u32,
    base: Duration,
) -> Option<Instant> {
    if reconciled.is_some_and(|reconciled| reconciled.more) {
        return Some(Instant::now() + Duration::from_millis(1));
    }
    if reconciled.is_some_and(|reconciled| !reconciled.pending) {
        *attempts = 0;
        return None;
    }
    *attempts = attempts.saturating_add(1);
    (*attempts <= MAX_RETRIES).then(|| {
        Instant::now() + crate::backoff::capped_doubling(*attempts, base, MAX_RETRIES, RETRY_CAP)
    })
}

/// [`next_retry`]'s delay from now, for its schedule test.
#[cfg(test)]
pub(crate) fn next_retry_for_test(
    reconciled: Option<&Reconciled>,
    attempts: &mut u32,
    base: Duration,
) -> Option<Duration> {
    let now = Instant::now();
    next_retry(reconciled, attempts, base).map(|at| at - now)
}

async fn sleep_until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}
// Only deferrable pin cleanup is nonfatal at startup. maybe_reconcile owns
// its retry flag/deadline; this adapter does not alter those or any reference.
pub(crate) fn settle_startup_result(
    result: Result<usize, DmAttachmentMaintenanceRuntimeError>,
) -> Result<usize, DmAttachmentMaintenanceRuntimeError> {
    match result {
        Err(DmAttachmentMaintenanceRuntimeError::Cleanup) => {
            tracing::warn!("DM attachment pin cleanup deferred during startup");
            Ok(0)
        }
        other => other,
    }
}

fn require_current_device(
    app: &HubApp,
    device: &DeviceKeyBundle,
) -> Result<hub_core::ids::AccountId, DmAttachmentMaintenanceRuntimeError> {
    let identity = app
        .store()
        .local_identity()
        .map_err(|_| DmAttachmentMaintenanceRuntimeError::LocalIdentityUnavailable)?
        .ok_or(DmAttachmentMaintenanceRuntimeError::LocalIdentityUnavailable)?;
    if identity.device_id() != device.device_id()
        || identity.device_generation() != device.generation()
    {
        return Err(DmAttachmentMaintenanceRuntimeError::LocalIdentityUnavailable);
    }
    let authority = app
        .current_manifest_authority(identity.account_id())
        .map_err(|_| DmAttachmentMaintenanceRuntimeError::LocalIdentityUnavailable)?;
    if !authority
        .manifest()
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .any(|entry| {
            entry.device_id == device.device_id()
                && entry.device_generation == device.generation()
                && entry.iroh_endpoint_id == identity.iroh_endpoint_id()
                && entry.signing_public_key == device.signing_key().public_key()
                && entry.encryption_public_key == device.encryption_key().public_key()
        })
    {
        return Err(DmAttachmentMaintenanceRuntimeError::LocalIdentityUnavailable);
    }
    Ok(identity.account_id())
}

/// Runs the file-index repair to its end: the device is checked once, then page after page until
/// the store reports nothing left (a page that is not needed is a read, not a write), or until
/// shutdown is set between pages (P5).
async fn repair(
    app: Arc<HubApp>,
    device: Arc<DeviceKeyBundle>,
    shutdown: &Arc<AtomicBool>,
) -> Result<(), DmAttachmentMaintenanceRuntimeError> {
    let shutdown = Arc::clone(shutdown);
    tokio::task::spawn_blocking(move || {
        let account = require_current_device(&app, &device)?;
        repair_pages(&shutdown, || {
            crate::dm_pin_reconciliation::repair_page(&app, account)
                .map_err(|_| DmAttachmentMaintenanceRuntimeError::Cleanup)
        })
    })
    .await
    .map_err(|_| DmAttachmentMaintenanceRuntimeError::Worker)?
}

/// Runs `page` until it answers false or `shutdown` is set; checked between pages.
fn repair_pages(
    shutdown: &AtomicBool,
    mut page: impl FnMut() -> Result<bool, DmAttachmentMaintenanceRuntimeError>,
) -> Result<(), DmAttachmentMaintenanceRuntimeError> {
    while !shutdown.load(Ordering::Acquire) {
        if !page()? {
            break;
        }
    }
    Ok(())
}

async fn reconcile(
    app: Arc<HubApp>,
    device: Arc<DeviceKeyBundle>,
    force: bool,
    startup: bool,
) -> Result<Reconciled, DmAttachmentMaintenanceRuntimeError> {
    tokio::task::spawn_blocking(move || {
        let account = require_current_device(&app, &device)?;
        let now_ms = hub_core::time::unix_now_ms()
            .map_err(|_| DmAttachmentMaintenanceRuntimeError::Clock)?;
        match crate::dm_pin_reconciliation::maybe_reconcile(
            &app, &device, account, now_ms, force, startup,
        ) {
            Ok(reconciled) => Ok(reconciled),
            Err(()) => {
                // A device/authority change during the scan is fatal, rather than
                // accidentally hidden inside the helper's opaque cleanup error.
                require_current_device(&app, &device)?;
                Err(DmAttachmentMaintenanceRuntimeError::Cleanup)
            }
        }
    })
    .await
    .map_err(|_| DmAttachmentMaintenanceRuntimeError::Worker)?
}
#[derive(Debug, thiserror::Error)]
pub enum DmAttachmentMaintenanceRuntimeError {
    #[error("DM attachment maintenance configuration is invalid")]
    InvalidConfig,
    #[error("DM attachment maintenance local identity is unavailable")]
    LocalIdentityUnavailable,
    #[error("DM attachment maintenance clock is unavailable")]
    Clock,
    #[error("DM attachment pin cleanup must be deferred")]
    Cleanup,
    #[error("DM attachment maintenance worker failed")]
    Worker,
    #[error("DM attachment maintenance startup was already observed")]
    StartupAlreadyObserved,
    #[error("DM attachment maintenance runtime is closed")]
    RuntimeClosed,
    #[error("DM attachment maintenance runtime failed to join")]
    RuntimeJoin,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// P5: the start-time repair stops between pages once shutdown begins.
    #[test]
    fn the_repair_stops_between_pages_after_shutdown() {
        let shutdown = AtomicBool::new(false);
        let mut pages = 0;
        repair_pages(&shutdown, || {
            pages += 1;
            shutdown.store(pages == 2, Ordering::Release);
            Ok(true)
        })
        .unwrap();
        assert_eq!(pages, 2, "the second page sets shutdown and no third runs");
    }

    #[test]
    fn startup_defers_only_cleanup_and_preserves_every_fatal_error_class() {
        assert_eq!(settle_startup_result(Ok(7)).unwrap(), 7);
        assert_eq!(
            settle_startup_result(Err(DmAttachmentMaintenanceRuntimeError::Cleanup)).unwrap(),
            0
        );
        for error in [
            DmAttachmentMaintenanceRuntimeError::InvalidConfig,
            DmAttachmentMaintenanceRuntimeError::LocalIdentityUnavailable,
            DmAttachmentMaintenanceRuntimeError::Clock,
            DmAttachmentMaintenanceRuntimeError::Worker,
            DmAttachmentMaintenanceRuntimeError::StartupAlreadyObserved,
            DmAttachmentMaintenanceRuntimeError::RuntimeClosed,
            DmAttachmentMaintenanceRuntimeError::RuntimeJoin,
        ] {
            let expected = std::mem::discriminant(&error);
            let message = error.to_string();
            let observed = settle_startup_result(Err(error)).unwrap_err();
            assert_eq!(std::mem::discriminant(&observed), expected);
            assert_eq!(observed.to_string(), message);
        }
    }
}
