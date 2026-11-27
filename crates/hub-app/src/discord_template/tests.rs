use hub_core::{
    room_permissions::RoomPermissions,
    room_scoped_control::{RoomChannelAccessMode, RoomRoleColor},
};

use super::*;

const FIXTURE: &str = include_str!("fixture.json");

fn fixture() -> DiscordTemplateImport {
    map_template(&parse_template(FIXTURE.as_bytes()).expect("the fixture parses"))
}

fn skips(import: &DiscordTemplateImport, kind: TemplateSkipKind) -> Vec<&TemplateSkip> {
    import
        .skipped
        .iter()
        .filter(|skip| skip.kind == kind)
        .collect()
}

const RW: RoomChannelAccessMode = RoomChannelAccessMode::READ_WRITE;
const RO: RoomChannelAccessMode = RoomChannelAccessMode::READ_ONLY;

#[test]
fn links_and_bare_codes_resolve_to_the_code_locally() {
    for link in [
        "https://discord.new/hgM48av5Q69A",
        "discord.new/hgM48av5Q69A",
        "  https://discord.new/hgM48av5Q69A/  ",
        "https://discord.com/template/hgM48av5Q69A",
        "https://www.discord.com/template/hgM48av5Q69A?ref=x#top",
        "HTTPS://Discord.com/template/hgM48av5Q69A",
        "https://ptb.discord.com/template/hgM48av5Q69A",
        "https://discordapp.com/template/hgM48av5Q69A",
        "http://discord.new/hgM48av5Q69A",
        "hgM48av5Q69A",
    ] {
        assert_eq!(
            template_code(link).as_deref(),
            Some("hgM48av5Q69A"),
            "{link}"
        );
    }
    assert_eq!(
        template_api_url("hgM48av5Q69A"),
        "https://discord.com/api/v10/guilds/templates/hgM48av5Q69A"
    );
}

#[test]
fn other_links_are_refused() {
    for link in [
        "",
        "https://evil.example/template/hgM48av5Q69A",
        "https://discord.com/invite/hgM48av5Q69A",
        "https://discord.com/template/",
        "https://discord.com/template/hg/../x",
        "https://discord.com.evil.example/template/hgM48av5Q69A",
        "https://user@discord.com/template/hgM48av5Q69A",
        "https://discord.com:8443/template/hgM48av5Q69A",
        "https://discord.new/abc def",
        "https://discord.new/a",
        "https://discord.new/%2e%2e",
        "ftp://discord.new/hgM48av5Q69A",
        "x".repeat(40).as_str(),
    ] {
        assert_eq!(template_code(link), None, "{link}");
    }
}

#[test]
fn a_template_past_its_bounds_or_shape_is_refused() {
    assert_eq!(
        parse_template(b"not json").unwrap_err(),
        TemplateError::Invalid
    );
    assert_eq!(
        parse_template(br#"{"name":"x"}"#).unwrap_err(),
        TemplateError::Invalid
    );
    let channel = r#"{"id":1,"type":0,"name":"c","position":0}"#;
    let many = vec![channel; MAX_TEMPLATE_CHANNELS + 1].join(",");
    let body = format!(r#"{{"serialized_source_guild":{{"channels":[{many}],"roles":[]}}}}"#);
    assert_eq!(
        parse_template(body.as_bytes()).unwrap_err(),
        TemplateError::TooLarge
    );
    let role = r#"{"id":1,"name":"r","permissions":"0"}"#;
    let many = vec![role; MAX_TEMPLATE_ROLES + 1].join(",");
    let body = format!(r#"{{"serialized_source_guild":{{"channels":[],"roles":[{many}]}}}}"#);
    assert_eq!(
        parse_template(body.as_bytes()).unwrap_err(),
        TemplateError::TooLarge
    );
    let big = vec![b' '; MAX_TEMPLATE_BYTES + 1];
    assert_eq!(parse_template(&big).unwrap_err(), TemplateError::TooLarge);
    let bad_mask = r#"{"serialized_source_guild":{"roles":[{"id":0,"permissions":"lots"}]}}"#;
    assert_eq!(
        parse_template(bad_mask.as_bytes()).unwrap_err(),
        TemplateError::Invalid
    );
}

#[test]
fn the_space_name_and_roles_map_with_plain_names_and_colours() {
    let import = fixture();
    let blueprint = &import.blueprint;
    assert_eq!(blueprint.name, "Friendly Community");
    assert_eq!(
        import.description.as_deref(),
        Some("A starter layout for a friendly community.")
    );
    let names: Vec<&str> = blueprint
        .roles
        .iter()
        .map(|role| role.name.as_str())
        .collect();
    assert_eq!(
        names,
        ["Admin", "Mods", "Members"],
        "fancy lettering is plain"
    );
    let admin = &blueprint.roles[0];
    assert_eq!(admin.permissions, RoomPermissions::ALL_ASSIGNABLE);
    assert_eq!(
        admin.look.color,
        Some(RoomRoleColor::new(0xE7_4C_3C).unwrap())
    );
    assert!(admin.look.hoist);
    let mods = &blueprint.roles[1];
    assert_eq!(
        mods.permissions,
        RoomPermissions::KICK
            .union(RoomPermissions::BAN)
            .union(RoomPermissions::UNBAN)
            .union(RoomPermissions::DELETE_OTHERS_MESSAGES)
            .union(RoomPermissions::PIN_MESSAGES)
    );
    assert_eq!(blueprint.roles[2].permissions, RoomPermissions::NONE);
    assert_eq!(blueprint.roles[2].look.color, None);
}

#[test]
fn everyone_maps_to_the_everyone_mask_without_administrator() {
    let import = fixture();
    assert_eq!(
        import.blueprint.everyone,
        Some(
            RoomPermissions::INVITE
                .union(RoomPermissions::ADD_REACTIONS)
                .union(RoomPermissions::STREAM)
                .union(RoomPermissions::VIEW_CHANNEL)
                .union(RoomPermissions::SEND_MESSAGE)
                .union(RoomPermissions::ATTACH_FILES)
                .union(RoomPermissions::JOIN_VOICE)
                .union(RoomPermissions::SPEAK)
        )
    );
    let admin = skips(&import, TemplateSkipKind::AdministratorOnEveryone);
    assert_eq!(admin.len(), 1);
    let unmapped = skips(&import, TemplateSkipKind::UnmappedPermissions);
    let everyone = unmapped
        .iter()
        .find(|skip| skip.subject.as_deref() == Some("@everyone"))
        .expect("everyone's unmapped bits are listed");
    assert_eq!(
        everyone.details,
        [
            "Embed Links",
            "Read Message History",
            "Use Voice Activity",
            "Change Nickname"
        ]
    );
    let mods = unmapped
        .iter()
        .find(|skip| skip.subject.as_deref() == Some("Mods"))
        .expect("the Mods' unmapped bits are listed");
    assert_eq!(mods.details, ["Mute Members"]);
    assert!(
        unmapped
            .iter()
            .all(|skip| skip.subject.as_deref() != Some("Admin")),
        "Administrator on a role is every permission, nothing unmapped"
    );
}

#[test]
fn categories_and_channels_keep_their_order_types_and_topics() {
    let import = fixture();
    let blueprint = &import.blueprint;
    let categories: Vec<&str> = blueprint
        .categories
        .iter()
        .map(|category| category.name.as_str())
        .collect();
    assert_eq!(
        categories,
        ["Information", "Text Channels", "Staff", "Voice"]
    );
    let channels: Vec<(&str, BlueprintChannelKind, Option<usize>)> = blueprint
        .channels
        .iter()
        .map(|channel| (channel.name.as_str(), channel.kind, channel.category))
        .collect();
    use BlueprintChannelKind::{Text, Voice};
    assert_eq!(
        channels,
        [
            ("rules", Text, None),
            ("welcome", Text, Some(0)),
            ("announcements", Text, Some(0)),
            ("general", Text, Some(1)),
            ("help", Text, Some(1)),
            ("mod-chat", Text, Some(2)),
            ("Lounge", Voice, Some(3)),
            ("Stage", Voice, Some(3)),
        ]
    );
    assert_eq!(
        blueprint.channels[1].topic.as_deref(),
        Some("Read the rules first"),
        "control characters are dropped"
    );
    assert_eq!(blueprint.channels[3].topic, None);
}

#[test]
fn overwrites_become_access_lists_and_overrides() {
    let import = fixture();
    let channels = &import.blueprint.channels;
    let (admin, mods, members) = (
        BlueprintTarget::Role(0),
        BlueprintTarget::Role(1),
        BlueprintTarget::Role(2),
    );
    // Everyone may not send: an announcement channel the Mods and Admins write in.
    assert_eq!(
        channels[1].access,
        [(BlueprintTarget::Everyone, RO), (mods, RW), (admin, RW)]
    );
    assert_eq!(
        channels[1].permissions,
        BlueprintChannelPermissions::FollowCategory
    );
    assert_eq!(
        channels[2].permissions,
        BlueprintChannelPermissions::FollowCategory,
        "overwrite order does not matter"
    );
    // Hidden from everyone: private to the Mods and Admins.
    assert_eq!(channels[5].access, [(mods, RW), (admin, RW)]);
    assert_eq!(
        channels[5].permissions,
        BlueprintChannelPermissions::FollowCategory
    );
    // Open, with its own overridable bits.
    assert_eq!(channels[3].access, [(BlueprintTarget::Everyone, RW)]);
    assert_eq!(
        channels[3].permissions,
        BlueprintChannelPermissions::Own(vec![
            BlueprintOverride {
                target: BlueprintTarget::Everyone,
                allow: RoomPermissions::NONE,
                deny: RoomPermissions::ATTACH_FILES,
            },
            BlueprintOverride {
                target: members,
                allow: RoomPermissions::ADD_REACTIONS,
                deny: RoomPermissions::NONE,
            },
        ])
    );
    // A stage where everyone may not speak: listen-only for everyone.
    assert_eq!(
        channels[7].access,
        [(BlueprintTarget::Everyone, RO), (admin, RW)]
    );
    assert_eq!(channels[6].access, [(BlueprintTarget::Everyone, RW)]);
    // Categories keep only channel-overridable bits: none in this template.
    assert!(
        import
            .blueprint
            .categories
            .iter()
            .all(|category| category.overrides.is_empty())
    );
}

#[test]
fn what_cannot_come_over_is_listed_with_its_reason() {
    let import = fixture();
    let subject = |kind| {
        skips(&import, kind)
            .iter()
            .map(|skip| skip.subject.clone().unwrap_or_default())
            .collect::<Vec<_>>()
    };
    assert_eq!(subject(TemplateSkipKind::MemberOverwrites), ["general"]);
    assert_eq!(
        skips(&import, TemplateSkipKind::MemberOverwrites)[0].details,
        ["1"]
    );
    assert_eq!(subject(TemplateSkipKind::Slowmode), ["general"]);
    assert_eq!(subject(TemplateSkipKind::ForumAsText), ["help"]);
    assert_eq!(subject(TemplateSkipKind::StageAsVoice), ["Stage"]);
    assert_eq!(subject(TemplateSkipKind::VoiceUserLimit), ["Lounge"]);
    assert_eq!(subject(TemplateSkipKind::AgeRestricted), ["rules"]);
    assert_eq!(subject(TemplateSkipKind::RoleIcon), ["Mods"]);
    assert_eq!(subject(TemplateSkipKind::AfkChannel), ["Lounge"]);
    assert_eq!(subject(TemplateSkipKind::VerificationLevel), [""]);
    assert_eq!(subject(TemplateSkipKind::ExplicitContentFilter), [""]);
    assert_eq!(
        skips(&import, TemplateSkipKind::ServerLanguage)[0].details,
        ["en-US"]
    );
    let lost = skips(&import, TemplateSkipKind::ChannelPermissions);
    assert_eq!(lost.len(), 1);
    assert_eq!(lost[0].subject.as_deref(), Some("general"));
    assert_eq!(lost[0].details, ["Embed Links"]);
}

#[test]
fn a_role_hidden_from_an_open_channel_is_listed() {
    let body = r#"{"serialized_source_guild":{
        "roles":[{"id":0,"name":"@everyone","permissions":"3072"},{"id":1,"name":"Muted","permissions":"0"}],
        "channels":[{"id":5,"type":0,"name":"chat","position":0,"permission_overwrites":[
            {"id":1,"type":0,"allow":"0","deny":"2048"}]}]}}"#;
    let import = map_template(&parse_template(body.as_bytes()).unwrap());
    assert_eq!(
        import.blueprint.channels[0].access,
        [(BlueprintTarget::Everyone, RW)]
    );
    let restricted = skips(&import, TemplateSkipKind::RoleRestriction);
    assert_eq!(restricted[0].details, ["Muted"]);
}

#[test]
fn names_are_cleaned_and_cut_to_our_bounds() {
    assert_eq!(
        clean_name("  ｇｅｎｅｒａｌ\u{0}  chat ", 100, "x"),
        "general chat"
    );
    assert_eq!(clean_name("\u{7}", 100, "channel"), "channel");
    let long = "é".repeat(80);
    let cut = clean_name(&long, 100, "x");
    assert_eq!(cut.len(), 100);
    assert!(cut.chars().all(|ch| ch == 'é'));
    assert_eq!(clean_topic("  \n "), None);
}

#[test]
fn every_mapped_bit_lands_on_a_known_permission() {
    for (bit, name, ours) in DISCORD_PERMISSIONS {
        assert!(*bit < 64, "{name}");
        assert!(
            RoomPermissions::ALL_ASSIGNABLE.contains(*ours),
            "{name} maps to a known permission"
        );
    }
    assert!(
        map_overridable(u64::MAX)
            .difference(RoomPermissions::CHANNEL_OVERRIDABLE)
            .bits()
            == 0,
        "overrides use channel-overridable bits only"
    );
}
