//! Authors a message with attachments (ADR 0055 plan slice S23b2, owner
//! decision 21): the local path only -- an attachment's own author encrypts
//! it, imports and pins its ciphertext, and publishes it alongside a
//! referencing message, all on this one device. Transfer to another device
//! (fetching a blob over a scoped session, or serving one to a peer) is a
//! later slice (S23c); nothing here opens a network connection.
//!
//! [`ScopedRoomUseCases::send_with_attachments`] sits next to
//! [`super::ScopedRoomUseCases::send_text`], following that method's own
//! shape wherever an attachment does not change it (channel access, epoch
//! key resolution, writer-lane author stepping, the final commit). ADR 0055
//! plan slice S23d splits it in two, the way the legacy path's own stage
//! and signed commit are already split:
//! [`ScopedRoomUseCases::stage_attachments`] does the slow, unsigned custody
//! work and [`ScopedRoomUseCases::commit_staged_attachments`] signs and
//! commits, so a caller that serializes its writes behind a lock of its own
//! (the desktop's operation lock) holds that lock only for the commit;
//! `send_with_attachments` runs the two back to back. The stage takes the
//! blob store as a parameter, so [`crate::HubApp`] itself gains no
//! dependency on it or on the account network runtime that owns one
//! (`crate::AccountNetworkRuntime`/`crate::AccountContentRuntimeConfig::blobs`).
//!
//! # Order and failure
//!
//! The stage encrypts, hashes, imports and pins every attachment's
//! ciphertext and durably owns it in `hub_store`'s physical-blob ledger
//! (`hub_store::PhysicalBlobOwnerKind::ScopedAttachment`), signing nothing
//! of its own and taking the room lock only for the send path's rotation
//! hook (ADR 0055 plan slice S32: `super::epoch_rotation`), which may give
//! the channel a new epoch before anything is encrypted. The commit then
//! takes the room lock, runs that hook again, re-checks that the writer
//! lane and the channel epoch the stage used are still current, and
//! authors and commits every attachment's own `ATTACHMENT` origin
//! publication -- bound to that epoch, like the message -- *before* the
//! `MESSAGE_CREATED` that references it, one at a time, each committed
//! operation's own id feeding the next attachment's causal predecessor.
//! If any later step fails --
//! another attachment's encryption, the commit's re-check, an origin's own
//! admission, or the final message's admission -- every ciphertext already
//! staged stays pinned and owned, and every origin already committed stays
//! exactly that: a fully admitted, otherwise ordinary `ATTACHMENT`
//! publication that no message happens to reference yet. A staged value
//! dropped without a commit leaves its ciphertexts the same way. Nothing
//! rolls any of it back, and nothing unpins or disowns a ciphertext blob
//! either: this slice never removes a `PhysicalBlobOwnerKind::ScopedAttachment`
//! row or its matching pin, so an orphaned blob simply stays pinned forever,
//! a known leak left for ADR 0055 plan slice S23c (or a later GC pass) to
//! reclaim once something can decide an origin is truly unreferenced -- see
//! [`ScopedRoomError`] for exactly which step failing produces which typed
//! error.
//!
//! # Blocking work off the executor
//!
//! Encrypting and hashing a source file is heavy synchronous I/O -- S14
//! measured what blocking store/content work does to a shared async
//! runtime if it runs inline. Every attachment's encrypt-then-hash step in
//! the stage runs inside [`BlockingContentTask::spawn`] (the same executor-
//! isolation primitive `crate::space_attachment_open`'s own decrypt/verify/
//! publish phases already use), on the blocking thread pool, never on the
//! calling task; only the already-encrypted result crosses back. The
//! import/pin call itself is `hub_net::FilesystemBlobStore`'s own async
//! API, already off the async executor's own compute path by construction
//! (it awaits Iroh Blobs' own actor, not blocking a worker thread). The
//! commit does none of this work: it is a plain synchronous call that only
//! signs, admits and commits.
//!
//! # Custody key
//!
//! Each attachment's ciphertext is imported and pinned keyed by its own
//! [`hub_core::ids::ContentId`] (see
//! [`hub_store::PhysicalBlobOwnerKind::ScopedAttachment`]'s own doc comment
//! for the full justification): that id is deterministically computable
//! from the attachment's [`ChannelObjectIdentity`] the moment it is built,
//! before any writer-lane author sequence exists for it -- unlike the
//! `ATTACHMENT` origin's own operation id, which only exists once the room
//! lock has assigned one. Keying custody by content ID instead is what lets
//! the stage do every attachment's encrypt/import/pin work before the room
//! lock is ever taken, with no async work of any kind -- and so no lock
//! held across an `.await` -- needed once the commit holds it.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, PoisonError},
};

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    channel_message_payload::{
        CHANNEL_MESSAGE_ATTACHMENT_REFS, ChannelMessageAttachmentReference, ChannelMessageBody,
        ChannelMessagePayload, ChannelMessageText,
    },
    channel_object::{
        ChannelObjectCommitment, ChannelObjectIdentity, ChannelObjectKind, RoomScopedMessageIdBody,
        derive_room_scoped_message_id,
    },
    channel_publication::{ChannelObjectPublication, ChannelPublicationKind},
    codec::encode_canonical_body,
    content::{CONTENT_MAX_PLAINTEXT_BYTES, ContentFileName},
    ids::{ChannelKeyEpochId, RoomChannelId, RoomId, RoomOperationId},
    limits::CHANNEL_OBJECT_IDENTITY_BYTES,
    room_operation::RoomOperationKind,
    room_scope::RoomScopeIdBody,
    room_scoped_operation::{
        RoomScopedOperationIdBody, RoomScopedOperationUnsigned, derive_room_scoped_operation_id,
    },
    wire::{ContentType, WireVersion},
};
use hub_crypto::{ChannelEpochKey, DeviceKeyBundle, EntropySource, OsEntropy};
use hub_net::FilesystemBlobStore;
use hub_room::LaneChainId;
use hub_store::{
    ContentSourceFile, PhysicalBlobKey, PhysicalBlobOwner, PhysicalBlobOwnerKind,
    RoomScopedAdmissionObject,
};

use super::{
    ScopedMessageSent, ScopedRoomError, ScopedRoomUseCases, authoring, governance, index,
    require_text_channel,
};
use crate::{StateInvalidationScope, content_blocking::BlockingContentTask};

/// The most file bytes one attachment may hold (ADR 0055 plan slice S23b2):
/// the content container's own plaintext ceiling
/// ([`CONTENT_MAX_PLAINTEXT_BYTES`]) minus the largest an
/// `ATTACHMENT`-kind [`ChannelObjectIdentity`]'s own canonical encoding can
/// ever be ([`CHANNEL_OBJECT_IDENTITY_BYTES`]), which always precedes the
/// file inside that same container
/// ([`hub_crypto::encrypt_channel_attachment_with_epoch`]'s own doc
/// comment). Conservative, not exact -- an `ATTACHMENT` identity's real
/// encoded prefix is always a little smaller than this ceiling, since its
/// `message` field is always `None` -- so this can only ever reject a file
/// that would genuinely overflow the container, never accept one that
/// would not, and checking it needs nothing about the specific identity
/// computed yet.
pub const SCOPED_ATTACHMENT_MAX_FILE_BYTES: u64 =
    CONTENT_MAX_PLAINTEXT_BYTES - CHANNEL_OBJECT_IDENTITY_BYTES as u64;

/// One outgoing attachment (ADR 0055 plan slice S23b2): a local file plus
/// the display facts decision 21 allows to travel alongside it inside the
/// message's own encrypted payload. Already-validated types, not raw
/// strings -- the same shape the legacy `RoomAttachmentCreate` takes them
/// in -- so this module never needs to handle a file-name/media-type shape
/// error of its own; a caller that cannot construct one has nothing valid
/// to send yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedOutgoingAttachment {
    pub source_path: PathBuf,
    pub file_name: ContentFileName,
    pub media_type: ContentType,
}

/// Every attachment of one outgoing message, staged by
/// [`ScopedRoomUseCases::stage_attachments`] for
/// [`ScopedRoomUseCases::commit_staged_attachments`] (ADR 0055 plan slice
/// S23d): each ciphertext already imported, pinned and durably owned, but
/// nothing signed or admitted yet. Records the membership incarnation it
/// writes under (ADR 0055 plan slice S34b), its writer scope and the channel
/// epoch it was staged against -- every staged identity names that writer
/// scope, and every ciphertext is encrypted under that epoch -- which the
/// commit re-checks before it authors anything. Opaque: only the stage
/// builds one, so a commit only ever references ciphertext this device
/// holds. Dropping one uncommitted leaves its ciphertexts pinned and owned
/// (see this module's own "Order and failure" doc).
#[derive(Debug)]
pub struct ScopedStagedAttachments {
    room_id: RoomId,
    channel_id: RoomChannelId,
    membership: RoomOperationId,
    writer: RoomScopeIdBody,
    epoch_id: ChannelKeyEpochId,
    attachments: Vec<StagedAttachment>,
}

/// One attachment's staged custody (ADR 0055 plan slice S23b2): its
/// ciphertext already imported, pinned and owned by
/// [`ScopedRoomUseCases::stage_attachments`], with exactly what
/// [`ScopedRoomUseCases::commit_staged_attachments`] needs to author its own
/// `ATTACHMENT` origin publication and the message's reference to it.
#[derive(Debug)]
struct StagedAttachment {
    commitment: ChannelObjectCommitment,
    /// The container's own full authenticated plaintext count (identity
    /// prefix plus file) -- see
    /// [`ChannelMessageAttachmentReference::plaintext_bytes`]'s own doc
    /// comment (`hub_core::channel_message_payload`) for why this, and not
    /// the plain file size, is what that wire field must carry.
    reference_plaintext_bytes: u64,
    file_name: ContentFileName,
    media_type: ContentType,
}

impl ScopedRoomUseCases {
    /// Sends a message with `text` and/or `attachments` (ADR 0055 plan
    /// slice S23b2, owner decision 21): [`Self::stage_attachments`] then
    /// [`Self::commit_staged_attachments`], back to back (ADR 0055 plan
    /// slice S23d), for a caller with no lock of its own to release between
    /// the two. Every attachment is encrypted under the channel's current
    /// epoch key, imported and pinned into `blobs`, and published as its
    /// own immutable `ATTACHMENT` origin in the caller's writer lane, in
    /// that order and one at a time (see this module's own "Order and
    /// failure" doc); the message itself is a framed
    /// [`ChannelMessagePayload`] referencing every origin, encrypted and
    /// committed last, exactly [`Self::send_text`] commits a text-only one
    /// except for the references. `attachments` may be empty (a
    /// `send_text`-equivalent call) or `text` may be empty (an
    /// attachment-only message); both empty at once fails the same way
    /// `send_text("")` already does, through [`ChannelMessagePayload`]'s
    /// own "never both empty" shape check.
    // Authorship, storage, channel and staging/time inputs remain explicit at this send boundary.
    #[allow(clippy::too_many_arguments)]
    pub async fn send_with_attachments(
        &self,
        device: &DeviceKeyBundle,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        channel_id: RoomChannelId,
        text: &str,
        attachments: Vec<ScopedOutgoingAttachment>,
        staging_directory: &Path,
        now_ms: u64,
    ) -> Result<ScopedMessageSent, ScopedRoomError> {
        let staged = self
            .stage_attachments(
                device,
                blobs,
                room_id,
                channel_id,
                attachments,
                staging_directory,
                now_ms,
            )
            .await?;
        self.commit_staged_attachments(device, staged, text, None, now_ms)
    }

    /// Stages `attachments` for [`Self::commit_staged_attachments`] (ADR
    /// 0055 plan slice S23d): everything sending them needs short of
    /// signing. Resolves the local account's channel access, the channel's
    /// current epoch and this device's own opened key for it, then encrypts
    /// each attachment under that key off the async executor and imports,
    /// pins and durably owns its ciphertext in `blobs`, one at a time (see
    /// this module's own "Blocking work off the executor" and "Custody key"
    /// docs). Signs nothing of its own and holds the room lock only for the
    /// send path's rotation hook (ADR 0055 plan slice S32,
    /// [`Self::refresh_channel_epoch`]), which runs first so nothing is
    /// encrypted under an epoch a member who lost access still holds; a
    /// caller need not hold any lock of its own while it runs. `device`
    /// only opens the epoch key and names the author device in each
    /// attachment's own object identity; the commit must sign with that
    /// same device, since admission refuses an origin whose identity names
    /// another.
    ///
    /// `staging_directory` holds each attachment's ciphertext only for the
    /// short window between encrypting it and handing it to `blobs` for
    /// import; nothing durable is ever read back from it, so the caller may
    /// point it at any directory this process can create temporary files
    /// in (the account's own content-staging area, not necessarily the
    /// blob store's own directory). `now_ms` stamps each custody row.
    ///
    /// Refuses more than [`CHANNEL_MESSAGE_ATTACHMENT_REFS`] attachments, or
    /// any single attachment over [`SCOPED_ATTACHMENT_MAX_FILE_BYTES`], with
    /// a typed [`ScopedRoomError`] before encrypting anything or touching
    /// the channel's epoch key at all. Also refused there, before any
    /// attachment is encrypted: [`ScopedRoomError::NoChannelAccess`] when
    /// the local account does not read the channel, and
    /// [`ScopedRoomError::Rejected`] carrying `ChannelReadOnly` when it
    /// reads it only (`authoring::writing_membership`, the same check
    /// [`Self::send_text`] makes).
    #[allow(clippy::too_many_arguments)]
    pub async fn stage_attachments(
        &self,
        device: &DeviceKeyBundle,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        channel_id: RoomChannelId,
        attachments: Vec<ScopedOutgoingAttachment>,
        staging_directory: &Path,
        now_ms: u64,
    ) -> Result<ScopedStagedAttachments, ScopedRoomError> {
        if attachments.len() > CHANNEL_MESSAGE_ATTACHMENT_REFS {
            return Err(ScopedRoomError::TooManyAttachments {
                max: CHANNEL_MESSAGE_ATTACHMENT_REFS,
                actual: attachments.len(),
            });
        }
        for attachment in &attachments {
            let file_bytes = std::fs::metadata(&attachment.source_path)?.len();
            if file_bytes == 0 || file_bytes > SCOPED_ATTACHMENT_MAX_FILE_BYTES {
                return Err(ScopedRoomError::AttachmentFileSizeInvalid {
                    max: SCOPED_ATTACHMENT_MAX_FILE_BYTES,
                    actual: file_bytes,
                });
            }
        }

        // The send path's rotation hook, the one step here under the room
        // lock (ADR 0055 plan slice S32). Then read-only resolution: channel
        // access, the channel's current epoch and this device's own opened
        // key for it, with no room lock -- matches every other read in this
        // module; the commit re-checks the grant and the epoch under the
        // room lock before it signs anything.
        self.refresh_channel_epoch_under_room_lock(device, room_id, channel_id, now_ms)?;
        let account_id = self.local_account_authority(room_id)?.account_id();
        let context_state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&context_state, room_id, account_id)?;
        require_text_channel(&context_state, channel_id)?;
        let membership =
            authoring::writing_membership(&context_state, room_id, channel_id, account_id)?;
        let epoch = context_state.channel_key_epoch(channel_id).ok_or(
            ScopedRoomError::NoChannelKeyEpoch {
                room_id,
                channel_id,
            },
        )?;
        let epoch_id = epoch.epoch_id;
        let epoch_key = self
            .resolve_channel_epoch_key(room_id, channel_id, device, epoch_id)?
            .ok_or(ScopedRoomError::ChannelEpochKeyUnavailable {
                room_id,
                channel_id,
                epoch_id,
            })?;
        let writer = authoring::writer_scope(room_id, channel_id, account_id, membership);

        // Off the room lock and off the async executor: encrypt, hash,
        // import, pin and durably own every attachment's ciphertext. See
        // this module's own "Custody key" doc for exactly why this whole
        // phase needs no room lock at all.
        let mut staged = Vec::with_capacity(attachments.len());
        for attachment in attachments {
            let mut object_nonce = [0_u8; 32];
            OsEntropy.fill(&mut object_nonce)?;
            let identity = ChannelObjectIdentity {
                version: WireVersion::new(),
                scope: writer,
                kind: ChannelObjectKind::ATTACHMENT,
                author_account_id: account_id,
                author_device_id: device.device_id(),
                author_device_generation: device.generation(),
                object_nonce,
                message: None,
            };
            let identity_bytes = encode_canonical_body(&identity)?;

            let staging_directory = staging_directory.to_path_buf();
            let source_path = attachment.source_path.clone();
            let epoch_key_handle = Arc::clone(&epoch_key);
            let task: BlockingContentTask<PreparedEncryption, ScopedRoomError> =
                BlockingContentTask::spawn(move |_cancelled| {
                    encrypt_attachment_to_staging(
                        &epoch_key_handle,
                        &identity,
                        &source_path,
                        &staging_directory,
                    )
                });
            let PreparedEncryption {
                staging,
                commitment,
                file_bytes,
            } = task.wait().await.map_err(ScopedRoomError::from)??;
            let reference_plaintext_bytes = (identity_bytes.len() as u64)
                .checked_add(file_bytes)
                .ok_or(ScopedRoomError::AttachmentFileSizeInvalid {
                max: SCOPED_ATTACHMENT_MAX_FILE_BYTES,
                actual: file_bytes,
            })?;

            let content_id = commitment.binding.content_id;
            blobs
                .import_pinned_scoped_attachment_ciphertext(
                    staging.path(),
                    content_id,
                    commitment.binding.ciphertext_blob_hash,
                    commitment.binding.ciphertext_bytes,
                )
                .await?;
            self.app.store().physical_blobs().add_owner(
                PhysicalBlobKey::from_bytes(*commitment.binding.ciphertext_blob_hash.as_bytes()),
                commitment.binding.ciphertext_bytes,
                PhysicalBlobOwner {
                    kind: PhysicalBlobOwnerKind::ScopedAttachment(content_id),
                },
                now_ms,
            )?;
            // The blob store took its own copy (`add_path` imports with
            // `ImportMode::Copy`), so the staging ciphertext is released
            // here rather than held to the end of this call: for a large
            // attachment, keeping every staging file alive until the last
            // one is imported would briefly need twice each file's size on
            // disk for no reason.
            drop(staging);

            staged.push(StagedAttachment {
                commitment,
                reference_plaintext_bytes,
                file_name: attachment.file_name,
                media_type: attachment.media_type,
            });
        }

        Ok(ScopedStagedAttachments {
            room_id,
            channel_id,
            membership,
            writer,
            epoch_id,
            attachments: staged,
        })
    }

    /// Signs and commits what [`Self::stage_attachments`] staged (ADR 0055
    /// plan slice S23d): every staged attachment's own `ATTACHMENT` origin
    /// publication in the caller's writer lane, one at a time, then the
    /// `MESSAGE_CREATED` carrying `text` and a reference to every origin --
    /// see [`Self::send_with_attachments`] for what that message may carry.
    /// Synchronous, with the room lock held throughout: the only part of
    /// sending attachments a caller needs to serialize with its own other
    /// writes.
    ///
    /// Runs the send path's rotation hook again under the room lock (ADR
    /// 0055 plan slice S32, [`Self::refresh_channel_epoch`]), then reads the
    /// channel again before it signs anything. Refuses with
    /// [`ScopedRoomError::NoChannelAccess`] if the local account no longer
    /// reads the channel, and with [`ScopedRoomError::Rejected`] carrying
    /// `ChannelReadOnly` if it now reads the channel only
    /// (`authoring::writing_membership`, the same check [`Self::send_text`]
    /// makes), and with [`ScopedRoomError::StagedAttachmentsStale`] if the
    /// membership incarnation it writes under or the channel's current
    /// epoch is no longer the one `staged` was built against -- as it is
    /// once a member who lost access since the stage made that hook rotate
    /// it. Either way the staged ciphertexts stay pinned and owned (this
    /// module's own "Order and failure" doc); stage again to send. Every
    /// publication binds the staged epoch.
    ///
    /// Each operation chains after whatever this device's writer lane holds
    /// when the commit runs, not when `staged` was built, so a message this
    /// device authored in the same lane in between simply comes first.
    /// `now_ms` stamps every operation this authors: a caller that staged a
    /// while ago reads its clock again, so that none of them predates an
    /// operation authored in the meantime.
    ///
    /// Test round 1, T20: `reply_to` makes the message a reply to the
    /// message that create operation creates in the same channel, refused
    /// before anything is signed with
    /// [`ScopedRoomError::ReplyTargetOutsideChannel`] as
    /// [`Self::send_reply`] refuses it.
    pub fn commit_staged_attachments(
        &self,
        device: &DeviceKeyBundle,
        staged: ScopedStagedAttachments,
        text: &str,
        reply_to: Option<RoomOperationId>,
        now_ms: u64,
    ) -> Result<ScopedMessageSent, ScopedRoomError> {
        let ScopedStagedAttachments {
            room_id,
            channel_id,
            membership,
            writer,
            epoch_id,
            attachments,
        } = staged;

        // The room lock, held for exactly the remaining synchronous work:
        // re-checking what the stage relied on, authoring and committing
        // every attachment's own origin publication (each depending on the
        // one before it as its causal predecessor), then the referencing
        // message. No `.await` occurs anywhere in this method.
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        self.refresh_channel_epoch(device, room_id, channel_id, now_ms)?;

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let manifest_id = local_authority.current_manifest().manifest_id;
        let store = self.app.store();
        let context_state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&context_state, room_id, account_id)?;
        let reply_to = reply_to
            .map(|target| self.require_reply_target(room_id, channel_id, target))
            .transpose()?;
        require_text_channel(&context_state, channel_id)?;
        let current_membership =
            authoring::writing_membership(&context_state, room_id, channel_id, account_id)?;
        // Test round 1, T34: an honest sender refuses a caption the word
        // filter blocks, before anything is signed.
        self.refuse_blocked_text(&context_state, text, now_ms)?;
        let current_epoch = context_state.channel_key_epoch(channel_id).ok_or(
            ScopedRoomError::NoChannelKeyEpoch {
                room_id,
                channel_id,
            },
        )?;
        if current_membership != membership || current_epoch.epoch_id != epoch_id {
            return Err(ScopedRoomError::StagedAttachmentsStale {
                room_id,
                channel_id,
            });
        }
        self.anchor_lane(
            device,
            &local_authority,
            &context_state,
            LaneChainId {
                channel_id,
                account_id,
                membership,
                device_id: device.device_id(),
                device_generation: device.generation(),
            },
            now_ms,
        )?;
        let epoch_key = self
            .resolve_channel_epoch_key(room_id, channel_id, device, epoch_id)?
            .ok_or(ScopedRoomError::ChannelEpochKeyUnavailable {
                room_id,
                channel_id,
                epoch_id,
            })?;

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);

        // ADR 0055 plan slice S46f: every operation below is judged by its
        // lane position in the content index (`index::require_content`), as
        // every writer-lane operation is, never by a fold of the channel's
        // content, so a channel of any length takes attachments.
        let mut attachment_refs = Vec::with_capacity(attachments.len());
        for attachment in &attachments {
            let (author_seq, previous) = authoring::next_author_step(
                store,
                writer,
                account_id,
                device.device_id(),
                device.generation(),
            )?;
            let causal_parents = authoring::causal_parents_excluding(store, writer, previous)?;
            let publication = ChannelObjectPublication {
                version: WireVersion::new(),
                kind: ChannelPublicationKind::ATTACHMENT,
                commitment: attachment.commitment.clone(),
                original_create_operation_id: None,
                epoch_id,
            };
            let operation_authority = authoring::writer_authority(room_id, channel_id, membership)?;
            let id_body = RoomScopedOperationIdBody {
                version: WireVersion::new(),
                scope: writer,
                author_account_id: account_id,
                author_device_id: device.device_id(),
                author_device_generation: device.generation(),
                author_manifest_id: manifest_id,
                author_seq,
                previous_operation_id: previous,
                causal_parents,
                authority: operation_authority,
                created_at_ms: now_ms,
                operation_kind: RoomOperationKind::MESSAGE,
                operation_body: BoundedBytes::new(encode_canonical_body(&publication)?)?,
            };
            let origin_operation_id = derive_room_scoped_operation_id(&id_body)?;
            let signed = device.sign_room_scoped_operation(RoomScopedOperationUnsigned {
                version: WireVersion::new(),
                operation_id: origin_operation_id,
                id_body,
            })?;
            index::require_content(&self.app, room_id, &signed)?;
            // ADR 0055 plan slice S18: an attachment origin has no
            // projection of its own until a message references it (see
            // `hub_room::scoped_space::authorize_attachment`'s own doc
            // comment) -- nothing to invalidate yet.
            self.commit_one(room_id, signed, Vec::new(), &authorities, Vec::new())?;

            attachment_refs.push(ChannelMessageAttachmentReference {
                version: WireVersion::new(),
                origin_operation_id,
                content_id: attachment.commitment.binding.content_id,
                ciphertext_blob_hash: attachment.commitment.binding.ciphertext_blob_hash,
                ciphertext_bytes: attachment.commitment.binding.ciphertext_bytes,
                plaintext_bytes: attachment.reference_plaintext_bytes,
                file_name: attachment.file_name.clone(),
                media_type: attachment.media_type.clone(),
            });
        }

        let (author_seq, previous) = authoring::next_author_step(
            store,
            writer,
            account_id,
            device.device_id(),
            device.generation(),
        )?;
        let causal_parents = authoring::causal_parents_excluding(store, writer, previous)?;

        let mut entropy = OsEntropy;
        let mut message_nonce = [0_u8; 32];
        entropy.fill(&mut message_nonce)?;
        let mut object_nonce = [0_u8; 32];
        entropy.fill(&mut object_nonce)?;
        let message_id_body = RoomScopedMessageIdBody {
            version: WireVersion::new(),
            room_id,
            channel_id,
            author_account_id: account_id,
            nonce: message_nonce,
        };
        let message_id = derive_room_scoped_message_id(&message_id_body)?;
        let object_identity = ChannelObjectIdentity {
            version: WireVersion::new(),
            scope: writer,
            kind: ChannelObjectKind::MESSAGE_REVISION,
            author_account_id: account_id,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            object_nonce,
            message: Some(message_id_body),
        };
        let payload = ChannelMessagePayload {
            version: WireVersion::new(),
            text: if text.is_empty() {
                None
            } else {
                Some(ChannelMessageText::new(text.to_owned())?)
            },
            attachments: BoundedVec::new(attachment_refs)?,
        };
        let payload_bytes = ChannelMessageBody { payload, reply_to }.encode()?;
        let encrypted = hub_crypto::encrypt_channel_object_with_epoch(
            &epoch_key,
            &object_identity,
            &payload_bytes,
            &mut entropy,
        )?;

        let publication = ChannelObjectPublication {
            version: WireVersion::new(),
            kind: ChannelPublicationKind::MESSAGE_CREATED,
            commitment: encrypted.commitment.clone(),
            original_create_operation_id: None,
            epoch_id,
        };
        let message_authority = authoring::writer_authority(room_id, channel_id, membership)?;
        let id_body = RoomScopedOperationIdBody {
            version: WireVersion::new(),
            scope: writer,
            author_account_id: account_id,
            author_device_id: device.device_id(),
            author_device_generation: device.generation(),
            author_manifest_id: manifest_id,
            author_seq,
            previous_operation_id: previous,
            causal_parents,
            authority: message_authority,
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

        let object = RoomScopedAdmissionObject {
            commitment: encrypted.commitment,
            ciphertext: encrypted.ciphertext,
        };
        // ADR 0055 plan slice S18: same reasoning as `send_text`'s own
        // commit comment -- a new message changes this channel's own
        // message list/unread state, which the channel's scope alone names
        // (MC3 F1-d).
        self.commit_one(
            room_id,
            signed,
            vec![object],
            &authorities,
            vec![StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id,
            }],
        )?;

        Ok(ScopedMessageSent {
            message_id,
            operation_id,
        })
    }
}

/// One attachment's off-executor encryption result: the staged ciphertext
/// file, its immutable commitment, and the plain file byte count (excludes
/// the identity prefix -- see
/// [`hub_crypto::VerifiedChannelAttachment::file_bytes`]'s own doc comment
/// for the symmetric fact on open).
struct PreparedEncryption {
    staging: tempfile::NamedTempFile,
    commitment: ChannelObjectCommitment,
    file_bytes: u64,
}

/// Runs entirely on a blocking thread (see this module's own "Blocking work
/// off the executor" doc): opens `source_path`, stream-encrypts it under
/// `epoch_key`/`identity` into a fresh [`tempfile::NamedTempFile`] inside
/// `staging_directory` -- the same temp-file staging shape
/// `crate::content_prepare::stage_encrypted_content` already uses for the
/// legacy outgoing-content path, reused here rather than hand-rolled --
/// and returns the staged file so the caller can hand its path to
/// [`FilesystemBlobStore::import_pinned_scoped_attachment_ciphertext`]
/// without ever needing to read it back into memory itself.
fn encrypt_attachment_to_staging(
    epoch_key: &ChannelEpochKey,
    identity: &ChannelObjectIdentity,
    source_path: &Path,
    staging_directory: &Path,
) -> Result<PreparedEncryption, ScopedRoomError> {
    let mut source = ContentSourceFile::open(source_path)?;
    let file_bytes = source.byte_len();
    let mut staging = tempfile::NamedTempFile::new_in(staging_directory)?;
    let mut entropy = OsEntropy;
    let commitment = hub_crypto::encrypt_channel_attachment_with_epoch(
        epoch_key,
        identity,
        file_bytes,
        source.reader(),
        staging.as_file_mut(),
        &mut entropy,
    )?;
    staging.as_file().sync_all()?;
    Ok(PreparedEncryption {
        staging,
        commitment,
        file_bytes,
    })
}
