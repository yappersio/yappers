//! Plan slice S47a/S47b: every accepted contact holds the local account's current signed
//! profile card, and Space members the redacted card for their Space.
//!
//! [`ProfilePublication::publish`] queues the current card, as a friend packet under
//! [`PROFILE_CARD_CONTENT_TYPE`], for every accepted contact whose last queued card
//! (`hub_store::Store::profile_card_publications`) names another revision or manifest; the
//! outbox carries it to an offline contact, so a card is queued once per revision. A contact
//! no longer accepted is sent nothing and its row is forgotten.
//!
//! [`ProfilePublicationRuntime`] publishes as it starts, when a friend asks for the card, and on
//! every `AccountProjection` invalidation of the local account (a burst is one pass); when the
//! profile revision moved, it also keeps the profile photo for Space members and announces the
//! redacted card. A contact whose card did not queue backs off. Nothing polls. Beside it runs the worker that
//! asks friends for their own missing cards (`crate::profile_card_asks`).

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
    time::Duration,
};

use hub_core::{
    codec::encode_canonical_body,
    ids::{AccountId, ManifestId},
    profile_card::PROFILE_CARD_CONTENT_TYPE,
    wire::{ContentType, PayloadClass},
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
    /// More recipients or stale markers remain; another bounded batch resumes from durable markers.
    pub remaining: bool,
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
    /// the local device, for at most 32 accepted contacts due it (see the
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

    /// One bounded publication batch. Durable recipient markers make a new pass resumable.
    pub(crate) fn publish_skipping(
        &self,
        device: &DeviceKeyBundle,
        now_ms: u64,
        skip: impl FnMut(AccountId, &ProfileCardPublication) -> bool,
    ) -> Result<ProfilePublicationReport, ProfilePublicationError> {
        let mut plan = self.prepare(device, now_ms, skip)?;
        self.publish_batch(device, now_ms, &mut plan)?;
        Ok(plan.report)
    }

    fn prepare(
        &self,
        device: &DeviceKeyBundle,
        now_ms: u64,
        mut skip: impl FnMut(AccountId, &ProfileCardPublication) -> bool,
    ) -> Result<PublicationPlan, ProfilePublicationError> {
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
        let view = self.app.current_view(identity.account_id())?;
        let accepted: BTreeSet<_> = view.accepted_contacts().collect();
        let published = self.app.store().profile_card_publications()?;
        let stale = published
            .keys()
            .filter(|peer| !accepted.contains(peer))
            .copied()
            .collect();
        let mut plan = PublicationPlan {
            report: ProfilePublicationReport::default(),
            due: VecDeque::new(),
            stale,
            payload: None,
        };
        // #58: a friend that asked is due the card whatever its marker says.
        let asks = &self.app.profile_card_asks;
        let owed = asks.owed();
        for peer in owed.difference(&accepted) {
            asks.settle(*peer);
        }
        let Some(profile) = view.profile() else {
            asks.settle_all();
            return Ok(plan);
        };
        let current = ProfileCardPublication {
            profile_revision: profile.revision,
            manifest_id: view.manifest().manifest_id,
        };
        plan.report.card = Some(current);
        for peer in accepted
            .into_iter()
            .filter(|peer| published.get(peer) != Some(&current) || owed.contains(peer))
        {
            if skip(peer, &current) {
                plan.report.skipped.push(peer);
            } else {
                plan.due.push_back(peer);
            }
        }
        if !plan.due.is_empty() {
            let card = self
                .app
                .profile_search()
                .author_local_profile_card(device, now_ms)?
                .card;
            plan.payload = Some(PublicationPayload {
                bytes: encode_canonical_body(&card)?,
                content_type: ContentType::new(PROFILE_CARD_CONTENT_TYPE.to_owned())
                    .map_err(|_| ProfilePublicationError::InvalidProtocolConstant)?,
                authority: self.app.current_manifest_authority(identity.account_id())?,
                local: identity.account_id(),
            });
        }
        Ok(plan)
    }

    fn publish_batch(
        &self,
        device: &DeviceKeyBundle,
        now_ms: u64,
        plan: &mut PublicationPlan,
    ) -> Result<bool, ProfilePublicationError> {
        let stale: Vec<_> = plan
            .stale
            .drain(..plan.stale.len().min(PROFILE_PUBLICATION_BATCH))
            .collect();
        let left = PROFILE_PUBLICATION_BATCH - stale.len();
        if !stale.is_empty() {
            plan.report.forgotten += self.app.store().forget_profile_card_publications(&stale)?;
        }
        for peer in plan.due.drain(..plan.due.len().min(left)) {
            let payload = plan
                .payload
                .as_ref()
                .expect("a due card has its signed payload");
            // Hostile audit of land/c2: a card is an automatic delivery; a peer whose share of
            // the pending queue is full gets it once its queue drains.
            if matches!(
                self.app
                    .store()
                    .outbox()
                    .automatic_room(payload.local, peer),
                Ok(false)
            ) {
                plan.report.skipped.push(peer);
                continue;
            }
            match self
                .app
                .friend_packet_authoring()
                .enqueue_with_payload_class(
                    device,
                    payload.authority.clone(),
                    peer,
                    payload.content_type.clone(),
                    PayloadClass::INLINE,
                    &payload.bytes,
                    now_ms,
                    &mut OsEntropy,
                ) {
                Ok(delivery) => {
                    // The publication marker is already committed with this outbox artifact.
                    self.app
                        .signal_delivery_retry_for_new_work(payload.local, peer);
                    self.app.profile_card_asks.settle(peer);
                    plan.report.queued.push(delivery);
                }
                Err(error) => {
                    tracing::debug!(?error, "profile publication: a card did not queue");
                    plan.report.failed.push(peer);
                }
            }
        }
        plan.report.remaining = !plan.due.is_empty() || !plan.stale.is_empty();
        Ok(!plan.report.remaining)
    }
}

const PROFILE_PUBLICATION_BATCH: usize = 32;
struct PublicationPlan {
    report: ProfilePublicationReport,
    due: VecDeque<AccountId>,
    stale: VecDeque<AccountId>,
    payload: Option<PublicationPayload>,
}
struct PublicationPayload {
    local: AccountId,
    authority: crate::CurrentManifestAuthority,
    content_type: ContentType,
    bytes: Vec<u8>,
}

/// The runtime that publishes this device's profile (see the module doc's
/// "The runtime").
pub(crate) struct ProfilePublicationRuntime {
    cancel: CancellationToken,
    join: JoinHandle<()>,
    asks: JoinHandle<()>,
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
        let asks = crate::profile_card_asks::spawn(
            Arc::clone(&app),
            account_id,
            Arc::clone(&device),
            cancel.clone(),
        );
        let join = tokio::spawn(run(app, account_id, device, blobs, cancel.clone()));
        Self { cancel, join, asks }
    }

    /// Stops the runtime and awaits its tasks.
    pub(crate) async fn shutdown(self) -> Result<(), JoinError> {
        self.cancel.cancel();
        let published = self.join.await;
        let asked = self.asks.await;
        published.and(asked)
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
    let mut announced = crate::run_store_work(|| announced_card(&app, account_id));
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
        &cancel,
    )
    .await;
    loop {
        let retry = backoff.next_due();
        let received = tokio::select! {
            () = cancel.cancelled() => return,
            () = sleep_until(retry), if retry.is_some() => Ok(None),
            // #58: a friend asked for the card (`crate::profile_card_asks`).
            () = app.profile_card_asks.wake.notified() => Ok(None),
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
            &cancel,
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

/// One pass: the friends' cards, and the Spaces' when the announced profile
/// revision or manifest moved from `announced`, the photo kept first.
async fn publish_pass(
    app: &Arc<HubApp>,
    account_id: AccountId,
    device: &DeviceKeyBundle,
    blobs: Option<&FilesystemBlobStore>,
    announced: &mut Option<(u64, ManifestId)>,
    backoff: &mut PeerBackoff,
    cancel: &CancellationToken,
) {
    match wall_clock_ms() {
        Some(now_ms) => {
            if let Err(error) = publish_cards(app, device, now_ms, backoff, cancel).await {
                tracing::debug!(?error, "profile publication: card batches failed");
            }
            if cancel.is_cancelled() {
                return;
            }
        }
        None => tracing::debug!("profile publication: the system clock is unavailable"),
    }
    let announced_now = crate::run_store_work(|| announced_card(app, account_id));
    if announced_now != *announced {
        *announced = announced_now;
        app.scoped_rooms().announce_member_profile(device);
        keep_member_photo(app, blobs).await;
    }
}

async fn publish_cards(
    app: &HubApp,
    device: &DeviceKeyBundle,
    now_ms: u64,
    backoff: &mut PeerBackoff,
    cancel: &CancellationToken,
) -> Result<(), ProfilePublicationError> {
    let now = Instant::now();
    let prepared = crate::run_store_work(|| {
        app.profile_publication()
            .prepare(device, now_ms, |peer, card| {
                backoff.waiting(peer, card, now)
            })
    });
    let mut plan = prepared?;
    if publish_prepared(app, device, now_ms, &mut plan, cancel).await? {
        backoff.record(&plan.report, Instant::now());
    }

    Ok(())
}

async fn publish_prepared(
    app: &HubApp,
    device: &DeviceKeyBundle,
    now_ms: u64,
    plan: &mut PublicationPlan,
    cancel: &CancellationToken,
) -> Result<bool, ProfilePublicationError> {
    loop {
        if cancel.is_cancelled() {
            return Ok(false);
        }
        if crate::run_store_work(|| {
            app.profile_publication()
                .publish_batch(device, now_ms, plan)
        })? {
            return Ok(true);
        }
        tokio::task::yield_now().await;
    }
}

/// Keeps the profile photo and, for a bot, its command list in `blobs` for the Spaces, best
/// effort (see the module doc's "The runtime").
async fn keep_member_photo(app: &Arc<HubApp>, blobs: Option<&FilesystemBlobStore>) {
    let Some(blobs) = blobs else {
        return;
    };
    if let Err(error) = crate::scoped_room::custody_own_member_photo(app, blobs).await {
        tracing::debug!(?error, "profile publication: the member photo was not kept");
    }
    // A bot's command list is served the same way (docs/design/bot-accounts.md).
    if let Err(error) = crate::scoped_room::custody_own_bot_commands(app, blobs).await {
        tracing::debug!(?error, "profile publication: the command list was not kept");
    }
}

/// The local account's current profile revision and the manifest it was
/// signed under; `None` without a profile.
fn announced_card(app: &HubApp, account_id: AccountId) -> Option<(u64, ManifestId)> {
    app.current_view(account_id).ok().and_then(|view| {
        let profile = view.profile()?;
        Some((profile.revision, view.manifest().manifest_id))
    })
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
