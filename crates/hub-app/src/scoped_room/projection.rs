//! Scoped message projection and query use cases (ADR 0055 plan slice S7,
//! first half): read-only views over already-admitted scoped state --
//! Spaces, channels and channel messages -- built on the exact store reads
//! [`super::authoring`] already exposes and the same S3 reducer
//! ([`hub_room::reduce_scoped_space`]) [`super`]'s authoring paths fold
//! before authorizing a new operation. Nothing here authors, signs or
//! commits anything.
//!
//! # Message ordering and paging (G9)
//!
//! [`ScopedRoomUseCases::messages`] orders a channel's admitted `MESSAGE`
//! operations, across every author's writer lane, by
//! `(created_at_ms, operation_id)` ascending -- G9's own display order, with
//! `operation_id` as the tie-break clocks give no authority over. Pages are
//! served newest-first and bounded by [`MAX_SCOPED_MESSAGE_PAGE_MESSAGES`];
//! [`ScopedMessagePageRequest::before`] resumes strictly before a previous
//! page's oldest message.
//!
//! # Pending content, not errors
//!
//! A message's own operation (author, timestamp, message identity) is
//! always visible once the operation itself is admitted: the identity
//! (including the nonce) travels inside the operation's own
//! `MESSAGE_CREATED` publication, never only inside the (possibly
//! not-yet-arrived) encrypted object. Content resolution can still be
//! incomplete -- the encrypted channel object has not arrived yet, or this
//! device's own detached key grant has not -- and [`ScopedMessageContent`]
//! reports exactly that ([`ScopedMessageContent::ContentPending`] /
//! [`ScopedMessageContent::KeyPending`]) rather than treating either as an
//! error or silently dropping the message from the page.
//!
//! # Room/channel discovery
//!
//! [`ScopedRoomUseCases::list_spaces`] and [`ScopedRoomUseCases::channels`]
//! discover which rooms/channels this store has local state for through
//! [`hub_store::Store::room_scoped_known_rooms`] /
//! [`hub_store::Store::room_scoped_known_scopes`] -- durable, per-store reads
//! over the same `ROOM_SCOPED_ADMISSION_SCOPES` registry
//! [`hub_store::Store::commit_room_scoped_admission`] already populates as a
//! side effect of admitting anything for a scope. A channel's ID is read
//! back out of its `CHANNEL_AUTHORITY`-kind known scope. Every summary this
//! module returns is still re-derived fresh from the reducer on top of that
//! discovery, never trusted on its own: a room the local account is not a
//! member of, or a channel the reducer does not confirm exists, is silently
//! omitted rather than reported as a foreign or empty entry (see the
//! per-method docs).

use hub_core::{
    channel_key_epoch::derive_channel_key_epoch_id,
    channel_object::{derive_channel_object_commitment_digest, derive_room_scoped_message_id},
    channel_publication::{ChannelObjectPublication, ChannelPublicationKind},
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomMessageId, RoomOperationId},
    room::RoomName,
    room_channel::RoomChannelName,
    room_operation::RoomOperationKind,
    room_scope::RoomScopeKind,
    room_scoped_operation::{RoomScopedOperationIdBody, SignedRoomScopedOperation},
};
use hub_crypto::DeviceKeyBundle;
use hub_store::Store;

use super::{ScopedRoomError, ScopedRoomUseCases, authoring};

/// Bounds one [`ScopedRoomUseCases::messages`] page, matching the legacy
/// room projection's own `MAX_ROOM_HISTORY_PAGE_MESSAGES` order of
/// magnitude ([`hub_room`]/`hub-app::rooms`). A request naming a larger
/// `limit` is silently clamped down to this, never rejected.
pub const MAX_SCOPED_MESSAGE_PAGE_MESSAGES: usize = 100;

/// A locally known Space, summarised for a room list: room ID, display name,
/// owner (when the genesis is admitted), and whether the local account is
/// the owner or a member. `channel_count` counts only channels the reducer's
/// own fold could confirm exist, never the raw count of known
/// `CHANNEL_AUTHORITY` scopes discovery found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedSpaceSummary {
    pub room_id: RoomId,
    pub name: RoomName,
    pub owner_account_id: Option<AccountId>,
    pub is_owner: bool,
    pub is_member: bool,
    pub channel_count: usize,
}

/// A locally known channel within one Space, summarised for a channel list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedChannelSummary {
    pub channel_id: RoomChannelId,
    pub name: RoomChannelName,
    /// Whether the local account currently holds a `CHANNEL_ACCESS_GRANTED`
    /// for this channel.
    pub has_access: bool,
}

/// Opaque resume position for [`ScopedRoomUseCases::messages`] paging: the
/// `(created_at_ms, operation_id)` key (G9) of the oldest message already
/// delivered. Round-trip only -- construct nothing directly; pass back
/// exactly what a previous [`ScopedMessagePage::next_cursor`] returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedMessageCursor {
    created_at_ms: u64,
    operation_id: RoomOperationId,
}

/// One [`ScopedRoomUseCases::messages`] page request. `before: None` asks
/// for the newest page; `limit` is clamped into
/// `1..=MAX_SCOPED_MESSAGE_PAGE_MESSAGES` (a request for `0` becomes `1`,
/// never the maximum, so an accidental default cannot silently widen into a
/// full page).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedMessagePageRequest {
    pub before: Option<ScopedMessageCursor>,
    pub limit: usize,
}

/// A message's resolved content, or exactly why it is not resolved yet.
/// Neither pending state is an error: the message's own operation (and so
/// its identity, author and timestamp) is already known either way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScopedMessageContent {
    /// The encrypted channel object and this device's own detached key
    /// grant were both present locally, and decrypted successfully.
    Text(String),
    /// The channel object is durable locally, but this device has no
    /// detached key grant for it yet (or the author's current device
    /// manifest -- needed to verify the grant's signature -- has not been
    /// registered locally; see [`super::ScopedRoomUseCases::resolve_authority`]
    /// via [`super::ScopedRoomUseCases::register_account_authority`]).
    KeyPending,
    /// The encrypted channel object itself has not arrived locally yet.
    ContentPending,
}

/// One projected scoped message. Mirrors the fields of
/// [`hub_room::RoomMessageView`] that this slice's data model actually has:
/// edits, deletes, reactions, pins, mentions, attachments and thread parents
/// are all deferred (M04/M05/M07/M10 per the plan) and simply do not exist
/// as scoped operations yet, so unlike `RoomMessageView` this view carries no
/// placeholder fields for them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedMessageView {
    pub message_id: RoomMessageId,
    pub create_operation_id: RoomOperationId,
    pub author_account_id: AccountId,
    pub author_device_id: DeviceId,
    pub created_at_ms: u64,
    pub content: ScopedMessageContent,
}

/// One [`ScopedRoomUseCases::messages`] page: newest-first, bounded by
/// [`MAX_SCOPED_MESSAGE_PAGE_MESSAGES`]. `next_cursor` is `Some` iff strictly
/// older messages remain locally.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedMessagePage {
    pub room_id: RoomId,
    pub channel_id: RoomChannelId,
    pub messages: Vec<ScopedMessageView>,
    pub next_cursor: Option<ScopedMessageCursor>,
}

/// Typed errors specific to this module's query methods.
/// [`super::ScopedRoomError`] already models every store/authorization/crypto
/// failure this module's reads can hit; this only adds the handful of
/// projection-only failure shapes that error does not (and, per the S7
/// brief, must not) cover.
#[derive(Debug, thiserror::Error)]
pub enum ScopedProjectionError {
    #[error(transparent)]
    Room(#[from] ScopedRoomError),
    #[error(transparent)]
    Publication(#[from] hub_core::channel_publication::ChannelPublicationError),
    /// An admitted `MESSAGE` operation's publication carried no message
    /// identity. Unreachable for any operation `authorize_scoped_operation`
    /// actually admitted (`decode_scoped_channel_publication`'s own shape
    /// validation requires one for a `WRITER_LANE`-scope `MESSAGE_REVISION`
    /// object), kept as a typed refusal rather than a panic or a silent skip
    /// in case that invariant is ever violated by a future change.
    #[error("admitted message operation carries no message identity")]
    MissingMessageIdentity,
    /// The decrypted channel object did not decode as UTF-8 text. Cannot
    /// happen for content this slice itself ever writes
    /// (`ScopedRoomUseCases::send_text` always encrypts `str::as_bytes`),
    /// only for a corrupt or foreign-written object.
    #[error("message content is not valid UTF-8 text")]
    InvalidMessageText,
}

impl ScopedRoomUseCases {
    /// Every Space this store has locally admitted anything for
    /// ([`hub_store::Store::room_scoped_known_rooms`]) that the local
    /// account currently owns or is a member of. A known room this store
    /// never actually admitted a genesis for (its own scope was registered
    /// only by, say, a channel object or key grant that arrived out of
    /// order), or one the local account is not a member of, is silently
    /// omitted rather than reported as an empty/foreign entry.
    pub fn list_spaces(&self) -> Result<Vec<ScopedSpaceSummary>, ScopedProjectionError> {
        let store = self.app.store();
        let local_account_id = self.local_account_id()?;
        let room_ids = store
            .room_scoped_known_rooms()
            .map_err(ScopedRoomError::from)?;
        let mut summaries = Vec::new();
        for room_id in room_ids {
            let channel_ids = known_channel_ids(store, room_id)?;
            let mut scopes = vec![authoring::space_scope(room_id)];
            scopes.extend(
                channel_ids
                    .iter()
                    .map(|channel_id| authoring::channel_scope(room_id, *channel_id)),
            );
            let state = authoring::fetch_state(store, room_id, &scopes)?;
            let Some(name) = state.name() else {
                continue;
            };
            if !state.is_member(local_account_id) {
                continue;
            }
            let owner_account_id = state.owner_account_id();
            let channel_count = channel_ids
                .iter()
                .filter(|channel_id| state.channel(**channel_id).is_some())
                .count();
            summaries.push(ScopedSpaceSummary {
                room_id,
                name: name.clone(),
                owner_account_id,
                is_owner: owner_account_id == Some(local_account_id),
                is_member: true,
                channel_count,
            });
        }
        Ok(summaries)
    }

    /// Every channel of `room_id` this store has locally admitted a
    /// `CHANNEL_AUTHORITY` scope for
    /// ([`hub_store::Store::room_scoped_known_scopes`]) that the reducer's
    /// own fold confirms actually exists, with whether the local account
    /// currently holds access to each.
    pub fn channels(
        &self,
        room_id: RoomId,
    ) -> Result<Vec<ScopedChannelSummary>, ScopedProjectionError> {
        let store = self.app.store();
        let local_account_id = self.local_account_id()?;
        let channel_ids = known_channel_ids(store, room_id)?;
        let mut scopes = vec![authoring::space_scope(room_id)];
        scopes.extend(
            channel_ids
                .iter()
                .map(|channel_id| authoring::channel_scope(room_id, *channel_id)),
        );
        let state = authoring::fetch_state(store, room_id, &scopes)?;
        let mut summaries = Vec::new();
        for channel_id in channel_ids {
            let Some(channel) = state.channel(channel_id) else {
                continue;
            };
            summaries.push(ScopedChannelSummary {
                channel_id,
                name: channel.name.clone(),
                has_access: state
                    .channel_access_grant(channel_id, local_account_id)
                    .is_some(),
            });
        }
        Ok(summaries)
    }

    /// One newest-first page of `channel_id`'s admitted text messages, from
    /// every author's writer lane, ordered by `(created_at_ms, operation_id)`
    /// (G9). Fails with [`ScopedRoomError::NoChannelAccess`] (wrapped in
    /// [`ScopedProjectionError::Room`]) if the local account holds no
    /// current `CHANNEL_ACCESS_GRANTED` for this channel -- the same typed
    /// refusal [`super::ScopedRoomUseCases::send_text`] and
    /// [`super::ScopedRoomUseCases::ensure_writer_lane`] already use for the
    /// same condition, rather than a silently empty page.
    pub fn messages(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        page: ScopedMessagePageRequest,
    ) -> Result<ScopedMessagePage, ScopedProjectionError> {
        let store = self.app.store();
        let local_account_id = self.local_account_id()?;

        let space_scope = authoring::space_scope(room_id);
        let channel_scope = authoring::channel_scope(room_id, channel_id);
        let state = authoring::fetch_state(store, room_id, &[space_scope, channel_scope])?;
        if state
            .channel_access_grant(channel_id, local_account_id)
            .is_none()
        {
            return Err(ScopedRoomError::NoChannelAccess {
                room_id,
                channel_id,
                account_id: local_account_id,
            }
            .into());
        }

        let member_accounts = authoring::channel_member_accounts(store, room_id, channel_id)?;
        let mut ascending: Vec<SignedRoomScopedOperation> = Vec::new();
        for account_id in member_accounts {
            let Some(grant_id) = state.channel_access_grant(channel_id, account_id) else {
                continue;
            };
            let writer_scope = authoring::writer_scope(room_id, channel_id, account_id, grant_id);
            for operation in authoring::fetch_scope_operations(store, writer_scope)? {
                if operation.unsigned.id_body.operation_kind == RoomOperationKind::MESSAGE {
                    ascending.push(operation);
                }
            }
        }
        ascending.sort_by_key(message_cursor_key);

        let limit = page.limit.clamp(1, MAX_SCOPED_MESSAGE_PAGE_MESSAGES);
        let cutoff = match page.before {
            None => ascending.len(),
            Some(cursor) => ascending.partition_point(|operation| {
                message_cursor_key(operation) < (cursor.created_at_ms, cursor.operation_id)
            }),
        };
        let window = &ascending[..cutoff];
        let start = window.len().saturating_sub(limit);
        let next_cursor = if start > 0 {
            let (created_at_ms, operation_id) = message_cursor_key(&window[start]);
            Some(ScopedMessageCursor {
                created_at_ms,
                operation_id,
            })
        } else {
            None
        };

        let mut messages = Vec::with_capacity(window.len() - start);
        for operation in window[start..].iter().rev() {
            messages.push(self.open_scoped_message_view(device, room_id, operation)?);
        }

        Ok(ScopedMessagePage {
            room_id,
            channel_id,
            messages,
            next_cursor,
        })
    }

    fn local_account_id(&self) -> Result<AccountId, ScopedRoomError> {
        Ok(self
            .app
            .store()
            .local_identity()?
            .ok_or(ScopedRoomError::AccountNotInitialized)?
            .account_id())
    }

    fn open_scoped_message_view(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        operation: &SignedRoomScopedOperation,
    ) -> Result<ScopedMessageView, ScopedProjectionError> {
        let body = &operation.unsigned.id_body;
        let publication =
            hub_core::channel_publication::decode_scoped_channel_publication(operation)?;
        let message_id_body = publication
            .commitment
            .identity
            .message
            .ok_or(ScopedProjectionError::MissingMessageIdentity)?;
        let message_id =
            derive_room_scoped_message_id(&message_id_body).map_err(ScopedRoomError::from)?;
        let content = self.open_scoped_message_content(device, room_id, body, &publication)?;
        Ok(ScopedMessageView {
            message_id,
            create_operation_id: operation.unsigned.operation_id,
            author_account_id: body.author_account_id,
            author_device_id: body.author_device_id,
            created_at_ms: body.created_at_ms,
            content,
        })
    }

    /// Resolves one message's content, treating every kind of missing
    /// evidence (channel object, admitted epoch, or this device's own
    /// epoch key) as [`ScopedMessageContent::KeyPending`]/
    /// [`ScopedMessageContent::ContentPending`] rather than a hard error --
    /// only a genuine decode/crypto failure on evidence that *is* present
    /// propagates as [`ScopedProjectionError`].
    ///
    /// ADR 0055 owner decision 20: a message's content key is derived from
    /// its channel's epoch key plus its own identity
    /// ([`hub_crypto::open_channel_object_with_epoch`]), never sealed per
    /// message. A message carries no explicit epoch id of its own (see the
    /// K2b report's protocol-visible decision on this): this slice resolves
    /// a message's epoch as its channel's *current* one, which is exactly
    /// correct as long as nothing ever rotates a channel's epoch -- true
    /// for every path this slice's own authoring builds. A future slice
    /// that adds rotation must bind the epoch id into the message's own
    /// identity or publication first, or an older message would resolve
    /// against the wrong (newer) epoch key here.
    fn open_scoped_message_content(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        body: &RoomScopedOperationIdBody,
        publication: &ChannelObjectPublication,
    ) -> Result<ScopedMessageContent, ScopedProjectionError> {
        if publication.kind != ChannelPublicationKind::MESSAGE_CREATED {
            // Edits are M07/M10; no admitted operation is any other kind
            // today (see `hub_room::scoped_space::authorize_message`), but a
            // future edit publication should not be misread as fresh text.
            return Ok(ScopedMessageContent::ContentPending);
        }

        let store = self.app.store();
        let object_id = derive_channel_object_commitment_digest(&publication.commitment)
            .map_err(ScopedRoomError::from)?;
        let Some(object) = store
            .room_scoped_object(object_id)
            .map_err(ScopedRoomError::from)?
        else {
            return Ok(ScopedMessageContent::ContentPending);
        };

        let Some(channel_id) = body.scope.channel_id else {
            // Never reachable for an admitted `MESSAGE` (its `WRITER_LANE`
            // scope always carries one), kept total rather than panicking.
            return Ok(ScopedMessageContent::KeyPending);
        };
        let space_scope = authoring::space_scope(room_id);
        let channel_scope = authoring::channel_scope(room_id, channel_id);
        let state = authoring::fetch_state(store, room_id, &[space_scope, channel_scope])?;
        let Some(epoch) = state.channel_key_epoch(channel_id) else {
            return Ok(ScopedMessageContent::KeyPending);
        };
        let epoch_id =
            derive_channel_key_epoch_id(&epoch.epoch_id_body).map_err(ScopedRoomError::from)?;
        let Some(epoch_key) = self.resolve_channel_epoch_key(room_id, device, epoch_id)? else {
            return Ok(ScopedMessageContent::KeyPending);
        };

        let plaintext = hub_crypto::open_channel_object_with_epoch(
            &epoch_key,
            &publication.commitment,
            &object.ciphertext,
        )
        .map_err(ScopedRoomError::from)?;
        let text =
            String::from_utf8(plaintext).map_err(|_| ScopedProjectionError::InvalidMessageText)?;
        Ok(ScopedMessageContent::Text(text))
    }
}

/// The channel IDs of every `CHANNEL_AUTHORITY`-kind scope
/// [`hub_store::Store::room_scoped_known_scopes`] has recorded for
/// `room_id`. A scope of that kind always carries a `channel_id` (the S1
/// carrier that registers it, `CHANNEL_CREATED`, has no other shape), so
/// this never silently drops a channel for lacking one; it exists only to
/// turn `room_scoped_known_scopes`'s general scope listing into exactly the
/// IDs [`ScopedRoomUseCases::list_spaces`] and [`ScopedRoomUseCases::channels`]
/// need to fold state for.
///
/// `pub(super)`: `super::sync` (ADR 0055 plan slice S11b1) reuses this exact
/// discovery to build its own G12 visibility filter over every locally known
/// channel, rather than re-deriving the same registry scan.
pub(super) fn known_channel_ids(
    store: &Store,
    room_id: RoomId,
) -> Result<Vec<RoomChannelId>, ScopedRoomError> {
    let scopes = store.room_scoped_known_scopes(room_id)?;
    Ok(scopes
        .into_iter()
        .filter(|scope| scope.kind == RoomScopeKind::CHANNEL_AUTHORITY)
        .filter_map(|scope| scope.channel_id)
        .collect())
}

fn message_cursor_key(operation: &SignedRoomScopedOperation) -> (u64, RoomOperationId) {
    (
        operation.unsigned.id_body.created_at_ms,
        operation.unsigned.operation_id,
    )
}
