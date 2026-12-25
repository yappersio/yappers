//! The attachment fetcher an account network hands out (R-DESK-2): a cheap
//! clone of what one download needs -- the app, the running endpoint, the
//! account's content blob store, its scoped session client, the per-content-id
//! fetch guards and its signing device -- so a caller reads it out of the
//! running network and then downloads without holding that network. Take it
//! from [`crate::AccountNetworkSupervisor::attachment_fetcher`].
//!
//! Every download runs on these handles alone. One that outlives its runtime
//! fails as a network failure (a closed endpoint, a session client whose loop
//! is gone): the caller drops it at shutdown and checks, after it ends,
//! whether the network it started on is still the current one.
//!
//! Every fetch a person asks for counts as a foreground fetch while it runs
//! ([`crate::scoped_attachment_fetch::ForegroundFetches`]), and so does the
//! retry of a file a person asked for that waits for a holder; the Space
//! mirror's own fetches ([`MirrorFileSource`]) and the retries of automatic
//! downloads ([`RetrySource`], [`AccountAttachmentFetcher::wait_for_holder`],
//! [`AccountAttachmentFetcher::wait_for_direct_message_holder`])
//! wait them out. A fetch that gets a file ends any wait of it.

use std::sync::Arc;

use hub_audio::{SoundClip, SoundClipError, decode_sound_clip};
use hub_core::ids::{
    AccountId, CiphertextBlobHash, ContentId, DeliveryId, RoomChannelId, RoomId, RoomOperationId,
};
use hub_crypto::DeviceKeyBundle;
use hub_net::{FilesystemBlobStore, IrohEndpoint};

use crate::dm_attachment_retries::{self, DmAutomaticDownload};
use crate::dm_attachments::{
    DirectMessageAttachmentFetchError, DirectMessageAttachmentFetchOutcome,
    fetch_direct_message_attachment,
};
use crate::scoped_attachment_fetch::{
    ScopedAttachmentFetchError, ScopedAttachmentFetchGuards, ScopedAttachmentFetchOutcome,
    ScopedSpaceAvatarFetchError, ScopedSpaceAvatarFetchOutcome, current_reference,
    discard_partial_ciphertext, fetch_scoped_attachment_ciphertext, fetch_scoped_cover_ciphertext,
    fetch_scoped_member_photo_ciphertext, fetch_scoped_space_avatar_ciphertext,
    fetch_space_sound_clip,
};
use crate::scoped_room::{
    DmRetryFile, MirrorFetchFailure, MirrorFetchFuture, MirrorFetched, MirrorFileRequest,
    MirrorFileSource, RetryFetchFuture, RetryFile, RetryOutcome, RetryRequest, RetrySource,
    ScopedRoomSessionClient, SpaceRetryFile, WaitProgress, begin_waiting, fetched_elsewhere,
    interrupted, read_again, waits_for_holder,
};
use crate::{
    AttachmentFetchIntent, AttachmentFetchMetadata, AttachmentFetchPurpose, HubApp,
    ScopedRoomError, content_blocking::BlockingContentTask,
};

/// See the module doc.
#[derive(Clone)]
pub struct AccountAttachmentFetcher {
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    /// `None` while the account's content runtime is not active: every fetch
    /// then answers `ContentUnavailable`.
    blobs: Option<FilesystemBlobStore>,
    sessions: ScopedRoomSessionClient,
    guards: Arc<ScopedAttachmentFetchGuards>,
    device: Arc<DeviceKeyBundle>,
    account_id: AccountId,
}

impl AccountAttachmentFetcher {
    pub(crate) fn new(
        app: Arc<HubApp>,
        endpoint: IrohEndpoint,
        blobs: Option<FilesystemBlobStore>,
        sessions: ScopedRoomSessionClient,
        guards: Arc<ScopedAttachmentFetchGuards>,
        device: Arc<DeviceKeyBundle>,
        account_id: AccountId,
    ) -> Self {
        Self {
            app,
            endpoint,
            blobs,
            sessions,
            guards,
            device,
            account_id,
        }
    }

    /// ADR 0055 plan slice S23c2b, decision 21: downloads one scoped
    /// `ATTACHMENT` this device has not fetched yet -- `origin_operation_id`,
    /// referenced from `create_operation_id`'s own decrypted payload in
    /// `channel_id` -- turning its projection from
    /// [`crate::ScopedAttachmentState::NotDownloaded`] to
    /// [`crate::ScopedAttachmentState::Available`] on success. See
    /// [`crate::scoped_attachment_fetch`]'s module doc: the message's own
    /// decrypted reference is the sole local authority for what is fetched
    /// and how the bytes are verified, and every connected peer in `room_id`
    /// is tried in turn before this reports failure.
    pub async fn fetch_scoped_attachment(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        create_operation_id: RoomOperationId,
        origin_operation_id: RoomOperationId,
        intent: &AttachmentFetchIntent,
    ) -> Result<ScopedAttachmentFetchOutcome, ScopedAttachmentFetchError> {
        let _foreground = self.guards.foreground.begin();
        if intent.purpose == AttachmentFetchPurpose::Manual {
            self.app.note_manual_attachment_fetch();
        }
        let blobs = self
            .blobs
            .as_ref()
            .ok_or(ScopedAttachmentFetchError::ContentUnavailable)?;
        let result = fetch_scoped_attachment_ciphertext(
            Arc::clone(&self.app),
            &self.endpoint,
            blobs,
            &self.sessions,
            &self.guards,
            &self.device,
            room_id,
            channel_id,
            create_operation_id,
            origin_operation_id,
            intent,
        )
        .await;
        // Test 0.0.1 #212: the person's fetch got it (pressing Play on a waiting card does): a
        // wait of it ends now, not at its next retry.
        if matches!(
            result,
            Ok(_) | Err(ScopedAttachmentFetchError::AlreadyAvailable)
        ) {
            fetched_elsewhere(&self.app, origin_operation_id);
        }
        result
    }

    /// After the person cancelled a [`Self::fetch_scoped_attachment`] of this
    /// attachment, its future dropped: removes the partial ciphertext the
    /// transfer left (`crate::scoped_attachment_fetch::discard_partial_ciphertext`).
    /// Best effort: what stays waits for the ordinary content collection.
    pub async fn discard_cancelled_scoped_attachment(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        create_operation_id: RoomOperationId,
        origin_operation_id: RoomOperationId,
    ) {
        let Some(blobs) = self.blobs.as_ref() else {
            return;
        };
        let Ok(reference) = crate::run_store_work(|| {
            current_reference(
                &self.app,
                &self.device,
                room_id,
                channel_id,
                create_operation_id,
                origin_operation_id,
            )
        }) else {
            return;
        };
        discard_partial_ciphertext(&self.app, blobs, reference.ciphertext_blob_hash).await;
    }

    /// After `error` ended a [`Self::fetch_scoped_attachment`] of this attachment under
    /// `intent`, makes it wait for a holder when a holder coming online may cure `error` and
    /// the bound leaves it a place (see `crate::scoped_room`'s attachment retries):
    /// it is then fetched again, under the same intent, without anyone asking, from the bytes
    /// already here, and its projection reads [`crate::ScopedAttachmentState::Waiting`] with
    /// how far it got until it settles. Whether it waits now -- also when it waited already;
    /// otherwise `error` stands.
    pub async fn wait_for_holder(
        &self,
        room_id: RoomId,
        channel_id: RoomChannelId,
        create_operation_id: RoomOperationId,
        origin_operation_id: RoomOperationId,
        intent: &AttachmentFetchIntent,
        error: &ScopedAttachmentFetchError,
    ) -> bool {
        let Some(blobs) = self.blobs.as_ref() else {
            return false;
        };
        if !waits_for_holder(error) {
            return false;
        }
        let Ok(reference) = crate::run_store_work(|| {
            current_reference(
                &self.app,
                &self.device,
                room_id,
                channel_id,
                create_operation_id,
                origin_operation_id,
            )
        }) else {
            return false;
        };
        let progress =
            wait_progress(blobs, reference.ciphertext_blob_hash, interrupted(error)).await;
        let waits = begin_waiting(
            &self.app,
            RetryRequest {
                file: RetryFile::Space(SpaceRetryFile {
                    room_id,
                    channel_id,
                    create_operation_id,
                    origin_operation_id,
                    uploader_account_id: reference.origin_account_id,
                }),
                content_id: reference.content_id,
                ciphertext_blob_hash: reference.ciphertext_blob_hash,
                intent: intent.clone(),
            },
            progress,
        );
        tracing::info!(
            waits,
            ?error,
            interrupted = progress.interrupted,
            received = progress.received_bytes,
            bytes = reference.ciphertext_bytes,
            "scoped attachment fetch: a holder is wanted"
        );
        waits
    }

    /// ADR 0055 plan slice S24b, decision 22: downloads `room_id`'s
    /// current members-only Space avatar ciphertext, the avatar counterpart
    /// of [`Self::fetch_scoped_attachment`], turning its projection from
    /// unavailable to available on success. Needs no signing device: the
    /// avatar's ciphertext identity comes from already-admitted local state.
    pub async fn fetch_scoped_space_avatar(
        &self,
        room_id: RoomId,
    ) -> Result<ScopedSpaceAvatarFetchOutcome, ScopedSpaceAvatarFetchError> {
        let _foreground = self.guards.foreground.begin();
        let blobs = self
            .blobs
            .as_ref()
            .ok_or(ScopedSpaceAvatarFetchError::ContentUnavailable)?;
        fetch_scoped_space_avatar_ciphertext(
            Arc::clone(&self.app),
            &self.endpoint,
            blobs,
            &self.sessions,
            &self.guards,
            room_id,
        )
        .await
    }

    /// 2026-11-29 covers: downloads `slot`'s current cover ciphertext in
    /// `room_id` (the Space banner or a channel's cover), so
    /// [`crate::ScopedRoomUseCases::cover_image`] reads it. Needs no signing
    /// device: the image's identity comes from its record.
    pub async fn fetch_scoped_cover(
        &self,
        room_id: RoomId,
        slot: hub_crypto::CoverSlot,
    ) -> Result<(), ScopedSpaceAvatarFetchError> {
        let _foreground = self.guards.foreground.begin();
        let blobs = self
            .blobs
            .as_ref()
            .ok_or(ScopedSpaceAvatarFetchError::ContentUnavailable)?;
        fetch_scoped_cover_ciphertext(
            Arc::clone(&self.app),
            &self.endpoint,
            blobs,
            &self.sessions,
            &self.guards,
            room_id,
            slot,
        )
        .await
    }

    /// P-PRESENCE-SCALE section 3: downloads the photo the member
    /// `account_id` shows in `room_id`, so
    /// [`crate::ScopedRoomUseCases::member_photo`] reads it. Needs no
    /// signing device: the photo's hash comes from the member's card.
    pub async fn fetch_scoped_member_photo(
        &self,
        room_id: RoomId,
        account_id: AccountId,
    ) -> Result<(), ScopedSpaceAvatarFetchError> {
        let _foreground = self.guards.foreground.begin();
        let blobs = self
            .blobs
            .as_ref()
            .ok_or(ScopedSpaceAvatarFetchError::ContentUnavailable)?;
        fetch_scoped_member_photo_ciphertext(
            Arc::clone(&self.app),
            &self.endpoint,
            blobs,
            &self.sessions,
            &self.guards,
            room_id,
            account_id,
        )
        .await
    }

    /// Downloads the command list the member `account_id`'s card in `room_id` names
    /// (docs/design/bot-accounts.md), so [`crate::ScopedRoomUseCases::bot_commands`] reads it.
    /// Needs no signing device: the list's hash comes from the member's card.
    pub async fn fetch_scoped_bot_commands(
        &self,
        room_id: RoomId,
        account_id: AccountId,
    ) -> Result<(), ScopedSpaceAvatarFetchError> {
        let _foreground = self.guards.foreground.begin();
        let blobs = self
            .blobs
            .as_ref()
            .ok_or(ScopedSpaceAvatarFetchError::ContentUnavailable)?;
        crate::scoped_attachment_fetch::fetch_scoped_bot_commands_ciphertext(
            Arc::clone(&self.app),
            &self.endpoint,
            blobs,
            &self.sessions,
            &self.guards,
            room_id,
            account_id,
        )
        .await
    }

    /// Soundboard: downloads the clip of live sound `sound_id` of `room_id`
    /// (`crate::scoped_attachment_fetch`'s Space sound fetch), so
    /// [`crate::ScopedRoomUseCases::space_sound_clip`] reads it. Needs no
    /// signing device: the clip's hash comes from the sound's record.
    pub async fn fetch_space_sound(
        &self,
        room_id: RoomId,
        sound_id: RoomOperationId,
    ) -> Result<(), ScopedSpaceAvatarFetchError> {
        let _foreground = self.guards.foreground.begin();
        let blobs = self
            .blobs
            .as_ref()
            .ok_or(ScopedSpaceAvatarFetchError::ContentUnavailable)?;
        fetch_space_sound_clip(
            Arc::clone(&self.app),
            &self.endpoint,
            blobs,
            &self.sessions,
            &self.guards,
            room_id,
            sound_id,
        )
        .await
    }

    /// Soundboard (2026-11-18 design, 2.5): as a call in `room_id` opens,
    /// fetches the playable pack's clips this device lacks, a bounded few
    /// per call (`crate::scoped_room`'s sound prefetch plan), one after
    /// another, then decodes every playable clip held here that the call
    /// cannot play from yet. A clip no holder serves now is skipped and
    /// fetched when played. Returns how many clips it fetched.
    pub async fn prefetch_space_sounds(
        &self,
        room_id: RoomId,
    ) -> Result<usize, ScopedSpaceAvatarFetchError> {
        let blobs = self
            .blobs
            .as_ref()
            .ok_or(ScopedSpaceAvatarFetchError::ContentUnavailable)?;
        let plan =
            crate::run_store_work(|| self.app.scoped_rooms().space_sound_prefetch_plan(room_id))?;
        let mut fetched = 0;
        for reference in plan {
            match fetch_space_sound_clip(
                Arc::clone(&self.app),
                &self.endpoint,
                blobs,
                &self.sessions,
                &self.guards,
                room_id,
                reference.sound_id,
            )
            .await
            {
                Ok(()) => fetched += 1,
                Err(ScopedSpaceAvatarFetchError::AlreadyAvailable) => {}
                Err(error) => {
                    tracing::debug!(?error, "space sound prefetch: a clip did not come");
                }
            }
        }
        let clips = self.app.soundboard_clips();
        let rooms = self.app.scoped_rooms();
        let held = crate::run_store_work(|| rooms.space_sounds(room_id))?;
        for sound in held.into_iter().filter(|sound| sound.available) {
            let Some(reference) =
                crate::run_store_work(|| rooms.space_sound_reference(room_id, sound.sound_id))?
            else {
                continue;
            };
            if clips.decoded(reference.blob_hash.as_bytes()).is_none()
                && let Err(error) = self
                    .decode_space_sound(blobs, room_id, sound.sound_id)
                    .await
            {
                tracing::debug!(?error, "space sound prefetch: a clip did not decode");
            }
        }
        Ok(fetched)
    }

    /// Soundboard: makes live sound `sound_id` of `room_id` playable in a
    /// call here: its clip fetched when this device lacks it, then decoded
    /// into the app's clips.
    async fn load_space_sound(
        &self,
        room_id: RoomId,
        sound_id: RoomOperationId,
    ) -> Result<(), ScopedSpaceAvatarFetchError> {
        let blobs = self
            .blobs
            .as_ref()
            .ok_or(ScopedSpaceAvatarFetchError::ContentUnavailable)?;
        match fetch_space_sound_clip(
            Arc::clone(&self.app),
            &self.endpoint,
            blobs,
            &self.sessions,
            &self.guards,
            room_id,
            sound_id,
        )
        .await
        {
            Ok(()) | Err(ScopedSpaceAvatarFetchError::AlreadyAvailable) => {}
            Err(error) => return Err(error),
        }
        self.decode_space_sound(blobs, room_id, sound_id).await
    }

    /// Decodes the held clip of `sound_id` of `room_id`, off the executor,
    /// into the app's clips, keyed by its blob hash.
    async fn decode_space_sound(
        &self,
        blobs: &FilesystemBlobStore,
        room_id: RoomId,
        sound_id: RoomOperationId,
    ) -> Result<(), ScopedSpaceAvatarFetchError> {
        let bytes = self
            .app
            .scoped_rooms()
            .space_sound_clip(blobs, room_id, sound_id)
            .await?
            .ok_or(ScopedSpaceAvatarFetchError::NoSound { room_id, sound_id })?;
        let hash = *blake3::hash(&bytes).as_bytes();
        let task: BlockingContentTask<SoundClip, SoundClipError> =
            BlockingContentTask::spawn(move |_cancelled| decode_sound_clip(&bytes));
        let clip = task
            .wait()
            .await
            .map_err(ScopedRoomError::from)?
            .map_err(ScopedRoomError::from)?;
        self.app.soundboard_clips().insert(hash, Arc::new(clip));
        Ok(())
    }

    /// Soundboard: loads each Space clip a call asked for and could not
    /// play (`crate::audio_runtime`'s soundboard), one at a time, until
    /// stopped. Not a foreground fetch: nobody waits on it.
    async fn run_sound_clip_loader(self) {
        let clips = self.app.soundboard_clips();
        loop {
            let (room_id, sound_id) = clips.next_wanted().await;
            if let Err(error) = self.load_space_sound(room_id, sound_id).await {
                tracing::debug!(?error, "soundboard: a clip a call asked for did not load");
            }
        }
    }

    /// "My sounds": loads each personal clip a call asked for by hash, one at a time, until
    /// stopped. A clip already here (the library's, or one heard before) only decodes; any
    /// other is asked of the devices that may hold it -- its owner's, then connected members
    /// of the Space the play came from -- within [`PERSONAL_CLIP_FETCH_BOUND`]. The call hears
    /// how each ended ([`crate::audio_runtime::PersonalClipOutcome`]).
    async fn run_personal_clip_loader(self) {
        let clips = self.app.soundboard_clips();
        loop {
            let want = clips.next_personal_wanted().await;
            let outcome = match self.load_personal_sound(want).await {
                Some(clip) => {
                    clips.insert(want.hash, Arc::new(clip));
                    crate::audio_runtime::PersonalClipOutcome::Fetched { hash: want.hash }
                }
                None => crate::audio_runtime::PersonalClipOutcome::Unreachable { hash: want.hash },
            };
            clips.tell_personal(outcome);
        }
    }

    /// The decoded personal clip `want` names: from this device's folders, else fetched and
    /// kept among the heard clips. `None` when no holder answered or the bytes are no clip.
    async fn load_personal_sound(
        &self,
        want: crate::audio_runtime::PersonalClipWant,
    ) -> Option<SoundClip> {
        let files = self.app.personal_sound_files();
        let held = crate::run_store_work(|| files.clip(&want.hash));
        let bytes = match held {
            Some(bytes) => bytes,
            None => {
                let local = self
                    .app
                    .store()
                    .local_identity()
                    .ok()
                    .flatten()
                    .map(|identity| identity.iroh_endpoint_id())?;
                let peers = self
                    .app
                    .sticker_pack_peers(local, want.owner, None, want.room_id);
                let network = crate::NetworkStickerPackPeers::new(
                    crate::EndpointDialer(self.endpoint.clone()),
                    peers,
                );
                let max = usize::try_from(want.bytes)
                    .unwrap_or(usize::MAX)
                    .min(hub_core::limits::SOUND_CLIP_MAX_BYTES as usize);
                let bytes = tokio::time::timeout(
                    PERSONAL_CLIP_FETCH_BOUND,
                    network.personal_sound(want.hash, max),
                )
                .await
                .ok()
                .flatten()?;
                let keep = bytes.clone();
                let _ = crate::run_store_work(move || files.keep_heard(&keep));
                bytes
            }
        };
        let task: BlockingContentTask<SoundClip, SoundClipError> =
            BlockingContentTask::spawn(move |_cancelled| decode_sound_clip(&bytes));
        task.wait().await.ok()?.ok()
    }

    /// Test round 1, T29h: downloads one file of a DM this device holds no
    /// copy of -- `content_id` of the DM archived under `delivery_id` in the
    /// conversation with `peer_account_id`, received or sent by this account
    /// -- from the sending device, else another device of either account
    /// that holds it. See [`crate::dm_attachments`]'s module doc; the fetch
    /// shares [`Self::fetch_scoped_attachment`]'s per-content-id guard.
    pub async fn fetch_direct_message_attachment(
        &self,
        peer_account_id: AccountId,
        delivery_id: DeliveryId,
        content_id: ContentId,
        intent: &AttachmentFetchIntent,
    ) -> Result<DirectMessageAttachmentFetchOutcome, DirectMessageAttachmentFetchError> {
        let _foreground = self.guards.foreground.begin();
        let blobs = self
            .blobs
            .as_ref()
            .ok_or(DirectMessageAttachmentFetchError::ContentUnavailable)?;
        let result = fetch_direct_message_attachment(
            &self.app,
            &self.endpoint,
            blobs,
            &self.guards,
            &self.device,
            self.account_id,
            peer_account_id,
            delivery_id,
            content_id,
            intent,
        )
        .await;
        if matches!(
            result,
            Ok(_) | Err(DirectMessageAttachmentFetchError::AlreadyAvailable)
        ) {
            dm_attachment_retries::fetched_elsewhere(&self.app, content_id);
        }
        result
    }

    /// After `error` ended a [`Self::fetch_direct_message_attachment`] of this file under
    /// `intent`, makes it wait for a holder when `error` can pass, beside the Space files that
    /// wait and by the same rules (see [`crate::dm_attachment_retries`]'s module doc): it is
    /// fetched again without anyone asking, and its conversation shows that it waits. Whether it
    /// waits now, also when it did already; otherwise `error` stands.
    pub async fn wait_for_direct_message_holder(
        &self,
        peer_account_id: AccountId,
        delivery_id: DeliveryId,
        content_id: ContentId,
        intent: &AttachmentFetchIntent,
        error: &DirectMessageAttachmentFetchError,
    ) -> bool {
        let Some(blobs) = self.blobs.as_ref() else {
            return false;
        };
        if !dm_attachment_retries::waits_for_holder(error) {
            return false;
        }
        let Some(request) = dm_attachment_retries::retry_request(
            &self.app,
            &self.device,
            self.account_id,
            peer_account_id,
            delivery_id,
            content_id,
            intent,
        ) else {
            return false;
        };
        let progress = wait_progress(
            blobs,
            request.ciphertext_blob_hash,
            dm_attachment_retries::interrupted(error),
        )
        .await;
        let waits = begin_waiting(&self.app, request, progress);
        tracing::info!(
            waits,
            ?error,
            purpose = ?intent.purpose,
            interrupted = progress.interrupted,
            received = progress.received_bytes,
            "DM file: a holder is wanted"
        );
        waits
    }

    /// A Space mirror's fetch of `request` (`crate::scoped_room::MirrorFiles`): the ordinary
    /// scoped attachment fetch, with no person waiting on it, so not a foreground fetch. Its
    /// intent is the reference as this device resolves it now, which must still name the
    /// binding the mirror found.
    async fn fetch_for_mirror(
        &self,
        request: MirrorFileRequest,
    ) -> Result<MirrorFetched, MirrorFetchFailure> {
        let blobs = self.blobs.as_ref().ok_or(MirrorFetchFailure::Unavailable)?;
        let reference = crate::run_store_work(|| {
            current_reference(
                &self.app,
                &self.device,
                request.room_id,
                request.channel_id,
                request.create_operation_id,
                request.origin_operation_id,
            )
        })
        .map_err(mirror_failure)?;
        if reference.content_id != request.content_id
            || reference.ciphertext_blob_hash != request.ciphertext_blob_hash
            || reference.ciphertext_bytes != request.ciphertext_bytes
        {
            return Err(MirrorFetchFailure::Unavailable);
        }
        let intent = AttachmentFetchIntent::manual(AttachmentFetchMetadata::from(&reference));
        let fetched = mirror_fetched(
            fetch_scoped_attachment_ciphertext(
                Arc::clone(&self.app),
                &self.endpoint,
                blobs,
                &self.sessions,
                &self.guards,
                &self.device,
                request.room_id,
                request.channel_id,
                request.create_operation_id,
                request.origin_operation_id,
                &intent,
            )
            .await,
        );
        match &fetched {
            Ok(_) => fetched_elsewhere(&self.app, request.origin_operation_id),
            // Test 0.0.1 #211: why a mirror holds no copy shows in the log.
            Err(failure) => tracing::info!(
                ?failure,
                bytes = request.ciphertext_bytes,
                "mirror fetch: the file did not come"
            ),
        }
        fetched
    }

    /// A retry of a file waiting for a holder. A Space file's is the ordinary scoped attachment
    /// fetch under the intent its first fetch ran under, from the verified bytes already here. The
    /// retry runtime counts one a person asked for as a foreground fetch itself.
    async fn fetch_for_retry(&self, request: RetryRequest) -> RetryOutcome {
        let Some(blobs) = self.blobs.as_ref() else {
            return RetryOutcome::HoldersOffline(WaitProgress::default());
        };
        let file = match &request.file {
            RetryFile::Space(file) => file,
            RetryFile::DirectMessage(file) => {
                return self
                    .fetch_direct_message_for_retry(blobs, &request, file)
                    .await;
            }
        };
        match fetch_scoped_attachment_ciphertext(
            Arc::clone(&self.app),
            &self.endpoint,
            blobs,
            &self.sessions,
            &self.guards,
            &self.device,
            file.room_id,
            file.channel_id,
            file.create_operation_id,
            file.origin_operation_id,
            &request.intent,
        )
        .await
        {
            Ok(_) | Err(ScopedAttachmentFetchError::AlreadyAvailable) => RetryOutcome::Fetched,
            Err(error) if waits_for_holder(&error) => RetryOutcome::HoldersOffline(
                wait_progress(blobs, request.ciphertext_blob_hash, interrupted(&error)).await,
            ),
            Err(error) => {
                tracing::info!(
                    ?error,
                    "space file retry: the file is not fetchable any more"
                );
                RetryOutcome::Failed
            }
        }
    }

    /// A retry of a direct message's file waiting for a holder: the ordinary fetch under the
    /// intent its first fetch ran under, which checks the message, the sender, the size and the
    /// automatic budget afresh. An automatic one asks the host's rule first.
    async fn fetch_direct_message_for_retry(
        &self,
        blobs: &FilesystemBlobStore,
        request: &RetryRequest,
        file: &DmRetryFile,
    ) -> RetryOutcome {
        let hash = request.ciphertext_blob_hash;
        if request.intent.purpose == AttachmentFetchPurpose::Automatic {
            match dm_attachment_retries::automatic_retry(
                &self.app,
                &self.device,
                self.account_id,
                file,
            ) {
                DmAutomaticDownload::Allowed => {}
                DmAutomaticDownload::NotNow => {
                    return RetryOutcome::HoldersOffline(wait_progress(blobs, hash, false).await);
                }
                DmAutomaticDownload::Never => return RetryOutcome::Failed,
            }
        }
        match fetch_direct_message_attachment(
            &self.app,
            &self.endpoint,
            blobs,
            &self.guards,
            &self.device,
            self.account_id,
            file.peer_account_id,
            file.delivery_id,
            request.content_id,
            &request.intent,
        )
        .await
        {
            Ok(_) | Err(DirectMessageAttachmentFetchError::AlreadyAvailable) => {
                RetryOutcome::Fetched
            }
            // This device could not check or keep it just now: nothing says the file is gone.
            Err(DirectMessageAttachmentFetchError::ContentUnavailable) => {
                RetryOutcome::HoldersOffline(wait_progress(blobs, hash, false).await)
            }
            Err(error) if dm_attachment_retries::waits_for_holder(&error) => {
                let interrupted = dm_attachment_retries::interrupted(&error);
                RetryOutcome::HoldersOffline(wait_progress(blobs, hash, interrupted).await)
            }
            Err(error) => {
                tracing::info!(?error, "DM file retry: the file is not fetched any more");
                RetryOutcome::Failed
            }
        }
    }
}

/// How long one personal clip fetch may take in all, every peer asked included: past it the
/// call says the device that has the sound could not be reached.
const PERSONAL_CLIP_FETCH_BOUND: std::time::Duration = std::time::Duration::from_secs(20);

/// Runs an account fetcher's soundboard clip loaders (Space clips, personal clips) until
/// dropped.
pub(crate) struct SoundClipLoader(tokio::task::JoinHandle<()>, tokio::task::JoinHandle<()>);

impl SoundClipLoader {
    pub(crate) fn spawn(fetcher: AccountAttachmentFetcher) -> Self {
        let personal = fetcher.clone();
        Self(
            tokio::spawn(fetcher.run_sound_clip_loader()),
            tokio::spawn(personal.run_personal_clip_loader()),
        )
    }
}

impl Drop for SoundClipLoader {
    fn drop(&mut self) {
        self.0.abort();
        self.1.abort();
    }
}

/// Where a file whose fetch left it waiting for a holder stands: how many verified bytes of
/// `hash` are here, and whether a holder was reached (`interrupted`).
async fn wait_progress(
    blobs: &FilesystemBlobStore,
    hash: CiphertextBlobHash,
    interrupted: bool,
) -> WaitProgress {
    WaitProgress {
        interrupted,
        received_bytes: blobs.space_blob_local_bytes(hash).await.unwrap_or(0),
    }
}

impl RetrySource for AccountAttachmentFetcher {
    fn fetch(&self, request: RetryRequest) -> RetryFetchFuture<'_> {
        Box::pin(self.fetch_for_retry(request))
    }

    fn changed(&self, request: &RetryRequest) {
        read_again(&self.app, request);
    }
}

impl MirrorFileSource for AccountAttachmentFetcher {
    fn fetch(&self, request: MirrorFileRequest) -> MirrorFetchFuture<'_> {
        Box::pin(self.fetch_for_mirror(request))
    }
}

/// What a mirror makes of a scoped attachment fetch's end. Only bytes this fetch brought in are
/// [`MirrorFetched::Acquired`]: `AlreadyAvailable` means another fetch, most often a download a
/// person asked for while the mirror's gave way, holds them under its own copy owner, which
/// the mirror must not take over.
pub(crate) fn mirror_fetched(
    result: Result<ScopedAttachmentFetchOutcome, ScopedAttachmentFetchError>,
) -> Result<MirrorFetched, MirrorFetchFailure> {
    match result {
        Ok(_) => Ok(MirrorFetched::Acquired),
        Err(ScopedAttachmentFetchError::AlreadyAvailable) => Ok(MirrorFetched::AlreadyHeld),
        Err(error) => Err(mirror_failure(error)),
    }
}

/// What a mirror makes of a failed fetch: holders that could not serve it, or anything else.
fn mirror_failure(error: ScopedAttachmentFetchError) -> MirrorFetchFailure {
    match error {
        ScopedAttachmentFetchError::NoConnectedPeer
        | ScopedAttachmentFetchError::EveryPeerRefused(_)
        | ScopedAttachmentFetchError::EveryTransferFailed(_)
        | ScopedAttachmentFetchError::Stalled(_) => MirrorFetchFailure::HoldersOffline,
        error => {
            tracing::info!(?error, "mirror fetch: the file is not fetchable now");
            MirrorFetchFailure::Unavailable
        }
    }
}
