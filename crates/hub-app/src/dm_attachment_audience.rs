//! Runtime-only DM audience evidence. Pins classify custody, never an unrelated peer's permission.
use crate::HubApp;
use hub_core::{
    codec::decode_canonical_body,
    direct_message::{DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE, DirectMessageAttachments},
    ids::{AccountId, CiphertextBlobHash, ContentId, DeliveryId, GovernanceOpId, IrohEndpointId},
    peer_governance::PeerGovernanceFrontier,
    wire::{ContactState, PacketKind},
};
use hub_crypto::{
    DeviceKeyBundle, LocalMessageDirection, SealedOutboxPayload, open_outbox_payload,
};
use hub_store::{
    ArchivedMessage, ArchivedMessageBody, ContentPinRecord, OutboxDelivery, OutboxState,
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::time::Instant;

// Existing archive hard count50000 and pending outbox hard count10000, each DM at most8 descriptors.
const MAX_AUDIENCE_SOURCES: usize = (hub_store::MAX_MESSAGE_ARCHIVE_RECORDS as usize + 10_000) * 8;
const RECHECK_INTERVAL: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Eq)]
enum Source {
    Archive {
        delivery: DeliveryId,
        fingerprint: [u8; 32],
    },
    Pending {
        delivery: DeliveryId,
        fingerprint: [u8; 32],
    },
}
impl Source {
    fn identity(&self) -> (u8, DeliveryId) {
        match self {
            Self::Archive { delivery, .. } => (1, *delivery),
            Self::Pending { delivery, .. } => (2, *delivery),
        }
    }
}
#[derive(Clone, Debug)]
struct Entry {
    peer: AccountId,
    content: ContentId,
    bytes: u64,
    source: Source,
    version: u64,
}

#[derive(Default)]
struct Index {
    sources: BTreeMap<CiphertextBlobHash, Vec<Entry>>,
    count: usize,
    cold_complete: bool,
}

pub(crate) struct DmServeContext {
    app: Arc<HubApp>,
    account: AccountId,
    device: Arc<DeviceKeyBundle>,
    provider_endpoint: IrohEndpointId,
    index: Mutex<Index>,
}

#[derive(Clone)]
enum AuthoritySource {
    OwnAccount,
    Dm(Entry),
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
            index: Mutex::new(Index::default()),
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
    fn append(&self, hash: CiphertextBlobHash, entry: Entry) -> Result<(), ()> {
        let mut index = self.index.lock().map_err(|_| ())?;
        if let Some(previous) = index.sources.get_mut(&hash).and_then(|entries| {
            entries.iter_mut().find(|old| {
                old.peer == entry.peer
                    && old.content == entry.content
                    && old.source.identity() == entry.source.identity()
            })
        }) {
            if previous.version <= entry.version {
                *previous = entry;
            }
            return Ok(());
        }
        if index.count >= MAX_AUDIENCE_SOURCES {
            index.cold_complete = false;
            return Err(());
        }
        index.sources.entry(hash).or_default().push(entry);
        index.count += 1;
        Ok(())
    }
    fn add_body(
        &self,
        peer: AccountId,
        source: Source,
        version: u64,
        body: DirectMessageAttachments,
    ) -> Result<(), ()> {
        for attachment in body.attachments.as_slice() {
            if attachment.provider_device_id != self.device.device_id()
                || attachment.provider_device_generation != self.device.generation()
            {
                continue;
            }
            self.append(
                attachment.ciphertext_blob_hash,
                Entry {
                    peer,
                    content: attachment.content_id,
                    bytes: attachment.ciphertext_bytes,
                    source: source.clone(),
                    version,
                },
            )?;
        }
        Ok(())
    }
    fn add_archive(&self, message: &ArchivedMessage) -> Result<(), ()> {
        if message.direction() != LocalMessageDirection::Outgoing
            || message.body() != ArchivedMessageBody::Attachments
        {
            return Ok(());
        }
        if message.device_id() != self.device.device_id()
            || message.device_generation() != self.device.generation()
        {
            return Err(());
        }
        let binding = message.binding(&self.device).map_err(|_| ())?;
        let body = hub_crypto::open_local_message_body(&self.device, &binding, message.sealed())
            .map_err(|_| ())?;
        let body = decode_canonical_body::<DirectMessageAttachments>(&body).map_err(|_| ())?;
        self.add_body(
            message.peer_account_id(),
            Source::Archive {
                delivery: message.delivery_id(),
                fingerprint: archive_fingerprint(message)?,
            },
            message.archive_seq(),
            body,
        )
    }
    fn add_pending(&self, delivery: &OutboxDelivery) -> Result<(), ()> {
        let packet = &delivery.envelope;
        if delivery.state != OutboxState::Pending
            || packet.from_account != self.account
            || packet.kind != PacketKind::GENERIC
            || packet.content_type.as_str() != DIRECT_MESSAGE_ATTACHMENTS_CONTENT_TYPE
        {
            return Ok(());
        }
        if packet.from_device != self.device.device_id()
            || packet.from_device_generation != self.device.generation()
        {
            return Err(());
        }
        let bytes = self
            .app
            .store()
            .outbox()
            .payload_source(packet.delivery_id)
            .map_err(|_| ())?
            .ok_or(())?;
        let source = SealedOutboxPayload::decode(&bytes).map_err(|_| ())?;
        let plaintext =
            open_outbox_payload(&self.device, self.account, packet.delivery_id, &source)
                .map_err(|_| ())?;
        let body = decode_canonical_body::<DirectMessageAttachments>(&plaintext).map_err(|_| ())?;
        self.add_body(
            packet.to_account,
            Source::Pending {
                delivery: packet.delivery_id,
                fingerprint: *blake3::hash(&bytes).as_bytes(),
            },
            u64::from(packet.delivery_revision),
            body,
        )
    }
    /// Cold only. Hot app authoring inserts exact committed sources; GET never walks the archive/outbox.
    pub(crate) fn hydrate(&self) {
        let mut complete = true;
        let mut cursor = None;
        let mut count = 0;
        loop {
            let Ok((page, next)) =
                self.app
                    .store()
                    .message_archive()
                    .scan_account_page(self.account, cursor, 100)
            else {
                complete = false;
                break;
            };
            count += page.len();
            if count > hub_store::MAX_MESSAGE_ARCHIVE_RECORDS as usize {
                complete = false;
                break;
            }
            for message in page {
                if self.add_archive(&message).is_err() {
                    complete = false;
                }
            }
            cursor = next;
            if cursor.is_none() {
                break;
            }
        }
        let mut cursor = None;
        let mut count = 0;
        loop {
            let Ok((page, next)) =
                self.app
                    .store()
                    .outbox()
                    .pending_account_page(self.account, cursor, 100)
            else {
                complete = false;
                break;
            };
            count += page.len();
            if count > 10_000 {
                complete = false;
                break;
            }
            for delivery in page {
                if self.add_pending(&delivery).is_err() {
                    complete = false;
                }
            }
            cursor = next;
            if cursor.is_none() {
                break;
            }
        }
        if let Ok(mut index) = self.index.lock() {
            index.cold_complete = complete;
            tracing::debug!(account=?self.account, complete=index.cold_complete, sources=index.count,"DM audience cold reconstruction finished");
        }
    }
    pub(crate) fn note_delivery(&self, device: &DeviceKeyBundle, delivery: &OutboxDelivery) {
        if self.is_current()
            && device.device_id() == self.device.device_id()
            && device.generation() == self.device.generation()
            && delivery.envelope.from_account == self.account
        {
            let _ = self.add_pending(delivery);
            if let Ok(Some(message)) = self
                .app
                .store()
                .message_archive()
                .message(self.account, delivery.envelope.delivery_id)
            {
                let _ = self.add_archive(&message);
            }
        }
    }
    fn confirm_participant(
        &self,
        requester: AccountId,
        endpoint: IrohEndpointId,
    ) -> Result<Confirmed, ()> {
        if !self.is_current() {
            return Err(());
        }
        let identity = self
            .app
            .store()
            .local_identity()
            .map_err(|_| ())?
            .ok_or(())?;
        if identity.account_id() != self.account
            || identity.device_id() != self.device.device_id()
            || identity.device_generation() != self.device.generation()
            || identity.iroh_endpoint_id() != self.provider_endpoint
        {
            return Err(());
        }
        let checkpoint = self
            .app
            .store()
            .account_views()
            .load_current_checkpoint(self.account)
            .map_err(|_| ())?
            .ok_or(())?;
        let manifest = &checkpoint.snapshot.id_body.manifest;
        let local_frontier = self
            .app
            .store()
            .governance()
            .persisted_frontier_token(self.account)
            .map_err(|_| ())?;
        if manifest.id_body.governance_heads.as_slice() != local_frontier.as_slice()
            || !manifest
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
            return Err(());
        }
        let peer_frontier = if requester == self.account {
            if !manifest
                .id_body
                .active_devices
                .as_slice()
                .iter()
                .any(|entry| entry.iroh_endpoint_id == endpoint)
            {
                return Err(());
            }
            None
        } else {
            if !checkpoint
                .snapshot
                .id_body
                .contacts
                .as_slice()
                .iter()
                .any(|contact| {
                    contact.peer_account == requester && contact.state == ContactState::ACCEPTED
                })
            {
                return Err(());
            }
            let (snapshot, guard) = self
                .app
                .store()
                .peer_governance()
                .snapshot_with_guard(self.account, requester)
                .map_err(|_| ())?;
            let snapshot = snapshot.ok_or(())?;
            if snapshot.frontier.refresh_required {
                return Err(());
            }
            let manifest = guard.current_manifest().ok_or(())?;
            if manifest.id_body.account_id != requester
                || !manifest
                    .id_body
                    .active_devices
                    .as_slice()
                    .iter()
                    .any(|entry| entry.iroh_endpoint_id == endpoint)
            {
                return Err(());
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
    fn source_live(&self, entry: &Entry) -> bool {
        match &entry.source {
            Source::Archive {
                delivery,
                fingerprint,
            } => self
                .app
                .store()
                .message_archive()
                .message(self.account, *delivery)
                .ok()
                .flatten()
                .is_some_and(|message| {
                    message.peer_account_id() == entry.peer
                        && message.direction() == LocalMessageDirection::Outgoing
                        && message
                            .admitted_at_ms()
                            .checked_add(hub_store::MESSAGE_ARCHIVE_RETENTION_MS)
                            .zip(now_ms())
                            .is_some_and(|(expiry, now)| expiry > now)
                        && archive_fingerprint(&message).ok().as_ref() == Some(fingerprint)
                }),
            Source::Pending {
                delivery,
                fingerprint,
            } => {
                self.app
                    .store()
                    .outbox()
                    .get(*delivery)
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
                        .payload_source(*delivery)
                        .ok()
                        .flatten()
                        .is_some_and(|bytes| blake3::hash(&bytes).as_bytes() == fingerprint)
            }
        }
    }

    pub(crate) fn authorize(
        self: &Arc<Self>,
        endpoint: IrohEndpointId,
        record: &ContentPinRecord,
    ) -> Result<Arc<DmTransferAuthority>, ()> {
        // A store directory has exactly one local identity. Its active own devices retain direct own-upload access.
        if let Ok(confirmed) = self.confirm_participant(self.account, endpoint) {
            return Ok(Arc::new(DmTransferAuthority {
                context: Arc::clone(self),
                requester: self.account,
                endpoint,
                source: AuthoritySource::OwnAccount,
                confirmed: Mutex::new(confirmed),
            }));
        }
        let entries = self
            .index
            .lock()
            .map_err(|_| ())?
            .sources
            .get(&record.hash)
            .cloned()
            .unwrap_or_default();
        for entry in entries {
            if entry.content != record.content_id
                || entry.bytes != record.ciphertext_bytes
                || !self.source_live(&entry)
            {
                continue;
            }
            if let Ok(confirmed) = self.confirm_participant(entry.peer, endpoint) {
                return Ok(Arc::new(DmTransferAuthority {
                    context: Arc::clone(self),
                    requester: entry.peer,
                    endpoint,
                    source: AuthoritySource::Dm(entry),
                    confirmed: Mutex::new(confirmed),
                }));
            }
        }
        Err(())
    }
}
impl DmTransferAuthority {
    pub(crate) fn requester(&self) -> AccountId {
        self.requester
    }
    fn source_live(&self) -> bool {
        match &self.source {
            AuthoritySource::OwnAccount => true,
            AuthoritySource::Dm(entry) => self.context.source_live(entry),
        }
    }
    pub(crate) fn revalidate(&self, app: &Arc<HubApp>) -> bool {
        if !Arc::ptr_eq(app, &self.context.app) || !self.source_live() {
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
fn archive_fingerprint(message: &ArchivedMessage) -> Result<[u8; 32], ()> {
    let mut hash = blake3::Hasher::new();
    hash.update(b"hub.dm-audience-source.transient.v1");
    hash.update(message.account_id().as_bytes());
    hash.update(message.device_id().as_bytes());
    hash.update(&message.device_generation().to_le_bytes());
    hash.update(message.peer_account_id().as_bytes());
    hash.update(message.delivery_id().as_bytes());
    hash.update(message.packet_id().as_bytes());
    hash.update(&message.created_at_ms().to_le_bytes());
    hash.update(&message.admitted_at_ms().to_le_bytes());
    hash.update(&message.archive_seq().to_le_bytes());
    hash.update(&[
        match message.direction() {
            LocalMessageDirection::Outgoing => 1,
            LocalMessageDirection::Incoming => 2,
        },
        match message.body() {
            ArchivedMessageBody::Text => 1,
            ArchivedMessageBody::Attachments => 2,
        },
    ]);
    hash.update(&message.sealed().encode().map_err(|_| ())?);
    Ok(*hash.finalize().as_bytes())
}
fn now_ms() -> Option<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|value| u64::try_from(value.as_millis()).ok())
}

#[cfg(test)]
mod tests;
