use super::*;

open_u16_registry!(
    /// Immutable product category, required in the signed identity preimage.
    /// Open: a later kind reads as unknown, so its genesis is "update the app",
    /// not a malformed operation.
    SpaceKind {
        SPACE = 1,
        GROUP = 2,
    }
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupChannelSeeds {
    pub text_nonce: [u8; 32],
    pub voice_nonce: [u8; 32],
}

/// Immutable Space identity. Derived from the creator's account, device and
/// device generation plus a random nonce, so no other account can squat it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomScopedGenesisIdBody {
    pub version: WireVersion,
    pub space_kind: SpaceKind,
    pub group_channels: Option<GroupChannelSeeds>,
    pub creator_account_id: AccountId,
    pub creator_device_id: DeviceId,
    pub creator_device_generation: u32,
    pub nonce: [u8; 32],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupRestriction {
    StructureFixed,
    RolesFixed,
    SettingsInvalid,
    InviteRequired,
}

impl RoomScopedGenesisIdBody {
    /// Kind constraints only. Callers must validate signatures, dependencies and membership first.
    pub fn group_restriction(
        &self,
        operation: &SignedRoomScopedOperation,
        action: &DecodedRoomScopedControlAction,
    ) -> Option<GroupRestriction> {
        use DecodedRoomScopedControlAction as A;
        if self.space_kind != SpaceKind::GROUP {
            return None;
        }
        let body = &operation.unsigned.id_body;
        match action {
            A::ChannelCreated(created) => {
                let allowed = body.author_account_id == self.creator_account_id
                    && body.scope.channel_id.is_some_and(|channel| {
                        self.group_channel_type(body.scope.room_id, channel)
                            == Some(created.channel_type)
                    });
                (!allowed).then_some(GroupRestriction::StructureFixed)
            }
            // Preserve the existing ordinary founding self/everyone access sequence.
            A::ChannelAccessGranted(grant) => {
                let grantee_ok = match grant.grantee {
                    RoomChannelAccessGrantee::Member { account_id, .. } => {
                        account_id == self.creator_account_id && body.author_seq == 2
                    }
                    RoomChannelAccessGrantee::Everyone => body.author_seq == 3,
                    _ => false,
                };
                let allowed = body.author_account_id == self.creator_account_id
                    && grantee_ok
                    && grant.mode == RoomChannelAccessMode::READ_WRITE
                    && body.scope.channel_id.is_some_and(|channel| {
                        self.group_channel_type(body.scope.room_id, channel)
                            .is_some()
                    });
                (!allowed).then_some(GroupRestriction::StructureFixed)
            }
            A::ChannelUpdated(_)
            | A::ChannelArchived(_)
            | A::ChannelPlacementSet(_)
            | A::ChannelAppSet(_)
            | A::CategoryCreated(_)
            | A::CategoryUpdated(_)
            | A::CategoryArchived(_)
            | A::ChannelAccessRevoked(_)
            | A::ChannelPermissionOverrideSet(_) => Some(GroupRestriction::StructureFixed),
            A::RoleDefined(_)
            | A::RoleUpdated(_)
            | A::RoleDeleted(_)
            | A::RoleAssigned(_)
            | A::RoleUnassigned(_) => Some(GroupRestriction::RolesFixed),
            A::SpaceEveryonePermissionsSet(set) if !set.permissions.is_group_member_mask() => {
                Some(GroupRestriction::SettingsInvalid)
            }
            A::SpaceJoinPolicySet(set) if set.policy == RoomScopedJoinPolicy::OPEN => {
                Some(GroupRestriction::InviteRequired)
            }
            _ => None,
        }
    }

    pub fn group_channel_type(
        &self,
        room: RoomId,
        channel: RoomChannelId,
    ) -> Option<RoomChannelType> {
        let slots = self.group_channels?;
        for (nonce, kind) in [
            (slots.text_nonce, RoomChannelType::TEXT),
            (slots.voice_nonce, RoomChannelType::VOICE),
        ] {
            let body = RoomChannelIdBody {
                version: self.version,
                room_id: room,
                nonce,
            };
            if derive_room_channel_id(&body).ok() == Some(channel) {
                return Some(kind);
            }
        }
        None
    }
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if !self.space_kind.is_known() {
            return Err(RoomScopedControlShapeError::UnknownKind(
                self.space_kind.code(),
            ));
        }
        match (self.space_kind, self.group_channels) {
            (SpaceKind::SPACE, None) => {}
            (SpaceKind::GROUP, Some(slots))
                if slots.text_nonce != [0; 32]
                    && slots.voice_nonce != [0; 32]
                    && slots.text_nonce != slots.voice_nonce => {}
            _ => return Err(RoomScopedControlShapeError::InvalidGenesis),
        }
        if self.creator_account_id.as_bytes() == &[0; 32]
            || self.creator_device_id.as_bytes() == &[0; 32]
            || self.creator_device_generation == 0
            || self.nonce == [0; 32]
        {
            return Err(RoomScopedControlShapeError::InvalidGenesis);
        }
        Ok(())
    }
}

/// Domain-separated so the derived room ID cannot collide with the retired
/// unscoped room identity space (`hub.room-id.v1`, one of
/// [`crate::domains::RESERVED_DOMAINS`]).
pub fn derive_room_scoped_room_id(
    body: &RoomScopedGenesisIdBody,
) -> Result<RoomId, CanonicalWireError> {
    Ok(RoomId::from_bytes(blake3::derive_key(
        IdentifierDomain::RoomScopedRoomId.as_str(),
        &encode_canonical_body(body)?,
    )))
}

/// The Space's founding record. This payload alone proves only a well-formed
/// identity; its context checker binds it to the exact genesis operation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSpaceCreatedAction {
    pub version: WireVersion,
    pub kind: RoomSpaceCreatedKind,
    pub genesis: RoomScopedGenesisIdBody,
    pub name: RoomName,
    /// Owner-only actions (`appoint_admin`, `transfer_ownership`) have no bit
    /// in `RoomPermissions`, so this mask cannot misassign them.
    pub default_member_permissions: RoomPermissions,
    pub ext: OpaqueExtensions,
}

impl RoomSpaceCreatedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        self.kind.known()?;
        self.genesis.validate_shape()?;
        if self.genesis.space_kind == SpaceKind::GROUP
            && !self.default_member_permissions.is_group_member_mask()
        {
            return Err(RoomScopedControlShapeError::InvalidGenesis);
        }
        // A group may go unnamed: readers show its members' names instead.
        let name = self.name.as_str();
        let unnamed = name.is_empty() && self.genesis.space_kind != SpaceKind::GROUP;
        if unnamed || name.trim() != name || name.chars().any(char::is_control) {
            return Err(RoomScopedControlShapeError::InvalidDisplayName);
        }
        Ok(())
    }
}

extensions! {
    /// A channel's founding extension region. Its one field marks the hidden,
    /// members-only expressions channel a Space sticker pack lives in. Even:
    /// an older client sees an ordinary text channel.
    pub struct RoomChannelCreatedExt {
        2 => expressions: (),
    }
}

/// The channel's founding record; its context checker binds it to a fresh
/// channel-authority scope carrying no existing channel proof. Its
/// `channel_type` is the channel's for good: no other operation carries one.
/// `icon`, `None` for none, is the icon shown before its name, which a
/// [`RoomChannelUpdatedAction`] may change or clear.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomChannelCreatedAction {
    pub version: WireVersion,
    pub kind: RoomChannelCreatedKind,
    pub channel_type: RoomChannelType,
    pub channel: RoomChannelIdBody,
    pub name: RoomChannelName,
    pub icon: Option<RoomIconId>,
    pub ext: RoomChannelCreatedExt,
}

impl RoomChannelCreatedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        self.kind.known()?;
        self.channel_type.known()?;
        RoomChannelIdBody::validate_shape(self.channel)
            .map_err(|_| RoomScopedControlShapeError::InvalidChannel)?;
        let name = self.name.as_str();
        if name.is_empty() || name.trim() != name || name.chars().any(char::is_control) {
            return Err(RoomScopedControlShapeError::InvalidDisplayName);
        }
        if let Some(icon) = &self.icon {
            icon.validate_shape()?;
        }
        Ok(())
    }
}

/// A category's founding record (ADR 0055 plan slice S20). Lives in
/// `SPACE_GOVERNANCE`, not a scope of its own -- a category is Space-wide
/// organisation, not something that gates visibility the way a channel
/// does, so it needs no dedicated authority scope. `category` reuses the
/// existing `RoomCategoryIdBody`/`derive_room_category_id` (the pre-scoped
/// category system's own identity, `crates::room_category`) exactly as
/// `CHANNEL_CREATED` already reuses `RoomChannelIdBody`: both are `{version,
/// room_id, nonce}`, and a category identity has no reason to be derived
/// any differently than a channel identity is. `order_key` places the new
/// category among its Space siblings; see `hub_core::fractional_index` for
/// why a fractional key replaces the legacy category system's integer
/// position.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomCategoryCreatedAction {
    pub version: WireVersion,
    pub kind: RoomCategoryCreatedKind,
    pub category: RoomCategoryIdBody,
    pub name: RoomChannelName,
    pub order_key: OrderKey,
    pub ext: OpaqueExtensions,
}

impl RoomCategoryCreatedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        self.kind.known()?;
        RoomCategoryIdBody::validate_shape(self.category)
            .map_err(|_| RoomScopedControlShapeError::InvalidCategory)?;
        let name = self.name.as_str();
        if name.is_empty() || name.trim() != name || name.chars().any(char::is_control) {
            return Err(RoomScopedControlShapeError::InvalidDisplayName);
        }
        self.order_key
            .validate_shape()
            .map_err(|_| RoomScopedControlShapeError::InvalidOrderKey)?;
        Ok(())
    }
}

/// Renames a category and/or moves it among its Space siblings (ADR 0055
/// plan slice S20). At least one of `name`/`order_key` must be present --
/// an update that changes nothing is not a meaningful operation -- and
/// unlike `CREATED` there is no id body to re-derive: `category_id` is an
/// opaque reference the reducer resolves against its own admitted state,
/// exactly as a channel access grant references a channel by id rather than
/// by a re-derivable body. Concurrent updates to the same category fold
/// deterministically by plain last-write overwrite in
/// `hub_room::reduce_scoped_space`'s own canonical operation order -- see
/// that reducer's module documentation and `ScopedSpaceCategory` for the
/// exact rule.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomCategoryUpdatedAction {
    pub version: WireVersion,
    pub category_id: RoomCategoryId,
    pub name: Option<RoomChannelName>,
    pub order_key: Option<OrderKey>,
    pub ext: OpaqueExtensions,
}

impl RoomCategoryUpdatedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.category_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        if self.name.is_none() && self.order_key.is_none() {
            return Err(RoomScopedControlShapeError::EmptyCategoryUpdate);
        }
        if let Some(name) = &self.name {
            let name = name.as_str();
            if name.is_empty() || name.trim() != name || name.chars().any(char::is_control) {
                return Err(RoomScopedControlShapeError::InvalidDisplayName);
            }
        }
        if let Some(order_key) = &self.order_key {
            order_key
                .validate_shape()
                .map_err(|_| RoomScopedControlShapeError::InvalidOrderKey)?;
        }
        Ok(())
    }
}

/// Archives a category (ADR 0055 plan slice S20). Terminal: nothing
/// resurrects an archived category, and archiving carries no effect on any
/// channel's placement (`hub_room::ScopedChannelPlacement` is untouched) --
/// a category disappearing from the active list must never make a channel
/// disappear too, so the reducer leaves every existing `CHANNEL_PLACEMENT_SET`
/// exactly as admitted and the read side treats a placement naming an
/// archived category as uncategorised.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomCategoryArchivedAction {
    pub version: WireVersion,
    pub category_id: RoomCategoryId,
    pub ext: OpaqueExtensions,
}

impl RoomCategoryArchivedAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self.category_id.as_bytes() == &[0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        Ok(())
    }
}

/// Sets which category a channel sits in and where in that category's
/// order (ADR 0055 plan slice S20). Lives in the channel's own
/// `CHANNEL_AUTHORITY` scope beside `CHANNEL_CREATED`, not in
/// `SPACE_GOVERNANCE` where the category lifecycle actions live: a
/// channel's placement is part of that channel's own authority, so a
/// channel nobody may see (no channel-authority visibility) never leaks
/// its existence or placement through the Space-wide scope. `category_id`
/// absent means uncategorised; naming a category that is unknown locally or
/// has been archived is deliberately **not** checked here (see
/// `hub_room`'s `authorize_channel_placement_set` for the full reasoning)
/// -- this action is admitted whenever its own channel exists and the
/// author holds `manage_channels`, and the read side is responsible for
/// treating a dangling or archived category reference as uncategorised, so
/// a channel's visibility never depends on unrelated Space-governance
/// timing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomChannelPlacementSetAction {
    pub version: WireVersion,
    pub category_id: Option<RoomCategoryId>,
    pub order_key: OrderKey,
    pub ext: OpaqueExtensions,
}

impl RoomChannelPlacementSetAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        if self
            .category_id
            .is_some_and(|category_id| category_id.as_bytes() == &[0; 32])
        {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        self.order_key
            .validate_shape()
            .map_err(|_| RoomScopedControlShapeError::InvalidOrderKey)?;
        Ok(())
    }
}

/// Announces which channel epoch key is now current and why. The enclosing
/// scoped operation supplies room, channel and issuer proof; this payload
/// carries no key material -- only the metadata every replica needs to agree
/// on the current epoch (ADR 0055 owner decision 20) and, since ADR 0055
/// plan slice S46a (decision 95), a commitment to the key itself
/// (`hub_crypto::derive_channel_epoch_key_commitment`: BLAKE3 derive-key
/// `hub.channel-epoch-key-commitment.v1` over the epoch id and the key), so a
/// reader keeps a sealed key only when it matches. Its context checker binds
/// it to the exact issuer and checks that the epoch steps by exactly one: 1
/// for an initial one, one above the named previous epoch otherwise.
///
/// P-KEY-BUNDLE: an epoch of a Space's everyone-readable channels names the
/// Space's key line ([`derive_space_key_line_id`]) where an epoch of one
/// channel names that channel, and its region may commit to the epoch's
/// history key and the key bundle its readers fetch their keys from
/// ([`ChannelKeyEpochExtensions`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelKeyEpochAnnouncementAction {
    pub version: WireVersion,
    pub epoch: ChannelKeyEpochIdBody,
    pub reason: ChannelKeyEpochReasonKind,
    pub ext: ChannelKeyEpochExtensions,
}

/// One epoch's history (P-SPACE-SCALE R-SPACE-1 C): a commitment to the
/// epoch's history key, and the link that key opens to the previous epoch's
/// key and history key, absent when the announcer held neither.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelKeyHistory {
    pub key_commitment: [u8; 32],
    pub link: Option<ChannelKeyHistoryLink>,
}

/// What a key bundle announcement commits to (P-KEY-BUNDLE section 2): the
/// hash of the bundle's header, which names every chunk's hash, the bundle's
/// whole length in bytes and its chunk count.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelKeyBundleCommitment {
    pub hash: [u8; 32],
    pub bytes: u32,
    pub chunks: u16,
}

extensions! {
    /// A channel key epoch announcement's extension region (P-KEY-BUNDLE).
    /// Both fields are ignorable: a reader that skips them holds no key of
    /// the epoch, so it can neither read nor write under it, and fails
    /// closed.
    pub struct ChannelKeyEpochExtensions {
        /// The epoch's history key commitment and link.
        2 => history: ChannelKeyHistory,
        /// The key bundle the epoch's readers fetch their keys from. On a root carrier it carries the root grants; a channel bound to a root has none.
        4 => key_bundle: ChannelKeyBundleCommitment,
        /// Critical: this channel key is derived from the named audience root.
        3 => audience: crate::audience_key::AudienceChannelBinding,
        /// Present only on the root carrier; its bundle, if any, carries root grants.
        5 => audience_root: crate::audience_key::AudienceRootContext,
    }
}

/// The reserved line id of `room_id`'s everyone-readable channels
/// (P-KEY-BUNDLE section 1), named by their epochs in place of a channel:
/// BLAKE3 derive-key `hub.space-key-line.v1` over the room id.
#[must_use]
pub fn derive_space_key_line_id(room_id: RoomId) -> RoomChannelId {
    RoomChannelId::from_bytes(blake3::derive_key(
        IdentifierDomain::SpaceKeyLine.as_str(),
        room_id.as_bytes(),
    ))
}

impl ChannelKeyEpochAnnouncementAction {
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        self.reason.known()?;
        self.epoch
            .validate_shape()
            .map_err(|_| RoomScopedControlShapeError::InvalidChannelKeyEpoch)?;
        if let Some(binding) = &self.ext.audience {
            let own = crate::channel_key_epoch::derive_channel_key_epoch_id(&self.epoch).ok();
            if !binding.valid()
                || (binding.operation.is_none()
                    && (Some(binding.epoch) != own || binding.channel != self.epoch.channel_id))
            {
                return Err(RoomScopedControlShapeError::InvalidChannelKeyEpoch);
            }
            // A channel bound to a root derives its key from it: it carries no bundle of
            // its own, and the root context holds the history link.
            if binding.operation.is_some() && self.ext.key_bundle.is_some() {
                return Err(RoomScopedControlShapeError::InvalidChannelKeyEpoch);
            }
            if self
                .ext
                .history
                .is_some_and(|history| history.link.is_some())
            {
                return Err(RoomScopedControlShapeError::InvalidChannelKeyEpoch);
            }
        }
        if let Some(root) = &self.ext.audience_root {
            if root.validate_shape().is_err()
                || self.ext.audience.as_ref().is_none_or(|binding| {
                    binding.operation.is_some()
                        || binding.root_id != root.root_id
                        || binding.audience_id != root.epoch.audience_id
                        || crate::channel_key_epoch::derive_channel_key_epoch_id(&self.epoch).ok()
                            != Some(binding.epoch)
                })
                || root.epoch.room_id != self.epoch.room_id
            {
                return Err(RoomScopedControlShapeError::InvalidChannelKeyEpoch);
            }
        } else if self
            .ext
            .audience
            .is_some_and(|binding| binding.operation.is_none())
        {
            return Err(RoomScopedControlShapeError::InvalidChannelKeyEpoch);
        }
        if self.epoch.key_commitment == [0; 32] {
            return Err(RoomScopedControlShapeError::ZeroIdentifier);
        }
        if let Some(history) = &self.ext.history
            && (history.key_commitment == [0; 32]
                || history.link.is_some_and(|link| {
                    link.as_bytes() == &[0; crate::wire::ChannelKeyHistoryLink::BYTE_LEN]
                }))
        {
            return Err(RoomScopedControlShapeError::InvalidChannelKeyEpoch);
        }
        if let Some(bundle) = &self.ext.key_bundle
            && (bundle.hash == [0; 32]
                || bundle.bytes == 0
                || bundle.chunks == 0
                || usize::from(bundle.chunks) > MAX_KEY_BUNDLE_CHUNKS)
        {
            return Err(RoomScopedControlShapeError::InvalidChannelKeyEpoch);
        }
        match (self.reason, self.epoch.previous_epoch_id) {
            (ChannelKeyEpochReasonKind::INITIAL, None) => {}
            (
                ChannelKeyEpochReasonKind::MEMBERSHIP_CHANGED | ChannelKeyEpochReasonKind::ROTATED,
                Some(id),
            ) if id.as_bytes() != &[0; 32] => {}
            _ => return Err(RoomScopedControlShapeError::InvalidEpochReason),
        }
        Ok(())
    }
}

/// Hostile audit review of land/c2 (B1.3): a record of its author device's own Space chain
/// whose only effect is that step. A channel creation counts in a bucket of its author device
/// and the highest record of that device's own Space chain its anchor holds, and at most
/// [`crate::limits::ROOM_CHANNEL_CREATION_BURST`] of a bucket have effect; an honest device
/// about to fill its bucket signs this first, so its next creations open a new one. It carries
/// nothing but its version; it needs `manage_channels`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomCreationBucketOpenedAction {
    pub version: WireVersion,
    pub ext: OpaqueExtensions,
}

impl RoomCreationBucketOpenedAction {
    /// A version alone has nothing further to reject.
    pub fn validate_shape(&self) -> Result<(), RoomScopedControlShapeError> {
        Ok(())
    }
}
