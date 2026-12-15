//! A4: the account's sealed sibling locator, so a device restored from the recovery words
//! alone finds a live device of its own account while the mailbox is down.
//!
//! - **What.** ONE record per account (`hub_core::sibling_locator::SiblingLocator`): the device,
//!   endpoint and relay one live sibling runs at, and the account's newest known mailbox
//!   recovery record per store. Sealed under keys only the account root derives
//!   (`hub_crypto::sibling_locator`), under a day-long epoch's pkarr key, through the same
//!   registry path the restore locator uses ([`super::friends::locator_registry`]).
//! - **When.** Every online device that holds the root's derived recovery material checks the
//!   epoch's record [`FIRST_AFTER`] after its start and then every 60 to 90 minutes
//!   ([`REPUBLISH_EVERY`], jittered; [`RETRY_AFTER`] after a failure). A record another device
//!   wrote within [`FRESH_FOR`] that already names every recovery head this device knows
//!   stands; otherwise this device writes itself, carrying the newer heads of both. The idle
//!   cost is one record per refresh, whatever the number of Spaces, friends or messages.
//! - **Restore.** A words-only restore reads the record ([`fetch`]) beside its mailbox read.
//!   The recovery heads refuse a mailbox record older than the account's newest one (C4b). After
//!   Ready the named sibling's relay is the dial hint for the ordinary sibling sync
//!   ([`HubApp::sibling_dial_hint`]), which brings the Space directory, contacts and DM history.
//!   With no sibling online the restore runs on the mailbox and friends paths, and a record
//!   still standing keeps guarding the recovery read.
use std::{sync::Arc, time::Duration};

use hub_core::{
    bounded::{BoundedString, BoundedVec},
    codec::{decode_canonical_body, encode_canonical_body},
    ids::{AccountId, DeviceId, IrohEndpointId},
    mailbox::{ids::StoreId, records::RecordKind},
    sibling_locator::{SIBLING_LOCATOR_RECOVERY_HEADS, SiblingLocator, SiblingLocatorRecoveryHead},
    wire::WireVersion,
};
use hub_crypto::{
    EntropySource, OsEntropy,
    sibling_locator::{SiblingLocatorKeys, sibling_locator_epoch},
};
use hub_net::{IrohEndpoint, IrohEndpointAddr, short_code_registry::ShortCodeRegistry};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::HubApp;

/// How often the record is checked and, when needed, written: within the two hours a mainline
/// record lives.
pub(crate) const REPUBLISH_EVERY: (Duration, Duration) =
    (Duration::from_secs(60 * 60), Duration::from_secs(90 * 60));
/// The first check waits out a start's burst of work.
pub(crate) const FIRST_AFTER: Duration = Duration::from_secs(30);
/// How soon a failed write is tried again.
pub(crate) const RETRY_AFTER: Duration = Duration::from_secs(5 * 60);
/// Another device's record this young stands: well under the shortest refresh wait, so a
/// record of a device that went offline is replaced within one refresh.
pub(crate) const FRESH_FOR: Duration = Duration::from_secs(30 * 60);
/// How long a restore waits for the record before its mailbox read goes on without it.
pub(crate) const RESTORE_TIMEOUT: Duration = Duration::from_secs(20);

/// Why a write or a read did not complete.
#[derive(Debug, thiserror::Error)]
pub(crate) enum SiblingLocatorError {
    #[error(transparent)]
    Registry(#[from] hub_net::short_code_registry::ShortCodeRegistryError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
}

/// What one check did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PublishOutcome {
    /// This device wrote the epoch's record.
    Published,
    /// Another device's fresh record names every head this device knows.
    Fresh,
}

/// Merges two head lists: the higher revision per store, at most
/// [`SIBLING_LOCATOR_RECOVERY_HEADS`] stores, in store order.
fn merge_heads(
    ours: &[SiblingLocatorRecoveryHead],
    theirs: &[SiblingLocatorRecoveryHead],
) -> Vec<SiblingLocatorRecoveryHead> {
    let mut merged = std::collections::BTreeMap::<StoreId, SiblingLocatorRecoveryHead>::new();
    for head in ours.iter().chain(theirs) {
        merged
            .entry(head.store)
            .and_modify(|held| {
                if head.revision > held.revision {
                    *held = *head;
                }
            })
            .or_insert(*head);
    }
    merged
        .into_values()
        .take(SIBLING_LOCATOR_RECOVERY_HEADS)
        .collect()
}

async fn read<R>(
    registry: &R,
    keys: &SiblingLocatorKeys,
    epoch: u64,
) -> Result<Option<SiblingLocator>, SiblingLocatorError>
where
    R: ShortCodeRegistry + ?Sized,
{
    let Some(sealed) = registry.resolve(&keys.seed(epoch)).await? else {
        return Ok(None);
    };
    Ok(Some(decode_canonical_body(&keys.open(epoch, &sealed)?)?))
}

/// Writes `own` (its heads merged with the standing record's) as the record of the epoch of
/// `now_ms`, unless another device's record issued within [`FRESH_FOR`], not dated ahead of
/// this clock, already names every head `own` carries.
pub(crate) async fn publish(
    registry: &dyn ShortCodeRegistry,
    keys: &SiblingLocatorKeys,
    mut own: SiblingLocator,
    now_ms: u64,
    entropy: &mut (impl EntropySource + Send),
) -> Result<PublishOutcome, SiblingLocatorError> {
    let epoch = sibling_locator_epoch(now_ms);
    if let Some(current) = read(registry, keys, epoch).await? {
        let merged = merge_heads(own.recovery.as_slice(), current.recovery.as_slice());
        let fresh = current.device_id != own.device_id
            && current.issued_at_ms
                <= now_ms.saturating_add(hub_core::limits::ALLOWED_CLOCK_SKEW_MS)
            && now_ms.saturating_sub(current.issued_at_ms) < FRESH_FOR.as_millis() as u64;
        if fresh && merged.as_slice() == current.recovery.as_slice() {
            return Ok(PublishOutcome::Fresh);
        }
        own.recovery = BoundedVec::new(merged).unwrap_or_default();
    }
    own.issued_at_ms = now_ms;
    let sealed = keys.seal(epoch, &encode_canonical_body(&own)?, entropy)?;
    registry.publish(&keys.seed(epoch), &sealed).await?;
    Ok(PublishOutcome::Published)
}

/// The newest route and all independently opened head observations. Adjacent
/// epochs share the restore deadline, but each keeps its own result.
async fn fetch_with_heads<R>(
    registry: &R,
    keys: &SiblingLocatorKeys,
    now_ms: u64,
) -> Option<(SiblingLocator, Vec<SiblingLocatorRecoveryHead>)>
where
    R: ShortCodeRegistry + ?Sized,
{
    let epoch = sibling_locator_epoch(now_ms);
    let deadline = Instant::now() + RESTORE_TIMEOUT;
    let lookup = |day| async move {
        match tokio::time::timeout_at(deadline, read(registry, keys, day)).await {
            Ok(Ok(locator)) => locator,
            Ok(Err(error)) => {
                tracing::debug!(day, %error, "restore: sibling locator lookup failed");
                None
            }
            Err(_) => {
                tracing::debug!(day, "restore: sibling locator lookup timed out");
                None
            }
        }
    };
    let (today, tomorrow, yesterday) = tokio::join!(
        biased;
        lookup(epoch),
        lookup(epoch.saturating_add(1)),
        async {
            if let Some(day) = epoch.checked_sub(1) {
                lookup(day).await
            } else {
                None
            }
        }
    );
    let locators = [yesterday, tomorrow, today];
    let heads = locators
        .iter()
        .flatten()
        .flat_map(|locator| locator.recovery.as_slice().iter().copied())
        .collect();
    let route = locators
        .into_iter()
        .flatten()
        .max_by_key(|locator| locator.issued_at_ms)?;
    Some((route, heads))
}

#[cfg(test)]
async fn fetch<R: ShortCodeRegistry + ?Sized>(
    registry: &R,
    keys: &SiblingLocatorKeys,
    now_ms: u64,
) -> Result<Option<SiblingLocator>, SiblingLocatorError> {
    Ok(fetch_with_heads(registry, keys, now_ms)
        .await
        .map(|(locator, _)| locator))
}

/// The newest recovery record this device published to each of the account's own stores.
pub(crate) fn own_recovery_heads(
    app: &HubApp,
    account: AccountId,
    device: DeviceId,
    generation: u32,
) -> Vec<SiblingLocatorRecoveryHead> {
    let mailbox = app.store().mailbox();
    let Ok(owned) = mailbox.owned_store_headers(account) else {
        return Vec::new();
    };
    let heads = owned
        .stores
        .into_iter()
        .filter_map(|store| {
            let job = hub_store::mailbox::restore::publication_job(
                account,
                device,
                generation,
                store,
                RecordKind::RECOVERY,
            );
            let publication = mailbox.current_publication(account, job).ok()??;
            if !publication.published() {
                return None;
            }
            let head = publication.head().decode().ok()?;
            Some(SiblingLocatorRecoveryHead {
                store,
                record_id: head.record_id,
                revision: head.revision,
            })
        })
        .collect::<Vec<_>>();
    merge_heads(&heads, &[])
}

/// This device as the record names it, with the recovery heads it knows.
fn own_locator(app: &HubApp, endpoint: &IrohEndpoint) -> Option<SiblingLocator> {
    let identity = app.store().local_identity().ok()??;
    let relay_url = hub_net::shareable_addr(endpoint)
        .relay_urls()
        .next()
        .and_then(|url| BoundedString::new(url.to_string()).ok());
    Some(SiblingLocator {
        version: WireVersion::new(),
        issued_at_ms: 0,
        device_id: identity.device_id(),
        device_generation: identity.device_generation(),
        endpoint_id: IrohEndpointId::from_bytes(*endpoint.id().as_bytes()),
        relay_url,
        recovery: BoundedVec::new(own_recovery_heads(
            app,
            identity.account_id(),
            identity.device_id(),
            identity.device_generation(),
        ))
        .ok()?,
        ext: Default::default(),
    })
}

/// The running locator publisher of one account network.
pub(crate) struct SiblingLocatorPublisher {
    cancel: CancellationToken,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl SiblingLocatorPublisher {
    /// Keeps this device's locator through `registry` until shut down (see the module doc).
    pub(crate) fn spawn(
        app: &Arc<HubApp>,
        registry: Arc<dyn ShortCodeRegistry>,
        keys: SiblingLocatorKeys,
        endpoint: IrohEndpoint,
    ) -> Self {
        let cancel = CancellationToken::new();
        let task = tokio::spawn(run(
            Arc::downgrade(app),
            registry,
            keys,
            endpoint,
            cancel.clone(),
        ));
        Self {
            cancel,
            task: Some(task),
        }
    }

    pub(crate) async fn shutdown(mut self) {
        self.cancel.cancel();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for SiblingLocatorPublisher {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

async fn run(
    app: std::sync::Weak<HubApp>,
    registry: Arc<dyn ShortCodeRegistry>,
    keys: SiblingLocatorKeys,
    endpoint: IrohEndpoint,
    cancel: CancellationToken,
) {
    let mut due = Instant::now() + FIRST_AFTER;
    loop {
        tokio::select! {
            () = cancel.cancelled() => return,
            () = tokio::time::sleep_until(due) => {}
        }
        let Some(app) = app.upgrade() else { return };
        let own = {
            let (app, endpoint) = (Arc::clone(&app), endpoint.clone());
            tokio::task::spawn_blocking(move || own_locator(&app, &endpoint))
                .await
                .ok()
                .flatten()
        };
        drop(app);
        let outcome = match own {
            Some(own) => {
                let now_ms = hub_core::time::unix_now_ms_saturating();
                let mut entropy = OsEntropy;
                tokio::select! {
                    () = cancel.cancelled() => return,
                    outcome = publish(registry.as_ref(), &keys, own, now_ms, &mut entropy) => {
                        outcome
                    }
                }
            }
            None => {
                tracing::debug!("sibling locator: this device is not ready to name itself");
                due = Instant::now() + RETRY_AFTER;
                continue;
            }
        };
        due = match outcome {
            Ok(outcome) => {
                tracing::info!(?outcome, "sibling locator: checked the account's record");
                Instant::now() + super::friends::lookup_delay(REPUBLISH_EVERY, &mut OsEntropy)
            }
            Err(error) => {
                tracing::info!(%error, "sibling locator: writing the record failed");
                Instant::now() + RETRY_AFTER
            }
        };
    }
}

/// A words-only restore's read of the record, bounded by [`RESTORE_TIMEOUT`]; kept on the app
/// for the sibling sync's dial after Ready. `None` when none stands or the read failed.
pub(super) async fn restore_with_heads<R>(
    app: &HubApp,
    registry: &R,
    keys: &SiblingLocatorKeys,
) -> Option<(SiblingLocator, Vec<SiblingLocatorRecoveryHead>)>
where
    R: ShortCodeRegistry + ?Sized,
{
    let (locator, heads) =
        fetch_with_heads(registry, keys, hub_core::time::unix_now_ms_saturating()).await?;
    tracing::info!(
        heads = heads.len(),
        relay = locator.relay_url.is_some(),
        "restore: found a sibling of this account"
    );
    *app.account_restore
        .sibling
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(locator.clone());
    Some((locator, heads))
}

#[cfg(test)]
async fn restore<R: ShortCodeRegistry + ?Sized>(
    app: &HubApp,
    registry: &R,
    keys: &SiblingLocatorKeys,
) -> Option<SiblingLocator> {
    restore_with_heads(app, registry, keys)
        .await
        .map(|(locator, _)| locator)
}

impl HubApp {
    /// A4: the relay the sibling locator a words-only restore read names for `device`, so the
    /// sibling sync can dial it before any signed route of that device is known.
    pub(crate) fn sibling_dial_hint(
        &self,
        device: DeviceId,
        generation: u32,
        endpoint: IrohEndpointId,
    ) -> Option<IrohEndpointAddr> {
        let held = self
            .account_restore
            .sibling
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let locator = held.as_ref().filter(|locator| {
            locator.device_id == device
                && locator.device_generation == generation
                && locator.endpoint_id == endpoint
        })?;
        let relay = locator.relay_url.as_ref()?.as_str().parse().ok()?;
        let id = iroh::EndpointId::from_bytes(endpoint.as_bytes()).ok()?;
        Some(IrohEndpointAddr::new(id).with_relay_url(relay))
    }
}

#[cfg(test)]
#[path = "sibling_locator_tests.rs"]
pub(crate) mod tests;

#[cfg(test)]
mod floor_tests {
    use super::*;
    use hub_net::short_code_registry::{
        ShortCodePublishReport, ShortCodeRegistryError, ShortCodeRegistryFuture,
    };

    struct AdjacentDays {
        today: [u8; 32],
        yesterday: [u8; 32],
        sealed: Vec<u8>,
        tomorrow: Option<([u8; 32], Vec<u8>)>,
    }

    impl ShortCodeRegistry for AdjacentDays {
        fn publish<'a>(
            &'a self,
            _seed: &'a [u8; 32],
            _payload: &'a [u8],
        ) -> ShortCodeRegistryFuture<'a, Result<ShortCodePublishReport, ShortCodeRegistryError>>
        {
            Box::pin(async { Err(ShortCodeRegistryError::Unreachable) })
        }

        fn resolve<'a>(
            &'a self,
            seed: &'a [u8; 32],
        ) -> ShortCodeRegistryFuture<'a, Result<Option<Vec<u8>>, ShortCodeRegistryError>> {
            Box::pin(async move {
                if *seed == self.today {
                    Ok(Some(self.sealed.clone()))
                } else if *seed == self.yesterday {
                    std::future::pending().await
                } else if let Some((_, sealed)) =
                    self.tomorrow.as_ref().filter(|(day, _)| day == seed)
                {
                    Ok(Some(sealed.clone()))
                } else {
                    Err(ShortCodeRegistryError::Unreachable)
                }
            })
        }
    }

    #[tokio::test(start_paused = true)]
    #[allow(clippy::unwrap_used)]
    async fn floor_003_final_read_keeps_s12() {
        let now = 1_800_000_000_000;
        let epoch = sibling_locator_epoch(now);
        let mnemonic = hub_crypto::AccountMnemonic::import(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about",
        )
        .unwrap();
        let keys = mnemonic
            .derive_restore_rendezvous()
            .unwrap()
            .sibling_locator_keys();
        let head = SiblingLocatorRecoveryHead {
            store: StoreId::from_bytes([1; 16]),
            record_id: [12; 32],
            revision: 12,
        };
        let written = SiblingLocator {
            version: WireVersion::new(),
            issued_at_ms: now,
            device_id: DeviceId::from_bytes([1; 32]),
            device_generation: 1,
            endpoint_id: IrohEndpointId::from_bytes([2; 32]),
            relay_url: None,
            recovery: BoundedVec::new(vec![head]).unwrap(),
            ext: Default::default(),
        };
        let registry = AdjacentDays {
            today: *keys.seed(epoch),
            yesterday: *keys.seed(epoch - 1),
            sealed: keys
                .seal(
                    epoch,
                    &encode_canonical_body(&written).unwrap(),
                    &mut OsEntropy,
                )
                .unwrap(),
            tomorrow: None,
        };
        let (found, heads) = tokio::time::timeout(
            RESTORE_TIMEOUT + Duration::from_secs(1),
            fetch_with_heads(&registry, &keys, now),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(heads, [head]);
        let floor = found.recovery_head(head.store).unwrap();
        assert!(floor.refuses(head.store, [11; 32], 11));
        assert!(floor.refuses(head.store, [13; 32], 12));
        assert!(!floor.refuses(head.store, head.record_id, 12));

        let stale = SiblingLocatorRecoveryHead {
            record_id: [11; 32],
            revision: 11,
            ..head
        };
        let mut later = written;
        later.issued_at_ms += 1;
        later.recovery = BoundedVec::new(vec![stale]).unwrap();
        let registry = AdjacentDays {
            tomorrow: Some((
                *keys.seed(epoch + 1),
                keys.seal(
                    epoch + 1,
                    &encode_canonical_body(&later).unwrap(),
                    &mut OsEntropy,
                )
                .unwrap(),
            )),
            ..registry
        };
        let (route, heads) = fetch_with_heads(&registry, &keys, now).await.unwrap();
        assert_eq!(route.issued_at_ms, later.issued_at_ms);
        assert!(heads.contains(&head));
        assert!(heads.contains(&stale));
    }
}
