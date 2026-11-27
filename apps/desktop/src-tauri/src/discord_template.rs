//! Create a Space from a Discord server template
//! (`docs/design/discord-template-import.md`): the only network code is one
//! GET to discord.com on a person's action.
//!
//! The rules:
//! - the pasted link is read locally (`hub_app::discord_template::template_code`);
//!   a `discord.new` link is never contacted, and the request always goes to
//!   `https://discord.com/api/v10/guilds/templates/<code>`;
//! - no redirects, no proxy, no cookies, a generic user agent,
//!   [`FETCH_TIMEOUT`] for the whole fetch and at most
//!   [`MAX_TEMPLATE_BYTES`] read;
//! - in Private mode (or when that setting could not be read) nothing is sent
//!   until the person confirms that discord.com will see their IP address.
//!
//! The mapped layout waits in session memory for the account that fetched
//! it, so Create builds exactly what the preview showed and the renderer
//! never hands a layout back.

use std::{
    sync::{Mutex, OnceLock},
    time::Duration,
};

use hub_app::{
    BlueprintChannelKind, BlueprintPart, BlueprintTarget, SpaceBlueprint,
    discord_template::{
        self, DiscordTemplateImport, MAX_TEMPLATE_BYTES, TemplateError, TemplateSkip,
        TemplateSkipKind,
    },
};
use hub_core::{
    ids::AccountId, limits::ROOM_NAME_BYTES, room_scoped_control::RoomChannelAccessMode,
    sync::LockExt,
};
use reqwest::{Client, Response, StatusCode, Url, header};
use serde::{Deserialize, Serialize};

use crate::commands::CommandError;
use crate::state::{ConnectionPrivacy, DesktopState};

const FETCH_TIMEOUT: Duration = Duration::from_secs(15);
const TEMPLATE_HOST: &str = "discord.com";
const USER_AGENT: &str = "Mozilla/5.0 (compatible)";

/// Why a template could not be previewed or built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DiscordTemplateError {
    InvalidLink,
    PrivacyRequired,
    NotFound,
    RateLimited,
    Offline,
    TooLarge,
    Invalid,
    NotFetched,
    NameInvalid,
}

impl DiscordTemplateError {
    pub(crate) const fn code(self) -> &'static str {
        match self {
            Self::InvalidLink => "discord_template_invalid_link",
            Self::PrivacyRequired => "discord_template_privacy_required",
            Self::NotFound => "discord_template_not_found",
            Self::RateLimited => "discord_template_rate_limited",
            Self::Offline => "discord_template_offline",
            Self::TooLarge => "discord_template_too_large",
            Self::Invalid => "discord_template_invalid",
            Self::NotFetched => "discord_template_not_fetched",
            Self::NameInvalid => "discord_template_name_invalid",
        }
    }
}

impl From<DiscordTemplateError> for CommandError {
    fn from(error: DiscordTemplateError) -> Self {
        Self::from_code(error.code())
    }
}

impl From<TemplateError> for DiscordTemplateError {
    fn from(error: TemplateError) -> Self {
        match error {
            TemplateError::Invalid => Self::Invalid,
            TemplateError::TooLarge => Self::TooLarge,
        }
    }
}

/// The preview request. `acknowledgeIp` records that the person saw the IP
/// notice; only Private mode asks for it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DiscordTemplatePreviewRequest {
    link: String,
    acknowledge_ip: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiscordTemplatePreview {
    code: String,
    name: String,
    description: Option<String>,
    roles: Vec<PreviewRole>,
    uncategorized: Vec<PreviewChannel>,
    categories: Vec<PreviewCategory>,
    skipped: Vec<PreviewSkip>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PreviewRole {
    name: String,
    /// `0xRRGGBB`, `None` for the default colour.
    color: Option<u32>,
    hoist: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PreviewCategory {
    name: String,
    channels: Vec<PreviewChannel>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PreviewChannel {
    name: String,
    kind: &'static str,
    /// `open`, `read_only` (everyone reads, some roles write) or `private`.
    access: &'static str,
    topic: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PreviewSkip {
    kind: &'static str,
    subject: Option<String>,
    details: Vec<String>,
}

/// What Create built: the new Space and the parts it lacks, each with its
/// error code.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiscordTemplateCreated {
    space_id: String,
    missing: Vec<MissingPart>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct MissingPart {
    part: &'static str,
    name: Option<String>,
    code: &'static str,
}

struct Fetched {
    account: AccountId,
    code: String,
    blueprint: SpaceBlueprint,
}

/// The layout of the last preview, for the account that fetched it. Not
/// persisted: a restart previews again.
fn session() -> &'static Mutex<Option<Fetched>> {
    static SESSION: OnceLock<Mutex<Option<Fetched>>> = OnceLock::new();
    SESSION.get_or_init(|| Mutex::new(None))
}

fn open_account(state: &DesktopState) -> Result<AccountId, CommandError> {
    state
        .event_account_id()
        .ok_or_else(|| CommandError::from_code("account_no_open"))
}

/// Whether a fetch must ask first: Private mode, or a setting that could not
/// be read (fail closed).
fn needs_confirmation(state: &DesktopState) -> bool {
    let privacy = state.connection_privacy_get();
    privacy.connection_privacy == ConnectionPrivacy::Private || privacy.read_failed
}

/// Reads the link, asks first in Private mode, fetches and maps the
/// template, and keeps the layout for Create.
pub(crate) async fn preview(
    state: &DesktopState,
    request: DiscordTemplatePreviewRequest,
) -> Result<DiscordTemplatePreview, CommandError> {
    let account = open_account(state)?;
    let code =
        discord_template::template_code(&request.link).ok_or(DiscordTemplateError::InvalidLink)?;
    if needs_confirmation(state) && !request.acknowledge_ip {
        return Err(DiscordTemplateError::PrivacyRequired.into());
    }
    let bytes = fetch(&code).await?;
    let template = discord_template::parse_template(&bytes).map_err(DiscordTemplateError::from)?;
    let import = discord_template::map_template(&template);
    let view = preview_view(&code, &import);
    *session().lock_unpoisoned() = Some(Fetched {
        account,
        code,
        blueprint: import.blueprint,
    });
    Ok(view)
}

/// Builds the previewed layout as a new Space named `name`.
pub(crate) async fn create(
    state: &DesktopState,
    code: &str,
    name: &str,
) -> Result<DiscordTemplateCreated, CommandError> {
    let account = open_account(state)?;
    let name = name.trim();
    if name.is_empty() || name.len() > ROOM_NAME_BYTES {
        return Err(DiscordTemplateError::NameInvalid.into());
    }
    let mut blueprint = {
        let fetched = session().lock_unpoisoned();
        match fetched.as_ref() {
            Some(fetched) if fetched.account == account && fetched.code == code => {
                fetched.blueprint.clone()
            }
            _ => return Err(DiscordTemplateError::NotFetched.into()),
        }
    };
    name.clone_into(&mut blueprint.name);
    let (room_id, missing) = state
        .scoped_create_space_from_blueprint(&blueprint)
        .await
        .map_err(CommandError::from)?;
    *session().lock_unpoisoned() = None;
    Ok(DiscordTemplateCreated {
        space_id: crate::state::encode_id(room_id.as_bytes()),
        missing: missing
            .into_iter()
            .map(|(part, code)| {
                let (part, name) = part_view(&blueprint, part);
                MissingPart { part, name, code }
            })
            .collect(),
    })
}

fn part_view(blueprint: &SpaceBlueprint, part: BlueprintPart) -> (&'static str, Option<String>) {
    let role = |index: usize| blueprint.roles.get(index).map(|role| role.name.clone());
    let category = |index: usize| {
        blueprint
            .categories
            .get(index)
            .map(|category| category.name.clone())
    };
    let channel = |index: usize| {
        blueprint
            .channels
            .get(index)
            .map(|channel| channel.name.clone())
    };
    match part {
        BlueprintPart::Everyone => ("everyone", None),
        BlueprintPart::Role(index) => ("role", role(index)),
        BlueprintPart::Category(index) => ("category", category(index)),
        BlueprintPart::CategoryPermissions(index) => ("category_permissions", category(index)),
        BlueprintPart::Channel(index) => ("channel", channel(index)),
        BlueprintPart::ChannelTopic(index) => ("channel_topic", channel(index)),
        BlueprintPart::ChannelPlacement(index) => ("channel_placement", channel(index)),
        BlueprintPart::ChannelPermissions(index) => ("channel_permissions", channel(index)),
    }
}

fn preview_view(code: &str, import: &DiscordTemplateImport) -> DiscordTemplatePreview {
    let blueprint = &import.blueprint;
    let channel_view = |channel: &hub_app::BlueprintChannel| PreviewChannel {
        name: channel.name.clone(),
        kind: match channel.kind {
            BlueprintChannelKind::Text => "text",
            BlueprintChannelKind::Voice => "voice",
        },
        access: match channel
            .access
            .iter()
            .find(|(target, _)| *target == BlueprintTarget::Everyone)
        {
            None => "private",
            Some((_, mode)) if *mode == RoomChannelAccessMode::READ_ONLY => "read_only",
            Some(_) => "open",
        },
        topic: channel.topic.clone(),
    };
    DiscordTemplatePreview {
        code: code.to_owned(),
        name: blueprint.name.clone(),
        description: import.description.clone(),
        roles: blueprint
            .roles
            .iter()
            .map(|role| PreviewRole {
                name: role.name.clone(),
                color: role.look.color.map(|color| color.rgb()),
                hoist: role.look.hoist,
            })
            .collect(),
        uncategorized: blueprint
            .channels
            .iter()
            .filter(|channel| channel.category.is_none())
            .map(channel_view)
            .collect(),
        categories: blueprint
            .categories
            .iter()
            .enumerate()
            .map(|(index, category)| PreviewCategory {
                name: category.name.clone(),
                channels: blueprint
                    .channels
                    .iter()
                    .filter(|channel| channel.category == Some(index))
                    .map(channel_view)
                    .collect(),
            })
            .collect(),
        skipped: import.skipped.iter().map(skip_view).collect(),
    }
}

fn skip_view(skip: &TemplateSkip) -> PreviewSkip {
    PreviewSkip {
        kind: skip_kind(skip.kind),
        subject: skip.subject.clone(),
        details: skip.details.clone(),
    }
}

const fn skip_kind(kind: TemplateSkipKind) -> &'static str {
    match kind {
        TemplateSkipKind::AdministratorOnEveryone => "administrator_on_everyone",
        TemplateSkipKind::UnmappedPermissions => "unmapped_permissions",
        TemplateSkipKind::MemberOverwrites => "member_overwrites",
        TemplateSkipKind::ChannelPermissions => "channel_permissions",
        TemplateSkipKind::RoleRestriction => "role_restriction",
        TemplateSkipKind::Slowmode => "slowmode",
        TemplateSkipKind::VoiceUserLimit => "voice_user_limit",
        TemplateSkipKind::AgeRestricted => "age_restricted",
        TemplateSkipKind::ForumAsText => "forum_as_text",
        TemplateSkipKind::StageAsVoice => "stage_as_voice",
        TemplateSkipKind::UnsupportedChannel => "unsupported_channel",
        TemplateSkipKind::AfkChannel => "afk_channel",
        TemplateSkipKind::VerificationLevel => "verification_level",
        TemplateSkipKind::ExplicitContentFilter => "explicit_content_filter",
        TemplateSkipKind::RoleIcon => "role_icon",
        TemplateSkipKind::ServerLanguage => "server_language",
    }
}

/// The template's address, held to https on discord.com.
fn template_url(code: &str) -> Result<Url, DiscordTemplateError> {
    let url = Url::parse(&discord_template::template_api_url(code))
        .map_err(|_| DiscordTemplateError::InvalidLink)?;
    if url.scheme() != "https" || url.host_str() != Some(TEMPLATE_HOST) || url.port().is_some() {
        return Err(DiscordTemplateError::InvalidLink);
    }
    Ok(url)
}

async fn fetch(code: &str) -> Result<Vec<u8>, DiscordTemplateError> {
    let url = template_url(code)?;
    let tls =
        hub_net::endpoint::web_tls_client_config().map_err(|_| DiscordTemplateError::Offline)?;
    let client = Client::builder()
        .tls_backend_preconfigured(tls)
        .no_proxy()
        .connect_timeout(FETCH_TIMEOUT)
        .timeout(FETCH_TIMEOUT)
        .user_agent(USER_AGENT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| DiscordTemplateError::Offline)?;
    let response = client
        .get(url)
        .header(header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|_| DiscordTemplateError::Offline)?;
    status_error(response.status()).map_or(Ok(()), Err)?;
    read_bounded(response, MAX_TEMPLATE_BYTES).await
}

/// The refusal a status answers with; `None` for success. A redirect is
/// never followed.
fn status_error(status: StatusCode) -> Option<DiscordTemplateError> {
    if status.is_success() {
        None
    } else if status == StatusCode::NOT_FOUND {
        Some(DiscordTemplateError::NotFound)
    } else if status == StatusCode::TOO_MANY_REQUESTS {
        Some(DiscordTemplateError::RateLimited)
    } else {
        Some(DiscordTemplateError::Offline)
    }
}

async fn read_bounded(mut response: Response, cap: usize) -> Result<Vec<u8>, DiscordTemplateError> {
    if response
        .content_length()
        .is_some_and(|length| length > cap as u64)
    {
        return Err(DiscordTemplateError::TooLarge);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| DiscordTemplateError::Offline)?
    {
        if chunk.len() > cap.saturating_sub(bytes.len()) {
            return Err(DiscordTemplateError::TooLarge);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_template_url_is_always_https_on_discord_com() {
        let url = template_url("hgM48av5Q69A").unwrap();
        assert_eq!(
            url.as_str(),
            "https://discord.com/api/v10/guilds/templates/hgM48av5Q69A"
        );
    }

    #[test]
    fn statuses_map_to_plain_refusals_and_redirects_are_not_followed() {
        assert_eq!(status_error(StatusCode::OK), None);
        assert_eq!(
            status_error(StatusCode::NOT_FOUND),
            Some(DiscordTemplateError::NotFound)
        );
        assert_eq!(
            status_error(StatusCode::TOO_MANY_REQUESTS),
            Some(DiscordTemplateError::RateLimited)
        );
        assert_eq!(
            status_error(StatusCode::MOVED_PERMANENTLY),
            Some(DiscordTemplateError::Offline)
        );
        assert_eq!(
            status_error(StatusCode::INTERNAL_SERVER_ERROR),
            Some(DiscordTemplateError::Offline)
        );
    }

    #[test]
    fn the_preview_shows_the_tree_access_and_skips() {
        let bytes = include_bytes!("../../../../crates/hub-app/src/discord_template/fixture.json");
        let import =
            discord_template::map_template(&discord_template::parse_template(bytes).unwrap());
        let view = preview_view("hgM48av5Q69A", &import);
        assert_eq!(view.name, "Friendly Community");
        assert_eq!(view.uncategorized.len(), 1);
        assert_eq!(view.categories.len(), 4);
        let information = &view.categories[0];
        assert_eq!(information.channels[0].access, "read_only");
        assert_eq!(view.categories[2].channels[0].access, "private");
        assert_eq!(view.categories[3].channels[0].kind, "voice");
        assert!(
            view.skipped
                .iter()
                .any(|skip| skip.kind == "member_overwrites")
        );
        assert_eq!(view.roles[0].color, Some(0xE7_4C_3C));
    }
}
