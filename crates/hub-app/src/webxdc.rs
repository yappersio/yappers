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
    /// Webxdc S6 ledger mode: the update's signed time. With the sender and
    /// sequence it gives every member the same strict total order (time,
    /// then sender address, then device address, then sequence). `None`
    /// outside ledger mode.
    pub ledger_time_ms: Option<u64>,
}

/// What opening an instance hands the runner: the instance record and every
/// stored update. The page replays from the serial the app passes to
/// `setUpdateListener` (standard webxdc, default 0); `last_seen_serial` is only
/// the card's unread mark and never decides what an open delivers.
pub struct WebxdcOpenSnapshot {
    pub instance: WebxdcInstance,
    pub updates: Vec<WebxdcDeliveredUpdate>,
    pub max_serial: u64,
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
        let ledger = record.is_ledger();
        Ok(updates
            .into_iter()
            .map(|update| delivered_update(&address_key, max_serial, ledger, update))
            .collect())
    }

    /// The snapshot an open view starts from: the record, every stored update
    /// from serial 0, and the instance's newest local serial (review H3).
    pub fn open_snapshot(
        &self,
        key: &WebxdcStorageKey,
        account: AccountId,
        instance: &WebxdcInstanceId,
        limit: usize,
    ) -> Result<WebxdcOpenSnapshot, WebxdcError> {
        let record = self
            .instance(account, instance)?
            .ok_or(WebxdcError::UnknownInstance)?;
        // `limit` bounds one read, not the snapshot: an app opened after a long
        // absence must receive every stored update, not only the first page. The
        // owner's own updates are not bounded (review M3), so the pages run to the end.
        let mut updates = Vec::new();
        let mut after = 0;
        loop {
            let page = self.updates(key, &record, after, limit)?;
            let Some(last) = page.last().map(|update| update.serial) else {
                break;
            };
            let short = page.len() < limit;
            updates.extend(page);
            after = last;
            if short {
                break;
            }
        }
        Ok(WebxdcOpenSnapshot {
            max_serial: record.next_serial.saturating_sub(1),
            instance: record,
            updates,
        })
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

    /// Author one state update: allocate the author sequence, store the update
    /// and its DM history row, and return the friend-packet draft. The payload
    /// must be JSON text; `summary` is the standard clipped description.
    pub fn author_update(
        &self,
        account: AccountId,
        instance: &WebxdcInstanceId,
        author_device: hub_core::ids::DeviceId,
        key: &WebxdcStorageKey,
        payload: &str,
        summary: &str,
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
            hub_core::time::unix_now_ms().map_err(|_| WebxdcError::InvalidUpdate)?,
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

    /// Tell every open view of `instance` that its store moved.
    pub(crate) fn notify(&self, account: AccountId, instance: &WebxdcInstanceId) {
        let _ = self.app.webxdc_updates.send(WebxdcUpdateNotice {
            account,
            instance: *instance,
        });
    }
}

/// The largest bundle the host reads into memory: the reader's compressed cap.
pub(crate) const MAX_BUNDLE_BYTES: u64 = 10 * 1024 * 1024;

fn delivered_update(
    address_key: &WebxdcAddressKey,
    max_serial: u64,
    ledger: bool,
    update: WebxdcUpdate,
) -> WebxdcDeliveredUpdate {
    WebxdcDeliveredUpdate {
        // A lane update's row keeps its signed time as its arrival time.
        ledger_time_ms: ledger.then_some(update.received_at_ms),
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
