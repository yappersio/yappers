//! Mini app state (note 33, S3; channels in S5 through `scoped_room::app_lane`): the instance rows,
//! the update store and the DTOs the desktop runner reads. The wire, the
//! verification and the store live in `hub-core` and `hub-store`; this module
//! resolves the host-verified author and causal set into the per-instance keyed
//! addresses an app sees.

use hub_core::{
    ids::AccountId,
    webxdc::{
        WEBXDC_MAX_SUMMARY_BYTES, WEBXDC_MAX_UPDATE_BYTES, WEBXDC_UPDATE_CONTENT_TYPE,
        WebxdcInstanceId, WebxdcSeen,
    },
};
use hub_crypto::{DeviceKeyBundle, WebxdcAddressKey, WebxdcStorageKey};
use hub_net::FilesystemBlobStore;
use hub_store::{WebxdcAuthorOutcome, WebxdcInstance, WebxdcUpdate};

use crate::HubApp;

/// One notice an open app view follows: an update of `instance` reached the
/// store. Duplicates are coalesced by the reader.
pub const WEBXDC_UPDATE_NOTICES: usize = 256;

/// See [`WEBXDC_UPDATE_NOTICES`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebxdcUpdateNotice {
    pub account: AccountId,
    pub instance: WebxdcInstanceId,
}

/// The author or causal predecessor of one update, as the app sees it: the
/// instance's keyed digests, never raw ids.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebxdcSender {
    pub addr: String,
    pub device: String,
}

/// One host-verified causal predecessor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebxdcSeenUpdate {
    pub addr: String,
    pub device: String,
    pub sequence: u64,
}

/// One update with the metadata the app cannot forge: the author and order are
/// the verified packet's, and `seen` holds only entries this device itself
/// holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebxdcDeliveredUpdate {
    pub serial: u64,
    pub max_serial: u64,
    pub payload: Vec<u8>,
    pub summary: String,
    pub sender: WebxdcSender,
    pub sequence: u64,
    pub seen: Vec<WebxdcSeenUpdate>,
    /// The instance's first update, the carried state it started from (compaction):
    /// `update.yappers.carry === true`.
    pub carry: bool,
}

/// One update ready to send to the instance's peer.
pub struct WebxdcUpdateDraft {
    pub peer: AccountId,
    pub content_type: String,
    pub payload: Vec<u8>,
    pub update: WebxdcUpdate,
}

#[derive(Debug, thiserror::Error)]
pub enum WebxdcError {
    #[error(transparent)]
    Store(#[from] hub_store::WebxdcStateError),
    #[error(transparent)]
    Archive(#[from] hub_store::MessageArchiveStoreError),
    #[error("mini app instance is unknown to this device")]
    UnknownInstance,
    #[error("mini app update is not JSON text or exceeds its bound")]
    InvalidUpdate,
    #[error("mini app update sequence conflicts with a held update")]
    UpdateConflict,
    #[error("the mini app bundle is not available on this device")]
    BundleUnavailable,
    #[error(transparent)]
    Attachment(#[from] crate::DirectMessageAttachmentError),
    #[error("the mini app's message is not in this conversation")]
    InstanceMessageMissing,
    /// HUNT-apps-2: this device is past its pace in the app (the sliding window of
    /// [`hub_core::webxdc_records::APP_UPDATE_PACE`]), which every friend's device judges the
    /// same way: nothing was stored or sent, and a write from `retry_at_ms` on goes through.
    #[error("the mini app sends updates faster than its friends accept them")]
    TooFast { retry_at_ms: u64 },
    /// This device holds its whole share of the instance
    /// ([`hub_core::webxdc::WEBXDC_UPDATE_BYTES_PER_AUTHOR_DEVICE`]): nothing was stored or
    /// sent. Other members' devices write on their own shares.
    #[error("the Yapp's stored updates are full")]
    Full,
}

pub struct WebxdcUseCases<'app> {
    app: &'app HubApp,
}

impl<'app> WebxdcUseCases<'app> {
    pub(crate) const fn new(app: &'app HubApp) -> Self {
        Self { app }
    }

    /// Every mini app instance this device holds for `account`.
    pub fn instances(&self, account: AccountId) -> Result<Vec<WebxdcInstance>, WebxdcError> {
        Ok(self.app.store().webxdc_state().instances(account)?)
    }

    /// One instance of `account`.
    pub fn instance(
        &self,
        account: AccountId,
        instance: &WebxdcInstanceId,
    ) -> Result<Option<WebxdcInstance>, WebxdcError> {
        Ok(self
            .app
            .store()
            .webxdc_state()
            .instance(account, instance)?)
    }

    /// ADR 0069: whether this exact device sent `instance` and so hosts it.
    pub fn is_hosted(
        &self,
        account: AccountId,
        instance: &WebxdcInstanceId,
    ) -> Result<bool, WebxdcError> {
        Ok(self
            .app
            .store()
            .webxdc_state()
            .is_hosted(account, instance)?)
    }

    /// ADR 0069: whether `record`'s deployer (the account that sent it into the chat) declares
    /// itself automated, a bot (docs/design/bot-accounts.md), by the signed profile this device
    /// holds: the local account's own profile, a DM peer's accepted contact card, or the
    /// deployer's member card in the record's Space. Anything this device does not hold reads
    /// false. Nothing the page says is consulted.
    pub fn deployer_automated(&self, record: &WebxdcInstance) -> bool {
        let deployer = record.created_by;
        let local = record.account;
        match record.place {
            hub_store::WebxdcPlace::Dm { peer, .. } => {
                if deployer == local {
                    crate::scoped_room::local_automated(self.app, local)
                } else if deployer == peer {
                    self.app
                        .store()
                        .profile_cache()
                        .get(local, peer)
                        .ok()
                        .flatten()
                        .is_some_and(|snapshot| {
                            snapshot.card().unsigned.ext.automated == Some(true)
                        })
                } else {
                    false
                }
            }
            hub_store::WebxdcPlace::Channel { room_id, .. }
            | hub_store::WebxdcPlace::AppRoom { room_id, .. } => {
                crate::scoped_room::member_automated(self.app, room_id, deployer, local)
            }
        }
    }

    /// The instance with `hex` as the host's opaque handle.
    pub fn instance_by_hex(
        &self,
        account: AccountId,
        hex: &str,
    ) -> Result<Option<WebxdcInstance>, WebxdcError> {
        let Some(instance) = decode_instance_hex(hex) else {
            return Ok(None);
        };
        self.instance(account, &instance)
    }

    /// The updates after local `after_serial`, oldest first, with verified
    /// author and order metadata.
    pub fn updates(
        &self,
        key: &WebxdcStorageKey,
        record: &WebxdcInstance,
        after_serial: u64,
        limit: usize,
    ) -> Result<Vec<WebxdcDeliveredUpdate>, WebxdcError> {
        let updates = self.app.store().webxdc_state().updates(
            key,
            record.account,
            &record.instance,
            after_serial,
            limit,
        )?;
        let address_key = WebxdcAddressKey::for_instance_salt(&record.salt);
        let max_serial = record.next_serial.saturating_sub(1);
        Ok(updates
            .into_iter()
            .map(|update| delivered_update(&address_key, max_serial, update))
            .collect())
    }

    /// The summary line of `record`'s newest update, for the host's card: `None` when there is
    /// none, it set none, or its author is blocked here. A block hides only this notice; the
    /// app's state and realtime are never filtered, and the app is never told who is blocked
    /// (`scoped_room::blocks`). One row read.
    pub fn latest_summary(
        &self,
        key: &WebxdcStorageKey,
        record: &WebxdcInstance,
    ) -> Result<Option<String>, WebxdcError> {
        let Some(last) = record
            .next_serial
            .checked_sub(1)
            .filter(|serial| *serial > 0)
        else {
            return Ok(None);
        };
        let newest = self.app.store().webxdc_state().updates(
            key,
            record.account,
            &record.instance,
            last - 1,
            1,
        )?;
        Ok(newest
            .into_iter()
            .next()
            .filter(|update| {
                !crate::scoped_room::blocks::is_blocked(self.app, update.author_account)
            })
            .map(|update| update.summary)
            .filter(|summary| !summary.is_empty()))
    }

    /// Remember the newest local serial an open view has received.
    pub fn mark_seen(
        &self,
        account: AccountId,
        instance: &WebxdcInstanceId,
        serial: u64,
    ) -> Result<(), WebxdcError> {
        Ok(self
            .app
            .store()
            .webxdc_state()
            .mark_seen(account, instance, serial)?)
    }

    /// Author one state update: allocate the author sequence, store the update, its DM history
    /// row and the friend packet it owes ([`crate::enqueue_owed_app_update`]), and return that
    /// packet's draft. The payload
    /// must be JSON text; `summary` is the standard clipped description. A
    /// `checkpoint` releases every earlier update of this device in the instance
    /// and is never refused for its share
    /// ([`hub_core::webxdc::WEBXDC_UPDATE_EXT_CHECKPOINT`]).
    #[allow(clippy::too_many_arguments)]
    pub fn author_update(
        &self,
        account: AccountId,
        instance: &WebxdcInstanceId,
        author_device: hub_core::ids::DeviceId,
        key: &WebxdcStorageKey,
        payload: &str,
        summary: &str,
        checkpoint: bool,
    ) -> Result<WebxdcUpdateDraft, WebxdcError> {
        self.author(
            account,
            instance,
            author_device,
            key,
            payload,
            summary,
            checkpoint,
            None,
        )
    }

    /// [`Self::author_update`] for `waiting`, an update the page was told is accepted: the same
    /// write removes it from the waiting ones.
    pub fn author_accepted_update(
        &self,
        account: AccountId,
        instance: &WebxdcInstanceId,
        author_device: hub_core::ids::DeviceId,
        key: &WebxdcStorageKey,
        waiting: &hub_store::WebxdcWaitingUpdate,
    ) -> Result<WebxdcUpdateDraft, WebxdcError> {
        self.author(
            account,
            instance,
            author_device,
            key,
            &waiting.update.payload,
            &waiting.update.summary,
            waiting.update.checkpoint,
            Some(waiting.seq),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn author(
        &self,
        account: AccountId,
        instance: &WebxdcInstanceId,
        author_device: hub_core::ids::DeviceId,
        key: &WebxdcStorageKey,
        payload: &str,
        summary: &str,
        checkpoint: bool,
        accepted: Option<u64>,
    ) -> Result<WebxdcUpdateDraft, WebxdcError> {
        let payload_bytes = payload.as_bytes();
        if payload_bytes.len() > WEBXDC_MAX_UPDATE_BYTES
            || summary.len() > WEBXDC_MAX_SUMMARY_BYTES
            || serde_json::from_str::<serde_json::Value>(payload).is_err()
            || summary.chars().any(char::is_control)
        {
            return Err(WebxdcError::InvalidUpdate);
        }
        let record = self
            .instance(account, instance)?
            .ok_or(WebxdcError::UnknownInstance)?;
        // A channel instance's updates are lane objects (`ScopedRoomUseCases::send_channel_app_update`).
        let peer = record.dm_peer().ok_or(WebxdcError::UnknownInstance)?;
        let mut seen = self.app.store().webxdc_state().cursors(account, instance)?;
        seen.sort_by_key(|entry| (entry.account, entry.device));
        seen.truncate(hub_core::webxdc::WEBXDC_MAX_SEEN);
        match self.app.store().message_archive().author_app_update(
            account,
            peer,
            instance,
            author_device,
            key,
            payload_bytes.to_vec(),
            summary.to_owned(),
            seen,
            checkpoint,
            hub_core::time::unix_now_ms().map_err(|_| WebxdcError::InvalidUpdate)?,
            accepted,
        )? {
            WebxdcAuthorOutcome::Authored { update, body } => {
                self.notify(account, instance);
                // The author's own devices follow the DM history log and its
                // mailbox carrier: wake both for the new row.
                self.app.notify_dm_history_changed(account);
                self.app.signal_mailbox_work(account);
                Ok(WebxdcUpdateDraft {
                    peer,
                    content_type: WEBXDC_UPDATE_CONTENT_TYPE.to_owned(),
                    payload: body,
                    update,
                })
            }
            WebxdcAuthorOutcome::UnknownInstance => Err(WebxdcError::UnknownInstance),
            WebxdcAuthorOutcome::Duplicate | WebxdcAuthorOutcome::Conflict => {
                Err(WebxdcError::UpdateConflict)
            }
            WebxdcAuthorOutcome::InvalidUpdate => Err(WebxdcError::InvalidUpdate),
            WebxdcAuthorOutcome::TooFast { retry_at_ms } => {
                Err(WebxdcError::TooFast { retry_at_ms })
            }
            WebxdcAuthorOutcome::Full => Err(WebxdcError::Full),
        }
    }

    /// The bundle's decrypted bytes, in memory, for a DM instance (a channel
    /// instance's is `ScopedRoomUseCases::channel_app_bundle`'s). The bundle is the instance
    /// message's `.xdc` attachment, verified against its content hash before it
    /// is returned; a device that has not downloaded it is
    /// [`WebxdcError::BundleUnavailable`] and the runner asks for a download.
    pub async fn bundle_bytes(
        &self,
        device: &DeviceKeyBundle,
        blobs: &FilesystemBlobStore,
        account: AccountId,
        instance: &WebxdcInstanceId,
    ) -> Result<Vec<u8>, WebxdcError> {
        let record = self
            .instance(account, instance)?
            .ok_or(WebxdcError::UnknownInstance)?;
        let (Some(peer), Some(delivery)) = (record.dm_peer(), record.dm_delivery()) else {
            return Err(WebxdcError::UnknownInstance);
        };
        let archived = self
            .app
            .store()
            .message_archive()
            .message(account, delivery)?
            .filter(|message| message.peer_account_id() == peer)
            .ok_or(WebxdcError::InstanceMessageMissing)?;
        if archived.direction() != hub_crypto::LocalMessageDirection::Outgoing
            && archived.direction() != hub_crypto::LocalMessageDirection::Incoming
        {
            return Err(WebxdcError::InstanceMessageMissing);
        }
        let bytes = crate::dm_attachments::read_direct_message_attachment_bytes(
            self.app,
            device,
            blobs,
            account,
            peer,
            delivery,
            record.bundle.content_id,
            crate::webxdc::MAX_BUNDLE_BYTES,
        )
        .await
        .map_err(|error| match error {
            crate::DirectMessageAttachmentError::NotDownloaded => WebxdcError::BundleUnavailable,
            other => WebxdcError::Attachment(other),
        })?;
        Ok(bytes)
    }

    /// Compaction (contract 4.2): fetches and applies a DM instance's carried state, a second
    /// attachment of its message, checked against its size and BLAKE3, as the instance's first
    /// update. Returns whether the instance is ready: it has no carry, or its carry is applied.
    /// Until then the instance delivers nothing ([`WebxdcError::BundleUnavailable`] while the
    /// blob is not downloaded).
    pub async fn load_dm_carry(
        &self,
        device: &DeviceKeyBundle,
        blobs: &FilesystemBlobStore,
        account: AccountId,
        instance: &WebxdcInstanceId,
        now_ms: u64,
    ) -> Result<bool, WebxdcError> {
        let record = self
            .instance(account, instance)?
            .ok_or(WebxdcError::UnknownInstance)?;
        let Some(carry) = record.mode.carry.filter(|carry| !carry.applied) else {
            return Ok(true);
        };
        let hub_store::WebxdcCarrySource::Attachment { content_id } = carry.source else {
            return Err(WebxdcError::UnknownInstance);
        };
        let (Some(peer), Some(delivery)) = (record.dm_peer(), record.dm_delivery()) else {
            return Err(WebxdcError::UnknownInstance);
        };
        let bytes = crate::dm_attachments::read_direct_message_attachment_bytes(
            self.app,
            device,
            blobs,
            account,
            peer,
            delivery,
            content_id,
            hub_core::webxdc_records::APP_CARRY_MAX_BYTES,
        )
        .await
        .map_err(|error| match error {
            crate::DirectMessageAttachmentError::NotDownloaded => WebxdcError::BundleUnavailable,
            other => WebxdcError::Attachment(other),
        })?;
        if bytes.len() as u64 != carry.size || *blake3::hash(&bytes).as_bytes() != carry.hash {
            return Err(WebxdcError::BundleUnavailable);
        }
        let key = hub_crypto::WebxdcStorageKey::for_device(device);
        if self
            .app
            .store()
            .webxdc_state()
            .apply_carry(&key, account, instance, bytes, now_ms)?
        {
            self.notify(account, instance);
        }
        Ok(true)
    }

    /// Tell every open view of `instance` that its store moved.
    pub(crate) fn notify(&self, account: AccountId, instance: &WebxdcInstanceId) {
        let _ = self.app.webxdc_updates.send(WebxdcUpdateNotice {
            account,
            instance: *instance,
        });
    }
}

/// The largest bundle the host reads into memory: the reader's compressed cap.
pub const MAX_BUNDLE_BYTES: u64 = 10 * 1024 * 1024;

fn delivered_update(
    address_key: &WebxdcAddressKey,
    max_serial: u64,
    update: WebxdcUpdate,
) -> WebxdcDeliveredUpdate {
    WebxdcDeliveredUpdate {
        carry: update.carry,
        serial: update.local_serial,
        max_serial,
        payload: update.payload,
        summary: update.summary,
        sender: WebxdcSender {
            addr: address_key.account_addr(update.author_account),
            device: address_key.device_addr(update.author_device),
        },
        sequence: update.author_serial,
        seen: update
            .seen
            .iter()
            .map(|entry| seen_update(address_key, entry))
            .collect(),
    }
}

fn seen_update(address_key: &WebxdcAddressKey, entry: &WebxdcSeen) -> WebxdcSeenUpdate {
    WebxdcSeenUpdate {
        addr: address_key.account_addr(entry.account),
        device: address_key.device_addr(entry.device),
        sequence: entry.serial,
    }
}

/// The instance id a lowercase hex handle names, if any.
pub fn decode_instance_hex(hex: &str) -> Option<WebxdcInstanceId> {
    if hex.len() != hub_core::webxdc::WEBXDC_INSTANCE_ID_BYTES * 2 {
        return None;
    }
    let bytes = data_encoding::HEXLOWER.decode(hex.as_bytes()).ok()?;
    <WebxdcInstanceId>::try_from(bytes).ok()
}

/// The host's opaque handle for an instance id: lowercase hex.
#[must_use]
pub fn encode_instance_hex(instance: &WebxdcInstanceId) -> String {
    data_encoding::HEXLOWER.encode(instance)
}

impl HubApp {
    /// Note 33, S3: follow accepted mini app updates.
    #[must_use]
    pub fn subscribe_webxdc_updates(&self) -> tokio::sync::broadcast::Receiver<WebxdcUpdateNotice> {
        self.webxdc_updates.subscribe()
    }

    pub fn webxdc(&self) -> WebxdcUseCases<'_> {
        WebxdcUseCases::new(self)
    }

    /// Note 33, S3: an accepted or applied update moved an instance's store.
    pub(crate) fn publish_webxdc_update(&self, account: AccountId, instance: &WebxdcInstanceId) {
        let _ = self.webxdc_updates.send(WebxdcUpdateNotice {
            account,
            instance: *instance,
        });
    }
}
