//! Scoped-room desktop commands for message attachments (ADR 0055 plan
//! slice S7b1c): sending a message with attachments, fetching a peer's
//! attachment ciphertext over the network, exporting an already-local
//! attachment to a folder the user picks, and (plan slice T4) reading one's
//! plaintext into memory for the in-app viewer. Beside `scoped_spaces.rs`'s own
//! S7b1a methods and `scoped_space_settings.rs`'s own S7b1b methods rather
//! than folding into either file. Reuses `scoped_spaces.rs`'s id parsers and
//! `ScopedRoomError`/`ScopedProjectionError` mapping
//! (`super::scoped_spaces::{…}`, `pub(super)` there for exactly this reuse)
//! rather than duplicating them; this file adds its own mapping only for the
//! two error types those two files never had to bucket: this crate's own
//! local `AttachmentSelectionError` (`state/attachment_selections.rs`, the
//! protocol-agnostic selection registry) and hub-app's own
//! `ScopedAttachmentFetchError`, plus this file's own network error enum in
//! `network/scoped_attachment.rs`.
//! Like its two siblings, every response here is flat and carries no room
//! revision -- the scoped protocol has none (see the plan doc's "no scoped
//! analogue, by design").
//!
//! # The selection registry is reused, not reinvented
//!
//! `state/attachment_selections.rs`'s `AttachmentSelectionRegistry` binds a
//! selection to an account, session, Space id and channel id, so the
//! frontend builds a selection for a scoped channel with the
//! `pick_space_attachments`/`discard_space_attachment_selection`/
//! `remove_space_attachment_selection_file` commands.
//! [`DesktopState::scoped_send_attachments`] below only ever *consumes* a
//! selection those commands already built: picking
//! (`register_space_attachment_selection`) and sending stay apart.
//!
//! # An attachment's file name is a peer's data, not this device's
//!
//! [`sanitize_export_file_name`] is the one non-negotiable security
//! step in this file: `reference.file_name`, read back out of a decrypted
//! `MESSAGE_CREATED`/`MESSAGE_EDITED` payload, is exactly what the
//! message's *author* -- any other member of the channel -- chose to claim,
//! never independently checked against anything (see
//! [`hub_app::ScopedMessageAttachmentReference`]'s own doc comment). It is
//! never joined onto `scoped_export_attachment`'s destination folder without
//! that check running first.

use hub_core::sync::LockExt;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use hub_app::{
    ScopedAttachmentFetchError, ScopedAttachmentState, ScopedAttachmentTransferError,
    ScopedMessageAttachmentReference, ScopedMessageContent, ScopedMessageSent,
    ScopedOutgoingAttachment,
};
use hub_core::ids::{RoomChannelId, RoomId, RoomOperationId};
use hub_crypto::DeviceKeyBundle;
use serde::{Deserialize, Serialize};

use crate::network::DesktopScopedAttachmentFetchNetworkError;

use super::attachment_safety::{
    ReceivedAttachmentExpectedMetadata, ReceivedAttachmentFetchPurpose,
    map_attachment_fetch_intent_error,
};
use super::attachment_selections::{
    AttachmentSelectionError, AttachmentSelectionLease, SelectionTarget,
};
use super::scoped_fetch_cancellation::ScopedFetchScope;
use super::scoped_spaces::{
    ScopedErrorKind, map_scoped_projection_error, map_scoped_room_error, parse_scoped_channel_id,
    parse_scoped_mentions, parse_scoped_operation_id, parse_scoped_room_id, scoped_invalid_input,
    scoped_room_error_kind, scoped_stale_binding,
};
use super::{DesktopState, DesktopStateError, NetworkOperationContext, encode_id, now_ms};

/// The media type an outgoing attachment claims when its extension is not
/// one [`scoped_attachment_media_type`] recognises. The selection registry
/// carries only a path, a validated name and a size, and
/// `hub_app::ScopedOutgoingAttachment::media_type` is not optional.
const SCOPED_ATTACHMENT_FALLBACK_MEDIA_TYPE: &str = "application/octet-stream";

/// The longest file name an export writes, in bytes: the common limit of
/// NTFS, ext4 and APFS for one path component.
const SCOPED_ATTACHMENT_EXPORT_FILE_NAME_MAX_BYTES: usize = 255;

/// How many `name (n).ext` variants an export tries before giving up when
/// the plain name is already taken in the chosen folder.
const SCOPED_ATTACHMENT_EXPORT_NAME_ATTEMPTS: u32 = 99;

/// Used when a peer's file name sanitizes to nothing at all.
const SCOPED_ATTACHMENT_EXPORT_FALLBACK_NAME: &str = "attachment";

/// The file name of an app room's carried state (Yapps compaction).
const APP_STATE_FILE_NAME: &str = "yapp-state.json";

/// The most plaintext one preview returns, in bytes: 100 MiB. The whole file
/// is held in memory and handed to the webview as one buffer, so a larger one
/// is refused (plan slice T4) and the viewer offers a save instead.
pub(super) const SCOPED_ATTACHMENT_PREVIEW_MAX_BYTES: u64 = 100 * 1024 * 1024;

/// Windows device names, reserved with or without an extension and in any
/// case, so a file named `con.txt` would address the console instead of a
/// file. Superscript digits are reserved too.
const WINDOWS_RESERVED_DEVICE_NAMES: [&str; 32] = [
    "CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$", "COM0", "COM1", "COM2", "COM3", "COM4",
    "COM5", "COM6", "COM7", "COM8", "COM9", "COM¹", "COM²", "COM³", "LPT0", "LPT1", "LPT2", "LPT3",
    "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9", "LPT¹", "LPT²", "LPT³",
];

// -- Response DTOs and input types --
//
// Flat and explicit, matching `scoped_spaces.rs`/`scoped_space_settings.rs`'s
// own convention: no legacy fields, no room revision, fields left unmarked
// `pub` (private to this module -- an external caller only ever sees these
// through `Serialize`).

/// Names a selection the picker commands built (`selectionToken`) at the
/// generation the frontend last saw (`generation`).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScopedAttachmentSelectionRef {
    selection_token: String,
    generation: u32,
    /// The sender agreed to send files whose metadata cannot be removed.
    #[serde(default)]
    allow_unstripped: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedSendAttachmentsResponse {
    message_id: String,
    pub(crate) operation_id: String,
}

/// `waiting` is true when no holder could serve the file and it now waits for
/// one (`hub_app::AccountAttachmentFetcher::wait_for_holder`): `fetched` is
/// then false, and the channel reads the attachment `waiting` until a retry
/// fetches it or the wait ends.
///
/// `fetched` is true both when this call actually downloaded the
/// attachment's ciphertext and when this device already held it locally --
/// the same "already have it" fold [`DesktopState::scoped_fetch_space_avatar`]
/// already applies (see this method's own doc). The remaining fields mirror
/// [`hub_app::ScopedAttachmentFetchOutcome`] honestly: `None` exactly when
/// this call folded an "already available" refusal into success rather than
/// completing a fresh fetch, since there is then no freshly-resolved
/// ciphertext identity or provider to report and this never fabricates one
/// the caller did not already have from its own last channel read.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedFetchAttachmentResponse {
    fetched: bool,
    waiting: bool,
    content_id: Option<String>,
    ciphertext_blob_hash: Option<String>,
    ciphertext_bytes: Option<u64>,
    provider_account_id: Option<String>,
}

impl ScopedFetchAttachmentResponse {
    fn already_available() -> Self {
        Self {
            fetched: true,
            waiting: false,
            content_id: None,
            ciphertext_blob_hash: None,
            ciphertext_bytes: None,
            provider_account_id: None,
        }
    }

    fn waiting_for_holder() -> Self {
        Self {
            fetched: false,
            waiting: true,
            content_id: None,
            ciphertext_blob_hash: None,
            ciphertext_bytes: None,
            provider_account_id: None,
        }
    }

    /// Test-only (the bot swarm's file checks, `swarm_hooks`): whether the file
    /// waits for a holder rather than being here.
    #[cfg(feature = "swarm-hooks")]
    #[must_use]
    pub const fn waits_for_holder(&self) -> bool {
        self.waiting
    }
}

/// What `scoped_cancel_attachment_wait` and `scoped_cancel_attachment_fetch`
/// answer: whether the file was waiting for a holder (or, for the latter,
/// downloading) until now.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedCancelAttachmentResponse {
    cancelled: bool,
}

/// What `scoped_retry_attachment_wait` answers: whether the file waited and is tried now.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedRetryAttachmentResponse {
    retried: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedExportAttachmentResponse {
    pub(super) destination: String,
    pub(super) file_bytes: u64,
}

// -- Error mapping --
//
// `AttachmentSelectionError`/`ScopedAttachmentFetchError` are the only two
// hub-app-adjacent error types `scoped_spaces.rs`/`scoped_space_settings.rs`
// never had to bucket; every `ScopedRoomError` variant this file's own
// calls (`stage_attachments`/`commit_staged_attachments`/
// `export_scoped_attachment`) can produce -- including
// `AttachmentOriginNotFound`, `TooManyAttachments`,
// `AttachmentFileSizeInvalid`, `StagedAttachmentsStale`,
// `AttachmentExportDestinationInvalid` -- is bucketed by `scoped_spaces.rs`'s
// own `scoped_room_error_kind`, so this file adds no `ScopedRoomError` arm
// of its own.

/// Every [`AttachmentSelectionError`] variant, bucketed for this file's
/// generic `scoped_*` error surface the same way
/// `state/attachment_selections.rs`'s own `map_attachment_selection_error`
/// buckets it for the picker commands --
/// `Invalid`/`Expired`/`InUse`/`Capacity` are all a caller-visible selection
/// token that no longer resolves to anything usable, so all four fold to
/// `InvalidInput` (matching this codebase's own precedent of bucketing a
/// resource-limit refusal as `InvalidInput` too, see
/// `scoped_spaces.rs`'s own `scoped_room_error_kind`'s `Limit`/
/// `TooManyAttachments` arm); `SourceUnavailable` -- the local file a
/// selection named has since gone missing or changed shape -- is a local
/// storage-layer fact, not a malformed request, so it is `StorageUnavailable`;
/// `EntropyUnavailable` cannot be the caller's fault at all, so it is
/// `Internal`.
///
/// Except `Invalid` and `Expired`: they carry the picker's own codes
/// (`space_attachment_selection_invalid`/`_expired`), which the composer
/// reads to drop the dead token and ask for the files again. Bucketed as
/// `scoped_invalid_input`, a selection that outlived its 10 minutes was sent
/// again on every retry and failed every time.
fn map_scoped_attachment_selection_error(error: AttachmentSelectionError) -> DesktopStateError {
    use AttachmentSelectionError as E;
    let kind = match error {
        E::Invalid => return DesktopStateError::SpaceAttachmentSelectionInvalid,
        E::Expired => return DesktopStateError::SpaceAttachmentSelectionExpired,
        E::InUse | E::Capacity => ScopedErrorKind::InvalidInput,
        E::SourceUnavailable => ScopedErrorKind::StorageUnavailable,
        E::EntropyUnavailable => ScopedErrorKind::Internal,
    };
    DesktopStateError::Scoped(kind)
}

/// Every [`ScopedAttachmentFetchError`] variant bucketed for this file's
/// generic `scoped_*` error surface, mirroring
/// `scoped_space_settings.rs`'s own `scoped_space_avatar_fetch_error_kind`
/// as closely as the two types' own shapes allow. `MessageNotFound`/
/// `AttachmentNotReferenced` are a stale or mistyped id, matching this
/// codebase's own `NotFound` precedent for "a caller can only ever have
/// this id by already having observed it" (see `scoped_spaces.rs`'s own
/// `ScopedRoomError::InviteNotFound` doc). `MessageDeleted`/
/// `ReferenceUnresolved`/`AttachmentPending`/`AttachmentInvalid` all refuse
/// to proceed given the referencing message or reference's own *current*
/// state rather than anything wrong with the request itself -- the same
/// `Rejected` bucket `scoped_spaces.rs`'s own `scoped_room_error_kind`
/// already gives `ScopedRoomError::Pending`. `AlreadyAvailable` is
/// intercepted before this is ever reached by
/// [`DesktopState::scoped_fetch_attachment`] (see that method's own doc for
/// why "this device already has it" is folded into an ordinary
/// `fetched: true` success rather than surfaced as a caller-visible error),
/// so that arm is unreachable from this file's own call site; it is still
/// given an honest bucket rather than `unreachable!()` so this stays a
/// total, independently correct mapping of the type it names, matching
/// `scoped_space_avatar_fetch_error_kind`'s own identical precedent for its
/// own `AlreadyAvailable` arm.
fn scoped_attachment_fetch_error_kind(error: &ScopedAttachmentFetchError) -> ScopedErrorKind {
    use ScopedAttachmentFetchError as E;
    match error {
        E::Projection(inner) => scoped_projection_error_kind(inner),
        E::ContentUnavailable => ScopedErrorKind::AttachmentContentUnavailable,
        E::NoConnectedPeer => ScopedErrorKind::AttachmentNoConnectedPeer,
        E::EveryPeerRefused(_) => ScopedErrorKind::AttachmentPeersRefused,
        E::EveryTransferFailed(ScopedAttachmentTransferError::PeerLacksProtocol) => {
            ScopedErrorKind::PeerNeedsUpdate
        }
        // A step that outlived its deadline ended the fetch: retry it.
        E::EveryTransferFailed(_) | E::Stalled(_) | E::Paused => {
            ScopedErrorKind::AttachmentTransfersFailed
        }
        E::MessageNotFound | E::AttachmentNotReferenced => ScopedErrorKind::NotFound,
        E::MessageDeleted
        | E::ReferenceUnresolved
        | E::AttachmentPending
        | E::AttachmentInvalid => ScopedErrorKind::Rejected,
        E::NewcomerFileHeld => ScopedErrorKind::AttachmentNewcomerHeld,
        E::AlreadyAvailable => ScopedErrorKind::Internal,
        E::BlobStore(_) | E::PhysicalBlob(_) => ScopedErrorKind::StorageUnavailable,
        E::ClockUnavailable => ScopedErrorKind::Internal,
        E::Intent(_) => ScopedErrorKind::InvalidInput,
    }
}

/// A local, independent copy of `scoped_spaces::map_scoped_projection_error`'s
/// own `Room`/`Publication`/`MissingMessageIdentity` bucketing, needed here
/// only for its [`ScopedErrorKind`] half: that function returns a
/// [`DesktopStateError`] directly, one level higher than what
/// [`scoped_attachment_fetch_error_kind`] needs to compose with its own
/// sibling arms. The same "own trimmed copy rather than reaching across a
/// module boundary neither needs to cross for any other reason" precedent
/// `scoped_space_settings.rs`'s own `parse_scoped_category_id` doc already
/// sets for `decode_hex_32`.
fn scoped_projection_error_kind(error: &hub_app::ScopedProjectionError) -> ScopedErrorKind {
    use hub_app::ScopedProjectionError as E;
    match error {
        E::Room(inner) => scoped_room_error_kind(inner),
        E::Publication(_) | E::MissingMessageIdentity => ScopedErrorKind::Internal,
    }
}

/// What a fetch `scoped_cancel_attachment_fetch` ended answers: the DM file
/// download's own `attachment_fetch_cancelled`.
const fn scoped_fetch_cancelled() -> DesktopStateError {
    DesktopStateError::Scoped(ScopedErrorKind::AttachmentFetchCancelled)
}

fn map_scoped_attachment_fetch_network_error(
    error: DesktopScopedAttachmentFetchNetworkError,
) -> DesktopStateError {
    use DesktopScopedAttachmentFetchNetworkError as E;
    if let E::Fetch(ScopedAttachmentFetchError::Intent(intent)) = &error {
        return map_attachment_fetch_intent_error(intent);
    }
    tracing::warn!(error = ?error, "scoped attachment fetch failed");
    let kind = match &error {
        E::Unconfigured | E::Supervisor(_) => ScopedErrorKind::NetworkUnavailable,
        E::Fetch(inner) => scoped_attachment_fetch_error_kind(inner),
    };
    DesktopStateError::Scoped(kind)
}

#[cfg(feature = "swarm-hooks")]
impl DesktopState {
    /// Test-only (the bot swarm's report, `swarm_hooks`): how this device
    /// answered the Space file permits it served, and what its downloads
    /// waiting for a holder did.
    pub(crate) fn swarm_attachment_stats(
        &self,
    ) -> (
        hub_app::ScopedAttachmentServeStats,
        hub_app::ScopedAttachmentRetryStats,
    ) {
        let scoped = self.app.scoped_rooms();
        (
            scoped.attachment_serve_stats(),
            scoped.attachment_retry_stats(),
        )
    }
}

// -- File-name sanitization (security-critical, see module doc) --

/// Unicode's bidirectional controls. None is a control character by
/// `char::is_control`, yet each can reorder how a name is displayed:
/// `invoice<U+202E>fdp.exe` shows as `invoiceexe.pdf`.
const fn is_bidi_control(character: char) -> bool {
    matches!(
        character,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// Characters no file name may contain on Windows, macOS or Linux: the two
/// path separators, `:` (an NTFS alternate data stream selector) and the
/// wildcard and redirection characters Windows refuses.
fn is_forbidden_file_name_character(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'
        )
}

/// Splits `name` at its last `.` into stem and extension, treating a leading
/// dot as part of the stem (`.bashrc` has no extension).
fn split_file_name(name: &str) -> (&str, Option<&str>) {
    match name.rfind('.') {
        Some(index) if index > 0 => (&name[..index], Some(&name[index + 1..])),
        _ => (name, None),
    }
}

/// Truncates `stem` at a character boundary so that `stem` plus `reserved`
/// more bytes fit in [`SCOPED_ATTACHMENT_EXPORT_FILE_NAME_MAX_BYTES`].
fn truncate_stem(stem: &str, reserved: usize) -> &str {
    let budget = SCOPED_ATTACHMENT_EXPORT_FILE_NAME_MAX_BYTES.saturating_sub(reserved);
    if stem.len() <= budget {
        return stem;
    }
    let mut end = budget;
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    &stem[..end]
}

/// Turns a peer-supplied attachment file name into one that is safe to
/// create inside the folder the user picked (ADR 0055 plan slice S7b1c).
/// The name comes from the author's encrypted payload and is only
/// shape-checked on admission, so it is treated as hostile here. Like a
/// browser saving a download, this repairs rather than refuses, so the user
/// still gets the file:
///
/// - path separators, `:`, wildcards and control characters become `_`,
///   so the name can never leave the folder or open an alternate stream;
/// - bidirectional controls are dropped, so the saved name reads as what
///   it is;
/// - trailing dots and spaces are dropped, since Windows drops them anyway
///   and `CON.` would otherwise reach the check below as something else;
/// - a Windows device name, with or without an extension, gets a `_`
///   prefix;
/// - a name left empty becomes `attachment`, and the stem is cut to keep
///   the whole name within 255 bytes.
pub(super) fn sanitize_export_file_name(name: &str) -> String {
    let replaced: String = name
        .chars()
        .filter(|character| !is_bidi_control(*character))
        .map(|character| {
            if is_forbidden_file_name_character(character) {
                '_'
            } else {
                character
            }
        })
        .collect();
    let trimmed = replaced.trim_start().trim_end_matches(['.', ' ']);
    if trimmed.is_empty() {
        return SCOPED_ATTACHMENT_EXPORT_FALLBACK_NAME.to_owned();
    }
    let device_stem = trimmed.split('.').next().unwrap_or(trimmed).trim_end();
    let reserved = WINDOWS_RESERVED_DEVICE_NAMES
        .iter()
        .any(|device| device_stem.to_ascii_uppercase() == *device);
    let name = if reserved {
        format!("_{trimmed}")
    } else {
        trimmed.to_owned()
    };
    let (stem, extension) = split_file_name(&name);
    match extension {
        Some(extension) => format!("{}.{extension}", truncate_stem(stem, extension.len() + 1)),
        None => truncate_stem(stem, 0).to_owned(),
    }
}

/// A path in `parent` for `file_name` that nothing occupies yet: the name
/// itself, or else `stem (n).ext` for the first free `n`, the way a browser
/// names a second download of the same file. The export itself still
/// refuses to replace anything (it publishes with a hard link), so a file
/// created in between fails that export rather than being overwritten.
pub(super) fn unused_export_destination(
    parent: &Path,
    file_name: &str,
) -> Result<PathBuf, DesktopStateError> {
    let is_free = |path: &Path| std::fs::symlink_metadata(path).is_err();
    let candidate = parent.join(file_name);
    if is_free(&candidate) {
        return Ok(candidate);
    }
    let (stem, extension) = split_file_name(file_name);
    for attempt in 1..=SCOPED_ATTACHMENT_EXPORT_NAME_ATTEMPTS {
        let suffix = format!(" ({attempt})");
        let numbered = match extension {
            Some(extension) => format!(
                "{}{suffix}.{extension}",
                truncate_stem(stem, suffix.len() + extension.len() + 1)
            ),
            None => format!("{}{suffix}", truncate_stem(stem, suffix.len())),
        };
        let candidate = parent.join(numbered);
        if is_free(&candidate) {
            return Ok(candidate);
        }
    }
    Err(scoped_invalid_input())
}

/// The media type an outgoing attachment claims, from its extension. Only
/// well-known types are named, and never one a receiver might render as
/// active content (no SVG, no HTML); a receiver still treats the claim as
/// untrusted, since any member can author any payload.
pub(super) fn scoped_attachment_media_type(file_name: &str) -> hub_core::wire::ContentType {
    let extension = split_file_name(file_name).1.map(str::to_ascii_lowercase);
    let media_type = match extension.as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("pdf") => "application/pdf",
        Some("txt") => "text/plain",
        Some("mp3") => "audio/mpeg",
        Some("ogg" | "opus") => "audio/ogg",
        Some("wav") => "audio/wav",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("zip") => "application/zip",
        _ => SCOPED_ATTACHMENT_FALLBACK_MEDIA_TYPE,
    };
    hub_core::wire::ContentType::new(media_type.to_owned())
        .expect("every media type named here is a valid ContentType")
}

/// Finds `origin_operation_id` among `content`'s own claimed attachments,
/// whatever its state (ADR 0055 plan slice S7b1c). `content` must already be
/// the resolved content of the exact message `create_operation_id` names --
/// see [`DesktopState::scoped_export_attachment`]'s own message-lookup loop,
/// the caller this exists for. A message that shows no content is `Rejected`
/// and one that does not claim the attachment is `NotFound`.
fn scoped_message_attachment_reference(
    content: ScopedMessageContent,
    origin_operation_id: RoomOperationId,
) -> Result<ScopedMessageAttachmentReference, DesktopStateError> {
    let attachments = match content {
        ScopedMessageContent::Available { attachments, .. } => attachments,
        ScopedMessageContent::Deleted
        | ScopedMessageContent::KeyPending
        | ScopedMessageContent::ContentPending
        | ScopedMessageContent::Malformed
        | ScopedMessageContent::NeedsNewerVersion => {
            return Err(DesktopStateError::Scoped(ScopedErrorKind::Rejected));
        }
    };
    attachments
        .into_iter()
        .find(|attachment| attachment.origin_operation_id == origin_operation_id)
        .ok_or(DesktopStateError::Scoped(ScopedErrorKind::NotFound))
}

/// [`scoped_message_attachment_reference`], requiring the attachment to be
/// locally [`ScopedAttachmentState::Available`] (ADR 0055 plan slice S7b1c):
/// what an export needs.
fn scoped_available_attachment_reference(
    content: ScopedMessageContent,
    origin_operation_id: RoomOperationId,
) -> Result<ScopedMessageAttachmentReference, DesktopStateError> {
    let reference = scoped_message_attachment_reference(content, origin_operation_id)?;
    match reference.state {
        ScopedAttachmentState::Available => Ok(reference),
        ScopedAttachmentState::NotDownloaded
        | ScopedAttachmentState::Waiting(_)
        | ScopedAttachmentState::Pending
        | ScopedAttachmentState::Invalid => {
            Err(DesktopStateError::Scoped(ScopedErrorKind::Rejected))
        }
    }
}

/// The preview's twin of [`scoped_available_attachment_reference`] (plan
/// slice T4): refuses the same states, except that an attachment this device
/// has not downloaded is [`ScopedErrorKind::AttachmentNotDownloaded`] -- the
/// one refusal the viewer answers by downloading it -- where an export only
/// says `Rejected`. A preview reads nothing from the reference itself, so
/// only the verdict is returned.
fn require_scoped_previewable_attachment(
    content: ScopedMessageContent,
    origin_operation_id: RoomOperationId,
) -> Result<(), DesktopStateError> {
    let reference = scoped_message_attachment_reference(content, origin_operation_id)?;
    match reference.state {
        ScopedAttachmentState::Available => Ok(()),
        ScopedAttachmentState::NotDownloaded | ScopedAttachmentState::Waiting(_) => Err(
            DesktopStateError::Scoped(ScopedErrorKind::AttachmentNotDownloaded),
        ),
        ScopedAttachmentState::Pending | ScopedAttachmentState::Invalid => {
            Err(DesktopStateError::Scoped(ScopedErrorKind::Rejected))
        }
    }
}

fn scoped_safety_from_verified_prefix(
    bytes: &[u8],
    reference: &ScopedMessageAttachmentReference,
    actual_file_bytes: u64,
    max_preview_bytes: u64,
) -> hub_app::AttachmentSafety {
    let mut safety = hub_app::attachment_safety(
        &bytes[..bytes.len().min(hub_app::ATTACHMENT_SAFETY_PREFIX_BYTES)],
        &reference.file_name,
        &reference.media_type,
    );
    if reference.plaintext_bytes < actual_file_bytes {
        safety.mismatch = true;
        safety.preview_allowed = false;
    }
    if actual_file_bytes > max_preview_bytes
        || (safety.detected_type == "svg" && actual_file_bytes > 1024 * 1024)
    {
        safety.preview_allowed = false;
        safety.preview_limit_exceeded = true;
    }
    safety
}

impl DesktopState {
    /// Sends a message with the files a previous `pick_space_attachments`
    /// call selected (ADR 0055 plan slice S7b1c): acquires the selection
    /// lease first (before any of the heavier setup below), so a stale or
    /// in-use token fails fast without ever unlocking the device. An empty
    /// selection or a message with neither text nor files is
    /// [`scoped_invalid_input`] -- checked again explicitly even though the
    /// selection registry's own `register` already refuses an empty
    /// selection at the source, so this stays correct even if that
    /// invariant ever changes. A caption over the message's bound is
    /// `scoped_invalid_input` before any file is touched (BE-04).
    ///
    /// `attachment_selection` retains on any failure below (via
    /// [`super::attachment_selections::AttachmentSelectionRegistry::finish`]),
    /// so a failed send can be retried; it is only ever consumed on a
    /// genuine send. The message commit is that send (BE-03): a pin not
    /// named after it is repaired later and never fails the send.
    /// `reply_to`, a create operation id, makes the message a reply (test
    /// round 1, T20), refused as `scoped_send_message` refuses one.
    /// `mentions`, the accounts the mention picker picked, are checked and
    /// told of the message as `scoped_send_text` tells them (FE-03): an
    /// invalid one refuses the send before the selection is touched, and the
    /// notices, best effort, follow the commit.
    #[allow(clippy::too_many_arguments)]
    pub async fn scoped_send_attachments(
        &self,
        space_id: String,
        channel_id: String,
        text: Option<String>,
        reply_to: Option<String>,
        thread: Option<String>,
        mentions: Vec<String>,
        references: Option<Vec<super::ScopedTextReferenceInput>>,
        attachment_selection: ScopedAttachmentSelectionRef,
    ) -> Result<ScopedSendAttachmentsResponse, DesktopStateError> {
        self.scoped_send_attachments_with_posters(
            space_id,
            channel_id,
            text,
            reply_to,
            thread,
            mentions,
            references,
            attachment_selection,
            Vec::new(),
        )
        .await
    }

    /// [`Self::scoped_send_attachments`] with the posters the webview drew for the selection's
    /// videos (`hub_core::video_poster`): each good one goes out as one more attachment of the
    /// message, named by index in its extension region; any other is left out.
    #[allow(clippy::too_many_arguments)]
    pub async fn scoped_send_attachments_with_posters(
        &self,
        space_id: String,
        channel_id: String,
        text: Option<String>,
        reply_to: Option<String>,
        thread: Option<String>,
        mentions: Vec<String>,
        references: Option<Vec<super::ScopedTextReferenceInput>>,
        attachment_selection: ScopedAttachmentSelectionRef,
        video_posters: Vec<super::VideoPosterInput>,
    ) -> Result<ScopedSendAttachmentsResponse, DesktopStateError> {
        self.scoped_send_attachments_with_rich(
            space_id,
            channel_id,
            text,
            reply_to,
            thread,
            mentions,
            references,
            attachment_selection,
            None,
            false,
            video_posters,
        )
        .await
    }

    /// [`Self::scoped_send_attachments`] for a message forwarded from another chat (the
    /// message menu's Forward): its caption and files, labelled forwarded, display only, with
    /// no reply, thread, mention or reference.
    pub async fn scoped_forward_attachments(
        &self,
        space_id: String,
        channel_id: String,
        text: Option<String>,
        attachment_selection: ScopedAttachmentSelectionRef,
    ) -> Result<ScopedSendAttachmentsResponse, DesktopStateError> {
        self.scoped_send_attachments_with_rich(
            space_id,
            channel_id,
            text,
            None,
            None,
            Vec::new(),
            None,
            attachment_selection,
            None,
            true,
            Vec::new(),
        )
        .await
    }

    /// [`Self::scoped_send_attachments`] for a bot's message: `rich`'s embeds and components
    /// ride with the files, an embed thumbnail naming one by index.
    #[allow(clippy::too_many_arguments)]
    pub async fn scoped_send_bot_attachments(
        &self,
        space_id: String,
        channel_id: String,
        text: Option<String>,
        reply_to: Option<String>,
        thread: Option<String>,
        rich: hub_app::ScopedBotRich,
        attachment_selection: ScopedAttachmentSelectionRef,
    ) -> Result<ScopedSendAttachmentsResponse, DesktopStateError> {
        self.scoped_send_attachments_with_rich(
            space_id,
            channel_id,
            text,
            reply_to,
            thread,
            Vec::new(),
            None,
            attachment_selection,
            Some(rich),
            false,
            Vec::new(),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn scoped_send_attachments_with_rich(
        &self,
        space_id: String,
        channel_id: String,
        text: Option<String>,
        reply_to: Option<String>,
        thread: Option<String>,
        mentions: Vec<String>,
        references: Option<Vec<super::ScopedTextReferenceInput>>,
        attachment_selection: ScopedAttachmentSelectionRef,
        rich: Option<hub_app::ScopedBotRich>,
        forwarded: bool,
        video_posters: Vec<super::VideoPosterInput>,
    ) -> Result<ScopedSendAttachmentsResponse, DesktopStateError> {
        let thread = thread
            .as_deref()
            .map(parse_scoped_operation_id)
            .transpose()?;
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let refs = super::scoped_spaces::text_refs_for_caption(
            text.as_deref().unwrap_or_default(),
            references.as_deref(),
        );
        let reply_to = reply_to
            .as_deref()
            .map(parse_scoped_operation_id)
            .transpose()?;
        let mentions = parse_scoped_mentions(&mentions)?;
        let text = text.unwrap_or_default();
        let now = now_ms();

        let account_id = self.event_account_id().ok_or_else(scoped_stale_binding)?;
        let lease = self
            .attachment_selections
            .lock()
            .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::Internal))?
            .acquire(
                &attachment_selection.selection_token,
                account_id,
                self.session_id,
                SelectionTarget::SpaceChannel {
                    room_id,
                    channel_id,
                },
                attachment_selection.generation,
                now,
            )
            .map_err(map_scoped_attachment_selection_error)?;

        let result = self
            .author_scoped_attachment_message(
                room_id,
                channel_id,
                &text,
                &refs,
                reply_to,
                thread,
                &lease,
                attachment_selection.allow_unstripped,
                rich.as_ref(),
                forwarded,
                &video_posters,
                now,
            )
            .await;
        // BE-03: a committed message consumes the selection, so a retry can
        // never author it again, and nothing after the commit reports it as
        // failed -- not even a poisoned registry lock.
        let retain = result.is_err();
        self.attachment_selections
            .lock_unpoisoned()
            .finish(&lease.token, retain, now_ms());
        let sent = result?;
        self.notify_scoped_mentions(room_id, channel_id, sent.operation_id, &mentions);
        Ok(ScopedSendAttachmentsResponse {
            message_id: encode_id(sent.message_id.as_bytes()),
            operation_id: encode_id(sent.operation_id.as_bytes()),
        })
    }

    /// The actual authoring half of [`Self::scoped_send_attachments`],
    /// split out so that method's own `finish`-on-every-path bookkeeping
    /// has one single `Result` to key off. Order mirrors
    /// `scoped_set_space_avatar`'s own up to the device unlock: content-operation lease, `blobs` cloned out of
    /// `content_blobs` *before* `operations` is ever touched (content
    /// storage initialization holds `content_blobs` while it takes other
    /// locks, so this never waits for it while holding `operations`), the
    /// staging directory, then the device unlock outside `operations`.
    ///
    /// Unlike the avatar's small, bounded image, attachments are then
    /// staged -- encrypted, imported and temporarily held, the part a large
    /// file makes slow -- with `operations` still free, so no other command
    /// waits on them (ADR 0055 plan slice S23d). Only the commit takes
    /// `operations`: revalidate the device binding, open the writer lane if
    /// needed, then sign and commit. The commit reads the clock again, so
    /// it never predates an operation another command authored in the same
    /// writer lane while the stage ran. A stale binding drops unsigned
    /// temporary holds. After a commit attempt, the operation lock is released
    /// before naming pins for any origins that actually committed.
    /// Once unlocked, the device is locked again on every path.
    #[expect(
        clippy::too_many_arguments,
        reason = "Attachment authoring binds room/channel, reply and the staged file lease before opening the writer lane."
    )]
    async fn author_scoped_attachment_message(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        text: &str,
        refs: &[hub_core::channel_message_payload::TextRef],
        reply_to: Option<RoomOperationId>,
        thread: Option<RoomOperationId>,
        lease: &AttachmentSelectionLease,
        allow_unstripped: bool,
        rich: Option<&hub_app::ScopedBotRich>,
        forwarded: bool,
        video_posters: &[super::VideoPosterInput],
        now: u64,
    ) -> Result<ScopedMessageSent, DesktopStateError> {
        // Lease first, matching `scoped_set_space_avatar`'s own order
        // exactly (see this method's own doc) -- the "neither text nor
        // files" shape check comes after, not before.
        let _content_operation = self
            .app
            .begin_content_operation()
            .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        if text.is_empty() && lease.files.is_empty() {
            return Err(scoped_invalid_input());
        }
        // BE-04: a caption the message cannot carry is refused before any
        // file is encrypted or imported; the commit checks it again.
        hub_app::scoped_attachment_caption(text).map_err(map_scoped_room_error)?;
        let blobs = self
            .content_blobs
            .lock()
            .await
            .as_ref()
            .cloned()
            .ok_or_else(|| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        let staging_directory = self.scoped_content_staging_directory()?;
        let files = lease.files.len();
        let bytes: u64 = lease.files.iter().map(|file| file.size_bytes).sum();
        let upload = (!lease.files.is_empty()).then(|| self.sync_uploads.begin(bytes));
        tracing::info!(files, bytes, "scoped attachment send: preparing");
        // Held until the files are staged: photos go from their clean copies.
        let sources = super::outgoing_photos::outgoing_sources(
            &lease.files,
            &staging_directory,
            allow_unstripped,
        )
        .await?;
        let mut outgoing: Vec<ScopedOutgoingAttachment> = lease
            .files
            .iter()
            .zip(&sources.paths)
            .map(|(file, source_path)| ScopedOutgoingAttachment {
                source_path: source_path.clone(),
                file_name: file.file_name.clone(),
                media_type: scoped_attachment_media_type(file.file_name.as_str()),
            })
            .collect();
        // The posters follow the files as attachments of their own; deleted when the send ends.
        let posters = super::video_posters::VideoPosterFiles::prepare(
            video_posters,
            &lease.files,
            &staging_directory,
        );
        let (poster_name, poster_type) = super::video_posters::VideoPosterFiles::travelling_names();
        outgoing.extend(posters.paths.iter().map(|path| ScopedOutgoingAttachment {
            source_path: path.clone(),
            file_name: poster_name.clone(),
            media_type: poster_type.clone(),
        }));
        self.stage_and_commit_scoped_attachments(
            room_id,
            channel_id,
            ScopedAttachmentMessage {
                text,
                refs,
                reply_to,
                app: None,
                thread,
                rich: rich.cloned(),
                forwarded,
                video_posters: posters.pairs.clone(),
            },
            outgoing,
            &blobs,
            upload,
            bytes,
            now,
        )
        .await
    }

    /// Webxdc S5: send one `.xdc` into a group or Space text channel as a mini app message:
    /// the bundle bytes become the message's one file, staged and committed as any
    /// attachment message, and with `app` (its name, icon hash and plaintext app hash) the
    /// message starts the app. Without `app` it is an app room's published bundle (S6), a plain
    /// file the pin names. The caller verified the bundle.
    pub(crate) async fn scoped_send_app(
        &self,
        room_id: &str,
        channel_id: &str,
        file_name: String,
        bundle: Vec<u8>,
        app: Option<(String, Option<[u8; 32]>, [u8; 32])>,
    ) -> Result<ScopedSendAttachmentsResponse, DesktopStateError> {
        if !file_name.to_ascii_lowercase().ends_with(".xdc") || bundle.len() > 10 * 1024 * 1024 {
            return Err(scoped_invalid_input());
        }
        self.scoped_send_app_file(room_id, channel_id, file_name, bundle, app)
            .await
    }

    /// Yapps compaction: send an app room's carried `state` (the bytes the app's
    /// `exportState()` returned, at most `APP_CARRY_MAX_BYTES`) as a plain file message the
    /// compaction pin names. It is no bundle, so it is not held to the `.xdc` name.
    pub(crate) async fn scoped_send_app_state(
        &self,
        room_id: &str,
        channel_id: &str,
        state: Vec<u8>,
    ) -> Result<ScopedSendAttachmentsResponse, DesktopStateError> {
        if state.len() as u64 > hub_core::webxdc_records::APP_CARRY_MAX_BYTES {
            return Err(scoped_invalid_input());
        }
        self.scoped_send_app_file(
            room_id,
            channel_id,
            APP_STATE_FILE_NAME.to_owned(),
            state,
            None,
        )
        .await
    }

    /// The one file of a mini app message ([`Self::scoped_send_app`]) or of a carried state
    /// ([`Self::scoped_send_app_state`]), staged and committed as any attachment message.
    async fn scoped_send_app_file(
        &self,
        room_id: &str,
        channel_id: &str,
        file_name: String,
        bundle: Vec<u8>,
        app: Option<(String, Option<[u8; 32]>, [u8; 32])>,
    ) -> Result<ScopedSendAttachmentsResponse, DesktopStateError> {
        let room_id = super::scoped_spaces::parse_scoped_room_id(room_id)?;
        let channel_id = super::scoped_spaces::parse_scoped_channel_id(channel_id)?;
        let file_name = hub_core::content::ContentFileName::new(file_name)
            .map_err(|_| scoped_invalid_input())?;
        if bundle.is_empty() {
            return Err(scoped_invalid_input());
        }
        let _content_operation = self
            .app
            .begin_content_operation()
            .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        let blobs = self
            .content_blobs
            .lock()
            .await
            .as_ref()
            .cloned()
            .ok_or_else(|| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        let staging_directory = self.scoped_content_staging_directory()?;
        // The bundle is staged from a file of its own, deleted however the send ends.
        let mut name = [0_u8; 16];
        hub_crypto::EntropySource::fill(&mut hub_crypto::OsEntropy, &mut name)
            .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        let source = staging_directory.join(format!(
            "webxdc-{}.xdc",
            data_encoding::HEXLOWER.encode(&name)
        ));
        let temporary = super::composer_attachments::TemporaryPath::write(source.clone(), &bundle)
            .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        let bytes = bundle.len() as u64;
        let outgoing = vec![ScopedOutgoingAttachment {
            source_path: source,
            media_type: scoped_attachment_media_type(file_name.as_str()),
            file_name,
        }];
        let sent = self
            .stage_and_commit_scoped_attachments(
                room_id,
                channel_id,
                ScopedAttachmentMessage {
                    text: "",
                    refs: &[],
                    reply_to: None,
                    app,
                    thread: None,
                    rich: None,
                    forwarded: false,
                    video_posters: Vec::new(),
                },
                outgoing,
                &blobs,
                Some(self.sync_uploads.begin(bytes)),
                bytes,
                now_ms(),
            )
            .await;
        drop(temporary);
        let sent = sent?;
        Ok(ScopedSendAttachmentsResponse {
            message_id: encode_id(sent.message_id.as_bytes()),
            operation_id: encode_id(sent.operation_id.as_bytes()),
        })
    }

    /// The staging and commit half of a scoped attachment message: stage `outgoing` with
    /// `operations` free, then take `operations`, revalidate the device binding, open the
    /// writer lane and commit, and name the pins of what committed. Webxdc S5: `message.app`
    /// makes the message start a mini app whose bundle is the one staged file.
    #[expect(
        clippy::too_many_arguments,
        reason = "The staged files, their store, the upload reporter and the message body travel together into the commit."
    )]
    async fn stage_and_commit_scoped_attachments(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        message: ScopedAttachmentMessage<'_>,
        outgoing: Vec<ScopedOutgoingAttachment>,
        blobs: &hub_net::FilesystemBlobStore,
        upload: Option<super::sync_uploads::SyncUploadGuard>,
        bytes: u64,
        now: u64,
    ) -> Result<ScopedMessageSent, DesktopStateError> {
        let ScopedAttachmentMessage {
            text,
            refs,
            reply_to,
            app,
            thread,
            rich,
            forwarded,
            video_posters,
        } = message;
        let started = std::time::Instant::now();
        let files = outgoing.len();
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let scoped = self.app.scoped_rooms();
        #[cfg(test)]
        let stage_gate = self
            .content_test_gates
            .lock()
            .await
            .before_scoped_attachment_stage
            .clone();
        #[cfg(test)]
        if let Some(gate) = stage_gate {
            gate.enter().await;
        }
        let mut staged = match scoped
            .stage_attachments(
                device.signing_device(),
                blobs,
                room_id,
                channel_id,
                outgoing,
                now,
                upload
                    .as_ref()
                    .map(super::sync_uploads::SyncUploadGuard::reporter),
            )
            .await
        {
            Ok(staged) => staged,
            Err(error) => {
                device.lock();
                tracing::info!(files, bytes, elapsed = ?started.elapsed(), ?error, "scoped attachment send: preparing failed");
                return Err(map_scoped_room_error(error));
            }
        };
        let prepared = started.elapsed();
        if let Some((manifest_name, icon_hash, bundle_hash)) = app
            && let Err(error) = staged.start_app(&manifest_name, icon_hash, bundle_hash)
        {
            device.lock();
            return Err(map_scoped_room_error(error));
        }
        staged.set_thread(thread);
        staged.set_bot_rich(rich);
        staged.set_forwarded(forwarded);
        staged.set_video_posters(video_posters);
        let _operation = self.operations.write().await;
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            return Err(scoped_stale_binding());
        }
        let result = hub_app::run_store_work(|| {
            let commit_now = now_ms();
            scoped
                .ensure_writer_lane(device.signing_device(), room_id, channel_id, commit_now)
                .map_err(map_scoped_room_error)?;
            scoped
                .commit_staged_attachments(
                    device.signing_device(),
                    &mut staged,
                    text,
                    refs,
                    reply_to,
                    commit_now,
                )
                .map_err(map_scoped_room_error)
        });
        device.lock();
        drop(_operation);
        #[cfg(test)]
        let finish_gate = self
            .content_test_gates
            .lock()
            .await
            .before_scoped_attachment_finish
            .clone();
        #[cfg(test)]
        if let Some(gate) = finish_gate {
            gate.enter().await;
        }
        let completed = scoped.finish_staged_attachments(blobs, staged).await;
        let sent = result.inspect_err(|error| {
            tracing::info!(files, bytes, elapsed = ?started.elapsed(), ?error, "scoped attachment send: commit failed");
        })?;
        tracing::info!(
            files,
            bytes,
            ?prepared,
            elapsed = ?started.elapsed(),
            "scoped attachment send: committed"
        );
        // BE-03: the message is committed, so the send succeeded. A pin not
        // named here is named by the next content maintenance pass (asked
        // for by the failure) or by the next GET that serves it.
        if let Err(error) = completed {
            tracing::warn!(
                ?error,
                "scoped attachment message sent; a pin waits for repair"
            );
        }
        Ok(sent)
    }

    /// Fetches a scoped attachment's ciphertext from a connected peer (ADR
    /// 0055 plan slice S7b1c). Never holds `self.operations` across the
    /// network call, matching `scoped_fetch_space_avatar`. This scoped
    /// command family carries no room revision to emit (unlike legacy's own
    /// `fetch_space_attachment`, see this crate's own scoped DTO files'
    /// shared doc on "no scoped analogue, by design"), and no other
    /// existing scoped command emits one either -- including
    /// `scoped_fetch_space_avatar`, the closest network-fetch precedent --
    /// so this command's own Tauri wrapper does not call `emit_revision`
    /// either; see this slice's own final report for the full reasoning.
    ///
    /// [`ScopedAttachmentFetchError::AlreadyAvailable`] -- this device
    /// already holds the ciphertext locally -- is folded into an ordinary
    /// `fetched: true` success rather than surfaced as an error: from the
    /// caller's own point of view (can `scoped_export_attachment` be called
    /// now?) the two cases are identical, the same fold
    /// `scoped_fetch_space_avatar` already applies to its own identical
    /// `AlreadyAvailable` case.
    ///
    /// A fetch no holder could serve -- holders offline, holding no copy or
    /// with a full permit book -- is no failure while the file can wait for a
    /// holder: it answers `waiting: true`, and hub-app fetches it again on its
    /// own. Only a fetch that cannot wait (the bound is full) or a real error
    /// (no access, the message deleted) is an error.
    ///
    /// R-DESK-2: the `network` lock is held only to start the network and take
    /// its attachment fetcher; the transfer runs with the lock released, so
    /// other network commands never queue behind a download, and at most
    /// [`super::MAX_CONCURRENT_ATTACHMENT_FETCHES`] downloads run at once
    /// (`attachment_fetch_slot`). Shutdown ends the transfer (`until_shutdown`)
    /// instead of letting it run on a stopping network. The network start
    /// stays outside that cut-off, since a start dropped half way skips its
    /// cleanup. Ended by shutdown, this is `NetworkUnavailable`.
    ///
    /// [`Self::scoped_cancel_attachment_fetch`] ends it the same way, waiting
    /// for a slot or transferring, and it fails `attachment_fetch_cancelled`:
    /// the dropped transfer releases its slot, guard and progress entry, and
    /// the partial ciphertext it wrote goes too
    /// (`hub_app::AccountAttachmentFetcher::discard_cancelled_scoped_attachment`).
    pub async fn scoped_fetch_attachment(
        &self,
        space_id: String,
        channel_id: String,
        create_operation_id: String,
        origin_operation_id: String,
        purpose: ReceivedAttachmentFetchPurpose,
        expected_metadata: ReceivedAttachmentExpectedMetadata,
    ) -> Result<ScopedFetchAttachmentResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let create_operation_id = parse_scoped_operation_id(&create_operation_id)?;
        let origin_operation_id = parse_scoped_operation_id(&origin_operation_id)?;
        let intent = expected_metadata.fetch_intent(purpose);
        let context = self
            .capture_network_operation_context(DesktopStateError::Scoped(
                ScopedErrorKind::NetworkUnavailable,
            ))
            .await?;
        // SW-17: before any lock (see `open_network_content`).
        self.open_network_content().await;
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let result = async {
            let _operation = self.operations.write().await;
            if !self.device_binding_is_current(&binding, &device) {
                return Err(DesktopStateError::StateUnavailable);
            }
            let available = self.preflight_scoped_attachment_fetch(
                context,
                device.signing_device(),
                room_id,
                channel_id,
                create_operation_id,
                origin_operation_id,
                &intent,
            )?;
            drop(_operation);
            if available {
                return Ok(ScopedFetchAttachmentResponse::already_available());
            }
            if matches!(purpose, ReceivedAttachmentFetchPurpose::Manual) {
                // A person is waiting now: an automatic fetch's neighbour wait
                // must not hold this download's slot.
                self.app.note_manual_attachment_fetch();
            }
            let fetch_lease = self
                .scoped_fetch_cancellations
                .register(ScopedFetchScope::new(
                    context,
                    room_id,
                    channel_id,
                    origin_operation_id,
                ));
            #[cfg(test)]
            let before_network = self
                .content_test_gates
                .lock()
                .await
                .before_scoped_attachment_network
                .clone();
            #[cfg(test)]
            if let Some(gate) = before_network {
                gate.enter().await;
            }
            let _slot = tokio::select! {
                biased;
                () = fetch_lease.cancelled() => return Err(scoped_fetch_cancelled()),
                slot = self.attachment_fetch_slot() => slot?,
            };
            let mut network = self.network.lock().await;
            if network
                .running_identity()
                .is_some_and(|identity| identity != context.identity)
            {
                return Err(DesktopStateError::StateUnavailable);
            }
            if self.preflight_scoped_attachment_fetch(
                context,
                device.signing_device(),
                room_id,
                channel_id,
                create_operation_id,
                origin_operation_id,
                &intent,
            )? {
                return Ok(ScopedFetchAttachmentResponse::already_available());
            }
            network
                .ensure_running(Arc::clone(&self.app))
                .await
                .map_err(|error| map_scoped_attachment_fetch_network_error(error.into()))?;
            if network
                .running_identity()
                .is_some_and(|identity| identity != context.identity)
            {
                return Err(DesktopStateError::StateUnavailable);
            }
            let fetcher = network
                .attachment_fetcher(DesktopScopedAttachmentFetchNetworkError::Unconfigured)
                .map_err(map_scoped_attachment_fetch_network_error)?;
            drop(network);
            let fetch = async {
                #[cfg(test)]
                let fetch_gate = self
                    .content_test_gates
                    .lock()
                    .await
                    .during_scoped_attachment_fetch
                    .clone();
                #[cfg(test)]
                if let Some(gate) = fetch_gate {
                    gate.enter().await;
                }
                if self.preflight_scoped_attachment_fetch(
                    context,
                    device.signing_device(),
                    room_id,
                    channel_id,
                    create_operation_id,
                    origin_operation_id,
                    &intent,
                )? {
                    return Ok(ScopedFetchAttachmentResponse::already_available());
                }
                let result = fetcher
                    .fetch_scoped_attachment(
                        room_id,
                        channel_id,
                        create_operation_id,
                        origin_operation_id,
                        &intent,
                    )
                    .await;
                match result {
                    Ok(outcome) => Ok(ScopedFetchAttachmentResponse {
                        fetched: true,
                        waiting: false,
                        content_id: Some(encode_id(outcome.content_id.as_bytes())),
                        ciphertext_blob_hash: Some(encode_id(
                            outcome.ciphertext_blob_hash.as_bytes(),
                        )),
                        ciphertext_bytes: Some(outcome.ciphertext_bytes),
                        provider_account_id: outcome
                            .provider_account_id
                            .map(|account_id| encode_id(account_id.as_bytes())),
                    }),
                    Err(ScopedAttachmentFetchError::AlreadyAvailable) => {
                        Ok(ScopedFetchAttachmentResponse::already_available())
                    }
                    Err(other) => {
                        if fetcher
                            .wait_for_holder(
                                room_id,
                                channel_id,
                                create_operation_id,
                                origin_operation_id,
                                &intent,
                                &other,
                            )
                            .await
                        {
                            // A cancel that came as this fetch settled ends its wait too.
                            if fetch_lease.is_cancelled() {
                                self.app.scoped_rooms().cancel_attachment_wait(
                                    room_id,
                                    channel_id,
                                    origin_operation_id,
                                );
                                return Err(scoped_fetch_cancelled());
                            }
                            tracing::info!(error = ?other,
                                "scoped attachment fetch waits for a holder");
                            Ok(ScopedFetchAttachmentResponse::waiting_for_holder())
                        } else {
                            Err(map_scoped_attachment_fetch_network_error(other.into()))
                        }
                    }
                }
            };
            let fetched = self
                .until_shutdown(async {
                    tokio::select! {
                        biased;
                        () = fetch_lease.cancelled() => None,
                        result = fetch => Some(result),
                    }
                })
                .await;
            let Some(result) = fetched else {
                return Err(DesktopStateError::Scoped(
                    ScopedErrorKind::NetworkUnavailable,
                ));
            };
            // The person cancelled it: the transfer is dropped, and its partial goes too.
            let Some(result) = result else {
                fetcher
                    .discard_cancelled_scoped_attachment(
                        room_id,
                        channel_id,
                        create_operation_id,
                        origin_operation_id,
                    )
                    .await;
                return Err(scoped_fetch_cancelled());
            };
            if !self.network_operation_is_current(context) {
                return Err(DesktopStateError::StateUnavailable);
            }
            result
        }
        .await;
        device.lock();
        result
    }

    /// Ends the wait of a Space file waiting for a holder, and its retry in
    /// flight (`hub_app::ScopedRoomUseCases::cancel_attachment_wait`): the
    /// channel reads it `not_downloaded` again. `cancelled: false` when it was
    /// not waiting (fetched or given up meanwhile).
    pub fn scoped_cancel_attachment_wait(
        &self,
        space_id: String,
        channel_id: String,
        origin_operation_id: String,
    ) -> Result<ScopedCancelAttachmentResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let origin_operation_id = parse_scoped_operation_id(&origin_operation_id)?;
        Ok(ScopedCancelAttachmentResponse {
            cancelled: self.app.scoped_rooms().cancel_attachment_wait(
                room_id,
                channel_id,
                origin_operation_id,
            ),
        })
    }

    /// Tries a Space file waiting for a holder again now, as a download the person asked for
    /// (#212, `hub_app::ScopedRoomUseCases::retry_attachment_wait`): it resumes from the bytes
    /// already here, and its card reads `retrying` while it runs. `retried: false` when it was
    /// not waiting (fetched, cancelled or given up meanwhile).
    pub fn scoped_retry_attachment_wait(
        &self,
        space_id: String,
        channel_id: String,
        origin_operation_id: String,
    ) -> Result<ScopedRetryAttachmentResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let origin_operation_id = parse_scoped_operation_id(&origin_operation_id)?;
        Ok(ScopedRetryAttachmentResponse {
            retried: self.app.scoped_rooms().retry_attachment_wait(
                room_id,
                channel_id,
                origin_operation_id,
            ),
        })
    }

    /// Ends this session's running fetches of a Space file
    /// (`scoped_fetch_attachment`, which then fails `attachment_fetch_cancelled`
    /// and drops what it downloaded so far), and its wait for a holder
    /// ([`Self::scoped_cancel_attachment_wait`]). `cancelled: false` when it was
    /// neither downloading nor waiting.
    pub async fn scoped_cancel_attachment_fetch(
        &self,
        space_id: String,
        channel_id: String,
        origin_operation_id: String,
    ) -> Result<ScopedCancelAttachmentResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let origin_operation_id = parse_scoped_operation_id(&origin_operation_id)?;
        let context = self
            .capture_network_operation_context(DesktopStateError::Scoped(
                ScopedErrorKind::NetworkUnavailable,
            ))
            .await?;
        let fetch = self
            .scoped_fetch_cancellations
            .cancel(ScopedFetchScope::new(
                context,
                room_id,
                channel_id,
                origin_operation_id,
            ));
        let wait = self.app.scoped_rooms().cancel_attachment_wait(
            room_id,
            channel_id,
            origin_operation_id,
        );
        let file = encode_id(origin_operation_id.as_bytes());
        tracing::info!(file = &file[..8], fetch, wait, "space file download cancel");
        Ok(ScopedCancelAttachmentResponse {
            cancelled: fetch || wait,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn preflight_scoped_attachment_fetch(
        &self,
        context: NetworkOperationContext,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        create_operation_id: RoomOperationId,
        origin_operation_id: RoomOperationId,
        intent: &hub_app::AttachmentFetchIntent,
    ) -> Result<bool, DesktopStateError> {
        if !self.network_operation_is_current(context) {
            return Err(DesktopStateError::StateUnavailable);
        }
        hub_app::preflight_scoped_attachment_fetch(
            &self.app,
            device,
            room_id,
            channel_id,
            create_operation_id,
            origin_operation_id,
            intent,
        )
        .map_err(|error| map_scoped_attachment_fetch_network_error(error.into()))
    }

    /// Resolves `create_operation_id`'s attachment, sanitizes its
    /// peer-supplied file name and exports its plaintext into
    /// `destination_parent` (ADR 0055 plan slice S7b1c). Order mirrors
    /// `scoped_set_space_avatar`'s own: content-operation lease, `blobs`
    /// cloned out of `content_blobs` before `operations` is ever touched,
    /// then the usual device-unlock/operations-lock/binding-check dance
    /// around the actual work.
    ///
    /// Never overwrites an existing file: the name goes through
    /// [`sanitize_export_file_name`], an occupied name becomes `name (n).ext`
    /// ([`unused_export_destination`]), and
    /// `hub_app::ScopedRoomUseCases::export_scoped_attachment` publishes with
    /// a hard link that fails rather than replace anything created since.
    #[cfg(test)]
    pub async fn scoped_export_attachment(
        &self,
        space_id: String,
        channel_id: String,
        create_operation_id: String,
        origin_operation_id: String,
        destination_parent: PathBuf,
    ) -> Result<ScopedExportAttachmentResponse, DesktopStateError> {
        self.scoped_export_attachment_with_context(
            space_id,
            channel_id,
            create_operation_id,
            origin_operation_id,
            destination_parent,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn scoped_export_attachment_with_context(
        &self,
        space_id: String,
        channel_id: String,
        create_operation_id: String,
        origin_operation_id: String,
        destination_parent: PathBuf,
        expected_context: Option<super::attachment_safety::ReceivedAttachmentExportContext>,
    ) -> Result<ScopedExportAttachmentResponse, DesktopStateError> {
        let target = super::attachment_thumbnails::StoredAttachmentThumbnailTarget::SpaceChannel {
            space_id: space_id.clone(),
            channel_id: channel_id.clone(),
            create_operation_id: create_operation_id.clone(),
            origin_operation_id: origin_operation_id.clone(),
        };
        if let Some(context) = &expected_context {
            self.validate_received_attachment_export_context(context)
                .await?;
            self.require_received_attachment_export_target(context, &target)?;
        }
        // Lease first, matching `scoped_set_space_avatar`'s own order
        // exactly (see this method's own doc) -- input parsing comes after,
        // not before.
        let _content_operation = self
            .app
            .begin_content_operation()
            .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let create_operation_id = parse_scoped_operation_id(&create_operation_id)?;
        let origin_operation_id = parse_scoped_operation_id(&origin_operation_id)?;
        let blobs = self
            .content_blobs
            .lock()
            .await
            .as_ref()
            .cloned()
            .ok_or_else(|| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.write().await;
        if !self.device_binding_is_current(&binding, &device)
            || expected_context
                .as_ref()
                .is_some_and(|context| !self.received_attachment_export_context_is_current(context))
        {
            device.lock();
            return Err(scoped_stale_binding());
        }
        let destination = self.scoped_attachment_export_destination(
            device.signing_device(),
            room_id,
            channel_id,
            create_operation_id,
            origin_operation_id,
            &destination_parent,
            expected_context.as_ref(),
        );
        // Pass-3 D2-03: the whole-file decrypt and write runs without the global operations
        // lock, under the content operation guard; the result is published only when the state
        // it was bound to is still current.
        drop(_operation);
        let result = async {
            let destination = destination?;
            self.require_scoped_newcomer_export_release(
                device.signing_device(),
                &blobs,
                room_id,
                channel_id,
                create_operation_id,
                origin_operation_id,
            )
            .await?;
            let (protect, protection_failed) =
                crate::received_file_safety::export_protection_hook();
            self.app
                .scoped_rooms()
                .export_scoped_attachment_with_protection(
                    device.signing_device(),
                    &blobs,
                    room_id,
                    channel_id,
                    origin_operation_id,
                    &destination,
                    protect,
                )
                .await
                .map_err(|error| {
                    crate::received_file_safety::export_error(
                        &protection_failed,
                        map_scoped_room_error(error),
                    )
                })
        }
        .await;
        let account = device.identity().account_id();
        let _operation = self.operations.write().await;
        let current = self.device_binding_is_current(&binding, &device)
            && expected_context
                .as_ref()
                .is_none_or(|context| self.received_attachment_export_context_is_current(context));
        device.lock();
        let outcome = result?;
        if !current {
            return Err(scoped_stale_binding());
        }
        crate::received_file_safety::record_saved_attachment(account, &outcome.destination)?;
        Ok(ScopedExportAttachmentResponse {
            destination: outcome.destination.to_string_lossy().into_owned(),
            file_bytes: outcome.file_bytes,
        })
    }

    /// The resolve half of [`Self::scoped_export_attachment`], run under the
    /// operations lock: where the export of the one message's file goes.
    /// Resolves the message by its create operation id rather than paging
    /// the channel for it.
    #[allow(clippy::too_many_arguments)]
    fn scoped_attachment_export_destination(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        channel_id: RoomChannelId,
        create_operation_id: RoomOperationId,
        origin_operation_id: RoomOperationId,
        destination_parent: &Path,
        expected_context: Option<&super::attachment_safety::ReceivedAttachmentExportContext>,
    ) -> Result<PathBuf, DesktopStateError> {
        let view = self
            .app
            .scoped_rooms()
            .scoped_message_view(device, room_id, channel_id, create_operation_id)
            .map_err(map_scoped_projection_error)?
            .ok_or(DesktopStateError::Scoped(ScopedErrorKind::NotFound))?;
        let reference = scoped_available_attachment_reference(view.content, origin_operation_id)?;
        self.require_scoped_attachment_origin_reference(room_id, channel_id, &reference)?;
        let metadata = if let Some(context) = expected_context {
            let target =
                super::attachment_thumbnails::StoredAttachmentThumbnailTarget::SpaceChannel {
                    space_id: encode_id(room_id.as_bytes()),
                    channel_id: encode_id(channel_id.as_bytes()),
                    create_operation_id: encode_id(create_operation_id.as_bytes()),
                    origin_operation_id: encode_id(origin_operation_id.as_bytes()),
                };
            self.require_received_attachment_export_descriptor(
                context,
                &target,
                &super::attachment_safety::ReceivedAttachmentExportDescriptor::SpaceChannel(
                    reference.clone(),
                ),
            )?
        } else {
            super::attachment_safety::ReceivedAttachmentExpectedMetadata {
                file_name: reference.file_name.clone(),
                media_type: reference.media_type.clone(),
                plaintext_bytes: reference.plaintext_bytes,
            }
        };
        let file_name = sanitize_export_file_name(&metadata.file_name);
        unused_export_destination(destination_parent, &file_name)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn scoped_received_attachment_export_descriptor(
        &self,
        space_id: String,
        channel_id: String,
        create_operation_id: String,
        origin_operation_id: String,
        expected_binding: &super::device_unlock::DeviceUnlockBinding,
    ) -> Result<super::attachment_safety::ReceivedAttachmentExportDescriptor, DesktopStateError>
    {
        let _lease = self
            .app
            .begin_content_operation()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        let room = parse_scoped_room_id(&space_id)?;
        let channel = parse_scoped_channel_id(&channel_id)?;
        let create = parse_scoped_operation_id(&create_operation_id)?;
        let origin = parse_scoped_operation_id(&origin_operation_id)?;
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.write().await;
        let result = hub_app::run_store_work(|| {
            if !self.device_binding_is_current(&binding, &device)
                || !self.device_unlock_binding_is_current(expected_binding)
            {
                return Err(DesktopStateError::StateUnavailable);
            }
            let view = self
                .app
                .scoped_rooms()
                .scoped_message_view(device.signing_device(), room, channel, create)
                .map_err(map_scoped_projection_error)?
                .ok_or(DesktopStateError::Scoped(ScopedErrorKind::NotFound))?;
            let file = scoped_available_attachment_reference(view.content, origin)?;
            self.require_scoped_attachment_origin_reference(room, channel, &file)?;
            Ok(super::attachment_safety::ReceivedAttachmentExportDescriptor::SpaceChannel(file))
        });
        device.lock();
        result
    }

    /// The newcomer rule (`hub_app::ScopedRoomUseCases::newcomer_holds_files`):
    /// `scoped_attachment_newcomer_held` while `reference` is a risky file,
    /// by its declared name and type or by `detected_type`, its
    /// authenticated bytes, and its author is still on probation.
    fn require_scoped_newcomer_release(
        &self,
        room: RoomId,
        view: &hub_app::ScopedMessageView,
        reference: &ScopedMessageAttachmentReference,
        detected_type: Option<&str>,
    ) -> Result<(), DesktopStateError> {
        if !hub_app::newcomer_risky_file(&reference.file_name, &reference.media_type, detected_type)
        {
            return Ok(());
        }
        let held = self
            .app
            .scoped_rooms()
            .newcomer_holds_files(room, view)
            .map_err(map_scoped_room_error)?;
        if held {
            return Err(DesktopStateError::Scoped(
                ScopedErrorKind::AttachmentNewcomerHeld,
            ));
        }
        Ok(())
    }

    /// [`Self::require_scoped_newcomer_release`] for a save: a newcomer's
    /// file is judged by its authenticated bytes as well, which only a
    /// newcomer's file still on probation pays for.
    #[allow(clippy::too_many_arguments)]
    async fn require_scoped_newcomer_export_release(
        &self,
        device: &DeviceKeyBundle,
        blobs: &hub_net::FilesystemBlobStore,
        room: RoomId,
        channel: RoomChannelId,
        create: RoomOperationId,
        origin: RoomOperationId,
    ) -> Result<(), DesktopStateError> {
        let scoped = self.app.scoped_rooms();
        let (view, reference) = {
            let _operation = self.operations.write().await;
            let view = scoped
                .scoped_message_view(device, room, channel, create)
                .map_err(map_scoped_projection_error)?
                .ok_or(DesktopStateError::Scoped(ScopedErrorKind::NotFound))?;
            let reference = scoped_message_attachment_reference(view.content.clone(), origin)?;
            (view, reference)
        };
        self.require_scoped_newcomer_release(room, &view, &reference, None)?;
        if !scoped
            .newcomer_holds_files(room, &view)
            .map_err(map_scoped_room_error)?
        {
            return Ok(());
        }
        let inspected = scoped
            .inspect_scoped_attachment_prefix(device, blobs, room, channel, origin)
            .await
            .map_err(map_scoped_room_error)?;
        let detected = hub_app::attachment_safety(
            &inspected.prefix,
            &reference.file_name,
            &reference.media_type,
        )
        .detected_type;
        self.require_scoped_newcomer_release(room, &view, &reference, Some(detected))
    }

    fn require_scoped_attachment_origin_reference(
        &self,
        room: RoomId,
        channel: RoomChannelId,
        reference: &ScopedMessageAttachmentReference,
    ) -> Result<(), DesktopStateError> {
        let binding = self
            .app
            .scoped_rooms()
            .scoped_attachment_origin_binding(room, channel, reference.origin_operation_id)
            .map_err(map_scoped_room_error)?;
        if binding.content_id != reference.content_id
            || binding.ciphertext_blob_hash != reference.ciphertext_blob_hash
            || binding.ciphertext_bytes != reference.ciphertext_bytes
        {
            return Err(DesktopStateError::AttachmentSaveIntentChanged);
        }
        Ok(())
    }

    /// Reads `create_operation_id`'s attachment into memory and returns its
    /// plaintext for the in-app viewer (plan slice T4): no file is written and
    /// the peer's file name is never used. Gated exactly as
    /// [`Self::scoped_export_attachment`] is -- content-operation lease,
    /// `blobs` cloned out of `content_blobs` before `operations` is ever
    /// touched, the device unlock outside `operations`, and the message lookup
    /// that refuses the attachment of a deleted or unreadable message -- so a
    /// preview never shows what a save would refuse.
    ///
    /// What differs is the answer for an attachment this device has not
    /// downloaded: `scoped_attachment_not_downloaded`
    /// ([`require_scoped_previewable_attachment`]), which the viewer answers
    /// with a download. A plaintext over [`SCOPED_ATTACHMENT_PREVIEW_MAX_BYTES`]
    /// is `scoped_attachment_preview_too_large`; the read stops at the cap
    /// rather than decrypting the rest of the file.
    pub async fn scoped_preview_attachment(
        &self,
        space_id: String,
        channel_id: String,
        create_operation_id: String,
        origin_operation_id: String,
    ) -> Result<Vec<u8>, DesktopStateError> {
        let _permit = super::attachment_safety::ATTACHMENT_SAFETY_WORKERS
            .acquire()
            .await
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        let account = self
            .event_account_id()
            .ok_or(DesktopStateError::StateUnavailable)?;
        let key = super::clean_images::attachment_key(
            account,
            "viewer",
            &[
                "space",
                &space_id,
                &channel_id,
                &create_operation_id,
                &origin_operation_id,
            ],
        );
        if let Some(cached) = super::clean_images::cached(&key) {
            self.scoped_preview_attachment_within(
                space_id,
                channel_id,
                create_operation_id,
                origin_operation_id,
                SCOPED_ATTACHMENT_PREVIEW_MAX_BYTES,
                true,
            )
            .await?;
            if self.event_account_id() != Some(account) {
                return Err(DesktopStateError::StateUnavailable);
            }
            return cached.map(|image| image.bytes.clone()).map_err(|_| {
                DesktopStateError::Scoped(ScopedErrorKind::AttachmentPreviewUnsupported)
            });
        }
        let bytes = self
            .scoped_preview_attachment_within(
                space_id.clone(),
                channel_id.clone(),
                create_operation_id.clone(),
                origin_operation_id.clone(),
                SCOPED_ATTACHMENT_PREVIEW_MAX_BYTES,
                false,
            )
            .await?;
        let report = self
            .scoped_attachment_safety(
                space_id,
                channel_id,
                create_operation_id,
                origin_operation_id,
                Some(&bytes),
            )
            .await?;
        if report.preview_limit_exceeded
            || (report.detected_type == "svg" && bytes.len() > 1024 * 1024)
        {
            return Err(DesktopStateError::Scoped(
                ScopedErrorKind::AttachmentPreviewTooLarge,
            ));
        }
        if !report.preview_allowed {
            return Err(DesktopStateError::Scoped(
                ScopedErrorKind::AttachmentPreviewUnsupported,
            ));
        }
        // A GIF past its frame budget is shown as its first frame instead (below).
        if matches!(report.detected_type, "png" | "jpeg" | "webp")
            && !hub_app::attachment_preview_image_is_bounded(&bytes)
        {
            return Err(DesktopStateError::Scoped(
                ScopedErrorKind::AttachmentPreviewUnsupported,
            ));
        }
        // The viewer is handed a clean copy of a raster image, never the peer's bytes.
        let bytes = if matches!(report.detected_type, "png" | "jpeg" | "webp" | "gif") {
            super::clean_images::clean_and_cache(key, bytes, hub_app::CLEAN_IMAGE_VIEWER_EDGE)
                .await
                .map_err(|_| {
                    DesktopStateError::Scoped(ScopedErrorKind::AttachmentPreviewUnsupported)
                })?
                .bytes
                .clone()
        } else {
            bytes
        };
        if self.event_account_id() != Some(account) {
            return Err(DesktopStateError::StateUnavailable);
        }
        Ok(bytes)
    }

    pub(super) async fn scoped_attachment_safety(
        &self,
        space_id: String,
        channel_id: String,
        create_operation_id: String,
        origin_operation_id: String,
        prefix: Option<&[u8]>,
    ) -> Result<hub_app::AttachmentSafety, DesktopStateError> {
        let _content_operation = self
            .app
            .begin_content_operation()
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        let room = parse_scoped_room_id(&space_id)?;
        let channel = parse_scoped_channel_id(&channel_id)?;
        let create = parse_scoped_operation_id(&create_operation_id)?;
        let origin = parse_scoped_operation_id(&origin_operation_id)?;
        let blobs =
            self.content_blobs
                .lock()
                .await
                .as_ref()
                .cloned()
                .ok_or(DesktopStateError::Scoped(
                    ScopedErrorKind::StorageUnavailable,
                ))?;
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.write().await;
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            return Err(scoped_stale_binding());
        }
        let scoped = self.app.scoped_rooms();
        let resolve = || {
            let view = scoped
                .scoped_message_view(device.signing_device(), room, channel, create)
                .map_err(map_scoped_projection_error)?
                .ok_or(DesktopStateError::Scoped(ScopedErrorKind::NotFound))?;
            require_scoped_previewable_attachment(view.content.clone(), origin)?;
            let reference = scoped_available_attachment_reference(view.content.clone(), origin)?;
            Ok((reference, view))
        };
        let resolved = resolve();
        // Pass-3 D2-03: the prefix inspection authenticates the whole file, so it runs without
        // the global operations lock; the result is checked again under it.
        drop(_operation);
        let result = async {
            let (reference, view) = resolved?;
            let captured;
            let (bytes, actual_file_bytes, archive_risky) = if let Some(file) = prefix {
                // A preview hands in the whole file.
                (
                    file,
                    file.len() as u64,
                    hub_app::archive_bytes_have_risky_entries(file),
                )
            } else {
                let inspected = scoped
                    .inspect_scoped_attachment_prefix(
                        device.signing_device(),
                        &blobs,
                        room,
                        channel,
                        origin,
                    )
                    .await
                    .map_err(map_scoped_room_error)?;
                let file_bytes = inspected.file_bytes;
                let archive_risky = inspected.archive_risky;
                captured = inspected.prefix;
                (captured.as_slice(), file_bytes, archive_risky)
            };
            let _operation = self.operations.write().await;
            let (current, _) = resolve()?;
            if !self.device_binding_is_current(&binding, &device) || current != reference {
                return Err(scoped_stale_binding());
            }
            let mut safety = scoped_safety_from_verified_prefix(
                bytes,
                &reference,
                actual_file_bytes,
                SCOPED_ATTACHMENT_PREVIEW_MAX_BYTES,
            );
            safety.archive_risky = archive_risky;
            // Every preview, open and save inspects first: none reaches a
            // newcomer's held file.
            self.require_scoped_newcomer_release(
                room,
                &view,
                &reference,
                Some(safety.detected_type),
            )?;
            match self.require_scoped_attachment_origin_reference(room, channel, &reference) {
                Ok(()) => {}
                Err(DesktopStateError::AttachmentSaveIntentChanged) => {
                    safety.mismatch = true;
                    safety.preview_allowed = false;
                }
                Err(error) => return Err(error),
            }
            Ok(safety)
        }
        .await;
        device.lock();
        result
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn scoped_preview_attachment_within(
        &self,
        space_id: String,
        channel_id: String,
        create_operation_id: String,
        origin_operation_id: String,
        max_bytes: u64,
        validate_only: bool,
    ) -> Result<Vec<u8>, DesktopStateError> {
        // Lease first, as `scoped_export_attachment` does -- input parsing
        // comes after, not before.
        let _content_operation = self
            .app
            .begin_content_operation()
            .map_err(|_| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id = parse_scoped_channel_id(&channel_id)?;
        let create_operation_id = parse_scoped_operation_id(&create_operation_id)?;
        let origin_operation_id = parse_scoped_operation_id(&origin_operation_id)?;
        let blobs = self
            .content_blobs
            .lock()
            .await
            .as_ref()
            .cloned()
            .ok_or_else(|| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        let (device, binding) = self
            .unlock_device_outside_operations(DesktopStateError::DeviceUnlock)
            .await?;
        let _operation = self.operations.write().await;
        if !self.device_binding_is_current(&binding, &device) {
            device.lock();
            return Err(scoped_stale_binding());
        }
        let resolved = self
            .app
            .scoped_rooms()
            .scoped_message_view(
                device.signing_device(),
                room_id,
                channel_id,
                create_operation_id,
            )
            .map_err(map_scoped_projection_error)
            .and_then(|view| {
                let view = view.ok_or(DesktopStateError::Scoped(ScopedErrorKind::NotFound))?;
                require_scoped_previewable_attachment(view.content, origin_operation_id)
            });
        if let Err(error) = resolved {
            device.lock();
            return Err(error);
        }
        if validate_only {
            device.lock();
            return Ok(Vec::new());
        }
        // Pass-3 D2-03: the preview authenticates the whole file without the global operations
        // lock; its bytes are returned only while the state it was bound to is current.
        drop(_operation);
        let result = self
            .app
            .scoped_rooms()
            .preview_scoped_attachment(
                device.signing_device(),
                &blobs,
                room_id,
                channel_id,
                origin_operation_id,
                max_bytes,
            )
            .await
            .map_err(map_scoped_room_error);
        let _operation = self.operations.write().await;
        let current = self.device_binding_is_current(&binding, &device);
        device.lock();
        let bytes = result?;
        if !current {
            return Err(scoped_stale_binding());
        }
        Ok(bytes)
    }
}

/// Webxdc S5: what a scoped attachment message says besides its files.
struct ScopedAttachmentMessage<'a> {
    text: &'a str,
    refs: &'a [hub_core::channel_message_payload::TextRef],
    reply_to: Option<RoomOperationId>,
    /// The mini app the message starts: the manifest's name, the bundle icon's hash and the
    /// BLAKE3 hash of the plaintext bundle.
    app: Option<(String, Option<[u8; 32]>, [u8; 32])>,
    /// docs/design/threads.md: the thread the message goes into.
    thread: Option<RoomOperationId>,
    /// A bot's embeds and components; a thumbnail names one of `outgoing` by index.
    rich: Option<hub_app::ScopedBotRich>,
    /// The message is forwarded from another chat.
    forwarded: bool,
    /// The video posters among `outgoing`, named by index.
    video_posters: Vec<hub_core::video_poster::VideoPoster>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_inspection_limits_use_verified_file_count_not_the_claimed_reference() {
        use hub_core::ids::{CiphertextBlobHash, ContentId};
        let mut reference = ScopedMessageAttachmentReference {
            origin_operation_id: RoomOperationId::from_bytes([1; 32]),
            content_id: ContentId::from_bytes([2; 32]),
            ciphertext_blob_hash: CiphertextBlobHash::from_bytes([3; 32]),
            ciphertext_bytes: 100_100,
            plaintext_bytes: 1,
            file_name: "notes.txt".into(),
            media_type: "text/plain".into(),
            origin_account_id: None,
            state: ScopedAttachmentState::Available,
        };
        let safety = scoped_safety_from_verified_prefix(b"safe text", &reference, 90_000, 100_000);
        assert!(safety.mismatch && !safety.preview_allowed && !safety.preview_limit_exceeded);
        reference.plaintext_bytes = 90_300;
        let safety = scoped_safety_from_verified_prefix(b"safe text", &reference, 90_000, 90_000);
        assert!(safety.preview_allowed && !safety.mismatch);
        let safety = scoped_safety_from_verified_prefix(b"safe text", &reference, 90_000, 89_999);
        assert!(safety.preview_limit_exceeded && !safety.preview_allowed);
        reference.file_name = "icon.svg".into();
        reference.media_type = "image/svg+xml".into();
        reference.plaintext_bytes = 2 * 1024 * 1024;
        let safety = scoped_safety_from_verified_prefix(
            b"<svg xmlns='http://www.w3.org/2000/svg'/>",
            &reference,
            1024 * 1024 + 1,
            SCOPED_ATTACHMENT_PREVIEW_MAX_BYTES,
        );
        assert!(safety.preview_limit_exceeded && !safety.preview_allowed);
    }

    #[tokio::test]
    async fn save_preflight_rejects_hints_that_do_not_match_the_admitted_origin() {
        let (_directory, state) = ready_state().await;
        let (space, channel, create, origin) =
            send_attachment_note(&state, b"known attachment").await;
        let room = parse_scoped_room_id(&space).unwrap();
        let channel = parse_scoped_channel_id(&channel).unwrap();
        let create = parse_scoped_operation_id(&create).unwrap();
        let origin = parse_scoped_operation_id(&origin).unwrap();
        let device = state.app.unlock_local_device_platform_user().await.unwrap();
        let view = state
            .app
            .scoped_rooms()
            .scoped_message_view(device.signing_device(), room, channel, create)
            .unwrap()
            .unwrap();
        device.lock();
        let reference = scoped_available_attachment_reference(view.content, origin).unwrap();
        state
            .require_scoped_attachment_origin_reference(room, channel, &reference)
            .unwrap();
        for field in 0..3 {
            let mut wrong = reference.clone();
            match field {
                0 => wrong.ciphertext_bytes = 1,
                1 => wrong.content_id = hub_core::ids::ContentId::from_bytes([0x77; 32]),
                _ => {
                    wrong.ciphertext_blob_hash =
                        hub_core::ids::CiphertextBlobHash::from_bytes([0x78; 32])
                }
            }
            assert!(matches!(
                state.require_scoped_attachment_origin_reference(room, channel, &wrong),
                Err(DesktopStateError::AttachmentSaveIntentChanged)
            ));
        }
    }

    /// A fetch step that outlived its deadline reads as failed transfers,
    /// which the person retries.
    #[test]
    fn a_stalled_space_file_fetch_reads_as_failed_transfers() {
        for phase in [
            hub_app::AttachmentFetchPhase::Connect,
            hub_app::AttachmentFetchPhase::Plan,
            hub_app::AttachmentFetchPhase::Persist,
        ] {
            let kind =
                scoped_attachment_fetch_error_kind(&ScopedAttachmentFetchError::Stalled(phase));
            assert_eq!(kind.code(), "scoped_attachment_transfers_failed");
        }
        assert_eq!(
            scoped_attachment_fetch_error_kind(&ScopedAttachmentFetchError::Paused).code(),
            "scoped_attachment_transfers_failed",
            "a system pause reads as a transfer the person may retry"
        );
    }

    #[test]
    fn attachment_fetch_failures_have_distinct_actionable_codes() {
        use hub_app::ScopedAttachmentPermitRequestError;

        let cases = [
            (
                ScopedAttachmentFetchError::ContentUnavailable,
                "scoped_attachment_content_unavailable",
            ),
            (
                ScopedAttachmentFetchError::NoConnectedPeer,
                "scoped_attachment_no_connected_peer",
            ),
            (
                ScopedAttachmentFetchError::EveryPeerRefused(
                    ScopedAttachmentPermitRequestError::NoLiveSession,
                ),
                "scoped_attachment_peers_refused",
            ),
            (
                ScopedAttachmentFetchError::EveryTransferFailed(
                    ScopedAttachmentTransferError::Connect,
                ),
                "scoped_attachment_transfers_failed",
            ),
            (
                ScopedAttachmentFetchError::EveryTransferFailed(
                    ScopedAttachmentTransferError::PeerLacksProtocol,
                ),
                "peer_needs_update",
            ),
        ];
        let mut codes = std::collections::HashSet::new();
        for (error, expected) in cases {
            let kind = scoped_attachment_fetch_error_kind(&error);
            assert_eq!(kind.code(), expected);
            assert!(codes.insert(kind.code()));
        }
        assert!(matches!(
            map_scoped_attachment_fetch_network_error(
                DesktopScopedAttachmentFetchNetworkError::Unconfigured
            ),
            DesktopStateError::Scoped(ScopedErrorKind::NetworkUnavailable)
        ));
    }

    use std::time::Duration;

    use hub_app::ScopedRoomError;
    use hub_core::ids::{CiphertextBlobHash, ContentId};
    use tokio::time::timeout;

    use crate::command_error::CommandError;
    use crate::state::attachment_selections::DesktopAsyncContentTestGate;

    const SHORT_WAIT: Duration = Duration::from_secs(5);
    const COMMAND_WAIT: Duration = Duration::from_secs(15);

    /// An expired or unknown selection reaches the composer as the picker's
    /// own codes, which make it drop the token and ask for the files again,
    /// instead of the generic `scoped_invalid_input` a retry resent forever.
    #[test]
    fn a_dead_selection_reports_the_specific_selection_codes() {
        assert!(matches!(
            map_scoped_attachment_selection_error(AttachmentSelectionError::Expired),
            DesktopStateError::SpaceAttachmentSelectionExpired
        ));
        assert!(matches!(
            map_scoped_attachment_selection_error(AttachmentSelectionError::Invalid),
            DesktopStateError::SpaceAttachmentSelectionInvalid
        ));
        assert!(matches!(
            map_scoped_attachment_selection_error(AttachmentSelectionError::InUse),
            DesktopStateError::Scoped(ScopedErrorKind::InvalidInput)
        ));
    }

    /// Mirrors `scoped_space_settings.rs`'s own `ready_state` test-harness
    /// convention: a fresh account, no network, content storage initialized
    /// (needed for `content_blobs` to resolve at all). The returned
    /// directory owns the vault/store files and must outlive `state`.
    async fn ready_state() -> (tempfile::TempDir, DesktopState) {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        state.initialize_content_storage().await.unwrap();
        (directory, state)
    }

    /// The directories and the mailbox [`ready_networked_state`] keeps, and its state.
    type NetworkedState = (tempfile::TempDir, DesktopState);

    /// A ready account whose network is configured on the local-only
    /// transport, naming a local mailbox (R-DESK-2): a download then takes the
    /// running network's fetcher and parks in its transfer. The directories
    /// and the mailbox must outlive the state.
    async fn ready_networked_state() -> NetworkedState {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open_with_network(
            Some(directory.path()),
            Some(crate::network::DesktopNetworkConfig::local()),
        )
        .unwrap();
        state.create_account().await.unwrap();
        state.initialize_content_storage().await.unwrap();
        (directory, state)
    }

    /// Registers a selection through the same public
    /// `register_space_attachment_selection` the `pick_space_attachments`
    /// command itself calls, then reads the token/generation back out
    /// through `serde_json` -- `PickSpaceAttachmentsResponse`'s own fields
    /// are private to `state::attachment_selections`, so this is the same
    /// JSON-value bridge every scoped test in this file's siblings already
    /// uses for its own DTOs.
    fn register_selection(
        state: &DesktopState,
        space_id: &str,
        channel_id: &str,
        path: std::path::PathBuf,
    ) -> ScopedAttachmentSelectionRef {
        let picked = state
            .register_space_attachment_selection(
                space_id.to_owned(),
                channel_id.to_owned(),
                vec![path],
            )
            .unwrap();
        let picked = serde_json::to_value(picked).unwrap();
        ScopedAttachmentSelectionRef {
            selection_token: picked["selectionToken"].as_str().unwrap().to_owned(),
            generation: u32::try_from(picked["generation"].as_u64().unwrap()).unwrap(),
            allow_unstripped: false,
        }
    }

    #[tokio::test]
    async fn send_export_and_reexport_attachment_round_trips_and_refuses_overwrite() {
        let (_directory, state) = ready_state().await;
        let created = state
            .scoped_create_space("Attachment Space".to_owned())
            .await
            .unwrap();
        let created = serde_json::to_value(created).unwrap();
        let space_id = created["spaceId"].as_str().unwrap().to_owned();
        let created_channel = state
            .scoped_create_channel(
                space_id.clone(),
                "general".to_owned(),
                crate::state::ScopedChannelAccessChoice::Open,
                None,
            )
            .await
            .unwrap();
        let created_channel = serde_json::to_value(created_channel).unwrap();
        let channel_id = created_channel["channelId"].as_str().unwrap().to_owned();

        let source_directory = tempfile::tempdir().unwrap();
        let source_path = source_directory.path().join("note.txt");
        let original_bytes: Vec<u8> = b"hello scoped attachment bytes".to_vec();
        std::fs::write(&source_path, &original_bytes).unwrap();

        let attachment_selection = register_selection(&state, &space_id, &channel_id, source_path);
        let sent = state
            .scoped_send_attachments(
                space_id.clone(),
                channel_id.clone(),
                Some("a caption".to_owned()),
                None,
                None,
                Vec::new(),
                None,
                attachment_selection,
            )
            .await
            .unwrap();
        let sent = serde_json::to_value(sent).unwrap();
        assert_eq!(sent["messageId"].as_str().unwrap().len(), 64);
        let create_operation_id = sent["operationId"].as_str().unwrap().to_owned();

        let page = state
            .scoped_channel_messages(space_id.clone(), channel_id.clone(), None, 16)
            .await
            .unwrap();
        let page = serde_json::to_value(page).unwrap();
        let messages = page["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(
            messages[0]["createOperationId"].as_str().unwrap(),
            create_operation_id
        );
        assert_eq!(messages[0]["content"]["kind"], "available");
        assert_eq!(messages[0]["content"]["text"], "a caption");
        let attachments = messages[0]["content"]["attachments"].as_array().unwrap();
        assert_eq!(attachments.len(), 1);
        assert_eq!(attachments[0]["fileName"], "note.txt");
        assert_eq!(attachments[0]["state"], "available");
        let origin_operation_id = attachments[0]["originOperationId"]
            .as_str()
            .unwrap()
            .to_owned();

        let export_directory = tempfile::tempdir().unwrap();
        let exported = state
            .scoped_export_attachment(
                space_id.clone(),
                channel_id.clone(),
                create_operation_id.clone(),
                origin_operation_id.clone(),
                export_directory.path().to_path_buf(),
            )
            .await
            .unwrap();
        let exported = serde_json::to_value(exported).unwrap();
        let destination = exported["destination"].as_str().unwrap().to_owned();
        assert_eq!(
            exported["fileBytes"].as_u64().unwrap(),
            original_bytes.len() as u64
        );
        let destination_path = std::path::PathBuf::from(&destination);
        assert_eq!(std::fs::read(&destination_path).unwrap(), original_bytes);
        #[cfg(target_os = "windows")]
        assert!(
            std::fs::read_to_string(format!("{}:Zone.Identifier", destination_path.display()))
                .unwrap()
                .contains("ZoneId=3")
        );

        // A second export into the same folder never overwrites the first:
        // it lands beside it as `note (1).txt`, and the first is untouched.
        let second_export = state
            .scoped_export_attachment(
                space_id,
                channel_id,
                create_operation_id,
                origin_operation_id,
                export_directory.path().to_path_buf(),
            )
            .await
            .unwrap();
        let second_export = serde_json::to_value(second_export).unwrap();
        let second_destination =
            std::path::PathBuf::from(second_export["destination"].as_str().unwrap());
        assert_eq!(
            second_destination,
            export_directory.path().join("note (1).txt")
        );
        assert_eq!(std::fs::read(&second_destination).unwrap(), original_bytes);
        assert_eq!(
            std::fs::read(&destination_path).unwrap(),
            original_bytes,
            "the first export's file must be untouched by the second"
        );
    }

    /// Creates a Space with one open channel; returns their ids.
    async fn create_space_channel(state: &DesktopState) -> (String, String) {
        let created = state
            .scoped_create_space("Commit Space".to_owned())
            .await
            .unwrap();
        let created = serde_json::to_value(created).unwrap();
        let space_id = created["spaceId"].as_str().unwrap().to_owned();
        let created_channel = state
            .scoped_create_channel(
                space_id.clone(),
                "general".to_owned(),
                crate::state::ScopedChannelAccessChoice::Open,
                None,
            )
            .await
            .unwrap();
        let created_channel = serde_json::to_value(created_channel).unwrap();
        let channel_id = created_channel["channelId"].as_str().unwrap().to_owned();
        (space_id, channel_id)
    }

    /// The messages `channel_id` shows, newest first.
    async fn channel_messages(
        state: &DesktopState,
        space_id: &str,
        channel_id: &str,
    ) -> Vec<serde_json::Value> {
        let page = state
            .scoped_channel_messages(space_id.to_owned(), channel_id.to_owned(), None, 16)
            .await
            .unwrap();
        serde_json::to_value(page).unwrap()["messages"]
            .as_array()
            .unwrap()
            .clone()
    }

    /// BE-04: a caption the message cannot carry is refused before any file
    /// is encrypted or imported, and the selection stays for a retry, which
    /// then sends with a caption exactly at the bound.
    #[tokio::test]
    async fn an_oversized_caption_is_refused_before_any_file_is_staged() {
        use hub_core::channel_message_payload::CHANNEL_MESSAGE_TEXT_BYTES;

        let (_directory, state) = ready_state().await;
        let (space_id, channel_id) = create_space_channel(&state).await;
        let source_directory = tempfile::tempdir().unwrap();
        let source_path = source_directory.path().join("caption.txt");
        std::fs::write(&source_path, b"a file under a long caption").unwrap();
        let selection = register_selection(&state, &space_id, &channel_id, source_path);
        let retry = ScopedAttachmentSelectionRef {
            selection_token: selection.selection_token.clone(),
            generation: selection.generation,
            allow_unstripped: false,
        };

        // Four-byte characters: the byte bound holds 4,000 of them, so one more is over both
        // bounds, then exactly at them.
        let over = "\u{1f600}".repeat(CHANNEL_MESSAGE_TEXT_BYTES / 4 + 1);
        assert_eq!(over.len(), CHANNEL_MESSAGE_TEXT_BYTES + 4);
        let refused = state
            .scoped_send_attachments(
                space_id.clone(),
                channel_id.clone(),
                Some(over),
                None,
                None,
                Vec::new(),
                None,
                selection,
            )
            .await;
        assert!(
            matches!(
                refused,
                Err(DesktopStateError::Scoped(ScopedErrorKind::InvalidInput))
            ),
            "{refused:?}"
        );
        let blobs = state.content_blobs.lock().await.clone().unwrap();
        assert!(
            blobs.list_ciphertext_hashes().await.unwrap().is_empty(),
            "an oversized caption encrypts and imports nothing"
        );
        assert!(
            channel_messages(&state, &space_id, &channel_id)
                .await
                .is_empty()
        );

        let exact = "\u{1f600}".repeat(CHANNEL_MESSAGE_TEXT_BYTES / 4);
        assert_eq!(exact.len(), CHANNEL_MESSAGE_TEXT_BYTES);
        let sent = state
            .scoped_send_attachments(
                space_id.clone(),
                channel_id.clone(),
                Some(exact.clone()),
                None,
                None,
                Vec::new(),
                None,
                retry,
            )
            .await
            .expect("the kept selection sends with a caption at the bound");
        let sent = serde_json::to_value(sent).unwrap();
        let messages = channel_messages(&state, &space_id, &channel_id).await;
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["createOperationId"], sent["operationId"]);
        assert_eq!(messages[0]["content"]["text"], exact.as_str());
    }

    /// FE-03: an attachment send takes the mention picker's accounts as a
    /// text send does. An invalid one refuses the send before the selection
    /// is used, so the selection stays for a retry; valid ones are told of the
    /// committed message best effort, here none (the only member is the
    /// sender, and an account outside the Space is left out), which never
    /// fails the send.
    #[tokio::test]
    async fn an_attachment_send_takes_the_picked_mentions_as_a_text_send_does() {
        let (_directory, state) = ready_state().await;
        let (space_id, channel_id) = create_space_channel(&state).await;
        let source_directory = tempfile::tempdir().unwrap();
        let source_path = source_directory.path().join("mentioned.txt");
        std::fs::write(&source_path, b"a file for someone").unwrap();
        let selection = register_selection(&state, &space_id, &channel_id, source_path);
        let retry = ScopedAttachmentSelectionRef {
            selection_token: selection.selection_token.clone(),
            generation: selection.generation,
            allow_unstripped: false,
        };
        let own_account = encode_id(state.event_account_id().unwrap().as_bytes());

        let refused = state
            .scoped_send_attachments(
                space_id.clone(),
                channel_id.clone(),
                Some("look".to_owned()),
                None,
                None,
                vec!["not-an-account".to_owned()],
                None,
                selection,
            )
            .await;
        assert!(
            matches!(
                refused,
                Err(DesktopStateError::Scoped(ScopedErrorKind::InvalidInput))
            ),
            "{refused:?}"
        );
        assert!(
            channel_messages(&state, &space_id, &channel_id)
                .await
                .is_empty()
        );

        let sent = state
            .scoped_send_attachments(
                space_id.clone(),
                channel_id.clone(),
                Some("look".to_owned()),
                None,
                None,
                vec![own_account, "ab".repeat(32)],
                None,
                retry,
            )
            .await
            .expect("the kept selection sends; unreachable mentions never fail it");
        let sent = serde_json::to_value(sent).unwrap();
        let messages = channel_messages(&state, &space_id, &channel_id).await;
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["createOperationId"], sent["operationId"]);
    }

    /// The binding the origin `origin` of `channel_id` publishes.
    fn origin_binding(
        state: &DesktopState,
        space_id: &str,
        channel_id: &str,
        origin: &serde_json::Value,
    ) -> hub_core::content::ContentDescriptorBinding {
        state
            .app
            .scoped_rooms()
            .scoped_attachment_origin_binding(
                parse_scoped_room_id(space_id).unwrap(),
                parse_scoped_channel_id(channel_id).unwrap(),
                parse_scoped_operation_id(origin.as_str().unwrap()).unwrap(),
            )
            .unwrap()
    }

    /// BE-03: naming an origin's pin fails after its message committed (here
    /// another blob already holds the pin's name, as a failing tag write
    /// would leave it). The send still answers with the committed message,
    /// the commit consumed the selection so a retry cannot author a second
    /// message, and the next content maintenance pass names the pin once it
    /// can, with no new operation.
    #[tokio::test]
    async fn a_pin_failure_after_the_commit_keeps_one_message_and_maintenance_repairs_the_pin() {
        timeout(Duration::from_secs(60), async {
            let (_directory, state) = ready_state().await;
            let state = Arc::new(state);
            let (space_id, channel_id) = create_space_channel(&state).await;
            let blobs = state.content_blobs.lock().await.clone().unwrap();
            // The live reconciliation worker names a committed origin's missing pin on its own
            // pages, so it could name the second pin while the send is parked, before the
            // conflicting pin is planted. Stop it: only the maintenance pass below may repair.
            if let Some(runtime) = state.content_reconciliation.lock().await.take() {
                runtime.shutdown().await.unwrap();
            }
            let source_directory = tempfile::tempdir().unwrap();

            let first_path = source_directory.path().join("first.txt");
            std::fs::write(&first_path, b"the first file").unwrap();
            let first = register_selection(&state, &space_id, &channel_id, first_path);
            state
                .scoped_send_attachments(
                    space_id.clone(),
                    channel_id.clone(),
                    Some("first".to_owned()),
                    None,
                    None,
                    Vec::new(),
                    None,
                    first,
                )
                .await
                .unwrap();
            let messages = channel_messages(&state, &space_id, &channel_id).await;
            let first_binding = origin_binding(
                &state,
                &space_id,
                &channel_id,
                &messages[0]["content"]["attachments"][0]["originOperationId"],
            );
            let first_ciphertext = source_directory.path().join("first.ciphertext");
            blobs
                .export_ciphertext(first_binding.ciphertext_blob_hash, &first_ciphertext)
                .await
                .unwrap();

            let second_path = source_directory.path().join("second.txt");
            std::fs::write(&second_path, b"the second file, committed before its pin").unwrap();
            let second = register_selection(&state, &space_id, &channel_id, second_path);
            let retry = ScopedAttachmentSelectionRef {
                selection_token: second.selection_token.clone(),
                generation: second.generation,
                allow_unstripped: false,
            };
            let gate = DesktopAsyncContentTestGate::default();
            state
                .content_test_gates
                .lock()
                .await
                .before_scoped_attachment_finish = Some(gate.clone());
            let send_state = Arc::clone(&state);
            let (send_space, send_channel) = (space_id.clone(), channel_id.clone());
            let send = tokio::spawn(async move {
                send_state
                    .scoped_send_attachments(
                        send_space,
                        send_channel,
                        Some("second".to_owned()),
                        None,
                        None,
                        Vec::new(),
                        None,
                        second,
                    )
                    .await
            });
            timeout(SHORT_WAIT, gate.wait_until_entered())
                .await
                .expect("the send parks after its commit");
            let messages = channel_messages(&state, &space_id, &channel_id).await;
            assert_eq!(messages.len(), 2, "the message is committed: {messages:?}");
            let committed = messages
                .iter()
                .find(|message| message["content"]["text"] == "second")
                .unwrap()
                .clone();
            let second_binding = origin_binding(
                &state,
                &space_id,
                &channel_id,
                &committed["content"]["attachments"][0]["originOperationId"],
            );
            let conflicting = hub_net::ScopedAttachmentPin {
                content_id: second_binding.content_id,
                hash: first_binding.ciphertext_blob_hash,
            };
            blobs
                .import_pinned_scoped_attachment_ciphertext(
                    &first_ciphertext,
                    second_binding.content_id,
                    first_binding.ciphertext_blob_hash,
                    first_binding.ciphertext_bytes,
                )
                .await
                .unwrap();
            gate.release();
            let sent = timeout(COMMAND_WAIT, send)
                .await
                .expect("the send ends after the gate")
                .unwrap()
                .expect("a committed message is sent even when its pin is not named");
            state
                .content_test_gates
                .lock()
                .await
                .before_scoped_attachment_finish = None;
            let sent = serde_json::to_value(sent).unwrap();
            assert_eq!(sent["operationId"], committed["createOperationId"]);

            let again = state
                .scoped_send_attachments(
                    space_id.clone(),
                    channel_id.clone(),
                    Some("second".to_owned()),
                    None,
                    None,
                    Vec::new(),
                    None,
                    retry,
                )
                .await;
            assert!(
                matches!(
                    again,
                    Err(DesktopStateError::SpaceAttachmentSelectionInvalid)
                ),
                "the commit consumed the selection: {again:?}"
            );
            assert_eq!(
                channel_messages(&state, &space_id, &channel_id).await.len(),
                2
            );

            let second_pin = hub_net::ScopedAttachmentPin {
                content_id: second_binding.content_id,
                hash: second_binding.ciphertext_blob_hash,
            };
            assert!(
                blobs
                    .acquire_verified_scoped_attachment_lease(
                        second_pin,
                        second_binding.ciphertext_bytes
                    )
                    .await
                    .is_err(),
                "the pin was not named"
            );
            assert!(
                blobs
                    .remove_scoped_attachment_pin_if_hash(conflicting)
                    .await
                    .unwrap()
            );
            state.run_content_gc_maintenance().await.unwrap();
            blobs
                .acquire_verified_scoped_attachment_lease(
                    second_pin,
                    second_binding.ciphertext_bytes,
                )
                .await
                .expect("maintenance named the committed origin's pin");
            assert_eq!(
                channel_messages(&state, &space_id, &channel_id).await.len(),
                2,
                "the repair authored nothing"
            );
        })
        .await
        .expect("the post-commit pin test must not hang");
    }

    /// Creates a Space and a channel, sends one attachment named `note.txt`
    /// holding `bytes` into it, and returns the four ids a preview names: the
    /// Space, the channel, the message and the attachment's origin.
    async fn send_attachment_note(
        state: &DesktopState,
        bytes: &[u8],
    ) -> (String, String, String, String) {
        send_attachment_named(state, bytes, "note.txt").await
    }

    async fn send_attachment_named(
        state: &DesktopState,
        bytes: &[u8],
        name: &str,
    ) -> (String, String, String, String) {
        let created = state
            .scoped_create_space("Preview Space".to_owned())
            .await
            .unwrap();
        let created = serde_json::to_value(created).unwrap();
        let space_id = created["spaceId"].as_str().unwrap().to_owned();
        let created_channel = state
            .scoped_create_channel(
                space_id.clone(),
                "general".to_owned(),
                crate::state::ScopedChannelAccessChoice::Open,
                None,
            )
            .await
            .unwrap();
        let created_channel = serde_json::to_value(created_channel).unwrap();
        let channel_id = created_channel["channelId"].as_str().unwrap().to_owned();

        let source_directory = tempfile::tempdir().unwrap();
        let source_path = source_directory.path().join(name);
        std::fs::write(&source_path, bytes).unwrap();
        let attachment_selection = register_selection(state, &space_id, &channel_id, source_path);
        let sent = state
            .scoped_send_attachments(
                space_id.clone(),
                channel_id.clone(),
                Some("a caption".to_owned()),
                None,
                None,
                Vec::new(),
                None,
                attachment_selection,
            )
            .await
            .unwrap();
        let sent = serde_json::to_value(sent).unwrap();
        let create_operation_id = sent["operationId"].as_str().unwrap().to_owned();

        let page = state
            .scoped_channel_messages(space_id.clone(), channel_id.clone(), None, 16)
            .await
            .unwrap();
        let page = serde_json::to_value(page).unwrap();
        let origin_operation_id =
            page["messages"][0]["content"]["attachments"][0]["originOperationId"]
                .as_str()
                .unwrap()
                .to_owned();
        (
            space_id,
            channel_id,
            create_operation_id,
            origin_operation_id,
        )
    }

    async fn received_fetch_metadata(
        state: &DesktopState,
        space: &str,
        channel: &str,
    ) -> ReceivedAttachmentExpectedMetadata {
        let page = serde_json::to_value(
            state
                .scoped_channel_messages(space.to_owned(), channel.to_owned(), None, 16)
                .await
                .unwrap(),
        )
        .unwrap();
        let file = &page["messages"][0]["content"]["attachments"][0];
        ReceivedAttachmentExpectedMetadata {
            file_name: file["fileName"].as_str().unwrap().into(),
            media_type: file["mediaType"].as_str().unwrap().into(),
            plaintext_bytes: file["plaintextBytes"].as_u64().unwrap(),
        }
    }

    fn release_scoped_fixture_custody(
        state: &DesktopState,
        space: &str,
        channel: &str,
        origin: &str,
    ) {
        let binding = state
            .app
            .scoped_rooms()
            .scoped_attachment_origin_binding(
                parse_scoped_room_id(space).unwrap(),
                parse_scoped_channel_id(channel).unwrap(),
                parse_scoped_operation_id(origin).unwrap(),
            )
            .unwrap();
        let key = hub_store::PhysicalBlobKey::from_bytes(*binding.ciphertext_blob_hash.as_bytes());
        let owners = state.app.store().physical_blobs().owners(key, 16).unwrap();
        for owner in owners {
            state
                .app
                .store()
                .physical_blobs()
                .remove_owner(key, binding.ciphertext_bytes, &owner, now_ms())
                .unwrap();
        }
        assert!(!state.app.store().physical_blobs().is_held(key).unwrap());
    }

    #[tokio::test]
    async fn received_fetch_rejects_descriptor_drift_and_automatic_size_before_network_startup() {
        let (_directory, state) = ready_state().await;
        let (space, channel, create, origin) = send_attachment_named(
            &state,
            &vec![0; hub_app::AUTO_ATTACHMENT_FETCH_BYTES as usize + 1],
            "large.png",
        )
        .await;
        let metadata = received_fetch_metadata(&state, &space, &channel).await;
        for field in 0..3 {
            let mut stale = metadata.clone();
            match field {
                0 => stale.file_name = "old.png".into(),
                1 => stale.media_type = "image/jpeg".into(),
                _ => stale.plaintext_bytes -= 1,
            }
            assert!(matches!(
                state
                    .scoped_fetch_attachment(
                        space.clone(),
                        channel.clone(),
                        create.clone(),
                        origin.clone(),
                        ReceivedAttachmentFetchPurpose::Manual,
                        stale,
                    )
                    .await,
                Err(DesktopStateError::AttachmentFetchIntentChanged)
            ));
            assert!(!state.network.lock().await.is_running());
        }
        assert!(matches!(
            state
                .scoped_fetch_attachment(
                    space.clone(),
                    channel.clone(),
                    create.clone(),
                    origin.clone(),
                    ReceivedAttachmentFetchPurpose::Automatic,
                    metadata.clone(),
                )
                .await,
            Err(DesktopStateError::AttachmentAutomaticDownloadLimit)
        ));
        assert!(!state.network.lock().await.is_running());
        assert!(
            state
                .scoped_fetch_attachment(
                    space,
                    channel,
                    create,
                    origin,
                    ReceivedAttachmentFetchPurpose::Manual,
                    metadata
                )
                .await
                .unwrap()
                .fetched
        );
        assert!(
            !state.network.lock().await.is_running(),
            "already-local manual files need no network"
        );
    }

    #[tokio::test]
    async fn queued_scoped_fetch_rechecks_deleted_descriptor_before_network_startup() {
        let (_directory, state) = ready_state().await;
        let (space, channel, create, origin) = send_attachment_named(
            &state,
            include_bytes!("../../icons/icon.png"),
            "picture.png",
        )
        .await;
        let metadata = received_fetch_metadata(&state, &space, &channel).await;
        release_scoped_fixture_custody(&state, &space, &channel, &origin);
        let gate = DesktopAsyncContentTestGate::default();
        state
            .content_test_gates
            .lock()
            .await
            .before_scoped_attachment_network = Some(gate.clone());
        let network = state.network.lock().await;
        let fetch = state.scoped_fetch_attachment(
            space.clone(),
            channel.clone(),
            create.clone(),
            origin,
            ReceivedAttachmentFetchPurpose::Automatic,
            metadata,
        );
        tokio::pin!(fetch);
        tokio::select! {
            result = &mut fetch => panic!("valid fetch finished before its network gate: {}", result.is_ok()),
            _ = gate.wait_until_entered() => {}
        }
        state
            .content_test_gates
            .lock()
            .await
            .before_scoped_attachment_network = None;
        gate.release();
        assert!(
            timeout(Duration::from_millis(30), &mut fetch)
                .await
                .is_err(),
            "the valid download must wait for the network lane"
        );
        timeout(
            SHORT_WAIT,
            state.scoped_delete_message(space, channel, create),
        )
        .await
        .unwrap()
        .unwrap();
        drop(network);
        assert!(matches!(
            timeout(SHORT_WAIT, fetch).await.unwrap(),
            Err(DesktopStateError::Scoped(ScopedErrorKind::Rejected))
        ));
        assert!(!state.network.lock().await.is_running());
    }

    #[tokio::test]
    async fn received_fetch_rejects_account_and_network_generation_changes_during_vault_wait() {
        use crate::state::{NetworkOperationTestGate, NetworkOperationTestGates};
        for change_account in [false, true] {
            let (_directory, state) = ready_state().await;
            let (_other_directory, other) = ready_state().await;
            let (space, channel, create, origin) = send_attachment_note(&state, b"small").await;
            let metadata = received_fetch_metadata(&state, &space, &channel).await;
            let gate = NetworkOperationTestGate::default();
            *state.device_unlock_gates.lock().await = NetworkOperationTestGates {
                before_network: Some(gate.clone()),
                before_commit: None,
            };
            let fetch = state.scoped_fetch_attachment(
                space,
                channel,
                create,
                origin,
                ReceivedAttachmentFetchPurpose::Manual,
                metadata,
            );
            tokio::pin!(fetch);
            tokio::select! {
                result = &mut fetch => panic!("fetch finished before the vault gate: {}", result.is_ok()),
                _ = gate.wait_until_entered() => {}
            }
            {
                let _operation = state.operations.write().await;
                if change_account {
                    *state.account.lock().unwrap() = other.ready_account().unwrap();
                } else {
                    state.begin_network_generation();
                }
            }
            *state.device_unlock_gates.lock().await = NetworkOperationTestGates::default();
            gate.release();
            assert!(matches!(
                timeout(SHORT_WAIT, fetch).await.unwrap(),
                Err(DesktopStateError::StateUnavailable)
            ));
            assert!(!state.network.lock().await.is_running());
        }
    }

    #[tokio::test]
    async fn stored_thumbnail_is_bounded_and_rechecks_message_tombstone_and_reference() {
        use super::super::attachment_thumbnails::StoredAttachmentThumbnailTarget;

        let (_directory, state) = ready_state().await;
        let (space_id, channel_id, create_operation_id, origin_operation_id) =
            send_attachment_note(&state, include_bytes!("../../icons/icon.png")).await;
        let target = StoredAttachmentThumbnailTarget::SpaceChannel {
            space_id: space_id.clone(),
            channel_id: channel_id.clone(),
            create_operation_id: create_operation_id.clone(),
            origin_operation_id: origin_operation_id.clone(),
        };
        let thumbnail = state
            .attachment_stored_thumbnail(target.clone())
            .await
            .unwrap()
            .unwrap();
        assert!(thumbnail.png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(thumbnail.width <= 256 && thumbnail.height <= 256);
        assert!(thumbnail.png_bytes.len() <= 320 * 1024);
        let foreign = StoredAttachmentThumbnailTarget::SpaceChannel {
            space_id: space_id.clone(),
            channel_id: channel_id.clone(),
            create_operation_id: create_operation_id.clone(),
            origin_operation_id: "ff".repeat(32),
        };
        assert!(matches!(
            state.attachment_stored_thumbnail(foreign).await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::NotFound))
        ));
        state
            .scoped_delete_message(space_id, channel_id, create_operation_id)
            .await
            .unwrap();
        assert!(matches!(
            state.attachment_stored_thumbnail(target).await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::Rejected))
        ));
    }

    #[tokio::test]
    async fn stored_thumbnail_plaintext_over_the_small_cap_returns_no_original_bytes() {
        use super::super::attachment_thumbnails::StoredAttachmentThumbnailTarget;

        let (_directory, state) = ready_state().await;
        let (space_id, channel_id, create_operation_id, origin_operation_id) =
            send_attachment_note(
                &state,
                &vec![0; hub_app::ATTACHMENT_THUMBNAIL_INPUT_MAX_BYTES + 1],
            )
            .await;
        let target = StoredAttachmentThumbnailTarget::SpaceChannel {
            space_id,
            channel_id,
            create_operation_id,
            origin_operation_id,
        };
        assert!(
            state
                .attachment_stored_thumbnail(target)
                .await
                .unwrap()
                .is_none()
        );
    }

    /// Plan slice T4: a downloaded attachment previews to exactly its
    /// plaintext, read into memory -- the same bytes the export test above
    /// writes to a file -- and a second preview reads the same again.
    #[tokio::test]
    async fn preview_returns_exactly_the_downloaded_plaintext() {
        let (_directory, state) = ready_state().await;
        let original_bytes = b"safe text preview\n".repeat(500);
        let (space_id, channel_id, create_operation_id, origin_operation_id) =
            send_attachment_note(&state, &original_bytes).await;

        let previewed = state
            .scoped_preview_attachment(
                space_id.clone(),
                channel_id.clone(),
                create_operation_id.clone(),
                origin_operation_id.clone(),
            )
            .await
            .unwrap();
        assert_eq!(previewed, original_bytes);

        let again = state
            .scoped_preview_attachment(
                space_id,
                channel_id,
                create_operation_id,
                origin_operation_id,
            )
            .await
            .unwrap();
        assert_eq!(again, original_bytes);
    }

    #[tokio::test]
    async fn content_safety_and_full_preview_refuse_disguised_binary_and_deleted_messages() {
        use super::super::attachment_thumbnails::StoredAttachmentThumbnailTarget;
        let (_directory, state) = ready_state().await;
        let (space_id, channel_id, create_operation_id, origin_operation_id) =
            send_attachment_named(&state, b"MZ\0\0 disguised executable", "photo.png").await;
        let target = StoredAttachmentThumbnailTarget::SpaceChannel {
            space_id: space_id.clone(),
            channel_id: channel_id.clone(),
            create_operation_id: create_operation_id.clone(),
            origin_operation_id: origin_operation_id.clone(),
        };
        let report = serde_json::to_value(
            state
                .attachment_content_safety(target.clone())
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(report["detectedType"], "executable");
        assert_eq!(report["dangerous"], true);
        assert_eq!(report["mismatch"], true);
        assert_eq!(report["previewAllowed"], false);
        assert!(matches!(
            state
                .scoped_preview_attachment(
                    space_id.clone(),
                    channel_id.clone(),
                    create_operation_id.clone(),
                    origin_operation_id
                )
                .await,
            Err(DesktopStateError::Scoped(
                ScopedErrorKind::AttachmentPreviewUnsupported
            ))
        ));
        state
            .scoped_delete_message(space_id, channel_id, create_operation_id)
            .await
            .unwrap();
        assert!(matches!(
            state.attachment_content_safety(target).await,
            Err(DesktopStateError::Scoped(ScopedErrorKind::Rejected))
        ));
    }

    #[tokio::test]
    async fn content_safety_authenticates_large_files_with_a_small_prefix_and_allows_bounded_png() {
        use super::super::attachment_thumbnails::StoredAttachmentThumbnailTarget;
        let (_directory, state) = ready_state().await;
        let bytes = b"safe text\n".repeat(10000);
        let (space_id, channel_id, create_operation_id, origin_operation_id) =
            send_attachment_note(&state, &bytes).await;
        let target = StoredAttachmentThumbnailTarget::SpaceChannel {
            space_id,
            channel_id,
            create_operation_id,
            origin_operation_id,
        };
        let report =
            serde_json::to_value(state.attachment_content_safety(target).await.unwrap()).unwrap();
        assert_eq!(report["detectedType"], "text");
        assert_eq!(report["previewAllowed"], true);
        let png = include_bytes!("../../icons/icon.png");
        let (space_id, channel_id, create_operation_id, origin_operation_id) =
            send_attachment_named(&state, png, "photo.png").await;
        let preview = || {
            state.scoped_preview_attachment(
                space_id.clone(),
                channel_id.clone(),
                create_operation_id.clone(),
                origin_operation_id.clone(),
            )
        };
        // The viewer gets a clean re-encoding of the same picture, never the original bytes.
        let clean = preview().await.unwrap();
        assert_ne!(clean.as_slice(), png.as_slice());
        assert!(clean.starts_with(&[0x89, b'P', b'N', b'G']));
        assert_eq!(
            preview().await.unwrap(),
            clean,
            "served again from the cache"
        );
        state
            .scoped_delete_message(
                space_id.clone(),
                channel_id.clone(),
                create_operation_id.clone(),
            )
            .await
            .unwrap();
        assert!(
            preview().await.is_err(),
            "a cached copy still rechecks the message's authority"
        );
    }

    /// Plan slice T4: a preview is refused while the attachment is not
    /// downloaded, under its own code, where an export of the same attachment
    /// stays the generic refusal. An attachment that is merely unresolved, a
    /// message that shows no content and an origin the message does not claim
    /// are refused as the export refuses them.
    #[test]
    fn preview_is_refused_while_the_attachment_is_not_downloaded() {
        let origin = RoomOperationId::from_bytes([7; 32]);
        let content = |state| ScopedMessageContent::Available {
            text: None,
            attachments: vec![ScopedMessageAttachmentReference {
                origin_operation_id: origin,
                content_id: ContentId::from_bytes([1; 32]),
                ciphertext_blob_hash: CiphertextBlobHash::from_bytes([2; 32]),
                ciphertext_bytes: 64,
                plaintext_bytes: 32,
                file_name: "photo.png".to_owned(),
                media_type: "image/png".to_owned(),
                origin_account_id: None,
                state,
            }],
            gif: None,
            gif_invalid: false,
            sticker: None,
        };

        let preview = |state| require_scoped_previewable_attachment(content(state), origin);
        let save = |state| scoped_available_attachment_reference(content(state), origin);

        assert!(matches!(
            preview(ScopedAttachmentState::NotDownloaded),
            Err(DesktopStateError::Scoped(
                ScopedErrorKind::AttachmentNotDownloaded
            ))
        ));
        assert!(preview(ScopedAttachmentState::Available).is_ok());
        assert!(matches!(
            save(ScopedAttachmentState::NotDownloaded),
            Err(DesktopStateError::Scoped(ScopedErrorKind::Rejected))
        ));
        for state in [
            ScopedAttachmentState::Pending,
            ScopedAttachmentState::Invalid,
        ] {
            assert!(matches!(
                preview(state),
                Err(DesktopStateError::Scoped(ScopedErrorKind::Rejected))
            ));
        }

        let deleted = require_scoped_previewable_attachment(ScopedMessageContent::Deleted, origin);
        assert!(matches!(
            deleted,
            Err(DesktopStateError::Scoped(ScopedErrorKind::Rejected))
        ));
        let unclaimed = require_scoped_previewable_attachment(
            content(ScopedAttachmentState::Available),
            RoomOperationId::from_bytes([8; 32]),
        );
        assert!(matches!(
            unclaimed,
            Err(DesktopStateError::Scoped(ScopedErrorKind::NotFound))
        ));
    }

    /// Plan slice T4: the preview cap is 100 MiB, and each preview refusal --
    /// an attachment over the cap, one not downloaded -- reaches the webview
    /// under its own stable code.
    #[test]
    fn preview_refusals_reach_the_webview_under_their_own_codes() {
        assert_eq!(SCOPED_ATTACHMENT_PREVIEW_MAX_BYTES, 100 * 1024 * 1024);

        let wire =
            |error: DesktopStateError| serde_json::to_value(CommandError::from(error)).unwrap();
        let too_large = map_scoped_room_error(ScopedRoomError::AttachmentPreviewTooLarge {
            origin_operation_id: RoomOperationId::from_bytes([7; 32]),
            max_bytes: SCOPED_ATTACHMENT_PREVIEW_MAX_BYTES,
        });
        assert_eq!(
            wire(too_large),
            serde_json::json!({ "code": "scoped_attachment_preview_too_large" })
        );
        assert_eq!(
            wire(DesktopStateError::Scoped(
                ScopedErrorKind::AttachmentNotDownloaded
            )),
            serde_json::json!({ "code": "scoped_attachment_not_downloaded" })
        );
    }

    #[test]
    fn export_file_names_cannot_leave_the_folder_or_hide_what_they_are() {
        assert_eq!(sanitize_export_file_name("report.pdf"), "report.pdf");
        assert_eq!(
            sanitize_export_file_name("../../evil.exe"),
            ".._.._evil.exe"
        );
        assert_eq!(
            sanitize_export_file_name("..\\..\\evil.exe"),
            ".._.._evil.exe"
        );
        assert_eq!(sanitize_export_file_name("C:\\x.txt"), "C__x.txt");
        assert_eq!(sanitize_export_file_name("a:stream.txt"), "a_stream.txt");
        assert_eq!(
            sanitize_export_file_name("what?*<>|\".txt"),
            "what______.txt"
        );
        assert_eq!(
            sanitize_export_file_name("invoice\u{202E}fdp.exe"),
            "invoicefdp.exe",
            "a right-to-left override must not disguise the extension"
        );
        assert_eq!(sanitize_export_file_name("con"), "_con");
        assert_eq!(sanitize_export_file_name("CON.txt"), "_CON.txt");
        assert_eq!(sanitize_export_file_name("nul .txt"), "_nul .txt");
        assert_eq!(sanitize_export_file_name("com¹.log"), "_com¹.log");
        assert_eq!(
            sanitize_export_file_name("con."),
            "_con",
            "Windows drops the trailing dot, so the device check sees it without one"
        );
        assert_eq!(sanitize_export_file_name("notes.txt. . "), "notes.txt");
        assert_eq!(sanitize_export_file_name("."), "attachment");
        assert_eq!(sanitize_export_file_name(".."), "attachment");
        assert_eq!(sanitize_export_file_name("   "), "attachment");
        assert_eq!(sanitize_export_file_name(".bashrc"), ".bashrc");
        assert_eq!(sanitize_export_file_name("console.txt"), "console.txt");

        let long = format!("{}.txt", "é".repeat(200));
        let sanitized = sanitize_export_file_name(&long);
        assert!(sanitized.len() <= SCOPED_ATTACHMENT_EXPORT_FILE_NAME_MAX_BYTES);
        assert!(
            sanitized.ends_with(".txt"),
            "the extension survives truncation"
        );
    }

    #[test]
    fn media_type_follows_well_known_extensions_only() {
        assert_eq!(
            scoped_attachment_media_type("photo.JPG").as_str(),
            "image/jpeg"
        );
        assert_eq!(
            scoped_attachment_media_type("clip.webm").as_str(),
            "video/webm"
        );
        assert_eq!(
            scoped_attachment_media_type("page.svg").as_str(),
            SCOPED_ATTACHMENT_FALLBACK_MEDIA_TYPE
        );
        assert_eq!(
            scoped_attachment_media_type("README").as_str(),
            SCOPED_ATTACHMENT_FALLBACK_MEDIA_TYPE
        );
    }

    /// A token no selection holds is `space_attachment_selection_invalid`,
    /// the picker's own code, so the composer drops it and asks for the
    /// files again rather than resending it.
    #[tokio::test]
    async fn bad_selection_token_is_an_invalid_selection() {
        let (_directory, state) = ready_state().await;
        let created = state
            .scoped_create_space("Bad Selection Space".to_owned())
            .await
            .unwrap();
        let created = serde_json::to_value(created).unwrap();
        let space_id = created["spaceId"].as_str().unwrap().to_owned();
        let created_channel = state
            .scoped_create_channel(
                space_id.clone(),
                "general".to_owned(),
                crate::state::ScopedChannelAccessChoice::Open,
                None,
            )
            .await
            .unwrap();
        let created_channel = serde_json::to_value(created_channel).unwrap();
        let channel_id = created_channel["channelId"].as_str().unwrap().to_owned();

        let bogus = ScopedAttachmentSelectionRef {
            selection_token: "not-a-real-token".to_owned(),
            generation: 0,
            allow_unstripped: false,
        };
        assert!(matches!(
            state
                .scoped_send_attachments(
                    space_id,
                    channel_id,
                    None,
                    None,
                    None,
                    Vec::new(),
                    None,
                    bogus
                )
                .await,
            Err(DesktopStateError::SpaceAttachmentSelectionInvalid)
        ));
    }

    /// ADR 0055 plan slice S23d: an attachment send stages its attachments
    /// -- encryption, import and pin, the part a large file makes slow --
    /// without holding `operations`. Parks the send at its stage gate and
    /// completes a whole text send in the same channel meanwhile, which
    /// takes `operations` and authors in the same writer lane; the parked
    /// send then still commits, after that message and never predating it.
    #[tokio::test]
    async fn attachment_stage_runs_without_holding_operations() {
        timeout(Duration::from_secs(60), async {
            let (_directory, state) = ready_state().await;
            let state = Arc::new(state);
            let created = state
                .scoped_create_space("Staging Space".to_owned())
                .await
                .unwrap();
            let created = serde_json::to_value(created).unwrap();
            let space_id = created["spaceId"].as_str().unwrap().to_owned();
            let created_channel = state
                .scoped_create_channel(
                    space_id.clone(),
                    "general".to_owned(),
                    crate::state::ScopedChannelAccessChoice::Open,
                    None,
                )
                .await
                .unwrap();
            let created_channel = serde_json::to_value(created_channel).unwrap();
            let channel_id = created_channel["channelId"].as_str().unwrap().to_owned();

            let source_directory = tempfile::tempdir().unwrap();
            let source_path = source_directory.path().join("staged.bin");
            std::fs::write(&source_path, b"bytes staged while other commands run").unwrap();
            let attachment_selection =
                register_selection(&state, &space_id, &channel_id, source_path);

            let gate = DesktopAsyncContentTestGate::default();
            state
                .content_test_gates
                .lock()
                .await
                .before_scoped_attachment_stage = Some(gate.clone());
            let send_state = Arc::clone(&state);
            let send_space_id = space_id.clone();
            let send_channel_id = channel_id.clone();
            let send = tokio::spawn(async move {
                send_state
                    .scoped_send_attachments(
                        send_space_id,
                        send_channel_id,
                        Some("staged caption".to_owned()),
                        None,
                        None,
                        Vec::new(),
                        None,
                        attachment_selection,
                    )
                    .await
            });
            timeout(SHORT_WAIT, gate.wait_until_entered())
                .await
                .expect("the attachment send must reach its stage gate");

            let text = timeout(
                COMMAND_WAIT,
                state.scoped_send_message(
                    space_id.clone(),
                    channel_id.clone(),
                    "sent during the stage".to_owned(),
                ),
            )
            .await
            .expect("a text send must not wait behind a parked attachment stage")
            .unwrap();
            assert!(!send.is_finished());

            gate.release();
            let sent = timeout(COMMAND_WAIT, send)
                .await
                .expect("the attachment send must finish after gate release")
                .unwrap()
                .unwrap();
            state
                .content_test_gates
                .lock()
                .await
                .before_scoped_attachment_stage = None;

            let text = serde_json::to_value(text).unwrap();
            let sent = serde_json::to_value(sent).unwrap();
            let page = state
                .scoped_channel_messages(space_id, channel_id, None, 16)
                .await
                .unwrap();
            let page = serde_json::to_value(page).unwrap();
            let messages = page["messages"].as_array().unwrap();
            assert_eq!(messages.len(), 2, "{page}");
            let text_operation_id = text["operationId"].as_str().unwrap();
            let sent_operation_id = sent["operationId"].as_str().unwrap();
            let text_message = messages
                .iter()
                .find(|message| message["createOperationId"] == text_operation_id)
                .expect("the text message is in the channel");
            let attachment_message = messages
                .iter()
                .find(|message| message["createOperationId"] == sent_operation_id)
                .expect("the attachment message is in the channel");
            assert_eq!(attachment_message["content"]["text"], "staged caption");
            assert_eq!(
                attachment_message["content"]["attachments"][0]["state"],
                "available"
            );
            assert!(
                attachment_message["createdAtMs"].as_u64().unwrap()
                    >= text_message["createdAtMs"].as_u64().unwrap(),
                "a commit after the stage must not predate a message sent during it"
            );
        })
        .await
        .expect("attachment stage lock test must not hang");
    }

    /// A scoped attachment fetch ends when shutdown begins. Parks a fetch at
    /// its gate, mid-transfer, and shuts down meanwhile: the transfer does
    /// not hold the `network` lock (R-DESK-2), so shutdown proceeds, and the
    /// parked fetch must end with it rather than run on a stopped network.
    #[tokio::test]
    async fn scoped_attachment_fetch_ends_when_shutdown_begins() {
        timeout(Duration::from_secs(60), async {
            let (_directory, state) = ready_networked_state().await;
            let (space, channel, create, origin) =
                send_attachment_note(&state, b"fetch shutdown").await;
            let metadata = received_fetch_metadata(&state, &space, &channel).await;
            release_scoped_fixture_custody(&state, &space, &channel, &origin);
            let state = Arc::new(state);
            let gate = DesktopAsyncContentTestGate::default();
            state
                .content_test_gates
                .lock()
                .await
                .during_scoped_attachment_fetch = Some(gate.clone());
            let fetch_state = Arc::clone(&state);
            let fetch = tokio::spawn(async move {
                fetch_state
                    .scoped_fetch_attachment(
                        space,
                        channel,
                        create,
                        origin,
                        ReceivedAttachmentFetchPurpose::Manual,
                        metadata,
                    )
                    .await
            });
            timeout(SHORT_WAIT, gate.wait_until_entered())
                .await
                .expect("the attachment fetch must reach its gate");
            assert!(!fetch.is_finished());

            timeout(COMMAND_WAIT, state.shutdown_network())
                .await
                .expect("shutdown must not wait for a parked attachment fetch");
            assert!(matches!(
                timeout(SHORT_WAIT, fetch)
                    .await
                    .expect("the attachment fetch must end with shutdown")
                    .unwrap(),
                Err(DesktopStateError::Scoped(
                    ScopedErrorKind::NetworkUnavailable
                ))
            ));
        })
        .await
        .expect("attachment fetch shutdown test must not hang");
    }

    /// A cancel ends a running scoped attachment fetch, which fails with the
    /// DM download's own `attachment_fetch_cancelled`; with nothing running,
    /// a cancel answers `false`.
    #[tokio::test]
    async fn a_cancel_ends_a_running_scoped_attachment_fetch() {
        timeout(Duration::from_secs(60), async {
            let (_directory, state) = ready_networked_state().await;
            let (space, channel, create, origin) =
                send_attachment_note(&state, b"fetch cancel").await;
            let metadata = received_fetch_metadata(&state, &space, &channel).await;
            release_scoped_fixture_custody(&state, &space, &channel, &origin);
            let state = Arc::new(state);
            let gate = DesktopAsyncContentTestGate::default();
            state
                .content_test_gates
                .lock()
                .await
                .during_scoped_attachment_fetch = Some(gate.clone());
            let fetch_state = Arc::clone(&state);
            let (fetch_space, fetch_channel, fetch_origin) =
                (space.clone(), channel.clone(), origin.clone());
            let fetch = tokio::spawn(async move {
                fetch_state
                    .scoped_fetch_attachment(
                        fetch_space,
                        fetch_channel,
                        create,
                        fetch_origin,
                        ReceivedAttachmentFetchPurpose::Manual,
                        metadata,
                    )
                    .await
            });
            timeout(SHORT_WAIT, gate.wait_until_entered())
                .await
                .expect("the attachment fetch must reach its gate");

            let cancel = state
                .scoped_cancel_attachment_fetch(space.clone(), channel.clone(), origin.clone())
                .await
                .unwrap();
            assert!(cancel.cancelled);
            let ended = timeout(SHORT_WAIT, fetch)
                .await
                .expect("the attachment fetch must end with its cancel")
                .unwrap();
            assert!(matches!(
                ended,
                Err(DesktopStateError::Scoped(
                    ScopedErrorKind::AttachmentFetchCancelled
                ))
            ));
            assert_eq!(
                ScopedErrorKind::AttachmentFetchCancelled.code(),
                "attachment_fetch_cancelled"
            );
            let again = state
                .scoped_cancel_attachment_fetch(space, channel, origin)
                .await
                .unwrap();
            assert!(!again.cancelled, "nothing runs or waits any more");
        })
        .await
        .expect("attachment fetch cancel test must not hang");
    }

    /// R-DESK-2: a download in progress leaves the `network` lock free, so
    /// every other network command runs beside it instead of queueing behind
    /// the transfer.
    #[tokio::test]
    async fn a_download_in_progress_leaves_the_network_lane_free() {
        timeout(Duration::from_secs(60), async {
            let (_directory, state) = ready_networked_state().await;
            let (space, channel, create, origin) =
                send_attachment_note(&state, b"download beside the lane").await;
            let metadata = received_fetch_metadata(&state, &space, &channel).await;
            release_scoped_fixture_custody(&state, &space, &channel, &origin);
            let state = Arc::new(state);
            let gate = DesktopAsyncContentTestGate::default();
            state
                .content_test_gates
                .lock()
                .await
                .during_scoped_attachment_fetch = Some(gate.clone());
            let fetch_state = Arc::clone(&state);
            let fetch = tokio::spawn(async move {
                fetch_state
                    .scoped_fetch_attachment(
                        space,
                        channel,
                        create,
                        origin,
                        ReceivedAttachmentFetchPurpose::Manual,
                        metadata,
                    )
                    .await
            });
            timeout(SHORT_WAIT, gate.wait_until_entered())
                .await
                .expect("the attachment fetch must reach its transfer");

            let network = timeout(SHORT_WAIT, state.network.lock())
                .await
                .expect("a download in progress must not hold the network lock");
            assert!(network.is_running());
            drop(network);
            timeout(SHORT_WAIT, state.network_diagnostic_snapshot())
                .await
                .expect("a network command must not wait for a download");
            assert!(!fetch.is_finished());

            timeout(COMMAND_WAIT, state.shutdown_network())
                .await
                .expect("shutdown must not wait for the download");
            assert!(timeout(SHORT_WAIT, fetch).await.unwrap().unwrap().is_err());
        })
        .await
        .expect("network lane test must not hang");
    }

    /// R-DESK-2: at most four downloads run at once; the next waits for a
    /// slot before it takes the network, and starts once one frees.
    #[tokio::test]
    async fn downloads_beyond_the_concurrency_bound_wait_for_a_slot() {
        timeout(Duration::from_secs(60), async {
            let (_directory, state) = ready_networked_state().await;
            let (space, channel, create, origin) =
                send_attachment_note(&state, b"download past the bound").await;
            let metadata = received_fetch_metadata(&state, &space, &channel).await;
            release_scoped_fixture_custody(&state, &space, &channel, &origin);
            let state = Arc::new(state);
            let gate = DesktopAsyncContentTestGate::default();
            state
                .content_test_gates
                .lock()
                .await
                .during_scoped_attachment_fetch = Some(gate.clone());
            let busy = state
                .attachment_fetch_slots
                .acquire_many(4)
                .await
                .expect("the slots are open");
            let fetch_state = Arc::clone(&state);
            let fetch = tokio::spawn(async move {
                fetch_state
                    .scoped_fetch_attachment(
                        space,
                        channel,
                        create,
                        origin,
                        ReceivedAttachmentFetchPurpose::Manual,
                        metadata,
                    )
                    .await
            });
            assert!(
                timeout(Duration::from_millis(100), gate.wait_until_entered())
                    .await
                    .is_err(),
                "a fifth download must wait for a slot"
            );
            assert!(!fetch.is_finished());
            drop(busy);
            timeout(SHORT_WAIT, gate.wait_until_entered())
                .await
                .expect("a freed slot must let the download start");

            timeout(COMMAND_WAIT, state.shutdown_network())
                .await
                .expect("shutdown must not wait for the download");
            assert!(timeout(SHORT_WAIT, fetch).await.unwrap().unwrap().is_err());
        })
        .await
        .expect("download bound test must not hang");
    }
}
