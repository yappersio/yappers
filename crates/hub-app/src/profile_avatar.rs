//! Test round 1, T9: the small profile photo (`hub_core::profile_avatar`) of
//! any account this device knows, from what it already holds -- nothing is
//! fetched:
//!
//! - the local account's, from its own profile;
//! - an accepted contact's, from the profile card it sent
//!   (`crate::profile_publication`);
//! - a fellow member's of a Space, from its member card
//!   (`crate::scoped_room`'s member profiles).
//!
//! A contact that shares a Space is known by both cards; the newer profile
//! revision wins, so a photo removed reads as removed wherever the removal
//! arrived first. Bytes that are no small avatar read as none.

use std::sync::Arc;

use hub_core::{
    domain::ProfileSmallAvatar, ids::AccountId, profile_avatar::inspect_small_avatar,
    wire::ContactState,
};

use crate::HubApp;

impl HubApp {
    /// `account_id`'s small profile photo as this device holds it now (see
    /// the module doc); `None` when it holds none.
    pub fn profile_avatar(
        self: &Arc<Self>,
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
            return Ok(view
                .profile
                .and_then(|profile| profile.small_avatar)
                .filter(is_small_avatar));
        }
        let accepted = view.contacts.as_slice().iter().any(|contact| {
            contact.peer_account == account_id && contact.state == ContactState::ACCEPTED
        });
        // The newest profile revision known, with its photo or none.
        let mut newest: Option<(u64, Option<ProfileSmallAvatar>)> = None;
        if accepted
            && let Some(snapshot) = self
                .store()
                .profile_cache()
                .get(local_account, account_id)?
        {
            let card = &snapshot.card().unsigned;
            newest = Some((card.profile_revision, card.small_avatar.clone()));
        }
        if let Some((revision, avatar)) = self.scoped_rooms().member_avatar(account_id)
            && newest.as_ref().is_none_or(|(known, _)| revision > *known)
        {
            newest = Some((revision, avatar));
        }
        Ok(newest
            .and_then(|(_, avatar)| avatar)
            .filter(is_small_avatar))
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
    #[error("local identity is unavailable")]
    LocalIdentityUnavailable,
}
