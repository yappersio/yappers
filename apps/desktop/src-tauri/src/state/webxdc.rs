//! Host-side storage and state for mini apps (note 33, S2/S3/S5): the encrypted
//! per-instance row, the instance record and its bundle, the stable `selfAddr`,
//! and the quota the bridge enforces. The storage row is device-local and never
//! synced; the instance and its updates follow the DM, or the group or Space
//! text channel message, that carries them.

use std::collections::BTreeMap;

use hub_app::webxdc::{WebxdcDeliveredUpdate, decode_instance_hex};
use hub_core::ids::AccountId;
use hub_crypto::{MAX_WEBXDC_STORAGE_PLAINTEXT_BYTES, OsEntropy, WebxdcStorageKey};
use hub_store::WebxdcInstance;
use serde::{Deserialize, Serialize};

use super::{DesktopState, DesktopStateError, StartupAccount, yapp_outgoing::AuthorError};

/// The bytes one instance may keep in its `localStorage` map: keys and values.
pub(crate) const WEBXDC_STORAGE_QUOTA_BYTES: usize = 5 * 1024 * 1024;
const STORAGE_VERSION: u8 = 1;
/// The most updates one open view reads in one delivery pass.
pub(crate) const WEBXDC_DELIVERY_BATCH: usize = 64;

#[derive(Serialize, Deserialize)]
struct StoredStorage {
    version: u8,
    local: BTreeMap<String, String>,
}

/// What opening a runner needs from the host: the bound account, the instance
/// record, its decrypted bundle, every stored update (the page replays from
/// the serial the app passes), and the storage map. The map is read only once the view's slot
/// is taken ([`DesktopState::webxdc_storage_load`]), so a delete of the Yapp's data is either
/// before the read or closes the view.
pub(crate) struct WebxdcPreparedStorage {
    pub(crate) account: AccountId,
    pub(crate) key: WebxdcStorageKey,
    pub(crate) local: BTreeMap<String, String>,
    pub(crate) self_addr: String,
    pub(crate) record: WebxdcInstance,
    /// The other account of a DM instance; `None` in a channel.
    pub(crate) peer: Option<AccountId>,
    /// The chat whose lock covers the app ([`webxdc_lock_target`]).
    pub(crate) lock: hub_store::ChatLockTarget,
    /// Whether the app may write: always in a DM; in a channel, with
    /// `send_message` and write access there.
    pub(crate) can_write: bool,
    pub(crate) bundle: Vec<u8>,
}

/// What [`DesktopState::webxdc_author`] authors.
pub(super) enum Authoring<'a> {
    New {
        payload: &'a str,
        summary: &'a str,
        checkpoint: bool,
    },
    /// An update a page was told is accepted; it stops waiting once it is authored.
    Accepted(&'a hub_store::WebxdcWaitingUpdate),
}

/// Webxdc S6: what [`DesktopState::webxdc_app_room`] reads of an app room.
pub(crate) struct AppRoomView {
    pub(crate) can_install: bool,
    pub(crate) pin: Option<hub_app::ChannelAppPin>,
    pub(crate) instance: Option<WebxdcInstance>,
}

/// The conversation an app's `sendToChat` draft lands in, as encoded ids the
/// bridge can hand to the composer's staging path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WebxdcDraftTarget {
    Dm(String),
    Space {
        space_id: String,
        channel_id: String,
    },
}

/// Webxdc S6: one "Set app / Change app" of an app room.
pub(crate) struct ChannelAppChange<'a> {
    pub(crate) room_id: &'a str,
    pub(crate) channel_id: &'a str,
    pub(crate) file_name: String,
    pub(crate) bundle: Vec<u8>,
    pub(crate) name: String,
    pub(crate) icon_hash: Option<[u8; 32]>,
    pub(crate) reset_state: bool,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum WebxdcHostError {
    #[error("the device key is unavailable")]
    DeviceUnavailable,
    #[error("the mini app instance changed while it opened")]
    Stale,
    #[error("mini app storage is unreadable")]
    Storage,
    #[error("mini app storage row is corrupt")]
    Corrupt,
    #[error("the mini app instance is unavailable")]
    InstanceUnavailable,
    #[error("the mini app bundle is not available on this device")]
    BundleUnavailable,
    /// Webxdc S6: the app room's bundle does not match its pin; it never runs.
    #[error("the mini app bundle does not match its pin")]
    BundleMismatch,
    /// The bundle is larger than the 10 MB the host reads; it never runs.
    #[error("the mini app bundle is larger than 10 MB")]
    BundleTooLarge,
    /// The mini app bundle changed since the UI trusted it; it never runs.
    #[error("the mini app bundle changed since it was trusted")]
    BundleChanged,
    /// `sendToChat` in an app room whose channel names no linked chat.
    #[error("the app's channel has no linked chat")]
    NoChat,
    #[error("the mini app state is unavailable")]
    StateUnavailable,
    /// Compaction: the instance starts from a carried state that is not on this device yet.
    #[error("the mini app waits for its carried state")]
    WaitingForState,
    /// Y7: the instance's mode or one of its updates needs a newer Yappers.
    #[error("the mini app needs a newer Yappers")]
    NeedsNewerApp,
}

/// Which path a view's realtime channel rides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RealtimeCarrier {
    /// A DM's live friend link.
    Dm,
    /// An app room's live session (a voice session with silent media).
    AppRoom,
    /// A group or Space text channel's live session over the room's sync
    /// sessions (`ScopedRoomUseCases::join_app_live`).
    Channel,
}

/// Note 33, S7r2: a joined realtime channel: the path it rides, and the
/// frames it receives.
pub(crate) struct RealtimeJoined {
    pub(crate) carrier: RealtimeCarrier,
    pub(crate) frames: tokio::sync::mpsc::Receiver<Vec<u8>>,
}

/// Why a realtime channel was not joined, as the app is told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RealtimeRefusal {
    /// This device is in a voice or DM call.
    Busy,
    /// The live session is past its capacity.
    Full,
    Unavailable,
}

impl RealtimeRefusal {
    /// The reason the app's `joined` promise rejects with.
    pub(crate) const fn reason(self) -> &'static str {
        match self {
            Self::Busy => "busy",
            Self::Full => "full",
            Self::Unavailable => "unavailable",
        }
    }
}

impl DesktopState {
    /// Note 33, S7/S7r2: join `instance`'s realtime channel for `account`,
    /// the account this window serves: a DM's live link, an app room's live
    /// session (a voice session with silent media), or a group or Space text
    /// channel's live session over the room's sync sessions. Refused under the
    /// app lock and the chat lock; an app room's session is refused busy while
    /// this device is in a voice or DM call, and full past its capacity.
    pub(crate) async fn webxdc_realtime_join(
        &self,
        account: AccountId,
        instance: hub_core::webxdc::WebxdcInstanceId,
    ) -> Result<RealtimeJoined, RealtimeRefusal> {
        self.require_app_unlocked()
            .map_err(|_| RealtimeRefusal::Unavailable)?;
        if self.event_account_id() != Some(account) {
            return Err(RealtimeRefusal::Unavailable);
        }
        let record = self
            .app
            .webxdc()
            .instance(account, &instance)
            .ok()
            .flatten()
            .ok_or(RealtimeRefusal::Unavailable)?;
        if self.chat_lock_blocks(webxdc_lock_target(&record)) {
            return Err(RealtimeRefusal::Unavailable);
        }
        match record.place {
            hub_store::WebxdcPlace::Dm { .. } => self
                .app
                .join_webxdc_realtime(account, instance)
                .map(|channel| RealtimeJoined {
                    carrier: RealtimeCarrier::Dm,
                    frames: channel.frames,
                })
                .map_err(|_| RealtimeRefusal::Unavailable),
            hub_store::WebxdcPlace::AppRoom {
                room_id,
                channel_id,
                ..
            } => {
                let (device, binding) = self
                    .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
                    .await
                    .map_err(|_| RealtimeRefusal::Unavailable)?;
                let _operation = self.operations.write().await;
                if !self.device_binding_is_current(&binding, &device) {
                    device.lock();
                    return Err(RealtimeRefusal::Unavailable);
                }
                let device = device.into_shared_signing_device();
                let joined = self
                    .app
                    .dm_calls()
                    .join_space_voice(|| {
                        self.app
                            .scoped_rooms()
                            .join_app_realtime(&device, room_id, channel_id, instance)
                    })
                    .map_err(|_| RealtimeRefusal::Busy)?;
                match joined {
                    Ok(channel) => Ok(RealtimeJoined {
                        carrier: RealtimeCarrier::AppRoom,
                        frames: channel.frames,
                    }),
                    Err(hub_app::ScopedAppRealtimeError::Busy) => Err(RealtimeRefusal::Busy),
                    Err(hub_app::ScopedAppRealtimeError::Full) => Err(RealtimeRefusal::Full),
                    Err(_) => Err(RealtimeRefusal::Unavailable),
                }
            }
            hub_store::WebxdcPlace::Channel {
                room_id,
                channel_id,
                ..
            } => {
                self.webxdc_channel_realtime_join(room_id, channel_id, instance)
                    .await
            }
        }
    }

    /// Note 33, S7/S7r2: leave `instance`'s realtime channel; an app room's
    /// live session leaves its voice session.
    pub(crate) fn webxdc_realtime_leave(
        &self,
        account: AccountId,
        instance: hub_core::webxdc::WebxdcInstanceId,
        carrier: RealtimeCarrier,
    ) {
        match carrier {
            RealtimeCarrier::Dm => self.app.leave_webxdc_realtime(account, instance),
            RealtimeCarrier::AppRoom => {
                let _ = self.app.scoped_rooms().leave_app_realtime();
            }
            RealtimeCarrier::Channel => self.app.scoped_rooms().leave_app_live(instance),
        }
    }

    /// Note 33, S7r2: send one frame in the joined app room live session.
    /// Refused under either lock; a frame over budget or without `SPEAK` is
    /// dropped.
    pub(crate) fn webxdc_room_realtime_send(
        &self,
        account: AccountId,
        instance: hub_core::webxdc::WebxdcInstanceId,
        frame: Vec<u8>,
    ) -> Result<(), DesktopStateError> {
        self.require_app_unlocked()?;
        let record = self
            .app
            .webxdc()
            .instance(account, &instance)
            .map_err(super::map_webxdc_error)?
            .ok_or(DesktopStateError::Webxdc("webxdc_instance_missing"))?;
        if self.chat_lock_blocks(webxdc_lock_target(&record)) {
            let _ = self.app.scoped_rooms().leave_app_realtime();
            return Err(DesktopStateError::Webxdc("chat_locked"));
        }
        self.app
            .scoped_rooms()
            .send_app_realtime(frame)
            .map_err(|_| DesktopStateError::Webxdc("webxdc_unavailable"))
    }

    /// Note 33, S7: send one realtime frame to the instance's peer over live
    /// connections only. Refused under either lock; a frame the network cannot
    /// take is gone.
    pub(crate) async fn webxdc_realtime_send(
        &self,
        account: AccountId,
        instance: hub_core::webxdc::WebxdcInstanceId,
        frame: Vec<u8>,
    ) -> Result<hub_app::WebxdcRealtimeSendOutcome, DesktopStateError> {
        // As typing: `network` is read on its own, never under `operations`.
        let (sender, running) = {
            let network = self.network.lock().await;
            let sender = network
                .dm_typing_sender()
                .ok_or(DesktopStateError::FriendNetworkUnavailable)?;
            (sender, network.running_identity().map(|i| i.account_id()))
        };
        self.require_app_unlocked()?;
        if running != Some(account) || self.event_account_id() != Some(account) {
            return Err(DesktopStateError::FriendNetworkUnavailable);
        }
        let record = self
            .app
            .webxdc()
            .instance(account, &instance)
            .map_err(super::map_webxdc_error)?
            .ok_or(DesktopStateError::Webxdc("webxdc_instance_missing"))?;
        if self.chat_lock_blocks(webxdc_lock_target(&record)) {
            self.app.leave_webxdc_realtime(account, instance);
            return Err(DesktopStateError::Webxdc("chat_locked"));
        }
        sender
            .send_app_realtime(instance, frame)
            .await
            .map_err(|_| DesktopStateError::Webxdc("webxdc_unavailable"))
    }

    /// The conversation `sendToChat` drafts into: the DM's friend, or the text
    /// channel a channel app shares. An app room uses its linked chat when it
    /// has one; otherwise the app gets a clear refusal.
    pub(crate) fn webxdc_draft_target(
        &self,
        account: AccountId,
        instance_hex: &str,
    ) -> Result<WebxdcDraftTarget, WebxdcHostError> {
        let instance =
            decode_instance_hex(instance_hex).ok_or(WebxdcHostError::InstanceUnavailable)?;
        let record = self
            .app
            .webxdc()
            .instance(account, &instance)
            .map_err(|_| WebxdcHostError::StateUnavailable)?
            .ok_or(WebxdcHostError::InstanceUnavailable)?;
        match record.place {
            hub_store::WebxdcPlace::Dm { peer, .. } => {
                Ok(WebxdcDraftTarget::Dm(super::encode_id(peer.as_bytes())))
            }
            hub_store::WebxdcPlace::Channel {
                room_id,
                channel_id,
                ..
            } => Ok(WebxdcDraftTarget::Space {
                space_id: super::encode_id(room_id.as_bytes()),
                channel_id: super::encode_id(channel_id.as_bytes()),
            }),
            hub_store::WebxdcPlace::AppRoom {
                room_id,
                channel_id,
                ..
            } => {
                let channels = self
                    .app
                    .scoped_rooms()
                    .channels(room_id)
                    .map_err(|_| WebxdcHostError::StateUnavailable)?;
                let chat = channels
                    .into_iter()
                    .find(|channel| channel.channel_id == channel_id)
                    .and_then(|channel| channel.chat_channel_id)
                    .ok_or(WebxdcHostError::NoChat)?;
                Ok(WebxdcDraftTarget::Space {
                    space_id: super::encode_id(room_id.as_bytes()),
                    channel_id: super::encode_id(chat.as_bytes()),
                })
            }
        }
    }

    /// The bundle bytes of `instance` already on this device, checked against the hash its
    /// message named, for a list or card that shows the Yapp's icon. Unlike an open it fetches
    /// nothing, applies no carried state and touches no storage row; a bundle not downloaded yet
    /// is [`WebxdcHostError::BundleUnavailable`].
    pub(crate) async fn webxdc_instance_bundle(
        &self,
        instance_hex: &str,
    ) -> Result<Vec<u8>, WebxdcHostError> {
        let instance =
            decode_instance_hex(instance_hex).ok_or(WebxdcHostError::InstanceUnavailable)?;
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await
            .map_err(|_| WebxdcHostError::DeviceUnavailable)?;
        let result = async {
            let _operation = self.operations.read().await;
            if !self.device_binding_is_current(&binding, &device) {
                return Err(WebxdcHostError::Stale);
            }
            let account = device.identity().account_id();
            let record = self
                .app
                .webxdc()
                .instance(account, &instance)
                .map_err(|_| WebxdcHostError::StateUnavailable)?
                .ok_or(WebxdcHostError::InstanceUnavailable)?;
            let blobs = self
                .content_blobs
                .lock()
                .await
                .as_ref()
                .cloned()
                .ok_or(WebxdcHostError::BundleUnavailable)?;
            let bundle = match record.place {
                hub_store::WebxdcPlace::Dm { .. } => self
                    .app
                    .webxdc()
                    .bundle_bytes(device.signing_device(), &blobs, account, &instance)
                    .await
                    .map_err(|_| WebxdcHostError::BundleUnavailable)?,
                hub_store::WebxdcPlace::Channel { .. } | hub_store::WebxdcPlace::AppRoom { .. } => {
                    self.app
                        .scoped_rooms()
                        .channel_app_bundle(device.signing_device(), &blobs, &record)
                        .await
                        .map_err(|_| WebxdcHostError::BundleUnavailable)?
                }
            };
            if !bundle_matches_hash(&bundle, record.bundle_hash) {
                return Err(WebxdcHostError::BundleMismatch);
            }
            Ok(bundle)
        }
        .await;
        device.lock();
        result
    }

    /// What an open of `instance` needs but its storage map: its record and bundle, and
    /// every stored update. The device is unlocked
    /// outside every lock, then revalidated under the read lock.
    pub(crate) async fn webxdc_storage_open(
        &self,
        instance_hex: &str,
        expected_bundle_hash: Option<[u8; 32]>,
    ) -> Result<WebxdcPreparedStorage, WebxdcHostError> {
        // Compaction: a carried state not on this device yet is fetched before anything is
        // locked; until it is applied the open answers `WaitingForState`.
        if let (Some(instance), Ok(Some(identity))) = (
            decode_instance_hex(instance_hex),
            self.app.store().local_identity(),
        ) && let Ok(Some(record)) = self.app.webxdc().instance(identity.account_id(), &instance)
        {
            let _ = Box::pin(self.webxdc_fetch_channel_carry(&record)).await;
        }
        let (device, binding) =
            Box::pin(self.unlock_device_outside_operations(DesktopStateError::DeviceUnlock))
                .await
                .map_err(|_| WebxdcHostError::DeviceUnavailable)?;
        let operation = self.operations.read().await;
        if !self.device_binding_is_current(&binding, &device) {
            drop(operation);
            device.lock();
            return Err(WebxdcHostError::Stale);
        }
        let account = device.identity().account_id();
        let Some(instance) = decode_instance_hex(instance_hex) else {
            drop(operation);
            device.lock();
            return Err(WebxdcHostError::InstanceUnavailable);
        };
        let record = self
            .app
            .webxdc()
            .instance(account, &instance)
            .map_err(|_| WebxdcHostError::StateUnavailable)?
            .ok_or(WebxdcHostError::InstanceUnavailable)?;
        if !expected_bundle_matches(expected_bundle_hash, record.bundle_hash) {
            drop(operation);
            device.lock();
            return Err(WebxdcHostError::BundleChanged);
        }
        let blobs = self
            .content_blobs
            .lock()
            .await
            .as_ref()
            .cloned()
            .ok_or(WebxdcHostError::BundleUnavailable)?;
        // Forward behaviour: a Yapp this build does not run (a newer mode, field or update)
        // never opens, in any mode; the pane offers the app update instead.
        if !record.runs_in_this_build() {
            drop(operation);
            device.lock();
            return Err(WebxdcHostError::NeedsNewerApp);
        }
        let now_ms = hub_core::time::unix_now_ms_saturating();
        let (peer, can_write, bundle) = match record.place {
            hub_store::WebxdcPlace::Dm { peer, .. } => {
                // Compaction: the carried state is the first thing the app reads.
                let carry = Box::pin(self.app.webxdc().load_dm_carry(
                    device.signing_device(),
                    &blobs,
                    account,
                    &instance,
                    now_ms,
                ))
                .await;
                let bundle = match carry {
                    Ok(true) => Box::pin(self.app.webxdc().bundle_bytes(
                        device.signing_device(),
                        &blobs,
                        account,
                        &instance,
                    ))
                    .await
                    .map_err(|_| WebxdcHostError::BundleUnavailable),
                    Ok(false) | Err(_) => Err(WebxdcHostError::WaitingForState),
                };
                (Some(peer), true, bundle)
            }
            hub_store::WebxdcPlace::Channel {
                room_id,
                channel_id,
                ..
            }
            | hub_store::WebxdcPlace::AppRoom {
                room_id,
                channel_id,
                ..
            } => {
                let scoped = self.app.scoped_rooms();
                // Compaction: the carried state is fetched and applied first; until it is
                // here the app does not run.
                let refused = match Box::pin(scoped.load_channel_app_carry(
                    device.signing_device(),
                    &blobs,
                    &record,
                    now_ms,
                ))
                .await
                {
                    Ok(true) => None,
                    Err(hub_app::ScopedRoomError::AppBundleMismatch) => {
                        Some(WebxdcHostError::BundleMismatch)
                    }
                    Ok(false) | Err(_) => Some(WebxdcHostError::WaitingForState),
                };
                // Whatever reached the channel since the app last ran is materialized
                // before the snapshot, so the page starts from every update.
                let refused = refused.or_else(|| {
                    match scoped.sync_channel_app(device.signing_device(), &record) {
                        Err(_) => Some(WebxdcHostError::InstanceUnavailable),
                        Ok(sync) if sync.waiting_for_state => {
                            Some(WebxdcHostError::WaitingForState)
                        }
                        // Y7: an update or mode this build cannot read; the app never runs
                        // on a partial state.
                        Ok(sync) if sync.needs_newer_app => Some(WebxdcHostError::NeedsNewerApp),
                        Ok(_) => None,
                    }
                });
                if let Some(refused) = refused {
                    drop(operation);
                    device.lock();
                    return Err(refused);
                }
                let can_write = scoped
                    .channel_app_can_write(room_id, channel_id)
                    .unwrap_or(false);
                let bundle =
                    Box::pin(scoped.channel_app_bundle(device.signing_device(), &blobs, &record))
                        .await
                        .map_err(|error| match error {
                            hub_app::ScopedRoomError::AppBundleMismatch => {
                                WebxdcHostError::BundleMismatch
                            }
                            hub_app::ScopedRoomError::AppBundleTooLarge => {
                                WebxdcHostError::BundleTooLarge
                            }
                            _ => WebxdcHostError::BundleUnavailable,
                        });
                (None, can_write, bundle)
            }
        };
        let bundle = match bundle {
            Ok(bundle) => bundle,
            Err(error) => {
                drop(operation);
                device.lock();
                return Err(error);
            }
        };
        // B1: the bytes must be the app the message named, not another file served under it.
        if !bundle_matches_hash(&bundle, record.bundle_hash) {
            drop(operation);
            device.lock();
            return Err(WebxdcHostError::BundleMismatch);
        }
        let key = WebxdcStorageKey::for_device(device.signing_device());
        let address_key = hub_crypto::WebxdcAddressKey::for_instance_salt(&record.salt);
        let self_addr = address_key.account_addr(account);
        drop(operation);
        device.lock();
        Ok(WebxdcPreparedStorage {
            account,
            key,
            local: BTreeMap::new(),
            self_addr,
            lock: webxdc_lock_target(&record),
            record,
            peer,
            can_write,
            bundle,
        })
    }

    /// The storage map `instance_hex` opens with. HUNT-apps-3: a row this build cannot read (a
    /// damaged one, or a newer build's) is set aside, and this one app's storage starts fresh
    /// instead of keeping the app closed for ever; every other app keeps its own.
    pub(crate) fn webxdc_storage_load(
        &self,
        account: AccountId,
        instance_hex: &str,
        key: &WebxdcStorageKey,
    ) -> Result<BTreeMap<String, String>, WebxdcHostError> {
        let storage = self.app.store().webxdc_storage();
        let sealed = match storage.load(account, instance_hex) {
            Ok(None) => return Ok(BTreeMap::new()),
            Ok(Some(sealed)) => Some(sealed),
            Err(hub_store::WebxdcStorageStoreError::Corrupt(_)) => None,
            Err(_) => return Err(WebxdcHostError::Storage),
        };
        if let Some(local) =
            sealed.and_then(|sealed| open_storage_row(key, account, instance_hex, &sealed).ok())
        {
            return Ok(local);
        }
        tracing::warn!("an unreadable mini app storage row is set aside");
        storage
            .set_aside(account, instance_hex, super::now_ms())
            .map_err(|_| WebxdcHostError::Storage)?;
        Ok(BTreeMap::new())
    }

    /// Prepare an instance for the hostile probe: fixed salt, no DM, a synthetic
    /// record seeded in the store by the caller, its id the one the probe account
    /// and `salt` derive. Only an unsigned runtime-e2e build carries this.
    #[cfg(feature = "runtime-e2e")]
    pub(crate) async fn webxdc_storage_open_probe(
        &self,
        salt: &[u8; 32],
    ) -> Result<WebxdcPreparedStorage, WebxdcHostError> {
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await
            .map_err(|_| WebxdcHostError::DeviceUnavailable)?;
        let operation = self.operations.read().await;
        if !self.device_binding_is_current(&binding, &device) {
            drop(operation);
            device.lock();
            return Err(WebxdcHostError::Stale);
        }
        let account = device.identity().account_id();
        let instance = hub_core::webxdc::dm_instance_id(account, PROBE_PEER, salt);
        let address_key = hub_crypto::WebxdcAddressKey::for_instance_salt(salt);
        let self_addr = address_key.account_addr(account);
        let key = WebxdcStorageKey::for_device(device.signing_device());
        drop(operation);
        device.lock();
        Ok(WebxdcPreparedStorage {
            account,
            key,
            local: BTreeMap::new(),
            self_addr,
            record: probe_record(account, instance, *salt)?,
            peer: Some(PROBE_PEER),
            lock: hub_store::ChatLockTarget::dm(PROBE_PEER),
            can_write: true,
            bundle: Vec::new(),
        })
    }

    /// Save `local` as `instance`'s row. The caller holds the derived key, so
    /// no device unlock is needed; the row stays bound to its account.
    pub(crate) fn webxdc_storage_save(
        &self,
        account: AccountId,
        instance: &str,
        key: &WebxdcStorageKey,
        local: &BTreeMap<String, String>,
    ) -> Result<(), WebxdcHostError> {
        // A delete cascade removes the instance, updates and storage row together. If the
        // view closes after that, its in-memory map must not bring the orphan row back.
        let instance_id =
            decode_instance_hex(instance).ok_or(WebxdcHostError::InstanceUnavailable)?;
        let Some(record) = self
            .app
            .webxdc()
            .instance(account, &instance_id)
            .map_err(|_| WebxdcHostError::StateUnavailable)?
        else {
            return Ok(());
        };
        if (storage_bytes(local) as u64) > self.yapp_storage_quota(&record.bundle_hash) {
            return Err(WebxdcHostError::Storage);
        }
        let plaintext = serde_json::to_vec(&StoredStorage {
            version: STORAGE_VERSION,
            local: local.clone(),
        })
        .map_err(|_| WebxdcHostError::Storage)?;
        if plaintext.len() > MAX_WEBXDC_STORAGE_PLAINTEXT_BYTES {
            return Err(WebxdcHostError::Storage);
        }
        let sealed = key
            .seal(account, instance, &plaintext, &mut OsEntropy)
            .map_err(|_| WebxdcHostError::Storage)?;
        self.app
            .store()
            .webxdc_storage()
            .save(account, instance, &sealed)
            .map_err(|_| WebxdcHostError::Storage)
    }

    /// Remove every stored value the instance owns; the e2e probe's cleanup.
    #[cfg(feature = "runtime-e2e")]
    pub(crate) fn webxdc_storage_forget(
        &self,
        account: AccountId,
        instance: &str,
    ) -> Result<(), WebxdcHostError> {
        self.app
            .store()
            .webxdc_storage()
            .delete(account, instance)
            .map(|_| ())
            .map_err(|_| WebxdcHostError::Storage)
    }

    /// Read a saved row back for a test without unlocking the device.
    #[cfg(test)]
    pub(crate) fn webxdc_storage_local_for_test(
        &self,
        account: AccountId,
        instance: &str,
        key: &WebxdcStorageKey,
    ) -> Result<Option<BTreeMap<String, String>>, WebxdcHostError> {
        let Some(sealed) = self
            .app
            .store()
            .webxdc_storage()
            .load(account, instance)
            .map_err(|_| WebxdcHostError::Storage)?
        else {
            return Ok(None);
        };
        let plaintext = key
            .open(account, instance, &sealed)
            .map_err(|_| WebxdcHostError::Corrupt)?;
        let stored: StoredStorage =
            serde_json::from_slice(&plaintext).map_err(|_| WebxdcHostError::Corrupt)?;
        if stored.version != STORAGE_VERSION {
            return Err(WebxdcHostError::Corrupt);
        }
        Ok(Some(stored.local))
    }

    /// Every instance this device holds for `account`.
    pub(crate) fn webxdc_instances(
        &self,
        account: AccountId,
    ) -> Result<Vec<WebxdcInstance>, WebxdcHostError> {
        self.app
            .webxdc()
            .instances(account)
            .map_err(|_| WebxdcHostError::StateUnavailable)
    }

    /// "My Yapps": a page of this account's Yapp sessions, most recently active first. A locked
    /// chat's sessions are left out as its conversation is.
    pub(crate) fn webxdc_my_sessions(
        &self,
        after: Option<&hub_store::WebxdcActivityCursor>,
        limit: usize,
    ) -> Result<hub_app::MyYappsPage, WebxdcHostError> {
        let scoped = self.app.scoped_rooms();
        hub_app::run_store_work(|| {
            scoped.my_yapp_sessions(after, limit, &mut |record| {
                !self.chat_lock_blocks(webxdc_lock_target(record))
            })
        })
        .map_err(|_| WebxdcHostError::StateUnavailable)
    }

    /// The bundle bytes of `record` from this device's own store (its DM attachment or its
    /// channel file, decrypted from the local blobs), checked against the record's hash. Nothing
    /// is fetched: a bundle this device does not hold answers `BundleUnavailable`.
    pub(crate) async fn webxdc_local_bundle(
        &self,
        record: &WebxdcInstance,
    ) -> Result<Vec<u8>, WebxdcHostError> {
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await
            .map_err(|_| WebxdcHostError::DeviceUnavailable)?;
        let operation = self.operations.read().await;
        let result = async {
            if !self.device_binding_is_current(&binding, &device) {
                return Err(WebxdcHostError::Stale);
            }
            let blobs = self
                .content_blobs
                .lock()
                .await
                .as_ref()
                .cloned()
                .ok_or(WebxdcHostError::BundleUnavailable)?;
            let bundle = match record.place {
                hub_store::WebxdcPlace::Dm { .. } => self
                    .app
                    .webxdc()
                    .bundle_bytes(
                        device.signing_device(),
                        &blobs,
                        record.account,
                        &record.instance,
                    )
                    .await
                    .map_err(|_| WebxdcHostError::BundleUnavailable)?,
                hub_store::WebxdcPlace::Channel { .. } | hub_store::WebxdcPlace::AppRoom { .. } => {
                    self.app
                        .scoped_rooms()
                        .channel_app_bundle(device.signing_device(), &blobs, record)
                        .await
                        .map_err(|error| match error {
                            hub_app::ScopedRoomError::AppBundleMismatch => {
                                WebxdcHostError::BundleMismatch
                            }
                            hub_app::ScopedRoomError::AppBundleTooLarge => {
                                WebxdcHostError::BundleTooLarge
                            }
                            _ => WebxdcHostError::BundleUnavailable,
                        })?
                }
            };
            if !bundle_matches_hash(&bundle, record.bundle_hash) {
                return Err(WebxdcHostError::BundleMismatch);
            }
            Ok(bundle)
        }
        .await;
        drop(operation);
        device.lock();
        result
    }

    /// ADR 0069: whether this device hosts `record`: its own account sent it, from this device.
    pub(crate) fn webxdc_is_host(&self, record: &WebxdcInstance) -> bool {
        record.created_by == record.account
            && self
                .app
                .webxdc()
                .is_hosted(record.account, &record.instance)
                .unwrap_or(false)
    }

    /// ADR 0069: whether `record`'s deployer is a bot account, by the signed profile this device
    /// holds ([`hub_app::webxdc::WebxdcUseCases::deployer_automated`]). Never from the page.
    pub(crate) fn webxdc_deployer_is_bot(&self, record: &WebxdcInstance) -> bool {
        self.app.webxdc().deployer_automated(record)
    }

    /// One instance of `account`, by its hex handle.
    pub(crate) fn webxdc_instance(
        &self,
        account: AccountId,
        instance: &str,
    ) -> Result<Option<WebxdcInstance>, WebxdcHostError> {
        self.app
            .webxdc()
            .instance_by_hex(account, instance)
            .map_err(|_| WebxdcHostError::StateUnavailable)
    }

    /// The card's summary line of `record` ([`hub_app::webxdc::WebxdcUseCases::latest_summary`]):
    /// none from a blocked author.
    pub(crate) fn webxdc_latest_summary(
        &self,
        key: &WebxdcStorageKey,
        record: &WebxdcInstance,
    ) -> Option<String> {
        self.app.webxdc().latest_summary(key, record).ok().flatten()
    }

    /// This device's mini app sealing key (review H4): derived from the device
    /// bundle unlocked for this call, never held process-wide.
    pub(crate) async fn webxdc_device_key(&self) -> Result<WebxdcStorageKey, WebxdcHostError> {
        let (device, _binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await
            .map_err(|_| WebxdcHostError::DeviceUnavailable)?;
        let key = WebxdcStorageKey::for_device(device.signing_device());
        device.lock();
        Ok(key)
    }

    /// Author one mini app update and send it to the instance's peer. `key` is
    /// this device's sealing key. A `checkpoint` (`webxdc.yappers.sendCheckpoint`) releases
    /// this device's earlier updates of the instance and frees its share. Once it is authored the
    /// update is out: a DM's friend packet that cannot be queued now stays owed.
    pub(crate) async fn webxdc_send_update(
        &self,
        instance_hex: String,
        key: &WebxdcStorageKey,
        payload: String,
        summary: String,
        checkpoint: bool,
    ) -> Result<(), DesktopStateError> {
        let Some(instance) = decode_instance_hex(&instance_hex) else {
            return Err(DesktopStateError::Webxdc("webxdc_invalid_request"));
        };
        let account = self
            .event_account_id()
            .ok_or(DesktopStateError::Webxdc("webxdc_unavailable"))?;
        let record = self
            .app
            .webxdc()
            .instance(account, &instance)
            .map_err(super::map_webxdc_error)?
            .ok_or(DesktopStateError::Webxdc("webxdc_instance_missing"))?;
        let authoring = Authoring::New {
            payload: &payload,
            summary: &summary,
            checkpoint,
        };
        self.webxdc_author(&record, key, authoring)
            .await
            .map_err(AuthorError::into_state_error)?;
        if !record.is_lane() {
            self.yapp_send_owed_now(account, key).await;
        }
        Ok(())
    }

    /// Authors one update of `record`: in a DM the stored update with the friend packet it owes,
    /// in a channel or app room an `APP_UPDATE` lane object of this device's writer lane, which
    /// the channel's own sync carries to the members.
    pub(super) async fn webxdc_author(
        &self,
        record: &WebxdcInstance,
        key: &WebxdcStorageKey,
        authoring: Authoring<'_>,
    ) -> Result<(), AuthorError> {
        if record.is_lane() {
            return self.webxdc_author_channel_update(record, authoring).await;
        }
        let _operation = self.operations.write().await;
        let StartupAccount::Ready(identity) = self.ready_account()? else {
            unreachable!("ready_account returned a non-ready account")
        };
        let (account, device) = (identity.account_id(), identity.device_id());
        if account != record.account {
            return Err(DesktopStateError::Webxdc("webxdc_unavailable").into());
        }
        let authored = hub_app::run_store_work(|| {
            let webxdc = self.app.webxdc();
            match authoring {
                Authoring::New {
                    payload,
                    summary,
                    checkpoint,
                } => webxdc.author_update(
                    account,
                    &record.instance,
                    device,
                    key,
                    payload,
                    summary,
                    checkpoint,
                ),
                Authoring::Accepted(waiting) => {
                    webxdc.author_accepted_update(account, &record.instance, device, key, waiting)
                }
            }
        });
        match authored {
            Ok(_) => Ok(()),
            Err(hub_app::webxdc::WebxdcError::TooFast { retry_at_ms }) => Err(AuthorError::Paced {
                retry_at_ms,
                error: super::map_webxdc_error(hub_app::webxdc::WebxdcError::TooFast {
                    retry_at_ms,
                }),
            }),
            Err(error) => Err(super::map_webxdc_error(error).into()),
        }
    }

    async fn webxdc_author_channel_update(
        &self,
        record: &WebxdcInstance,
        authoring: Authoring<'_>,
    ) -> Result<(), AuthorError> {
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.write().await;
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            return Err(DesktopStateError::Webxdc("webxdc_unavailable").into());
        }
        let result = hub_app::run_store_work(|| {
            let now = hub_core::time::unix_now_ms_saturating();
            let rooms = self.app.scoped_rooms();
            let device = device.signing_device();
            match authoring {
                Authoring::New {
                    payload,
                    summary,
                    checkpoint: true,
                } => rooms
                    .send_channel_app_checkpoint(device, record, payload, summary, now)
                    .map(|_| ()),
                Authoring::New {
                    payload,
                    summary,
                    checkpoint: false,
                } => rooms
                    .send_channel_app_update(device, record, payload, summary, now)
                    .map(|_| ()),
                Authoring::Accepted(waiting) => {
                    rooms.send_accepted_channel_app_update(device, record, waiting, now)
                }
            }
        });
        device.lock();
        result.map_err(|error| {
            let retry_at_ms = match &error {
                hub_app::ScopedRoomError::SendPaced { retry_at_ms, .. } => Some(*retry_at_ms),
                _ => None,
            };
            let error = super::scoped_spaces::map_scoped_room_error(error);
            match retry_at_ms {
                Some(retry_at_ms) => AuthorError::Paced { retry_at_ms, error },
                None => AuthorError::Failed(error),
            }
        })
    }

    /// Webxdc S5: the mini app the channel message `create` starts, written on first use;
    /// `None` when it starts none.
    pub(crate) async fn webxdc_channel_instance(
        &self,
        room_id: &str,
        channel_id: &str,
        create: &str,
    ) -> Result<Option<WebxdcInstance>, DesktopStateError> {
        let room_id = super::scoped_spaces::parse_scoped_room_id(room_id)?;
        let channel_id = super::scoped_spaces::parse_scoped_channel_id(channel_id)?;
        let create = super::scoped_spaces::parse_scoped_operation_id(create)?;
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.read().await;
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            return Err(DesktopStateError::Webxdc("webxdc_unavailable"));
        }
        let result = (|| {
            let scoped = self.app.scoped_rooms();
            let device = device.signing_device();
            let Some(record) = scoped
                .channel_app_instance(device, room_id, channel_id, create)
                .map_err(super::scoped_spaces::map_scoped_room_error)?
            else {
                return Ok(None);
            };
            // A visible card can ask while its pane is closed: apply the channel's queued updates
            // before naming the newest summary, and return the row as it stands after that pass.
            scoped
                .sync_channel_app(device, &record)
                .map_err(super::scoped_spaces::map_scoped_room_error)?;
            let refreshed = self
                .app
                .webxdc()
                .instance(record.account, &record.instance)
                .map_err(super::map_webxdc_error)?;
            Ok(refreshed.or(Some(record)))
        })();
        device.lock();
        result
    }

    /// Webxdc S6: an app room's current pin, its instance on this device (written or
    /// upgraded here; `None` until the pinned bundle's message is here) and whether the
    /// local account may set the room's app.
    pub(crate) async fn webxdc_app_room(
        &self,
        room_id: &str,
        channel_id: &str,
    ) -> Result<AppRoomView, DesktopStateError> {
        let room_id = super::scoped_spaces::parse_scoped_room_id(room_id)?;
        let channel_id = super::scoped_spaces::parse_scoped_channel_id(channel_id)?;
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.read().await;
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            return Err(DesktopStateError::Webxdc("webxdc_unavailable"));
        }
        let scoped = self.app.scoped_rooms();
        let result = (|| {
            Ok(AppRoomView {
                can_install: scoped.can_install_app(room_id)?,
                pin: scoped.channel_app_pin(room_id, channel_id)?,
                instance: scoped.app_room_instance(
                    device.signing_device(),
                    room_id,
                    channel_id,
                    hub_core::time::unix_now_ms_saturating(),
                )?,
            })
        })()
        .map_err(super::scoped_spaces::map_scoped_room_error);
        device.lock();
        result
    }

    /// The operation of an app room's current pin, if it has one.
    pub(crate) fn webxdc_pin_operation(
        &self,
        room_id: hub_core::ids::RoomId,
        channel_id: hub_core::ids::RoomChannelId,
    ) -> Result<Option<hub_core::ids::RoomOperationId>, DesktopStateError> {
        hub_app::run_store_work(|| self.app.scoped_rooms().channel_app_pin(room_id, channel_id))
            .map(|pin| pin.map(|pin| pin.pin_operation_id))
            .map_err(super::scoped_spaces::map_scoped_room_error)
    }

    /// Webxdc S6: publish `change.bundle` as a file in the app room, then pin it by its
    /// hash; returns the pin's operation id. The file goes first, so a member who sees the
    /// pin finds its bundle.
    pub(crate) async fn webxdc_set_channel_app(
        &self,
        change: ChannelAppChange<'_>,
    ) -> Result<String, DesktopStateError> {
        let room_id = super::scoped_spaces::parse_scoped_room_id(change.room_id)?;
        let channel_id = super::scoped_spaces::parse_scoped_channel_id(change.channel_id)?;
        let bundle_hash = hub_core::webxdc::app_bundle_hash(&change.bundle);
        let size = change.bundle.len() as u64;
        // Refused before the file is published: no `install_app`, or a pin the fold refuses.
        let scoped = self.app.scoped_rooms();
        if !scoped
            .can_install_app(room_id)
            .map_err(super::scoped_spaces::map_scoped_room_error)?
        {
            return Err(super::scoped_spaces::map_scoped_room_error(
                hub_app::ScopedRoomError::Rejected(
                    hub_app::ScopedRejectReason::InstallAppPermissionDenied,
                ),
            ));
        }
        if size > hub_app::webxdc::MAX_BUNDLE_BYTES {
            return Err(super::scoped_spaces::map_scoped_room_error(
                hub_app::ScopedRoomError::AppBundleTooLarge,
            ));
        }
        // The fold's own pin rule (HUNT-apps-10/11): the mode changes only with a new epoch,
        // and this build pins only the shared-state mode.
        if let Some(pin) = scoped
            .channel_app_pin(room_id, channel_id)
            .map_err(super::scoped_spaces::map_scoped_room_error)?
            && !change.reset_state
            && !pin.mode.is_supported()
        {
            return Err(super::scoped_spaces::map_scoped_room_error(
                hub_app::ScopedRoomError::Rejected(
                    hub_app::ScopedRejectReason::AppModeChangeDenied,
                ),
            ));
        }
        let published = self
            .scoped_send_app(
                change.room_id,
                change.channel_id,
                change.file_name,
                change.bundle,
                None,
            )
            .await?;
        // The pin names the message it published by reference.
        let request = hub_app::ChannelAppPinRequest {
            bundle_hash,
            bundle_message: super::scoped_spaces::parse_scoped_operation_id(
                &published.operation_id,
            )?,
            size,
            name: change.name,
            icon_hash: change.icon_hash,
            reset_state: change.reset_state,
            carry: None,
            replaces: None,
        };
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.write().await;
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            return Err(DesktopStateError::Webxdc("webxdc_unavailable"));
        }
        let result = hub_app::run_store_work(|| {
            self.app
                .scoped_rooms()
                .set_channel_app(
                    device.signing_device(),
                    room_id,
                    channel_id,
                    &request,
                    hub_core::time::unix_now_ms_saturating(),
                )
                .map(|operation| super::encode_id(operation.as_bytes()))
                .map_err(super::scoped_spaces::map_scoped_room_error)
        });
        device.lock();
        result
    }

    /// Webxdc S5: the payloads of the mini app the channel message `create` starts, after
    /// materializing what reached the channel, in local serial order; `None` when the
    /// message is not here or starts no app. What the swarm probe compares across devices.
    #[cfg(feature = "swarm-hooks")]
    pub(crate) async fn webxdc_channel_payloads(
        &self,
        room_id: &str,
        channel_id: &str,
        create: &str,
    ) -> Result<Option<Vec<String>>, DesktopStateError> {
        let Some(record) = self
            .webxdc_channel_instance(room_id, channel_id, create)
            .await?
        else {
            return Ok(None);
        };
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.read().await;
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            return Err(DesktopStateError::Webxdc("webxdc_unavailable"));
        }
        let key = WebxdcStorageKey::for_device(device.signing_device());
        let synced = self
            .app
            .scoped_rooms()
            .sync_channel_app(device.signing_device(), &record);
        device.lock();
        synced.map_err(super::scoped_spaces::map_scoped_room_error)?;
        let updates = self
            .app
            .webxdc()
            .updates(&key, &record, 0, hub_core::webxdc::WEBXDC_UPDATE_PAGE)
            .map_err(super::map_webxdc_error)?;
        Ok(Some(
            updates
                .into_iter()
                .map(|update| String::from_utf8_lossy(&update.payload).into_owned())
                .collect(),
        ))
    }

    /// Webxdc S5: the channel app's stored updates with their keyed authors, oldest first.
    /// A probe folds these exactly as the page's update listener would. `None` when the
    /// message is not here or starts no app.
    #[cfg(feature = "swarm-hooks")]
    pub(crate) async fn webxdc_channel_update_log(
        &self,
        room_id: &str,
        channel_id: &str,
        create: &str,
    ) -> Result<Option<serde_json::Value>, DesktopStateError> {
        let Some(record) = self
            .webxdc_channel_instance(room_id, channel_id, create)
            .await?
        else {
            return Ok(None);
        };
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.read().await;
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            return Err(DesktopStateError::Webxdc("webxdc_unavailable"));
        }
        let key = WebxdcStorageKey::for_device(device.signing_device());
        let synced = self
            .app
            .scoped_rooms()
            .sync_channel_app(device.signing_device(), &record);
        device.lock();
        synced.map_err(super::scoped_spaces::map_scoped_room_error)?;
        let updates = self
            .app
            .webxdc()
            .updates(&key, &record, 0, hub_core::webxdc::WEBXDC_UPDATE_PAGE)
            .map_err(super::map_webxdc_error)?;
        Ok(Some(serde_json::json!({
            "deployer": hub_crypto::WebxdcAddressKey::for_instance_salt(&record.salt)
                .account_addr(record.created_by),
            "updates": updates
                .into_iter()
                .filter_map(|update| {
                    Some(serde_json::json!({
                        "serial": update.serial,
                        "sender_addr": update.sender.addr,
                        "payload": serde_json::from_slice::<serde_json::Value>(&update.payload).ok()?,
                    }))
                })
                .collect::<Vec<_>>()
        })))
    }

    /// Compaction: a group or Space Yapp (text channel or app room) whose carried state is not
    /// on this device yet fetches that state's file first, as its bundle is fetched before an
    /// open; the instance does not run before it is applied
    /// (`ScopedRoomUseCases::load_channel_app_carry` reads only local blobs). A file no holder
    /// can serve now waits for one in hub-app's retry book. Nothing happens for an instance
    /// without a pending carry, which costs one record read.
    pub(crate) async fn webxdc_fetch_channel_carry(
        &self,
        record: &hub_store::WebxdcInstance,
    ) -> Result<(), DesktopStateError> {
        if record.mode.carry.as_ref().is_none_or(|carry| carry.applied)
            || matches!(record.place, hub_store::WebxdcPlace::Dm { .. })
        {
            return Ok(());
        }
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let files = {
            let _operation = self.operations.read().await;
            if !self.device_binding_is_current(&binding, &device) {
                device.lock();
                return Err(DesktopStateError::Webxdc("webxdc_unavailable"));
            }
            let files = self
                .app
                .scoped_rooms()
                .channel_app_carry_files(device.signing_device(), record);
            device.lock();
            files.map_err(super::scoped_spaces::map_scoped_room_error)?
        };
        let hub_app::ChannelAppCarryFiles::Files {
            room_id,
            channel_id,
            message,
            files,
        } = files
        else {
            return Ok(());
        };
        for file in files {
            self.scoped_fetch_attachment(
                super::encode_id(room_id.as_bytes()),
                super::encode_id(channel_id.as_bytes()),
                super::encode_id(message.as_bytes()),
                super::encode_id(file.origin_operation_id.as_bytes()),
                super::attachment_safety::ReceivedAttachmentFetchPurpose::Manual,
                super::attachment_safety::ReceivedAttachmentExpectedMetadata {
                    file_name: file.file_name.as_str().to_owned(),
                    media_type: file.media_type.as_str().to_owned(),
                    plaintext_bytes: file.plaintext_bytes,
                },
            )
            .await?;
        }
        Ok(())
    }

    /// Webxdc S6: the app room's state epoch and the payloads its app holds here, after
    /// materializing what reached the room, in local serial order; `None` while it runs no
    /// app here. What the swarm probe compares across devices.
    #[cfg(feature = "swarm-hooks")]
    pub(crate) async fn webxdc_room_payloads(
        &self,
        room_id: &str,
        channel_id: &str,
    ) -> Result<Option<(u32, Vec<String>)>, DesktopStateError> {
        let Some(record) = self.webxdc_app_room(room_id, channel_id).await?.instance else {
            return Ok(None);
        };
        let hub_store::WebxdcPlace::AppRoom { state_epoch, .. } = record.place else {
            return Ok(None);
        };
        // Compaction: the carried state's file comes first, as an open fetches it.
        self.webxdc_fetch_channel_carry(&record).await?;
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.read().await;
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            return Err(DesktopStateError::Webxdc("webxdc_unavailable"));
        }
        let key = WebxdcStorageKey::for_device(device.signing_device());
        // Compaction: the carried state is loaded first, as an open does.
        let blobs = self.content_blobs.lock().await.as_ref().cloned();
        if let Some(blobs) = blobs {
            let _ = self
                .app
                .scoped_rooms()
                .load_channel_app_carry(
                    device.signing_device(),
                    &blobs,
                    &record,
                    hub_core::time::unix_now_ms_saturating(),
                )
                .await;
        }
        let synced = self
            .app
            .scoped_rooms()
            .sync_channel_app(device.signing_device(), &record);
        device.lock();
        synced.map_err(super::scoped_spaces::map_scoped_room_error)?;
        let mut payloads = Vec::new();
        let mut after = 0;
        loop {
            let updates = self
                .app
                .webxdc()
                .updates(&key, &record, after, hub_core::webxdc::WEBXDC_UPDATE_PAGE)
                .map_err(super::map_webxdc_error)?;
            let Some(last) = updates.last() else { break };
            after = last.serial;
            payloads.extend(
                updates
                    .into_iter()
                    .map(|update| String::from_utf8_lossy(&update.payload).into_owned()),
            );
        }
        Ok(Some((state_epoch, payloads)))
    }

    /// Webxdc S6: author one update of the app room's app, for the swarm probe.
    #[cfg(feature = "swarm-hooks")]
    pub(crate) async fn webxdc_room_update_for_probe(
        &self,
        room_id: &str,
        channel_id: &str,
        payload: &str,
    ) -> Result<(), DesktopStateError> {
        let record = self
            .webxdc_app_room(room_id, channel_id)
            .await?
            .instance
            .ok_or(DesktopStateError::Webxdc("webxdc_instance_missing"))?;
        let authoring = Authoring::New {
            payload,
            summary: "",
            checkpoint: false,
        };
        self.webxdc_author_channel_update(&record, authoring)
            .await
            .map_err(AuthorError::into_state_error)
    }

    /// Webxdc S5: author one update of the channel app `create` starts, for the swarm probe.
    #[cfg(feature = "swarm-hooks")]
    pub(crate) async fn webxdc_channel_update_for_probe(
        &self,
        room_id: &str,
        channel_id: &str,
        create: &str,
        payload: &str,
    ) -> Result<(), DesktopStateError> {
        let record = self
            .webxdc_channel_instance(room_id, channel_id, create)
            .await?
            .ok_or(DesktopStateError::Webxdc("webxdc_instance_missing"))?;
        let authoring = Authoring::New {
            payload,
            summary: "",
            checkpoint: false,
        };
        self.webxdc_author_channel_update(&record, authoring)
            .await
            .map_err(AuthorError::into_state_error)
    }

    /// Webxdc S5: materialize what reached the channel of the open channel instance
    /// `instance_hex`; the store's notice then delivers it to the view.
    pub(crate) async fn webxdc_channel_sync(
        &self,
        account: AccountId,
        instance_hex: &str,
    ) -> Result<(), WebxdcHostError> {
        let Some(instance) = decode_instance_hex(instance_hex) else {
            return Err(WebxdcHostError::InstanceUnavailable);
        };
        let record = self
            .app
            .webxdc()
            .instance(account, &instance)
            .map_err(|_| WebxdcHostError::StateUnavailable)?
            .ok_or(WebxdcHostError::InstanceUnavailable)?;
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await
            .map_err(|_| WebxdcHostError::DeviceUnavailable)?;
        let operation = self.operations.read().await;
        if !self.device_binding_is_current(&binding, &device) {
            drop(operation);
            device.lock();
            return Err(WebxdcHostError::Stale);
        }
        let result = self
            .app
            .scoped_rooms()
            .sync_channel_app(device.signing_device(), &record)
            .map(|_| ())
            .map_err(|_| WebxdcHostError::InstanceUnavailable);
        drop(operation);
        device.lock();
        result
    }

    /// Notes that this device opened `record` now: the Yapp data cleanup clears an instance
    /// not opened for 30 days (`hub_store::WEBXDC_STALE_AFTER_MS`).
    pub(crate) fn webxdc_mark_opened(&self, record: &WebxdcInstance) {
        if let Err(error) = self.app.store().webxdc_state().mark_opened(
            record.account,
            &record.instance,
            super::now_ms(),
        ) {
            tracing::debug!(?error, "a Yapp's open time could not be noted");
        }
    }

    /// Remove one instance of `account` from its chat on this device: the
    /// instance row, its updates and storage row go, and a tombstone keeps a
    /// re-delivered instance message from bringing it back, in one write.
    pub(crate) fn webxdc_remove_instance(
        &self,
        account: AccountId,
        instance: &hub_core::webxdc::WebxdcInstanceId,
    ) -> Result<(), WebxdcHostError> {
        self.app
            .store()
            .webxdc_state()
            .remove_instance(account, instance)
            .map(|_| ())
            .map_err(|_| WebxdcHostError::StateUnavailable)
    }

    /// One batch of updates after `after_serial`, for an open view.
    pub(crate) fn webxdc_updates_after(
        &self,
        account: AccountId,
        instance: &str,
        key: &WebxdcStorageKey,
        after_serial: u64,
        limit: usize,
    ) -> Result<Vec<WebxdcDeliveredUpdate>, WebxdcHostError> {
        let Some(instance) = decode_instance_hex(instance) else {
            return Err(WebxdcHostError::InstanceUnavailable);
        };
        let record = self
            .app
            .webxdc()
            .instance(account, &instance)
            .map_err(|_| WebxdcHostError::StateUnavailable)?
            .ok_or(WebxdcHostError::InstanceUnavailable)?;
        self.app
            .webxdc()
            .updates(key, &record, after_serial, limit)
            .map_err(|_| WebxdcHostError::StateUnavailable)
    }

    /// Insert the hostile probe's synthetic instance row. Only an unsigned
    /// runtime-e2e build carries this.
    #[cfg(feature = "runtime-e2e")]
    pub(crate) fn webxdc_insert_probe_instance(
        &self,
        key: &WebxdcStorageKey,
        record: &WebxdcInstance,
    ) -> Result<bool, WebxdcHostError> {
        self.app
            .store()
            .webxdc_state()
            .insert_instance(key, record)
            .map_err(|_| WebxdcHostError::StateUnavailable)
    }

    /// One update from the probe instance's peer, through the product's store
    /// write, so the platform probe proves an incoming update reaches the page
    /// with the peer's keyed sender. Only an unsigned runtime-e2e build has it.
    #[cfg(feature = "runtime-e2e")]
    pub(crate) fn webxdc_append_probe_peer_update(
        &self,
        account: AccountId,
        instance_hex: &str,
        key: &WebxdcStorageKey,
        payload: Vec<u8>,
        sequence: u64,
    ) -> Result<(), WebxdcHostError> {
        let instance =
            decode_instance_hex(instance_hex).ok_or(WebxdcHostError::InstanceUnavailable)?;
        let record = self
            .app
            .webxdc()
            .instance(account, &instance)
            .map_err(|_| WebxdcHostError::StateUnavailable)?
            .ok_or(WebxdcHostError::InstanceUnavailable)?;
        self.app
            .store()
            .webxdc_state()
            .append_update(
                key,
                account,
                &instance,
                record
                    .dm_peer()
                    .ok_or(WebxdcHostError::InstanceUnavailable)?,
                hub_core::ids::DeviceId::from_bytes([0x0b; 32]),
                sequence,
                payload,
                "incoming probe".to_owned(),
                Vec::new(),
                hub_core::time::unix_now_ms_saturating(),
                None,
            )
            .map(|_| ())
            .map_err(|_| WebxdcHostError::StateUnavailable)
    }

    /// Every update payload of one instance, in local arrival order, for the
    /// runtime-e2e probe's order check.
    #[cfg(feature = "runtime-e2e")]
    pub(crate) fn webxdc_probe_payloads(
        &self,
        account: AccountId,
        instance_hex: &str,
        key: &WebxdcStorageKey,
    ) -> Vec<serde_json::Value> {
        let Some(instance) = decode_instance_hex(instance_hex) else {
            return Vec::new();
        };
        self.app
            .webxdc()
            .instance(account, &instance)
            .ok()
            .flatten()
            .map(|record| {
                self.app
                    .webxdc()
                    .updates(key, &record, 0, hub_core::webxdc::WEBXDC_UPDATE_PAGE)
                    .map(|updates| {
                        updates
                            .into_iter()
                            .filter_map(|update| {
                                serde_json::from_slice::<serde_json::Value>(&update.payload).ok()
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            })
            .unwrap_or_default()
    }

    /// Remember the newest local serial the open view received.
    pub(crate) fn webxdc_mark_seen(
        &self,
        account: AccountId,
        instance: &str,
        serial: u64,
    ) -> Result<(), WebxdcHostError> {
        let Some(instance) = decode_instance_hex(instance) else {
            return Err(WebxdcHostError::InstanceUnavailable);
        };
        self.app
            .webxdc()
            .mark_seen(account, &instance, serial)
            .map_err(|_| WebxdcHostError::StateUnavailable)
    }
}

impl DesktopState {
    /// How full this device's share of the instance is (YI-2): nearly full from three quarters,
    /// so the person learns it before any update is refused, and full once the largest update an
    /// app may send no longer fits; then only a checkpoint saves. Other members write on their
    /// own shares. `None` when it cannot be read.
    pub(crate) fn webxdc_storage_state(
        &self,
        account: AccountId,
        instance: &str,
    ) -> Option<hub_store::WebxdcShareState> {
        let instance = decode_instance_hex(instance)?;
        let Ok(StartupAccount::Ready(identity)) = self.ready_account() else {
            return None;
        };
        self.app
            .store()
            .webxdc_state()
            .own_share(account, &instance, identity.device_id())
            .ok()
            .map(|share| share.state())
    }
}

/// The chat whose lock covers an instance: its DM, or its channel's Space or group.
pub(crate) fn webxdc_lock_target(record: &WebxdcInstance) -> hub_store::ChatLockTarget {
    match record.place {
        hub_store::WebxdcPlace::Dm { peer, .. } => hub_store::ChatLockTarget::dm(peer),
        hub_store::WebxdcPlace::Channel { room_id, .. }
        | hub_store::WebxdcPlace::AppRoom { room_id, .. } => {
            hub_store::ChatLockTarget::room(room_id)
        }
    }
}

/// The hostile probe instance's synthetic peer.
#[cfg(feature = "runtime-e2e")]
const PROBE_PEER: AccountId = AccountId::from_bytes([0x77; 32]);

/// The hostile probe's synthetic instance record: no real DM, one fixed salt.
#[cfg(feature = "runtime-e2e")]
fn probe_record(
    account: AccountId,
    instance: [u8; hub_core::webxdc::WEBXDC_INSTANCE_ID_BYTES],
    salt: [u8; 32],
) -> Result<WebxdcInstance, WebxdcHostError> {
    Ok(WebxdcInstance {
        account,
        instance,
        created_by: account,
        place: hub_store::WebxdcPlace::Dm {
            peer: PROBE_PEER,
            message_delivery_id: hub_core::ids::DeliveryId::from_bytes([0x5c; 16]),
        },
        salt,
        manifest_name: "Hostile probe".to_owned(),
        icon_hash: None,
        bundle_hash: [0x5f; 32],
        bundle: hub_store::WebxdcBundleRef {
            content_id: hub_core::ids::ContentId::from_bytes([0x5d; 32]),
            ciphertext_blob_hash: hub_core::ids::CiphertextBlobHash::from_bytes([0x5e; 32]),
            ciphertext_bytes: 2,
            plaintext_bytes: 1,
            file_name: "probe.xdc".to_owned(),
            media_type: "application/x-webxdc".to_owned(),
        },
        next_sequence: 1,
        next_serial: 1,
        dropped_updates: 0,
        last_seen_serial: 0,
        created_at_ms: 1,
        mode: Default::default(),
    })
}

/// The storage map a saved row holds, if it opens and is this version.
fn open_storage_row(
    key: &WebxdcStorageKey,
    account: AccountId,
    instance_hex: &str,
    sealed: &[u8],
) -> Result<BTreeMap<String, String>, WebxdcHostError> {
    let plaintext = key
        .open(account, instance_hex, sealed)
        .map_err(|_| WebxdcHostError::Corrupt)?;
    let stored: StoredStorage =
        serde_json::from_slice(&plaintext).map_err(|_| WebxdcHostError::Corrupt)?;
    if stored.version != STORAGE_VERSION {
        return Err(WebxdcHostError::Corrupt);
    }
    Ok(stored.local)
}

/// The quota counts the UTF-8 bytes an app actually asked to keep.
pub(crate) fn storage_bytes(local: &BTreeMap<String, String>) -> usize {
    local
        .iter()
        .map(|(key, value)| key.len().saturating_add(value.len()))
        .fold(0_usize, usize::saturating_add)
}

/// The Space and channel ids of a setup kept for a Yapp about to be published there.
pub(crate) fn parse_setup_channel(
    room_id: &str,
    channel_id: &str,
) -> Result<(hub_core::ids::RoomId, hub_core::ids::RoomChannelId), DesktopStateError> {
    Ok((
        super::scoped_spaces::parse_scoped_room_id(room_id)?,
        super::scoped_spaces::parse_scoped_channel_id(channel_id)?,
    ))
}

/// Whether the row's hash is the one the UI trusted. `None` is the runtime probe only.
fn expected_bundle_matches(expected: Option<[u8; 32]>, actual: [u8; 32]) -> bool {
    expected.is_none_or(|expected| expected == actual)
}

/// Whether `bundle` is the app content `expected` names. One BLAKE3 function
/// serves the wire, the pin and this check.
fn bundle_matches_hash(bundle: &[u8], expected: [u8; 32]) -> bool {
    hub_core::webxdc::app_bundle_hash(bundle) == expected
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_app::webxdc::encode_instance_hex;
    use std::collections::BTreeMap;

    #[test]
    fn a_bundle_whose_bytes_do_not_match_the_named_hash_is_refused() {
        let bytes = b"PK\x05\x06 a bundle";
        let expected = hub_core::webxdc::app_bundle_hash(bytes);
        assert!(bundle_matches_hash(bytes, expected));
        assert!(!bundle_matches_hash(
            b"PK\x05\x06 a changed bundle",
            expected
        ));
    }

    #[test]
    fn an_open_with_a_different_expected_hash_is_refused() {
        assert!(expected_bundle_matches(Some([7; 32]), [7; 32]));
        assert!(!expected_bundle_matches(Some([7; 32]), [8; 32]));
        // Only the runtime probe opens without a claimed hash.
        assert!(expected_bundle_matches(None, [8; 32]));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_close_save_for_a_deleted_instance_writes_no_orphan_row() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        let account = state.event_account_id().unwrap();
        let device = hub_crypto::DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap();
        let key = WebxdcStorageKey::for_device(&device);
        let instance = encode_instance_hex(&[0x11; 16]);
        let mut local = BTreeMap::new();
        local.insert("key".to_owned(), "value".to_owned());

        state
            .webxdc_storage_save(account, &instance, &key, &local)
            .unwrap();

        assert!(
            state
                .store_for_test()
                .webxdc_storage()
                .load(account, &instance)
                .unwrap()
                .is_none(),
            "a save after the instance was deleted must not re-create its storage row"
        );
    }

    /// A row of a storage version this build does not know opens the Yapp with fresh storage,
    /// and is kept byte for byte beside it.
    #[test]
    fn a_row_of_another_version_is_set_aside_on_open() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let account = AccountId::from_bytes([7; 32]);
        let device = hub_crypto::DeviceKeyBundle::generate(1, &mut OsEntropy).unwrap();
        let key = WebxdcStorageKey::for_device(&device);
        let instance = encode_instance_hex(&[0x11; 16]);
        let save = |version: u8| {
            let plaintext = serde_json::to_vec(&StoredStorage {
                version,
                local: BTreeMap::from([("board".to_owned(), "saved".to_owned())]),
            })
            .unwrap();
            let sealed = key
                .seal(account, &instance, &plaintext, &mut OsEntropy)
                .unwrap();
            state
                .store_for_test()
                .webxdc_storage()
                .save(account, &instance, &sealed)
                .unwrap();
        };
        save(STORAGE_VERSION);
        assert_eq!(
            state.webxdc_storage_load(account, &instance, &key).unwrap()["board"],
            "saved"
        );
        save(STORAGE_VERSION + 1);
        assert!(
            state
                .webxdc_storage_load(account, &instance, &key)
                .unwrap()
                .is_empty()
        );
        let storage = state.store_for_test();
        let storage = storage.webxdc_storage();
        assert_eq!(storage.load(account, &instance).unwrap(), None);
        assert!(
            storage
                .set_aside(account, &instance, super::super::now_ms())
                .is_ok_and(|moved| !moved),
            "the row moved once"
        );
    }
}
