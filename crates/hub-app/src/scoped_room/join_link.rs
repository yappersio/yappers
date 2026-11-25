//! Join links as governance records (6e E1; ADR 0055 plan slice S25b2,
//! owner decision 23): creating a [`crate::ScopedJoinLink`] from a running
//! account, listing a Space's links and revoking one. The text codec itself
//! (`crate::scoped_join_link`) is a pure, no-network encode/decode; this
//! module authors the `JOIN_LINK_CREATED` and `JOIN_LINK_REVOKED` records and
//! keeps each link's key. Redeeming a link (dialing it, asking to join) and
//! admitting through one are `join.rs`'s and `session_runtime.rs`'s jobs.
//!
//! **A link's key.** Creating a link draws a fresh key, whose public half
//! the record names. Its seed is sealed to this device's own key and kept
//! here only (`hub_store::OwnRoomLinkKey`, schema 121), so this device can
//! show the link again; it never enters a record, and no other device -- a
//! sibling included -- can show it. The row is written before the record is
//! committed and removed when that commit fails, and a later write under
//! the room's lock drops the rows of links that admit nobody any more, so a
//! room keeps at most [`ROOM_JOIN_LINKS_ACTIVE`] of them.
//!
//! **Who may.** Creating needs `invite`, as approving a request does, and a
//! policy other than `INVITE_ONLY` (owner decision 23: switching back to
//! invite-only closes every link at once); at most
//! [`ROOM_JOIN_LINKS_ACTIVE`] links admit at once. A link's creator, or any
//! member holding `invite`, revokes it. The room's governance judges both
//! records, as it judges every invite minted through a link.

use std::{collections::BTreeMap, sync::PoisonError};

use hub_core::{
    ids::{AccountId, RoomId, RoomOperationId},
    limits::ROOM_JOIN_LINKS_ACTIVE,
    room_join_link::{
        RoomJoinLinkCreatedAction, RoomJoinLinkCreatedExt, RoomJoinLinkRevokedAction,
    },
    room_permissions::RoomPermissions,
    room_scoped_control::{RoomScopedControlAction, RoomScopedJoinPolicy},
    wire::WireVersion,
};
use hub_crypto::{
    DeviceKeyBundle, OsEntropy, RoomJoinLinkKey, RoomJoinLinkSeal, RoomJoinLinkSealScope,
    open_join_link_key, seal_join_link_key,
};
use hub_room::GovernanceState;
use hub_store::{OwnRoomLinkKey, OwnRoomLinkKeyError};

use crate::{ScopedJoinLink, StateInvalidationScope};

use super::{
    ScopedEndpointHint, ScopedEndpointHintError, ScopedRoomError, ScopedRoomUseCases, authoring,
    channel_settings, governance,
};

/// Whether `room_id`'s state here knows the join link `link_operation_id`
/// and shows it no longer admits -- revoked, expired, used up or its creator
/// without `invite` -- as of `now_ms`: what ends a Space code standing for it
/// (`crate::short_codes`). A link the state does not know (yet), or a Space
/// whose state cannot be read, is not closed.
pub(crate) fn join_link_closed(
    app: &crate::HubApp,
    room_id: RoomId,
    link_operation_id: RoomOperationId,
    now_ms: u64,
) -> bool {
    governance::state(app, room_id).is_ok_and(|state| {
        state.join_link(link_operation_id).is_some()
            && !state.join_link_admits(link_operation_id, now_ms)
    })
}

/// The extension region a new link record carries. A product link carries
/// none; a swarm probe may set the mirror role through the test-only switch.
#[cfg(feature = "swarm-hooks")]
fn join_link_created_ext() -> RoomJoinLinkCreatedExt {
    RoomJoinLinkCreatedExt {
        mirror_role: crate::swarm_hooks::join_link_mirror_role(),
        ..Default::default()
    }
}

/// The use cases' own typed refusal.
#[derive(Debug, thiserror::Error)]
pub enum ScopedJoinLinkCreateError {
    #[error(transparent)]
    Room(#[from] ScopedRoomError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error(transparent)]
    Keys(#[from] OwnRoomLinkKeyError),
    /// The local account does not currently hold [`RoomPermissions::INVITE`]
    /// -- the same standing approving a stored request needs. Folds a
    /// non-member (who holds no permission bits at all) into this refusal.
    #[error("room {room_id:?} account {account_id:?} lacks the invite permission")]
    InvitePermissionDenied {
        room_id: RoomId,
        account_id: AccountId,
    },
    /// The Space's join policy is `INVITE_ONLY`: a link would admit nobody
    /// (owner decision 23).
    #[error("room {room_id:?} join policy is invite-only")]
    PolicyIsInviteOnly { room_id: RoomId },
    /// [`ROOM_JOIN_LINKS_ACTIVE`] links of the Space admit already.
    #[error("room {room_id:?} has the most active join links it may")]
    TooManyLinks { room_id: RoomId },
    /// The link names no effective link of the Space, or this device holds
    /// no key of it: only the device that created a link shows its text.
    #[error("room {room_id:?} holds no join link {link_operation_id:?} this device can show")]
    UnknownLink {
        room_id: RoomId,
        link_operation_id: RoomOperationId,
    },
    /// ADR 0055 plan slice S17b: the device's own running endpoint has no
    /// address a link could carry (see
    /// [`ScopedEndpointHint::from_endpoint_addr`]). Raised by the caller
    /// while it resolves the hint it hands these use cases, never by them.
    #[error("the local endpoint has no shareable address: {0}")]
    EndpointHint(#[from] ScopedEndpointHintError),
}

/// What a new join link allows (6e E1): how long it admits, `None` for
/// ever; how many joins, `None` for no limit; and whether each join waits
/// for a member holding `invite` to approve it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopedJoinLinkOptions {
    pub expires_in_ms: Option<u64>,
    pub max_uses: Option<u16>,
    pub requires_approval: bool,
}

/// One effective join link of a Space, as a member holding `invite` sees it
/// (6e E1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScopedJoinLinkSummary {
    pub link_operation_id: RoomOperationId,
    pub creator_account_id: AccountId,
    pub created_at_ms: u64,
    pub expires_at_ms: Option<u64>,
    pub max_uses: Option<u16>,
    pub uses: u32,
    pub requires_approval: bool,
    /// Whether it admits one more join now: unexpired, a use left, its
    /// creator holding `invite`.
    pub admits: bool,
    /// Whether this device holds its key, and so can show its text.
    pub own: bool,
}

impl ScopedRoomUseCases {
    /// Creates a join link of `room_id` with `options` (see the module doc),
    /// naming `issuer_endpoint_hint` -- the caller's own running endpoint's
    /// dialable address (ADR 0055 plan slice S17b) -- as the device to dial.
    pub fn create_join_link(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        options: ScopedJoinLinkOptions,
        issuer_endpoint_hint: ScopedEndpointHint,
        now_ms: u64,
    ) -> Result<ScopedJoinLink, ScopedJoinLinkCreateError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let state = governance::state(&self.app, room_id)?;
        channel_settings::require_live_space(&state)?;
        if state.join_policy() == RoomScopedJoinPolicy::INVITE_ONLY
            && state.space_kind() != Some(hub_core::room_scoped_control::SpaceKind::GROUP)
        {
            return Err(ScopedJoinLinkCreateError::PolicyIsInviteOnly { room_id });
        }
        require_invite(&state, room_id, account_id)?;
        self.require_member_capacity(&state)?;
        let active = state
            .join_links()
            .filter(|link| state.join_link_admits(link.operation_id, now_ms))
            .count();
        self.drop_stale_link_keys(&state, room_id, now_ms)?;
        let own_keys = self.app.store().own_room_link_keys(room_id)?.len();
        if active >= ROOM_JOIN_LINKS_ACTIVE || own_keys >= ROOM_JOIN_LINKS_ACTIVE {
            return Err(ScopedJoinLinkCreateError::TooManyLinks { room_id });
        }

        let key = RoomJoinLinkKey::generate(&mut OsEntropy)?;
        let action = RoomJoinLinkCreatedAction {
            version: WireVersion::new(),
            link_key: key.public_key(),
            expires_at_ms: options
                .expires_in_ms
                .map(|expires_in_ms| now_ms.saturating_add(expires_in_ms)),
            max_uses: options.max_uses,
            requires_approval: options.requires_approval,
            ext: {
                #[cfg(feature = "swarm-hooks")]
                {
                    join_link_created_ext()
                }
                #[cfg(not(feature = "swarm-hooks"))]
                {
                    RoomJoinLinkCreatedExt::default()
                }
            },
        };
        let control = RoomScopedControlAction::join_link_created(&action)?;
        let space = authoring::space_scope(room_id);
        let sign = if state.space_kind() == Some(hub_core::room_scoped_control::SpaceKind::GROUP) {
            governance::sign_group_request
        } else {
            governance::sign
        };
        let signed = sign(
            &self.app,
            device,
            space,
            &local_authority,
            &control,
            &[],
            now_ms,
        )?;
        let link_operation_id = signed.unsigned.operation_id;
        let scope = RoomJoinLinkSealScope {
            owner: account_id,
            room_id,
            link_operation_id,
            link_key: key.public_key(),
        };
        let seal = seal_join_link_key(device, &scope, &key, &mut OsEntropy)?;
        let store = self.app.store();
        store.put_own_room_link_key(
            room_id,
            link_operation_id,
            &OwnRoomLinkKey {
                owner: account_id,
                device_id: device.device_id(),
                device_generation: device.generation(),
                link_key: key.public_key(),
                encapsulated_key: seal.encapsulated_key,
                ciphertext: seal.ciphertext,
            },
        )?;
        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        if let Err(error) = self.commit_one(
            room_id,
            signed,
            Vec::new(),
            &authorities,
            vec![StateInvalidationScope::Space { room_id }],
        ) {
            // A key without its record is never shown: drop it with the
            // commit that failed.
            let _ = store.remove_own_room_link_key(room_id, link_operation_id);
            return Err(error.into());
        }
        Ok(ScopedJoinLink::new(
            room_id,
            link_operation_id,
            key,
            issuer_endpoint_hint,
        ))
    }

    /// The text of `room_id`'s join link `link_operation_id`, naming
    /// `issuer_endpoint_hint` as the device to dial: only for a link this
    /// device created and that still admits.
    pub fn join_link(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        link_operation_id: RoomOperationId,
        issuer_endpoint_hint: ScopedEndpointHint,
        now_ms: u64,
    ) -> Result<ScopedJoinLink, ScopedJoinLinkCreateError> {
        let unknown = ScopedJoinLinkCreateError::UnknownLink {
            room_id,
            link_operation_id,
        };
        let state = governance::state(&self.app, room_id)?;
        let Some(link) = state.join_link(link_operation_id) else {
            return Err(unknown);
        };
        if !state.join_link_admits(link_operation_id, now_ms) {
            return Err(unknown);
        }
        let group = state.space_kind() == Some(hub_core::room_scoped_control::SpaceKind::GROUP);
        if group {
            authoring::require_space_member(&state, room_id, self.local_account_id()?)?;
        }
        let (sealed_under, kept) = match self
            .app
            .store()
            .own_room_link_key(room_id, link_operation_id)?
        {
            Some(kept) => (link_operation_id, kept),
            None if group => self
                .app
                .store()
                .own_room_link_keys(room_id)?
                .into_iter()
                .find(|(_, kept)| kept.link_key == link.link_key)
                .ok_or_else(|| ScopedJoinLinkCreateError::UnknownLink {
                    room_id,
                    link_operation_id,
                })?,
            None => return Err(unknown),
        };
        if kept.device_id != device.device_id()
            || kept.device_generation != device.generation()
            || kept.link_key != link.link_key
        {
            return Err(unknown);
        }
        let scope = RoomJoinLinkSealScope {
            owner: kept.owner,
            room_id,
            link_operation_id: sealed_under,
            link_key: link.link_key,
        };
        let seal = RoomJoinLinkSeal {
            encapsulated_key: kept.encapsulated_key,
            ciphertext: kept.ciphertext,
        };
        let key = open_join_link_key(device, &scope, &seal)?;
        Ok(ScopedJoinLink::new(
            room_id,
            link_operation_id,
            key,
            issuer_endpoint_hint,
        ))
    }

    /// Every effective, unrevoked join link of `room_id`, newest first, as
    /// of `now_ms`. Requires the local account to hold
    /// [`RoomPermissions::INVITE`]: a member who may not invite has no
    /// standing to see the Space's links.
    pub fn join_links(
        &self,
        room_id: RoomId,
        now_ms: u64,
    ) -> Result<Vec<ScopedJoinLinkSummary>, ScopedJoinLinkCreateError> {
        let account_id = self.local_account_id()?;
        let state = governance::state(&self.app, room_id)?;
        require_invite(&state, room_id, account_id)?;
        let own = self.app.store().own_room_link_keys(room_id)?;
        let group = state.space_kind() == Some(hub_core::room_scoped_control::SpaceKind::GROUP);
        let mut links: Vec<ScopedJoinLinkSummary> = state
            .join_links()
            .filter(|link| !state.join_link_revoked(link.operation_id))
            .filter(|link| {
                !group
                    || state.owner_account_id() == Some(account_id)
                    || state.is_admin(account_id)
                    || own.iter().any(|(_, key)| key.link_key == link.link_key)
            })
            .map(|link| ScopedJoinLinkSummary {
                link_operation_id: link.operation_id,
                creator_account_id: link.creator_account_id,
                created_at_ms: link.created_at_ms,
                expires_at_ms: link.expires_at_ms,
                max_uses: link.max_uses,
                uses: state.join_link_uses(link.operation_id),
                requires_approval: link.requires_approval,
                admits: state.join_link_admits(link.operation_id, now_ms),
                own: own.iter().any(|(id, key)| {
                    *id == link.operation_id || (group && key.link_key == link.link_key)
                }),
            })
            .collect();
        links.sort_by_key(|link| std::cmp::Reverse((link.created_at_ms, link.link_operation_id)));
        Ok(links)
    }

    /// Harness only: what the evaluator holds for one join link -- whether its
    /// record names a mirror role and whether it still admits.
    #[cfg(feature = "swarm-hooks")]
    pub fn swarm_join_link_state(
        &self,
        room_id: RoomId,
        link_operation_id: RoomOperationId,
        now_ms: u64,
    ) -> Result<serde_json::Value, ScopedRoomError> {
        let state = governance::state(&self.app, room_id)?;
        let link = state.join_link(link_operation_id);
        Ok(serde_json::json!({
            "known": link.is_some(),
            "mirrorRole": link
                .and_then(|link| link.mirror_role)
                .map(|role| data_encoding::HEXLOWER.encode(role.as_bytes())),
            "admits": state.join_link_admits(link_operation_id, now_ms),
        }))
    }

    /// Revokes `room_id`'s join link `link_operation_id`
    /// (`JOIN_LINK_REVOKED`): no invite minted through it after this has
    /// effect, on any device. This device's key of it goes too.
    pub fn revoke_join_link(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        link_operation_id: RoomOperationId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedJoinLinkCreateError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let state = governance::state(&self.app, room_id)?;
        authoring::require_space_member(&state, room_id, account_id)?;
        let pending=state.group_pending_approvals().any(|(id,record)|id==link_operation_id
            &&matches!(hub_core::room_scoped_control::decode_room_scoped_control_action(record),Ok(hub_core::room_scoped_control::DecodedRoomScopedControlAction::JoinLinkCreated(_))));
        if state.join_link(link_operation_id).is_none() && !pending {
            return Err(ScopedJoinLinkCreateError::UnknownLink {
                room_id,
                link_operation_id,
            });
        }
        let action = RoomJoinLinkRevokedAction {
            version: WireVersion::new(),
            link_operation_id,
            ext: Default::default(),
        };
        let control = RoomScopedControlAction::join_link_revoked(&action)?;
        let signed = governance::sign(
            &self.app,
            device,
            authoring::space_scope(room_id),
            &local_authority,
            &control,
            &[],
            now_ms,
        )?;
        let operation_id = signed.unsigned.operation_id;
        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        self.commit_one(
            room_id,
            signed,
            Vec::new(),
            &authorities,
            vec![StateInvalidationScope::Space { room_id }],
        )?;
        self.app
            .store()
            .remove_own_room_link_key(room_id, link_operation_id)?;
        Ok(operation_id)
    }

    /// Drops this device's keys of `room_id`'s links that admit nobody any
    /// more -- revoked, expired, used up, or never committed -- so the room
    /// keeps a key per active link at most. Called under the room's lock.
    fn drop_stale_link_keys(
        &self,
        state: &GovernanceState,
        room_id: RoomId,
        now_ms: u64,
    ) -> Result<(), ScopedJoinLinkCreateError> {
        let store = self.app.store();
        for (link, row) in store.own_room_link_keys(room_id)? {
            let pending=state.group_pending_approvals().any(|(id,record)|id==link
                &&state.permission_of(record.unsigned.id_body.author_account_id).is_some_and(|mask|mask.contains(RoomPermissions::INVITE))
                && matches!(hub_core::room_scoped_control::decode_room_scoped_control_action(record),Ok(hub_core::room_scoped_control::DecodedRoomScopedControlAction::JoinLinkCreated(action)) if action.expires_at_ms.is_none_or(|expiry|expiry>now_ms)));
            let approved = state.space_kind()
                == Some(hub_core::room_scoped_control::SpaceKind::GROUP)
                && state.join_links().any(|publication| {
                    publication.link_key == row.link_key
                        && state.join_link_admits(publication.operation_id, now_ms)
                });
            if !state.join_link_admits(link, now_ms) && !pending && !approved {
                store.remove_own_room_link_key(room_id, link)?;
            }
        }
        Ok(())
    }
}

fn require_invite(
    state: &GovernanceState,
    room_id: RoomId,
    account_id: AccountId,
) -> Result<(), ScopedJoinLinkCreateError> {
    match state.permission_of(account_id) {
        Some(permissions) if permissions.contains(RoomPermissions::INVITE) => Ok(()),
        _ => Err(ScopedJoinLinkCreateError::InvitePermissionDenied {
            room_id,
            account_id,
        }),
    }
}
