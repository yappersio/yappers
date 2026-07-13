//! Product-facing account projection built from validated local state.

use hub_core::{
    ids::{AccountId, FriendRequestId},
    view::ProfileView,
    wire::ContactState,
};
use hub_store::{AccountViewCheckpointStoreError, ProfileCacheStoreError, StoreError};

use crate::{HubApp, LocalHubCardError};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountProjection {
    pub profile: Option<AccountProfile>,
    pub friend_code: Option<String>,
    pub contacts: Vec<AccountContact>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountProfile {
    pub display_name: String,
    pub about: Option<String>,
    pub status: Option<String>,
    pub has_avatar: bool,
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountPeerProfile {
    pub display_name: String,
    pub about: Option<String>,
    pub status: Option<String>,
    pub has_avatar: bool,
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountContact {
    pub account_id: AccountId,
    pub state: AccountContactState,
    pub request_id: Option<FriendRequestId>,
    pub profile: Option<AccountPeerProfile>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountContactState {
    Pending,
    Ignored,
    Accepted,
    Blocked,
}

impl HubApp {
    pub fn project_account(
        &self,
        account_id: AccountId,
        now_ms: u64,
    ) -> Result<AccountProjection, AccountProjectionError> {
        let identity = self
            .store()
            .local_identity()?
            .ok_or(AccountProjectionError::LocalIdentityUnavailable)?;
        if identity.account_id() != account_id {
            return Err(AccountProjectionError::AccountMismatch);
        }
        let checkpoint = self
            .store()
            .account_views()
            .load_current_checkpoint(account_id)?;
        let Some(checkpoint) = checkpoint else {
            return Ok(AccountProjection {
                profile: None,
                friend_code: self
                    .prepared_local_hub_card(now_ms)?
                    .map(|prepared| prepared.friend_code().encode()),
                contacts: Vec::new(),
            });
        };

        let profile = checkpoint
            .snapshot
            .id_body
            .profile
            .as_ref()
            .map(account_profile);
        let contacts = checkpoint
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .map(|contact| {
                let state = contact_state(contact.state)?;
                let profile = if state == AccountContactState::Accepted {
                    self.store()
                        .profile_cache()
                        .get(account_id, contact.peer_account)?
                        .map(account_peer_profile)
                } else {
                    None
                };
                Ok(AccountContact {
                    account_id: contact.peer_account,
                    state,
                    request_id: contact.request_id,
                    profile,
                })
            })
            .collect::<Result<Vec<_>, AccountProjectionError>>()?;

        Ok(AccountProjection {
            profile,
            friend_code: self
                .prepared_local_hub_card(now_ms)?
                .map(|prepared| prepared.friend_code().encode()),
            contacts,
        })
    }
}

fn account_profile(profile: &ProfileView) -> AccountProfile {
    AccountProfile {
        display_name: profile.display_name.as_str().to_owned(),
        about: profile
            .about
            .as_ref()
            .map(|value| value.as_str().to_owned()),
        status: profile
            .status
            .as_ref()
            .map(|value| value.as_str().to_owned()),
        has_avatar: profile.small_avatar.is_some(),
        revision: profile.revision,
    }
}

fn account_peer_profile(snapshot: hub_store::ProfileCacheSnapshot) -> AccountPeerProfile {
    let profile = &snapshot.card().unsigned;
    AccountPeerProfile {
        display_name: profile.display_name.as_str().to_owned(),
        about: profile
            .about
            .as_ref()
            .map(|value| value.as_str().to_owned()),
        status: profile
            .status
            .as_ref()
            .map(|value| value.as_str().to_owned()),
        has_avatar: profile.small_avatar.is_some(),
        revision: profile.profile_revision,
    }
}

fn contact_state(state: ContactState) -> Result<AccountContactState, AccountProjectionError> {
    if state == ContactState::PENDING {
        Ok(AccountContactState::Pending)
    } else if state == ContactState::IGNORED {
        Ok(AccountContactState::Ignored)
    } else if state == ContactState::ACCEPTED {
        Ok(AccountContactState::Accepted)
    } else if state == ContactState::BLOCKED {
        Ok(AccountContactState::Blocked)
    } else {
        Err(AccountProjectionError::InvalidContactState)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AccountProjectionError {
    #[error("local identity is unavailable")]
    LocalIdentityUnavailable,
    #[error("account is not the active local account")]
    AccountMismatch,
    #[error("local store is unavailable")]
    Store(#[from] StoreError),
    #[error("account view is unavailable")]
    AccountView(#[from] AccountViewCheckpointStoreError),
    #[error("profile cache is unavailable")]
    ProfileCache(#[from] ProfileCacheStoreError),
    #[error("local friend code is unavailable")]
    FriendCode(#[from] LocalHubCardError),
    #[error("contact state is invalid")]
    InvalidContactState,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_every_closed_contact_state() {
        assert_eq!(
            contact_state(ContactState::PENDING).unwrap(),
            AccountContactState::Pending
        );
        assert_eq!(
            contact_state(ContactState::IGNORED).unwrap(),
            AccountContactState::Ignored
        );
        assert_eq!(
            contact_state(ContactState::ACCEPTED).unwrap(),
            AccountContactState::Accepted
        );
        assert_eq!(
            contact_state(ContactState::BLOCKED).unwrap(),
            AccountContactState::Blocked
        );
    }
}
