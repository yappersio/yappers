//! Space templates: build a Space from a validated v1 plan through the same
//! `SpaceBlueprint` applier the Discord import uses. The renderer's parser
//! reads the file; this layer checks the plan again against the v1 bounds and
//! the names the authoring calls accept (counts, byte lengths, control
//! characters, references, grants) before the Space is made, so a plan the
//! applier would half-build creates nothing. It then turns the plan into
//! ordinary role, category and channel authoring calls. Icon, AutoMod, join
//! guard, slow mode, forum tags and welcome are applied by the renderer's
//! applier through their existing commands.

use std::collections::HashMap;

use hub_app::{
    BlueprintCategory, BlueprintChannel, BlueprintChannelKind, BlueprintChannelPermissions,
    BlueprintOverride, BlueprintRole, BlueprintTarget, ScopedRoleLook, SpaceBlueprint,
};
use hub_core::limits::{ROOM_CHANNEL_NAME_BYTES, ROOM_CHANNEL_TOPIC_BYTES, ROOM_NAME_BYTES};
use hub_core::room_permissions::RoomPermissions;
use hub_core::room_scoped_control::RoomRoleColor;
use serde::{Deserialize, Serialize};

use super::DesktopStateError;
use super::scoped_roles::parse_scoped_permissions;
use super::scoped_spaces::scoped_invalid_input;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceTemplatePlan {
    pub name: String,
    pub roles: Vec<SpaceTemplatePlanRole>,
    pub categories: Vec<String>,
    pub channels: Vec<SpaceTemplatePlanChannel>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceTemplatePlanRole {
    pub name: String,
    pub color: Option<u32>,
    pub permissions: Vec<String>,
    pub hoist: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceTemplatePlanChannel {
    pub name: String,
    pub kind: String,
    pub category: Option<String>,
    pub topic: Option<String>,
    pub read_only_for: Vec<String>,
    pub private_to: Vec<String>,
    /// Roles that post in a channel read-only for everyone (the template's
    /// `writers`): a read-write grant each beside everyone's read-only one.
    #[serde(default)]
    pub writers: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceTemplateMissing {
    pub part: &'static str,
    pub name: Option<String>,
    pub code: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceTemplateCreated {
    pub space_id: String,
    pub missing: Vec<SpaceTemplateMissing>,
}

/// The v1 list bounds (`docs/space-templates.md`).
const MAX_ROLES: usize = 100;
const MAX_CATEGORIES: usize = 50;
const MAX_CHANNELS: usize = 200;
/// The reserved access name; never a role definition.
const EVERYONE: &str = "@everyone";

fn plan_invalid<T>() -> Result<T, DesktopStateError> {
    Err(scoped_invalid_input())
}

/// `value` trimmed, when the authoring calls accept it as a display name:
/// nonempty, at most `max_bytes` UTF-8 bytes and free of control characters.
fn display_name(value: &str, max_bytes: usize) -> Result<String, DesktopStateError> {
    let name = value.trim();
    if name.is_empty() || name.len() > max_bytes || name.chars().any(char::is_control) {
        return plan_invalid();
    }
    Ok(name.to_owned())
}

/// A normalized topic as the channel edit call accepts it.
fn valid_topic(topic: &str) -> bool {
    topic.len() <= ROOM_CHANNEL_TOPIC_BYTES
        && topic.trim() == topic
        && !topic
            .chars()
            .any(|character| character.is_control() && character != '\n')
}

fn channel_kind(value: &str) -> Option<BlueprintChannelKind> {
    match value {
        "text" => Some(BlueprintChannelKind::Text),
        "voice" => Some(BlueprintChannelKind::Voice),
        "forum" => Some(BlueprintChannelKind::Forum),
        _ => None,
    }
}

fn read_only_deny(kind: BlueprintChannelKind) -> RoomPermissions {
    match kind {
        BlueprintChannelKind::Voice => RoomPermissions::SPEAK,
        BlueprintChannelKind::Text => RoomPermissions::SEND_MESSAGE,
        BlueprintChannelKind::Forum => RoomPermissions::SEND_MESSAGE
            .union(RoomPermissions::CREATE_THREADS)
            .union(RoomPermissions::SEND_IN_THREADS),
    }
}

/// The plan as the applier's blueprint, or `scoped_invalid_input` for a
/// missing reference, a duplicate name or a bad permission list.
fn blueprint_of(plan: SpaceTemplatePlan) -> Result<SpaceBlueprint, DesktopStateError> {
    let name = display_name(&plan.name, ROOM_NAME_BYTES)?;
    if plan.roles.len() > MAX_ROLES
        || plan.categories.len() > MAX_CATEGORIES
        || plan.channels.len() > MAX_CHANNELS
    {
        return plan_invalid();
    }
    let mut role_index = HashMap::new();
    let mut roles = Vec::with_capacity(plan.roles.len());
    for role in plan.roles {
        let role_name = display_name(&role.name, ROOM_CHANNEL_NAME_BYTES)?;
        if role_name.eq_ignore_ascii_case(EVERYONE) || role_index.contains_key(&role_name) {
            return plan_invalid();
        }
        let permissions = parse_scoped_permissions(&role.permissions)?;
        if role.color.is_some_and(|color| color > 0x00ff_ffff) {
            return plan_invalid();
        }
        role_index.insert(role_name.clone(), roles.len());
        roles.push(BlueprintRole {
            name: role_name,
            permissions,
            look: ScopedRoleLook {
                color: role.color.and_then(|color| RoomRoleColor::new(color).ok()),
                badge: None,
                hoist: role.hoist,
            },
        });
    }

    let mut category_index = HashMap::new();
    let mut categories = Vec::with_capacity(plan.categories.len());
    for category in plan.categories {
        let category_name = display_name(&category, ROOM_CHANNEL_NAME_BYTES)?;
        if category_index.contains_key(&category_name) {
            return plan_invalid();
        }
        category_index.insert(category_name.clone(), categories.len());
        categories.push(BlueprintCategory {
            name: category_name,
            overrides: Vec::new(),
        });
    }

    let role_target = |name: &str| -> Result<BlueprintTarget, DesktopStateError> {
        role_index
            .get(name)
            .copied()
            .map(BlueprintTarget::Role)
            .ok_or_else(scoped_invalid_input)
    };

    let mut channels = Vec::with_capacity(plan.channels.len());
    let mut channel_names = std::collections::HashSet::new();
    for channel in plan.channels {
        let channel_name = display_name(&channel.name, ROOM_CHANNEL_NAME_BYTES)?;
        if !channel_names.insert(channel_name.clone()) {
            return plan_invalid();
        }
        let kind = channel_kind(channel.kind.as_str()).ok_or_else(scoped_invalid_input)?;
        if channel
            .topic
            .as_deref()
            .is_some_and(|topic| !valid_topic(topic))
        {
            return plan_invalid();
        }
        // Each grant list names a role once, no role is in both, every named
        // role exists, and "@everyone" is only a read-only grant of an open
        // channel.
        let mut granted = std::collections::HashSet::new();
        for role in channel
            .private_to
            .iter()
            .chain(&channel.read_only_for)
            .chain(&channel.writers)
        {
            if !granted.insert(role.as_str()) {
                return plan_invalid();
            }
            if role != EVERYONE {
                role_target(role)?;
            }
        }
        let read_only_everyone = channel.read_only_for.iter().any(|role| role == EVERYONE);
        if channel.private_to.iter().any(|role| role == EVERYONE)
            || (!channel.private_to.is_empty() && read_only_everyone)
            || (!channel.writers.is_empty()
                && (!read_only_everyone || channel.writers.iter().any(|role| role == EVERYONE)))
        {
            return plan_invalid();
        }
        let category = match channel.category {
            None => None,
            Some(name) => {
                let name = name.trim();
                Some(*category_index.get(name).ok_or_else(scoped_invalid_input)?)
            }
        };
        let mut access = Vec::new();
        let mut overrides = Vec::new();
        if !channel.private_to.is_empty() {
            for role in &channel.private_to {
                access.push((
                    role_target(role)?,
                    hub_core::room_scoped_control::RoomChannelAccessMode::READ_WRITE,
                ));
            }
            for role in &channel.read_only_for {
                access.push((
                    role_target(role)?,
                    hub_core::room_scoped_control::RoomChannelAccessMode::READ_ONLY,
                ));
            }
        } else if read_only_everyone {
            access.push((
                BlueprintTarget::Everyone,
                hub_core::room_scoped_control::RoomChannelAccessMode::READ_ONLY,
            ));
            for role in &channel.writers {
                access.push((
                    role_target(role)?,
                    hub_core::room_scoped_control::RoomChannelAccessMode::READ_WRITE,
                ));
            }
        } else {
            access.push((
                BlueprintTarget::Everyone,
                hub_core::room_scoped_control::RoomChannelAccessMode::READ_WRITE,
            ));
            let deny = read_only_deny(kind);
            for role in &channel.read_only_for {
                overrides.push(BlueprintOverride {
                    target: role_target(role)?,
                    allow: RoomPermissions::NONE,
                    deny,
                });
            }
        }
        channels.push(BlueprintChannel {
            name: channel_name,
            kind,
            topic: channel.topic,
            category,
            access,
            permissions: if overrides.is_empty() {
                BlueprintChannelPermissions::FollowCategory
            } else {
                BlueprintChannelPermissions::Own(overrides)
            },
        });
    }

    Ok(SpaceBlueprint {
        name,
        everyone: None,
        roles,
        categories,
        channels,
    })
}

impl super::DesktopState {
    pub async fn scoped_create_space_from_template_plan(
        &self,
        plan: SpaceTemplatePlan,
    ) -> Result<SpaceTemplateCreated, DesktopStateError> {
        let blueprint = blueprint_of(plan)?;
        let (room_id, missing) = self.scoped_create_space_from_blueprint(&blueprint).await?;
        let missing = missing
            .into_iter()
            .map(|(part, code)| {
                let (part, name) = match part {
                    hub_app::BlueprintPart::Everyone => ("everyone", None),
                    hub_app::BlueprintPart::Role(index) => (
                        "role",
                        blueprint.roles.get(index).map(|role| role.name.clone()),
                    ),
                    hub_app::BlueprintPart::Category(index) => (
                        "category",
                        blueprint
                            .categories
                            .get(index)
                            .map(|category| category.name.clone()),
                    ),
                    hub_app::BlueprintPart::CategoryPermissions(index) => (
                        "category_permissions",
                        blueprint
                            .categories
                            .get(index)
                            .map(|category| category.name.clone()),
                    ),
                    hub_app::BlueprintPart::Channel(index) => (
                        "channel",
                        blueprint
                            .channels
                            .get(index)
                            .map(|channel| channel.name.clone()),
                    ),
                    hub_app::BlueprintPart::ChannelTopic(index) => (
                        "channel_topic",
                        blueprint
                            .channels
                            .get(index)
                            .map(|channel| channel.name.clone()),
                    ),
                    hub_app::BlueprintPart::ChannelPlacement(index) => (
                        "channel_placement",
                        blueprint
                            .channels
                            .get(index)
                            .map(|channel| channel.name.clone()),
                    ),
                    hub_app::BlueprintPart::ChannelPermissions(index) => (
                        "channel_permissions",
                        blueprint
                            .channels
                            .get(index)
                            .map(|channel| channel.name.clone()),
                    ),
                };
                SpaceTemplateMissing {
                    part,
                    name,
                    code: code.to_owned(),
                }
            })
            .collect();
        Ok(SpaceTemplateCreated {
            space_id: crate::state::encode_id(room_id.as_bytes()),
            missing,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> SpaceTemplatePlan {
        SpaceTemplatePlan {
            name: " Book club ".to_owned(),
            roles: vec![SpaceTemplatePlanRole {
                name: " Host ".to_owned(),
                color: Some(0xc9a227),
                permissions: vec!["send_message".to_owned(), "view_channel".to_owned()],
                hoist: true,
            }],
            categories: vec![" Info ".to_owned()],
            channels: vec![
                SpaceTemplatePlanChannel {
                    name: " welcome ".to_owned(),
                    kind: "text".to_owned(),
                    category: Some("Info".to_owned()),
                    topic: Some("Start here.".to_owned()),
                    read_only_for: vec!["@everyone".to_owned()],
                    private_to: vec![],
                    writers: vec![],
                },
                SpaceTemplatePlanChannel {
                    name: " staff ".to_owned(),
                    kind: "voice".to_owned(),
                    category: None,
                    topic: None,
                    read_only_for: vec![],
                    private_to: vec!["Host".to_owned()],
                    writers: vec![],
                },
                SpaceTemplatePlanChannel {
                    name: " quiet ".to_owned(),
                    kind: "forum".to_owned(),
                    category: None,
                    topic: None,
                    read_only_for: vec!["Host".to_owned()],
                    private_to: vec![],
                    writers: vec![],
                },
            ],
        }
    }

    #[test]
    fn maps_roles_categories_channels_and_access_to_the_blueprint() {
        let blueprint = blueprint_of(plan()).expect("the plan maps");
        assert_eq!(blueprint.name, "Book club");
        assert_eq!(blueprint.roles.len(), 1);
        assert_eq!(blueprint.roles[0].name, "Host");
        assert_eq!(
            blueprint.roles[0].look.color.map(RoomRoleColor::rgb),
            Some(0xc9a227)
        );
        assert!(
            blueprint.roles[0]
                .permissions
                .contains(RoomPermissions::SEND_MESSAGE)
        );
        assert_eq!(blueprint.categories[0].name, "Info");
        assert_eq!(blueprint.channels[0].category, Some(0));
        assert_eq!(
            blueprint.channels[0].permissions,
            BlueprintChannelPermissions::FollowCategory
        );
        assert_eq!(
            blueprint.channels[0].access,
            vec![(
                BlueprintTarget::Everyone,
                hub_core::room_scoped_control::RoomChannelAccessMode::READ_ONLY
            )]
        );
        assert_eq!(
            blueprint.channels[1].access,
            vec![(
                BlueprintTarget::Role(0),
                hub_core::room_scoped_control::RoomChannelAccessMode::READ_WRITE
            )]
        );
        assert!(matches!(
            blueprint.channels[2].permissions,
            BlueprintChannelPermissions::Own(ref layers)
                if layers.len() == 1 && layers[0].target == BlueprintTarget::Role(0)
                    && layers[0].deny.contains(RoomPermissions::CREATE_THREADS)
        ));
    }

    /// Space onboarding follow-up: a writer posts in a channel read-only for
    /// everyone -- a read-write grant beside everyone's read-only one -- and
    /// is refused anywhere else.
    #[test]
    fn writers_post_in_a_channel_read_only_for_everyone() {
        let mut with_writer = plan();
        with_writer.channels[0].writers = vec!["Host".to_owned()];
        let blueprint = blueprint_of(with_writer).expect("the plan maps");
        assert_eq!(
            blueprint.channels[0].access,
            vec![
                (
                    BlueprintTarget::Everyone,
                    hub_core::room_scoped_control::RoomChannelAccessMode::READ_ONLY
                ),
                (
                    BlueprintTarget::Role(0),
                    hub_core::room_scoped_control::RoomChannelAccessMode::READ_WRITE
                ),
            ]
        );
        let mut open = plan();
        open.channels[2].read_only_for = vec![];
        open.channels[2].writers = vec!["Host".to_owned()];
        assert!(blueprint_of(open).is_err());
        let mut unknown = plan();
        unknown.channels[0].writers = vec!["Missing".to_owned()];
        assert!(blueprint_of(unknown).is_err());
        let mut everyone = plan();
        everyone.channels[0].writers = vec!["@everyone".to_owned()];
        assert!(blueprint_of(everyone).is_err());
    }

    #[test]
    fn refuses_unknown_references_and_unsorted_permissions() {
        let mut missing_role = plan();
        missing_role.channels[1].private_to = vec!["Missing".to_owned()];
        assert!(blueprint_of(missing_role).is_err());

        let mut missing_category = plan();
        missing_category.channels[0].category = Some("Missing".to_owned());
        assert!(blueprint_of(missing_category).is_err());

        let mut unsorted = plan();
        unsorted.roles[0].permissions = vec!["view_channel".to_owned(), "send_message".to_owned()];
        assert!(blueprint_of(unsorted).is_err());
    }

    #[test]
    fn refuses_everyone_in_a_private_channel_and_a_duplicate_name() {
        let mut private_everyone = plan();
        private_everyone.channels[1].private_to = vec!["@everyone".to_owned()];
        assert!(blueprint_of(private_everyone).is_err());

        let mut duplicate = plan();
        duplicate.channels[1].name = "welcome".to_owned();
        assert!(blueprint_of(duplicate).is_err());
    }

    /// C7: a name the authoring calls refuse (a control character) refuses
    /// the plan before any Space exists, instead of leaving a half-built one.
    #[test]
    fn refuses_control_characters_in_every_name_and_topic() {
        let mut space = plan();
        space.name = "Book\u{7}club".to_owned();
        assert!(blueprint_of(space).is_err());

        let mut role = plan();
        role.roles[0].name = "Mod\u{7}".to_owned();
        role.channels[1].private_to = vec!["Mod\u{7}".to_owned()];
        role.channels[2].read_only_for = vec!["Mod\u{7}".to_owned()];
        assert!(blueprint_of(role).is_err());

        let mut category = plan();
        category.categories = vec!["Info\u{0}".to_owned()];
        category.channels[0].category = Some("Info\u{0}".to_owned());
        assert!(blueprint_of(category).is_err());

        let mut channel = plan();
        channel.channels[0].name = "bad\u{0}chan".to_owned();
        assert!(blueprint_of(channel).is_err());

        let mut topic = plan();
        topic.channels[0].topic = Some("Start\u{1b}here.".to_owned());
        assert!(blueprint_of(topic).is_err());
    }

    /// H17: the v1 count and byte bounds, and every grant, are checked here too.
    #[test]
    fn refuses_over_bound_lists_names_and_bad_grants() {
        let mut channels = plan();
        channels.channels = (0..=MAX_CHANNELS)
            .map(|index| SpaceTemplatePlanChannel {
                name: format!("c{index}"),
                ..plan().channels[1].clone()
            })
            .collect();
        assert!(blueprint_of(channels).is_err());

        let mut roles = plan();
        roles.roles = (0..=MAX_ROLES)
            .map(|index| SpaceTemplatePlanRole {
                name: format!("r{index}"),
                ..plan().roles[0].clone()
            })
            .collect();
        assert!(blueprint_of(roles).is_err());

        let mut categories = plan();
        categories.categories = (0..=MAX_CATEGORIES)
            .map(|index| format!("k{index}"))
            .collect();
        assert!(blueprint_of(categories).is_err());

        let mut long_name = plan();
        long_name.channels[0].name = "x".repeat(ROOM_CHANNEL_NAME_BYTES + 1);
        assert!(blueprint_of(long_name).is_err());

        let mut long_space = plan();
        long_space.name = "x".repeat(ROOM_NAME_BYTES + 1);
        assert!(blueprint_of(long_space).is_err());

        let mut both = plan();
        both.channels[1].read_only_for = vec!["Host".to_owned()];
        assert!(blueprint_of(both).is_err());

        let mut twice = plan();
        twice.channels[1].private_to = vec!["Host".to_owned(), "Host".to_owned()];
        assert!(blueprint_of(twice).is_err());

        let mut ghost = plan();
        ghost.channels[0].read_only_for = vec!["@everyone".to_owned(), "Ghost".to_owned()];
        assert!(blueprint_of(ghost).is_err());
    }

    /// M11: "@everyone" is the reserved access name, never a role.
    #[test]
    fn refuses_a_role_named_everyone() {
        for name in ["@everyone", "@Everyone"] {
            let mut everyone = plan();
            everyone.roles[0].name = name.to_owned();
            everyone.channels[1].private_to = vec![];
            everyone.channels[2].read_only_for = vec![];
            assert!(blueprint_of(everyone).is_err(), "{name}");
        }
    }
}
