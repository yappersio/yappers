//! Space templates: build a Space from a validated v1 plan through the same
//! `SpaceBlueprint` applier the Discord import uses. The renderer's parser
//! owns the file bounds and named permissions; this layer re-checks the plan's
//! references and turns it into ordinary role, category and channel authoring
//! calls. Icon, AutoMod, join guard, slow mode, forum tags and welcome are
//! applied by the renderer's applier through their existing commands.

use std::collections::HashMap;

use hub_app::{
    BlueprintCategory, BlueprintChannel, BlueprintChannelKind, BlueprintChannelPermissions,
    BlueprintOverride, BlueprintRole, BlueprintTarget, ScopedRoleLook, SpaceBlueprint,
};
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

fn plan_invalid<T>() -> Result<T, DesktopStateError> {
    Err(scoped_invalid_input())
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
    let name = plan.name.trim().to_owned();
    if name.is_empty() {
        return plan_invalid();
    }
    let mut role_index = HashMap::new();
    let mut roles = Vec::with_capacity(plan.roles.len());
    for role in plan.roles {
        let role_name = role.name.trim().to_owned();
        if role_name.is_empty() || role_index.contains_key(&role_name) {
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
        let category_name = category.trim().to_owned();
        if category_name.is_empty() || category_index.contains_key(&category_name) {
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
        let channel_name = channel.name.trim().to_owned();
        if channel_name.is_empty() || !channel_names.insert(channel_name.clone()) {
            return plan_invalid();
        }
        let kind = channel_kind(channel.kind.as_str()).ok_or_else(scoped_invalid_input)?;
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
                if role == "@everyone" {
                    return plan_invalid();
                }
                access.push((
                    role_target(role)?,
                    hub_core::room_scoped_control::RoomChannelAccessMode::READ_WRITE,
                ));
            }
            for role in &channel.read_only_for {
                if role == "@everyone" {
                    return plan_invalid();
                }
                access.push((
                    role_target(role)?,
                    hub_core::room_scoped_control::RoomChannelAccessMode::READ_ONLY,
                ));
            }
        } else if channel.read_only_for.iter().any(|role| role == "@everyone") {
            access.push((
                BlueprintTarget::Everyone,
                hub_core::room_scoped_control::RoomChannelAccessMode::READ_ONLY,
            ));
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
                },
                SpaceTemplatePlanChannel {
                    name: " staff ".to_owned(),
                    kind: "voice".to_owned(),
                    category: None,
                    topic: None,
                    read_only_for: vec![],
                    private_to: vec!["Host".to_owned()],
                },
                SpaceTemplatePlanChannel {
                    name: " quiet ".to_owned(),
                    kind: "forum".to_owned(),
                    category: None,
                    topic: None,
                    read_only_for: vec!["Host".to_owned()],
                    private_to: vec![],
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
}
