//! A Space built from a mapped Discord template
//! ([`super::ScopedRoomUseCases::create_space_from_blueprint`]): its
//! channels, categories, roles, access lists and overrides, and a part that
//! is refused leaving the rest of the Space standing.

use std::{collections::BTreeMap, sync::Arc};

use hub_core::{
    ids::{RoomCategoryId, RoomChannelId, RoomId, RoomOperationId},
    room_permission_controls::RoomPermissionOverrideTarget,
    room_permissions::RoomPermissions,
    room_scoped_control::{RoomChannelAccessGrantee, RoomChannelAccessMode, RoomChannelType},
};
use hub_crypto::VaultPassword;

use crate::{HubApp, InitialVaultProtector, UnlockedLocalDevice, discord_template};

use super::{
    BlueprintChannel, BlueprintChannelKind, BlueprintChannelPermissions, BlueprintPart,
    BlueprintTarget, ScopedChannelSummary, SpaceBlueprint,
};

struct TestAccount {
    _dir: tempfile::TempDir,
    app: Arc<HubApp>,
    unlocked: UnlockedLocalDevice,
}

impl TestAccount {
    fn create() -> Self {
        let dir = tempfile::tempdir().expect("create test data directory");
        let app = Arc::new(HubApp::open(Some(dir.path())).expect("open app"));
        let password = VaultPassword::new("blueprint password");
        app.create_account(InitialVaultProtector::Password(&password))
            .expect("create account");
        let unlocked = app
            .unlock_local_device_password(&password, 1)
            .expect("unlock device");
        Self {
            _dir: dir,
            app,
            unlocked,
        }
    }
}

fn fixture_blueprint() -> SpaceBlueprint {
    let template = discord_template::parse_template(
        include_str!("../discord_template/fixture.json").as_bytes(),
    )
    .expect("the fixture parses");
    discord_template::map_template(&template).blueprint
}

/// Channel names per category name (`""` for uncategorised), in list order.
fn layout(account: &TestAccount, room_id: RoomId) -> BTreeMap<String, Vec<String>> {
    let rooms = account.app.scoped_rooms();
    let categories: BTreeMap<RoomCategoryId, String> = rooms
        .categories(room_id)
        .expect("categories")
        .into_iter()
        .map(|category| (category.category_id, category.name.as_str().to_owned()))
        .collect();
    let mut channels = rooms.channels(room_id).expect("channels");
    channels.sort_by(|left, right| {
        (left.order_key.clone(), left.channel_id).cmp(&(right.order_key.clone(), right.channel_id))
    });
    let mut layout: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for channel in channels {
        let bucket = channel
            .category_id
            .map(|category| categories[&category].clone())
            .unwrap_or_default();
        layout
            .entry(bucket)
            .or_default()
            .push(channel.name.as_str().to_owned());
    }
    layout
}

fn channel(account: &TestAccount, room_id: RoomId, name: &str) -> ScopedChannelSummary {
    account
        .app
        .scoped_rooms()
        .channels(room_id)
        .expect("channels")
        .into_iter()
        .find(|channel| channel.name.as_str() == name)
        .unwrap_or_else(|| panic!("channel {name}"))
}

fn grants(
    account: &TestAccount,
    room_id: RoomId,
    channel_id: RoomChannelId,
) -> Vec<(RoomChannelAccessGrantee, RoomChannelAccessMode)> {
    let mut grants: Vec<_> = account
        .app
        .scoped_rooms()
        .channel_access_grants(room_id, channel_id)
        .expect("grants")
        .into_values()
        .filter(|(grantee, _)| !matches!(grantee, RoomChannelAccessGrantee::Member { .. }))
        .collect();
    grants.sort_by_key(|(grantee, _)| format!("{grantee:?}"));
    grants
}

fn role_ids(account: &TestAccount, room_id: RoomId) -> BTreeMap<String, RoomOperationId> {
    account
        .app
        .scoped_rooms()
        .space_roles(room_id)
        .expect("roles")
        .into_iter()
        .map(|role| (role.name.as_str().to_owned(), role.role_id))
        .collect()
}

#[test]
fn a_mapped_template_builds_its_channels_roles_and_overrides() {
    let account = TestAccount::create();
    let blueprint = fixture_blueprint();
    let built = account
        .app
        .scoped_rooms()
        .create_space_from_blueprint(account.unlocked.signing_device(), &blueprint, 2_000)
        .expect("the Space is built");
    assert!(
        built.missing.is_empty(),
        "nothing is missing: {:?}",
        built.missing
    );
    let room_id = built.room_id;
    let rooms = account.app.scoped_rooms();

    let summary = rooms
        .list_spaces()
        .expect("the Space list")
        .into_iter()
        .find(|space| space.room_id == room_id)
        .expect("the Space is listed");
    assert_eq!(summary.name.as_str(), "Friendly Community");

    let expected: BTreeMap<String, Vec<String>> = [
        ("", vec!["rules"]),
        ("Information", vec!["welcome", "announcements"]),
        ("Text Channels", vec!["general", "help"]),
        ("Staff", vec!["mod-chat"]),
        ("Voice", vec!["Lounge", "Stage"]),
    ]
    .into_iter()
    .map(|(category, channels)| {
        (
            category.to_owned(),
            channels.into_iter().map(str::to_owned).collect(),
        )
    })
    .collect();
    assert_eq!(layout(&account, room_id), expected);

    let roles = role_ids(&account, room_id);
    assert_eq!(roles.len(), 3);
    let (admin, mods) = (roles["Admin"], roles["Mods"]);
    let listed = rooms.space_roles(room_id).expect("roles");
    assert_eq!(listed[0].name.as_str(), "Admin");
    assert_eq!(listed[0].permissions, RoomPermissions::ALL_ASSIGNABLE);
    assert!(listed[0].hoist);
    assert_eq!(listed[0].color.map(|color| color.rgb()), Some(0xE7_4C_3C));

    let welcome = channel(&account, room_id, "welcome");
    assert_eq!(
        welcome.topic.as_ref().map(|topic| topic.as_str()),
        Some("Read the rules first")
    );
    assert!(!welcome.is_private);
    let mut expected_grants = vec![
        (
            RoomChannelAccessGrantee::Everyone,
            RoomChannelAccessMode::READ_ONLY,
        ),
        (
            RoomChannelAccessGrantee::Role { role_id: admin },
            RoomChannelAccessMode::READ_WRITE,
        ),
        (
            RoomChannelAccessGrantee::Role { role_id: mods },
            RoomChannelAccessMode::READ_WRITE,
        ),
    ];
    expected_grants.sort_by_key(|(grantee, _)| format!("{grantee:?}"));
    assert_eq!(
        grants(&account, room_id, welcome.channel_id),
        expected_grants
    );
    assert!(
        rooms
            .current_channel_permissions(room_id, welcome.channel_id)
            .expect("permissions")
            .synced,
        "a channel matching its category follows it"
    );

    let mod_chat = channel(&account, room_id, "mod-chat");
    assert!(mod_chat.is_private);

    let general = channel(&account, room_id, "general");
    let permissions = rooms
        .current_channel_permissions(room_id, general.channel_id)
        .expect("permissions");
    assert!(!permissions.synced, "general keeps its own overrides");
    let overrides: Vec<_> = permissions
        .overrides
        .iter()
        .map(|layer| (layer.target, layer.allow, layer.deny))
        .collect();
    assert!(overrides.contains(&(
        RoomPermissionOverrideTarget::Everyone,
        RoomPermissions::NONE,
        RoomPermissions::ATTACH_FILES
    )));
    assert!(overrides.contains(&(
        RoomPermissionOverrideTarget::Role {
            role_id: roles["Members"]
        },
        RoomPermissions::ADD_REACTIONS,
        RoomPermissions::NONE
    )));
    assert_eq!(
        permissions.everyone,
        blueprint
            .everyone
            .expect("the fixture has an Everyone mask")
    );

    let stage = channel(&account, room_id, "Stage");
    assert_eq!(stage.channel_type, RoomChannelType::VOICE);
    assert_eq!(
        channel(&account, room_id, "help").channel_type,
        RoomChannelType::FORUM
    );
}

#[test]
fn a_refused_part_is_listed_and_the_rest_still_stands() {
    let account = TestAccount::create();
    let blueprint = SpaceBlueprint {
        name: "Partial".to_owned(),
        everyone: None,
        roles: Vec::new(),
        categories: Vec::new(),
        channels: vec![
            BlueprintChannel {
                name: "too long topic".to_owned(),
                kind: BlueprintChannelKind::Text,
                topic: Some("x".repeat(hub_core::limits::ROOM_CHANNEL_TOPIC_BYTES + 1)),
                category: None,
                access: vec![(BlueprintTarget::Everyone, RoomChannelAccessMode::READ_WRITE)],
                permissions: BlueprintChannelPermissions::Own(Vec::new()),
            },
            BlueprintChannel {
                name: "x".repeat(hub_core::limits::ROOM_CHANNEL_NAME_BYTES + 1),
                kind: BlueprintChannelKind::Text,
                topic: None,
                category: None,
                access: vec![(BlueprintTarget::Everyone, RoomChannelAccessMode::READ_WRITE)],
                permissions: BlueprintChannelPermissions::Own(Vec::new()),
            },
            BlueprintChannel {
                name: "kept".to_owned(),
                kind: BlueprintChannelKind::Voice,
                topic: None,
                category: None,
                access: vec![(BlueprintTarget::Everyone, RoomChannelAccessMode::READ_WRITE)],
                permissions: BlueprintChannelPermissions::Own(Vec::new()),
            },
        ],
    };
    let built = account
        .app
        .scoped_rooms()
        .create_space_from_blueprint(account.unlocked.signing_device(), &blueprint, 2_000)
        .expect("the Space is built");
    let parts: Vec<BlueprintPart> = built.missing.iter().map(|missing| missing.part).collect();
    assert_eq!(
        parts,
        [BlueprintPart::ChannelTopic(0), BlueprintPart::Channel(1)]
    );
    let names: Vec<String> = account
        .app
        .scoped_rooms()
        .channels(built.room_id)
        .expect("channels")
        .into_iter()
        .map(|channel| channel.name.as_str().to_owned())
        .collect();
    assert_eq!(names.len(), 2);
    assert!(names.contains(&"too long topic".to_owned()));
    assert!(names.contains(&"kept".to_owned()));
}
