//! Webxdc S6: Space app rooms (note 33, section 2.1: channel type 3).
//!
//! # Pin
//!
//! An app room runs the app its current `CHANNEL_APP_SET` names: one
//! latest-state governance record per channel, judged under `install_app`
//! (which `manage_space` implies) by the S1 rules, so every member -- pruned
//! or keeping -- agrees on the same current pin. A new pin with the same
//! `state_epoch` is an upgrade that keeps the room's state; a new epoch starts
//! empty state. In ledger mode a new epoch is refused.
//!
//! # Bundle
//!
//! The pinner first publishes the `.xdc` as an ordinary attachment message in
//! the room, then signs the pin naming `app_bundle_hash` of its bytes, their
//! length, and that message by reference (the pin's even ext field
//! `bundle_message`). A member resolves the room's instance from exactly that
//! message's `.xdc` attachment, fetches it through the attachment path on first
//! open, and checks its hash before anything runs
//! ([`ScopedRoomError::AppBundleMismatch`]). A pin without the reference runs
//! nothing.
//!
//! # State
//!
//! Every update of one epoch is an `APP_UPDATE` lane object whose publication
//! names the epoch's lane key ([`app_room_lane_id`]), derived from the room,
//! channel and epoch: no message starts it, and no wire field is added. The
//! instance id and the address salt are derived the same way, so every member
//! holds the same instance. Updates are materialized by the S5 queue
//! (`app_lane`), only when the room is opened.
//!
//! # Lazy lanes
//!
//! Joining a Space costs nothing for its app rooms: a serving device answers
//! an app room's `ALL` pull with its authority part alone (its pin and
//! access), so its writer lanes come only to a pull that names them. Until
//! this device opens the room ([`ScopedRoomUseCases::app_room_instance`]) it
//! asks for no lanes, objects or lane heads of it
//! ([`app_room_lanes_deferred`]); once opened, an `ALL` pull of the room is
//! followed by a `LANES` pull. The first open marks the room in the
//! device-local store (`webxdc_opened_app_rooms`, kept across restarts) and
//! asks every session of the Space for its lanes at once
//! (`ScopedRoomRepairs::request_lanes`); live sync and the normal rounds go
//! on after. The mark goes when the room is deleted or the Space left.
//!
//! # Moderation
//!
//! A kick or ban stops a member's future writes (their updates lose effect at
//! the lane's standing, as in S5); their past updates stay, like messages. The
//! plan's "remove this member's app updates" range delete needs a signed
//! record of its own and is not built: outside ledger mode a moderator resets
//! the room with a new state epoch instead. In ledger mode nothing removes
//! past updates and a new epoch is refused.

use hub_core::{
    ids::{AccountId, CiphertextBlobHash, RoomChannelId, RoomId, RoomOperationId},
    room_app_controls::{RoomChannelAppFlags, RoomChannelAppSetAction},
    room_channel::RoomChannelName,
    room_permissions::RoomPermissions,
    room_scope::derive_room_scope_id,
    room_scoped_control::{RoomChannelType, RoomScopedControlAction},
    webxdc::{WebxdcSalt, app_room_instance_id},
    webxdc_records::AppCarry,
    wire::WireVersion,
};
use hub_crypto::{DeviceKeyBundle, WebxdcStorageKey};
use hub_room::ScopedRejectReason;
use hub_store::{WebxdcBundleRef, WebxdcInstance, WebxdcPlace};
use std::{collections::BTreeMap, sync::PoisonError};

use super::projection::MessageBodyRead;
use super::{
    ScopedRoomError, ScopedRoomUseCases, authoring, channel_settings::require_live_channel,
    governance, index,
};
use crate::StateInvalidationScope;

/// An app room's current pin, as the room shows it: the app, its version
/// (bundle hash), the state epoch and who pinned it when.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelAppPin {
    pub pin_operation_id: RoomOperationId,
    pub bundle_hash: [u8; 32],
    pub size: u64,
    pub state_epoch: u32,
    /// The room's mode (shared, ledger or host).
    pub flags: RoomChannelAppFlags,
    pub name: String,
    pub icon_hash: Option<[u8; 32]>,
    pub pinned_by: AccountId,
    /// The device that signed the pin: the author of a carry update.
    pub pinned_by_device: hub_core::ids::DeviceId,
    pub pinned_at_ms: u64,
    /// The state the epoch starts from (compaction), when the pin carries one.
    pub carry: Option<AppCarry>,
    /// The key requests to the host are sealed to (ledger and host rooms).
    pub host_key: Option<[u8; 32]>,
    /// Accounts that serve for the pin's author.
    pub delegates: Vec<AccountId>,
    /// The create of the message whose `.xdc` is the bundle; `None` for a pin
    /// that names none (it runs nothing).
    pub bundle_message: Option<RoomOperationId>,
}

/// What [`ScopedRoomUseCases::set_channel_app`] pins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelAppPinRequest {
    /// [`app_bundle_hash`] of the `.xdc` bytes already published in the room.
    pub bundle_hash: [u8; 32],
    /// The create of that published message.
    pub bundle_message: RoomOperationId,
    pub size: u64,
    pub name: String,
    pub icon_hash: Option<[u8; 32]>,
    /// Start empty state (a new epoch) instead of keeping the current one.
    pub reset_state: bool,
    /// The room's mode. It changes only with a new epoch.
    pub flags: RoomChannelAppFlags,
    /// The key requests are sealed to, for a ledger or host room. `None` keeps the current
    /// pin's key; a ledger or host pin without either is refused.
    pub host_key: Option<[u8; 32]>,
    /// Accounts that serve for the pinner (at most four).
    pub delegates: Vec<AccountId>,
    /// Compaction: start the next epoch from this state blob, already published in the
    /// room. Implies a new epoch.
    pub carry: Option<AppCarryRequest>,
}

/// The state blob a compaction pin names: the message whose attachment it is, its BLAKE3
/// and its size.
pub type AppCarryRequest = AppCarry;

/// The hash a pin names for a bundle: BLAKE3 of the `.xdc` bytes, the same
/// function that names an app in a DM or channel message.
pub use hub_core::webxdc::app_bundle_hash;

fn derive(context: &str, room_id: RoomId, channel_id: RoomChannelId, epoch: u32) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key(context);
    hasher.update(room_id.as_bytes());
    hasher.update(channel_id.as_bytes());
    hasher.update(&epoch.to_be_bytes());
    *hasher.finalize().as_bytes()
}

/// The lane key every update of `epoch` in the app room names as its
/// publication's instance create.
#[must_use]
fn app_room_lane_id(room_id: RoomId, channel_id: RoomChannelId, epoch: u32) -> RoomOperationId {
    RoomOperationId::from_bytes(derive(
        "yappers webxdc app room lane v1",
        room_id,
        channel_id,
        epoch,
    ))
}

fn app_room_salt(room_id: RoomId, channel_id: RoomChannelId, epoch: u32) -> WebxdcSalt {
    derive(
        "yappers webxdc app room salt v1",
        room_id,
        channel_id,
        epoch,
    )
}

impl ScopedRoomUseCases {
    /// The app room's current pin, `None` before the first one (or for a
    /// channel that is no app room).
    pub fn channel_app_pin(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
    ) -> Result<Option<ChannelAppPin>, ScopedRoomError> {
        let state = governance::state(&self.app, room_id)?;
        let Some((pin_operation_id, app)) = state.channel_app(channel_id) else {
            return Ok(None);
        };
        let scope = derive_room_scope_id(&authoring::channel_scope(room_id, channel_id))?;
        let operation = self
            .app
            .store()
            .room_scoped_durable_operation(scope, pin_operation_id)?
            .ok_or(ScopedRoomError::AppInstanceNotFound)?;
        Ok(Some(ChannelAppPin {
            pin_operation_id,
            bundle_hash: *app.bundle.as_bytes(),
            size: app.size,
            state_epoch: app.state_epoch,
            flags: app.flags,
            name: app.name.as_str().to_owned(),
            icon_hash: app.icon_hash.map(|icon| *icon.as_bytes()),
            pinned_by: operation.unsigned.id_body.author_account_id,
            pinned_by_device: operation.unsigned.id_body.author_device_id,
            pinned_at_ms: operation.unsigned.id_body.created_at_ms,
            carry: app.ext.carry,
            host_key: app.ext.host_key,
            delegates: app
                .ext
                .delegates
                .as_ref()
                .map(|delegates| delegates.as_slice().to_vec())
                .unwrap_or_default(),
            bundle_message: app.ext.bundle_message,
        }))
    }

    /// Whether the local account may pin apps in `room_id`: `install_app`, or
    /// `manage_space`, which implies it.
    pub fn can_install_app(&self, room_id: RoomId) -> Result<bool, ScopedRoomError> {
        let account_id = self.local_account_authority(room_id)?.account_id();
        let state = governance::state(&self.app, room_id)?;
        Ok(state.permission_of(account_id).is_some_and(|held| {
            held.contains(RoomPermissions::INSTALL_APP)
                || held.contains(RoomPermissions::MANAGE_SPACE)
        }))
    }

    /// Pins `request`'s bundle to the app room `channel_id`
    /// (`CHANNEL_APP_SET`): the current state epoch, or the next one when
    /// `reset_state`. Refused before anything is signed without
    /// `install_app` (`InstallAppPermissionDenied`), outside an app room
    /// (`NotAnAppChannel`), without access to the room, and for a new epoch
    /// while the current pin is in ledger mode (`LedgerModeEpochDenied`).
    /// The bundle must already be published in the room.
    pub fn set_channel_app(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        request: &ChannelAppPinRequest,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let name = request.name.trim();
        let name = RoomChannelName::new(name.to_owned())
            .ok()
            .filter(|name| {
                !name.as_str().is_empty() && !name.as_str().chars().any(char::is_control)
            })
            .ok_or(ScopedRoomError::InvalidAppUpdate)?;
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        require_live_channel(&state, channel_id)?;
        if state.channel_type(channel_id) != Some(RoomChannelType::APP) {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::NotAnAppChannel,
            ));
        }
        let installs = state.permission_of(account_id).is_some_and(|held| {
            held.contains(RoomPermissions::INSTALL_APP)
                || held.contains(RoomPermissions::MANAGE_SPACE)
        });
        if !installs {
            return Err(ScopedRoomError::Rejected(
                ScopedRejectReason::InstallAppPermissionDenied,
            ));
        }
        if state.channel_access(account_id, channel_id).is_none() {
            return Err(ScopedRoomError::NoChannelAccess {
                room_id,
                channel_id,
                account_id,
            });
        }
        // A bundle the host never reads is refused before anything is signed.
        if request.size > crate::webxdc::MAX_BUNDLE_BYTES {
            return Err(ScopedRoomError::AppBundleTooLarge);
        }
        let current = state.channel_app(channel_id).map(|(_, app)| app);
        let state_epoch = match current {
            None => 1,
            Some(app) if request.reset_state || request.carry.is_some() => app
                .state_epoch
                .checked_add(1)
                .ok_or(ScopedRoomError::InvalidAppUpdate)?,
            Some(app) => app.state_epoch,
        };
        // A ledger or host pin names a host key: the one asked for, else the current pin's,
        // else a fresh one this device generates and keeps sealed in its own store (the
        // host-key records hand it to the authority's other devices).
        let host_key = if request.flags.has_authority() {
            match request
                .host_key
                .or_else(|| current.and_then(|app| app.ext.host_key))
            {
                Some(key) => Some(key),
                None => {
                    let secret = hub_crypto::AppHostSecret::generate(&mut hub_crypto::OsEntropy)?;
                    self.app.store().webxdc_state().put_host_key(
                        &WebxdcStorageKey::for_device(device),
                        account_id,
                        &secret,
                    )?;
                    Some(secret.public_key())
                }
            }
        } else {
            None
        };
        let action = RoomChannelAppSetAction {
            version: WireVersion::new(),
            bundle: CiphertextBlobHash::from_bytes(request.bundle_hash),
            size: request.size,
            state_epoch,
            flags: request.flags,
            name,
            icon_hash: request.icon_hash.map(CiphertextBlobHash::from_bytes),
            ext: hub_core::room_app_controls::RoomChannelAppSetExt {
                bundle_message: Some(request.bundle_message),
                carry: request.carry,
                host_key,
                delegates: (!request.delegates.is_empty())
                    .then(|| hub_core::bounded::BoundedVec::new(request.delegates.clone()))
                    .transpose()
                    .map_err(|_| ScopedRoomError::InvalidAppUpdate)?,
                ..Default::default()
            },
        };
        action
            .validate_shape()
            .map_err(|_| ScopedRoomError::InvalidAppUpdate)?;
        // The fold's own rule, before anything is signed (HUNT-apps-7/10/11): a ledger epoch
        // never ends, and ledger mode changes only with a new epoch.
        if let Some(reason) =
            current.and_then(|current| hub_room::app_pin_refusal(current, &action))
        {
            return Err(ScopedRoomError::Rejected(reason));
        }
        let control = RoomScopedControlAction::channel_app_set(&action)?;
        let operation = governance::sign(
            &self.app,
            device,
            authoring::channel_scope(room_id, channel_id),
            &local_authority,
            &control,
            &[],
            now_ms,
        )?;
        let operation_id = operation.unsigned.operation_id;
        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        self.commit_one(
            room_id,
            operation,
            Vec::new(),
            &authorities,
            vec![
                StateInvalidationScope::Space { room_id },
                StateInvalidationScope::SpaceChannel {
                    room_id,
                    channel_id,
                },
            ],
        )?;
        Ok(operation_id)
    }

    /// The app room's instance for its current pin, as this device holds
    /// it: written (or upgraded in place, keeping state within one epoch) the
    /// first time the pin is seen with its bundle message here. `None` before
    /// the first pin, or while the pinned bundle's message has not arrived.
    /// A row of an earlier epoch is dropped with its queue.
    pub fn app_room_instance(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        now_ms: u64,
    ) -> Result<Option<WebxdcInstance>, ScopedRoomError> {
        let account = self.local_account_authority(room_id)?.account_id();
        // Opening the room is what makes sync pull its lanes (see "Lazy lanes"): the first
        // open asks the Space's sessions for them now, not at the next anti-entropy round.
        let webxdc = self.app.store().webxdc_state();
        if !webxdc.app_room_opened(room_id, channel_id)? {
            webxdc.mark_app_room_opened(room_id, channel_id)?;
            self.app
                .scoped_room_runtime
                .repairs()
                .request_lanes(room_id, index::channel_topic(room_id, channel_id)?);
        }
        let webxdc = self.app.store().webxdc_state();
        let Some(pin) = self.channel_app_pin(room_id, channel_id)? else {
            self.drop_app_room_epochs(account, room_id, channel_id, None)?;
            return Ok(None);
        };
        let instance = app_room_instance_id(room_id, channel_id, pin.state_epoch);
        // A moderator deleting the pinned bundle's message stops the app on every member, the
        // ones that already opened it included (unproven item, hunt 2026-11-21).
        let Some((bundle_create, bundle)) =
            self.pinned_bundle(device, room_id, channel_id, &pin)?
        else {
            return Ok(None);
        };
        if let Some(held) = webxdc.instance(account, &instance)?
            && matches!(held.place, WebxdcPlace::AppRoom { pin_operation_id, .. }
                if pin_operation_id == pin.pin_operation_id)
        {
            return Ok(Some(held));
        }
        let lane_id = app_room_lane_id(room_id, channel_id, pin.state_epoch);
        let record = WebxdcInstance {
            account,
            instance,
            created_by: pin.pinned_by,
            place: WebxdcPlace::AppRoom {
                room_id,
                channel_id,
                state_epoch: pin.state_epoch,
                lane_id,
                pin_operation_id: pin.pin_operation_id,
                bundle_hash: pin.bundle_hash,
                bundle_create,
                bundle_origin: bundle.origin_operation_id,
            },
            salt: app_room_salt(room_id, channel_id, pin.state_epoch),
            manifest_name: pin.name.clone(),
            icon_hash: pin.icon_hash,
            bundle_hash: pin.bundle_hash,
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
            created_at_ms: now_ms,
            mode: hub_store::WebxdcMode {
                carry: pin.carry.map(|carry| hub_store::WebxdcCarry {
                    source: hub_store::WebxdcCarrySource::Message {
                        message: carry.message,
                    },
                    hash: carry.hash,
                    size: carry.size,
                    author_account: pin.pinned_by,
                    author_device: pin.pinned_by_device,
                    applied: false,
                }),
                ..hub_store::WebxdcMode::of(pin.flags, pin.host_key)
            },
        };
        let (held, fresh) =
            webxdc.put_app_room_instance(&WebxdcStorageKey::for_device(device), &record)?;
        self.drop_app_room_epochs(account, room_id, channel_id, Some(lane_id))?;
        // Review 5.8: a fresh row (a first open, a rebuilt row) gets every update the
        // device stores for its epoch back.
        if fresh {
            index::requeue_app_updates(self.app.store(), room_id, lane_id)?;
        }
        Ok(Some(held))
    }

    /// Whether `record`, an app room instance, still follows the room's
    /// current pin's epoch.
    pub(super) fn app_room_epoch_is_current(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        state_epoch: u32,
    ) -> Result<bool, ScopedRoomError> {
        let state = governance::state(&self.app, room_id)?;
        Ok(!state.is_channel_archived(channel_id)
            && state
                .channel_app(channel_id)
                .is_some_and(|(_, app)| app.state_epoch == state_epoch))
    }

    /// Forgets every app room row of `channel_id` this device holds for
    /// `account` except the one of `keep`, and drops their update queues. Only
    /// a row of an earlier epoch (or of a room without a pin) is ever another
    /// one: the epoch never moves back (HUNT-apps-7), so a dropped epoch never
    /// comes back.
    fn drop_app_room_epochs(
        &self,
        account: AccountId,
        room_id: RoomId,
        channel_id: RoomChannelId,
        keep: Option<RoomOperationId>,
    ) -> Result<(), ScopedRoomError> {
        let webxdc = self.app.store().webxdc_state();
        for held in webxdc.instances(account)? {
            let WebxdcPlace::AppRoom {
                room_id: held_room,
                channel_id: held_channel,
                lane_id,
                ..
            } = held.place
            else {
                continue;
            };
            if held_room != room_id || held_channel != channel_id || Some(lane_id) == keep {
                continue;
            }
            webxdc.forget_instance(account, &held.instance)?;
            index::drop_app_update_queue(self.app.store(), room_id, lane_id)?;
        }
        Ok(())
    }

    /// The message the pin names and its `.xdc` attachment: `None` while the
    /// message is not here (or not shown), when the pin names none, or when it
    /// carries no `.xdc`. Its bytes are checked against the pin's hash when the
    /// bundle is read.
    fn pinned_bundle(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        pin: &ChannelAppPin,
    ) -> Result<
        Option<(
            RoomOperationId,
            hub_core::channel_message_payload::ChannelMessageAttachmentReference,
        )>,
        ScopedRoomError,
    > {
        let Some(create_operation_id) = pin.bundle_message else {
            return Ok(None);
        };
        let Some(message) = self.resolve_message(room_id, channel_id, create_operation_id)? else {
            return Ok(None);
        };
        if message.deleted {
            return Ok(None);
        }
        let MessageBodyRead::Opened(body) =
            self.open_message_body(device, room_id, channel_id, &message.create)?
        else {
            return Ok(None);
        };
        Ok(body
            .payload
            .attachments
            .as_slice()
            .iter()
            .find(|file| {
                file.file_name
                    .as_str()
                    .to_ascii_lowercase()
                    .ends_with(".xdc")
            })
            .map(|bundle| (create_operation_id, bundle.clone())))
    }
}

/// Webxdc S6r2: whether sync leaves `channel_id`'s writer lanes alone for now:
/// it is an app room this device has not opened, or one deleted since (see
/// the module's "Lazy lanes").
pub(super) fn app_room_lanes_deferred(
    app: &std::sync::Arc<crate::HubApp>,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Result<bool, ScopedRoomError> {
    let state = governance::state(app, room_id)?;
    if state.channel_type(channel_id) != Some(RoomChannelType::APP) {
        return Ok(false);
    }
    let webxdc = app.store().webxdc_state();
    let opened = webxdc.app_room_opened(room_id, channel_id)?;
    // A deleted room's mark goes the first time sync looks at it.
    if opened && state.is_channel_archived(channel_id) {
        webxdc.forget_app_rooms_opened(room_id, Some(channel_id))?;
        return Ok(true);
    }
    Ok(!opened)
}

/// What sync does with the writer lanes of a channel topic (webxdc S6r2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TopicLanes {
    /// A channel that is no app room: its lanes are pulled as ever.
    Pull,
    /// An app room this device opened: its lanes are pulled by name (`LANES`).
    OpenedAppRoom,
    /// An app room this device has not opened ([`app_room_lanes_deferred`]).
    Defer,
    /// No channel this device knows yet: its kind is learned from its authority part.
    Unknown,
}

/// [`TopicLanes`] for the sync topic `topic` of `room_id`, by the Space's state.
pub(super) fn topic_lanes(
    app: &std::sync::Arc<crate::HubApp>,
    room_id: RoomId,
    topic: hub_core::ids::RoomScopeId,
) -> Result<TopicLanes, ScopedRoomError> {
    let state = governance::state(app, room_id)?;
    for (channel_id, _) in state.channels() {
        if index::channel_topic(room_id, channel_id)? == topic {
            return Ok(
                if state.channel_type(channel_id) != Some(RoomChannelType::APP) {
                    TopicLanes::Pull
                } else if app_room_lanes_deferred(app, room_id, channel_id)? {
                    TopicLanes::Defer
                } else {
                    TopicLanes::OpenedAppRoom
                },
            );
        }
    }
    Ok(TopicLanes::Unknown)
}

/// Whether the sync topic `topic` is an app room whose lanes wait
/// ([`TopicLanes::Defer`]).
pub(super) fn app_room_topic_deferred(
    app: &std::sync::Arc<crate::HubApp>,
    room_id: RoomId,
    topic: hub_core::ids::RoomScopeId,
) -> Result<bool, ScopedRoomError> {
    Ok(topic_lanes(app, room_id, topic)? == TopicLanes::Defer)
}

/// Whether the sync topic `topic` of `room_id` is an app room's, opened here
/// or not: a serving device answers its `ALL` with the authority part alone.
pub(super) fn is_app_room_topic(
    app: &std::sync::Arc<crate::HubApp>,
    room_id: RoomId,
    topic: hub_core::ids::RoomScopeId,
) -> Result<bool, ScopedRoomError> {
    Ok(matches!(
        topic_lanes(app, room_id, topic)?,
        TopicLanes::Defer | TopicLanes::OpenedAppRoom
    ))
}
