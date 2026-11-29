//! A Discord server template, read and mapped to a [`SpaceBlueprint`]
//! (`docs/design/discord-template-import.md`).
//!
//! Pure: [`template_code`] reads a pasted link locally (a `discord.new` link
//! is never contacted), [`parse_template`] reads Discord's JSON under strict
//! bounds, and [`map_template`] maps it to a blueprint plus the list of what
//! cannot come over, each with the reason. The fetch itself lives in the
//! desktop host.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use hub_core::{
    limits::{ROOM_CHANNEL_NAME_BYTES, ROOM_CHANNEL_TOPIC_BYTES, ROOM_NAME_BYTES},
    room_permissions::RoomPermissions,
    room_scoped_control::{RoomChannelAccessMode, RoomRoleColor},
};
use serde::Deserialize;
use unicode_normalization::UnicodeNormalization;

use crate::{
    BlueprintCategory, BlueprintChannel, BlueprintChannelKind, BlueprintChannelPermissions,
    BlueprintOverride, BlueprintRole, BlueprintTarget, ScopedRoleLook, SpaceBlueprint,
};

#[cfg(test)]
mod tests;

/// The most channels (categories included) a template may hold: Discord's own limit.
pub const MAX_TEMPLATE_CHANNELS: usize = 500;
// Never-brick SP-1: a whole template's channels fit one device's creation burst.
const _: () = assert!(MAX_TEMPLATE_CHANNELS <= hub_core::limits::ROOM_CHANNEL_CREATION_BURST);
/// The most roles a template may hold: Discord's own limit.
pub const MAX_TEMPLATE_ROLES: usize = 250;
/// The most permission overwrites one channel may hold.
pub const MAX_CHANNEL_OVERWRITES: usize = 500;
/// The most bytes a template answer may have.
pub const MAX_TEMPLATE_BYTES: usize = 1024 * 1024;

/// The template's API address on discord.com, for a code [`template_code`] read.
#[must_use]
pub fn template_api_url(code: &str) -> String {
    format!("https://discord.com/api/v10/guilds/templates/{code}")
}

/// The template code a pasted link or bare code names: `discord.new/<code>`,
/// `discord.com/template/<code>` (also `ptb.`, `canary.`, `www.` and
/// `discordapp.com`), or the code alone. `None` for anything else.
#[must_use]
pub fn template_code(link: &str) -> Option<String> {
    let link = link.trim();
    let lower = link.to_ascii_lowercase();
    let rest = if lower.starts_with("https://") {
        &link["https://".len()..]
    } else if lower.starts_with("http://") {
        &link["http://".len()..]
    } else if !link.contains('/') && !link.contains('.') {
        return valid_code(link);
    } else {
        link
    };
    let rest = rest.split(['?', '#']).next().unwrap_or_default();
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    if host.contains(['@', ':']) {
        return None;
    }
    let host = host.to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    let path = path.strip_suffix('/').unwrap_or(path);
    let code = match host {
        "discord.new" => path,
        "discord.com" | "ptb.discord.com" | "canary.discord.com" | "discordapp.com" => {
            path.strip_prefix("template/")?
        }
        _ => return None,
    };
    valid_code(code)
}

fn valid_code(code: &str) -> Option<String> {
    ((2..=32).contains(&code.len()) && code.bytes().all(|byte| byte.is_ascii_alphanumeric()))
        .then(|| code.to_owned())
}

/// Why a template answer was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TemplateError {
    #[error("the template is not valid JSON of the expected shape")]
    Invalid,
    #[error("the template is past its bounds")]
    TooLarge,
}

/// A Discord id: a snowflake string, or a small number in a template.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Id(String);

impl<'de> Deserialize<'de> for Id {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Number(u64),
            Text(String),
        }
        Ok(Self(match Raw::deserialize(deserializer)? {
            Raw::Number(number) => number.to_string(),
            Raw::Text(text) => text,
        }))
    }
}

impl Id {
    fn order(&self, other: &Self) -> Ordering {
        match (self.0.parse::<u64>(), other.0.parse::<u64>()) {
            (Ok(left), Ok(right)) => left.cmp(&right),
            _ => self.0.cmp(&other.0),
        }
    }
}

/// A permission mask: a decimal string, or a number.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Bits(u64);

impl<'de> Deserialize<'de> for Bits {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Number(u64),
            Text(String),
        }
        match Raw::deserialize(deserializer)? {
            Raw::Number(number) => Ok(Self(number)),
            Raw::Text(text) => text
                .parse()
                .map(Self)
                .map_err(|_| serde::de::Error::custom("permissions are not a decimal mask")),
        }
    }
}

#[derive(Debug, Deserialize)]
struct RawTemplate {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    serialized_source_guild: RawGuild,
}

#[derive(Debug, Deserialize)]
struct RawGuild {
    #[serde(default)]
    id: Option<Id>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    roles: Vec<RawRole>,
    #[serde(default)]
    channels: Vec<RawChannel>,
    #[serde(default)]
    verification_level: Option<u8>,
    #[serde(default)]
    explicit_content_filter: Option<u8>,
    #[serde(default)]
    afk_channel_id: Option<Id>,
    #[serde(default)]
    preferred_locale: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawRole {
    id: Id,
    #[serde(default)]
    name: String,
    #[serde(default)]
    color: u32,
    #[serde(default)]
    permissions: Bits,
    #[serde(default)]
    hoist: bool,
    #[serde(default)]
    icon: Option<String>,
    #[serde(default)]
    unicode_emoji: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawChannel {
    id: Id,
    #[serde(rename = "type")]
    kind: u8,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    topic: Option<String>,
    #[serde(default)]
    position: i64,
    #[serde(default)]
    parent_id: Option<Id>,
    #[serde(default)]
    user_limit: Option<u32>,
    #[serde(default)]
    rate_limit_per_user: Option<u32>,
    #[serde(default)]
    nsfw: bool,
    #[serde(default)]
    permission_overwrites: Vec<RawOverwrite>,
}

#[derive(Clone, Debug, Deserialize)]
struct RawOverwrite {
    id: Id,
    #[serde(rename = "type")]
    kind: u8,
    #[serde(default)]
    allow: Bits,
    #[serde(default)]
    deny: Bits,
}

/// A template read within its bounds.
#[derive(Debug)]
pub struct DiscordTemplate {
    raw: RawTemplate,
}

/// Reads a template answer: valid JSON of Discord's shape, at most
/// [`MAX_TEMPLATE_BYTES`], [`MAX_TEMPLATE_CHANNELS`] channels,
/// [`MAX_TEMPLATE_ROLES`] roles and [`MAX_CHANNEL_OVERWRITES`] overwrites a
/// channel.
pub fn parse_template(bytes: &[u8]) -> Result<DiscordTemplate, TemplateError> {
    if bytes.len() > MAX_TEMPLATE_BYTES {
        return Err(TemplateError::TooLarge);
    }
    let raw: RawTemplate = serde_json::from_slice(bytes).map_err(|_| TemplateError::Invalid)?;
    let guild = &raw.serialized_source_guild;
    if guild.channels.len() > MAX_TEMPLATE_CHANNELS
        || guild.roles.len() > MAX_TEMPLATE_ROLES
        || guild
            .channels
            .iter()
            .any(|channel| channel.permission_overwrites.len() > MAX_CHANNEL_OVERWRITES)
    {
        return Err(TemplateError::TooLarge);
    }
    Ok(DiscordTemplate { raw })
}

/// Something of the template that does not come over, and why (the kind).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TemplateSkipKind {
    /// Administrator on @everyone would give every member every permission.
    AdministratorOnEveryone,
    /// Discord permissions with no Yappers equivalent, on a role.
    UnmappedPermissions,
    /// Overwrites for single members: they point at people in the Discord server.
    MemberOverwrites,
    /// Channel or category permission overwrites that no Yappers channel setting holds.
    ChannelPermissions,
    /// A role hidden from, or kept read-only in, a channel everyone else uses.
    RoleRestriction,
    Slowmode,
    VoiceUserLimit,
    AgeRestricted,
    /// A stage channel, which comes over as a voice channel.
    StageAsVoice,
    /// A channel type Yappers has no channel for.
    UnsupportedChannel,
    AfkChannel,
    VerificationLevel,
    ExplicitContentFilter,
    RoleIcon,
    ServerLanguage,
}

/// One entry of the "won't come over" list: its kind, what it is about (a
/// role, channel or category name) and details (permission names, values).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TemplateSkip {
    pub kind: TemplateSkipKind,
    pub subject: Option<String>,
    pub details: Vec<String>,
}

/// A template mapped to a Space layout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscordTemplateImport {
    pub blueprint: SpaceBlueprint,
    pub description: Option<String>,
    pub skipped: Vec<TemplateSkip>,
}

const ADMINISTRATOR: u64 = 1 << 3;
const VIEW_CHANNEL: u64 = 1 << 10;
const SEND_MESSAGES: u64 = 1 << 11;
const CONNECT: u64 = 1 << 20;
const SPEAK: u64 = 1 << 21;
/// Overwrite bits the channel's access list carries, never listed as lost.
const ACCESS_BITS: u64 = VIEW_CHANNEL | SEND_MESSAGES | CONNECT | SPEAK;

/// Every Discord permission bit by name, with the Yappers permissions it maps
/// to (`NONE`: no equivalent). Administrator (bit 3) is handled on its own.
pub const DISCORD_PERMISSIONS: &[(u8, &str, RoomPermissions)] = &[
    (0, "Create Invite", RoomPermissions::INVITE),
    (1, "Kick Members", RoomPermissions::KICK),
    (
        2,
        "Ban Members",
        RoomPermissions::BAN.union(RoomPermissions::UNBAN),
    ),
    (3, "Administrator", RoomPermissions::NONE),
    (4, "Manage Channels", RoomPermissions::MANAGE_CHANNELS),
    (
        5,
        "Manage Server",
        RoomPermissions::MANAGE_SPACE
            .union(RoomPermissions::EDIT_INFO)
            .union(RoomPermissions::MODERATE_MESSAGES),
    ),
    (6, "Add Reactions", RoomPermissions::ADD_REACTIONS),
    (7, "View Audit Log", RoomPermissions::NONE),
    (8, "Priority Speaker", RoomPermissions::NONE),
    (9, "Video", RoomPermissions::STREAM),
    (10, "View Channels", RoomPermissions::VIEW_CHANNEL),
    (11, "Send Messages", RoomPermissions::SEND_MESSAGE),
    (12, "Send Text-to-Speech Messages", RoomPermissions::NONE),
    (
        13,
        "Manage Messages",
        RoomPermissions::DELETE_OTHERS_MESSAGES.union(RoomPermissions::PIN_MESSAGES),
    ),
    (14, "Embed Links", RoomPermissions::NONE),
    (15, "Attach Files", RoomPermissions::ATTACH_FILES),
    (16, "Read Message History", RoomPermissions::NONE),
    (17, "Mention @everyone", RoomPermissions::NONE),
    (18, "Use External Emoji", RoomPermissions::NONE),
    (19, "View Server Insights", RoomPermissions::NONE),
    (20, "Connect", RoomPermissions::JOIN_VOICE),
    (21, "Speak", RoomPermissions::SPEAK),
    (22, "Mute Members", RoomPermissions::NONE),
    (23, "Deafen Members", RoomPermissions::NONE),
    (24, "Move Members", RoomPermissions::NONE),
    (25, "Use Voice Activity", RoomPermissions::NONE),
    (26, "Change Nickname", RoomPermissions::NONE),
    (27, "Manage Nicknames", RoomPermissions::NONE),
    (28, "Manage Roles", RoomPermissions::MANAGE_ROLES),
    (29, "Manage Webhooks", RoomPermissions::NONE),
    (
        30,
        "Manage Expressions",
        RoomPermissions::MANAGE_EXPRESSIONS.union(RoomPermissions::MANAGE_SOUNDS),
    ),
    (31, "Use Application Commands", RoomPermissions::NONE),
    (32, "Request to Speak", RoomPermissions::NONE),
    (33, "Manage Events", RoomPermissions::NONE),
    (34, "Manage Threads", RoomPermissions::NONE),
    (35, "Create Public Threads", RoomPermissions::NONE),
    (36, "Create Private Threads", RoomPermissions::NONE),
    (37, "Use External Stickers", RoomPermissions::NONE),
    (38, "Send Messages in Threads", RoomPermissions::NONE),
    (39, "Use Activities", RoomPermissions::NONE),
    (40, "Timeout Members", RoomPermissions::NONE),
    (
        41,
        "View Creator Monetization Analytics",
        RoomPermissions::NONE,
    ),
    (42, "Use Soundboard", RoomPermissions::USE_SOUNDBOARD),
    (43, "Create Expressions", RoomPermissions::NONE),
    (44, "Create Events", RoomPermissions::NONE),
    (45, "Use External Sounds", RoomPermissions::NONE),
    (46, "Send Voice Messages", RoomPermissions::NONE),
    (49, "Create Polls", RoomPermissions::NONE),
    (50, "Use External Apps", RoomPermissions::NONE),
    (51, "Pin Messages", RoomPermissions::PIN_MESSAGES),
];

/// The Discord overwrite bits a Yappers channel override holds, and what they become.
const OVERRIDABLE: &[(u64, RoomPermissions)] = &[
    (1 << 6, RoomPermissions::ADD_REACTIONS),
    (1 << 9, RoomPermissions::STREAM),
    (1 << 15, RoomPermissions::ATTACH_FILES),
    (1 << 51, RoomPermissions::PIN_MESSAGES),
];
const OVERRIDABLE_BITS: u64 = (1 << 6) | (1 << 9) | (1 << 15) | (1 << 51);

fn permission_name(bit: u8) -> String {
    DISCORD_PERMISSIONS
        .iter()
        .find(|(known, _, _)| *known == bit)
        .map_or_else(
            || format!("Permission {bit}"),
            |(_, name, _)| (*name).to_owned(),
        )
}

/// The Yappers mask `bits` maps to, and the names of the bits with no
/// equivalent (Administrator excluded: the caller decides it).
fn map_bits(bits: u64) -> (RoomPermissions, Vec<String>) {
    let mut mapped = RoomPermissions::NONE;
    let mut unmapped = Vec::new();
    for bit in 0..64_u8 {
        if bits & (1 << bit) == 0 || u64::from(bit) == 3 {
            continue;
        }
        match DISCORD_PERMISSIONS
            .iter()
            .find(|(known, _, _)| *known == bit)
        {
            Some((_, _, ours)) if *ours != RoomPermissions::NONE => mapped = mapped.union(*ours),
            _ => unmapped.push(permission_name(bit)),
        }
    }
    (mapped, unmapped)
}

fn map_overridable(bits: u64) -> RoomPermissions {
    OVERRIDABLE
        .iter()
        .filter(|(discord, _)| bits & discord != 0)
        .fold(RoomPermissions::NONE, |mask, (_, ours)| mask.union(*ours))
}

fn bit_names(bits: u64) -> Vec<String> {
    (0..64_u8)
        .filter(|bit| bits & (1 << bit) != 0)
        .map(permission_name)
        .collect()
}

/// `text` as a Yappers name: compatibility-normalised (so fancy Unicode
/// lettering becomes plain letters), control characters dropped, runs of
/// white space made one space, trimmed and cut to `max` bytes on a character
/// boundary; `fallback` when nothing is left.
fn clean_name(text: &str, max: usize, fallback: &str) -> String {
    let normalised: String = text.nfkc().filter(|ch| !ch.is_control()).collect();
    let joined = normalised.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut = clamp_bytes(&joined, max);
    if cut.is_empty() {
        fallback.to_owned()
    } else {
        cut.to_owned()
    }
}

fn clean_topic(text: &str) -> Option<String> {
    let kept: String = text
        .chars()
        .filter(|ch| *ch == '\n' || !ch.is_control())
        .collect();
    let cut = clamp_bytes(kept.trim(), ROOM_CHANNEL_TOPIC_BYTES);
    (!cut.is_empty()).then(|| cut.to_owned())
}

fn clamp_bytes(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].trim_end()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Text,
    Voice,
    /// docs/design/threads.md: a forum (15) or media (16) channel.
    Forum,
}

/// One channel's or category's role overwrites, resolved against the roles.
struct Overwrites {
    everyone: (u64, u64),
    /// (role index, allow, deny), in the template's order.
    roles: Vec<(usize, u64, u64)>,
    members: usize,
}

impl Overwrites {
    fn new(raw: &[RawOverwrite], everyone_id: &Id, role_index: &BTreeMap<String, usize>) -> Self {
        let mut overwrites = Self {
            everyone: (0, 0),
            roles: Vec::new(),
            members: 0,
        };
        for overwrite in raw {
            if overwrite.kind == 1 {
                overwrites.members += 1;
            } else if overwrite.kind != 0 {
                continue;
            } else if overwrite.id == *everyone_id {
                overwrites.everyone = (overwrite.allow.0, overwrite.deny.0);
            } else if let Some(&index) = role_index.get(&overwrite.id.0) {
                overwrites
                    .roles
                    .push((index, overwrite.allow.0, overwrite.deny.0));
            }
        }
        overwrites
    }

    /// The channel-overridable part as Yappers overrides.
    fn overrides(&self) -> Vec<BlueprintOverride> {
        let everyone = std::iter::once((BlueprintTarget::Everyone, self.everyone));
        let roles = self
            .roles
            .iter()
            .map(|&(index, allow, deny)| (BlueprintTarget::Role(index), (allow, deny)));
        everyone
            .chain(roles)
            .filter_map(|(target, (allow, deny))| {
                let allow = map_overridable(allow);
                let deny = map_overridable(deny).difference(allow);
                (allow != RoomPermissions::NONE || deny != RoomPermissions::NONE).then_some(
                    BlueprintOverride {
                        target,
                        allow,
                        deny,
                    },
                )
            })
            .collect()
    }

    /// The overwrite bits no Yappers setting holds.
    fn lost_bits(&self) -> u64 {
        let everyone = self.everyone.0 | self.everyone.1;
        self.roles
            .iter()
            .fold(everyone, |bits, (_, allow, deny)| bits | allow | deny)
            & !ACCESS_BITS
            & !OVERRIDABLE_BITS
    }
}

/// Whether everyone holds every bit of `bits` here, by Discord's rule: the
/// base mask, less the @everyone overwrite's deny, plus its allow.
fn everyone_has(base: u64, overwrites: &Overwrites, bits: u64) -> bool {
    let (allow, deny) = overwrites.everyone;
    ((base & !deny) | allow) & bits == bits
}

/// Whether role overwrite (allow, deny) leaves its holders every bit of
/// `bits`, after the @everyone result `everyone_ok` for each.
fn role_has(base: u64, overwrites: &Overwrites, allow: u64, deny: u64, bits: u64) -> bool {
    (0..64)
        .map(|bit| 1_u64 << bit)
        .filter(|bit| bits & bit != 0)
        .all(|bit| allow & bit != 0 || (everyone_has(base, overwrites, bit) && deny & bit == 0))
}

struct AccessOutcome {
    access: Vec<(BlueprintTarget, RoomChannelAccessMode)>,
    restricted: Vec<usize>,
}

/// The access list a channel's overwrites come to (see the design note):
/// hidden from everyone is private, open to the roles let in; everyone in but
/// unable to write is an announcement channel with the roles that may write;
/// otherwise open. Roles with Administrator are let in and write everywhere.
fn access_for(kind: Kind, base: u64, overwrites: &Overwrites, admins: &[usize]) -> AccessOutcome {
    let (gate, write) = match kind {
        Kind::Text | Kind::Forum => (VIEW_CHANNEL, SEND_MESSAGES),
        Kind::Voice => (VIEW_CHANNEL | CONNECT, SPEAK),
    };
    let role_overwrite = |index: usize| {
        overwrites
            .roles
            .iter()
            .find(|(role, _, _)| *role == index)
            .map_or((0, 0), |&(_, allow, deny)| (allow, deny))
    };
    let mut roles: Vec<usize> = overwrites
        .roles
        .iter()
        .map(|(index, _, _)| *index)
        .collect();
    for admin in admins {
        if !roles.contains(admin) {
            roles.push(*admin);
        }
    }
    let mut access = Vec::new();
    let mut restricted = Vec::new();
    if !everyone_has(base, overwrites, gate) {
        for index in roles {
            let (allow, deny) = role_overwrite(index);
            let admin = admins.contains(&index);
            if !admin && !role_has(base, overwrites, allow, deny, gate) {
                continue;
            }
            let mode = if admin || role_has(base, overwrites, allow, deny, write) {
                RoomChannelAccessMode::READ_WRITE
            } else {
                RoomChannelAccessMode::READ_ONLY
            };
            access.push((BlueprintTarget::Role(index), mode));
        }
    } else if !everyone_has(base, overwrites, write) {
        access.push((BlueprintTarget::Everyone, RoomChannelAccessMode::READ_ONLY));
        for index in roles {
            let (allow, deny) = role_overwrite(index);
            let admin = admins.contains(&index);
            if admin
                || (role_has(base, overwrites, allow, deny, gate)
                    && role_has(base, overwrites, allow, deny, write))
            {
                access.push((
                    BlueprintTarget::Role(index),
                    RoomChannelAccessMode::READ_WRITE,
                ));
            } else if !role_has(base, overwrites, allow, deny, gate) {
                restricted.push(index);
            }
        }
    } else {
        access.push((BlueprintTarget::Everyone, RoomChannelAccessMode::READ_WRITE));
        for &(index, allow, deny) in &overwrites.roles {
            let full = role_has(base, overwrites, allow, deny, gate)
                && role_has(base, overwrites, allow, deny, write);
            if !full && !admins.contains(&index) {
                restricted.push(index);
            }
        }
    }
    AccessOutcome { access, restricted }
}

fn normalised_overwrites(raw: &[RawOverwrite]) -> Vec<(u8, String, u64, u64)> {
    let mut list: Vec<_> = raw
        .iter()
        .map(|overwrite| {
            (
                overwrite.kind,
                overwrite.id.0.clone(),
                overwrite.allow.0,
                overwrite.deny.0,
            )
        })
        .collect();
    list.sort();
    list
}

/// Maps a template to a Space layout and the list of what does not come
/// over. Pure; see the design note for every rule.
#[must_use]
pub fn map_template(template: &DiscordTemplate) -> DiscordTemplateImport {
    let raw = &template.raw;
    let guild = &raw.serialized_source_guild;
    let mut skipped = Vec::new();
    let mut skip = |kind, subject: Option<&str>, details: Vec<String>| {
        skipped.push(TemplateSkip {
            kind,
            subject: subject.map(str::to_owned),
            details,
        });
    };

    // @everyone is the role whose id is the guild's (0 in a template).
    let everyone_id = guild.id.clone().unwrap_or_else(|| Id("0".to_owned()));
    let everyone_role = guild.roles.iter().find(|role| role.id == everyone_id);
    let everyone_base = everyone_role.map_or(0, |role| role.permissions.0);
    let everyone = everyone_role.map(|role| {
        if role.permissions.0 & ADMINISTRATOR != 0 {
            skip(
                TemplateSkipKind::AdministratorOnEveryone,
                Some("@everyone"),
                Vec::new(),
            );
        }
        let (mask, unmapped) = map_bits(role.permissions.0);
        if !unmapped.is_empty() {
            skip(
                TemplateSkipKind::UnmappedPermissions,
                Some("@everyone"),
                unmapped,
            );
        }
        mask
    });

    let mut roles = Vec::new();
    let mut role_index = BTreeMap::new();
    let mut admins = Vec::new();
    // A template lists roles lowest first (@everyone, at the bottom, is
    // first); Yappers ranks the first defined highest, so they go in reversed.
    for role in guild
        .roles
        .iter()
        .rev()
        .filter(|role| role.id != everyone_id)
    {
        let name = clean_name(&role.name, ROOM_CHANNEL_NAME_BYTES, "role");
        let permissions = if role.permissions.0 & ADMINISTRATOR != 0 {
            admins.push(roles.len());
            RoomPermissions::ALL_ASSIGNABLE
        } else {
            let (mask, unmapped) = map_bits(role.permissions.0);
            if !unmapped.is_empty() {
                skip(TemplateSkipKind::UnmappedPermissions, Some(&name), unmapped);
            }
            mask
        };
        if role.icon.as_deref().is_some_and(|icon| !icon.is_empty())
            || role
                .unicode_emoji
                .as_deref()
                .is_some_and(|emoji| !emoji.is_empty())
        {
            skip(TemplateSkipKind::RoleIcon, Some(&name), Vec::new());
        }
        role_index.insert(role.id.0.clone(), roles.len());
        roles.push(BlueprintRole {
            name,
            permissions,
            look: ScopedRoleLook {
                color: (role.color != 0)
                    .then(|| RoomRoleColor::new(role.color).ok())
                    .flatten(),
                badge: None,
                hoist: role.hoist,
            },
        });
    }
    let role_name = |index: usize| roles[index].name.clone();

    // Categories by (position, id); channels grouped under them.
    let mut category_list: Vec<&RawChannel> = guild
        .channels
        .iter()
        .filter(|channel| channel.kind == 4)
        .collect();
    category_list.sort_by(|left, right| {
        left.position
            .cmp(&right.position)
            .then_with(|| left.id.order(&right.id))
    });
    let mut categories = Vec::new();
    let mut category_index = BTreeMap::new();
    for raw_category in &category_list {
        let name = clean_name(
            raw_category.name.as_deref().unwrap_or_default(),
            ROOM_CHANNEL_NAME_BYTES,
            "category",
        );
        let overwrites = Overwrites::new(
            &raw_category.permission_overwrites,
            &everyone_id,
            &role_index,
        );
        if overwrites.members > 0 {
            skip(
                TemplateSkipKind::MemberOverwrites,
                Some(&name),
                vec![overwrites.members.to_string()],
            );
        }
        let lost = overwrites.lost_bits();
        if lost != 0 {
            skip(
                TemplateSkipKind::ChannelPermissions,
                Some(&name),
                bit_names(lost),
            );
        }
        category_index.insert(raw_category.id.0.clone(), categories.len());
        categories.push(BlueprintCategory {
            name,
            overrides: overwrites.overrides(),
        });
    }

    let mut channel_list: Vec<(Option<usize>, Kind, &RawChannel)> = Vec::new();
    for channel in guild.channels.iter().filter(|channel| channel.kind != 4) {
        let name = clean_name(
            channel.name.as_deref().unwrap_or_default(),
            ROOM_CHANNEL_NAME_BYTES,
            "channel",
        );
        let kind = match channel.kind {
            0 | 5 => Kind::Text,
            15 | 16 => Kind::Forum,
            2 => Kind::Voice,
            13 => {
                skip(TemplateSkipKind::StageAsVoice, Some(&name), Vec::new());
                Kind::Voice
            }
            _ => {
                skip(
                    TemplateSkipKind::UnsupportedChannel,
                    Some(&name),
                    Vec::new(),
                );
                continue;
            }
        };
        let category = channel
            .parent_id
            .as_ref()
            .and_then(|parent| category_index.get(&parent.0).copied());
        channel_list.push((category, kind, channel));
    }
    // Uncategorised first, then each category; text before voice, as Discord lists them.
    channel_list.sort_by(|left, right| {
        let bucket = |category: Option<usize>| category.map_or(0, |index| index + 1);
        bucket(left.0)
            .cmp(&bucket(right.0))
            .then_with(|| (left.1 == Kind::Voice).cmp(&(right.1 == Kind::Voice)))
            .then_with(|| left.2.position.cmp(&right.2.position))
            .then_with(|| left.2.id.order(&right.2.id))
    });

    let mut channels = Vec::new();
    for (category, kind, channel) in channel_list {
        let name = clean_name(
            channel.name.as_deref().unwrap_or_default(),
            ROOM_CHANNEL_NAME_BYTES,
            "channel",
        );
        let overwrites = Overwrites::new(&channel.permission_overwrites, &everyone_id, &role_index);
        if overwrites.members > 0 {
            skip(
                TemplateSkipKind::MemberOverwrites,
                Some(&name),
                vec![overwrites.members.to_string()],
            );
        }
        let outcome = access_for(kind, everyone_base, &overwrites, &admins);
        if !outcome.restricted.is_empty() {
            skip(
                TemplateSkipKind::RoleRestriction,
                Some(&name),
                outcome
                    .restricted
                    .iter()
                    .map(|&index| role_name(index))
                    .collect(),
            );
        }
        let synced = category.is_some_and(|index| {
            normalised_overwrites(&category_list[index].permission_overwrites)
                == normalised_overwrites(&channel.permission_overwrites)
        });
        if !synced {
            let lost = overwrites.lost_bits();
            if lost != 0 {
                skip(
                    TemplateSkipKind::ChannelPermissions,
                    Some(&name),
                    bit_names(lost),
                );
            }
        }
        if let Some(seconds) = channel.rate_limit_per_user.filter(|seconds| *seconds > 0) {
            skip(
                TemplateSkipKind::Slowmode,
                Some(&name),
                vec![seconds.to_string()],
            );
        }
        if kind == Kind::Voice
            && let Some(limit) = channel.user_limit.filter(|limit| *limit > 0)
        {
            skip(
                TemplateSkipKind::VoiceUserLimit,
                Some(&name),
                vec![limit.to_string()],
            );
        }
        if channel.nsfw {
            skip(TemplateSkipKind::AgeRestricted, Some(&name), Vec::new());
        }
        channels.push(BlueprintChannel {
            name,
            kind: match kind {
                Kind::Text => BlueprintChannelKind::Text,
                Kind::Voice => BlueprintChannelKind::Voice,
                Kind::Forum => BlueprintChannelKind::Forum,
            },
            topic: (kind != Kind::Voice)
                .then(|| channel.topic.as_deref().and_then(clean_topic))
                .flatten(),
            category,
            access: outcome.access,
            permissions: if synced {
                BlueprintChannelPermissions::FollowCategory
            } else {
                BlueprintChannelPermissions::Own(overwrites.overrides())
            },
        });
    }

    if let Some(afk) = &guild.afk_channel_id {
        let name = guild
            .channels
            .iter()
            .find(|channel| channel.id == *afk)
            .and_then(|channel| channel.name.as_deref())
            .map(|name| clean_name(name, ROOM_CHANNEL_NAME_BYTES, "channel"));
        skip(TemplateSkipKind::AfkChannel, name.as_deref(), Vec::new());
    }
    if let Some(level) = guild.verification_level.filter(|level| *level > 0) {
        skip(
            TemplateSkipKind::VerificationLevel,
            None,
            vec![level.to_string()],
        );
    }
    if let Some(level) = guild.explicit_content_filter.filter(|level| *level > 0) {
        skip(
            TemplateSkipKind::ExplicitContentFilter,
            None,
            vec![level.to_string()],
        );
    }
    if let Some(locale) = guild
        .preferred_locale
        .as_deref()
        .filter(|locale| !locale.is_empty())
    {
        skip(
            TemplateSkipKind::ServerLanguage,
            None,
            vec![clean_name(locale, 32, "")],
        );
    }

    let name = guild
        .name
        .as_deref()
        .or(raw.name.as_deref())
        .unwrap_or_default();
    let description = guild
        .description
        .as_deref()
        .or(raw.description.as_deref())
        .and_then(clean_topic);
    DiscordTemplateImport {
        blueprint: SpaceBlueprint {
            name: clean_name(name, ROOM_NAME_BYTES, "Space"),
            everyone,
            roles,
            categories,
            channels,
        },
        description,
        skipped,
    }
}
