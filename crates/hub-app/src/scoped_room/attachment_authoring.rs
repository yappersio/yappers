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
//! Staging imports verified ciphertext under process-local TempTags and records
//! it as unowned/eligible in the physical ledger. Failure or abandonment drops
//! those temporary holds; retries do not accumulate permanent upload owners.
//! An attachment origin and its exact own custody land in one Store writer.
//! Previously committed origins keep their ownership if a later origin or the
//! referencing message fails. After the synchronous commit, async completion
//! names persistent pins only for those actually owned originals, outside the
//! desktop operation lock. Cancellation before pin completion leaves durable
//! owners intact; a currently authorized GET repairs the exact missing local
//! pin before acquiring its ordinary serving lease.
//!
//! The message commit is the send's commit point (audit BE-03): a pin that
//! cannot be named after it never turns the send into a failure, since a
//! retry would author a second message with fresh origins. The commit's
//! identity is returned; the missing pin is named by
//! [`ScopedRoomUseCases::repair_scoped_attachment_pins`] on the next content
//! maintenance pass (always once after a restart) or by the next authorized
//! GET, from the durable owner and the exact ciphertext already held.
//!
//! Staged values contain no async destructor or detached cleanup task.
//!
////! # Blocking work off the executor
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
//! Temporary import protection names only the exact physical hash. Permanent
//! ScopedAttachment ownership and named pins use the object's ContentId,
//! corroborated against the locally signed origin in its atomic admission.
//! Already committed origins remain ordinary durable publications even if the
//! final message fails; uncommitted ciphertexts never become own uploads.

use super::index::PermissionTarget;
use std::{
    collections::{BTreeMap, VecDeque},
    io::{Seek, SeekFrom},
    path::PathBuf,
    sync::{Arc, PoisonError, atomic::Ordering},
};

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    channel_message_payload::{
        CHANNEL_MESSAGE_ATTACHMENT_REFS, ChannelMessageAttachmentReference, ChannelMessageBody,
        ChannelMessagePayload, ChannelMessagePayloadExt, ChannelMessageReplyReference,
        ChannelMessageText, TextRef,
    },
    channel_object::{
        ChannelObjectCommitment, ChannelObjectIdentity, ChannelObjectKind, RoomScopedMessageIdBody,
        derive_channel_object_id, derive_room_scoped_message_id,
    },
    channel_publication::{ChannelObjectPublication, ChannelPublicationKind},
    codec::encode_canonical_body,
    content::{CONTENT_MAX_PLAINTEXT_BYTES, ContentFileName},
    ids::{
        AccountId, ChannelKeyEpochId, CiphertextBlobHash, ContentId, RoomChannelId, RoomId,
        RoomOperationId,
    },
    limits::CHANNEL_OBJECT_IDENTITY_BYTES,
    room_operation::RoomOperationKind,
    room_scope::RoomScopeIdBody,
    room_scoped_operation::{
        RoomScopedOperationIdBody, RoomScopedOperationUnsigned, derive_room_scoped_operation_id,
    },
    wire::{ContentType, WireVersion},
};
use hub_crypto::{
    ChannelEpochKey, ContentCryptoError, DeviceKeyBundle, EntropySource, OsEntropy,
    channel_object::ChannelObjectCryptoError,
};
use hub_net::{CiphertextSink, FilesystemBlobStore};
use hub_room::LaneChainId;
use hub_store::{
    ContentSourceFile, PhysicalBlobKey, PhysicalBlobOwnerKind, PhysicalBlobRecord,
    RoomScopedAdmissionObject,
};

use super::{
    ScopedMessageSent, ScopedRoomError, ScopedRoomUseCases, authoring, governance, index,
    require_text_channel,
};
use crate::{
    StateInvalidationScope,
    attachment_upload_progress::{AttachmentUploadProgress, UploadProgressReader},
    content_blocking::BlockingContentTask,
};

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

/// Files of one message encrypting into the blob store at a time (P7 5.6):
/// enough to overlap disk and encryption without holding several large
/// ciphertexts at once.
const STAGING_CONCURRENCY: usize = 3;

/// How many attachments may encrypt at once. A stage fixture hook sees one
/// stage boundary at a time, so its injected failure is deterministic.
fn staging_concurrency() -> usize {
    #[cfg(test)]
    if STAGE_HOOK.with(|slot| slot.borrow().is_some()) {
        return 1;
    }
    STAGING_CONCURRENCY
}

/// Stands in for every origin id while the message body is checked before
/// the first origin is signed (audit BE-04): an origin id is a fixed 32
/// bytes, so the body encodes to exactly its final length, and a nonzero id
/// passes the reference's own shape check.
const UNSIGNED_ORIGIN_PLACEHOLDER: RoomOperationId = RoomOperationId::from_bytes([0xff; 32]);

/// A message caption as the message carries it (audit BE-04): `None` for an
/// empty one, an attachment-only message, and otherwise refused with
/// [`ScopedRoomError::Limit`] past
/// [`hub_core::channel_message_payload::CHANNEL_MESSAGE_TEXT_BYTES`] UTF-8
/// bytes or [`hub_core::limits::MESSAGE_TEXT_CHARS`] characters. A caller checks it before staging, so an oversized caption never
/// encrypts or imports a file; [`ScopedRoomUseCases::commit_staged_attachments`]
/// checks it again before it signs any origin.
pub fn scoped_attachment_caption(
    text: &str,
) -> Result<Option<ChannelMessageText>, ScopedRoomError> {
    if text.is_empty() {
        return Ok(None);
    }
    hub_core::bounded::check_characters(text, hub_core::limits::MESSAGE_TEXT_CHARS)?;
    Ok(Some(ChannelMessageText::new(text.to_owned())?))
}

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

/// Where one staged attachment's plaintext is read from: a file the person
/// picked, or bytes already in memory (a sticker, review M7: decrypted pack
/// bytes never touch a temporary file).
#[derive(Clone)]
enum StagingSource {
    File(PathBuf),
    Memory(Arc<[u8]>),
}

impl StagingSource {
    /// The plaintext byte count.
    fn byte_len(&self) -> Result<u64, ScopedRoomError> {
        Ok(match self {
            Self::File(path) => std::fs::metadata(path)?.len(),
            Self::Memory(bytes) => bytes.len() as u64,
        })
    }
}

/// One attachment to stage: its source and the names it travels under.
struct StagingInput {
    source: StagingSource,
    file_name: ContentFileName,
    media_type: ContentType,
}

impl From<ScopedOutgoingAttachment> for StagingInput {
    fn from(attachment: ScopedOutgoingAttachment) -> Self {
        Self {
            source: StagingSource::File(attachment.source_path),
            file_name: attachment.file_name,
            media_type: attachment.media_type,
        }
    }
}

/// Every attachment of one outgoing message, staged by
/// [`ScopedRoomUseCases::stage_attachments`] for
/// [`ScopedRoomUseCases::commit_staged_attachments`] (ADR 0055 plan slice
/// S23d): each ciphertext already imported under a verified temporary hold, but
/// no attachment origin signed or admitted yet. Records the membership incarnation it
/// writes under (ADR 0055 plan slice S34b), its writer scope and the channel
/// epoch it was staged against -- every staged identity names that writer
/// scope, and every ciphertext is encrypted under that epoch -- which the
/// commit re-checks before it authors anything. Opaque: only the stage
/// builds one, so a commit only ever references ciphertext this device
/// holds. Dropping an uncommitted value releases its temporary filesystem
/// holds and creates no permanent pin or own-upload custody.
#[derive(Debug)]
pub struct ScopedStagedAttachments {
    room_id: RoomId,
    channel_id: RoomChannelId,
    membership: RoomOperationId,
    writer: RoomScopeIdBody,
    epoch_id: ChannelKeyEpochId,
    attachments: Vec<StagedAttachment>,
    /// Webxdc S5: the mini app the message starts, its bundle the one staged file
    /// ([`ScopedStagedAttachments::start_app`]).
    app: Option<hub_core::webxdc::WebxdcAppMeta>,
    /// docs/design/threads.md: the thread the message goes into
    /// ([`ScopedStagedAttachments::set_thread`]).
    thread: Option<RoomOperationId>,
    /// A bot's embeds and components ([`ScopedStagedAttachments::set_bot_rich`]).
    bot_rich: Option<super::ScopedBotRich>,
    /// The message is forwarded from another chat ([`ScopedStagedAttachments::set_forwarded`]).
    forwarded: bool,
    /// The link preview the message carries, its thumbnail one of these attachments
    /// ([`ScopedRoomUseCases::send_text_with_link_thumbnail`]).
    link_preview: Option<hub_core::link_preview::LinkPreview>,
    /// The video posters the message carries ([`ScopedStagedAttachments::set_video_posters`]).
    video_posters: Vec<hub_core::video_poster::VideoPoster>,
    /// The send request the message's commit completes (FE-02), when it has one.
    completes: Option<hub_store::PendingSendRequest>,
}

impl ScopedStagedAttachments {
    /// docs/design/threads.md: makes the message these attachments commit
    /// into a message of the thread `anchor` names.
    pub fn set_thread(&mut self, anchor: Option<RoomOperationId>) {
        self.thread = anchor;
    }

    /// Makes the message these attachments commit into a bot's message with `rich`'s embeds
    /// and components (docs/design/bot-accounts.md, "Embeds and components"): an embed's
    /// thumbnail names one of these attachments by index. Committed only by an account that
    /// declares itself automated.
    pub fn set_bot_rich(&mut self, rich: Option<super::ScopedBotRich>) {
        self.bot_rich = rich;
    }

    /// Labels the message these attachments commit into as forwarded from another chat: the
    /// payload's even field 32, display only, naming neither the original author nor the chat.
    pub fn set_forwarded(&mut self, forwarded: bool) {
        self.forwarded = forwarded;
    }

    /// Names the video posters of the message these attachments commit into
    /// (`hub_core::video_poster`, the payload's even field 36): each pair says which staged
    /// attachment is a video and which is its JPEG poster. The commit checks them against the
    /// attachments as a reader will; pairs that do not pass are left out, and the message goes
    /// without posters.
    pub fn set_video_posters(&mut self, posters: Vec<hub_core::video_poster::VideoPoster>) {
        self.video_posters = posters;
    }

    /// Webxdc S5: makes the message these attachments commit into start a mini app whose
    /// bundle is the one staged file: a fresh salt and the instance id this channel and
    /// author derive from it (HUNT-apps-6), the manifest's name (at
    /// most [`hub_core::webxdc::WEBXDC_MAX_MANIFEST_NAME_BYTES`], no control characters) and
    /// the bundle icon's hash. Refused for anything but exactly one staged file.
    pub fn start_app(
        &mut self,
        manifest_name: &str,
        icon_hash: Option<[u8; 32]>,
        bundle_hash: [u8; 32],
    ) -> Result<hub_core::webxdc::WebxdcAppMeta, ScopedRoomError> {
        if bundle_hash == [0; 32] {
            return Err(ScopedRoomError::InvalidAppUpdate);
        }
        let [bundle] = self.attachments.as_slice() else {
            return Err(ScopedRoomError::InvalidAppUpdate);
        };
        let author = self
            .writer
            .subject_account_id
            .ok_or(ScopedRoomError::InvalidAppUpdate)?;
        let mut entropy = OsEntropy;
        let mut salt = [0_u8; hub_core::webxdc::WEBXDC_SALT_BYTES];
        entropy.fill(&mut salt)?;
        let instance =
            hub_core::webxdc::channel_instance_id(self.room_id, self.channel_id, author, &salt);
        let app = hub_core::webxdc::WebxdcAppMeta {
            instance,
            salt,
            content_id: bundle.commitment.binding.content_id,
            manifest_name: hub_core::bounded::BoundedString::new(manifest_name.to_owned())
                .map_err(|_| ScopedRoomError::InvalidAppUpdate)?,
            icon_hash,
            bundle_hash,
        };
        app.validate_shape()
            .map_err(|_| ScopedRoomError::InvalidAppUpdate)?;
        self.app = Some(app.clone());
        Ok(app)
    }
}

/// What one [`ScopedRoomUseCases::repair_scoped_attachment_pins`] pass did
/// (audit BE-03).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScopedAttachmentPinRepair {
    /// Own uploads whose missing pin it named.
    pub repaired: usize,
    /// Own uploads whose ciphertext is not complete on this device.
    pub missing: usize,
    /// Own uploads it could not repair this time; the next pass tries again.
    pub failed: usize,
}

/// What repairing one own upload's pin found.
enum PinRepair {
    Named,
    /// Its ciphertext is not complete on this device.
    NotHeld,
    /// The owner went away since the pass read it.
    NoOwner,
}

/// The write permission an attachment message needs at its channel: inside
/// the hidden expressions channel `MANAGE_EXPRESSIONS` alone (the channel
/// exists only to hold the Space pack, and its managers may hold neither
/// `send_message` nor `attach_files`), and `attach_files` everywhere else.
fn require_attachment_write(
    state: &hub_room::GovernanceState,
    room_id: RoomId,
    channel_id: RoomChannelId,
    account_id: hub_core::ids::AccountId,
) -> Result<(), ScopedRoomError> {
    if state
        .channel(channel_id)
        .is_some_and(|channel| channel.expressions)
    {
        if state.permission_of(account_id).is_some_and(|mask| {
            mask.contains(hub_core::room_permissions::RoomPermissions::MANAGE_EXPRESSIONS)
        }) {
            return Ok(());
        }
        return Err(ScopedRoomError::ExpressionsPermission {
            room_id,
            account_id,
        });
    }
    if state
        .channel_permissions(account_id, channel_id)
        .is_some_and(|mask| {
            mask.contains(hub_core::room_permissions::RoomPermissions::ATTACH_FILES)
        })
    {
        return Ok(());
    }
    Err(ScopedRoomError::Rejected(
        hub_room::ScopedRejectReason::AttachPermissionDenied,
    ))
}

/// One attachment's staged custody (ADR 0055 plan slice S23b2): its
/// ciphertext already imported and temporarily held by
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
    verified: hub_net::VerifiedSpaceBlobDownload,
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
    /// own "never both empty" shape check. A caption over its bound is
    /// refused before anything is staged ([`scoped_attachment_caption`]).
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
        now_ms: u64,
    ) -> Result<ScopedMessageSent, ScopedRoomError> {
        scoped_attachment_caption(text)?;
        let mut staged = self
            .stage_attachments(
                device,
                blobs,
                room_id,
                channel_id,
                attachments,
                now_ms,
                None,
            )
            .await?;
        let result = self.commit_staged_attachments(device, &mut staged, text, &[], None, now_ms);
        let completed = self.finish_staged_attachments(blobs, staged).await;
        let sent = result?;
        if let Err(error) = completed {
            // BE-03: committed; the pin is named on a later repair pass.
            tracing::warn!(?error, "attachment message sent; a pin waits for repair");
        }
        Ok(sent)
    }

    /// Stages and sends one sticker (test round 1, GIFs, design slice D8)
    /// from its canonical bytes in memory: a normal attachment message
    /// carrying exactly one still WebP and the even sticker marker, so an
    /// older client shows a plain `.webp` attachment. The caller checked the
    /// marker against the bytes. `reply_to` makes it a reply like any
    /// attachment message's; `forwarded` labels it forwarded from another chat.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn send_sticker_bytes(
        &self,
        device: &DeviceKeyBundle,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        channel_id: RoomChannelId,
        bytes: Vec<u8>,
        marker: hub_core::sticker::StickerMarker,
        reply_to: Option<RoomOperationId>,
        thread: Option<RoomOperationId>,
        forwarded: bool,
        now_ms: u64,
    ) -> Result<ScopedMessageSent, ScopedRoomError> {
        let file_name = ContentFileName::new("sticker.webp".to_owned())
            .map_err(|_| ScopedRoomError::InvalidSticker)?;
        let media_type = ContentType::new("image/webp".to_owned())
            .map_err(|_| ScopedRoomError::InvalidSticker)?;
        let attachment = StagingInput {
            source: StagingSource::Memory(Arc::from(bytes)),
            file_name,
            media_type,
        };
        let mut staged = self
            .stage_inputs(
                device,
                blobs,
                room_id,
                channel_id,
                vec![attachment],
                now_ms,
                None,
            )
            .await?;
        staged.set_thread(thread);
        staged.set_forwarded(forwarded);
        let result = self.commit_staged_sticker(device, &mut staged, marker, reply_to, now_ms);
        let completed = self.finish_staged_attachments(blobs, staged).await;
        let sent = result?;
        if let Err(error) = completed {
            tracing::warn!(?error, "sticker sent; a pin waits for repair");
        }
        Ok(sent)
    }

    /// Sends `text` with the preview of one of its links (`hub_core::link_preview`) whose
    /// thumbnail, `thumbnail`, a JPEG the sender re-encoded, travels as the message's one
    /// attachment: a reply to `reply_to` and in the thread `thread` when named, with `refs`,
    /// completing the send request `request_id` when given exactly as
    /// [`Self::send_text_completing_send`] does (a request that committed already answers with
    /// its message and commits nothing). `preview.thumbnail` is set here.
    #[allow(clippy::too_many_arguments)]
    pub async fn send_text_with_link_thumbnail(
        &self,
        device: &DeviceKeyBundle,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        channel_id: RoomChannelId,
        text: &str,
        refs: &[TextRef],
        reply_to: Option<RoomOperationId>,
        thread: Option<RoomOperationId>,
        request_id: Option<hub_store::SendRequestId>,
        preview: &hub_core::link_preview::LinkPreview,
        thumbnail: Vec<u8>,
        now_ms: u64,
    ) -> Result<super::ScopedRequestSent, ScopedRoomError> {
        use hub_core::link_preview::{
            LINK_PREVIEW_THUMBNAIL_BYTES, LINK_PREVIEW_THUMBNAIL_FILE_NAME,
            LINK_PREVIEW_THUMBNAIL_MEDIA_TYPE,
        };
        let request = match request_id {
            Some(request_id) => {
                let request = hub_store::PendingSendRequest {
                    owner: hub_store::PendingSendOwner {
                        account_id: self.local_account_authority(room_id)?.account_id(),
                        device_id: device.device_id(),
                        device_generation: device.generation(),
                    },
                    request_id,
                };
                if let Some(receipt) = self.app.store().send_receipt(request.owner, request_id)? {
                    return super::sent_by_receipt(receipt, room_id, channel_id).map(|sent| {
                        super::ScopedRequestSent {
                            sent,
                            authored: false,
                        }
                    });
                }
                Some(request)
            }
            None => None,
        };
        if thumbnail.is_empty() || thumbnail.len() > LINK_PREVIEW_THUMBNAIL_BYTES {
            return Err(ScopedRoomError::AttachmentFileSizeInvalid {
                max: LINK_PREVIEW_THUMBNAIL_BYTES as u64,
                actual: thumbnail.len() as u64,
            });
        }
        scoped_attachment_caption(text)?;
        self.refuse_unsendable_text(room_id, text)?;
        let attachment = StagingInput {
            source: StagingSource::Memory(Arc::from(thumbnail)),
            file_name: ContentFileName::new(LINK_PREVIEW_THUMBNAIL_FILE_NAME.to_owned())
                .map_err(|_| ScopedRoomError::AttachmentSourceChanged)?,
            media_type: ContentType::new(LINK_PREVIEW_THUMBNAIL_MEDIA_TYPE.to_owned())
                .map_err(|_| ScopedRoomError::AttachmentSourceChanged)?,
        };
        let mut staged = self
            .stage_inputs(
                device,
                blobs,
                room_id,
                channel_id,
                vec![attachment],
                now_ms,
                None,
            )
            .await?;
        staged.set_thread(thread);
        staged.link_preview = Some(hub_core::link_preview::LinkPreview {
            thumbnail: Some(0),
            ..preview.clone()
        });
        staged.completes = request;
        let result =
            self.commit_staged_attachments(device, &mut staged, text, refs, reply_to, now_ms);
        let completed = self.finish_staged_attachments(blobs, staged).await;
        let sent = match result {
            Err(ScopedRoomError::Admission(hub_store::RoomScopedAdmissionError::PendingSend(
                hub_store::PendingSendError::AlreadySent(receipt),
            ))) => {
                return super::sent_by_receipt(*receipt, room_id, channel_id).map(|sent| {
                    super::ScopedRequestSent {
                        sent,
                        authored: false,
                    }
                });
            }
            result => result?,
        };
        if let Err(error) = completed {
            tracing::warn!(?error, "link preview message sent; a pin waits for repair");
        }
        Ok(super::ScopedRequestSent {
            sent,
            authored: true,
        })
    }

    /// The checks every attachment send makes first, staged or by reference:
    /// the send path's rotation hook, the one step here under the room lock
    /// (ADR 0055 plan slice S32), around read-only resolution of Space
    /// membership, a text channel, write access and the attach rule, with no
    /// room lock -- matches every other read in this module; the commit
    /// re-checks the grant and the epoch under the room lock before it signs
    /// anything. Returns the local account, the state it was checked against
    /// and the writing membership.
    fn attachment_write_context(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        now_ms: u64,
    ) -> Result<(AccountId, Arc<hub_room::GovernanceState>, RoomOperationId), ScopedRoomError> {
        let preflight_account = self.local_account_authority(room_id)?.account_id();
        let preflight = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&preflight, room_id, preflight_account)?;
        require_text_channel(&preflight, channel_id)?;
        authoring::writing_membership(&preflight, room_id, channel_id, preflight_account)?;
        require_attachment_write(&preflight, room_id, channel_id, preflight_account)?;
        self.refresh_channel_epoch_under_room_lock(device, room_id, channel_id, now_ms)?;
        let account_id = self.local_account_authority(room_id)?.account_id();
        let context_state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&context_state, room_id, account_id)?;
        require_text_channel(&context_state, channel_id)?;
        require_attachment_write(&context_state, room_id, channel_id, account_id)?;
        let membership =
            authoring::writing_membership(&context_state, room_id, channel_id, account_id)?;
        Ok((account_id, context_state, membership))
    }

    /// Opens this device's writer lane and its signed anchor for an
    /// attachment send, and refuses one the commit would refuse as paced or
    /// as a newcomer's files, before anything is encrypted, imported or
    /// referenced: each retry would otherwise leave one more copy of every
    /// file behind for collection. The commit checks both again. Returns the
    /// writer lane.
    #[allow(clippy::too_many_arguments)]
    fn prepare_attachment_lane(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        context_state: &hub_room::GovernanceState,
        account_id: AccountId,
        membership: RoomOperationId,
        now_ms: u64,
    ) -> Result<RoomScopeIdBody, ScopedRoomError> {
        let writer = authoring::writer_scope(room_id, channel_id, account_id, membership);
        let stamp = index::message_stamp(&self.app, room_id, channel_id, now_ms);
        let lane_now_ms = self.lane_time(context_state, writer, account_id, device, stamp)?;
        self.refuse_paced_send(
            context_state,
            channel_id,
            account_id,
            membership,
            lane_now_ms,
        )?;
        // Prepare the same signed anchor the commit will use before allocating ciphertext.
        crate::run_store_work(|| {
            self.ensure_writer_lane(device, room_id, channel_id, lane_now_ms)?;
            let owner = self.room_owner(room_id)?;
            let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
            let state = governance::state(&self.app, room_id)?;
            let author = self.local_account_authority(room_id)?;
            self.anchor_lane(
                device,
                &author,
                &state,
                LaneChainId {
                    channel_id,
                    account_id,
                    membership,
                    device_id: device.device_id(),
                    device_generation: device.generation(),
                },
                lane_now_ms,
            )?;
            let until = self.authoring_newcomer_until(device, writer, lane_now_ms)?;
            self.refuse_newcomer_attachments(room_id, until)
        })?;
        Ok(writer)
    }

    /// Prepares a send that references an attachment this account already
    /// posted in `channel_id` (a reused sticker): the same checks and lane
    /// preparation staging makes, short of encrypting anything.
    pub(super) fn prepare_attachment_reference(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        now_ms: u64,
    ) -> Result<(), ScopedRoomError> {
        let (account_id, context_state, membership) =
            self.attachment_write_context(device, room_id, channel_id, now_ms)?;
        self.prepare_attachment_lane(
            device,
            room_id,
            channel_id,
            &context_state,
            account_id,
            membership,
            now_ms,
        )
        .map(drop)
    }

    /// Stages `attachments` for [`Self::commit_staged_attachments`] (ADR
    /// 0055 plan slice S23d): everything sending them needs short of
    /// signing. Resolves the local account's channel access, the channel's
    /// current epoch and this device's own opened key for it, then encrypts
    /// each attachment under that key off the async executor straight into
    /// the blob store's import stream, two or three at a time, and
    /// temporarily holds its ciphertext in `blobs` (see
    /// this module's own "Blocking work off the executor" and "Custody key"
    /// docs). Prepares the writer lane and its anchor, and holds the room lock for
    /// that preparation and the send path's rotation hook (ADR 0055 plan slice S32,
    /// [`Self::refresh_channel_epoch`]), which runs first so nothing is
    /// encrypted under an epoch a member who lost access still holds; a
    /// caller need not hold any lock of its own while it runs. `device`
    /// only opens the epoch key and names the author device in each
    /// attachment's own object identity; the commit must sign with that
    /// same device, since admission refuses an origin whose identity names
    /// another.
    ///
    /// `now_ms` stamps each custody row. `progress` receives the plaintext
    /// bytes read as deltas; `None` reports no progress.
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
        now_ms: u64,
        progress: Option<AttachmentUploadProgress>,
    ) -> Result<ScopedStagedAttachments, ScopedRoomError> {
        self.stage_inputs(
            device,
            blobs,
            room_id,
            channel_id,
            attachments.into_iter().map(StagingInput::from).collect(),
            now_ms,
            progress,
        )
        .await
    }

    /// [`Self::stage_attachments`] for sources in files or in memory.
    #[allow(clippy::too_many_arguments)]
    async fn stage_inputs(
        &self,
        device: &DeviceKeyBundle,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        channel_id: RoomChannelId,
        attachments: Vec<StagingInput>,
        now_ms: u64,
        progress: Option<AttachmentUploadProgress>,
    ) -> Result<ScopedStagedAttachments, ScopedRoomError> {
        // FT-08: staging encrypts and imports the whole file before the message exists, so it
        // holds the phone's background window for as long as the work runs.
        let _transfer = self.app.begin_attachment_transfer();
        crate::content_reconcile::observe_pin_changes(&self.app, blobs);
        if attachments.len() > CHANNEL_MESSAGE_ATTACHMENT_REFS {
            return Err(ScopedRoomError::TooManyAttachments {
                max: CHANNEL_MESSAGE_ATTACHMENT_REFS,
                actual: attachments.len(),
            });
        }
        for attachment in &attachments {
            let file_bytes = attachment.source.byte_len()?;
            if file_bytes == 0 || file_bytes > SCOPED_ATTACHMENT_MAX_FILE_BYTES {
                return Err(ScopedRoomError::AttachmentFileSizeInvalid {
                    max: SCOPED_ATTACHMENT_MAX_FILE_BYTES,
                    actual: file_bytes,
                });
            }
        }

        // The rotation hook and the write checks, then the channel's current
        // epoch and this device's own opened key for it.
        let (account_id, context_state, membership) =
            self.attachment_write_context(device, room_id, channel_id, now_ms)?;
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
        let writer = self.prepare_attachment_lane(
            device,
            room_id,
            channel_id,
            &context_state,
            account_id,
            membership,
            now_ms,
        )?;

        // Off the room lock and off the async executor: two or three
        // attachments encrypt straight into the blob store's import stream at
        // a time (P7 5.6). See this module's own "Custody key" doc for exactly
        // why this whole phase needs no room lock at all.
        let mut staged = Vec::with_capacity(attachments.len());
        let mut pending: VecDeque<PendingAttachment> = VecDeque::new();
        let mut attachments = attachments.into_iter();
        loop {
            while pending.len() < staging_concurrency() {
                let Some(attachment) = attachments.next() else {
                    break;
                };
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
                let content_id = derive_channel_object_id(&identity)?;
                let (sink, import) = blobs.stream_scoped_attachment_import(content_id)?;
                let source = attachment.source.clone();
                let epoch_key_handle = Arc::clone(&epoch_key);
                let progress = progress.clone();
                let task: BlockingContentTask<StreamedAttachment, ScopedRoomError> =
                    BlockingContentTask::spawn(move |_cancelled| {
                        encrypt_attachment_to_stream(
                            &epoch_key_handle,
                            &identity,
                            &source,
                            sink,
                            progress,
                        )
                    });
                pending.push_back(PendingAttachment {
                    attachment,
                    identity,
                    identity_bytes: identity_bytes.len() as u64,
                    task,
                    import,
                });
            }
            let Some(PendingAttachment {
                attachment,
                identity,
                identity_bytes,
                task,
                import,
            }) = pending.pop_front()
            else {
                break;
            };
            let StreamedAttachment { object, file_bytes } =
                task.wait().await.map_err(ScopedRoomError::from)??;
            let imported = import.complete().await?;
            let commitment = object.commitment(&identity, imported.hash)?;
            let reference_plaintext_bytes = identity_bytes.checked_add(file_bytes).ok_or(
                ScopedRoomError::AttachmentFileSizeInvalid {
                    max: SCOPED_ATTACHMENT_MAX_FILE_BYTES,
                    actual: file_bytes,
                },
            )?;

            let content_id = commitment.binding.content_id;
            let key = PhysicalBlobKey::from_bytes(*imported.hash.as_bytes());
            let bytes = commitment.binding.ciphertext_bytes;
            // Test 0.0.1 #27: the physical-blob barrier is held from the
            // import's journal record until this stage records the blob
            // itself. Content reconciliation admits a journaled blob with no
            // record as an unowned orphan under this barrier, with its own
            // clock, later than `now_ms` read before the encryption; the
            // record written below was then refused as a time regression. The
            // worker finds the record once it gets the barrier and leaves it
            // as it is.
            let blob_operation = self.app.acquire_physical_blob_operation().await;
            #[cfg(test)]
            crate::custody_hook::run(&self.app, key, bytes);
            let verified = blobs
                .record_streamed_scoped_attachment(imported, content_id, bytes)
                .await?;
            let app = Arc::clone(&self.app);
            tokio::task::spawn_blocking(move || {
                app.store()
                    .physical_blobs()
                    .admit_unowned(key, bytes, now_ms)
            })
            .await
            .map_err(ScopedRoomError::from)??;
            drop(blob_operation);

            staged.push(StagedAttachment {
                commitment,
                reference_plaintext_bytes,
                file_name: attachment.file_name,
                media_type: attachment.media_type,
                verified,
            });
            // A test hook can fail a stage after an earlier attachment's
            // import, so the earlier temporary hold's release is exercised
            // without depending on how concurrent encryption is scheduled.
            #[cfg(test)]
            if run_stage_hook(staged.len()) {
                return Err(ScopedRoomError::ContentStaging(
                    hub_store::ContentStagingError::Io {
                        operation: "test stage fault",
                        source: std::io::Error::other("test stage fault"),
                    },
                ));
            }
        }

        Ok(ScopedStagedAttachments {
            room_id,
            channel_id,
            membership,
            writer,
            epoch_id,
            attachments: staged,
            app: None,
            thread: None,
            bot_rich: None,
            forwarded: false,
            link_preview: None,
            video_posters: Vec::new(),
            completes: None,
        })
    }

    /// Completes custody outside every room/desktop owner lock. Even a failed
    /// commit may have admitted earlier origins, so consult durable exact
    /// ownership rather than the final message result. Unowned guards drop.
    ///
    /// An error here never undoes the commit before it (audit BE-03): it names
    /// the first pin that could not be named, and every attachment is still
    /// tried. A failure asks [`Self::repair_scoped_attachment_pins`] to run
    /// on the next content maintenance pass.
    pub async fn finish_staged_attachments(
        &self,
        blobs: &FilesystemBlobStore,
        staged: ScopedStagedAttachments,
    ) -> Result<(), ScopedRoomError> {
        crate::content_reconcile::observe_pin_changes(&self.app, blobs);
        let _operation = self.app.acquire_physical_blob_operation().await;
        let mut failure = None;
        for attachment in staged.attachments {
            let content_id = attachment.commitment.binding.content_id;
            let stored = attachment.verified.stored();
            let hash = stored.hash;
            let app = Arc::clone(&self.app);
            let owned = tokio::task::spawn_blocking(move || {
                app.store().physical_blobs().has_exact_owner(
                    PhysicalBlobKey::from_bytes(*hash.as_bytes()),
                    stored.ciphertext_size,
                    &hub_store::PhysicalBlobOwner {
                        kind: PhysicalBlobOwnerKind::ScopedAttachment(content_id),
                    },
                )
            })
            .await
            .map_err(ScopedRoomError::from)
            .and_then(|owned| owned.map_err(ScopedRoomError::from));
            let installed = match owned {
                Ok(true) => install_staged_pin(
                    blobs,
                    &attachment.verified,
                    hub_net::ScopedAttachmentPin { content_id, hash },
                )
                .await
                .map(drop)
                .map_err(ScopedRoomError::from),
                Ok(false) => Ok(()),
                Err(error) => Err(error),
            };
            if let Err(error) = installed {
                failure.get_or_insert(error);
            }
        }
        match failure {
            Some(error) => {
                self.app
                    .scoped_pin_repair_requested
                    .store(true, Ordering::Release);
                Err(error)
            }
            None => Ok(()),
        }
    }

    /// Names the pin of every own upload (a durable
    /// `PhysicalBlobOwnerKind::ScopedAttachment` owner) that has none, from
    /// the exact ciphertext this device already holds (audit BE-03): what a
    /// pin failure after an attachment message committed left to do. Runs
    /// only when asked -- once after every start, and again after a pin
    /// failure, until a pass names every pin it can -- so a maintenance pass
    /// with nothing to repair reads nothing. Authors nothing: the origins and
    /// their owners are already committed. An owner whose ciphertext is not
    /// complete here is only counted; no local work can repair it.
    pub async fn repair_scoped_attachment_pins(
        &self,
        blobs: &FilesystemBlobStore,
    ) -> Result<ScopedAttachmentPinRepair, ScopedRoomError> {
        let requested = &self.app.scoped_pin_repair_requested;
        requested.store(false, Ordering::Release);
        let result = self.repair_scoped_attachment_pins_now(blobs).await;
        if result.as_ref().map_or(true, |repair| repair.failed > 0) {
            requested.store(true, Ordering::Release);
        }
        result
    }

    async fn repair_scoped_attachment_pins_now(
        &self,
        blobs: &FilesystemBlobStore,
    ) -> Result<ScopedAttachmentPinRepair, ScopedRoomError> {
        crate::content_reconcile::observe_pin_changes(&self.app, blobs);
        repair_scoped_pins_page(&self.app, blobs).await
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
    /// it. A refused commit leaves unsigned ciphertexts temporarily held
    /// until completion or drop; stage again to send. Every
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
    ///
    /// Audit BE-04: everything the message body refuses on its own -- a
    /// caption over its bound, a message with neither text nor files, a
    /// reference's shape, the whole body over its ceiling -- is refused
    /// first, before the room lock and before any origin is signed, so such a
    /// refusal publishes no origin and creates no own upload.
    #[allow(clippy::too_many_arguments)]
    pub fn commit_staged_attachments(
        &self,
        device: &DeviceKeyBundle,
        staged: &mut ScopedStagedAttachments,
        text: &str,
        refs: &[TextRef],
        reply_to: Option<RoomOperationId>,
        now_ms: u64,
    ) -> Result<ScopedMessageSent, ScopedRoomError> {
        self.commit_staged_message(device, staged, text, refs, reply_to, None, now_ms)
    }

    /// Signs and commits what [`Self::stage_attachments`] staged as one
    /// sticker message: exactly one attachment and the given marker, no
    /// caption. Everything [`Self::commit_staged_attachments`] documents
    /// applies unchanged.
    pub(super) fn commit_staged_sticker(
        &self,
        device: &DeviceKeyBundle,
        staged: &mut ScopedStagedAttachments,
        marker: hub_core::sticker::StickerMarker,
        reply_to: Option<RoomOperationId>,
        now_ms: u64,
    ) -> Result<ScopedMessageSent, ScopedRoomError> {
        if staged.attachments.len() != 1
            || staged.attachments[0].media_type.as_str() != "image/webp"
        {
            return Err(ScopedRoomError::InvalidSticker);
        }
        self.commit_staged_message(device, staged, "", &[], reply_to, Some(marker), now_ms)
    }

    #[allow(clippy::too_many_arguments)]
    fn commit_staged_message(
        &self,
        device: &DeviceKeyBundle,
        staged: &mut ScopedStagedAttachments,
        text: &str,
        refs: &[TextRef],
        reply_to: Option<RoomOperationId>,
        sticker: Option<hub_core::sticker::StickerMarker>,
        now_ms: u64,
    ) -> Result<ScopedMessageSent, ScopedRoomError> {
        let room_id = staged.room_id;
        let channel_id = staged.channel_id;
        let membership = staged.membership;
        let writer = staged.writer;
        let epoch_id = staged.epoch_id;
        let app = staged.app.clone();
        let attachments = &staged.attachments;
        attachment_message_body(
            scoped_attachment_caption(text)?,
            attachments
                .iter()
                .map(|attachment| attachment.reference(UNSIGNED_ORIGIN_PLACEHOLDER))
                .collect(),
            &[],
            app.clone(),
            reply_to.map(|target_operation_id| ChannelMessageReplyReference {
                ext: Default::default(),
                version: WireVersion::new(),
                target_operation_id,
            }),
            sticker.clone(),
            staged.thread,
            staged.bot_rich.as_ref(),
            staged.forwarded,
            None,
            &staged.video_posters,
        )?;
        if staged.bot_rich.is_some()
            && !super::member_profiles::local_automated(&self.app, self.local_account_id()?)
        {
            return Err(ScopedRoomError::NotABot);
        }

        // The room lock, held for exactly the remaining synchronous work:
        // re-checking what the stage relied on, authoring and committing
        // every attachment's own origin publication (each depending on the
        // one before it as its causal predecessor), then the referencing
        // message. No `.await` occurs anywhere in this method.
        self.pay_due_rotation_before_lock(device, room_id, channel_id, now_ms);
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);
        self.settle_permissions_held(room_id, PermissionTarget::Channel(channel_id))?;
        self.refresh_channel_epoch(device, room_id, channel_id, now_ms)?;

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let manifest_id = local_authority.current_manifest().manifest_id;
        let store = self.app.store();
        let context_state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&context_state, room_id, account_id)?;
        // #220: the caption's references, made as a message's are; the
        // rewrite never adds a character, so the caption stays in bounds.
        let (text, refs) =
            super::text_refs::author_text_refs(&context_state, account_id, channel_id, text, refs);
        let caption = scoped_attachment_caption(&text)?;
        let text = text.as_str();
        // A preview that no longer fits the caption as authored is left out.
        let files: Vec<_> = staged
            .attachments
            .iter()
            .map(|attachment| {
                crate::link_preview::space_preview_attachment(
                    attachment.media_type.as_str(),
                    attachment.file_name.as_str(),
                    attachment.reference_plaintext_bytes,
                )
            })
            .collect();
        let link_preview = staged
            .link_preview
            .clone()
            .filter(|preview| sticker.is_none() && preview.for_message(text, &files).is_ok());
        // Posters that do not pass a reader's check are left out, never the message.
        let video_posters = if hub_core::video_poster::validate_video_posters(
            &staged.video_posters,
            &files,
        )
        .is_ok()
            && sticker.is_none()
            && app.is_none()
        {
            staged.video_posters.clone()
        } else {
            Vec::new()
        };
        // A thumbnail message whose preview was dropped would leave the picture as a plain file:
        // nothing is signed, and the caller sends the text alone.
        if staged.link_preview.is_some() && link_preview.is_none() {
            return Err(ScopedRoomError::LinkPreviewDropped);
        }
        let reply_to = reply_to
            .map(|target| self.require_reply_target(room_id, channel_id, target))
            .transpose()?;
        require_text_channel(&context_state, channel_id)?;
        require_attachment_write(&context_state, room_id, channel_id, account_id)?;
        let thread = staged.thread;
        match thread {
            Some(anchor) => {
                self.require_thread_writable(&context_state, account_id, channel_id, anchor)?;
            }
            None if context_state.channel_type(channel_id)
                == Some(hub_core::room_scoped_control::RoomChannelType::FORUM) =>
            {
                return Err(ScopedRoomError::ThreadNotFound);
            }
            None => {}
        }
        let current_membership =
            authoring::writing_membership(&context_state, room_id, channel_id, account_id)?;
        // P-MODERATION-SCALE: never signed earlier than the lane's last
        // operation, nor sent when a pacing rule would leave it without
        // effect.
        // #37: after the channel's newest message, then the lane's own floor.
        let stamp = index::message_stamp(&self.app, room_id, channel_id, now_ms);
        let now_ms = self.lane_time(&context_state, writer, account_id, device, stamp)?;
        self.refuse_paced_send(
            &context_state,
            channel_id,
            account_id,
            current_membership,
            now_ms,
        )?;
        // Test round 1, T34: an honest sender refuses a caption the word
        // filter blocks, before anything is signed; 6e E3: and attachments
        // from a newcomer on probation.
        self.refuse_blocked_text(&context_state, text, &refs)?;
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
        let until = self.authoring_newcomer_until(device, writer, now_ms)?;
        self.refuse_newcomer_attachments(room_id, until)?;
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
        for attachment in attachments {
            let (author_seq, previous) = authoring::next_author_step(
                store,
                writer,
                account_id,
                device.device_id(),
                device.generation(),
            )?;
            let causal_parents = authoring::causal_parents_excluding(store, writer, previous)?;
            let publication = ChannelObjectPublication {
                ext: Default::default(),
                version: WireVersion::new(),
                kind: ChannelPublicationKind::ATTACHMENT,
                commitment: attachment.commitment.clone(),
                original_create_operation_id: None,
                epoch_id,
            };
            let operation_authority = authoring::writer_authority(room_id, channel_id, membership)?;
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
            self.commit_operations_with_custody(
                room_id,
                vec![signed],
                Vec::new(),
                &authorities,
                Vec::new(),
                Some(now_ms),
            )?;

            attachment_refs.push(attachment.reference(origin_operation_id));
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
        let payload_bytes = attachment_message_body(
            caption,
            attachment_refs,
            &refs,
            app,
            reply_to,
            sticker,
            thread,
            staged.bot_rich.as_ref(),
            staged.forwarded,
            link_preview.as_ref(),
            &video_posters,
        )?;
        let encrypted = hub_crypto::encrypt_channel_object_with_epoch(
            &epoch_key,
            &object_identity,
            &payload_bytes,
            &mut entropy,
        )?;

        let publication = ChannelObjectPublication {
            ext: Default::default(),
            version: WireVersion::new(),
            kind: ChannelPublicationKind::MESSAGE_CREATED,
            commitment: encrypted.commitment.clone(),
            original_create_operation_id: None,
            epoch_id,
        };
        let message_authority = authoring::writer_authority(room_id, channel_id, membership)?;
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
        let invalidation = vec![StateInvalidationScope::SpaceChannel {
            room_id,
            channel_id,
        }];
        match staged.completes {
            // FE-02: the request's unsent row goes and its receipt stays, in this one write.
            Some(request) => self.commit_operations_inner(
                room_id,
                vec![signed],
                vec![object],
                &authorities,
                invalidation,
                None,
                Some((
                    request,
                    hub_store::SendReceipt::Space {
                        room_id,
                        channel_id,
                        message_id,
                        operation_id,
                    },
                )),
                None,
                None,
            )?,
            None => self.commit_one(room_id, signed, vec![object], &authorities, invalidation)?,
        }
        if let Some(anchor) = thread {
            self.note_thread_sent(room_id, anchor, now_ms, operation_id);
        }

        Ok(ScopedMessageSent {
            message_id,
            operation_id,
        })
    }
}

impl StagedAttachment {
    /// The message's reference to this attachment's origin `origin_operation_id`.
    fn reference(&self, origin_operation_id: RoomOperationId) -> ChannelMessageAttachmentReference {
        ChannelMessageAttachmentReference {
            version: WireVersion::new(),
            origin_operation_id,
            content_id: self.commitment.binding.content_id,
            ciphertext_blob_hash: self.commitment.binding.ciphertext_blob_hash,
            ciphertext_bytes: self.commitment.binding.ciphertext_bytes,
            plaintext_bytes: self.reference_plaintext_bytes,
            file_name: self.file_name.clone(),
            media_type: self.media_type.clone(),
            ext: Default::default(),
        }
    }
}

/// The framed plaintext of a message with attachments: `caption` with its
/// `text_refs` (#220), the `references` to its origins and the message it
/// answers, refused as
/// [`ChannelMessageBody::encode`] refuses it. The one builder of that body,
/// so the check before the first origin (audit BE-04) and the body finally
/// encrypted cannot disagree.
#[allow(clippy::too_many_arguments)]
fn attachment_message_body(
    caption: Option<ChannelMessageText>,
    references: Vec<ChannelMessageAttachmentReference>,
    text_refs: &[TextRef],
    app: Option<hub_core::webxdc::WebxdcAppMeta>,
    reply_to: Option<ChannelMessageReplyReference>,
    sticker: Option<hub_core::sticker::StickerMarker>,
    thread: Option<RoomOperationId>,
    rich: Option<&super::ScopedBotRich>,
    forwarded: bool,
    link_preview: Option<&hub_core::link_preview::LinkPreview>,
    video_posters: &[hub_core::video_poster::VideoPoster],
) -> Result<Vec<u8>, ScopedRoomError> {
    let mut ext = ChannelMessagePayloadExt {
        link_preview: link_preview.cloned(),
        video_posters: (!video_posters.is_empty())
            .then(|| hub_core::video_poster::VideoPosters::new(video_posters.to_vec()))
            .transpose()
            .map_err(|_| ScopedRoomError::AttachmentSourceChanged)?,
        ..Default::default()
    };
    ext.set_text_refs(text_refs);
    ext.app = app;
    ext.sticker = sticker;
    ext.thread = thread.map(Some);
    ext.forwarded = forwarded.then_some(());
    if let Some(rich) = rich {
        ext.embeds = rich.embeds.clone();
        ext.components = rich.components.clone();
    }
    let payload = ChannelMessagePayload {
        ext,
        version: WireVersion::new(),
        text: caption,
        attachments: BoundedVec::new(references)?,
    };
    Ok(ChannelMessageBody { payload, reply_to }.encode()?)
}

/// One attachment waiting for its encryption and import to finish; at most
/// [`STAGING_CONCURRENCY`] are in flight.
struct PendingAttachment {
    attachment: StagingInput,
    identity: ChannelObjectIdentity,
    /// The canonical identity prefix's own byte count, added to the file's.
    identity_bytes: u64,
    task: BlockingContentTask<StreamedAttachment, ScopedRoomError>,
    import: hub_net::CiphertextImport,
}

/// One attachment's off-executor encryption result: its content identity and
/// ciphertext size, and the plain file byte count (excludes the identity
/// prefix -- see [`hub_crypto::VerifiedChannelAttachment::file_bytes`]'s own
/// doc comment for the symmetric fact on open).
struct StreamedAttachment {
    object: hub_crypto::StreamedChannelObject,
    file_bytes: u64,
}

/// Runs entirely on a blocking thread (see this module's own "Blocking work
/// off the executor" doc): opens `source`, hashes its plaintext once (the
/// container manifest sits before the chunks and the import stream cannot
/// seek back), then stream-encrypts it under `epoch_key`/`identity` straight
/// into `sink`. No staging file and no ciphertext hash pass exist; the hash
/// comes from the blob import.
fn encrypt_attachment_to_stream(
    epoch_key: &ChannelEpochKey,
    identity: &ChannelObjectIdentity,
    source: &StagingSource,
    sink: CiphertextSink,
    progress: Option<AttachmentUploadProgress>,
) -> Result<StreamedAttachment, ScopedRoomError> {
    match source {
        StagingSource::File(path) => {
            let mut file = ContentSourceFile::open(path)?;
            let file_bytes = file.byte_len();
            encrypt_reader_to_stream(
                epoch_key,
                identity,
                file.reader(),
                file_bytes,
                sink,
                progress,
            )
        }
        StagingSource::Memory(bytes) => encrypt_reader_to_stream(
            epoch_key,
            identity,
            &mut std::io::Cursor::new(&bytes[..]),
            bytes.len() as u64,
            sink,
            progress,
        ),
    }
}

/// [`encrypt_attachment_to_stream`] over one opened source of `file_bytes`.
fn encrypt_reader_to_stream(
    epoch_key: &ChannelEpochKey,
    identity: &ChannelObjectIdentity,
    reader: &mut (impl std::io::Read + Seek),
    file_bytes: u64,
    mut sink: CiphertextSink,
    progress: Option<AttachmentUploadProgress>,
) -> Result<StreamedAttachment, ScopedRoomError> {
    let plaintext_blake3 =
        hub_crypto::channel_attachment_plaintext_hash(identity, reader, file_bytes)?;
    reader.seek(SeekFrom::Start(0))?;
    let mut entropy = OsEntropy;
    let object = hub_crypto::encrypt_channel_attachment_stream_with_epoch(
        epoch_key,
        identity,
        file_bytes,
        plaintext_blake3,
        &mut UploadProgressReader::new(reader, progress.as_ref()),
        &mut sink,
        &mut entropy,
    )
    .map_err(streamed_attachment_error)?;
    Ok(StreamedAttachment { object, file_bytes })
}

/// Maps the channel cipher's failure: a source that changed between the hash
/// and encrypt passes -- a different hash or a different size -- is
/// [`ScopedRoomError::AttachmentSourceChanged`]; anything else is a
/// channel-object crypto fault.
fn streamed_attachment_error(error: ChannelObjectCryptoError) -> ScopedRoomError {
    match error {
        ChannelObjectCryptoError::Content(
            ContentCryptoError::PlaintextHashMismatch | ContentCryptoError::PlaintextSizeMismatch,
        ) => ScopedRoomError::AttachmentSourceChanged,
        error => ScopedRoomError::ChannelObjectCrypto(error),
    }
}

/// Names the persistent pin of one committed origin's staged ciphertext.
async fn install_staged_pin(
    blobs: &FilesystemBlobStore,
    verified: &hub_net::VerifiedSpaceBlobDownload,
    pin: hub_net::ScopedAttachmentPin,
) -> Result<hub_net::SpaceAttachmentPinInstall, hub_net::BlobStoreError> {
    #[cfg(test)]
    if PIN_INSTALL_FAULT.with(std::cell::Cell::get) {
        return Err(hub_net::BlobStoreError::IncompleteScopedAttachment);
    }
    blobs
        .install_verified_scoped_attachment_pin(verified, pin)
        .await
}

#[cfg(test)]
thread_local! {
    /// Fails every pin [`install_staged_pin`] names, as a failing tag write would.
    static PIN_INSTALL_FAULT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
#[cfg(test)]
pub(super) struct PinInstallFaultGuard;
#[cfg(test)]
impl Drop for PinInstallFaultGuard {
    fn drop(&mut self) {
        PIN_INSTALL_FAULT.with(|fault| fault.set(false));
    }
}
#[cfg(test)]
pub(super) fn fail_pin_installs() -> PinInstallFaultGuard {
    PIN_INSTALL_FAULT.with(|fault| fault.set(true));
    PinInstallFaultGuard
}

#[cfg(test)]
thread_local! {
    /// Runs after each staged attachment with the staged count; `true` fails
    /// the stage there.
    #[expect(clippy::type_complexity, reason = "The thread-local fixture hook mutates one exact stage boundary.")]
    static STAGE_HOOK: std::cell::RefCell<Option<Box<dyn FnMut(usize) -> bool>>> =
        std::cell::RefCell::new(None);
}
#[cfg(test)]
pub(super) struct StageHookGuard;
#[cfg(test)]
impl Drop for StageHookGuard {
    fn drop(&mut self) {
        STAGE_HOOK.with(|slot| slot.borrow_mut().take());
    }
}
#[cfg(test)]
pub(super) fn set_stage_hook(hook: Box<dyn FnMut(usize) -> bool>) -> StageHookGuard {
    STAGE_HOOK.with(|slot| *slot.borrow_mut() = Some(hook));
    StageHookGuard
}
#[cfg(test)]
fn run_stage_hook(count: usize) -> bool {
    STAGE_HOOK.with(|slot| slot.borrow_mut().as_mut().is_some_and(|hook| hook(count)))
}
/// Makes the second origin's commit fail on its custody size while its
/// message reference stays well formed (its plaintext count moves with it),
/// so only the origin commit, not the body check before it, refuses it.
#[cfg(test)]
pub(super) fn damage_second_staged_binding(staged: &mut ScopedStagedAttachments) {
    staged.attachments[1].commitment.binding.ciphertext_bytes += 1;
    staged.attachments[1].reference_plaintext_bytes += 1;
}
pub(crate) async fn repair_scoped_pins_page(
    app: &crate::HubApp,
    blobs: &FilesystemBlobStore,
) -> Result<ScopedAttachmentPinRepair, ScopedRoomError> {
    let jobs =
        crate::run_store_work(|| app.store().content_pins().pending_scoped_pin_transitions())?;
    if jobs.is_empty() {
        return Ok(ScopedAttachmentPinRepair::default());
    }
    let _operation = app.acquire_physical_blob_operation().await;
    let mut repair = ScopedAttachmentPinRepair::default();
    for job in &jobs {
        let (content_id, hash) = (&job.content_id, &job.hash);
        let record = crate::run_store_work(|| {
            app.store()
                .physical_blobs()
                .get(hub_store::PhysicalBlobKey::from_bytes(*hash.as_bytes()))
        })?;
        let owned = if let Some(record) = &record {
            scoped_pin_has_owner(app, *content_id, record)?
        } else {
            false
        };
        let actual = blobs.scoped_attachment_pin(*content_id).await?;
        if owned {
            if actual
                == Some(hub_net::ScopedAttachmentPin {
                    content_id: *content_id,
                    hash: *hash,
                })
            {
                crate::run_store_work(|| app.store().content_pins().finish_scoped_pin_check(job))?;
                continue;
            }
            match repair_scoped_attachment_pin(app, blobs, *content_id, record.as_ref().unwrap())
                .await
            {
                Ok(PinRepair::Named) => {
                    repair.repaired += 1;
                    crate::run_store_work(|| {
                        app.store().content_pins().finish_scoped_pin_check(job)
                    })?;
                }
                Ok(PinRepair::NotHeld) => {
                    repair.missing += 1;
                    crate::run_store_work(|| {
                        app.store().content_pins().finish_scoped_pin_check(job)
                    })?;
                }
                Ok(PinRepair::NoOwner) => {}
                Err(error) => {
                    tracing::warn!(?error, "a scoped attachment pin repair was deferred");
                    repair.failed += 1;
                }
            }
        } else {
            // A download whose owner is not committed yet must finish first.
            if app.content_lifecycle.when_idle(|| ()).is_none() {
                continue;
            }
            if let Some(actual) = actual {
                if actual.hash != *hash {
                    repair.failed += 1;
                    continue;
                }
                blobs.remove_scoped_attachment_pin_if_hash(actual).await?;
            }
            crate::run_store_work(|| {
                app.store()
                    .content_pins()
                    .acknowledge_absent_scoped_pin(job)
            })?;
        }
    }
    if let Some(last) = jobs.last() {
        crate::run_store_work(|| {
            app.store()
                .content_pins()
                .advance_scoped_pin_transition_cursor(last.content_id)
        })?;
    }
    Ok(repair)
}

fn scoped_pin_has_owner(
    app: &crate::HubApp,
    content: ContentId,
    record: &PhysicalBlobRecord,
) -> Result<bool, ScopedRoomError> {
    for kind in [
        PhysicalBlobOwnerKind::ScopedAttachment(content),
        PhysicalBlobOwnerKind::ScopedAttachmentCopy(content),
        PhysicalBlobOwnerKind::ScopedAttachmentMirror(content),
    ] {
        if crate::run_store_work(|| {
            app.store().physical_blobs().has_exact_owner(
                record.key,
                record.exact_bytes,
                &hub_store::PhysicalBlobOwner { kind },
            )
        })? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Names one own upload's missing pin. Rechecks the owner first, under
/// the caller's physical-blob barrier, as
/// [`ScopedRoomUseCases::finish_staged_attachments`] does.
async fn repair_scoped_attachment_pin(
    app: &crate::HubApp,
    blobs: &FilesystemBlobStore,
    content_id: ContentId,
    record: &PhysicalBlobRecord,
) -> Result<PinRepair, ScopedRoomError> {
    let owned = scoped_pin_has_owner(app, content_id, record)?;
    if !owned {
        return Ok(PinRepair::NoOwner);
    }
    let hash = CiphertextBlobHash::from_bytes(*record.key.as_bytes());
    let verified = match blobs
        .prepare_space_blob_fetch(hash, record.exact_bytes)
        .await?
    {
        hub_net::SpaceBlobFetchPreparation::Local(verified) => verified,
        hub_net::SpaceBlobFetchPreparation::Remote(_) => return Ok(PinRepair::NotHeld),
    };
    install_staged_pin(
        blobs,
        &verified,
        hub_net::ScopedAttachmentPin { content_id, hash },
    )
    .await?;
    Ok(PinRepair::Named)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file that changed size between the hash and encrypt passes is the
    /// same source change as one whose bytes changed, so the person gets the
    /// "select it again" copy instead of a generic crypto error.
    #[test]
    fn a_file_that_changed_size_is_reported_as_a_source_change() {
        for error in [
            ContentCryptoError::PlaintextHashMismatch,
            ContentCryptoError::PlaintextSizeMismatch,
        ] {
            assert!(matches!(
                streamed_attachment_error(ChannelObjectCryptoError::Content(error)),
                ScopedRoomError::AttachmentSourceChanged
            ));
        }
        assert!(matches!(
            streamed_attachment_error(ChannelObjectCryptoError::CiphertextLengthMismatch),
            ScopedRoomError::ChannelObjectCrypto(_)
        ));
    }
}
