//! Product-facing account projection built from validated local state.

use hub_core::{
    codec::decode_canonical_body,
    ids::{AccountId, DeviceId, FriendRequestId, ManifestId},
    relationship::RelationshipContactRequested,
    view::{ContactView, ProfileView},
    wire::{ContactState, RelationshipEventKind},
};
use hub_store::{
    AccountViewCheckpointStoreError, CurrentAccountProjectionSource, ProfileCacheStoreError,
    RelationshipStoreError, StoreError,
};

use crate::{
    AccountDeviceList, DeviceAuthorityStatus, DeviceManagementError, HubApp, LocalHubCardError,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountProjection {
    pub manifest_id: Option<ManifestId>,
    pub profile: Option<AccountProfile>,
    pub friend_code: Option<String>,
    pub contacts: Vec<AccountContact>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadyAccountProjection {
    pub account: AccountProjection,
    pub devices: AccountDeviceList,
    /// SW-17: the active devices of other machines this device has no sign of since their
    /// authorization (see [`HubApp::unseen_devices`]).
    pub unseen_devices: Vec<(DeviceId, u32)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountProfile {
    pub display_name: String,
    pub about: Option<String>,
    pub status: Option<String>,
    pub has_avatar: bool,
    /// C25: the built-in backdrop key the profile names as its banner.
    pub banner: Option<String>,
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountPeerProfile {
    pub display_name: String,
    pub about: Option<String>,
    pub status: Option<String>,
    pub has_avatar: bool,
    /// C25: the built-in backdrop key the contact's signed card names as its banner.
    pub banner: Option<String>,
    pub revision: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountContact {
    pub account_id: AccountId,
    pub state: AccountContactState,
    pub request_id: Option<FriendRequestId>,
    pub profile: Option<AccountPeerProfile>,
    pub can_accept: bool,
    pub can_ignore: bool,
    pub can_block: bool,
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
        let checkpoint = self.current_projection_source(account_id)?.checkpoint;
        self.project_account_from_checkpoint(account_id, now_ms, checkpoint)
    }

    pub fn project_ready_account(
        &self,
        account_id: AccountId,
        now_ms: u64,
    ) -> Result<ReadyAccountProjection, AccountProjectionError> {
        let identity = self
            .store()
            .local_identity()?
            .ok_or(AccountProjectionError::LocalIdentityUnavailable)?;
        if identity.account_id() != account_id {
            return Err(AccountProjectionError::AccountMismatch);
        }
        let source = self.current_projection_source(account_id)?;
        let devices = self
            .devices()
            .list_from_projection_source(
                identity,
                &source.governance_frontier,
                &source.governance_operations,
            )
            .map_err(|error| AccountProjectionError::Device(Box::new(error)))?;
        let unseen_devices = self.unseen_devices(&identity, &devices, source.checkpoint.as_ref());
        let account =
            self.project_account_from_checkpoint(account_id, now_ms, source.checkpoint)?;
        if account
            .manifest_id
            .is_some_and(|manifest_id| manifest_id != devices.manifest_id)
        {
            return Err(AccountProjectionError::ProjectionSourceMismatch);
        }
        Ok(ReadyAccountProjection {
            account,
            devices,
            unseen_devices,
        })
    }

    /// SW-17: the active devices of other machines this device has no sign of: nothing they
    /// wrote reached the account view, no account document was ever synced with them here, and
    /// in this run they never contacted this device holding their credentials (the bootstrap or
    /// recovery acknowledgement of their pairing, a catalog this device served them, an account
    /// sync with them; `last_successful_device_contact_at`). A device whose pairing never
    /// finished shows none of these. The run's contacts are RAM facts: the app keeps "seen
    /// once" across restarts itself (the desktop's device book).
    ///
    /// Only this device's own evidence: a device that only ever met another device of the
    /// account, and never wrote, is unseen here. Without an account view nothing is reported.
    pub fn unseen_devices(
        &self,
        identity: &hub_store::LocalIdentity,
        devices: &AccountDeviceList,
        checkpoint: Option<&hub_core::account_view::AccountViewCheckpoint>,
    ) -> Vec<(DeviceId, u32)> {
        let Some(checkpoint) = checkpoint else {
            return Vec::new();
        };
        let account_id = devices.account_id;
        let account_documents = checkpoint
            .frontier
            .documents
            .as_slice()
            .iter()
            .filter(|entry| entry.descriptor.account.is_some())
            .map(|entry| entry.document_id)
            .collect::<Vec<_>>();
        let snapshot = &checkpoint.snapshot.id_body;
        let wrote = |device_id: DeviceId, device_generation: u32| {
            snapshot.source_heads.as_slice().iter().any(|head| {
                head.device_id == device_id && head.device_generation == device_generation
            }) || snapshot.relationship_heads.as_slice().iter().any(|head| {
                head.event_account == account_id
                    && head.device_id == device_id
                    && head.device_generation == device_generation
            })
        };
        devices
            .devices
            .iter()
            .filter(|device| device.status == DeviceAuthorityStatus::Active && !device.is_local)
            .filter(|device| !wrote(device.device_id, device.device_generation))
            .filter(|device| {
                self.last_successful_device_contact_at(
                    account_id,
                    identity.device_id(),
                    identity.device_generation(),
                    device.device_id,
                    device.device_generation,
                )
                .is_none()
            })
            .filter(|device| {
                match self.store().documents().synced_with_peer(
                    account_id,
                    device.device_id,
                    device.device_generation,
                    &account_documents,
                ) {
                    Ok(synced) => !synced,
                    // Unknown is not unseen: the mark asks for evidence of absence.
                    Err(error) => {
                        tracing::debug!(?error, "account projection: device sync state unread");
                        false
                    }
                }
            })
            .map(|device| (device.device_id, device.device_generation))
            .collect()
    }

    /// Plan slice S47: the projection source with the account view as it
    /// stands now. A stored view goes stale whenever a peer's governance is
    /// stored -- every Space session's handshake stores one -- and a stale
    /// view projects as no profile and no contacts, so the view is brought
    /// current (`HubApp::current_account_view`, one shared rebuild however
    /// many readers ask) and the source read again. A view that cannot be
    /// rebuilt, as before the account's first one, leaves the source as it
    /// was.
    /// C25: the banner of the profile the view selected (`HubApp::profile_banner`). It projects
    /// as the default while it cannot be read, as a view that cannot be rebuilt projects as it was.
    fn projected_banner(&self, account_id: AccountId, profile: &ProfileView) -> Option<String> {
        match self.profile_banner(account_id, profile.operation_id) {
            Ok(banner) => banner.flatten().map(|key| key.as_str().to_owned()),
            Err(error) => {
                tracing::debug!(
                    ?error,
                    "account projection: the profile banner is unavailable"
                );
                None
            }
        }
    }

    fn current_projection_source(
        &self,
        account_id: AccountId,
    ) -> Result<CurrentAccountProjectionSource, AccountProjectionError> {
        let source = self
            .store()
            .account_views()
            .load_current_projection_source(account_id)?;
        if source.checkpoint.is_some() {
            return Ok(source);
        }
        match self.current_account_view(account_id) {
            Ok(_) => Ok(self
                .store()
                .account_views()
                .load_current_projection_source(account_id)?),
            Err(error) => {
                tracing::debug!(
                    ?error,
                    "account projection: the account view did not rebuild"
                );
                Ok(source)
            }
        }
    }

    fn project_account_from_checkpoint(
        &self,
        account_id: AccountId,
        now_ms: u64,
        checkpoint: Option<hub_core::account_view::AccountViewCheckpoint>,
    ) -> Result<AccountProjection, AccountProjectionError> {
        let Some(checkpoint) = checkpoint else {
            return Ok(AccountProjection {
                manifest_id: None,
                profile: None,
                friend_code: self
                    .prepared_local_hub_card(now_ms)?
                    .map(|prepared| prepared.friend_code().encode()),
                contacts: Vec::new(),
            });
        };

        let profile = checkpoint.snapshot.id_body.profile.as_ref().map(|profile| {
            let has_avatar = profile.small_avatar.is_some()
                || self
                    .profile_avatar_reference_for_operation(account_id, profile.operation_id)
                    .ok()
                    .flatten()
                    .flatten()
                    .is_some();
            account_profile(
                profile,
                self.projected_banner(account_id, profile),
                has_avatar,
            )
        });
        let mut contacts = checkpoint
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
                    request_profile(self, account_id, contact)?
                };
                let eligibility = contact_action_eligibility(account_id, contact, state);
                Ok(AccountContact {
                    account_id: contact.peer_account,
                    state,
                    request_id: contact.request_id,
                    profile,
                    can_accept: eligibility.can_accept,
                    can_ignore: eligibility.can_ignore,
                    can_block: eligibility.can_block,
                })
            })
            .collect::<Result<Vec<_>, AccountProjectionError>>()?;
        // P-NO-CAPS D2: an account blocked with nothing else between the two holds no contact
        // entry, only its row of the block index; it is listed blocked, with no request and
        // no profile.
        for peer_account in self.store().account_blocks(account_id)?.into_keys() {
            if contacts
                .iter()
                .all(|contact| contact.account_id != peer_account)
            {
                contacts.push(AccountContact {
                    account_id: peer_account,
                    state: AccountContactState::Blocked,
                    request_id: None,
                    profile: None,
                    can_accept: false,
                    can_ignore: false,
                    can_block: false,
                });
            }
        }
        contacts.sort_by_key(|contact| contact.account_id);

        Ok(AccountProjection {
            manifest_id: Some(checkpoint.snapshot.id_body.manifest.manifest_id),
            profile,
            friend_code: self
                .prepared_local_hub_card(now_ms)?
                .map(|prepared| prepared.friend_code().encode()),
            contacts,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ContactActionEligibility {
    can_accept: bool,
    can_ignore: bool,
    can_block: bool,
}

fn contact_action_eligibility(
    local_account: AccountId,
    contact: &ContactView,
    state: AccountContactState,
) -> ContactActionEligibility {
    let is_incoming_pending = state == AccountContactState::Pending
        && contact.request_id.is_some()
        && contact
            .requested
            .as_ref()
            .is_some_and(|requested| requested.event_account == contact.peer_account);
    ContactActionEligibility {
        can_accept: is_incoming_pending,
        can_ignore: is_incoming_pending,
        can_block: state != AccountContactState::Blocked && contact.peer_account != local_account,
    }
}

fn account_profile(
    profile: &ProfileView,
    banner: Option<String>,
    has_avatar: bool,
) -> AccountProfile {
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
        has_avatar,
        banner,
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
        has_avatar: profile.small_avatar.is_some() || profile.ext.small_avatar_ref.is_some(),
        banner: profile
            .ext
            .banner
            .as_ref()
            .map(|key| key.as_str().to_owned()),
        revision: Some(profile.profile_revision),
    }
}

fn request_profile(
    app: &HubApp,
    local_account: AccountId,
    contact: &ContactView,
) -> Result<Option<AccountPeerProfile>, AccountProjectionError> {
    let Some(requested) = contact
        .requested
        .as_ref()
        .filter(|requested| requested.event_account == contact.peer_account)
    else {
        return Ok(None);
    };
    let event = app
        .store()
        .relationships()
        .load_event(local_account, requested.event_id)?
        .ok_or(AccountProjectionError::RequestPreviewUnavailable)?;
    if event.unsigned.id_body.event_kind != RelationshipEventKind::CONTACT_REQUESTED
        || event.unsigned.id_body.account_id != contact.peer_account
        || event.unsigned.id_body.peer_account != local_account
    {
        return Err(AccountProjectionError::RequestPreviewInvalid);
    }
    let preview = decode_canonical_body::<RelationshipContactRequested>(
        event.unsigned.id_body.event_body.as_slice(),
    )
    .map_err(|_| AccountProjectionError::RequestPreviewInvalid)?;
    if Some(preview.request_id) != contact.request_id || preview.peer_account != local_account {
        return Err(AccountProjectionError::RequestPreviewInvalid);
    }
    Ok(Some(AccountPeerProfile {
        display_name: preview.display_name.as_str().to_owned(),
        about: None,
        status: None,
        // Presence is signed, but the avatar bytes are not durable yet.
        has_avatar: false,
        banner: None,
        revision: None,
    }))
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
    #[error("relationship store is unavailable")]
    Relationship(#[from] RelationshipStoreError),
    #[error("local friend code is unavailable")]
    FriendCode(#[from] LocalHubCardError),
    #[error("device projection is unavailable")]
    Device(Box<DeviceManagementError>),
    #[error("account and device projection source does not match")]
    ProjectionSourceMismatch,
    #[error("contact state is invalid")]
    InvalidContactState,
    #[error("signed request preview is unavailable")]
    RequestPreviewUnavailable,
    #[error("signed request preview is invalid")]
    RequestPreviewInvalid,
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        ids::RelationshipEventId,
        view::{
            RelationshipEventProvenance, RelationshipFreezeGovernanceIds,
            RelationshipGovernanceHeads,
        },
        wire::WireVersion,
    };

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

    #[test]
    fn exposes_actions_only_for_canonical_incoming_pending_requests() {
        let local = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([2; 32]);
        let mut contact = contact_view(peer, Some(peer), ContactState::PENDING);
        assert_eq!(
            contact_action_eligibility(local, &contact, AccountContactState::Pending),
            ContactActionEligibility {
                can_accept: true,
                can_ignore: true,
                can_block: true,
            }
        );

        contact.requested.as_mut().unwrap().event_account = local;
        assert_eq!(
            contact_action_eligibility(local, &contact, AccountContactState::Pending),
            ContactActionEligibility {
                can_accept: false,
                can_ignore: false,
                can_block: true,
            }
        );
        assert_eq!(
            contact_action_eligibility(local, &contact, AccountContactState::Blocked),
            ContactActionEligibility {
                can_accept: false,
                can_ignore: false,
                can_block: false,
            }
        );
    }

    #[test]
    fn missing_request_identity_fails_pending_actions_closed() {
        let local = AccountId::from_bytes([1; 32]);
        let peer = AccountId::from_bytes([2; 32]);
        let contact = contact_view(peer, Some(peer), ContactState::PENDING);
        let contact = ContactView {
            request_id: None,
            ..contact
        };
        assert_eq!(
            contact_action_eligibility(local, &contact, AccountContactState::Pending),
            ContactActionEligibility {
                can_accept: false,
                can_ignore: false,
                can_block: true,
            }
        );
    }

    fn contact_view(
        peer_account: AccountId,
        request_author: Option<AccountId>,
        state: ContactState,
    ) -> ContactView {
        ContactView {
            version: WireVersion::new(),
            peer_account,
            state,
            request_id: Some(FriendRequestId::from_bytes([3; 16])),
            requested: request_author.map(|event_account| RelationshipEventProvenance {
                version: WireVersion::new(),
                event_id: RelationshipEventId::from_bytes([4; 32]),
                event_account,
                author_manifest_id: ManifestId::from_bytes([5; 32]),
                governance_heads: RelationshipGovernanceHeads::new(Vec::new()).unwrap(),
                freeze_governance_ids: RelationshipFreezeGovernanceIds::new(Vec::new()).unwrap(),
            }),
            accepted: None,
            private_policy_operation_id: None,
        }
    }
}
