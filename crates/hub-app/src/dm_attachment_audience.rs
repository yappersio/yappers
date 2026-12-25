//! Who may fetch a DM file from this device (R-FRIEND-3). Every archived DM that carries files
//! names its conversation peer in the archive's stored audience index, written in the
//! transaction that archives it, sent or received, from a packet or a sibling's copy; a fetch
//! reads the rows of its one blob hash. A DM still pending in the outbox, which is bounded, is
//! kept here as well, since clearing its conversation must not stop its delivery. DMs archived
//! before the index existed are opened in pages after start ([`DmServeContext::backfill`]).
//! Pins classify custody, never an unrelated peer's permission.
use crate::HubApp;
use hub_core::{
    codec::decode_canonical_body,
    direct_message::{
        DIRECT_MESSAGE_ATTACHMENTS, DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE,
        DirectMessageAttachments,
    },
    ids::{AccountId, CiphertextBlobHash, ContentId, DeliveryId, GovernanceOpId, IrohEndpointId},
    peer_governance::PeerGovernanceFrontier,
    wire::{ContactState, PacketKind},
};
use hub_crypto::{DeviceKeyBundle, SealedOutboxPayload, open_outbox_payload};
use hub_store::{
    ArchivedAttachmentRef, ArchivedMessage, ArchivedMessageBody, ContentPinRecord, OutboxDelivery,
    OutboxState,
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::Instant;

/// The outbox's hard count of pending deliveries.
const PENDING_OUTBOX_DELIVERIES: usize = 10_000;
/// Every file of every pending DM.
const MAX_PENDING_SOURCES: usize = PENDING_OUTBOX_DELIVERIES * DIRECT_MESSAGE_ATTACHMENTS;
/// Archived DMs one backfill step opens.
const BACKFILL_PAGE: usize = 100;
const RECHECK_INTERVAL: Duration = Duration::from_secs(5);

/// One file of a DM still pending in the outbox.
#[derive(Clone, Debug)]
struct PendingEntry {
    peer: AccountId,
    content: ContentId,
    bytes: u64,
    delivery: DeliveryId,
    fingerprint: [u8; 32],
    version: u64,
}

#[derive(Default)]
struct PendingIndex {
    sources: BTreeMap<CiphertextBlobHash, Vec<PendingEntry>>,
    count: usize,
}

impl PendingIndex {
    /// The deliveries the index names, each once.
    fn deliveries(&self) -> std::collections::BTreeSet<DeliveryId> {
        self.sources
            .values()
            .flatten()
            .map(|entry| entry.delivery)
            .collect()
    }

    /// Drops every entry `keep` does not keep.
    fn retain(&mut self, mut keep: impl FnMut(&PendingEntry) -> bool) {
        let mut count = 0;
        self.sources.retain(|_, entries| {
            entries.retain(&mut keep);
            count += entries.len();
            !entries.is_empty()
        });
        self.count = count;
    }
}

/// Why a pending DM's files did not join the audience.
#[derive(Debug)]
enum PendingError {
    /// The outbox row or its payload could not be read.
    Store,
    /// The payload did not open or decode as a DM's files.
    Unreadable,
    /// Every pending source slot holds a DM still in the outbox.
    Full,
}

/// Why a peer may fetch a file: an archived DM with it in the store's index, or a pending one.
#[derive(Clone, Debug)]
enum DmSource {
    Archived {
        hash: CiphertextBlobHash,
        peer: AccountId,
        delivery: DeliveryId,
        content: ContentId,
        bytes: u64,
    },
    Pending(PendingEntry),
}

impl DmSource {
    fn peer(&self) -> AccountId {
        match self {
            Self::Archived { peer, .. } => *peer,
            Self::Pending(entry) => entry.peer,
        }
    }

    fn content(&self) -> ContentId {
        match self {
            Self::Archived { content, .. } => *content,
            Self::Pending(entry) => entry.content,
        }
    }
}

pub(crate) struct DmServeContext {
    app: Arc<HubApp>,
    account: AccountId,
    device: Arc<DeviceKeyBundle>,
    provider_endpoint: IrohEndpointId,
    pending: Mutex<PendingIndex>,
    /// One backfill step at a time, from the background walk or a fetch waiting for it.
    backfill_step: Mutex<()>,
    /// Whether [`Self::hydrate`] has run: until then a file of a DM pending in the outbox is
    /// not known, so an admission that needs the pending DMs waits for it
    /// ([`Self::hydrated`]).
    hydrated: tokio::sync::watch::Sender<bool>,
}

#[derive(Clone)]
enum AuthoritySource {
    OwnAccount,
    Dm(DmSource),
}
#[derive(Clone)]
struct Confirmed {
    at: Instant,
    epoch: Option<u64>,
    local_frontier: Vec<GovernanceOpId>,
    peer_frontier: Option<PeerGovernanceFrontier>,
}

pub(crate) struct DmTransferAuthority {
    context: Arc<DmServeContext>,
    requester: AccountId,
    endpoint: IrohEndpointId,
    source: AuthoritySource,
    confirmed: Mutex<Confirmed>,
}

/// Why a file was not served, for the log: no account, name or message in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ServeRefusal {
    /// Another account network serves by now.
    Replaced,
    /// The store could not be read.
    Store,
    /// This device is not, or no longer, the one the account's list of devices names.
    LocalDevice,
    /// This account's own view is being rebuilt.
    OwnViewRebuilding,
    /// This account's list of devices is behind its own governance.
    OwnDevicesBehind,
    /// No message kept here gives the asking device this file.
    NoMessage,
    /// The person stopped sharing it.
    Unshared,
    /// The asking account is no accepted contact.
    NotAContact,
    /// The contact's list of devices is being refreshed.
    PeerRefreshing,
    /// The contact's list of devices is not known here.
    PeerUnknown,
    /// The asking device is not on its account's list.
    PeerDevice,
}

impl ServeRefusal {
    /// Whether the refusal says nothing about who asks, only that this device cannot tell just
    /// now: the same request may be served in a moment.
    pub(crate) const fn is_momentary(self) -> bool {
        matches!(
            self,
            Self::OwnViewRebuilding | Self::OwnDevicesBehind | Self::PeerRefreshing
        )
    }
}

impl DmServeContext {
    pub(crate) fn install(
        app: Arc<HubApp>,
        account: AccountId,
        device: Arc<DeviceKeyBundle>,
        provider_endpoint: IrohEndpointId,
    ) -> Arc<Self> {
        let current = Arc::new(Self {
            app: Arc::clone(&app),
            account,
            device,
            provider_endpoint,
            pending: Mutex::new(PendingIndex::default()),
            backfill_step: Mutex::new(()),
            hydrated: tokio::sync::watch::Sender::new(false),
        });
        if let Ok(mut owner) = app.dm_attachment_audience_owner.lock() {
            *owner = Arc::downgrade(&current);
        }
        current
    }
    fn is_current(&self) -> bool {
        self.app
            .dm_attachment_audience_owner
            .lock()
            .ok()
            .and_then(|owner| owner.upgrade())
            .is_some_and(|owner| std::ptr::eq(Arc::as_ptr(&owner), self))
    }
    fn add_pending(&self, delivery: &OutboxDelivery) -> Result<(), PendingError> {
        let packet = &delivery.envelope;
        if delivery.state != OutboxState::Pending
            || packet.from_account != self.account
            || packet.from_device != self.device.device_id()
            || packet.from_device_generation != self.device.generation()
            || packet.kind != PacketKind::GENERIC
            || packet.content_type.as_str() != DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE
        {
            return Ok(());
        }
        let bytes = self
            .app
            .store()
            .outbox()
            .payload_source(packet.delivery_id)
            .map_err(|_| PendingError::Store)?
            .ok_or(PendingError::Store)?;
        let source = SealedOutboxPayload::decode(&bytes).map_err(|_| PendingError::Unreadable)?;
        let plaintext =
            open_outbox_payload(&self.device, self.account, packet.delivery_id, &source)
                .map_err(|_| PendingError::Unreadable)?;
        let body = decode_canonical_body::<DirectMessageAttachments>(&plaintext)
            .map_err(|_| PendingError::Unreadable)?;
        let fingerprint = *blake3::hash(&bytes).as_bytes();
        let version = u64::from(packet.delivery_revision);
        if self.pending_lock().count + body.attachments.as_slice().len() > MAX_PENDING_SOURCES {
            self.prune_delivered();
        }
        let mut pending = self.pending_lock();
        for attachment in body.attachments.as_slice() {
            let entry = PendingEntry {
                peer: packet.to_account,
                content: attachment.content_id,
                bytes: attachment.ciphertext_bytes,
                delivery: packet.delivery_id,
                fingerprint,
                version,
            };
            if let Some(previous) = pending
                .sources
                .get_mut(&attachment.ciphertext_blob_hash)
                .and_then(|entries| {
                    entries.iter_mut().find(|old| {
                        old.peer == entry.peer
                            && old.content == entry.content
                            && old.delivery == entry.delivery
                    })
                })
            {
                if previous.version <= entry.version {
                    *previous = entry;
                }
                continue;
            }
            if pending.count >= MAX_PENDING_SOURCES {
                return Err(PendingError::Full);
            }
            pending
                .sources
                .entry(attachment.ciphertext_blob_hash)
                .or_default()
                .push(entry);
            pending.count += 1;
        }
        Ok(())
    }
    fn pending_lock(&self) -> std::sync::MutexGuard<'_, PendingIndex> {
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Drops the entries of DMs no longer pending in the outbox: delivered ones are in the
    /// archive's own index by now. The outbox is read without the index's lock held.
    fn prune_delivered(&self) {
        let deliveries = self.pending_lock().deliveries();
        let outbox = self.app.store().outbox();
        // An unreadable row stays: only a DM known to have left the outbox goes.
        let gone = deliveries
            .into_iter()
            .filter(|delivery| match outbox.get(*delivery) {
                Ok(None) => true,
                Ok(Some(row)) => row.state != OutboxState::Pending,
                Err(_) => false,
            })
            .collect::<std::collections::BTreeSet<_>>();
        if !gone.is_empty() {
            self.pending_lock()
                .retain(|entry| !gone.contains(&entry.delivery));
        }
    }

    /// Loads the DMs pending in the outbox, which is bounded. Archived DMs are not walked: the
    /// store's audience index answers for them. Marks the context hydrated however it ends.
    pub(crate) fn hydrate(&self) {
        /// Marks the context hydrated when dropped, a panic included: an admission waiting
        /// for it then never waits for good.
        struct MarkHydrated<'a>(&'a tokio::sync::watch::Sender<bool>);
        impl Drop for MarkHydrated<'_> {
            fn drop(&mut self) {
                self.0.send_replace(true);
            }
        }
        let _hydrated = MarkHydrated(&self.hydrated);
        self.load_pending();
    }
    /// Returns once [`Self::hydrate`] has run.
    pub(crate) async fn hydrated(&self) {
        let mut hydrated = self.hydrated.subscribe();
        let _ = hydrated.wait_for(|hydrated| *hydrated).await;
    }
    fn load_pending(&self) {
        let mut cursor = None;
        let mut loaded = 0;
        loop {
            let Ok((page, next)) =
                self.app
                    .store()
                    .outbox()
                    .pending_account_page(self.account, cursor, 100)
            else {
                tracing::warn!(account=?self.account, "DM audience could not page the outbox");
                return;
            };
            loaded += page.len();
            for delivery in page {
                if let Err(error) = self.add_pending(&delivery) {
                    tracing::warn!(
                        account=?self.account,
                        ?error,
                        "a pending DM's files could not join the audience"
                    );
                }
            }
            cursor = next;
            if cursor.is_none() || loaded > PENDING_OUTBOX_DELIVERIES {
                return;
            }
        }
    }
    /// Indexes the files of the DMs archived before the store's audience index existed, one page
    /// at a time, until none is left, a step fails, or this context is replaced; a later start
    /// resumes where it stopped. Runs in the background, never in a fetch's way.
    pub(crate) fn backfill(&self) {
        while self.is_current() {
            match self.backfill_one_step() {
                Ok(true) => {}
                Ok(false) => return,
                Err(()) => {
                    tracing::warn!(
                        account=?self.account,
                        "DM file audience backfill stopped; the next start resumes it"
                    );
                    return;
                }
            }
        }
    }
    /// Opens one page of the archived DMs the index does not hold yet and indexes their files.
    /// Returns whether DMs remain.
    fn backfill_one_step(&self) -> Result<bool, ()> {
        let _step = self.backfill_step.lock().map_err(|_| ())?;
        let archive = self.app.store().message_archive();
        let Some(state) = archive.attachment_index_backfill().map_err(|_| ())? else {
            return Ok(false);
        };
        let (page, next) = archive
            .scan_account_page(
                self.account,
                (state.after_seq > 0).then_some(state.after_seq),
                BACKFILL_PAGE,
            )
            .map_err(|_| ())?;
        let mut files = Vec::new();
        for message in page
            .iter()
            .filter(|message| message.archive_seq() <= state.through_seq)
        {
            if message.body() != ArchivedMessageBody::Attachments {
                continue;
            }
            // A DM this device's key does not open has no file this device can name.
            if let Ok(refs) = self.archived_files(message) {
                files.push((message.delivery_id(), refs));
            }
        }
        let scanned_through = next.unwrap_or(state.through_seq).min(state.through_seq);
        let left = archive
            .index_backfilled_attachments(self.account, state, scanned_through, &files)
            .map_err(|_| ())?;
        Ok(left.is_some())
    }
    fn archived_files(&self, message: &ArchivedMessage) -> Result<Vec<ArchivedAttachmentRef>, ()> {
        let binding = message.binding(&self.device).map_err(|_| ())?;
        let body = hub_crypto::open_local_message_body(&self.device, &binding, message.sealed())
            .map_err(|_| ())?;
        let body = decode_canonical_body::<DirectMessageAttachments>(&body).map_err(|_| ())?;
        Ok(body
            .attachments
            .as_slice()
            .iter()
            .map(|attachment| ArchivedAttachmentRef {
                ciphertext_blob_hash: attachment.ciphertext_blob_hash,
                content_id: attachment.content_id,
                ciphertext_bytes: attachment.ciphertext_bytes,
            })
            .collect())
    }
    /// The archived DMs that carry the file of `record`, from the store's index. While the
    /// backfill has DMs left, an unknown hash waits for it instead of being refused.
    fn archived_sources(&self, record: &ContentPinRecord) -> Vec<DmSource> {
        loop {
            let sources = self.indexed_sources(record);
            if !sources.is_empty() {
                return sources;
            }
            if !matches!(self.backfill_one_step(), Ok(true)) {
                return self.indexed_sources(record);
            }
        }
    }
    fn indexed_sources(&self, record: &ContentPinRecord) -> Vec<DmSource> {
        self.app
            .store()
            .message_archive()
            .attachment_audience(self.account, record.hash)
            .unwrap_or_default()
            .into_iter()
            .filter(|row| {
                row.content_id == record.content_id
                    && row.ciphertext_bytes == record.ciphertext_bytes
            })
            .map(|row| DmSource::Archived {
                hash: record.hash,
                peer: row.peer_account_id,
                delivery: row.delivery_id,
                content: row.content_id,
                bytes: row.ciphertext_bytes,
            })
            .collect()
    }
    pub(crate) fn note_delivery(&self, device: &DeviceKeyBundle, delivery: &OutboxDelivery) {
        if self.is_current()
            && device.device_id() == self.device.device_id()
            && device.generation() == self.device.generation()
            && delivery.envelope.from_account == self.account
            && let Err(error) = self.add_pending(delivery)
        {
            tracing::warn!(
                account=?self.account,
                ?error,
                "a new DM's files could not join the audience"
            );
        }
    }
    fn confirm_participant(
        &self,
        requester: AccountId,
        endpoint: IrohEndpointId,
    ) -> Result<Confirmed, ServeRefusal> {
        if !self.is_current() {
            return Err(ServeRefusal::Replaced);
        }
        let identity = self
            .app
            .store()
            .local_identity()
            .map_err(|_| ServeRefusal::Store)?
            .ok_or(ServeRefusal::LocalDevice)?;
        if identity.account_id() != self.account
            || identity.device_id() != self.device.device_id()
            || identity.device_generation() != self.device.generation()
            || identity.iroh_endpoint_id() != self.provider_endpoint
        {
            return Err(ServeRefusal::LocalDevice);
        }
        let view = self
            .app
            .store()
            .account_views()
            .current_view(self.account)
            .map_err(|_| ServeRefusal::Store)?
            .ok_or(ServeRefusal::OwnViewRebuilding)?;
        let manifest = view.manifest();
        let local_frontier = self
            .app
            .store()
            .governance()
            .persisted_frontier_token(self.account)
            .map_err(|_| ServeRefusal::Store)?;
        if manifest.id_body.governance_heads.as_slice() != local_frontier.as_slice() {
            return Err(ServeRefusal::OwnDevicesBehind);
        }
        if !manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .any(|entry| {
                entry.device_id == self.device.device_id()
                    && entry.device_generation == self.device.generation()
                    && entry.iroh_endpoint_id == self.provider_endpoint
                    && entry.signing_public_key == self.device.signing_key().public_key()
                    && entry.encryption_public_key == self.device.encryption_key().public_key()
            })
        {
            return Err(ServeRefusal::LocalDevice);
        }
        let peer_frontier = if requester == self.account {
            if !manifest
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .any(|entry| entry.iroh_endpoint_id == endpoint)
            {
                return Err(ServeRefusal::PeerDevice);
            }
            None
        } else {
            if view
                .contact(requester)
                .is_none_or(|contact| contact.state != ContactState::ACCEPTED)
            {
                return Err(ServeRefusal::NotAContact);
            }
            let (snapshot, guard) = self
                .app
                .store()
                .peer_governance()
                .snapshot_with_guard(self.account, requester)
                .map_err(|_| ServeRefusal::Store)?;
            let snapshot = snapshot.ok_or(ServeRefusal::PeerUnknown)?;
            if snapshot.frontier.refresh_required {
                return Err(ServeRefusal::PeerRefreshing);
            }
            let manifest = guard.current_manifest().ok_or(ServeRefusal::PeerUnknown)?;
            if manifest.id_body.account_id != requester
                || !manifest
                    .id_body
                    .active_devices
                    .as_slice()
                    .iter()
                    .any(|entry| entry.iroh_endpoint_id == endpoint)
            {
                return Err(ServeRefusal::PeerDevice);
            }
            Some(snapshot.frontier)
        };
        Ok(Confirmed {
            at: Instant::now(),
            epoch: self.app.state_invalidations.current_sequence(),
            local_frontier,
            peer_frontier,
        })
    }
    fn source_live(&self, source: &DmSource) -> bool {
        match source {
            DmSource::Archived {
                hash,
                peer,
                delivery,
                content,
                bytes,
            } => self
                .app
                .store()
                .message_archive()
                .attachment_audience(self.account, *hash)
                .ok()
                .is_some_and(|rows| {
                    rows.iter().any(|row| {
                        row.peer_account_id == *peer
                            && row.delivery_id == *delivery
                            && row.content_id == *content
                            && row.ciphertext_bytes == *bytes
                    })
                }),
            DmSource::Pending(entry) => {
                self.app
                    .store()
                    .outbox()
                    .get(entry.delivery)
                    .ok()
                    .flatten()
                    .is_some_and(|delivery| {
                        delivery.state == OutboxState::Pending
                            && delivery.envelope.from_account == self.account
                            && delivery.envelope.from_device == self.device.device_id()
                            && delivery.envelope.from_device_generation == self.device.generation()
                            && delivery.envelope.to_account == entry.peer
                            && delivery.envelope.kind == PacketKind::GENERIC
                            && delivery.envelope.content_type.as_str()
                                == DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE
                    })
                    && self
                        .app
                        .store()
                        .outbox()
                        .payload_source(entry.delivery)
                        .ok()
                        .flatten()
                        .is_some_and(|bytes| blake3::hash(&bytes).as_bytes() == &entry.fingerprint)
            }
        }
    }

    pub(crate) fn authorize(
        self: &Arc<Self>,
        endpoint: IrohEndpointId,
        record: &ContentPinRecord,
    ) -> Result<Arc<DmTransferAuthority>, ServeRefusal> {
        // A store directory has exactly one local identity. Its active own devices retain direct own-upload access.
        let mut refusal = match self.confirm_participant(self.account, endpoint) {
            Ok(confirmed) => {
                return Ok(Arc::new(DmTransferAuthority {
                    context: Arc::clone(self),
                    requester: self.account,
                    endpoint,
                    source: AuthoritySource::OwnAccount,
                    confirmed: Mutex::new(confirmed),
                }));
            }
            // No device of this account: a message must give it the file.
            Err(ServeRefusal::PeerDevice) => ServeRefusal::NoMessage,
            // This device cannot tell who asks, whoever it is.
            Err(refusal) => return Err(refusal),
        };
        if self
            .app
            .store()
            .storage_unshare()
            .is_content(record.content_id)
            .map_err(|_| ServeRefusal::Store)?
        {
            return Err(ServeRefusal::Unshared);
        }
        let pending = self
            .pending_lock()
            .sources
            .get(&record.hash)
            .cloned()
            .unwrap_or_default();
        let sources = self.archived_sources(record).into_iter().chain(
            pending
                .into_iter()
                .filter(|entry| {
                    entry.content == record.content_id && entry.bytes == record.ciphertext_bytes
                })
                .map(DmSource::Pending),
        );
        for source in sources {
            if !self.source_live(&source) {
                // A DM that left the outbox is answered by the archive's index from now on.
                if let DmSource::Pending(stale) = &source {
                    self.pending_lock().retain(|entry| {
                        entry.delivery != stale.delivery
                            || entry.content != stale.content
                            || entry.fingerprint != stale.fingerprint
                    });
                }
                continue;
            }
            if self
                .app
                .store()
                .storage_unshare()
                .is_direct_message(source.peer())
                .map_err(|_| ServeRefusal::Store)?
            {
                refusal = ServeRefusal::Unshared;
                continue;
            }
            match self.confirm_participant(source.peer(), endpoint) {
                Ok(confirmed) => {
                    return Ok(Arc::new(DmTransferAuthority {
                        context: Arc::clone(self),
                        requester: source.peer(),
                        endpoint,
                        source: AuthoritySource::Dm(source),
                        confirmed: Mutex::new(confirmed),
                    }));
                }
                Err(refused) => refusal = refused,
            }
        }
        Err(refusal)
    }
}
impl DmTransferAuthority {
    pub(crate) fn requester(&self) -> AccountId {
        self.requester
    }
    fn source_live(&self) -> bool {
        match &self.source {
            AuthoritySource::OwnAccount => true,
            AuthoritySource::Dm(source) => self.context.source_live(source),
        }
    }
    pub(crate) fn revalidate(&self, app: &Arc<HubApp>) -> bool {
        if !Arc::ptr_eq(app, &self.context.app) || !self.source_live() {
            return false;
        }
        if let AuthoritySource::Dm(source) = &self.source
            && app
                .store()
                .storage_unshare()
                .blocks(
                    source.content(),
                    Some(hub_store::StorageUnshareTarget::DirectMessage(
                        source.peer(),
                    )),
                )
                .unwrap_or(true)
        {
            return false;
        }
        let Ok(confirmed) = self
            .context
            .confirm_participant(self.requester, self.endpoint)
        else {
            return false;
        };
        let Ok(mut previous) = self.confirmed.lock() else {
            return false;
        };
        *previous = confirmed;
        true
    }
    /// Whether [`Self::revalidate_if_due`] has anything to check: the last
    /// confirmation is [`RECHECK_INTERVAL`] old, state was invalidated since,
    /// or this context was replaced. In-memory reads only, no store access.
    pub(crate) fn due(&self) -> bool {
        if !self.context.is_current() {
            return true;
        }
        let Ok(previous) = self.confirmed.lock() else {
            return true;
        };
        previous.at.elapsed() >= RECHECK_INTERVAL
            || previous.epoch.is_none()
            || previous.epoch != self.context.app.state_invalidations.current_sequence()
    }
    pub(crate) fn revalidate_if_due(&self, app: &Arc<HubApp>) -> bool {
        if !Arc::ptr_eq(app, &self.context.app) || !self.context.is_current() || !self.source_live()
        {
            return false;
        }
        let Ok(previous) = self.confirmed.lock().map(|value| value.clone()) else {
            return false;
        };
        let local = self
            .context
            .app
            .store()
            .governance()
            .persisted_frontier_token(self.context.account)
            .ok();
        let peer = if self.requester == self.context.account {
            Some(None)
        } else {
            self.context
                .app
                .store()
                .peer_governance()
                .persisted_frontier_token(self.context.account, self.requester)
                .ok()
        };
        if previous.at.elapsed() < RECHECK_INTERVAL
            && previous.epoch.is_some()
            && previous.epoch == self.context.app.state_invalidations.current_sequence()
            && local.as_ref() == Some(&previous.local_frontier)
            && peer.as_ref() == Some(&previous.peer_frontier)
        {
            true
        } else {
            self.revalidate(app)
        }
    }
}
pub(crate) fn note_authored_dm(app: &HubApp, device: &DeviceKeyBundle, delivery: &OutboxDelivery) {
    let context = app
        .dm_attachment_audience_owner
        .lock()
        .ok()
        .and_then(|owner| owner.upgrade());
    if let Some(context) = context {
        context.note_delivery(device, delivery);
    }
}

#[cfg(test)]
mod tests;
