//! Plan slice S47a: every accepted contact holds the local account's current
//! signed profile card (`hub_core::profile_card`, ADR 0039's full card, about
//! and status included), and plan slice S47b's Space members its redacted
//! card for their Space.
//!
//! ## Friends
//!
//! [`ProfilePublication::publish`] hands the current card to the outbox for
//! every accepted contact whose last queued card
//! (`hub_store::Store::profile_card_publications`) names another profile
//! revision or manifest, as a friend packet under
//! [`PROFILE_CARD_CONTENT_TYPE`]: the outbox's retry, direct delivery and
//! mailbox copy carry it to a contact that is offline, so a card is queued
//! once per revision, not once per reconnect. A contact no longer accepted
//! -- blocked, removed or ignored -- is sent nothing and its row is
//! forgotten, so a later acceptance sends the card again. The receiver
//! (`crate::FriendPacketIngress`) verifies the card against the contact's
//! current route and caches it (`ProfileSearchUseCases::cache_peer_profile_card`),
//! still only for an accepted contact, ignoring a stale or repeated
//! revision; its account projection names the contact from then on.
//!
//! ## The runtime
//!
//! [`ProfilePublicationRuntime`] runs beside the account's other network
//! runtimes. It publishes once as it starts -- a reconnect catches up on
//! whatever changed while the network was down -- and again on every
//! `StateInvalidationScope::AccountProjection` of the local account, which
//! a profile write, a local or remote acceptance, a block and a manifest
//! refresh all publish; a lagging subscription publishes too. When the
//! profile revision moved since the last pass, it also keeps the profile
//! photo in the content store, where Space members fetch it by the hash
//! their cards name (`crate::scoped_room::custody_own_member_photo`,
//! P-PRESENCE-SCALE section 3), and announces the new redacted card to the
//! Space sessions (`ScopedRoomUseCases::announce_member_profile`). Nothing
//! polls.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Duration,
};

use hub_core::{
    codec::encode_canonical_body,
    ids::AccountId,
    profile_card::PROFILE_CARD_CONTENT_TYPE,
    wire::{ContactState, ContentType, PayloadClass},
};
use hub_crypto::{DeviceKeyBundle, OsEntropy};
use hub_net::FilesystemBlobStore;
use hub_store::{OutboxDelivery, ProfileCardPublication};
use tokio::{
    sync::broadcast::error::{RecvError, TryRecvError},
    task::{JoinError, JoinHandle},
    time::Instant,
};
use tokio_util::sync::CancellationToken;

use crate::{HubApp, StateInvalidationScope};

pub struct ProfilePublication<'app> {
    app: &'app HubApp,
}

/// What one [`ProfilePublication::publish`] pass did.
#[derive(Debug, Default)]
pub struct ProfilePublicationReport {
    /// The deliveries it queued, one per contact that was due a card.
    pub queued: Vec<OutboxDelivery>,
    /// How many rows of contacts no longer accepted it forgot.
    pub forgotten: usize,
    /// The contacts due the card whose delivery did not queue.
    pub failed: Vec<AccountId>,
    /// The contacts due the card that the caller's `skip` left for later.
    pub skipped: Vec<AccountId>,
    /// The card due contacts are sent; `None` without a profile.
    pub card: Option<ProfileCardPublication>,
}

impl<'app> ProfilePublication<'app> {
    pub(crate) const fn new(app: &'app HubApp) -> Self {
        Self { app }
    }

    /// Queues the local account's current profile card, signed by `device`,
    /// the local device, for every accepted contact that is due it (see the
    /// module doc's "Friends"), from the account view as it stands now
    /// (`HubApp::current_account_view`). Nothing without a profile. A contact whose card does not queue -- its route unknown, say
    /// -- is due it again at the next pass.
    pub fn publish(
        &self,
        device: &DeviceKeyBundle,
        now_ms: u64,
    ) -> Result<ProfilePublicationReport, ProfilePublicationError> {
        self.publish_skipping(device, now_ms, |_, _| false)
    }

    /// [`Self::publish`], leaving out the due contacts `skip` names for the card, as
    /// [`ProfilePublicationReport::skipped`].
    pub(crate) fn publish_skipping(
        &self,
        device: &DeviceKeyBundle,
        now_ms: u64,
        mut skip: impl FnMut(AccountId, &ProfileCardPublication) -> bool,
    ) -> Result<ProfilePublicationReport, ProfilePublicationError> {
        let identity = self
            .app
            .store()
            .local_identity()?
            .ok_or(ProfilePublicationError::LocalIdentityUnavailable)?;
        if identity.device_id() != device.device_id()
            || identity.device_generation() != device.generation()
        {
            return Err(ProfilePublicationError::LocalDeviceMismatch);
        }
        let local_account = identity.account_id();
        let mut report = ProfilePublicationReport::default();
        let checkpoint = self.app.current_account_view(local_account)?;
        let accepted: BTreeSet<AccountId> = checkpoint
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .filter(|contact| contact.state == ContactState::ACCEPTED)
            .map(|contact| contact.peer_account)
            .collect();
        let published = self.app.store().profile_card_publications()?;
        let stale: Vec<AccountId> = published
            .keys()
            .filter(|peer| !accepted.contains(peer))
            .copied()
            .collect();
        if !stale.is_empty() {
            report.forgotten = self.app.store().forget_profile_card_publications(&stale)?;
        }
        let Some(profile) = checkpoint.snapshot.id_body.profile else {
            return Ok(report);
        };
        let current = ProfileCardPublication {
            profile_revision: profile.revision,
            manifest_id: checkpoint.snapshot.id_body.manifest.manifest_id,
        };
        report.card = Some(current);
        let (skipped, due): (Vec<AccountId>, Vec<AccountId>) = accepted
            .into_iter()
            .filter(|peer| published.get(peer) != Some(&current))
            .partition(|peer| skip(*peer, &current));
        report.skipped = skipped;
        if due.is_empty() {
            return Ok(report);
        }
        let card = self
            .app
            .profile_search()
            .author_local_profile_card(device, now_ms)?
            .card;
        let payload = encode_canonical_body(&card)?;
        let content_type = ContentType::new(PROFILE_CARD_CONTENT_TYPE.to_owned())
            .map_err(|_| ProfilePublicationError::InvalidProtocolConstant)?;
        let authority = self.app.current_manifest_authority(local_account)?;
        let published_card = ProfileCardPublication {
            profile_revision: card.unsigned.profile_revision,
            manifest_id: card.unsigned.manifest_id,
        };
        for peer in due {
            let queued = self
                .app
                .friend_packet_authoring()
                .enqueue_with_payload_class(
                    device,
                    authority.clone(),
                    peer,
                    content_type.clone(),
                    PayloadClass::INLINE,
                    &payload,
                    now_ms,
                    &mut OsEntropy,
                );
            match queued {
                Ok(delivery) => {
                    self.app
                        .store()
                        .record_profile_card_publication(peer, published_card)?;
                    self.app
                        .signal_delivery_retry_for_new_work(local_account, peer);
                    report.queued.push(delivery);
                }
                Err(error) => {
                    tracing::debug!(?error, "profile publication: a card did not queue");
                    report.failed.push(peer);
                }
            }
        }
        Ok(report)
    }
}

/// The runtime that publishes this device's profile (see the module doc's
/// "The runtime").
pub(crate) struct ProfilePublicationRuntime {
    cancel: CancellationToken,
    join: JoinHandle<()>,
}

impl ProfilePublicationRuntime {
    /// Starts the runtime for `account_id`, signing with `device`, keeping
    /// the profile photo in `blobs` when the account's content runtime runs.
    #[must_use]
    pub(crate) fn spawn(
        app: Arc<HubApp>,
        account_id: AccountId,
        device: Arc<DeviceKeyBundle>,
        blobs: Option<FilesystemBlobStore>,
    ) -> Self {
        let cancel = CancellationToken::new();
        let join = tokio::spawn(run(app, account_id, device, blobs, cancel.clone()));
        Self { cancel, join }
    }

    /// Stops the runtime and awaits its task.
    pub(crate) async fn shutdown(self) -> Result<(), JoinError> {
        self.cancel.cancel();
        self.join.await
    }
}

async fn run(
    app: Arc<HubApp>,
    account_id: AccountId,
    device: Arc<DeviceKeyBundle>,
    blobs: Option<FilesystemBlobStore>,
    cancel: CancellationToken,
) {
    // Subscribed before the first pass, so no change between them is missed.
    let mut invalidations = app.subscribe_state_invalidations();
    let mut announced = crate::run_store_work(|| profile_revision(&app, account_id));
    let mut backoff = PeerBackoff::default();
    // A photo kept before this start, or lost since, is kept now.
    keep_member_photo(&app, blobs.as_ref()).await;
    publish_pass(
        &app,
        account_id,
        &device,
        blobs.as_ref(),
        &mut announced,
        &mut backoff,
    )
    .await;
    loop {
        let retry = backoff.next_due();
        let received = tokio::select! {
            () = cancel.cancelled() => return,
            () = sleep_until(retry), if retry.is_some() => Ok(None),
            received = invalidations.recv() => received.map(Some),
        };
        let relevant = |invalidation: &crate::StateInvalidation| {
            invalidation.account_id == account_id
                && invalidation
                    .scopes
                    .as_slice()
                    .contains(&StateInvalidationScope::AccountProjection)
        };
        match received {
            Ok(Some(invalidation)) if !relevant(&invalidation) => continue,
            // The app is gone; nothing will change again.
            Err(RecvError::Closed) => return,
            Ok(_) | Err(RecvError::Lagged(_)) => {}
        }
        // A burst of changes is one pass: the pass reads the state as it stands after it.
        loop {
            match invalidations.try_recv() {
                Ok(_) | Err(TryRecvError::Lagged(_)) => {}
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Closed) => return,
            }
        }
        publish_pass(
            &app,
            account_id,
            &device,
            blobs.as_ref(),
            &mut announced,
            &mut backoff,
        )
        .await;
    }
}

async fn sleep_until(due: Option<Instant>) {
    if let Some(due) = due {
        tokio::time::sleep_until(due).await;
    }
}

/// The first retry of a contact whose card did not queue; each failure doubles it.
const RETRY_BASE: Duration = Duration::from_secs(30);
/// The longest wait between two retries; a contact keeps being retried at this spacing until
/// its card queues, it is no longer due one, or the card changes.
const RETRY_MAX: Duration = Duration::from_secs(60 * 60);

/// Contacts whose card did not queue, each left out until its retry is due.
#[derive(Debug, Default)]
struct PeerBackoff {
    peers: BTreeMap<AccountId, PeerRetry>,
}

#[derive(Debug)]
struct PeerRetry {
    card: ProfileCardPublication,
    failures: u32,
    due: Instant,
}

impl PeerBackoff {
    /// Whether `peer` waits for its retry of `card`. A changed card is tried at once.
    fn waiting(&self, peer: AccountId, card: &ProfileCardPublication, now: Instant) -> bool {
        self.peers
            .get(&peer)
            .is_some_and(|retry| retry.card == *card && retry.due > now)
    }

    /// Takes one pass's outcome: a failed contact backs off further, one still waiting keeps
    /// its retry, and every other one -- queued, or no longer due a card -- is forgotten.
    fn record(&mut self, report: &ProfilePublicationReport, now: Instant) {
        let Some(card) = report.card else {
            self.peers.clear();
            return;
        };
        let mut peers = BTreeMap::new();
        for peer in &report.skipped {
            if let Some(retry) = self.peers.remove(peer) {
                peers.insert(*peer, retry);
            }
        }
        for peer in &report.failed {
            let failures = self
                .peers
                .get(peer)
                .filter(|retry| retry.card == card)
                .map_or(1, |retry| retry.failures.saturating_add(1));
            let delay = RETRY_BASE
                .saturating_mul(1_u32 << (failures - 1).min(7))
                .min(RETRY_MAX);
            peers.insert(
                *peer,
                PeerRetry {
                    card,
                    failures,
                    due: now + delay,
                },
            );
        }
        self.peers = peers;
    }

    fn next_due(&self) -> Option<Instant> {
        self.peers.values().map(|retry| retry.due).min()
    }
}

/// One pass: the friends' cards, and the Spaces' when the profile revision
/// moved from `announced`, the photo kept first.
async fn publish_pass(
    app: &Arc<HubApp>,
    account_id: AccountId,
    device: &DeviceKeyBundle,
    blobs: Option<&FilesystemBlobStore>,
    announced: &mut Option<u64>,
    backoff: &mut PeerBackoff,
) {
    match wall_clock_ms() {
        Some(now_ms) => {
            let now = Instant::now();
            // The account view, the queued rows and the governance it signs under: store work.
            let published = crate::run_store_work(|| {
                app.profile_publication()
                    .publish_skipping(device, now_ms, |peer, card| {
                        backoff.waiting(peer, card, now)
                    })
            });
            match published {
                Ok(report) => backoff.record(&report, now),
                Err(error) => tracing::debug!(?error, "profile publication: the pass failed"),
            }
        }
        None => tracing::debug!("profile publication: the system clock is unavailable"),
    }
    let revision = crate::run_store_work(|| profile_revision(app, account_id));
    if revision != *announced {
        *announced = revision;
        app.scoped_rooms().announce_member_profile(device);
        keep_member_photo(app, blobs).await;
    }
}

/// Keeps the profile photo in `blobs` for the Spaces, best effort (see the
/// module doc's "The runtime").
async fn keep_member_photo(app: &Arc<HubApp>, blobs: Option<&FilesystemBlobStore>) {
    let Some(blobs) = blobs else {
        return;
    };
    if let Err(error) = crate::scoped_room::custody_own_member_photo(app, blobs).await {
        tracing::debug!(?error, "profile publication: the member photo was not kept");
    }
}

/// The local account's current profile revision; `None` without one.
fn profile_revision(app: &HubApp, account_id: AccountId) -> Option<u64> {
    app.current_account_view(account_id)
        .ok()
        .and_then(|checkpoint| checkpoint.snapshot.id_body.profile)
        .map(|profile| profile.revision)
}

fn wall_clock_ms() -> Option<u64> {
    hub_core::time::unix_now_ms().ok()
}

#[derive(Debug, thiserror::Error)]
pub enum ProfilePublicationError {
    #[error(transparent)]
    Store(#[from] hub_store::StoreError),
    #[error(transparent)]
    AccountView(#[from] crate::RebuildAccountViewError),
    #[error(transparent)]
    Publication(#[from] hub_store::ProfileCardPublicationError),
    #[error(transparent)]
    ProfileCard(Box<crate::ProfileSearchError>),
    #[error(transparent)]
    ManifestAuthority(#[from] crate::ManifestAuthorityError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error("local identity is unavailable")]
    LocalIdentityUnavailable,
    #[error("the device is not the local identity's device")]
    LocalDeviceMismatch,
    #[error("the profile card content type is invalid")]
    InvalidProtocolConstant,
}

impl From<crate::ProfileSearchError> for ProfilePublicationError {
    fn from(error: crate::ProfileSearchError) -> Self {
        Self::ProfileCard(Box::new(error))
    }
}

#[cfg(test)]
mod tests;
