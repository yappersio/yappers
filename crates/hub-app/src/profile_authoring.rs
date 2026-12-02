use hub_core::{
    bot_commands::{BotCommandList, BotCommandsRef},
    bounded::LimitError,
    codec::{CanonicalWireError, encode_canonical_body},
    domain::{
        AccountOperationBody, AccountOperationPayload, OperationCausalParents, ProfileBannerKey,
        ProfileDisplayName, ProfileSet, ProfileSetExt, ProfileSmallAvatar, ProfileText,
    },
    governance::{DomainOperationPayload, OperationIdBody, SignedOpUnsigned, derive_operation_id},
    ids::OperationId,
    profile_avatar::{ProfileAvatarBlobRef, SmallAvatarError, inspect_small_avatar},
    view::ProfileView,
    wire::{AccountOperationKind, DeviceOperationKind, WireVersion},
};
use hub_crypto::{CryptoError, DeviceKeyBundle};
use hub_store::{SourceHead, SourceSelector, SourceStoreError, StoreError};

use crate::{
    AccountCoreRecoveryError, HubApp, RebuildAccountViewError,
    sync::{
        AccountDocumentDescriptor, DocumentActor, DocumentError, DocumentLimits, PublicationError,
    },
};

const MAX_SOURCE_HEAD_RETRIES: usize = 4;

pub struct ProfileAuthoring<'app> {
    app: &'app HubApp,
}

/// A new revision of the local account's profile: its text, and what
/// becomes of its photo and its banner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileUpdate {
    pub display_name: ProfileDisplayName,
    pub about: Option<ProfileText>,
    pub status: Option<ProfileText>,
    pub avatar: ProfileAvatarUpdate,
    pub banner: ProfileBannerUpdate,
    /// Whether the account declares itself automated (a bot); `None` keeps the current flag.
    pub automated: Option<bool>,
}

/// Test round 1, T9: what a profile update does with the small profile
/// photo (`hub_core::profile_avatar`), which friends see in the profile
/// card and Space members in the member card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProfileAvatarUpdate {
    /// The current photo, or none, stays.
    Keep,
    /// This photo replaces the current one; it must be a small avatar.
    Set(ProfileSmallAvatar),
    /// The profile has no photo any more.
    Remove,
}

/// C25: what a profile update does with the profile's banner, the built-in
/// backdrop (`ProfileBannerKey`) friends see when they open the profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProfileBannerUpdate {
    /// The current banner, or none, stays.
    Keep,
    /// This backdrop becomes the banner.
    Set(ProfileBannerKey),
    /// The profile shows the default banner again.
    Remove,
}

/// The profile flags a write sets beside [`ProfileUpdate`]; `None` keeps the current one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FlagUpdates {
    /// Whether friends may send pokes.
    pokes: Option<bool>,
    /// Whether an AI model operates the bot (docs/design/bot-mcp.md 5.8).
    ai_operated: Option<bool>,
}

impl FlagUpdates {
    const KEEP: Self = Self {
        pokes: None,
        ai_operated: None,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileWrite {
    Inserted,
    AlreadyApplied,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileWriteOutcome {
    pub operation_id: OperationId,
    pub write: ProfileWrite,
    pub profile: ProfileView,
    /// C25: the banner of `profile`, which the stored view does not carry.
    pub banner: Option<ProfileBannerKey>,
}

impl<'app> ProfileAuthoring<'app> {
    pub(crate) const fn new(app: &'app HubApp) -> Self {
        Self { app }
    }

    /// Writes `update` as the local account's next profile revision, signed
    /// by `device`, the local device; nothing when the profile already reads
    /// so. A photo that is no small avatar is refused before anything is
    /// written.
    pub fn set(
        &self,
        device: &DeviceKeyBundle,
        update: ProfileUpdate,
        created_at_ms: u64,
    ) -> Result<ProfileWriteOutcome, ProfileAuthoringError> {
        if let ProfileAvatarUpdate::Set(avatar) = &update.avatar {
            inspect_small_avatar(avatar.as_slice())
                .map_err(ProfileAuthoringError::InvalidAvatar)?;
        }
        self.write(
            device,
            &update,
            None,
            FlagUpdates::KEEP,
            None,
            created_at_ms,
        )
    }

    /// Publishes whether friends may send this account ephemeral pokes, keeping
    /// the profile's text, photo, banner, bot flag and commands. A changed flag
    /// is one new revision, so the profile card friends already fetch carries it.
    pub fn set_accepts_pokes(
        &self,
        device: &DeviceKeyBundle,
        accepts: bool,
        created_at_ms: u64,
    ) -> Result<ProfileWriteOutcome, ProfileAuthoringError> {
        let identity = self
            .app
            .store()
            .local_identity()?
            .ok_or(ProfileAuthoringError::AccountNotInitialized)?;
        let prepared = self.app.prepare_account_authoring(identity.account_id())?;
        let profile = prepared
            .reduction()
            .profile()
            .profile
            .clone()
            .ok_or(ProfileAuthoringError::ProfileUnavailable)?;
        let update = ProfileUpdate {
            display_name: profile.display_name,
            about: profile.about,
            status: profile.status,
            avatar: ProfileAvatarUpdate::Keep,
            banner: ProfileBannerUpdate::Keep,
            automated: None,
        };
        let outcome = self.write(
            device,
            &update,
            None,
            FlagUpdates {
                pokes: Some(accepts),
                ..FlagUpdates::KEEP
            },
            None,
            created_at_ms,
        )?;
        self.app
            .set_dm_poke_acceptance(identity.account_id(), accepts);
        Ok(outcome)
    }

    /// Declares the local account automated (a bot, `automated` true) or a person: the next
    /// profile revision, signed by `device`, with the current name, text, photo and banner; nothing
    /// when the profile already says so. Every member and contact sees a BOT badge by a bot's
    /// name. The bot CLI calls this when it sets an account up. The account needs a profile.
    pub fn set_automated_account(
        &self,
        device: &DeviceKeyBundle,
        automated: bool,
        created_at_ms: u64,
    ) -> Result<ProfileWriteOutcome, ProfileAuthoringError> {
        let account_id = self
            .app
            .store()
            .local_identity()?
            .ok_or(ProfileAuthoringError::AccountNotInitialized)?
            .account_id();
        let view = self.app.current_view(account_id)?;
        let profile = view.profile().ok_or(ProfileAuthoringError::NoProfile)?;
        let update = ProfileUpdate {
            display_name: profile.display_name.clone(),
            about: profile.about.clone(),
            status: profile.status.clone(),
            avatar: ProfileAvatarUpdate::Keep,
            banner: ProfileBannerUpdate::Keep,
            automated: Some(automated),
        };
        self.write(
            device,
            &update,
            None,
            FlagUpdates::KEEP,
            None,
            created_at_ms,
        )
    }

    /// Declares the local bot account AI-operated (docs/design/bot-mcp.md 5.8): the host sets
    /// it while an MCP grant is active and clears it when none is. The next profile revision,
    /// signed by `device`, keeps everything else; nothing is written when the profile already
    /// says so. Only an automated account is AI-operated ([`ProfileAuthoringError::NotAutomated`]
    /// for a person setting it).
    pub fn set_ai_operated(
        &self,
        device: &DeviceKeyBundle,
        ai_operated: bool,
        created_at_ms: u64,
    ) -> Result<ProfileWriteOutcome, ProfileAuthoringError> {
        let account_id = self
            .app
            .store()
            .local_identity()?
            .ok_or(ProfileAuthoringError::AccountNotInitialized)?
            .account_id();
        let view = self.app.current_view(account_id)?;
        let profile = view.profile().ok_or(ProfileAuthoringError::NoProfile)?;
        if ai_operated
            && !self
                .app
                .profile_automated(account_id, profile.operation_id)?
                .unwrap_or(false)
        {
            return Err(ProfileAuthoringError::NotAutomated);
        }
        let update = ProfileUpdate {
            display_name: profile.display_name.clone(),
            about: profile.about.clone(),
            status: profile.status.clone(),
            avatar: ProfileAvatarUpdate::Keep,
            banner: ProfileBannerUpdate::Keep,
            automated: None,
        };
        self.write(
            device,
            &update,
            None,
            FlagUpdates {
                ai_operated: Some(ai_operated),
                ..FlagUpdates::KEEP
            },
            None,
            created_at_ms,
        )
    }

    /// Publishes the local account's slash commands (docs/design/bot-accounts.md, "Commands"):
    /// keeps `commands`' canonical bytes on this device, where its devices serve them to
    /// members who fetch them by hash, and writes the next profile revision naming them, with
    /// everything else kept. `None` withdraws the commands. Nothing is written when the profile
    /// already names the same list. The bot runtime calls this when its command set changes.
    pub fn set_bot_commands(
        &self,
        device: &DeviceKeyBundle,
        commands: Option<&BotCommandList>,
        created_at_ms: u64,
    ) -> Result<ProfileWriteOutcome, ProfileAuthoringError> {
        let account_id = self
            .app
            .store()
            .local_identity()?
            .ok_or(ProfileAuthoringError::AccountNotInitialized)?
            .account_id();
        let reference = match commands {
            Some(list) => {
                let (bytes, reference) = list.reference()?;
                crate::bot_command_files::keep(self.app, account_id, &reference, &bytes)
                    .map_err(ProfileAuthoringError::CommandFile)?;
                Some(reference)
            }
            None => None,
        };
        let view = self.app.current_view(account_id)?;
        let profile = view.profile().ok_or(ProfileAuthoringError::NoProfile)?;
        let update = ProfileUpdate {
            display_name: profile.display_name.clone(),
            about: profile.about.clone(),
            status: profile.status.clone(),
            avatar: ProfileAvatarUpdate::Keep,
            banner: ProfileBannerUpdate::Keep,
            automated: None,
        };
        self.write(
            device,
            &update,
            None,
            FlagUpdates::KEEP,
            Some(reference),
            created_at_ms,
        )
    }

    /// P-ACCOUNT-LOG AL6 B2: writes `lost`, an edit of this device that lost to a concurrent
    /// account-core rotation, again as the next revision on top of the current profile: its
    /// text, its banner and its photo, by the reference it named. Nothing is written when the
    /// profile already reads so.
    pub(crate) fn reapply(
        &self,
        device: &DeviceKeyBundle,
        lost: &ProfileSet,
        created_at_ms: u64,
    ) -> Result<ProfileWriteOutcome, ProfileAuthoringError> {
        let (avatar, reference) = match lost.ext.small_avatar_ref {
            Some(reference) => (ProfileAvatarUpdate::Keep, Some(Some(reference))),
            None => (ProfileAvatarUpdate::Remove, None),
        };
        let update = ProfileUpdate {
            display_name: lost.display_name.clone(),
            about: lost.about.clone(),
            status: lost.status.clone(),
            avatar,
            banner: lost
                .banner
                .clone()
                .map_or(ProfileBannerUpdate::Remove, ProfileBannerUpdate::Set),
            automated: Some(lost.ext.automated == Some(true)),
        };
        self.write(
            device,
            &update,
            reference,
            FlagUpdates {
                pokes: Some(lost.ext.accepts_pokes.unwrap_or(false)),
                ai_operated: Some(lost.ext.ai_operated == Some(true)),
            },
            Some(lost.ext.commands),
            created_at_ms,
        )
    }

    /// `reference`, when set, is the photo reference to write in place of `update.avatar`;
    /// `commands`, when set, the command list reference to write (`None` keeps the current one).
    fn write(
        &self,
        device: &DeviceKeyBundle,
        update: &ProfileUpdate,
        reference: Option<Option<ProfileAvatarBlobRef>>,
        pokes: FlagUpdates,
        commands: Option<Option<BotCommandsRef>>,
        created_at_ms: u64,
    ) -> Result<ProfileWriteOutcome, ProfileAuthoringError> {
        let identity = self
            .app
            .store()
            .local_identity()?
            .ok_or(ProfileAuthoringError::AccountNotInitialized)?;
        if identity.device_id() != device.device_id()
            || identity.device_generation() != device.generation()
        {
            return Err(ProfileAuthoringError::LocalDeviceMismatch);
        }
        let account_id = identity.account_id();
        let selector = SourceSelector {
            account_id,
            device_id: device.device_id(),
            device_generation: device.generation(),
        };
        let actor = DocumentActor::new(device.device_id(), device.generation())?;

        for _ in 0..MAX_SOURCE_HEAD_RETRIES {
            // The view is prepared, not published, as `AccountCheckpoints::publish_own` does: a
            // write of the account's evidence then costs an attempt only when it moves this
            // device's own source head, as its declaration at runtime start (`declare_device`)
            // does once. The write's guard is that head; `finish_committed` publishes the view.
            let prepared = self.app.prepare_account_authoring(account_id)?;
            let target = prepared.core_authoring_target()?;
            let descriptor = target.descriptor().clone();
            let reduction = prepared.reduction();
            let manifest = &reduction.snapshot().id_body.manifest;
            validate_device(manifest, device)?;
            let expected_head = self.app.store().local_sources().head(selector)?;
            if reduction_source_head(reduction, selector) != expected_head {
                continue;
            }
            self.app
                .recover_local_account_core_target(identity, &target)?;
            let small_avatar_ref = match (reference, &update.avatar) {
                (Some(reference), _) => reference,
                (None, ProfileAvatarUpdate::Set(avatar)) => Some(
                    crate::profile_photo::store_photo(self.app, account_id, avatar)?,
                ),
                (None, ProfileAvatarUpdate::Keep) => reduction.profile().small_avatar_ref,
                (None, ProfileAvatarUpdate::Remove) => None,
            };
            let commands = commands.unwrap_or(reduction.profile().commands);
            if let Some(profile) = reduction.profile().profile.as_ref()
                && commands == reduction.profile().commands
                && profile_matches(
                    profile,
                    reduction.profile().banner.as_ref(),
                    reduction.profile().accepts_pokes,
                    reduction.profile().ai_operated,
                    reduction.profile().small_avatar_ref,
                    small_avatar_ref,
                    reduction.profile().automated,
                    update,
                    pokes,
                )
            {
                return Ok(ProfileWriteOutcome {
                    operation_id: profile.operation_id,
                    write: ProfileWrite::AlreadyApplied,
                    profile: profile.clone(),
                    banner: reduction.profile().banner.clone(),
                });
            }

            let operation = build_operation(
                device,
                manifest.manifest_id,
                &descriptor,
                expected_head,
                reduction.profile(),
                update,
                pokes,
                small_avatar_ref,
                commands,
                created_at_ms,
            )?;
            let local = &operation;
            match self.app.local_documents().publish_at_governance_frontier(
                local,
                expected_head,
                manifest.id_body.governance_heads.as_slice(),
                descriptor.clone(),
                actor.clone(),
                DocumentLimits::production(),
            ) {
                Ok(_) => {
                    let (profile, banner) =
                        finish_committed(self.app, account_id, operation.unsigned.operation_id)?;
                    self.app.notify_account_projection_changed(account_id);
                    return Ok(ProfileWriteOutcome {
                        operation_id: operation.unsigned.operation_id,
                        write: ProfileWrite::Inserted,
                        profile,
                        banner,
                    });
                }
                Err(PublicationError::Source(SourceStoreError::HeadConflict { .. })) => continue,
                Err(error) => {
                    if source_contains_operation(self.app, selector, &operation)? {
                        match self
                            .app
                            .recover_local_account_core_target(identity, &target)
                        {
                            Ok(()) => {
                                let (profile, banner) = finish_committed(
                                    self.app,
                                    account_id,
                                    operation.unsigned.operation_id,
                                )?;
                                self.app.notify_account_projection_changed(account_id);
                                return Ok(ProfileWriteOutcome {
                                    operation_id: operation.unsigned.operation_id,
                                    write: ProfileWrite::Inserted,
                                    profile,
                                    banner,
                                });
                            }
                            Err(source) => {
                                return Err(ProfileAuthoringError::CommittedRecoveryPending {
                                    operation_id: operation.unsigned.operation_id,
                                    source: Box::new(source),
                                });
                            }
                        }
                    }
                    return Err(ProfileAuthoringError::Publication(Box::new(error)));
                }
            }
        }
        Err(ProfileAuthoringError::ConcurrentSourceUpdates)
    }
}

fn reduction_source_head(
    reduction: &hub_viewbase::AccountReduction,
    selector: SourceSelector,
) -> Option<SourceHead> {
    reduction
        .snapshot()
        .id_body
        .source_heads
        .as_slice()
        .iter()
        .find(|head| {
            head.device_id == selector.device_id
                && head.device_generation == selector.device_generation
        })
        .map(|head| SourceHead {
            source_seq: head.source_seq,
            operation_id: head.operation_id,
        })
}

fn source_contains_operation(
    app: &HubApp,
    selector: SourceSelector,
    operation: &hub_core::governance::SignedOp,
) -> Result<bool, ProfileAuthoringError> {
    let page = app.store().local_sources().load_page(
        selector,
        operation.unsigned.id_body.source_seq,
        1,
    )?;
    Ok(page.operations.first() == Some(operation))
}

fn finish_committed(
    app: &HubApp,
    account_id: hub_core::ids::AccountId,
    operation_id: OperationId,
) -> Result<(ProfileView, Option<ProfileBannerKey>), ProfileAuthoringError> {
    // The account core after the write, prepared and not published: a write that publishes no
    // view never meets a device declaration landing in a rebuild's compare-and-swap, so it
    // cannot fail on one. The next read publishes the view and retries past such a declaration.
    let rebuilt = match app.prepare_account_authoring(account_id) {
        Ok(rebuilt) => rebuilt,
        Err(source) => {
            return Err(ProfileAuthoringError::CommittedProjectionPending {
                operation_id,
                source: Box::new(source),
            });
        }
    };
    let profile = rebuilt.reduction().profile();
    if !profile
        .accepted
        .iter()
        .any(|accepted| accepted.operation_id == operation_id)
    {
        return Err(ProfileAuthoringError::OperationRejected);
    }
    let view = profile
        .profile
        .clone()
        .ok_or(ProfileAuthoringError::OperationRejected)?;
    Ok((view, profile.banner.clone()))
}

#[expect(
    clippy::too_many_arguments,
    reason = "One profile comparison binds the selected text, banner, photo, bot flag and poke flag to the requested update."
)]
fn profile_matches(
    profile: &ProfileView,
    banner: Option<&ProfileBannerKey>,
    current_accepts_pokes: bool,
    current_ai_operated: bool,
    current_avatar_ref: Option<ProfileAvatarBlobRef>,
    next_avatar_ref: Option<ProfileAvatarBlobRef>,
    automated: bool,
    update: &ProfileUpdate,
    flags: FlagUpdates,
) -> bool {
    update.automated.is_none_or(|next| next == automated)
        && profile.display_name == update.display_name
        && profile.about == update.about
        && profile.status == update.status
        && current_avatar_ref == next_avatar_ref
        && flags
            .pokes
            .is_none_or(|accepts| current_accepts_pokes == accepts)
        && flags
            .ai_operated
            .is_none_or(|operated| current_ai_operated == (operated && automated))
        && match &update.banner {
            ProfileBannerUpdate::Keep => true,
            ProfileBannerUpdate::Set(key) => banner == Some(key),
            ProfileBannerUpdate::Remove => banner.is_none(),
        }
}

fn validate_device(
    manifest: &hub_core::manifest::DeviceManifest,
    device: &DeviceKeyBundle,
) -> Result<(), ProfileAuthoringError> {
    let entry = manifest
        .id_body
        .active_devices
        .as_slice()
        .iter()
        .find(|entry| {
            entry.device_id == device.device_id() && entry.device_generation == device.generation()
        })
        .ok_or(ProfileAuthoringError::LocalDeviceInactive)?;
    if entry.signing_public_key != device.signing_key().public_key()
        || entry.encryption_public_key != device.encryption_key().public_key()
    {
        return Err(ProfileAuthoringError::LocalDeviceMismatch);
    }
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "One profile operation binds its current source head, reduction, requested update and avatar reference."
)]
fn build_operation(
    device: &DeviceKeyBundle,
    manifest_id: hub_core::ids::ManifestId,
    descriptor: &AccountDocumentDescriptor,
    expected_head: Option<SourceHead>,
    reduction: &hub_viewbase::ProfileReduction,
    update: &ProfileUpdate,
    flags: FlagUpdates,
    small_avatar_ref: Option<ProfileAvatarBlobRef>,
    commands: Option<BotCommandsRef>,
    created_at_ms: u64,
) -> Result<hub_core::governance::SignedOp, ProfileAuthoringError> {
    let revision = reduction
        .accepted
        .iter()
        .map(|accepted| accepted.revision)
        .max()
        .map_or(Ok(1), |revision| {
            revision
                .checked_add(1)
                .ok_or(ProfileAuthoringError::RevisionExhausted)
        })?;
    let profile_parents = OperationCausalParents::new(reduction.heads.clone())?;
    let banner = match &update.banner {
        ProfileBannerUpdate::Keep => reduction.banner.clone(),
        ProfileBannerUpdate::Set(key) => Some(key.clone()),
        ProfileBannerUpdate::Remove => None,
    };
    let automated = update.automated.unwrap_or(reduction.automated);
    let profile = ProfileSet {
        version: WireVersion::new(),
        revision,
        profile_parents: profile_parents.clone(),
        display_name: update.display_name.clone(),
        about: update.about.clone(),
        status: update.status.clone(),
        banner,
        ext: ProfileSetExt {
            small_avatar_ref,
            automated: automated.then_some(true),
            commands,
            accepts_pokes: flags
                .pokes
                .unwrap_or(reduction.accepts_pokes)
                .then_some(true),
            // Only an automated account is AI-operated: a person's profile drops the flag.
            ai_operated: (automated && flags.ai_operated.unwrap_or(reduction.ai_operated))
                .then_some(true),
            ..ProfileSetExt::default()
        },
    };
    let payload = AccountOperationPayload {
        ext: Default::default(),
        version: WireVersion::new(),
        operation_kind: AccountOperationKind::PROFILE_SET,
        causal_parents: profile_parents,
        operation_body: AccountOperationBody::new(encode_canonical_body(&profile)?)?,
    };
    let source_seq = expected_head.map_or(1, |head| head.source_seq.checked_add(1).unwrap_or(0));
    if source_seq == 0 {
        return Err(ProfileAuthoringError::SourceSequenceExhausted);
    }
    let id_body = OperationIdBody {
        ext: Default::default(),
        version: WireVersion::new(),
        account_id: descriptor.account_id,
        scope_id: descriptor.body.scope_id,
        document_id: descriptor.document_id,
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: manifest_id,
        source_seq,
        previous_operation_id: expected_head.map(|head| head.operation_id),
        created_at_ms,
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: DomainOperationPayload::new(encode_canonical_body(&payload)?)?,
    };
    Ok(device.sign_operation(SignedOpUnsigned {
        version: WireVersion::new(),
        operation_id: derive_operation_id(&id_body)?,
        id_body,
    })?)
}

#[derive(Debug, thiserror::Error)]
pub enum ProfileAuthoringError {
    #[error("local account is not initialized")]
    AccountNotInitialized,
    #[error("the local profile is unavailable")]
    ProfileUnavailable,
    #[error("the local account has no profile yet")]
    NoProfile,
    /// Only an automated account (a bot) is AI-operated.
    #[error("only an automated account is AI-operated")]
    NotAutomated,
    #[error("the command list could not be kept on this device")]
    CommandFile(#[source] std::io::Error),
    /// Test round 1, T9: the photo to set is no small avatar.
    #[error("profile photo is no small avatar")]
    InvalidAvatar(SmallAvatarError),
    #[error("unlocked local device does not match the durable identity")]
    LocalDeviceMismatch,
    #[error("local device is not active in the current manifest")]
    LocalDeviceInactive,
    #[error("profile revision is exhausted")]
    RevisionExhausted,
    #[error("local source sequence is exhausted")]
    SourceSequenceExhausted,
    #[error("signed profile operation was not accepted")]
    OperationRejected,
    #[error("local source changed too often while publishing the profile")]
    ConcurrentSourceUpdates,
    #[error("profile was committed but projection refresh is pending")]
    CommittedProjectionPending {
        operation_id: OperationId,
        source: Box<RebuildAccountViewError>,
    },
    #[error("profile was committed but account-core recovery is pending")]
    CommittedRecoveryPending {
        operation_id: OperationId,
        source: Box<AccountCoreRecoveryError>,
    },
    #[error(transparent)]
    Canonical(#[from] CanonicalWireError),
    #[error(transparent)]
    Limit(#[from] LimitError),
    #[error(transparent)]
    Crypto(#[from] CryptoError),
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Photo(#[from] crate::profile_photo::ProfilePhotoError),
    #[error(transparent)]
    Source(#[from] SourceStoreError),
    #[error(transparent)]
    Document(#[from] DocumentError),
    #[error(transparent)]
    CoreAuthoring(#[from] crate::sync::AccountCoreAuthoringError),
    #[error(transparent)]
    Publication(Box<PublicationError>),
    #[error(transparent)]
    Rebuild(#[from] RebuildAccountViewError),
    #[error("account-core recovery failed")]
    Recovery(#[source] Box<AccountCoreRecoveryError>),
}

impl From<AccountCoreRecoveryError> for ProfileAuthoringError {
    fn from(error: AccountCoreRecoveryError) -> Self {
        Self::Recovery(Box::new(error))
    }
}

#[cfg(test)]
mod tests;
