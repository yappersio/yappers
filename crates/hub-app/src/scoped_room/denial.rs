//! Kick, ban, unban and leave (ADR 0055 plan slice S31b, owner decision 28):
//! the app half of the Space denials plan slice S31a's reducer folds.
//!
//! [`ScopedRoomUseCases::kick_member`], [`ScopedRoomUseCases::ban_member`]
//! and [`ScopedRoomUseCases::leave_space`] each author one Space-scope
//! denial -- `GRANT_REVOKED` ending the subject's current membership
//! incarnation, `ACCOUNT_BANNED`, or the member's own `MEMBER_LEFT` -- and,
//! in the same atomic batch, one channel cutoff record
//! (`PUBLIC_DENIAL_CUTOFF`) in every channel where the subject holds a
//! writer lane the denial cuts or has authored in the channel's own
//! authority scope. A kick or a ban records only when its author holds
//! `manage_channels`, which the reducer requires of a record's author (only
//! the owner holds `kick` or `ban` today, and it holds every bit); a leave
//! always records, since a leaver states its own chains. Each record is the
//! first operation of the batch in its channel's scope, so it takes this
//! device's next step there and the scope's current heads like any other
//! authored operation, and it is checked against a state that already holds
//! the denial ([`authoring::fetch_state_with`]), the way
//! [`authoring::author_channel_key_epoch_sealed_operations`] checks the
//! sealed keys it chains. A kick or a ban by a `manage_channels` holder
//! also rotates the key of every channel whose current epoch the denial
//! leaves with a device that lost access, each rotation chained after that
//! channel's record when it has one (ADR 0055 plan slice S32; see
//! `super::epoch_rotation`), so nothing written there from then on is
//! readable to the subject.
//! Everything commits in one batch, so this device never holds a denial
//! without the records and rotations it wrote for it -- until a channel's
//! record arrives, every other device keeps the subject's content there
//! pending rather than accepting it.
//! [`ScopedRoomUseCases::unban_member`] authors one `OBSERVED_UNBAN` naming
//! every effective ban of its subject this device has admitted. It restores
//! no membership: the account comes back only through a fresh invite,
//! which founds a new incarnation with new grants and new lanes.
//!
//! # Cutoffs
//!
//! A denial states what its author had admitted, chain by chain: each
//! chain's cutoff is the highest `author_seq` of that chain in this
//! device's durable store. The Space denial lists the subject's Space-scope
//! chains; a channel's record lists the subject's chains in that channel's
//! authority scope and every writer lane under its access grant there of a
//! membership incarnation the denial ends -- an earlier incarnation's lanes
//! stay under the denial that ended them, and leaving them out keeps a
//! record within [`hub_core::limits::ROOM_SCOPED_CHAIN_CUTOFFS`], two chains
//! per device. A chain nothing admitted here is not listed, which cuts it at
//! 0: whatever the subject wrote that this device had not seen loses its
//! permission, and a message stays shown iff it is at or below its lane's
//! cutoff.
//!
//! # Refusals
//!
//! Every refusal is decided from local state before anything is signed, as
//! a typed [`ScopedRoomError`]: a device whose own account is no longer a
//! member ([`ScopedRoomError::NotSpaceMember`], through
//! [`authoring::require_space_member`]); a kick or ban aimed at oneself, a
//! denial of the owner, or an author without the `kick`, `ban` or `unban`
//! bit ([`ScopedRoomError::Rejected`] with the reducer's own reason); a kick
//! of an account that is not a member ([`ScopedRoomError::NotSpaceMember`]
//! naming the subject); a ban of an account already banned
//! ([`ScopedRoomError::AccountBanned`]); and an unban of an account with no
//! effective ban ([`ScopedRoomError::NotBanned`]).

use std::{collections::BTreeMap, sync::PoisonError};

use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::encode_canonical_body,
    ids::{AccountId, DeviceId, RoomChannelId, RoomId, RoomOperationId},
    room_operation::RoomOperationKind,
    room_permissions::RoomPermissions,
    room_scope::RoomScopeIdBody,
    room_scoped_control::{
        DecodedRoomScopedControlAction, RoomObservedUnbanAction, RoomPublicDenialCutoffAction,
        RoomScopedChainCutoff, RoomScopedChainCutoffs, RoomScopedControlAction,
        RoomScopedDenialAction, RoomScopedDenialKind, decode_room_scoped_control_action,
    },
    room_scoped_operation::{
        RoomScopedOperationAuthority, RoomScopedOperationIdBody, RoomScopedOperationUnsigned,
        SignedRoomScopedOperation, derive_room_scoped_operation_id,
    },
    wire::WireVersion,
};
use hub_crypto::DeviceKeyBundle;
use hub_room::{AcceptedRoomAccountAuthority, ScopedRejectReason, ScopedSpaceState};
use hub_store::Store;

use super::{ScopedRoomError, ScopedRoomUseCases, authoring, projection, require_admit};
use crate::StateInvalidationScope;

/// The highest admitted `author_seq` of each chain, keyed exactly as
/// [`RoomScopedChainCutoff::chain`] orders a cutoff list -- the enclosing
/// scope's own chains (`None`) first, then each writer lane by its access
/// grant -- so iterating it yields a canonical list.
type ChainHeads = BTreeMap<(Option<RoomOperationId>, DeviceId, u32), u64>;

impl ScopedRoomUseCases {
    /// Kicks `subject_account_id` (`GRANT_REVOKED` of its current membership
    /// incarnation), with a cutoff record in every channel where it holds a
    /// lane and a new key epoch in every channel it could read -- see the
    /// module doc. Needs `kick`; the owner can never be kicked, nor can an
    /// account that is not currently a member. Returns the kick's own
    /// operation id.
    pub fn kick_member(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        subject_account_id: AccountId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        self.author_denial(
            device,
            room_id,
            RoomScopedDenialKind::GRANT_REVOKED,
            subject_account_id,
            now_ms,
        )
    }

    /// Bans `subject_account_id` (`ACCOUNT_BANNED`): ends its current
    /// membership incarnation, if it has one, with a cutoff record in every
    /// channel where it holds a lane and a new key epoch in every channel it
    /// could read, and refuses it every join -- invite,
    /// join link or approved request -- until an unban observes this ban.
    /// Needs `ban`; the account need not be a member, but the owner can
    /// never be banned and an account already banned is refused
    /// ([`ScopedRoomError::AccountBanned`]). Returns the ban's own operation
    /// id, the one an unban names.
    pub fn ban_member(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        subject_account_id: AccountId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        self.author_denial(
            device,
            room_id,
            RoomScopedDenialKind::ACCOUNT_BANNED,
            subject_account_id,
            now_ms,
        )
    }

    /// Leaves `room_id`'s Space: the local account's own `MEMBER_LEFT`,
    /// ending its current membership incarnation with a cutoff of its own
    /// chains, plus its own record in every channel where it holds a lane --
    /// see the module doc. Needs no permission bit, only a membership to
    /// leave; the owner cannot leave. A leave is not a ban: the account can
    /// join again through a fresh invite. It rotates no key, which the
    /// leaver cannot do: a `manage_channels` holder's device rotates each
    /// channel the leaver could read before it next writes there (ADR 0055
    /// plan slice S32, `super::epoch_rotation`). Returns the leave's own
    /// operation id.
    pub fn leave_space(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let account_id = self.local_account_id()?;
        self.author_denial(
            device,
            room_id,
            RoomScopedDenialKind::MEMBER_LEFT,
            account_id,
            now_ms,
        )
    }

    /// Lifts every effective ban of `subject_account_id` this device has
    /// admitted (`OBSERVED_UNBAN`, naming them in ascending id order). Needs
    /// `unban`; refused with [`ScopedRoomError::NotBanned`] when no ban of
    /// the account is in force here. A ban concurrent with this unban, which
    /// it cannot name, stays in force. Restores no membership: the account
    /// joins again only through an invite, join link or approved request
    /// authored after this unban. Returns the unban's own operation id.
    pub fn unban_member(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        subject_account_id: AccountId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let store = self.app.store();

        let space = authoring::space_scope(room_id);
        let state = authoring::fetch_state(&self.app, room_id, &[space])?;
        authoring::require_space_member(&state, room_id, account_id)?;
        require_bit(
            &state,
            account_id,
            RoomPermissions::UNBAN,
            ScopedRejectReason::UnbanPermissionDenied,
        )?;
        let observed: Vec<RoomOperationId> = state.effective_bans(subject_account_id).collect();
        if observed.is_empty() {
            return Err(ScopedRoomError::NotBanned {
                room_id,
                account_id: subject_account_id,
            });
        }

        let action = RoomObservedUnbanAction {
            version: WireVersion::new(),
            subject_account_id,
            observed_ban_ids: BoundedVec::new(observed)?,
        };
        let control = RoomScopedControlAction::observed_unban(&action)?;
        let unban = sign_next_governance(
            store,
            device,
            space,
            authoring::space_authority(room_id)?,
            &local_authority,
            &control,
            now_ms,
        )?;
        let operation_id = unban.unsigned.operation_id;
        require_admit(&state, &unban)?;

        // An unban changes who may join this Space. The lanes of an
        // incarnation a ban ended stay cut, but a lane no denial ended is
        // held back only while a ban of its author is in force, so every
        // channel is woken -- as for an unban admitted from elsewhere
        // (`admission`'s own invalidations).
        let mut invalidations = vec![StateInvalidationScope::Space { room_id }];
        for channel_id in projection::known_channel_ids(store, room_id)? {
            invalidations.push(StateInvalidationScope::SpaceChannel {
                room_id,
                channel_id,
            });
        }
        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        self.commit_one(room_id, unban, Vec::new(), &authorities, invalidations)?;

        Ok(operation_id)
    }

    /// The shared body of [`Self::kick_member`], [`Self::ban_member`] and
    /// [`Self::leave_space`]: refuses per [`denial_incarnation`], authors the
    /// Space denial, every channel's record for it
    /// ([`Self::author_denial_record`]) and, for a kick or a ban, every
    /// rotation it needs ([`Self::rotate_exposed_channel`]), and commits them
    /// in one batch.
    fn author_denial(
        &self,
        device: &DeviceKeyBundle,
        room_id: RoomId,
        kind: RoomScopedDenialKind,
        subject_account_id: AccountId,
        now_ms: u64,
    ) -> Result<RoomOperationId, ScopedRoomError> {
        let owner = self.room_owner(room_id)?;
        let _guard = owner.lock().unwrap_or_else(PoisonError::into_inner);

        let local_authority = self.local_account_authority(room_id)?;
        let account_id = local_authority.account_id();
        let store = self.app.store();

        let space = authoring::space_scope(room_id);
        let state = authoring::fetch_state(&self.app, room_id, &[space])?;
        authoring::require_space_member(&state, room_id, account_id)?;
        let grant_operation_id =
            denial_incarnation(&state, room_id, kind, account_id, subject_account_id)?;

        let mut space_heads = ChainHeads::new();
        record_chain_heads(
            &mut space_heads,
            &authoring::fetch_scope_operations(store, space)?,
            subject_account_id,
            None,
        );
        let action = RoomScopedDenialAction {
            version: WireVersion::new(),
            kind,
            subject_account_id,
            grant_operation_id,
            cutoffs: chain_cutoffs(space_heads)?,
        };
        let control = RoomScopedControlAction::denial(&action)?;
        let denial = sign_next_governance(
            store,
            device,
            space,
            authoring::space_authority(room_id)?,
            &local_authority,
            &control,
            now_ms,
        )?;
        let denial_operation_id = denial.unsigned.operation_id;
        require_admit(&state, &denial)?;

        // ADR 0055 plan slice S18: the denial changes this Space's own
        // member list, and each record changes what its channel shows; a
        // leave also takes the Space off the leaver's own Space list.
        let mut invalidations = Vec::new();
        if kind == RoomScopedDenialKind::MEMBER_LEFT {
            invalidations.push(StateInvalidationScope::SpaceList);
        }
        invalidations.push(StateInvalidationScope::Space { room_id });
        let manages_channels = state
            .permission_of(account_id)
            .is_some_and(|held| held.contains(RoomPermissions::MANAGE_CHANNELS));
        let records_channels = kind == RoomScopedDenialKind::MEMBER_LEFT || manages_channels;
        // ADR 0055 plan slice S32: a kick or ban by a `manage_channels`
        // holder also rotates, in this same batch, every channel whose
        // current epoch the denial leaves with a device that lost access
        // (see `super::epoch_rotation`); a leave cannot.
        let rotates_channels = kind != RoomScopedDenialKind::MEMBER_LEFT && manages_channels;
        let mut channel_operations = Vec::new();
        let mut rotated_keys = Vec::new();
        if records_channels {
            for channel_id in projection::known_channel_ids(store, room_id)? {
                let mut context = vec![denial.clone()];
                if let Some(record) = self.author_denial_record(
                    device,
                    &local_authority,
                    &denial,
                    subject_account_id,
                    channel_id,
                    now_ms,
                )? {
                    context.push(record);
                    invalidations.push(StateInvalidationScope::SpaceChannel {
                        room_id,
                        channel_id,
                    });
                }
                if rotates_channels
                    && let Some(epoch) = self.rotate_exposed_channel(
                        device,
                        &local_authority,
                        room_id,
                        channel_id,
                        &context,
                        now_ms,
                    )?
                {
                    context.extend(epoch.operations);
                    rotated_keys.push((epoch.epoch_id, epoch.epoch_key));
                }
                // Everything but the denial itself, which leads the batch.
                channel_operations.extend(context.into_iter().skip(1));
            }
        }

        let mut operations = Vec::with_capacity(1 + channel_operations.len());
        operations.push(denial);
        operations.extend(channel_operations);

        let mut authorities = BTreeMap::new();
        authorities.insert((room_id, account_id), local_authority);
        self.commit_operations(room_id, operations, Vec::new(), &authorities, invalidations)?;
        for (epoch_id, epoch_key) in rotated_keys {
            self.app
                .scoped_room_runtime
                .cache_channel_epoch_key(epoch_id, epoch_key);
        }

        Ok(denial_operation_id)
    }

    /// `channel_id`'s cutoff record for `denial` of `subject_account_id`:
    /// the subject's chains in the channel's own authority scope, then every
    /// writer lane under its access grant there of a membership incarnation
    /// the denial ends (see the module doc's "Cutoffs"). `None` when the
    /// subject holds no such grant and never authored in the channel's scope
    /// -- nothing of its that the denial cuts lives there -- or the
    /// channel's founding operation is not admitted here.
    fn author_denial_record(
        &self,
        device: &DeviceKeyBundle,
        author: &AcceptedRoomAccountAuthority,
        denial: &SignedRoomScopedOperation,
        subject_account_id: AccountId,
        channel_id: RoomChannelId,
        now_ms: u64,
    ) -> Result<Option<SignedRoomScopedOperation>, ScopedRoomError> {
        let room_id = denial.unsigned.id_body.scope.room_id;
        let store = self.app.store();
        let space = authoring::space_scope(room_id);
        let channel = authoring::channel_scope(room_id, channel_id);
        let state = authoring::fetch_state_with(
            &self.app,
            room_id,
            &[space, channel],
            std::slice::from_ref(denial),
        )?;
        let Some(ended) = state
            .denial(denial.unsigned.operation_id)
            .map(|effective| &effective.ended)
        else {
            return Ok(None);
        };
        if state.channel(channel_id).is_none() {
            return Ok(None);
        }

        let channel_operations = authoring::fetch_scope_operations(store, channel)?;
        let mut heads = ChainHeads::new();
        record_chain_heads(&mut heads, &channel_operations, subject_account_id, None);
        let mut holds_lane = false;
        for operation in &channel_operations {
            let Ok(DecodedRoomScopedControlAction::ChannelAccessGranted(grant)) =
                decode_room_scoped_control_action(operation)
            else {
                continue;
            };
            let grant_operation_id = operation.unsigned.operation_id;
            // Only the lanes this denial cuts: an earlier incarnation's lane
            // stays under the cutoff of the denial that ended it.
            if grant.subject_account_id != subject_account_id
                || !ended.contains(&grant.subject_membership_operation_id)
                || !state.is_effective(grant_operation_id)
            {
                continue;
            }
            holds_lane = true;
            let lane = authoring::writer_scope(
                room_id,
                channel_id,
                subject_account_id,
                grant_operation_id,
            );
            record_chain_heads(
                &mut heads,
                &authoring::fetch_scope_operations(store, lane)?,
                subject_account_id,
                Some(grant_operation_id),
            );
        }
        if !holds_lane && heads.is_empty() {
            return Ok(None);
        }

        let action = RoomPublicDenialCutoffAction {
            version: WireVersion::new(),
            public_denial_id: denial.unsigned.operation_id,
            subject_account_id,
            cutoffs: chain_cutoffs(heads)?,
        };
        let control = RoomScopedControlAction::public_denial_cutoff(&action)?;
        let record = sign_next_governance(
            store,
            device,
            channel,
            authoring::channel_grant_authority(room_id, channel_id)?,
            author,
            &control,
            now_ms,
        )?;
        require_admit(&state, &record)?;
        Ok(Some(record))
    }
}

/// The membership incarnation a `kind` denial of `subject_account_id` by
/// `author_account_id` names -- the subject's current one for a kick or a
/// leave, none for a ban -- once every refusal the module doc lists for it
/// is ruled out, in the reducer's own order: who may deny whom, then the
/// author's bit, then the subject's standing.
fn denial_incarnation(
    state: &ScopedSpaceState,
    room_id: RoomId,
    kind: RoomScopedDenialKind,
    author_account_id: AccountId,
    subject_account_id: AccountId,
) -> Result<Option<RoomOperationId>, ScopedRoomError> {
    let self_authored = author_account_id == subject_account_id;
    if self_authored != (kind == RoomScopedDenialKind::MEMBER_LEFT) {
        return Err(ScopedRoomError::Rejected(
            ScopedRejectReason::InvalidDenialContext,
        ));
    }
    if state.owner_account_id() == Some(subject_account_id) {
        return Err(ScopedRoomError::Rejected(
            ScopedRejectReason::OwnerCannotBeDenied,
        ));
    }
    let current = || {
        state
            .membership(subject_account_id)
            .map(Some)
            .ok_or(ScopedRoomError::NotSpaceMember {
                room_id,
                account_id: subject_account_id,
            })
    };
    match kind {
        RoomScopedDenialKind::GRANT_REVOKED => {
            require_bit(
                state,
                author_account_id,
                RoomPermissions::KICK,
                ScopedRejectReason::KickPermissionDenied,
            )?;
            current()
        }
        RoomScopedDenialKind::ACCOUNT_BANNED => {
            require_bit(
                state,
                author_account_id,
                RoomPermissions::BAN,
                ScopedRejectReason::BanPermissionDenied,
            )?;
            if state.is_banned(subject_account_id) {
                return Err(ScopedRoomError::AccountBanned {
                    room_id,
                    account_id: subject_account_id,
                });
            }
            Ok(None)
        }
        // A leave: the leaver's own current incarnation, which
        // `authoring::require_space_member` already established it holds.
        _ => current(),
    }
}

/// Refuses with the reducer's own `denied` reason unless `account_id`
/// currently holds `bit`.
fn require_bit(
    state: &ScopedSpaceState,
    account_id: AccountId,
    bit: RoomPermissions,
    denied: ScopedRejectReason,
) -> Result<(), ScopedRoomError> {
    if state
        .permission_of(account_id)
        .is_some_and(|held| held.contains(bit))
    {
        Ok(())
    } else {
        Err(ScopedRoomError::Rejected(denied))
    }
}

/// Records in `heads` the highest `author_seq` of every chain
/// `subject_account_id` authored among `operations` -- one scope's admitted
/// operations -- filed under `writer_grant_operation_id`: `None` for the
/// enclosing scope's own chains, a lane's access grant for a writer lane.
fn record_chain_heads(
    heads: &mut ChainHeads,
    operations: &[SignedRoomScopedOperation],
    subject_account_id: AccountId,
    writer_grant_operation_id: Option<RoomOperationId>,
) {
    for operation in operations {
        let body = &operation.unsigned.id_body;
        if body.author_account_id != subject_account_id {
            continue;
        }
        let head = heads
            .entry((
                writer_grant_operation_id,
                body.author_device_id,
                body.author_device_generation,
            ))
            .or_insert(0);
        *head = (*head).max(body.author_seq);
    }
}

/// `heads` as a cutoff list, strictly ascending by chain. A list that would
/// exceed [`hub_core::limits::ROOM_SCOPED_CHAIN_CUTOFFS`] fails as
/// [`ScopedRoomError::Limit`] rather than dropping a chain, which would cut
/// it at 0.
fn chain_cutoffs(heads: ChainHeads) -> Result<RoomScopedChainCutoffs, ScopedRoomError> {
    Ok(BoundedVec::new(
        heads
            .into_iter()
            .map(
                |((writer_grant_operation_id, device_id, device_generation), author_seq)| {
                    RoomScopedChainCutoff {
                        writer_grant_operation_id,
                        device_id,
                        device_generation,
                        author_seq,
                    }
                },
            )
            .collect(),
    )?)
}

/// Builds and signs one `GOVERNANCE` operation carrying `control` as
/// `device`'s next step in `scope`, naming the scope's other current heads
/// as causal parents -- the shape every authoring method in [`super`]
/// builds inline for its own single operation.
fn sign_next_governance(
    store: &Store,
    device: &DeviceKeyBundle,
    scope: RoomScopeIdBody,
    authority: RoomScopedOperationAuthority,
    author: &AcceptedRoomAccountAuthority,
    control: &RoomScopedControlAction,
    now_ms: u64,
) -> Result<SignedRoomScopedOperation, ScopedRoomError> {
    let account_id = author.account_id();
    let (author_seq, previous) = authoring::next_author_step(
        store,
        scope,
        account_id,
        device.device_id(),
        device.generation(),
    )?;
    let causal_parents = authoring::causal_parents_excluding(store, scope, previous)?;
    let id_body = RoomScopedOperationIdBody {
        version: WireVersion::new(),
        scope,
        author_account_id: account_id,
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: author.current_manifest().manifest_id,
        author_seq,
        previous_operation_id: previous,
        causal_parents,
        authority,
        created_at_ms: now_ms,
        operation_kind: RoomOperationKind::GOVERNANCE,
        operation_body: BoundedBytes::new(encode_canonical_body(control)?)?,
    };
    let operation_id = derive_room_scoped_operation_id(&id_body)?;
    Ok(
        device.sign_room_scoped_operation(RoomScopedOperationUnsigned {
            version: WireVersion::new(),
            operation_id,
            id_body,
        })?,
    )
}
