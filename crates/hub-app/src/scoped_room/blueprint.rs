//! A whole Space layout built in one go: the Everyone mask, roles,
//! categories with their permission overrides, and channels with their
//! access lists, topics, placements and overrides
//! (`docs/design/discord-template-import.md`).
//!
//! [`ScopedRoomUseCases::create_space_from_blueprint`] makes the Space first
//! and then every part through the ordinary authoring use cases, in the
//! blueprint's order, so every record is exactly what a person building the
//! same layout by hand would write. Its cost is bounded by the blueprint,
//! never by members: a new Space has one member, its creator, who owns it and
//! so stands above every role it defines.
//!
//! Only the Space itself is required. A later part that is refused is
//! recorded in [`BlueprintBuilt::missing`] with its error and the build goes
//! on: a role that is missing drops its grants and overrides, a category
//! that is missing leaves its channels uncategorised, and the Space stays
//! usable with everything else in it.
//!
//! Roles carry no position: the first defined ranks highest, by its
//! definition's time. Each role is therefore defined one millisecond after the
//! one before it, so the Space keeps the blueprint's order.

use std::collections::BTreeMap;

use hub_core::{
    ids::{RoomCategoryId, RoomChannelId, RoomId, RoomOperationId},
    room_permission_controls::RoomPermissionOverrideTarget,
    room_permissions::RoomPermissions,
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode, RoomChannelType},
};
use hub_crypto::DeviceKeyBundle;
use hub_room::GovernanceView;

use super::{
    ScopedChannelNeighbors, ScopedRoleLook, ScopedRoomError, ScopedRoomUseCases, governance,
};

/// A Space layout to build.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpaceBlueprint {
    pub name: String,
    /// The Everyone mask; `None` keeps the one a new Space starts with.
    pub everyone: Option<RoomPermissions>,
    pub roles: Vec<BlueprintRole>,
    pub categories: Vec<BlueprintCategory>,
    pub channels: Vec<BlueprintChannel>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlueprintRole {
    pub name: String,
    pub permissions: RoomPermissions,
    pub look: ScopedRoleLook,
}

/// Who an override or an access grant names: everyone, or a role of the
/// blueprint by its index in [`SpaceBlueprint::roles`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum BlueprintTarget {
    Everyone,
    Role(usize),
}

/// One target's channel-overridable allow and deny bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlueprintOverride {
    pub target: BlueprintTarget,
    pub allow: RoomPermissions,
    pub deny: RoomPermissions,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlueprintCategory {
    pub name: String,
    pub overrides: Vec<BlueprintOverride>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlueprintChannelKind {
    Text,
    Voice,
    /// docs/design/threads.md: a forum channel.
    Forum,
}

/// Whether a channel follows its category's overrides or keeps its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlueprintChannelPermissions {
    FollowCategory,
    Own(Vec<BlueprintOverride>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlueprintChannel {
    pub name: String,
    pub kind: BlueprintChannelKind,
    pub topic: Option<String>,
    /// Its category, by index in [`SpaceBlueprint::categories`].
    pub category: Option<usize>,
    /// The access list beside the creator's own grant: a grant to everyone
    /// read-write is an open channel, everyone read-only beside writers an
    /// announcement channel, and no grant to everyone a private one.
    pub access: Vec<(BlueprintTarget, RoomChannelAccessMode)>,
    pub permissions: BlueprintChannelPermissions,
}

/// A part of the blueprint the build could not make, by index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlueprintPart {
    Everyone,
    Role(usize),
    Category(usize),
    CategoryPermissions(usize),
    Channel(usize),
    ChannelTopic(usize),
    ChannelPlacement(usize),
    ChannelPermissions(usize),
}

#[derive(Debug)]
pub struct BlueprintMissing {
    pub part: BlueprintPart,
    pub error: ScopedRoomError,
}

/// The Space a blueprint built, and what it lacks.
#[derive(Debug)]
pub struct BlueprintBuilt {
    pub room_id: RoomId,
    pub genesis_operation_id: RoomOperationId,
    pub missing: Vec<BlueprintMissing>,
}

impl ScopedRoomUseCases {
    /// Builds `blueprint` as a new Space owned by the local account (see the
    /// module doc). Fails only when the Space itself cannot be made.
    pub fn create_space_from_blueprint(
        &self,
        device: &DeviceKeyBundle,
        blueprint: &SpaceBlueprint,
        now_ms: u64,
    ) -> Result<BlueprintBuilt, ScopedRoomError> {
        let created = self.create_space(device, &blueprint.name, now_ms)?;
        let room_id = created.room_id;
        let mut missing = Vec::new();
        let mut miss = |part, error| missing.push(BlueprintMissing { part, error });

        if let Some(everyone) = blueprint.everyone {
            let standing = governance::state(&self.app, room_id)
                .map(|state| state.everyone_permissions().standing);
            match standing {
                Ok(standing) if standing == everyone => {}
                Ok(_) => {
                    if let Err(error) =
                        self.set_everyone_permissions(device, room_id, everyone, now_ms)
                    {
                        miss(BlueprintPart::Everyone, error);
                    }
                }
                Err(error) => miss(BlueprintPart::Everyone, error),
            }
        }

        let roles: Vec<Option<RoomOperationId>> = blueprint
            .roles
            .iter()
            .enumerate()
            .map(|(index, role)| {
                self.define_role(
                    device,
                    room_id,
                    &role.name,
                    role.permissions,
                    role.look.clone(),
                    // The role order is the definition order by time, first
                    // highest: one millisecond apart keeps the blueprint's.
                    now_ms.saturating_add(index as u64),
                )
                .map_err(|error| miss(BlueprintPart::Role(index), error))
                .ok()
            })
            .collect();
        let target = |target: BlueprintTarget| match target {
            BlueprintTarget::Everyone => Some(RoomPermissionOverrideTarget::Everyone),
            BlueprintTarget::Role(index) => roles
                .get(index)
                .copied()
                .flatten()
                .map(|role_id| RoomPermissionOverrideTarget::Role { role_id }),
        };

        let mut categories: Vec<Option<RoomCategoryId>> =
            Vec::with_capacity(blueprint.categories.len());
        for (index, category) in blueprint.categories.iter().enumerate() {
            let category_id = match self.create_category(device, room_id, &category.name, now_ms) {
                Ok(category_id) => category_id,
                Err(error) => {
                    miss(BlueprintPart::Category(index), error);
                    categories.push(None);
                    continue;
                }
            };
            categories.push(Some(category_id));
            let mut first_error = None;
            for layer in &category.overrides {
                let Some(target) = target(layer.target) else {
                    continue;
                };
                if let Err(error) = self.set_category_permission_override(
                    device,
                    room_id,
                    category_id,
                    target,
                    layer.allow,
                    layer.deny,
                    now_ms,
                ) {
                    first_error.get_or_insert(error);
                }
            }
            if let Some(error) = first_error {
                miss(BlueprintPart::CategoryPermissions(index), error);
            }
        }

        // The last channel placed in each category, so the next lands after it.
        let mut last_in: BTreeMap<usize, RoomChannelId> = BTreeMap::new();
        for (index, channel) in blueprint.channels.iter().enumerate() {
            let access: Vec<(RoomChannelAccessGrantee, RoomChannelAccessMode)> = channel
                .access
                .iter()
                .filter_map(|&(grantee, mode)| {
                    let grantee = match grantee {
                        BlueprintTarget::Everyone => RoomChannelAccessGrantee::Everyone,
                        BlueprintTarget::Role(role) => RoomChannelAccessGrantee::Role {
                            role_id: roles.get(role).copied().flatten()?,
                        },
                    };
                    Some((grantee, mode))
                })
                .collect();
            let channel_type = match channel.kind {
                BlueprintChannelKind::Text => RoomChannelType::TEXT,
                BlueprintChannelKind::Voice => RoomChannelType::VOICE,
                BlueprintChannelKind::Forum => RoomChannelType::FORUM,
            };
            let channel_id = match self.create_channel_of_type(
                device,
                room_id,
                &channel.name,
                channel_type,
                None,
                &access,
                now_ms,
            ) {
                Ok(channel_id) => channel_id,
                Err(error) => {
                    miss(BlueprintPart::Channel(index), error);
                    continue;
                }
            };
            if let Some(topic) = channel.topic.as_deref().filter(|topic| !topic.is_empty())
                && let Err(error) = self.update_channel(
                    device,
                    room_id,
                    channel_id,
                    None,
                    Some(topic),
                    None,
                    now_ms,
                )
            {
                miss(BlueprintPart::ChannelTopic(index), error);
            }
            let category = channel
                .category
                .and_then(|category| Some((category, categories.get(category).copied()??)));
            let follows = channel.permissions == BlueprintChannelPermissions::FollowCategory;
            if let Some((category, category_id)) = category {
                let neighbors = ScopedChannelNeighbors {
                    after: last_in.get(&category).copied(),
                    before: None,
                };
                let placed = if follows {
                    self.move_channel_and_sync(
                        device,
                        room_id,
                        channel_id,
                        category_id,
                        neighbors,
                        now_ms,
                    )
                    .map(drop)
                } else {
                    self.move_channel(
                        device,
                        room_id,
                        channel_id,
                        Some(category_id),
                        neighbors,
                        now_ms,
                    )
                    .map(drop)
                };
                match placed {
                    Ok(()) => {
                        last_in.insert(category, channel_id);
                    }
                    Err(error) => miss(BlueprintPart::ChannelPlacement(index), error),
                }
            }
            if let BlueprintChannelPermissions::Own(layers) = &channel.permissions {
                let mut first_error = None;
                for layer in layers {
                    let Some(target) = target(layer.target) else {
                        continue;
                    };
                    if let Err(error) = self.set_channel_permission_override(
                        device,
                        room_id,
                        channel_id,
                        target,
                        layer.allow,
                        layer.deny,
                        now_ms,
                    ) {
                        first_error.get_or_insert(error);
                    }
                }
                if let Some(error) = first_error {
                    miss(BlueprintPart::ChannelPermissions(index), error);
                }
            }
        }

        Ok(BlueprintBuilt {
            room_id,
            genesis_operation_id: created.genesis_operation_id,
            missing,
        })
    }
}
