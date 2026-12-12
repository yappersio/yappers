//! Product-facing account projection built from validated local state.

use hub_core::{
    ids::{AccountId, FriendRequestId, ManifestId},
    view::{ContactView, ProfileView},
    wire::ContactState,
};
use hub_store::{
    AccountViewCheckpointStoreError, CurrentAccountProjectionSource, ProfileCacheStoreError,
    RelationshipStoreError, StoreError,
};

use std::{
    collections::BTreeMap,
    sync::{Arc, PoisonError},
};

use crate::{AccountDeviceList, DeviceManagementError, HubApp, ShortCodeUseError};

/// Per account, the last source with a view a projection read from ([`HubApp::project_account`]):
/// it serves while the account view can be neither rebuilt nor folded.
pub(crate) type LastProjectionSources = BTreeMap<AccountId, Arc<CurrentAccountProjectionSource>>;

#[cfg(test)]
thread_local! {
    /// Test-only: a stale view on this thread can be neither rebuilt nor folded.
    pub(crate) static FAIL_PROJECTION_VIEWS: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

/// Its `Debug` hides the friend code: a code is a bearer secret.
#[derive(Clone, PartialEq, Eq)]
pub struct AccountProjection {
    pub manifest_id: Option<ManifestId>,
    pub profile: Option<AccountProfile>,
    pub friend_code: Option<String>,
    pub contacts: Vec<AccountContact>,
}

impl std::fmt::Debug for AccountProjection {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AccountProjection")
            .field("manifest_id", &self.manifest_id)
            .field("profile", &self.profile)
            .field(
                "friend_code",
                &self.friend_code.as_ref().map(|_| "[REDACTED]"),
            )
            .field("contacts", &self.contacts)
            .finish()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadyAccountProjection {
    pub account: AccountProjection,
    pub devices: AccountDeviceList,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountProfile {
    pub display_name: String,
    pub about: Option<String>,
    pub status: Option<String>,
    pub has_avatar: bool,
    /// R4-C-02: the hash of the photo `has_avatar` names, so a view keys its
    /// read by the photo itself: two concurrent edits can share a revision.
    pub photo_hash: Option<[u8; 32]>,
    /// C25: the built-in backdrop key the profile names as its banner.
    pub banner: Option<String>,
    /// The account declares itself automated (a bot).
    pub automated: bool,
    /// An AI model operates the bot (docs/design/bot-mcp.md 5.8).
    pub ai_operated: bool,
    pub revision: u64,
    /// Whether friends may send this account ephemeral pokes.
    pub accepts_pokes: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountPeerProfile {
    pub display_name: String,
    pub about: Option<String>,
    pub status: Option<String>,
    pub has_avatar: bool,
    /// R4-C-02: the hash of the card's photo; `None` without one, and for a
    /// pending request's preview.
    pub photo_hash: Option<[u8; 32]>,
    /// C25: the built-in backdrop key the contact's signed card names as its banner.
    pub banner: Option<String>,
    /// The contact's signed card declares the account automated (a bot).
    pub automated: bool,
    /// The contact's signed card declares the bot AI-operated (docs/design/bot-mcp.md 5.8).
    pub ai_operated: bool,
    pub revision: Option<u64>,
    /// Whether the contact's signed card says it accepts pokes.
    pub accepts_pokes: bool,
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
    Restoring,
    Pending,
    Ignored,
    Accepted,
    Blocked,
}

impl HubApp {
    pub fn project_account(
        &self,
        account_id: AccountId,
        _now_ms: u64,
    ) -> Result<AccountProjection, AccountProjectionError> {
        let identity = self
            .store()
            .local_identity()?
            .ok_or(AccountProjectionError::LocalIdentityUnavailable)?;
        if identity.account_id() != account_id {
            return Err(AccountProjectionError::AccountMismatch);
        }
        let source = self.current_projection_source(account_id)?;
        self.project_account_from_source(account_id, &source)
    }

    pub fn project_ready_account(
        &self,
        account_id: AccountId,
        _now_ms: u64,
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
        let account = self.project_account_from_source(account_id, &source)?;
        if account
            .manifest_id
            .is_some_and(|manifest_id| manifest_id != devices.manifest_id)
        {
            return Err(AccountProjectionError::ProjectionSourceMismatch);
        }
        Ok(ReadyAccountProjection { account, devices })
    }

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

    /// Plan slice S47: the projection source with the account view as it stands now. Every write
    /// of the account's evidence drops the stored view, so a read after one brings the view
    /// current (`HubApp::current_account_view`, one shared rebuild however many readers ask)
    /// and reads the source again. A ready account is never projected without its view (0.0.1
    /// test #117: a snapshot without the profile and the contacts sent the app back to
    /// onboarding):
    ///
    /// - a rebuild fails on a race, not on the evidence: a relationship publication in flight
    ///   refuses every ordinary rebuild until its own view is published (`PublicationInFlight`,
    ///   SW-23), and evidence written while a rebuild publishes beats it on every attempt
    ///   (`CandidateChanged`). The view is then folded from the complete current evidence for
    ///   reading, as the Space directory reads it, publishing nothing;
    /// - a view that rebuilt, but that a later write dropped before this read, still serves while
    ///   the governance it was built at is the current one;
    /// - when neither works, the last source this app projected from serves. With none, no view
    ///   was ever had here -- a new account before its first one, a restored account before its
    ///   evidence arrives -- and the source projects as it is, without one, as before.
    fn current_projection_source(
        &self,
        account_id: AccountId,
    ) -> Result<Arc<CurrentAccountProjectionSource>, AccountProjectionError> {
        let source = self
            .store()
            .account_views()
            .load_current_projection_source(account_id)?;
        let rebuilt = if source.view.is_some() || source.checkpoint.is_some() {
            Some(source)
        } else {
            self.rebuilt_projection_source(account_id)?
        };
        let mut last = self
            .last_projection_sources
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match rebuilt {
            Some(source) => {
                let source = Arc::new(source);
                last.insert(account_id, self.projection_fallback(&source)?);
                Ok(source)
            }
            None => {
                let served = last.get(&account_id).cloned();
                tracing::warn!(
                    served_last = served.is_some(),
                    "account projection: the account view is unavailable"
                );
                match served {
                    Some(served) => Ok(served),
                    None => Ok(Arc::new(
                        self.store()
                            .account_views()
                            .load_current_projection_source(account_id)?,
                    )),
                }
            }
        }
    }

    /// The source the fallback map keeps: a projection reads a checkpoint shape, so the row view
    /// is materialized once and dropped. Retaining the row view would pin the fold's peer map and
    /// make every later one-row publication copy every entry.
    fn projection_fallback(
        &self,
        source: &CurrentAccountProjectionSource,
    ) -> Result<Arc<CurrentAccountProjectionSource>, AccountProjectionError> {
        let Some(view) = source.view.as_ref() else {
            return Ok(Arc::new(source.clone()));
        };
        let checkpoint = view
            .materialize_checkpoint()
            .map_err(AccountProjectionError::Store)?;
        Ok(Arc::new(CurrentAccountProjectionSource {
            view: None,
            checkpoint: Some(Arc::new(checkpoint)),
            governance_frontier: source.governance_frontier.clone(),
            governance_operations: source.governance_operations.clone(),
        }))
    }

    /// [`Self::current_projection_source`] once the stored view went stale: the rebuilt view, the
    /// view read without publishing, or `None` when neither could be had.
    fn rebuilt_projection_source(
        &self,
        account_id: AccountId,
    ) -> Result<Option<CurrentAccountProjectionSource>, AccountProjectionError> {
        #[cfg(test)]
        if FAIL_PROJECTION_VIEWS.get() {
            return Ok(None);
        }
        match self.current_view(account_id) {
            Ok(view) => {
                let source = self
                    .store()
                    .account_views()
                    .load_current_projection_source(account_id)?;
                if source.view.is_some() {
                    return Ok(Some(source));
                }
                if view.header().governance_heads.as_slice() == source.governance_frontier {
                    return Ok(Some(CurrentAccountProjectionSource {
                        view: Some((*view).clone()),
                        checkpoint: None,
                        ..source
                    }));
                }
            }
            Err(error) => tracing::debug!(
                ?error,
                publication_in_flight = error.publication_in_flight(),
                "account projection: the account view did not rebuild; reading it unpublished"
            ),
        }
        match crate::account_view_publication::read_account_view_unpublished(self, account_id) {
            Ok(view) => {
                let source = self
                    .store()
                    .account_views()
                    .load_current_projection_source(account_id)?;
                if view.header().governance_heads.as_slice() != source.governance_frontier {
                    tracing::debug!(
                        "account projection: the governance moved under the read; it reads again"
                    );
                    return Ok(None);
                }
                Ok(Some(CurrentAccountProjectionSource {
                    view: Some(view),
                    checkpoint: None,
                    ..source
                }))
            }
            Err(error) => {
                tracing::warn!(
                    ?error,
                    "account projection: the account view did not read without publishing"
                );
                Ok(None)
            }
        }
    }

    /// Projects the current source, preferring the row view over a read-only checkpoint.
    pub(crate) fn project_account_from_source(
        &self,
        account_id: AccountId,
        source: &CurrentAccountProjectionSource,
    ) -> Result<AccountProjection, AccountProjectionError> {
        match (&source.view, &source.checkpoint) {
            (Some(view), _) => self.project_account_from_parts(
                account_id,
                view.profile(),
                Some(view.manifest().manifest_id),
                view.contacts(),
            ),
            (None, Some(checkpoint)) => self.project_account_from_parts(
                account_id,
                checkpoint.snapshot.id_body.profile.as_ref(),
                Some(checkpoint.snapshot.id_body.manifest.manifest_id),
                checkpoint.snapshot.id_body.contacts.as_slice().iter(),
            ),
            (None, None) => self.project_account_from_parts(account_id, None, None, [].iter()),
        }
    }

    pub(crate) fn project_account_from_checkpoint(
        &self,
        account_id: AccountId,
        _now_ms: u64,
        checkpoint: Option<&hub_core::account_view::AccountViewCheckpoint>,
    ) -> Result<AccountProjection, AccountProjectionError> {
        let Some(checkpoint) = checkpoint else {
            return self.project_account_from_parts(account_id, None, None, [].iter());
        };
        self.project_account_from_parts(
            account_id,
            checkpoint.snapshot.id_body.profile.as_ref(),
            Some(checkpoint.snapshot.id_body.manifest.manifest_id),
            checkpoint.snapshot.id_body.contacts.as_slice().iter(),
        )
    }

    fn project_account_from_parts<'a>(
        &self,
        account_id: AccountId,
        view_profile: Option<&'a ProfileView>,
        manifest_id: Option<ManifestId>,
        view_contacts: impl Iterator<Item = &'a ContactView>,
    ) -> Result<AccountProjection, AccountProjectionError> {
        if manifest_id.is_none() {
            return Ok(AccountProjection {
                manifest_id: None,
                profile: None,
                friend_code: self
                    .short_codes()
                    .current_permanent_friend_code()?
                    .map(|code| code.encode()),
                contacts: Vec::new(),
            });
        }

        let contacts = view_contacts.collect::<Vec<_>>();
        let profile = view_profile.map(|profile| {
            let avatar = self
                .profile_avatar_reference_for_operation(account_id, profile.operation_id)
                .ok()
                .flatten()
                .flatten();
            account_profile(
                profile,
                self.projected_banner(account_id, profile),
                avatar.map(|reference| reference.hash.into_bytes()),
                self.profile_automated(account_id, profile.operation_id)
                    .ok()
                    .flatten()
                    .unwrap_or(false),
                self.profile_accepts_pokes(account_id, profile.operation_id)
                    .ok()
                    .flatten()
                    .unwrap_or(false),
                self.profile_ai_operated(account_id, profile.operation_id)
                    .ok()
                    .flatten()
                    .unwrap_or(false),
            )
        });
        // G7-02: every accepted contact's card in one read, not one checkpoint load each.
        let mut accepted_profiles = self.store().profile_cache().get_many(
            account_id,
            contacts
                .iter()
                .copied()
                .filter(|contact| contact.state == ContactState::ACCEPTED)
                .map(|contact| contact.peer_account),
        )?;
        let mut last_known = self
            .store()
            .contact_last_known_names(account_id)?
            .into_iter()
            .map(|(peer, display_name)| (peer, last_known_profile(display_name)))
            .collect::<std::collections::BTreeMap<_, _>>();
        let named = last_known.keys().copied().collect::<Vec<_>>();
        let contacts = contacts
            .iter()
            .copied()
            .map(|contact| {
                let state = contact_state(contact.state)?;
                let profile = if state == AccountContactState::Accepted {
                    match accepted_profiles.remove(&contact.peer_account) {
                        Some(card) => Some(account_peer_profile(card)),
                        // #181/#200: until the friend's signed card arrives, the name it sent
                        // in its request, else the one the restored backup carried.
                        None => request_profile(self, account_id, contact)
                            .unwrap_or_else(|error| {
                                // A display fallback: the contact lists all the same, as with
                                // an unreadable banner.
                                tracing::debug!(
                                    ?error,
                                    "account projection: an accepted contact's request name is unavailable"
                                );
                                None
                            })
                            .or_else(|| last_known.remove(&contact.peer_account)),
                    }
                } else if state == AccountContactState::Pending
                    && contact.requested.as_ref().is_some_and(|request| request.event_account == account_id)
                {
                    last_known.remove(&contact.peer_account)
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
            .map(|contact| contact.map(|contact| (contact.account_id, contact)))
            .collect::<Result<std::collections::BTreeMap<_, _>, AccountProjectionError>>()?;
        // P-NO-CAPS D2: an account blocked with nothing else between the two holds no contact
        // entry, only its row of the block index; it is listed blocked, with no request and
        // no profile.
        let mut contacts = merge_blocks(
            contacts,
            self.store().account_blocks(account_id)?.into_keys(),
        );
        // BKP-03: an ignore a restored backup carried stays in force without its old request:
        // the account lists ignored, and its new request inside the ignore's cooldown is filed
        // with it (the friend re-sync then ignores that request itself).
        let now = self
            .message_clock()
            .now_ms(hub_core::time::unix_now_ms_saturating());
        for (peer, ignored_at) in self.store().restored_ignores(account_id)? {
            match contacts.get_mut(&peer) {
                Some(contact) => {
                    if contact.can_ignore
                        && now
                            < ignored_at.saturating_add(
                                hub_viewbase::relationship_projection::IGNORE_COOLDOWN_MS,
                            )
                    {
                        contact.state = AccountContactState::Ignored;
                        contact.can_ignore = false;
                    }
                }
                None => {
                    contacts.insert(
                        peer,
                        AccountContact {
                            account_id: peer,
                            state: AccountContactState::Ignored,
                            request_id: None,
                            profile: last_known.remove(&peer),
                            can_accept: false,
                            can_ignore: false,
                            can_block: true,
                        },
                    );
                }
            }
        }
        for pending in self.store().pending_backup_friends(
            account_id,
            None,
            hub_core::limits::MAX_RELATIONSHIP_PEERS,
        )? {
            if let Some(contact) = contacts.get_mut(&pending.contact.peer_account) {
                if contact.state == AccountContactState::Pending
                    && !contact.can_accept
                    && pending.contact.state == ContactState::ACCEPTED
                {
                    contact.state = AccountContactState::Restoring;
                    if contact.profile.is_none() {
                        contact.profile = last_known.remove(&pending.contact.peer_account);
                    }
                }
            } else {
                contacts.insert(
                    pending.contact.peer_account,
                    AccountContact {
                        account_id: pending.contact.peer_account,
                        state: AccountContactState::Restoring,
                        request_id: None,
                        profile: last_known.remove(&pending.contact.peer_account),
                        can_accept: false,
                        can_ignore: false,
                        can_block: true,
                    },
                );
            }
        }
        // #181: a name kept for someone no longer a friend -- removed, blocked -- goes with
        // the friendship; an ignored account keeps it for its row (BKP-03).
        let gone = named
            .into_iter()
            .filter(|peer| {
                !contacts.get(peer).is_some_and(|contact| {
                    matches!(
                        contact.state,
                        AccountContactState::Accepted
                            | AccountContactState::Restoring
                            | AccountContactState::Pending
                            | AccountContactState::Ignored
                    )
                })
            })
            .collect::<Vec<_>>();
        if !gone.is_empty() {
            self.store()
                .forget_contact_last_known_names(account_id, &gone)?;
        }
        let contacts = contacts.into_values().collect();

        Ok(AccountProjection {
            manifest_id,
            profile,
            friend_code: self
                .short_codes()
                .current_permanent_friend_code()?
                .map(|code| code.encode()),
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
    let is_incoming = contact.request_id.is_some()
        && contact
            .requested
            .as_ref()
            .is_some_and(|requested| requested.event_account == contact.peer_account);
    let is_incoming_pending = state == AccountContactState::Pending && is_incoming;
    ContactActionEligibility {
        // Test 0.0.1 #62: an ignored request can still be accepted from the Ignored list.
        can_accept: is_incoming_pending || (state == AccountContactState::Ignored && is_incoming),
        can_ignore: is_incoming_pending,
        can_block: state != AccountContactState::Blocked && contact.peer_account != local_account,
    }
}

fn account_profile(
    profile: &ProfileView,
    banner: Option<String>,
    photo_hash: Option<[u8; 32]>,
    automated: bool,
    accepts_pokes: bool,
    ai_operated: bool,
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
        has_avatar: photo_hash.is_some(),
        photo_hash,
        banner,
        automated,
        ai_operated,
        revision: profile.revision,
        accepts_pokes,
    }
}

/// #181: a friend's last known name, kept from a restored backup until its signed card
/// arrives; it carries nothing else.
fn last_known_profile(display_name: String) -> AccountPeerProfile {
    AccountPeerProfile {
        display_name,
        about: None,
        status: None,
        has_avatar: false,
        photo_hash: None,
        banner: None,
        automated: false,
        ai_operated: false,
        revision: None,
        accepts_pokes: false,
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
        has_avatar: profile.ext.small_avatar_ref.is_some(),
        photo_hash: profile
            .ext
            .small_avatar_ref
            .map(|reference| reference.hash.into_bytes()),
        banner: profile
            .ext
            .banner
            .as_ref()
            .map(|key| key.as_str().to_owned()),
        automated: profile.ext.automated == Some(true),
        ai_operated: profile.ext.ai_operated == Some(true),
        revision: Some(profile.profile_revision),
        accepts_pokes: profile.ext.accepts_pokes.unwrap_or(false),
    }
}

mod request;
use request::request_profile;

fn merge_blocks(
    mut contacts: std::collections::BTreeMap<AccountId, AccountContact>,
    blocks: impl IntoIterator<Item = AccountId>,
) -> std::collections::BTreeMap<AccountId, AccountContact> {
    for peer_account in blocks {
        contacts
            .entry(peer_account)
            .or_insert_with(|| AccountContact {
                account_id: peer_account,
                state: AccountContactState::Blocked,
                request_id: None,
                profile: None,
                can_accept: false,
                can_ignore: false,
                can_block: false,
            });
    }
    contacts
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
    FriendCode(#[from] ShortCodeUseError),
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
mod tests;
