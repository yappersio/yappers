//! Webxdc S5: mini apps in group chats and Space text channels (note 33,
//! section 2: lane state).
//!
//! # Instance
//!
//! A channel message whose payload names an app ([`ChannelMessagePayload::app`])
//! starts an instance; one of its attachments is the bundle. Nothing about it
//! is stored at join: the instance row is written the first time this device
//! resolves the message for its card or opens it ([`ScopedRoomUseCases::channel_app_instance`]),
//! so a channel whose app nobody opens costs nothing beyond its messages.
//!
//! # Updates
//!
//! A state update is one `APP_UPDATE` channel object in its author's writer
//! lane, encrypted under the channel's epoch key, its publication naming the
//! instance message's create ([`ScopedRoomUseCases::send_channel_app_update`]).
//! The channel judges it as a message (`send_message` and write access at its
//! lane position): a kicked or banned member's later updates have no effect,
//! and the existing sync -- gossip push, pulls, history backfill for a late
//! joiner -- carries it like any message. The content index keeps one posting
//! per update under the instance's create (`index::store_app_update`), and
//! nothing else per update.
//!
//! [`ScopedRoomUseCases::sync_channel_app`] materializes an instance's updates
//! into the local mini app store from the instance's queue
//! (`index::queued_app_updates`): what this device stored, or saw gain effect,
//! since the last pass, oldest signed first, a page of `index::APP_QUEUE_PAGE` at
//! a time, so a pass costs the new updates. Only updates with effect apply, a
//! blocked author's too: the app's state is one for every member, and a block only
//! hides the card's summary line (`super::blocks`). One past its author device's
//! share of the instance (YI-2, `WEBXDC_UPDATE_BYTES_PER_AUTHOR_DEVICE`; other authors
//! are judged on their own shares) leaves the queue counted as `full` (final until a
//! purge of its author frees the share and queues the log again); one signed within one
//! of its author's Space member purges leaves it refused (`Purged`); one a newer build
//! wrote stays queued (`needs_newer_app`); every other judged one leaves the queue. An
//! update past its author's pace (contract 4.5) is never queued. A carried state is
//! delivered before anything else (`app_carry`).
//! A deleted instance message ends the instance. The author and device are the lane's signed ones, the sequence
//! the author's; the store's per-author ledger bounds each remote author and
//! exempts the local account, as in a DM. No work happens per member.

use hub_core::{
    bounded::BoundedBytes,
    channel_message_payload::ChannelMessagePayload,
    channel_object::ChannelObjectIdentity,
    channel_publication::{
        ChannelObjectPublication, ChannelPublicationKind, decode_scoped_channel_publication,
    },
    codec::encode_canonical_body,
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
    room_operation::RoomOperationKind,
    room_scoped_operation::{
        RoomScopedOperationIdBody, RoomScopedOperationUnsigned, derive_room_scoped_operation_id,
    },
    webxdc::{
        DirectMessageAppUpdate, WEBXDC_MAX_SEEN, WEBXDC_MAX_SUMMARY_BYTES, WEBXDC_MAX_UPDATE_BYTES,
        WebxdcAppMeta,
    },
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, EntropySource, OsEntropy, WebxdcStorageKey};
use hub_net::FilesystemBlobStore;
use hub_store::{
    RoomScopedAdmissionObject, WebxdcBundleRef, WebxdcInstance, WebxdcLaneUpdate, WebxdcPlace,
    WebxdcUpdateOutcome,
};
use std::{collections::BTreeMap, sync::PoisonError};

use super::projection::MessageBodyRead;
use super::{
    LaneChainId, PermissionTarget, ScopedRoomError, ScopedRoomUseCases, authoring, governance,
    index, require_text_channel,
};
use crate::StateInvalidationScope;

/// What one [`ScopedRoomUseCases::sync_channel_app`] pass did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChannelAppSync {
    /// Queued updates it read: what arrived or gained effect since the last
    /// pass, and what still waits (one whose object is not here yet).
    pub read: usize,
    /// Updates newly stored for the app.
    pub applied: usize,
    /// Updates judged and refused by the store (bound, conflict, not JSON).
    pub refused: usize,
    /// An author device holds its whole share of the instance (YI-2): its updates past it left
    /// the queue, final for this instance. Other authors' updates still apply.
    pub full: bool,
    /// The instance starts from a carried state that is not here yet; nothing is delivered.
    pub waiting_for_state: bool,
    /// An update (or the instance's mode) needs a newer Yappers; it stays queued.
    pub needs_newer_app: bool,
}

impl ScopedRoomUseCases {
    /// The mini app instance the message `create_operation_id` in `channel_id`
    /// starts, as this device holds it: written on first use from the
    /// message's own payload. `None` when the message starts no app, is not
    /// shown here (deleted, without effect, not opened yet) or the app was
    /// removed from this chat. A deleted message's instance goes with it.
    pub fn channel_app_instance(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        create_operation_id: RoomOperationId,
    ) -> Result<Option<WebxdcInstance>, ScopedRoomError> {
        let account = self.local_account_authority(room_id)?.account_id();
        let Some(message) = self.resolve_message(room_id, channel_id, create_operation_id)? else {
            return Ok(None);
        };
        let MessageBodyRead::Opened(body) =
            self.open_message_body(device, room_id, channel_id, &message.create)?
        else {
            return Ok(None);
        };
        let Some(app) = body.payload.app() else {
            return Ok(None);
        };
        let webxdc = self.app.store().webxdc_state();
        if message.deleted {
            // HUNT-apps-8: the app ends with its message, and so does its update queue.
            webxdc.forget_instance(account, &app.instance)?;
            index::drop_app_update_queue(self.app.store(), room_id, create_operation_id)?;
            return Ok(None);
        }
        if let Some(record) = webxdc.instance(account, &app.instance)? {
            return Ok(match record.place {
                WebxdcPlace::Channel {
                    create_operation_id: held,
                    ..
                } if held == create_operation_id => Some(record),
                // Another message reusing an instance id never takes it over.
                _ => None,
            });
        }
        let created = &message.create.unsigned.id_body;
        let Some(record) = channel_instance_record(
            account,
            room_id,
            channel_id,
            create_operation_id,
            (created.author_account_id, created.author_device_id),
            &body.payload,
            app,
            created.created_at_ms,
        ) else {
            return Ok(None);
        };
        let key = WebxdcStorageKey::for_device(device);
        if !webxdc.insert_instance(&key, &record)? {
            // Removed from this chat (a tombstone), or written meanwhile.
            return Ok(webxdc
                .instance(account, &app.instance)?
                .filter(|held| held.place == record.place));
        }
        // Review 5.8: a fresh row (a first resolve, or one rebuilt after a quarantine) gets
        // every update this device stores for it back; dedupe keeps it idempotent.
        index::requeue_app_updates(self.app.store(), room_id, create_operation_id)?;
        Ok(Some(record))
    }

    /// Materializes every update of `record`, a channel instance, that this
    /// device stores with effect and has not judged yet (see the module doc).
    /// Oldest signed first; one posting read per stored update, one decrypt
    /// per new one.
    pub fn sync_channel_app(
        &self,
        device: &DeviceKeyBundle,
        record: &WebxdcInstance,
    ) -> Result<ChannelAppSync, ScopedRoomError> {
        let (room_id, channel_id, create_operation_id) =
            lane_of(record).ok_or(ScopedRoomError::AppInstanceNotFound)?;
        if !self.lane_app_live(record)? {
            self.forget_lane_app(record)?;
            return Err(ScopedRoomError::AppInstanceNotFound);
        }
        let store = self.app.store();
        let webxdc = store.webxdc_state();
        let key = WebxdcStorageKey::for_device(device);
        let mut sync = ChannelAppSync::default();
        // The row as held now: the caller's copy may predate its carry or its flags.
        let held = webxdc
            .instance(record.account, &record.instance)?
            .ok_or(ScopedRoomError::AppInstanceNotFound)?;
        sync.needs_newer_app = held.mode.needs_newer_app;
        // Compaction: nothing is delivered before the carried state.
        if held.mode.waiting_for_state() {
            sync.waiting_for_state = true;
            return Ok(sync);
        }
        self.apply_app_purges(&key, room_id, create_operation_id, record)?;
        let mut unknown = false;
        let mut after = None;
        loop {
            // Review 5.7: one page at a time, one store write and one notice per page.
            let queued = index::queued_app_updates(
                store,
                create_operation_id,
                after,
                index::APP_QUEUE_PAGE,
            )?;
            let Some(last) = queued.last().copied() else {
                break;
            };
            after = Some(last);
            let full_page = queued.len() == index::APP_QUEUE_PAGE;
            sync.read += queued.len();
            let mut done = Vec::with_capacity(queued.len());
            let mut opened = Vec::with_capacity(queued.len());
            let mut opened_keys = Vec::with_capacity(queued.len());
            for (signed_at_ms, operation_id) in queued {
                let operation = match index::indexed_app_update(store, channel_id, operation_id)? {
                    index::AppUpdateRead::Shown(operation) => operation,
                    index::AppUpdateRead::Gone => {
                        app_verdict(create_operation_id, operation_id, "gone");
                        done.push((signed_at_ms, operation_id));
                        continue;
                    }
                    index::AppUpdateRead::Later => {
                        app_verdict(create_operation_id, operation_id, "later_index");
                        continue;
                    }
                };
                let body = &operation.unsigned.id_body;
                let update = match self.open_app_update(device, room_id, channel_id, &operation)? {
                    LaneUpdate::Opened(update) => update,
                    LaneUpdate::Later => continue,
                    // Y7 (review 5.10): a newer build's update stays queued for the build
                    // that reads it, and is never counted as refused.
                    LaneUpdate::Unknown => {
                        app_verdict(create_operation_id, operation_id, "unknown_newer_build");
                        unknown = true;
                        continue;
                    }
                    LaneUpdate::Malformed => {
                        app_verdict(create_operation_id, operation_id, "malformed");
                        done.push((signed_at_ms, operation_id));
                        sync.refused += 1;
                        continue;
                    }
                };
                opened.push(WebxdcLaneUpdate {
                    author_account: body.author_account_id,
                    author_device: body.author_device_id,
                    update,
                    signed_at_ms,
                });
                opened_keys.push((signed_at_ms, operation_id));
            }
            // Cost item (hunt 2026-11-21): every update of a page in one store write.
            let outcomes =
                webxdc.apply_lane_updates(&key, record.account, &record.instance, &opened)?;
            let mut applied = 0;
            for (outcome, queued) in outcomes.into_iter().zip(opened_keys) {
                tracing::debug!(
                    target: super::diag::APPS,
                    instance = %crate::latency_trace::Short(create_operation_id.as_bytes()),
                    op = %crate::latency_trace::Short(queued.1.as_bytes()),
                    ?outcome,
                    "app queue: store outcome"
                );
                match outcome {
                    WebxdcUpdateOutcome::Inserted { .. } => {
                        applied += 1;
                        done.push(queued);
                    }
                    // A newer checkpoint of its author device released it, as every device
                    // does: final, and not a refusal.
                    WebxdcUpdateOutcome::Duplicate | WebxdcUpdateOutcome::Released => {
                        done.push(queued);
                    }
                    // Past its author device's share: final for this instance until a purge
                    // of its author frees the share and queues the log again, so the update
                    // leaves the queue, counted as full rather than refused. A compaction
                    // starts a new instance with its own shares.
                    WebxdcUpdateOutcome::Full => {
                        sync.full = true;
                        done.push(queued);
                    }
                    _ => {
                        sync.refused += 1;
                        done.push(queued);
                    }
                }
            }
            index::dequeue_app_updates(store, room_id, create_operation_id, &done)?;
            if applied > 0 {
                sync.applied += applied;
                self.app
                    .publish_webxdc_update(record.account, &record.instance);
            }
            if !full_page {
                break;
            }
        }
        if unknown && !held.mode.needs_newer_app {
            webxdc.mark_needs_newer_app(record.account, &record.instance)?;
        }
        sync.needs_newer_app |= unknown;
        Ok(sync)
    }

    /// YI-2 moderation: brings `record`'s purge markers to the Space's effective member purges,
    /// one marker per purge (keyed by its operation id), its window from the purge's `since_ms`
    /// to its signed time, so two purges of one author far apart never cover what lies between
    /// them. A new purge removes its author's updates signed within its window, once
    /// (`WebxdcStateRepository::follow_author_purges`), and refuses them from then on; the marker of a
    /// purge no longer effective (the owner voided it) is lifted. Either way the instance's log
    /// is queued again: after a void what the purge covered applies anew, and after a new purge
    /// the updates the author's share refused before are judged on the share the purge freed,
    /// as on a device that held the purge first. Skipped with one point read while the markers
    /// follow the Space's purges as they are (a fingerprint of them); otherwise one range read
    /// of the instance's markers. Nothing per member.
    fn apply_app_purges(
        &self,
        key: &WebxdcStorageKey,
        room_id: RoomId,
        create_operation_id: RoomOperationId,
        record: &WebxdcInstance,
    ) -> Result<(), ScopedRoomError> {
        let state = governance::state(&self.app, room_id)?;
        let mut wanted = BTreeMap::new();
        let mut fingerprint = blake3::Hasher::new();
        for (author, purges) in state.moderation().purges() {
            for purge in purges {
                wanted.insert(
                    (author, purge.operation_id),
                    (purge.since_ms, purge.created_at_ms),
                );
                fingerprint.update(author.as_bytes());
                fingerprint.update(purge.operation_id.as_bytes());
                fingerprint.update(&purge.since_ms.to_be_bytes());
                fingerprint.update(&purge.created_at_ms.to_be_bytes());
            }
        }
        let fingerprint = *fingerprint.finalize().as_bytes();
        let webxdc = self.app.store().webxdc_state();
        if webxdc.author_purges_follow(record.account, &record.instance, &fingerprint)? {
            return Ok(());
        }
        let mut lifted = Vec::new();
        for (author, purge, _, _) in webxdc.author_purges(record.account, &record.instance)? {
            if wanted.remove(&(author, purge)).is_none() {
                lifted.push((author, purge));
            }
        }
        let added: Vec<_> = wanted
            .into_iter()
            .map(|((author, purge), (since, cutoff))| (author, purge, since, cutoff))
            .collect();
        // Review: markers and the fingerprint they follow change in one write, and only an
        // instance a purge touched is queued again.
        let requeue = webxdc.follow_author_purges(
            key,
            record.account,
            &record.instance,
            &lifted,
            &added,
            fingerprint,
        )?;
        if !added.is_empty() {
            self.app
                .publish_webxdc_update(record.account, &record.instance);
        }
        if requeue {
            index::requeue_app_updates(self.app.store(), room_id, create_operation_id)?;
            webxdc.author_purges_requeued(record.account, &record.instance, fingerprint)?;
        }
        Ok(())
    }

    /// Yapps rescan (review 5.8): queues every update this device stores for `record` again
    /// and runs a pass, so an instance whose row was rebuilt judges its whole log anew. The
    /// store's dedupe makes it idempotent.
    #[cfg(test)]
    pub fn rebuild_channel_app(
        &self,
        device: &DeviceKeyBundle,
        record: &WebxdcInstance,
    ) -> Result<ChannelAppSync, ScopedRoomError> {
        let (room_id, _, create_operation_id) =
            lane_of(record).ok_or(ScopedRoomError::AppInstanceNotFound)?;
        index::requeue_app_updates(self.app.store(), room_id, create_operation_id)?;
        self.sync_channel_app(device, record)
    }

    /// Authors one state update of `record`, a channel instance: the next
    /// author sequence, the update body under the channel's current epoch key
    /// as an `APP_UPDATE` object in this device's writer lane, naming the
    /// instance message's create, and commits it; then materializes it. The
    /// payload must be JSON text. Refused before anything is signed like a
    /// message: no channel access, read-only access, no `send_message`; past the
    /// author's pace ([`ScopedRoomError::AppUpdatePaced`]); while the instance waits for its
    /// carried state; into an instance this build does not run; past this device's share of
    /// the instance ([`ScopedRoomError::AppStorageFull`]). The update names this device's
    /// newest checkpoint ([`Self::send_channel_app_checkpoint`]).
    pub fn send_channel_app_update(
        &self,
        device: &DeviceKeyBundle,
        record: &WebxdcInstance,
        payload: &str,
        summary: &str,
        now_ms: u64,
    ) -> Result<u64, ScopedRoomError> {
        self.author_channel_app_update(device, record, payload, summary, now_ms, false, None)
    }

    /// As [`Self::send_channel_app_update`], for a checkpoint
    /// ([`hub_core::webxdc::WEBXDC_UPDATE_EXT_CHECKPOINT`]): the payload, with this device's
    /// later updates, is the whole state the app needs from this device, so every earlier
    /// update of the device is released and its share is free again. Never refused for the
    /// share.
    pub fn send_channel_app_checkpoint(
        &self,
        device: &DeviceKeyBundle,
        record: &WebxdcInstance,
        payload: &str,
        summary: &str,
        now_ms: u64,
    ) -> Result<u64, ScopedRoomError> {
        self.author_channel_app_update(device, record, payload, summary, now_ms, true, None)
    }

    /// Authors `waiting`, an update the page of `record` was told is accepted, and removes it
    /// from the waiting ones. An earlier try that published it before a crash or an error is
    /// found by the lane sequence it noted, and nothing is signed again.
    pub fn send_accepted_channel_app_update(
        &self,
        device: &DeviceKeyBundle,
        record: &WebxdcInstance,
        waiting: &hub_store::WebxdcWaitingUpdate,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        let webxdc = self.app.store().webxdc_state();
        if let Some(sequence) = waiting.lane_sequence {
            self.sync_channel_app(device, record)?;
            if webxdc.own_lane_update_landed(
                record.account,
                &record.instance,
                device.device_id(),
                sequence,
            )? {
                webxdc.remove_accepted_update(record.account, &record.instance, waiting.seq)?;
                return Ok(());
            }
        }
        self.author_channel_app_update(
            device,
            record,
            &waiting.update.payload,
            &waiting.update.summary,
            now_ms,
            waiting.update.checkpoint,
            Some(waiting.seq),
        )?;
        webxdc.remove_accepted_update(record.account, &record.instance, waiting.seq)?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn author_channel_app_update(
        &self,
        device: &DeviceKeyBundle,
        record: &WebxdcInstance,
        payload: &str,
        summary: &str,
        now_ms: u64,
        checkpoint: bool,
        accepted: Option<u64>,
    ) -> Result<u64, ScopedRoomError> {
        let (room_id, channel_id, create_operation_id) =
            lane_of(record).ok_or(ScopedRoomError::AppInstanceNotFound)?;
        if payload.len() > WEBXDC_MAX_UPDATE_BYTES
            || summary.len() > WEBXDC_MAX_SUMMARY_BYTES
            || serde_json::from_str::<serde_json::Value>(payload).is_err()
            || summary.chars().any(char::is_control)
        {
            return Err(ScopedRoomError::InvalidAppUpdate);
        }
        // The row as held now (the caller's copy may predate its carry): nothing is written
        // before the carried state, nor into an instance this build does not run.
        let held = self
            .app
            .store()
            .webxdc_state()
            .instance(record.account, &record.instance)?
            .ok_or(ScopedRoomError::AppInstanceNotFound)?;
        if held.mode.waiting_for_state() || !held.runs_in_this_build() {
            return Err(ScopedRoomError::InvalidAppUpdate);
        }
        // Past this device's share of the instance no device admits its row: refuse before
        // signing. A checkpoint releases the device's earlier rows, so it always fits.
        let share = self.app.store().webxdc_state().own_share(
            record.account,
            &record.instance,
            device.device_id(),
        )?;
        if !share.admits(payload.len(), checkpoint) {
            return Err(ScopedRoomError::AppStorageFull);
        }
        self.ensure_writer_lane(device, room_id, channel_id, now_ms)?;
        self.refuse_paced_app_update(device, room_id, channel_id, now_ms)?;
        let webxdc = self.app.store().webxdc_state();
        let mut seen = webxdc.cursors(record.account, &record.instance)?;
        seen.sort_by_key(|entry| (entry.account, entry.device));
        seen.truncate(WEBXDC_MAX_SEEN);
        // The device's own cursor survives a rebuilt row (review 5.8), so the sequence below
        // never repeats one this device signed.
        let serial = webxdc.take_lane_sequence(
            record.account,
            &record.instance,
            device.device_id(),
            accepted,
        )?;
        let body = DirectMessageAppUpdate::encode(
            record.instance,
            serial,
            payload.as_bytes(),
            summary,
            seen,
            if checkpoint { serial } else { share.checkpoint },
        )
        .map_err(|_| ScopedRoomError::InvalidAppUpdate)?;
        let (operation_id, signed_at_ms) = self.author_app_update(
            device,
            room_id,
            channel_id,
            create_operation_id,
            &body,
            now_ms,
        )?;
        // Review 5.13: one pass, not two: the device's own update is materialized directly.
        let update = hub_core::codec::decode_canonical_body::<DirectMessageAppUpdate>(&body)
            .map_err(|_| ScopedRoomError::InvalidAppUpdate)?;
        let outcomes = webxdc.apply_lane_updates(
            &WebxdcStorageKey::for_device(device),
            record.account,
            &record.instance,
            &[WebxdcLaneUpdate {
                author_account: self.local_account_authority(room_id)?.account_id(),
                author_device: device.device_id(),
                update,
                signed_at_ms,
            }],
        )?;
        if matches!(
            outcomes.as_slice(),
            [WebxdcUpdateOutcome::Inserted { .. } | WebxdcUpdateOutcome::Duplicate]
        ) {
            index::dequeue_app_updates(
                self.app.store(),
                room_id,
                create_operation_id,
                &[(signed_at_ms, operation_id)],
            )?;
            self.app
                .publish_webxdc_update(record.account, &record.instance);
        }
        Ok(serial)
    }

    /// Whether the local account may write into a channel's apps: what a
    /// message needs there, read access with write and `send_message`. An app
    /// without it opens read-only (`webxdc.yappers.canWrite`).
    pub fn channel_app_can_write(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Result<bool, ScopedRoomError> {
        let account_id = self.local_account_authority(room_id)?.account_id();
        let state = governance::state(&self.app, room_id)?;
        Ok(
            authoring::writing_membership(&state, room_id, channel_id, account_id).is_ok()
                && super::member_moderation::timed_out_until(
                    &state,
                    account_id,
                    hub_core::time::unix_now_ms().unwrap_or_default(),
                )
                .is_none()
                && state
                    .channel_permissions(account_id, channel_id)
                    .is_some_and(|mask| {
                        mask.contains(hub_core::room_permissions::RoomPermissions::SEND_MESSAGE)
                    }),
        )
    }

    /// The bundle of `record`, a channel instance, decrypted into memory from
    /// the attachment its message references. A bundle this device has not
    /// downloaded yet is [`ScopedRoomError::AppBundleNotDownloaded`].
    pub async fn channel_app_bundle(
        &self,
        device: &DeviceKeyBundle,
        blobs: &FilesystemBlobStore,
        record: &WebxdcInstance,
    ) -> Result<Vec<u8>, ScopedRoomError> {
        let (room_id, channel_id, bundle_origin, pinned) = match record.place {
            WebxdcPlace::Channel {
                room_id,
                channel_id,
                bundle_origin,
                ..
            } => (room_id, channel_id, bundle_origin, None),
            WebxdcPlace::AppRoom {
                room_id,
                channel_id,
                bundle_origin,
                bundle_hash,
                ..
            } => (room_id, channel_id, bundle_origin, Some(bundle_hash)),
            WebxdcPlace::Dm { .. } => return Err(ScopedRoomError::AppInstanceNotFound),
        };
        let bundle = match self
            .preview_scoped_attachment(
                device,
                blobs,
                room_id,
                channel_id,
                bundle_origin,
                crate::webxdc::MAX_BUNDLE_BYTES,
            )
            .await
        {
            Err(ScopedRoomError::BlobStore(_)) => {
                return Err(ScopedRoomError::AppBundleNotDownloaded);
            }
            result => result?,
        };
        if record.bundle.plaintext_bytes > crate::webxdc::MAX_BUNDLE_BYTES {
            return Err(ScopedRoomError::AppBundleTooLarge);
        }
        // An app room runs only the bundle its pin names (the hash covers its length too).
        if let Some(hash) = pinned
            && super::app_bundle_hash(&bundle) != hash
        {
            return Err(ScopedRoomError::AppBundleMismatch);
        }
        Ok(bundle)
    }

    /// Signs and commits one `APP_UPDATE` carrying `body`, naming the instance
    /// `create_operation_id` (an instance message's create or an app room's epoch lane id),
    /// as [`Self::send_text`] authors a message, without what only a message has: text
    /// checks, replies, a timeline row. Returns its operation id and its signed time. The
    /// caller checks the body and the pace.
    pub(crate) fn author_app_update(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        create_operation_id: RoomOperationId,
        body: &[u8],
        now_ms: u64,
    ) -> Result<(RoomOperationId, u64), ScopedRoomError> {
        self.pay_due_rotation_before_lock(device, room_id, channel_id, now_ms);
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        self.settle_permissions_held(room_id, PermissionTarget::Channel(channel_id))?;
        self.refresh_channel_epoch(device, room_id, channel_id, now_ms)?;

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let manifest_id = local_authority.current_manifest().manifest_id;
        let store = self.app.store();
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        require_text_channel(&state, channel_id)?;
        let membership = authoring::writing_membership(&state, room_id, channel_id, account_id)?;
        // Moderation pack: a member in timeout writes to no app.
        if let Some(until_ms) =
            super::member_moderation::timed_out_until(&state, account_id, now_ms)
        {
            return Err(ScopedRoomError::TimedOut { room_id, until_ms });
        }
        let writer = authoring::writer_scope(room_id, channel_id, account_id, membership);
        let now_ms = self.lane_time(&state, writer, account_id, device, now_ms)?;
        self.anchor_lane(
            device,
            &local_authority,
            &state,
            LaneChainId {
                channel_id,
                account_id,
                membership,
                device_id: device.device_id(),
                device_generation: device.generation(),
            },
            now_ms,
        )?;
        let epoch_id = state
            .channel_key_epoch(channel_id)
            .ok_or(ScopedRoomError::NoChannelKeyEpoch {
                room_id,
                channel_id,
            })?
            .epoch_id;
        let epoch_key = self
            .resolve_channel_epoch_key(room_id, channel_id, device, epoch_id)?
            .ok_or(ScopedRoomError::ChannelEpochKeyUnavailable {
                room_id,
                channel_id,
                epoch_id,
            })?;
        let (author_seq, previous) = authoring::next_author_step(
            store,
            writer,
            account_id,
            device.device_id(),
            device.generation(),
        )?;
        let causal_parents = authoring::causal_parents_excluding(store, writer, previous)?;
        // Never signed before its own predecessor within the skew, so every reader orders the
        // lane as signed (`hub_room::lane_stamp`).
        let now_ms = match previous {
            Some(previous) => hub_room::lane_stamp(
                now_ms,
                index::content_created_at(&self.app, room_id, previous)?,
            ),
            None => now_ms,
        };

        let mut entropy = OsEntropy;
        let mut object_nonce = [0_u8; 32];
        entropy.fill(&mut object_nonce)?;
        let identity = ChannelObjectIdentity {
            version: WireVersion::new(),
            scope: writer,
            kind: hub_core::channel_object::ChannelObjectKind::APP_UPDATE,
            author_account_id: account_id,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            object_nonce,
            message: None,
        };
        let encrypted = hub_crypto::encrypt_channel_object_with_epoch(
            &epoch_key,
            &identity,
            body,
            &mut entropy,
        )?;
        let publication = ChannelObjectPublication {
            ext: Default::default(),
            version: WireVersion::new(),
            kind: ChannelPublicationKind::APP_UPDATE,
            commitment: encrypted.commitment.clone(),
            original_create_operation_id: Some(create_operation_id),
            epoch_id,
        };
        let id_body = RoomScopedOperationIdBody {
            ext: Default::default(),
            version: WireVersion::new(),
            scope: writer,
            author_account_id: account_id,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: manifest_id,
            author_seq,
            previous_operation_id: previous,
            causal_parents,
            authority: authoring::writer_authority(room_id, channel_id, membership)?,
            created_at_ms: now_ms,
            operation_kind: RoomOperationKind::MESSAGE,
            operation_body: BoundedBytes::new(encode_canonical_body(&publication)?)?,
        };
        let operation_id = derive_room_scoped_operation_id(&id_body)?;
        let signed = device.sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        })?;
        index::require_content(&self.app, room_id, &signed)?;
        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        self.commit_operations_inner(
            room_id,
            vec![signed],
            vec![RoomScopedAdmissionObject {
                commitment: encrypted.commitment,
                ciphertext: encrypted.ciphertext,
            }],
            &authorities,
            vec![StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id,
            }],
            None,
            None,
            None,
            None,
        )?;
        Ok((operation_id, now_ms))
    }

    /// The update body `operation` carries, an `APP_UPDATE` this device
    /// stores with effect: [`LaneUpdate::Later`] while its object or epoch key
    /// is not here, [`LaneUpdate::Unknown`] for a newer build's body,
    /// [`LaneUpdate::Malformed`] when it does not decode (a member may publish
    /// any bytes; a bad one never stops the others).
    fn open_app_update(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        operation: &hub_core::room_scoped_operation::SignedRoomScopedOperation,
    ) -> Result<LaneUpdate, ScopedRoomError> {
        let publication = decode_scoped_channel_publication(operation)?;
        if publication.kind != ChannelPublicationKind::APP_UPDATE {
            return Ok(LaneUpdate::Malformed);
        }
        let digest = hub_core::channel_object::derive_channel_object_commitment_digest(
            &publication.commitment,
        )?;
        let Some(object) = self.app.store().room_scoped_object(digest)? else {
            app_verdict(
                publication
                    .original_create_operation_id
                    .unwrap_or(operation.unsigned.operation_id),
                operation.unsigned.operation_id,
                "later_object_missing",
            );
            return Ok(LaneUpdate::Later);
        };
        let Some(epoch_key) =
            self.resolve_channel_epoch_key(room_id, channel_id, device, publication.epoch_id)?
        else {
            app_verdict(
                publication
                    .original_create_operation_id
                    .unwrap_or(operation.unsigned.operation_id),
                operation.unsigned.operation_id,
                "later_epoch_key_missing",
            );
            return Ok(LaneUpdate::Later);
        };
        let plaintext = hub_crypto::open_channel_object_with_epoch(
            &epoch_key,
            &publication.commitment,
            &object.ciphertext,
        )?;
        Ok(
            match hub_core::codec::decode_canonical_body::<DirectMessageAppUpdate>(&plaintext) {
                Ok(update) => LaneUpdate::Opened(update),
                // "Unknown is never malformed" (codec.rs): a newer build's field waits.
                Err(hub_core::codec::CanonicalWireError::Unknown(_)) => LaneUpdate::Unknown,
                Err(_) => LaneUpdate::Malformed,
            },
        )
    }
}

/// Rank 69 diagnostics: one queued update's verdict in a sync pass.
fn app_verdict(instance: RoomOperationId, operation_id: RoomOperationId, verdict: &'static str) {
    tracing::debug!(
        target: super::diag::APPS,
        instance = %crate::latency_trace::Short(instance.as_bytes()),
        op = %crate::latency_trace::Short(operation_id.as_bytes()),
        verdict,
        "app queue: verdict"
    );
}

/// The room, channel and queue key of a lane instance: a text channel's app
/// (its message's create) or an app room's epoch lane. `None` for a DM.
fn lane_of(record: &WebxdcInstance) -> Option<(RoomId, RoomChannelId, RoomOperationId)> {
    match record.place {
        WebxdcPlace::Channel {
            room_id,
            channel_id,
            create_operation_id,
            ..
        } => Some((room_id, channel_id, create_operation_id)),
        WebxdcPlace::AppRoom {
            room_id,
            channel_id,
            lane_id,
            ..
        } => Some((room_id, channel_id, lane_id)),
        WebxdcPlace::Dm { .. } => None,
    }
}

impl ScopedRoomUseCases {
    /// Whether `record`, a channel or app room instance, still has its place: a text channel's
    /// app lives as long as its message (a moderator's or the author's delete ends it), an app
    /// room's epoch as long as the pin keeps it.
    pub(super) fn lane_app_live(&self, record: &WebxdcInstance) -> Result<bool, ScopedRoomError> {
        let (room_id, channel_id, create_operation_id) =
            lane_of(record).ok_or(ScopedRoomError::AppInstanceNotFound)?;
        Ok(match record.place {
            WebxdcPlace::AppRoom { state_epoch, .. } => {
                self.app_room_epoch_is_current(room_id, channel_id, state_epoch)?
            }
            _ => self
                .resolve_message(room_id, channel_id, create_operation_id)?
                .is_some_and(|message| !message.deleted),
        })
    }

    /// Forgets `record`, whose place is gone ([`Self::lane_app_live`]), with everything it holds
    /// and its update queue: HUNT-apps-8, nothing reads that queue again.
    pub(super) fn forget_lane_app(&self, record: &WebxdcInstance) -> Result<(), ScopedRoomError> {
        let (room_id, _, create_operation_id) =
            lane_of(record).ok_or(ScopedRoomError::AppInstanceNotFound)?;
        self.app
            .store()
            .webxdc_state()
            .forget_instance(record.account, &record.instance)?;
        index::drop_app_update_queue(self.app.store(), room_id, create_operation_id)?;
        Ok(())
    }

    /// Contract 4.5, the honest side: refuses an app update that every reader would judge past
    /// this device's pace ([`index::app_pace_free_at`]) before anything is signed, as
    /// [`ScopedRoomError::SendPaced`] with the time it has effect again. Like a message's rate
    /// limit, but nobody is exempt.
    pub(crate) fn refuse_paced_app_update(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        #[cfg(test)]
        if super::pacing::MODIFIED_CLIENT.with(std::cell::Cell::get) {
            return Ok(());
        }
        #[cfg(feature = "swarm-hooks")]
        if crate::swarm_hooks::skips(crate::swarm_hooks::SKIP_PACING) {
            return Ok(());
        }
        let account_id = self.local_account_authority(room_id)?.account_id();
        let state = governance::state(&self.app, room_id)?;
        let membership = authoring::writing_membership(&state, room_id, channel_id, account_id)?;
        let lane = LaneChainId {
            channel_id,
            account_id,
            membership,
            device_id: device.device_id(),
            device_generation: device.generation(),
        };
        match index::app_pace_free_at(self.app.store(), room_id, lane)? {
            Some(retry_at_ms) if now_ms < retry_at_ms => Err(ScopedRoomError::SendPaced {
                room_id,
                channel_id,
                pace: super::ScopedSendPace::TooFast,
                retry_at_ms,
            }),
            _ => Ok(()),
        }
    }
}

/// What one queued update's object reads as.
enum LaneUpdate {
    Opened(DirectMessageAppUpdate),
    /// Its object or epoch key is not here yet: it stays queued.
    Later,
    /// It names a critical field this build does not know (Y7): it stays queued and the
    /// instance needs a newer Yappers.
    Unknown,
    /// It does not decode: judged, never applied.
    Malformed,
}

/// The instance row of a channel message `create_operation_id` by `created_by`,
/// signed at `created_at_ms`, whose `payload` names `app`: its bundle is the
/// attachment `app` names. The store keeps it only if `app.instance` is the id
/// the place derives (HUNT-apps-6).
#[allow(clippy::too_many_arguments)]
fn channel_instance_record(
    account: AccountId,
    room_id: RoomId,
    channel_id: RoomChannelId,
    create_operation_id: RoomOperationId,
    (created_by, created_by_device): (AccountId, hub_core::ids::DeviceId),
    payload: &ChannelMessagePayload,
    app: &WebxdcAppMeta,
    created_at_ms: u64,
) -> Option<WebxdcInstance> {
    let mode = hub_store::WebxdcMode::of(payload.app_mode());
    let carry = payload.app_carry().map(|carry| hub_store::WebxdcCarry {
        source: hub_store::WebxdcCarrySource::Attachment {
            content_id: carry.content_id,
        },
        hash: carry.hash,
        size: carry.size,
        author_account: created_by,
        author_device: created_by_device,
        applied: false,
    });
    let bundle = payload
        .attachments
        .as_slice()
        .iter()
        .find(|attachment| attachment.content_id == app.content_id)?;
    Some(WebxdcInstance {
        account,
        instance: app.instance,
        created_by,
        place: WebxdcPlace::Channel {
            room_id,
            channel_id,
            create_operation_id,
            bundle_origin: bundle.origin_operation_id,
        },
        salt: app.salt,
        manifest_name: app.manifest_name.as_str().to_owned(),
        icon_hash: app.icon_hash,
        bundle_hash: app.bundle_hash,
        bundle: WebxdcBundleRef {
            content_id: bundle.content_id,
            ciphertext_blob_hash: bundle.ciphertext_blob_hash,
            ciphertext_bytes: bundle.ciphertext_bytes,
            plaintext_bytes: bundle.plaintext_bytes,
            file_name: bundle.file_name.as_str().to_owned(),
            media_type: bundle.media_type.as_str().to_owned(),
        },
        next_sequence: 1,
        next_serial: 1,
        dropped_updates: 0,
        last_seen_serial: 0,
        created_at_ms,
        mode: hub_store::WebxdcMode { carry, ..mode },
    })
}
