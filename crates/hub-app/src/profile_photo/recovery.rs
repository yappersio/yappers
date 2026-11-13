use super::*;
use tokio::{
    sync::broadcast::error::{RecvError, TryRecvError},
    task::JoinSet,
    time::Instant,
};

const MAX_FETCHES: usize = 4;
/// The first retry's spacing; each failure doubles it up to [`MAX_BACKOFF`].
const RECOVERY_TICK: Duration = Duration::from_secs(30);
const MAX_BACKOFF: Duration = Duration::from_secs(60 * 60);

#[cfg(test)]
pub(super) fn fail_next_reference_lookup(app: &HubApp, owner: AccountId) {
    reference_lookup_faults()
        .lock()
        .unwrap()
        .insert((app.data_dir().to_path_buf(), owner));
}
#[cfg(test)]
fn reference_lookup_faults()
-> &'static std::sync::Mutex<std::collections::BTreeSet<(PathBuf, AccountId)>> {
    static FAULTS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::BTreeSet<(PathBuf, AccountId)>>,
    > = std::sync::OnceLock::new();
    FAULTS.get_or_init(Default::default)
}
fn lookup_reference(
    app: &HubApp,
    owner: AccountId,
) -> Result<Option<ProfileAvatarBlobRef>, crate::ProfileAvatarError> {
    #[cfg(test)]
    if reference_lookup_faults()
        .lock()
        .unwrap()
        .remove(&(app.data_dir().to_path_buf(), owner))
    {
        return Err(crate::ProfileAvatarError::PhotoPending);
    }
    app.profile_avatar_reference(owner)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct OwnerStamp {
    pub(super) reference: Option<ProfileAvatarBlobRef>,
    pub(super) revision: u64,
    pub(super) operation: Option<hub_core::ids::OperationId>,
    pub(super) route: Option<[u8; 32]>,
}

#[derive(Debug)]
pub(super) struct OwnerRecovery {
    pub(super) stamp: OwnerStamp,
    pub(super) failures: u8,
    pub(super) due: Instant,
}
impl OwnerRecovery {
    pub(super) fn update(&mut self, stamp: OwnerStamp) -> bool {
        if self.stamp == stamp {
            return false;
        }
        self.stamp = stamp;
        self.failures = 0;
        self.due = Instant::now();
        true
    }
    pub(super) fn failed(&mut self) {
        self.failures = self.failures.saturating_add(1);
        self.due = Instant::now()
            + RECOVERY_TICK
                .saturating_mul(1_u32 << u32::from(self.failures.saturating_sub(1)).min(8))
                .min(MAX_BACKOFF);
    }
}

include!("recovery_cache.rs");

pub(crate) struct ProfilePhotoRuntime {
    cancel: tokio_util::sync::CancellationToken,
    join: tokio::task::JoinHandle<()>,
}
impl ProfilePhotoRuntime {
    pub(crate) fn spawn(
        app: Arc<HubApp>,
        endpoint: IrohEndpoint,
        account: AccountId,
        device: Arc<hub_crypto::DeviceKeyBundle>,
        blobs: Option<hub_net::FilesystemBlobStore>,
    ) -> Self {
        let cancel = tokio_util::sync::CancellationToken::new();
        let cancellation = cancel.clone();
        let join = tokio::spawn(async move {
            let mut events = app.subscribe_state_invalidations();
            let mut state = PhotoRecoveryState::default();
            loop {
                let next = tokio::select! {
                    () = cancellation.cancelled() => return,
                    next = recover_photos(&app, &endpoint, account, &device, blobs.as_ref(), &mut state) => next,
                };
                // Drain a burst before reading current references again. This coalesces
                // intermediate revisions while the disk sweep still removes their files.
                let Some(changed) = drain_changes(&mut events, account) else {
                    return;
                };
                if changed {
                    continue;
                }
                loop {
                    tokio::select! {
                        () = cancellation.cancelled() => return,
                        _ = wait_due(next) => break,
                        event = events.recv() => match event {
                            Ok(event) if relevant(&event, account) => break,
                            Ok(_) => {},
                            Err(RecvError::Lagged(_)) => break,
                            Err(RecvError::Closed) => return,
                        }
                    }
                }
            }
        });
        Self { cancel, join }
    }
    pub(crate) async fn shutdown(self) -> Result<(), tokio::task::JoinError> {
        self.cancel.cancel();
        self.join.await
    }
}

fn relevant(event: &crate::StateInvalidation, account: AccountId) -> bool {
    event.account_id == account
        && event.scopes.as_slice().iter().any(|scope| {
            matches!(
                scope,
                crate::StateInvalidationScope::AccountProjection
                    | crate::StateInvalidationScope::NetworkRoutes
                    | crate::StateInvalidationScope::ContactProfiles
            )
        })
}

pub(super) fn drain_changes(
    events: &mut tokio::sync::broadcast::Receiver<crate::StateInvalidation>,
    account: AccountId,
) -> Option<bool> {
    let mut changed = false;
    loop {
        match events.try_recv() {
            Ok(event) => changed |= relevant(&event, account),
            Err(TryRecvError::Lagged(_)) => changed = true,
            Err(TryRecvError::Empty) => return Some(changed),
            Err(TryRecvError::Closed) => return None,
        }
    }
}

pub(super) async fn bounded_fetch_batch<F, Fut>(
    mut ready: Vec<(Instant, AccountId, ProfileAvatarBlobRef)>,
    fetch: F,
) -> Vec<(
    AccountId,
    ProfileAvatarBlobRef,
    Result<Option<ProfileSmallAvatar>, ProfilePhotoError>,
)>
where
    F: Fn(AccountId, ProfileAvatarBlobRef) -> Fut,
    Fut: std::future::Future<Output = Result<Option<ProfileSmallAvatar>, ProfilePhotoError>>
        + Send
        + 'static,
{
    ready.sort_by_key(|(due, owner, _)| (*due, *owner));
    ready.truncate(MAX_FETCHES);
    let mut tasks = JoinSet::new();
    for (_, owner, reference) in ready {
        let future = fetch(owner, reference);
        tasks.spawn(async move { (owner, reference, future.await) });
    }
    let mut completed = Vec::new();
    while let Some(result) = tasks.join_next().await {
        if let Ok(result) = result {
            completed.push(result);
        }
    }
    completed
}
async fn wait_due(due: Option<Instant>) {
    match due {
        Some(due) => tokio::time::sleep_until(due).await,
        None => std::future::pending().await,
    }
}

/// What one recovery pass's store and disk half found.
enum Planned {
    /// The local identity is not this runtime's: nothing to do until it restarts.
    Stop,
    /// The account view is unreadable now.
    Retry,
    Ready {
        ready: Vec<(Instant, AccountId, ProfileAvatarBlobRef)>,
        operation: Option<hub_core::ids::OperationId>,
        unresolved: bool,
    },
}

fn plan_recovery(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    local: AccountId,
    state: &mut PhotoRecoveryState,
) -> Planned {
    let Some(identity) = app.store().local_identity().ok().flatten() else {
        return Planned::Stop;
    };
    if identity.account_id() != local
        || identity.iroh_endpoint_id().as_bytes() != endpoint.id().as_bytes()
    {
        return Planned::Stop;
    }
    let Ok(view) = app.current_account_view(local) else {
        return Planned::Retry;
    };
    let operation = view
        .snapshot
        .id_body
        .profile
        .as_ref()
        .map(|profile| profile.operation_id);
    let revision = view
        .snapshot
        .id_body
        .profile
        .as_ref()
        .map_or(0, |profile| profile.revision);
    let accepted: std::collections::BTreeSet<_> = view
        .snapshot
        .id_body
        .contacts
        .as_slice()
        .iter()
        .filter(|contact| contact.state == ContactState::ACCEPTED)
        .map(|contact| contact.peer_account)
        .collect();
    if accepted != state.accepted {
        state.accepted = accepted.clone();
        state.next_retention = None;
    }
    state
        .owners
        .retain(|owner, _| *owner == local || accepted.contains(owner));
    state
        .verified
        .retain(|owner, _| *owner == local || accepted.contains(owner));
    state
        .cleanup_pending
        .retain(|owner| accepted.contains(owner));
    if state.next_retention.is_none_or(|due| due <= Instant::now()) {
        let _ = custody::mark_owned(app, local);
        let clean = custody::prune_former_friend_directories(app, local, &accepted);
        state.next_retention =
            Some(Instant::now() + if clean { MAX_BACKOFF } else { RECOVERY_TICK });
    }
    let mut ready = Vec::new();
    let mut unresolved = false;
    for owner in std::iter::once(local).chain(accepted.iter().copied()) {
        let cached = state.owners.get(&owner);
        let owner_revision = if owner == local {
            revision
        } else {
            app.store()
                .profile_cache()
                .get(local, owner)
                .ok()
                .flatten()
                .map_or(0, |card| card.card().unsigned.profile_revision)
        };
        let reference =
            if owner == local && cached.is_some_and(|cached| cached.stamp.operation == operation) {
                cached.and_then(|cached| cached.stamp.reference)
            } else {
                match lookup_reference(app, owner) {
                    Ok(reference) => reference,
                    Err(_) => {
                        // An unresolved selected operation is not an explicit no-photo. Do not
                        // cache it, evict its files, or latch absence for this operation id.
                        unresolved = true;
                        continue;
                    }
                }
            };
        let stamp = OwnerStamp {
            reference,
            revision: owner_revision,
            operation: if owner == local { operation } else { None },
            route: protocol::route_fingerprint(app, endpoint, owner).ok(),
        };
        let changed = match state.owners.get_mut(&owner) {
            Some(existing) => existing.update(stamp.clone()),
            None => {
                state.owners.insert(
                    owner,
                    OwnerRecovery {
                        stamp,
                        failures: 0,
                        due: Instant::now(),
                    },
                );
                true
            }
        };
        if owner != local && changed {
            if !custody::prune_friend_directory(app, local, owner, reference.as_ref()) {
                state.cleanup_pending.insert(owner);
            } else {
                state.cleanup_pending.remove(&owner);
            }
        }
        let Some(reference) = reference else {
            if state.cleanup_pending.contains(&owner)
                && custody::prune_friend_directory(app, local, owner, None)
            {
                state.cleanup_pending.remove(&owner);
            }
            continue;
        };
        let presence = retain_current_photo(app, local, owner, &reference, state);
        let tracker = state.owners.get(&owner).unwrap();
        if presence != PhotoPresence::Present && tracker.due <= Instant::now() {
            ready.push((tracker.due, owner, reference));
        }
    }
    Planned::Ready {
        ready,
        operation,
        unresolved,
    }
}

pub(super) async fn recover_photos(
    app: &Arc<HubApp>,
    endpoint: &IrohEndpoint,
    local: AccountId,
    device: &hub_crypto::DeviceKeyBundle,
    blobs: Option<&hub_net::FilesystemBlobStore>,
    state: &mut PhotoRecoveryState,
) -> Option<Instant> {
    // The account view, every owner's cache row, route and file checks: store and disk work.
    let (mut ready, operation, unresolved) =
        match crate::run_store_work(|| plan_recovery(app, endpoint, local, state)) {
            Planned::Stop => return None,
            Planned::Retry => return Some(Instant::now() + RECOVERY_TICK),
            Planned::Ready {
                ready,
                operation,
                unresolved,
            } => (ready, operation, unresolved),
        };
    ready.sort_by_key(|(due, owner, _)| (*due, *owner));
    ready.truncate(MAX_FETCHES);
    for (_, owner, _) in &ready {
        if let Some(tracker) = state.owners.get_mut(owner) {
            tracker.due = Instant::now() + RECOVERY_TICK;
        }
    }
    let results = bounded_fetch_batch(ready, |owner, reference| {
        let app = Arc::clone(app);
        let endpoint = endpoint.clone();
        async move { fetch_profile_photo(&app, &endpoint, owner, &reference).await }
    })
    .await;
    for (owner, _reference, result) in results {
        match result {
            Ok(Some(_)) => {
                if let Some(tracker) = state.owners.get_mut(&owner) {
                    tracker.failures = 0;
                    tracker.due = Instant::now() + MAX_BACKOFF;
                }
                state.verified.remove(&owner);
                if owner == local {
                    app.scoped_rooms().announce_member_profile(device);
                }
            }
            Ok(None) | Err(_) => {
                if let Some(tracker) = state.owners.get_mut(&owner) {
                    tracker.failed();
                }
            }
        }
    }
    state.prepare_own_custody(operation);
    if state.own_due.is_some_and(|due| due <= Instant::now()) {
        let stored = crate::run_store_work(|| match app.profile_avatar(local) {
            Ok(Some(photo)) => store_photo(app, local, &photo).is_ok().then_some(true),
            Ok(None) => Some(false),
            Err(_) => None,
        });
        let success = match stored {
            Some(true) => match blobs {
                Some(blobs) => crate::scoped_room::custody_own_member_photo(app, blobs)
                    .await
                    .is_ok(),
                None => true,
            },
            Some(false) => true,
            None => false,
        };
        state.finish_own_custody(success);
    }
    state
        .owners
        .iter()
        .filter(|(owner, tracker)| {
            tracker.stamp.reference.is_some()
                && !state.verified.get(owner).is_some_and(|file| file.healthy)
        })
        .map(|(_, tracker)| tracker.due)
        .chain(state.own_due)
        .chain(state.next_retention)
        .chain(unresolved.then(|| Instant::now() + RECOVERY_TICK))
        .min()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_contact_profiles_event_is_relevant() {
        let account = AccountId::from_bytes([1; 32]);
        let event = crate::StateInvalidation {
            sequence: 1,
            account_id: account,
            scopes: crate::state_invalidation::BoundedInvalidationScopes::try_from_scopes([
                crate::StateInvalidationScope::ContactProfiles,
            ])
            .unwrap(),
        };
        assert!(relevant(&event, account));
        assert!(!relevant(&event, AccountId::from_bytes([2; 32])));
    }
}
