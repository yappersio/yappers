//! Test round 1, T9: the small profile photo (`hub_core::profile_avatar`) of
//! the local account and its accepted contacts, from what this device
//! already holds -- nothing is fetched:
//!
//! - the local account's, from its own profile;
//! - an accepted contact's, from the profile card it sent
//!   (`crate::profile_publication`).
//!
//! A fellow member's photo in a Space is read per Space, from the content
//! store (`crate::ScopedRoomUseCases::member_photo`, P-PRESENCE-SCALE
//! section 3). Bytes that are no small avatar read as none.

use hub_core::{
    domain::ProfileSmallAvatar,
    ids::{AccountId, OperationId},
    profile_avatar::{ProfileAvatarBlobRef, inspect_small_avatar},
    wire::ContactState,
};

use crate::HubApp;

impl HubApp {
    pub(crate) fn profile_avatar_reference_for_operation(
        &self,
        account_id: AccountId,
        operation_id: OperationId,
    ) -> Result<Option<Option<ProfileAvatarBlobRef>>, ProfileAvatarError> {
        if let Some(reference) = self
            .profile_avatar_refs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&account_id)
            .filter(|(selected, _)| *selected == operation_id)
            .map(|(_, reference)| *reference)
        {
            return Ok(Some(reference));
        }
        let reduction = self.rebuild_account_reduction(account_id)?;
        let reference = reduction
            .profile()
            .profile
            .as_ref()
            .filter(|profile| profile.operation_id == operation_id)
            .map(|_| reduction.profile().small_avatar_ref);
        if let Some(reference) = reference {
            // Only the matching validated winner is cached, including an explicit no-photo.
            self.profile_avatar_refs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(account_id, (operation_id, reference));
        }
        Ok(reference)
    }

    /// The current photo reference of this account or an accepted contact. Inline legacy
    /// profiles have no reference until an update durably copies their photo to blob custody.
    pub fn profile_avatar_reference(
        &self,
        account_id: AccountId,
    ) -> Result<Option<ProfileAvatarBlobRef>, ProfileAvatarError> {
        let local_account = self
            .store()
            .local_identity()?
            .ok_or(ProfileAvatarError::LocalIdentityUnavailable)?
            .account_id();
        if account_id == local_account {
            let checkpoint = self.current_account_view(local_account)?;
            let Some(profile) = checkpoint.snapshot.id_body.profile else {
                return Ok(None);
            };
            return self
                .profile_avatar_reference_for_operation(local_account, profile.operation_id)?
                .ok_or(ProfileAvatarError::PhotoPending);
        }
        let checkpoint = self.current_account_view(local_account)?;
        if !checkpoint
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .any(|contact| {
                contact.peer_account == account_id && contact.state == ContactState::ACCEPTED
            })
        {
            return Ok(None);
        }
        Ok(self
            .store()
            .profile_cache()
            .get(local_account, account_id)?
            .and_then(|snapshot| snapshot.card().unsigned.ext.small_avatar_ref))
    }

    /// `account_id`'s small profile photo as this device holds it now (see
    /// the module doc); `None` when it holds none.
    pub fn profile_avatar(
        &self,
        account_id: AccountId,
    ) -> Result<Option<ProfileSmallAvatar>, ProfileAvatarError> {
        let identity = self
            .store()
            .local_identity()?
            .ok_or(ProfileAvatarError::LocalIdentityUnavailable)?;
        let local_account = identity.account_id();
        let checkpoint = self.current_account_view(local_account)?;
        let view = checkpoint.snapshot.id_body;
        if account_id == local_account {
            let Some(profile) = view.profile else {
                return Ok(None);
            };
            let reference = self
                .profile_avatar_reference_for_operation(local_account, profile.operation_id)?
                .ok_or(ProfileAvatarError::PhotoPending)?;
            if let Some(reference) = reference
                && let Some(avatar) = crate::profile_photo::read_photo(self, account_id, &reference)
                    .ok()
                    .flatten()
            {
                return Ok(Some(avatar));
            }
            let legacy = profile.small_avatar.filter(is_small_avatar);
            return if legacy.is_some() || reference.is_none() {
                Ok(legacy)
            } else {
                Err(ProfileAvatarError::PhotoPending)
            };
        }
        let accepted = view.contacts.as_slice().iter().any(|contact| {
            contact.peer_account == account_id && contact.state == ContactState::ACCEPTED
        });
        if !accepted {
            return Ok(None);
        }
        let snapshot = self
            .store()
            .profile_cache()
            .get(local_account, account_id)?;
        let reference = snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.card().unsigned.ext.small_avatar_ref);
        if let Some(reference) = reference
            && let Some(avatar) = crate::profile_photo::read_photo(self, account_id, &reference)
                .ok()
                .flatten()
        {
            return Ok(Some(avatar));
        }
        let legacy = snapshot
            .and_then(|snapshot| snapshot.card().unsigned.small_avatar.clone())
            .filter(is_small_avatar);
        if legacy.is_some() || reference.is_none() {
            Ok(legacy)
        } else {
            Err(ProfileAvatarError::PhotoPending)
        }
    }
}

fn is_small_avatar(avatar: &ProfileSmallAvatar) -> bool {
    inspect_small_avatar(avatar.as_slice()).is_ok()
}

#[derive(Debug, thiserror::Error)]
pub enum ProfileAvatarError {
    #[error(transparent)]
    Store(#[from] hub_store::StoreError),
    #[error(transparent)]
    AccountView(#[from] crate::RebuildAccountViewError),
    #[error(transparent)]
    ProfileCache(#[from] hub_store::ProfileCacheStoreError),
    #[error(transparent)]
    Photo(#[from] crate::profile_photo::ProfilePhotoError),
    #[error("local identity is unavailable")]
    LocalIdentityUnavailable,
    #[error("profile photo is advertised but its verified blob is not available yet")]
    PhotoPending,
}
