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

use std::{collections::BTreeSet, sync::Arc};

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
    sync::broadcast::error::RecvError,
    task::{JoinError, JoinHandle},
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
        let due: Vec<AccountId> = accepted
            .into_iter()
            .filter(|peer| published.get(peer) != Some(&current))
            .collect();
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
                    self.app.signal_delivery_retry(local_account, peer);
                    report.queued.push(delivery);
                }
                Err(error) => {
                    tracing::debug!(?error, "profile publication: a card did not queue");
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
    let mut announced = profile_revision(&app, account_id);
    // A photo kept before this start, or lost since, is kept now.
    keep_member_photo(&app, blobs.as_ref()).await;
    publish_pass(&app, account_id, &device, blobs.as_ref(), &mut announced).await;
    loop {
        let received = tokio::select! {
            () = cancel.cancelled() => return,
            received = invalidations.recv() => received,
        };
        match received {
            Ok(invalidation)
                if invalidation.account_id != account_id
                    || !invalidation
                        .scopes
                        .as_slice()
                        .contains(&StateInvalidationScope::AccountProjection) => {}
            Ok(_) | Err(RecvError::Lagged(_)) => {
                publish_pass(&app, account_id, &device, blobs.as_ref(), &mut announced).await;
            }
            // The app is gone; nothing will change again.
            Err(RecvError::Closed) => return,
        }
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
) {
    match wall_clock_ms() {
        Some(now_ms) => {
            if let Err(error) = app.profile_publication().publish(device, now_ms) {
                tracing::debug!(?error, "profile publication: the pass failed");
            }
        }
        None => tracing::debug!("profile publication: the system clock is unavailable"),
    }
    let revision = profile_revision(app, account_id);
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
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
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
