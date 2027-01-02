//! Yapp data on this device: when each instance was last opened here, what it keeps here, and
//! the clears that free it -- Settings > Storage's "Delete data" and the automatic cleanup of
//! instances not opened for [`WEBXDC_STALE_AFTER_MS`].
//!
//! The person's "Delete data" removes only what comes back by itself, plus the webview storage:
//!
//! - the instance's webview storage, its sealed `localStorage` row: device-local, never shared;
//! - a text channel app's materialized updates: the channel's lane objects stay stored, so the
//!   next open builds the instance again from them (review 5.8, `requeue_app_updates`), and this
//!   device's own next sequence never goes below what it wrote (`take_lane_sequence`).
//!
//! It never removes a DM instance's updates (they are the DM's history log, which no peer sends
//! again), an app room's (its pin and lane log hold the epoch, review 5.8), or any state of an
//! instance this device hosts (ADR 0069: the host's board and ledger revisions are built from
//! this device's own arrival order, which nobody else holds). The automatic cleanup leaves a
//! hosted instance untouched altogether; Settings shows it as kept.
//!
//! The automatic cleanup never removes the webview storage: a Yapp's own `localStorage` goes only
//! when the person deletes it or its message is gone. It clears just the rebuildable state of a
//! channel app this device does not host. A rebuilt update gets a new local serial, and a Yapp's
//! webview storage may hold a snapshot with the last serial it applied: an instance with webview
//! storage keeps its state, so an update the snapshot holds never comes back as a new one.

use hub_core::{ids::AccountId, webxdc::WebxdcInstanceId};
use redb::{ReadableDatabase, ReadableTable};

use super::{
    INSTANCE_ID_BYTES, WebxdcInstance, WebxdcPlace, WebxdcStateError, WebxdcStateRepository,
    decode_instance, delete_instance_in_write, instance_in_write, instance_key, update_prefix,
};
use crate::schema;

/// An instance not opened on this device for longer than this is stale: the automatic cleanup
/// clears the state of it that comes back by itself (never its webview storage).
pub const WEBXDC_STALE_AFTER_MS: u64 = 30 * 24 * 60 * 60 * 1000;

/// What one instance keeps on this device, apart from its bundle (an ordinary attachment of its
/// message, counted where that file is listed).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WebxdcLocalBytes {
    /// Its sealed update rows: the shared state as this device holds it.
    pub state: u64,
    /// Its sealed `localStorage` row, the webview storage, with the rows set aside as unreadable.
    pub web_storage: u64,
}

impl WebxdcLocalBytes {
    #[must_use]
    pub const fn total(self) -> u64 {
        self.state.saturating_add(self.web_storage)
    }
}

/// What one clear removed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WebxdcLocalClear {
    pub freed_bytes: u64,
    /// The webview storage row went.
    pub web_storage: bool,
    /// The materialized state went; the next open builds it again from the channel.
    pub state: bool,
}

/// One page of an account's instances by id.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WebxdcInstancePage {
    pub instances: Vec<WebxdcInstance>,
    /// Where the next page starts (after this id); `None` once the account's rows are read.
    pub next: Option<WebxdcInstanceId>,
    /// Rows this call read, readable or not: at most its limit.
    pub scanned: usize,
}

/// What one stale sweep over a page of instances did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WebxdcStaleSweep {
    pub cleared: usize,
    /// The instances whose state was cleared: their rows stay, and the caller queues their
    /// updates again so the next sync builds the state back.
    pub cleared_instances: Vec<WebxdcInstanceId>,
    pub freed_bytes: u64,
    /// Stale instances this device hosts, left as they are.
    pub kept_hosted: usize,
}

/// Whether a clear may drop `record`'s materialized state: only a text channel app this device
/// does not host, whose lane objects build it again.
fn state_comes_back(record: &WebxdcInstance, hosted: bool) -> bool {
    !hosted && matches!(record.place, WebxdcPlace::Channel { .. })
}

fn sum_prefix(
    table: &impl ReadableTable<&'static [u8], &'static [u8]>,
    prefix: &[u8],
) -> Result<u64, WebxdcStateError> {
    let mut total = 0_u64;
    for entry in table.range::<&[u8]>(prefix..)? {
        let (key, value) = entry?;
        if !key.value().starts_with(prefix) {
            break;
        }
        total = total.saturating_add(value.value().len() as u64);
    }
    Ok(total)
}

fn storage_key(account: AccountId, instance: &WebxdcInstanceId) -> Vec<u8> {
    crate::webxdc_storage::row_key(account, &data_encoding::HEXLOWER.encode(instance))
}

fn decode_ms(value: &[u8]) -> Result<u64, WebxdcStateError> {
    <[u8; 8]>::try_from(value)
        .map(u64::from_be_bytes)
        .map_err(|_| WebxdcStateError::Corrupt("opened time row is invalid"))
}

/// Drops `instance`'s materialized updates and what is derived from them, keeping the instance
/// row, its webview storage, its sequence counters and its purge markers. The next sync builds
/// the state again from the channel's lane objects.
fn clear_state_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    instance: &WebxdcInstanceId,
) -> Result<(), WebxdcStateError> {
    let prefix = update_prefix(account, instance);
    for definition in [
        schema::WEBXDC_UPDATES,
        schema::WEBXDC_UPDATE_AUTHORS,
        schema::WEBXDC_UPDATE_CURSORS,
        schema::WEBXDC_UPDATE_USAGE,
    ] {
        let mut table = write.open_table(definition)?;
        let mut keys = Vec::new();
        for entry in table.range::<&[u8]>(prefix.as_slice()..)? {
            let (row_key, _) = entry?;
            if !row_key.value().starts_with(&prefix) {
                break;
            }
            keys.push(row_key.value().to_vec());
        }
        for row_key in keys {
            table.remove(row_key.as_slice())?;
        }
    }
    write
        .open_table(schema::WEBXDC_RECENT_AUTHORS)?
        .remove(prefix.as_slice())?;
    Ok(())
}

/// Clear `record` inside `write`: its state when that comes back, and with `web_storage` its
/// webview storage too (only the person's own delete asks for that).
fn clear_in_write(
    write: &redb::WriteTransaction,
    account: AccountId,
    record: &WebxdcInstance,
    hosted: bool,
    web_storage: bool,
) -> Result<WebxdcLocalClear, WebxdcStateError> {
    let mut cleared = WebxdcLocalClear::default();
    if web_storage {
        if let Some(row) = write
            .open_table(schema::WEBXDC_STORAGE)?
            .remove(storage_key(account, &record.instance).as_slice())?
        {
            cleared.freed_bytes = row.value().len() as u64;
            cleared.web_storage = true;
        }
        let aside = crate::webxdc_storage::forget_aside_in_write(
            write,
            account,
            &data_encoding::HEXLOWER.encode(&record.instance),
        )?;
        cleared.freed_bytes = cleared.freed_bytes.saturating_add(aside);
        cleared.web_storage |= aside > 0;
    }
    if state_comes_back(record, hosted) {
        let state = sum_prefix(
            &write.open_table(schema::WEBXDC_UPDATES)?,
            &update_prefix(account, &record.instance),
        )?;
        if state > 0 {
            if web_storage {
                // The person's own delete: the instance goes, and its storage row with it.
                delete_instance_in_write(write, account, &record.instance)?;
            } else {
                // The automatic cleanup keeps the instance row (and so its webview storage,
                // which message-gone cleanup and Settings still find through it) and drops
                // only the materialized state.
                clear_state_in_write(write, account, &record.instance)?;
            }
            cleared.freed_bytes = cleared.freed_bytes.saturating_add(state);
            cleared.state = true;
        }
    }
    Ok(cleared)
}

impl WebxdcStateRepository<'_> {
    /// Notes that this device opened `instance` at `now_ms`. Nothing is written for an instance
    /// this device does not hold.
    pub fn mark_opened(
        &self,
        account: AccountId,
        instance: &WebxdcInstanceId,
        now_ms: u64,
    ) -> Result<(), WebxdcStateError> {
        let key = instance_key(account, instance);
        let write = crate::durable_write(&self.store.database())?;
        if write
            .open_table(schema::WEBXDC_INSTANCES)?
            .get(key.as_slice())?
            .is_none()
        {
            return Ok(());
        }
        write
            .open_table(schema::WEBXDC_OPENED_AT)?
            .insert(key.as_slice(), now_ms.to_be_bytes().as_slice())?;
        write.commit()?;
        Ok(())
    }

    /// When this device last opened `instance`; `None` when it never did.
    pub fn opened_at(
        &self,
        account: AccountId,
        instance: &WebxdcInstanceId,
    ) -> Result<Option<u64>, WebxdcStateError> {
        let read = self.store.database().begin_read()?;
        read.open_table(schema::WEBXDC_OPENED_AT)?
            .get(instance_key(account, instance).as_slice())?
            .map(|value| decode_ms(value.value()))
            .transpose()
    }

    /// The bytes `record` keeps on this device, by part.
    pub fn local_bytes(
        &self,
        account: AccountId,
        record: &WebxdcInstance,
    ) -> Result<WebxdcLocalBytes, WebxdcStateError> {
        let read = self.store.database().begin_read()?;
        let state = sum_prefix(
            &read.open_table(schema::WEBXDC_UPDATES)?,
            &update_prefix(account, &record.instance),
        )?;
        let web_storage = read
            .open_table(schema::WEBXDC_STORAGE)?
            .get(storage_key(account, &record.instance).as_slice())?
            .map_or(0, |value| value.value().len() as u64)
            .saturating_add(sum_prefix(
                &read.open_table(schema::WEBXDC_STORAGE_ASIDE)?,
                &storage_key(account, &record.instance),
            )?);
        Ok(WebxdcLocalBytes { state, web_storage })
    }

    /// Settings > Storage "Delete data": removes `instance`'s webview storage, and its
    /// materialized state when the channel builds it again (see the module doc). The message,
    /// its bundle and everything other members hold stay. Nothing is written when there is
    /// nothing to remove.
    pub fn clear_local_data(
        &self,
        account: AccountId,
        instance: &WebxdcInstanceId,
    ) -> Result<WebxdcLocalClear, WebxdcStateError> {
        let write = crate::durable_write(&self.store.database())?;
        let Some(record) = instance_in_write(&write, account, instance)? else {
            return Ok(WebxdcLocalClear::default());
        };
        let hosted = write
            .open_table(schema::WEBXDC_HOSTED_INSTANCES)?
            .get(instance_key(account, instance).as_slice())?
            .is_some();
        let cleared = clear_in_write(&write, account, &record, hosted, true)?;
        if cleared == WebxdcLocalClear::default() {
            return Ok(cleared);
        }
        write.commit()?;
        Ok(cleared)
    }

    /// One page of `account`'s instances in id order after `after`: at most `limit` rows read,
    /// readable or not, so a pass over the account is bounded per page.
    pub fn instances_page(
        &self,
        account: AccountId,
        after: Option<&WebxdcInstanceId>,
        limit: usize,
    ) -> Result<WebxdcInstancePage, WebxdcStateError> {
        let read = self.store.database().begin_read()?;
        let table = read.open_table(schema::WEBXDC_INSTANCES)?;
        let prefix = account.as_bytes().as_slice();
        let start = after.map_or_else(|| prefix.to_vec(), |id| instance_key(account, id).to_vec());
        let bound = if after.is_some() {
            std::ops::Bound::Excluded(start.as_slice())
        } else {
            std::ops::Bound::Included(start.as_slice())
        };
        let mut entries = table.range::<&[u8]>((bound, std::ops::Bound::Unbounded))?;
        let mut page = WebxdcInstancePage::default();
        let mut last = None;
        while page.scanned < limit {
            let Some(entry) = entries.next() else {
                return Ok(page);
            };
            let (key, value) = entry?;
            let key = key.value();
            if !key.starts_with(prefix) || key.len() != AccountId::BYTE_LEN + INSTANCE_ID_BYTES {
                return Ok(page);
            }
            page.scanned += 1;
            let mut id = [0_u8; INSTANCE_ID_BYTES];
            id.copy_from_slice(&key[AccountId::BYTE_LEN..]);
            last = Some(id);
            match decode_instance(value.value()) {
                Ok(record) => page.instances.push(record),
                Err(error) => tracing::warn!(?error, "an unreadable mini app row is skipped"),
            }
        }
        if entries
            .next()
            .transpose()?
            .is_some_and(|(key, _)| key.value().starts_with(prefix))
        {
            page.next = last;
        }
        Ok(page)
    }

    /// The automatic cleanup's stale part for `instances` (one page): each one not opened here
    /// for longer than [`WEBXDC_STALE_AFTER_MS`] at `now_ms` -- or, never opened, created that
    /// long ago -- loses its rebuildable channel state, unless this device hosts it, the instance
    /// has webview storage (which may name the serials of the state it was built from) or it
    /// started from a carried state, which is not in the channel's log. Its instance row and
    /// webview storage always stay. One read picks them; one write clears them, and none when
    /// nothing is due.
    pub fn clear_stale(
        &self,
        account: AccountId,
        instances: &[WebxdcInstanceId],
        now_ms: u64,
    ) -> Result<WebxdcStaleSweep, WebxdcStateError> {
        let mut sweep = WebxdcStaleSweep::default();
        let mut due = Vec::new();
        {
            let read = self.store.database().begin_read()?;
            let rows = read.open_table(schema::WEBXDC_INSTANCES)?;
            let opened = read.open_table(schema::WEBXDC_OPENED_AT)?;
            let hosted = read.open_table(schema::WEBXDC_HOSTED_INSTANCES)?;
            let updates = read.open_table(schema::WEBXDC_UPDATES)?;
            let storage = read.open_table(schema::WEBXDC_STORAGE)?;
            for instance in instances {
                let key = instance_key(account, instance);
                let Some(value) = rows.get(key.as_slice())? else {
                    continue;
                };
                let Ok(record) = decode_instance(value.value()) else {
                    continue;
                };
                let last_opened = match opened.get(key.as_slice())? {
                    Some(value) => decode_ms(value.value())?,
                    None => record.created_at_ms,
                };
                if now_ms.saturating_sub(last_opened) <= WEBXDC_STALE_AFTER_MS {
                    continue;
                }
                if hosted.get(key.as_slice())?.is_some() {
                    sweep.kept_hosted += 1;
                    continue;
                }
                if state_comes_back(&record, false)
                    && record.mode.carry.is_none()
                    && storage
                        .get(storage_key(account, instance).as_slice())?
                        .is_none()
                    && sum_prefix(&updates, &update_prefix(account, instance))? > 0
                {
                    due.push(record);
                }
            }
        }
        if due.is_empty() {
            return Ok(sweep);
        }
        let write = crate::durable_write(&self.store.database())?;
        for record in &due {
            let cleared = clear_in_write(&write, account, record, false, false)?;
            if cleared != WebxdcLocalClear::default() {
                sweep.cleared += 1;
                sweep.cleared_instances.push(record.instance);
                sweep.freed_bytes = sweep.freed_bytes.saturating_add(cleared.freed_bytes);
            }
        }
        write.commit()?;
        Ok(sweep)
    }
}

#[cfg(test)]
mod tests {
    use hub_core::ids::{
        CiphertextBlobHash, ContentId, DeliveryId, DeviceId, RoomChannelId, RoomId, RoomOperationId,
    };

    use super::*;
    use crate::{Store, WebxdcBundleRef, WebxdcLaneUpdate};

    const ACCOUNT: AccountId = AccountId::from_bytes([7; 32]);
    const PEER: AccountId = AccountId::from_bytes([8; 32]);
    const DEVICE: DeviceId = DeviceId::from_bytes([9; 32]);
    const DAY: u64 = 24 * 60 * 60 * 1000;
    const NOW: u64 = 400 * DAY;

    fn key() -> &'static hub_crypto::WebxdcStorageKey {
        static KEY: std::sync::OnceLock<hub_crypto::WebxdcStorageKey> = std::sync::OnceLock::new();
        KEY.get_or_init(|| {
            let device =
                hub_crypto::DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap();
            hub_crypto::WebxdcStorageKey::for_device(&device)
        })
    }

    fn salt(n: u8) -> [u8; 32] {
        let mut salt = [0x31_u8; 32];
        salt[0] = n;
        salt
    }

    fn base(n: u8, created_at_ms: u64) -> WebxdcInstance {
        WebxdcInstance {
            account: ACCOUNT,
            instance: [0; INSTANCE_ID_BYTES],
            created_by: PEER,
            place: WebxdcPlace::Dm {
                peer: PEER,
                message_delivery_id: DeliveryId::from_bytes([n; 16]),
            },
            salt: salt(n),
            manifest_name: format!("App {n}"),
            icon_hash: None,
            bundle_hash: [0x12; 32],
            bundle: WebxdcBundleRef {
                content_id: ContentId::from_bytes([0x13; 32]),
                ciphertext_blob_hash: CiphertextBlobHash::from_bytes([0x14; 32]),
                ciphertext_bytes: 10,
                plaintext_bytes: 8,
                file_name: "app.xdc".to_owned(),
                media_type: "application/zip".to_owned(),
            },
            next_sequence: 1,
            next_serial: 1,
            dropped_updates: 0,
            last_seen_serial: 0,
            created_at_ms,
            mode: Default::default(),
        }
    }

    fn dm(n: u8, created_at_ms: u64) -> WebxdcInstance {
        let mut row = base(n, created_at_ms);
        row.instance = hub_core::webxdc::dm_instance_id(PEER, ACCOUNT, &row.salt);
        row
    }

    fn channel(n: u8, created_at_ms: u64) -> WebxdcInstance {
        let mut row = base(n, created_at_ms);
        let (room_id, channel_id) = (
            RoomId::from_bytes([0x21; 32]),
            RoomChannelId::from_bytes([0x22; 32]),
        );
        row.instance = hub_core::webxdc::channel_instance_id(room_id, channel_id, PEER, &row.salt);
        row.place = WebxdcPlace::Channel {
            room_id,
            channel_id,
            create_operation_id: RoomOperationId::from_bytes([n; 32]),
            bundle_origin: RoomOperationId::from_bytes([0x24; 32]),
        };
        row
    }

    fn lane_update(instance: WebxdcInstanceId, serial: u64) -> WebxdcLaneUpdate {
        WebxdcLaneUpdate {
            author_account: PEER,
            author_device: DEVICE,
            update: hub_core::codec::decode_canonical_body(
                &hub_core::webxdc::DirectMessageAppUpdate::encode(
                    instance,
                    serial,
                    br#"{"move":1}"#,
                    "",
                    Vec::new(),
                    0,
                )
                .unwrap(),
            )
            .unwrap(),
            signed_at_ms: 1_000,
        }
    }

    /// Writes `record` with one update and a webview storage row.
    fn held(store: &Store, record: &WebxdcInstance) {
        let state = store.webxdc_state();
        assert!(state.insert_instance(key(), record).unwrap());
        if record.is_lane() {
            state
                .apply_lane_updates(
                    key(),
                    ACCOUNT,
                    &record.instance,
                    &[lane_update(record.instance, 1)],
                )
                .unwrap();
        } else {
            state
                .append_update(
                    key(),
                    ACCOUNT,
                    &record.instance,
                    PEER,
                    DEVICE,
                    1,
                    br#"{"move":1}"#.to_vec(),
                    String::new(),
                    Vec::new(),
                    1_000,
                    Some(1_000),
                )
                .unwrap();
        }
        store
            .webxdc_storage()
            .save(ACCOUNT, &record.instance_hex(), &[0x55; 64])
            .unwrap();
    }

    fn bytes(store: &Store, record: &WebxdcInstance) -> WebxdcLocalBytes {
        store.webxdc_state().local_bytes(ACCOUNT, record).unwrap()
    }

    #[test]
    fn opened_time_is_kept_per_instance_and_goes_with_it() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let state = store.webxdc_state();
        let row = dm(1, 5);
        // Not held: nothing is written.
        state.mark_opened(ACCOUNT, &row.instance, 10).unwrap();
        assert_eq!(state.opened_at(ACCOUNT, &row.instance).unwrap(), None);
        held(&store, &row);
        state.mark_opened(ACCOUNT, &row.instance, 10).unwrap();
        state.mark_opened(ACCOUNT, &row.instance, 20).unwrap();
        assert_eq!(state.opened_at(ACCOUNT, &row.instance).unwrap(), Some(20));
        assert_eq!(state.opened_at(PEER, &row.instance).unwrap(), None);
        assert!(state.forget_instance(ACCOUNT, &row.instance).unwrap());
        assert_eq!(state.opened_at(ACCOUNT, &row.instance).unwrap(), None);
    }

    /// "Delete data" in a channel: the webview storage and the materialized state go, the
    /// lane builds them again; in a DM only the webview storage goes, its state is the DM's
    /// history; a hosted channel app keeps its state.
    #[test]
    fn delete_data_removes_only_what_comes_back() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let state = store.webxdc_state();
        let (in_channel, in_dm, hosted) = (channel(1, 5), dm(2, 5), channel(3, 5));
        for row in [&in_channel, &in_dm, &hosted] {
            held(&store, row);
        }
        state.mark_hosted(ACCOUNT, &hosted.instance).unwrap();

        let before = bytes(&store, &in_channel);
        assert!(before.state > 0 && before.web_storage > 0);
        let cleared = state
            .clear_local_data(ACCOUNT, &in_channel.instance)
            .unwrap();
        assert!(cleared.state && cleared.web_storage);
        assert_eq!(cleared.freed_bytes, before.total());
        assert_eq!(state.instance(ACCOUNT, &in_channel.instance).unwrap(), None);
        assert_eq!(bytes(&store, &in_channel), WebxdcLocalBytes::default());

        let before = bytes(&store, &in_dm);
        let cleared = state.clear_local_data(ACCOUNT, &in_dm.instance).unwrap();
        assert!(cleared.web_storage && !cleared.state);
        assert_eq!(cleared.freed_bytes, before.web_storage);
        assert!(state.instance(ACCOUNT, &in_dm.instance).unwrap().is_some());
        assert_eq!(bytes(&store, &in_dm).state, before.state);

        let before = bytes(&store, &hosted);
        let cleared = state.clear_local_data(ACCOUNT, &hosted.instance).unwrap();
        assert!(cleared.web_storage && !cleared.state);
        assert_eq!(bytes(&store, &hosted).state, before.state);
        assert!(state.is_hosted(ACCOUNT, &hosted.instance).unwrap());

        // Nothing left to remove: nothing is reported.
        assert_eq!(
            state.clear_local_data(ACCOUNT, &in_dm.instance).unwrap(),
            WebxdcLocalClear::default()
        );
    }

    /// The 30-day sweep clears only the rebuildable state of stale channel apps without webview
    /// storage, never a recent one, a hosted one or any webview storage, and a never-opened
    /// instance counts from its creation.
    #[test]
    fn the_stale_sweep_clears_only_stale_recoverable_data() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let state = store.webxdc_state();
        let stale_channel = channel(1, 5);
        let stale_dm = dm(2, 5);
        let recent = channel(3, 5);
        let hosted = channel(4, 5);
        let fresh_never_opened = channel(5, NOW - DAY);
        let old_never_opened = dm(6, 5);
        let with_snapshot = channel(7, 5);
        for row in [
            &stale_channel,
            &with_snapshot,
            &stale_dm,
            &recent,
            &hosted,
            &fresh_never_opened,
            &old_never_opened,
        ] {
            held(&store, row);
        }
        state.mark_hosted(ACCOUNT, &hosted.instance).unwrap();
        store
            .webxdc_storage()
            .delete(ACCOUNT, &stale_channel.instance_hex())
            .unwrap();
        let stale_at = NOW - WEBXDC_STALE_AFTER_MS - 1;
        for row in [&stale_channel, &with_snapshot, &stale_dm, &hosted] {
            state.mark_opened(ACCOUNT, &row.instance, stale_at).unwrap();
        }
        state
            .mark_opened(ACCOUNT, &recent.instance, NOW - WEBXDC_STALE_AFTER_MS)
            .unwrap();
        let dm_state = bytes(&store, &stale_dm).state;
        let expected = bytes(&store, &stale_channel).state;
        let all = state.instances_page(ACCOUNT, None, 100).unwrap();
        let ids: Vec<_> = all.instances.iter().map(|row| row.instance).collect();
        let sweep = state.clear_stale(ACCOUNT, &ids, NOW).unwrap();
        assert_eq!(sweep.cleared, 1);
        assert_eq!(sweep.kept_hosted, 1);
        assert_eq!(sweep.freed_bytes, expected);
        // Stale: the channel app's state rebuilds from its lane; the DM keeps its history state
        // and its localStorage.
        assert!(
            state
                .instance(ACCOUNT, &stale_channel.instance)
                .unwrap()
                .is_some(),
            "the instance row stays, so nothing is orphaned"
        );
        assert_eq!(sweep.cleared_instances, vec![stale_channel.instance]);
        assert_eq!(bytes(&store, &stale_channel), WebxdcLocalBytes::default());
        // Its snapshot may name the serial of the update it holds: the update keeps it.
        assert_eq!(
            state
                .updates(key(), ACCOUNT, &with_snapshot.instance, 0, 10)
                .unwrap()[0]
                .local_serial,
            1
        );
        assert_eq!(bytes(&store, &stale_dm).state, dm_state);
        assert!(bytes(&store, &stale_dm).web_storage > 0);
        assert!(bytes(&store, &old_never_opened).web_storage > 0);
        // Recent, hosted and freshly created ones keep everything.
        for row in [&recent, &with_snapshot, &hosted, &fresh_never_opened] {
            let held = bytes(&store, row);
            assert!(
                held.state > 0 && held.web_storage > 0,
                "{}",
                row.manifest_name
            );
        }
        // A second pass finds nothing to do and writes nothing.
        let again = state.clear_stale(ACCOUNT, &ids, NOW).unwrap();
        assert_eq!((again.cleared, again.freed_bytes), (0, 0));
    }

    /// Stale sweep, then the message is deleted: Settings still lists the instance before the
    /// delete, and the delete takes the webview storage with it (no orphan row).
    #[test]
    fn a_swept_yapp_is_still_found_and_its_storage_goes_with_its_message() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let state = store.webxdc_state();
        let row = channel(1, 5);
        held(&store, &row);
        state
            .mark_opened(ACCOUNT, &row.instance, NOW - WEBXDC_STALE_AFTER_MS - 1)
            .unwrap();
        let storage = store.webxdc_storage();
        storage.delete(ACCOUNT, &row.instance_hex()).unwrap();
        let sweep = state.clear_stale(ACCOUNT, &[row.instance], NOW).unwrap();
        assert_eq!(sweep.cleared, 1);
        // The cleared Yapp is opened again and keeps something.
        storage
            .save(ACCOUNT, &row.instance_hex(), &[0x55; 64])
            .unwrap();
        assert!(
            storage
                .load(ACCOUNT, &row.instance_hex())
                .unwrap()
                .is_some()
        );
        // Settings reads instances through the page and their bytes through the row.
        let page = state.instances_page(ACCOUNT, None, 10).unwrap();
        assert_eq!(page.instances.len(), 1);
        let listed = bytes(&store, &page.instances[0]);
        assert!(listed.web_storage > 0 && listed.state == 0);
        // The message goes: the same forget the message-gone cleanup runs.
        assert!(state.forget_instance(ACCOUNT, &row.instance).unwrap());
        assert_eq!(storage.load(ACCOUNT, &row.instance_hex()).unwrap(), None);
        assert!(storage.instances(ACCOUNT).unwrap().is_empty());
    }

    /// A pass reads at most its limit, and pages chain without repeats.
    #[test]
    fn instance_pages_are_bounded_and_chain() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(Some(temp.path())).unwrap();
        let state = store.webxdc_state();
        for n in 1..=7 {
            assert!(state.insert_instance(key(), &dm(n, 5)).unwrap());
        }
        let mut seen = Vec::new();
        let mut after = None;
        loop {
            let page = state.instances_page(ACCOUNT, after.as_ref(), 3).unwrap();
            assert!(page.scanned <= 3);
            seen.extend(page.instances.iter().map(|row| row.instance));
            match page.next {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        let mut expected: Vec<_> = (1..=7).map(|n| dm(n, 5).instance).collect();
        expected.sort_unstable();
        assert_eq!(seen, expected);
        assert!(
            state
                .instances_page(PEER, None, 3)
                .unwrap()
                .instances
                .is_empty()
        );
    }
}
