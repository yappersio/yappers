//! Private cached custody proof; no producer or GET path.
use super::{ScopedRoomError, ScopedRoomUseCases, governance, index, mirror_grants};
use hub_core::{
    channel_object::derive_channel_object_commitment_digest,
    channel_publication::decode_scoped_channel_publication, codec::encode_canonical_body,
    content::ContentContainerHeader, room_scope::derive_room_scope_id,
};
use hub_crypto::DeviceKeyBundle;
use hub_net::{FilesystemBlobStore, SpaceBlobFetchPreparation, VerifiedSpaceBlobDownload};
use hub_store::{
    MirrorBookkeepingError, MirrorContentBinding, MirrorInterestObservation, MirrorSourceTarget,
};
use std::{
    cell::Cell,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
const CAP: usize = hub_core::peer_governance_exchange::MAX_PEER_GOVERNANCE_SELECTED_BODY_BYTES;
#[derive(Debug, thiserror::Error)]
pub(super) enum CachedMirrorProofError {
    #[error(transparent)]
    Room(#[from] ScopedRoomError),
    #[error(transparent)]
    Source(#[from] MirrorBookkeepingError),
    #[error(transparent)]
    Grants(#[from] mirror_grants::MirrorGrantPreparationError),
    #[error(transparent)]
    Blob(#[from] hub_net::BlobStoreError),
    #[error("cached Mirror evidence unavailable")]
    Unavailable,
}

/// Runtime-owned repository binding. The account network child constructs this
/// from its canonical content.blobs clone, never from a discovery/fetch hint.
pub(crate) struct CachedMirrorRepository {
    app: std::sync::Weak<crate::HubApp>,
    blobs: FilesystemBlobStore,
}
impl CachedMirrorRepository {
    pub(crate) fn for_account_runtime(
        app: &Arc<crate::HubApp>,
        blobs: FilesystemBlobStore,
    ) -> Self {
        Self {
            app: Arc::downgrade(app),
            blobs,
        }
    }
    fn belongs_to(&self, app: &Arc<crate::HubApp>) -> bool {
        self.app
            .upgrade()
            .is_some_and(|owner| Arc::ptr_eq(&owner, app))
    }
}

/// Only actual readable ciphertext references, original signatures and source
/// parity can construct this. It still owns no bytes and permits no promotion.
pub(super) struct ReadableCachedMirror {
    prepared: mirror_grants::PreparedMirrorEpochGrants,
    blobs: FilesystemBlobStore,
    origin: hub_core::channel_object::ChannelObjectCommitment,
    origin_key: Arc<hub_crypto::ChannelEpochKey>,
    plaintext_bytes: u64,
    expected: Option<MirrorInterestObservation>,
    setting_epoch: u64,
    physical_revision: u64,
    local_device: hub_core::ids::DeviceId,
    local_generation: u32,
}
/// Process-local actual complete pin survives EVERY final promotion outcome.
pub(super) struct LocalCompleteCachedMirror {
    readable: ReadableCachedMirror,
    pin: VerifiedSpaceBlobDownload,
}
impl ScopedRoomUseCases {
    /// Blocking/off-owner work only. Binding is an untrusted discovery hint.
    // Inactive single-epoch mirror custody foundation, kept only for its proof tests.
    #[cfg(test)]
    #[expect(
        clippy::too_many_arguments,
        reason = "The proof checks repository bytes against the captured source, content binding, setting and cancellation."
    )]
    pub(super) fn prove_readable_cached_mirror(
        &self,
        repository: &CachedMirrorRepository,
        device: &DeviceKeyBundle,
        target: MirrorSourceTarget,
        binding: MirrorContentBinding,
        setting: u64,
        expected: Option<MirrorInterestObservation>,
        cancelled: &AtomicBool,
    ) -> Result<Option<ReadableCachedMirror>, CachedMirrorProofError> {
        self.prove_readable_cached_mirror_impl(
            repository, device, target, binding, setting, expected, cancelled, CAP, false,
        )
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "Readable custody additionally checks an independently bounded byte allowance."
    )]
    pub(super) fn prove_readable_cached_mirror_with_budget(
        &self,
        repository: &CachedMirrorRepository,
        device: &DeviceKeyBundle,
        target: MirrorSourceTarget,
        binding: MirrorContentBinding,
        setting: u64,
        expected: Option<MirrorInterestObservation>,
        cancelled: &AtomicBool,
        byte_budget: usize,
    ) -> Result<Option<ReadableCachedMirror>, CachedMirrorProofError> {
        self.prove_readable_cached_mirror_impl(
            repository,
            device,
            target,
            binding,
            setting,
            expected,
            cancelled,
            byte_budget,
            true,
        )
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "One custody verifier shares explicit source, byte, cancellation and owner-wait policies."
    )]
    fn prove_readable_cached_mirror_impl(
        &self,
        repository: &CachedMirrorRepository,
        device: &DeviceKeyBundle,
        target: MirrorSourceTarget,
        binding: MirrorContentBinding,
        setting: u64,
        expected: Option<MirrorInterestObservation>,
        cancelled: &AtomicBool,
        byte_budget: usize,
        wait_owner: bool,
    ) -> Result<Option<ReadableCachedMirror>, CachedMirrorProofError> {
        let cap = byte_budget.min(CAP);
        if !repository.belongs_to(&self.app)
            || self.local_account_id()? != target.local_account_id
            || cancelled.load(Ordering::Relaxed)
        {
            return Ok(None);
        }
        let owner = self.room_owner(target.room_id)?;
        let actor = {
            let Some(held) = super::cached_mirror_runtime::lock_for_job(&owner, wait_owner) else {
                return Ok(None);
            };
            if !index::index_ready(self.app.store(), target.room_id) {
                return Ok(None);
            }
            let source = self.app.store().capture_mirror_custody_source_bounded(
                target,
                binding,
                &[],
                cap,
            )?;
            let Some(actor) = governance::mirror_actor_read_held(&self.app, &held, source)? else {
                return Ok(None);
            };
            actor
        };
        let state = Arc::clone(actor.state());
        if state
            .channel_lane_basis(target.channel_id, target.local_account_id)
            .is_none()
        {
            return Ok(None);
        }
        super::channel_settings::require_live_channel(&state, target.channel_id)?;
        let Some(history) = state.channel_history(target.local_account_id, target.channel_id)
        else {
            return Ok(None);
        };
        let used = Cell::new(actor.source().evidence_bytes());
        let Some(selected) =
            self.mirror_message_selection(actor.source(), setting, Arc::clone(&state), &used)?
        else {
            return Ok(None);
        };
        // Exactly N01: the accepted/clamped original create timestamp, not origin age.
        if !history.shows(selected.created_at_ms) {
            return Ok(None);
        }
        let origin_meta = index::mirror_indexed_attachment(
            &self.app,
            Arc::clone(&state),
            actor.source(),
            setting,
            &used,
        )?
        .filter(|origin| origin.channel_id == target.channel_id);
        let Some(origin_meta) = origin_meta else {
            return Ok(None);
        };
        let origin_scope = derive_room_scope_id(&super::authoring::writer_scope(
            target.room_id,
            target.channel_id,
            origin_meta.account_id,
            origin_meta.membership_operation_id,
        ))
        .map_err(ScopedRoomError::from)?;
        let mut originals = Vec::new();
        for (scope, id) in [
            (selected.scope, selected.create),
            (selected.scope, selected.revision),
            (origin_scope, target.origin_operation_id),
        ] {
            if originals.iter().any(
                |(operation, _): &(
                    hub_core::room_scoped_operation::SignedRoomScopedOperation,
                    usize,
                )| operation.unsigned.operation_id == id,
            ) {
                continue;
            }
            let remaining = cap
                .checked_sub(used.get())
                .ok_or(MirrorBookkeepingError::EvidenceLimit)?;
            let Some((operation, bytes)) = self.app.store().mirror_key_grant_source_operation(
                actor.source(),
                setting,
                scope,
                id,
                remaining,
            )?
            else {
                return Ok(None);
            };
            used.set(used.get() + bytes);
            originals.push((operation, bytes));
        }
        let create = originals
            .iter()
            .find(|(o, _)| o.unsigned.operation_id == selected.create)
            .unwrap()
            .0
            .clone();
        let revision = originals
            .iter()
            .find(|(o, _)| o.unsigned.operation_id == selected.revision)
            .unwrap()
            .0
            .clone();
        let origin = originals
            .iter()
            .find(|(o, _)| o.unsigned.operation_id == target.origin_operation_id)
            .unwrap()
            .0
            .clone();
        let message_publication =
            decode_scoped_channel_publication(&revision).map_err(ScopedRoomError::from)?;
        let origin_publication =
            decode_scoped_channel_publication(&origin).map_err(ScopedRoomError::from)?;
        let create_publication =
            decode_scoped_channel_publication(&create).map_err(ScopedRoomError::from)?;
        use hub_core::channel_publication::{
            ChannelPublicationKind as Kind, validate_channel_message_edit_context,
        };
        if create_publication.kind != Kind::MESSAGE_CREATED
            || origin_publication.kind != Kind::ATTACHMENT
        {
            return Ok(None);
        }
        for publication in [
            &create_publication,
            &message_publication,
            &origin_publication,
        ] {
            if publication.commitment.identity.scope.room_id != target.room_id
                || publication.commitment.identity.scope.channel_id != Some(target.channel_id)
            {
                return Ok(None);
            }
        }
        if selected.revision == selected.create {
            if message_publication.kind != Kind::MESSAGE_CREATED {
                return Ok(None);
            }
        } else {
            validate_channel_message_edit_context(&revision, &create)
                .map_err(ScopedRoomError::from)?;
        }
        if origin_publication.commitment.binding.content_id != binding.content_id
            || origin_publication
                .commitment
                .binding
                .ciphertext_blob_hash
                .as_bytes()
                != binding.blob.as_bytes()
            || origin_publication.commitment.binding.ciphertext_bytes != binding.exact_bytes
        {
            return Ok(None);
        }
        let epochs = [message_publication.epoch_id, origin_publication.epoch_id];
        for id in epochs {
            let Some(epoch) = state.channel_key_epoch_by_id(target.channel_id, id) else {
                return Ok(None);
            };
            if originals
                .iter()
                .any(|(o, _)| o.unsigned.operation_id == epoch.operation_id)
            {
                continue;
            }
            let scope = derive_room_scope_id(&super::authoring::channel_scope(
                target.room_id,
                target.channel_id,
            ))
            .map_err(ScopedRoomError::from)?;
            let remaining = cap
                .checked_sub(used.get())
                .ok_or(MirrorBookkeepingError::EvidenceLimit)?;
            let Some((operation, bytes)) = self.app.store().mirror_key_grant_source_operation(
                actor.source(),
                setting,
                scope,
                epoch.operation_id,
                remaining,
            )?
            else {
                return Ok(None);
            };
            used.set(used.get() + bytes);
            originals.push((operation, bytes));
        }
        let object_id = derive_channel_object_commitment_digest(&message_publication.commitment)
            .map_err(ScopedRoomError::from)?;
        let remaining = cap
            .checked_sub(used.get())
            .ok_or(MirrorBookkeepingError::EvidenceLimit)?;
        let Some((object, object_bytes)) = self.app.store().mirror_object_bounded(
            actor.source(),
            setting,
            object_id,
            remaining,
        )?
        else {
            return Ok(None);
        };
        if object.commitment != message_publication.commitment {
            return Ok(None);
        }
        // Reserve bounded metadata +ciphertext outside the grant preparation budget.
        let original_bytes: usize = originals.iter().map(|(_, bytes)| *bytes).sum();
        let overhead = used
            .get()
            .checked_sub(original_bytes)
            .and_then(|n| n.checked_add(object_bytes))
            .ok_or(MirrorBookkeepingError::EvidenceLimit)?;
        let budget = cap
            .checked_sub(overhead)
            .ok_or(MirrorBookkeepingError::EvidenceLimit)?;
        let Some(held) = super::cached_mirror_runtime::lock_for_job(&owner, wait_owner) else {
            return Ok(None);
        };
        let Some(prepared) = self.prepare_mirror_keys_with_originals(
            held, actor, setting, &epochs, device, cancelled, originals, budget, wait_owner,
        )?
        else {
            return Ok(None);
        };
        let Some(message_key) = self.open_prepared_mirror_epoch_key_for(
            device,
            &prepared,
            message_publication.epoch_id,
            cancelled,
        )?
        else {
            return Ok(None);
        };
        let Some(origin_key) = self.open_prepared_mirror_epoch_key_for(
            device,
            &prepared,
            origin_publication.epoch_id,
            cancelled,
        )?
        else {
            return Ok(None);
        };
        // Exact prepared key only; no legacy cache, scan, owner or worker lock.
        let bytes = hub_crypto::open_channel_object_with_epoch(
            &message_key,
            &message_publication.commitment,
            &object.ciphertext,
        )
        .map_err(ScopedRoomError::from)?;
        let body = hub_core::channel_message_payload::ChannelMessageBody::decode(&bytes)
            .map_err(|_| CachedMirrorProofError::Unavailable)?;
        let reference = body
            .payload
            .attachments
            .as_slice()
            .iter()
            .find(|reference| reference.origin_operation_id == target.origin_operation_id)
            .cloned();
        let Some(reference) = reference else {
            return Ok(None);
        };
        let canonical_reference =
            encode_canonical_body(&reference).map_err(|_| CachedMirrorProofError::Unavailable)?;
        if prepared
            .evidence_bytes()
            .checked_add(overhead)
            .and_then(|n| n.checked_add(canonical_reference.len()))
            .is_none_or(|n| n > cap)
        {
            return Err(MirrorBookkeepingError::EvidenceLimit.into());
        }
        if reference.content_id != binding.content_id
            || reference.ciphertext_blob_hash.as_bytes() != binding.blob.as_bytes()
            || reference.ciphertext_bytes != binding.exact_bytes
        {
            return Ok(None);
        }
        let container =
            ContentContainerHeader::new(reference.content_id, [0; 16], reference.plaintext_bytes)
                .and_then(|header| header.ciphertext_bytes())
                .map_err(|_| CachedMirrorProofError::Unavailable)?;
        if container != binding.exact_bytes {
            return Ok(None);
        }
        let view_content = super::ScopedMessageContent::Available {
            text: body.payload.text.map(|text| text.into_inner()),
            attachments: Vec::new(),
            gif: None,
            gif_invalid: false,
            sticker: None,
        };
        let review = self
            .filter_message_content_in_state(
                target.room_id,
                target.channel_id,
                &revision,
                view_content,
                &Default::default(),
                Some(&state),
            )?
            .review;
        // Same HeldReader rule as projection, without decorating or rereading keys.
        if !self
            .held_reader(&state)?
            .shows_review(create.unsigned.id_body.author_account_id, review.as_ref())
        {
            return Ok(None);
        }
        self.app
            .store()
            .mirror_grant_source_is_current(prepared.source(), setting)?;
        if cancelled.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let Some(record) = self
            .app
            .store()
            .physical_blobs()
            .get(binding.blob)
            .map_err(MirrorBookkeepingError::from)?
        else {
            return Ok(None);
        };
        if record.exact_bytes != binding.exact_bytes {
            return Ok(None);
        }
        Ok(Some(ReadableCachedMirror {
            prepared,
            blobs: repository.blobs.clone(),
            origin: origin_publication.commitment,
            origin_key,
            plaintext_bytes: reference.plaintext_bytes,
            expected,
            setting_epoch: setting,
            physical_revision: record.revision,
            local_device: device.device_id(),
            local_generation: device.generation(),
        }))
    }
}
impl ReadableCachedMirror {
    /// Local planner never executes its Remote GET. No owner/worker mutex crosses await.
    pub(super) async fn pin_local(
        self,
        cancelled: Arc<AtomicBool>,
    ) -> Result<Option<LocalCompleteCachedMirror>, CachedMirrorProofError> {
        if cancelled.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let binding = self.prepared.source().binding();
        let hash = hub_core::ids::CiphertextBlobHash::from_bytes(*binding.blob.as_bytes());
        let pin = match self
            .blobs
            .prepare_space_blob_fetch(hash, binding.exact_bytes)
            .await?
        {
            SpaceBlobFetchPreparation::Local(pin) => pin,
            SpaceBlobFetchPreparation::Remote(_) => return Ok(None),
        };
        let (stored, reader) = self.blobs.open_verified_ciphertext(hash).await?;
        if stored.ciphertext_size != binding.exact_bytes {
            return Ok(None);
        }
        let key = Arc::clone(&self.origin_key);
        let commitment = self.origin.clone();
        let cancel_read = Arc::clone(&cancelled);
        // Full streaming authentication is stronger than prefix-only checking;
        // plaintext goes to discard, never an export or allocation of file size.
        let (verified, pin) = tokio::task::spawn_blocking(move || {
            let bridge = tokio_util::io::SyncIoBridge::new(reader);
            let mut reader = CancelReader {
                inner: bridge,
                cancelled: cancel_read,
            };
            let verified = hub_crypto::open_channel_attachment_with_epoch(
                &key,
                &commitment,
                &mut reader,
                &mut std::io::sink(),
            );
            (verified, pin)
        })
        .await
        .map_err(|_| CachedMirrorProofError::Unavailable)?;
        let verified = verified.map_err(ScopedRoomError::from)?;
        let identity = encode_canonical_body(&self.origin.identity)
            .map_err(|_| CachedMirrorProofError::Unavailable)?;
        if verified.file_bytes().checked_add(identity.len() as u64) != Some(self.plaintext_bytes)
            || cancelled.load(Ordering::Relaxed)
        {
            return Ok(None);
        }
        Ok(Some(LocalCompleteCachedMirror {
            readable: self,
            pin,
        }))
    }
}
impl LocalCompleteCachedMirror {
    /// This pin's stream, already fully verified, under `readable`: a fresh proof of the same
    /// file, which a refused promotion needs. It is `Ok` only when the binding, the origin
    /// commitment and key, the plaintext size and the device all equal the ones the stream was
    /// verified against, so no second decrypt is needed; `Err` hands `readable` back.
    pub(super) fn reproven(
        self,
        readable: Box<ReadableCachedMirror>,
    ) -> Result<Self, Box<ReadableCachedMirror>> {
        let verified = &self.readable;
        if verified.prepared.source().binding() == readable.prepared.source().binding()
            && verified.origin == readable.origin
            && verified.origin_key == readable.origin_key
            && verified.plaintext_bytes == readable.plaintext_bytes
            && verified.local_device == readable.local_device
            && verified.local_generation == readable.local_generation
        {
            Ok(Self {
                readable: *readable,
                pin: self.pin,
            })
        } else {
            Err(readable)
        }
    }
    /// Owns actual LocalComplete TempTag until the final same-writer outcome.
    // Inactive mirror promotion foundation, kept only for its proof tests; the runtime uses
    // the policy-bound path.
    #[cfg(test)]
    pub(super) fn promote(
        self,
        app: &Arc<crate::HubApp>,
        now_ms: u64,
        cancelled: &AtomicBool,
    ) -> Result<bool, CachedMirrorProofError> {
        self.promote_inner(app, now_ms, cancelled, None, true)
    }
    /// Keeps the pin on every outcome, so a refused promotion can try again with it.
    /// `fetched`: the mirror fetched these bytes itself, so their copy owner becomes the
    /// mirror's; a copy held before stays beside it.
    pub(super) fn promote_for_runtime(
        &self,
        app: &Arc<crate::HubApp>,
        now_ms: u64,
        control: &super::cached_mirror_runtime::MirrorJobControl,
        fetched: bool,
    ) -> Result<bool, CachedMirrorProofError> {
        self.promote_inner(app, now_ms, &control.cancelled, Some(control), fetched)
    }
    fn promote_inner(
        &self,
        app: &Arc<crate::HubApp>,
        now_ms: u64,
        cancelled: &AtomicBool,
        control: Option<&super::cached_mirror_runtime::MirrorJobControl>,
        take_copy: bool,
    ) -> Result<bool, CachedMirrorProofError> {
        if cancelled.load(Ordering::Relaxed) {
            return Ok(false);
        }
        let rooms = app.scoped_rooms();
        let source = self.readable.prepared.source();
        let owner = rooms.room_owner(source.target().room_id)?;
        let Some(held) = super::cached_mirror_runtime::lock_for_job(&owner, control.is_some())
        else {
            return Ok(false);
        };
        let _job_gate = if let Some(control) = control {
            let Some(gate) = control.admission(app, source.target().room_id) else {
                return Ok(false);
            };
            Some(gate)
        } else {
            None
        };
        let identity = app
            .store()
            .local_identity()
            .map_err(MirrorBookkeepingError::from)?;
        if !identity.is_some_and(|identity| {
            identity.account_id() == source.target().local_account_id
                && identity.device_id() == self.readable.local_device
                && identity.device_generation() == self.readable.local_generation
        }) {
            return Ok(false);
        }
        let current = governance::mirror_actor_read_held(app, &held, source.clone())?;
        if !current.as_ref().is_some_and(|current| {
            Arc::ptr_eq(current.state(), self.readable.prepared.actor().state())
        }) {
            return Ok(false);
        }
        if cancelled.load(Ordering::Relaxed) {
            return Ok(false);
        }
        app.store().promote_cached_mirror_interest_guarded(
            source.target().room_id,
            self.readable.setting_epoch,
            self.readable.expected,
            source,
            self.readable.physical_revision,
            now_ms,
            take_copy,
        )?;
        // pin is still owned here, including on every early/error path above.
        let _ = self.pin.stored();
        Ok(true)
    }
}

struct CancelReader<R> {
    inner: R,
    cancelled: Arc<AtomicBool>,
}
impl<R: std::io::Read> std::io::Read for CancelReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.cancelled.load(Ordering::Relaxed) {
            return Err(std::io::Error::other("Mirror proof cancelled"));
        }
        self.inner.read(buffer)
    }
}
