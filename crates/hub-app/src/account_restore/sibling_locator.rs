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

/// Observes each opened day immediately and chooses a route from completed lookups.
async fn read_epochs<R, T>(
    registry: &R,
    keys: &SiblingLocatorKeys,
    now_ms: u64,
    opened: impl Fn(&SiblingLocator) -> T + Sync,
) -> (Option<SiblingLocator>, Vec<T>, bool)
where
    R: ShortCodeRegistry + ?Sized,
{
    let epoch = sibling_locator_epoch(now_ms);
    let deadline = Instant::now() + RESTORE_TIMEOUT;
    let opened = &opened;
    let lookup = |day| async move {
        match tokio::time::timeout_at(deadline, read(registry, keys, day)).await {
            Ok(Ok(locator)) => Ok(locator.map(|locator| {
                let observation = opened(&locator);
                (locator, observation)
            })),
            Ok(Err(error)) => {
                tracing::debug!(day, %error, "restore: sibling locator lookup failed");
                Err(())
            }
            Err(_) => {
                tracing::debug!(day, "restore: sibling locator lookup timed out");
                Err(())
            }
        }
    };
    let (today, tomorrow, yesterday) = tokio::join!(
        biased;
        lookup(epoch),
        lookup(epoch.saturating_add(1)),
        async {
            match epoch.checked_sub(1) {
                Some(day) => lookup(day).await,
                None => Ok(None),
            }
        }
    );
    let mut route: Option<SiblingLocator> = None;
    let mut observations = Vec::new();
    let mut incomplete = false;
    for day in [today, tomorrow, yesterday] {
        match day {
            Ok(Some((locator, observation))) => {
                observations.push(observation);
                if route
                    .as_ref()
                    .is_none_or(|held| held.issued_at_ms < locator.issued_at_ms)
                {
                    route = Some(locator);
                }
            }
            Ok(None) => {}
            Err(()) => incomplete = true,
        }
    }
    (route, observations, incomplete)
}

#[cfg(test)]
async fn fetch_with_heads<R: ShortCodeRegistry + ?Sized>(
    registry: &R,
    keys: &SiblingLocatorKeys,
    now_ms: u64,
) -> Option<(SiblingLocator, Vec<SiblingLocatorRecoveryHead>)> {
    let (route, heads, _) = read_epochs(registry, keys, now_ms, |locator| {
        locator.recovery.as_slice().to_vec()
    })
    .await;
    Some((route?, heads.into_iter().flatten().collect()))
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

/// Locator failures are distinct from ordinary absence.
#[derive(Default)]
pub(super) struct LocatorRead {
    /// At least one epoch lookup did not complete successfully.
    pub(super) incomplete: bool,
}

/// Saves authenticated heads independently of route choice and mailbox availability.
pub(super) async fn restore_verified<R: ShortCodeRegistry + ?Sized>(
    app: &HubApp,
    registry: &R,
    keys: &SiblingLocatorKeys,
    identity: hub_store::RestoreDecisionIdentity,
    owner: Option<super::mailbox::RecoveryOwner<'_>>,
) -> LocatorRead {
    let (route, pending, incomplete) = read_epochs(
        registry,
        keys,
        hub_core::time::unix_now_ms_saturating(),
        |locator| {
            super::mailbox::remember_locator_heads(
                app,
                identity,
                locator.recovery.as_slice(),
                owner,
            )
            .is_empty()
        },
    )
    .await;
    if let Some(route) = route {
        remember_route(app, route);
    }
    LocatorRead {
        incomplete: incomplete || pending.into_iter().any(|saved| !saved),
    }
}

fn remember_route(app: &HubApp, locator: SiblingLocator) {
    *app.account_restore
        .sibling
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(locator);
}

#[cfg(test)]
async fn restore<R: ShortCodeRegistry + ?Sized>(
    app: &HubApp,
    registry: &R,
    keys: &SiblingLocatorKeys,
) -> Option<SiblingLocator> {
    let (locator, _) =
        fetch_with_heads(registry, keys, hub_core::time::unix_now_ms_saturating()).await?;
    remember_route(app, locator.clone());
    Some(locator)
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
pub(crate) mod floor_tests {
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

    fn test_locator(
        keys: &SiblingLocatorKeys,
        local: &hub_store::mailbox::test_support::TestAccount,
        head: SiblingLocatorRecoveryHead,
    ) -> AdjacentDays {
        let now = hub_core::time::unix_now_ms_saturating();
        let epoch = sibling_locator_epoch(now);
        let locator = SiblingLocator {
            version: WireVersion::new(),
            issued_at_ms: now,
            device_id: local.device.device_id(),
            device_generation: local.device.generation(),
            endpoint_id: local.endpoint.endpoint_id(),
            relay_url: None,
            recovery: BoundedVec::new(vec![head]).unwrap(),
            ext: Default::default(),
        };
        AdjacentDays {
            today: *keys.seed(epoch),
            yesterday: *keys.seed(epoch - 1),
            sealed: keys
                .seal(
                    epoch,
                    &encode_canonical_body(&locator).unwrap(),
                    &mut OsEntropy,
                )
                .unwrap(),
            tomorrow: None,
        }
    }

    /// Opens a real test locator with tomorrow offline and yesterday hanging.
    pub(crate) async fn seed_fixture_floor(
        app: &HubApp,
        local: &hub_store::mailbox::test_support::TestAccount,
        identity: hub_store::RestoreDecisionIdentity,
        head: SiblingLocatorRecoveryHead,
    ) {
        let keys = local
            .mnemonic
            .derive_restore_rendezvous()
            .unwrap()
            .sibling_locator_keys();
        let registry = test_locator(&keys, local, head);
        let read = restore_verified(app, &registry, &keys, identity, None).await;
        assert!(read.incomplete);
        assert!(super::super::mailbox::remember_locator_heads(app, identity, &[], None).is_empty());
    }

    #[tokio::test(start_paused = true)]
    #[allow(clippy::unwrap_used)]
    async fn floor_003_opened_today_survives_cancelling_the_other_days() {
        let hub_store::mailbox::test_support::Fixture {
            directory,
            store,
            local,
            ..
        } = hub_store::mailbox::test_support::Fixture::new();
        drop(store);
        let account = local.account();
        let keys = local
            .mnemonic
            .derive_restore_rendezvous()
            .unwrap()
            .sibling_locator_keys();
        let today = SiblingLocatorRecoveryHead {
            store: StoreId::from_bytes([1; 16]),
            record_id: [12; 32],
            revision: 12,
        };
        let registry = test_locator(&keys, &local, today);
        let app = HubApp::open(Some(directory.path())).unwrap();
        let binding = app
            .store()
            .account_backup_adoptions()
            .restore_identity(account)
            .unwrap();
        assert!(
            tokio::time::timeout(
                Duration::from_secs(1),
                restore_verified(&app, &registry, &keys, binding, None)
            )
            .await
            .is_err()
        );
        drop(app);

        let app = HubApp::open(Some(directory.path())).unwrap();
        let replay = SiblingLocatorRecoveryHead {
            revision: 11,
            record_id: [11; 32],
            ..today
        };
        assert!(
            app.store()
                .verified_recovery_head_refuses(binding, replay)
                .unwrap()
        );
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
