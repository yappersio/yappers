//! Bot protocol version 1 (`docs/bots.md`): one UTF-8 JSON object per line, server to bot on
//! stdin, bot to server on stdout. Every object carries `"v":1` and a `"type"`; unknown types
//! and fields are ignored both ways.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use hub_core::{
    bot_messages::{
        BotButton, BotButtonExt, BotButtonStyle, BotComponentRow, BotComponentRowExt, BotEmbed,
        BotEmbedColor, BotEmbedExt, BotEmbedField, BotSelect, BotSelectExt, BotSelectOption,
    },
    bounded::{BoundedString, BoundedVec},
};

pub const VERSION: u64 = 1;
/// The longest line either side sends; a longer one is dropped and logged.
pub const MAX_LINE: usize = 256 * 1024;
/// At most this many commands a bot registers, each with at most [`MAX_OPTIONS`] options.
pub const MAX_COMMANDS: usize = 50;
pub const MAX_OPTIONS: usize = 25;
/// At most this many component custom-id prefixes and Yapp methods one script declares.
pub const MAX_COMPONENT_PREFIXES: usize = 64;
pub const MAX_YAPP_METHODS: usize = 256;
pub const MAX_METHOD_ROLES: usize = 16;
/// The longest custom-id prefix a bot declares.
pub const MAX_PREFIX_BYTES: usize = 64;
const MAX_DESCRIPTION: usize = 100;

/// The event a subscription names, canonicalized (`message` is the short alias for
/// `message_created`), or `None` for one this protocol does not have.
pub fn canonical_event(name: &str) -> Option<&'static str> {
    match name {
        "message" => Some("message_created"),
        "message_created" => Some("message_created"),
        "message_edited" => Some("message_edited"),
        "message_deleted" => Some("message_deleted"),
        "reaction_added" => Some("reaction_added"),
        "reaction_removed" => Some("reaction_removed"),
        "member_joined" => Some("member_joined"),
        "member_left" => Some("member_left"),
        "member_kicked" => Some("member_kicked"),
        "member_banned" => Some("member_banned"),
        "thread_created" => Some("thread_created"),
        "command" => Some("command"),
        "yapp_update" => Some("yapp_update"),
        "poll_closed" => Some("poll_closed"),
        "interaction" => Some("interaction"),
        // Lifecycle events and ticks are addressed to the bot: a filter never drops them, but
        // naming them is not an error.
        "ready" => Some("ready"),
        "stop" => Some("stop"),
        "space_joined" => Some("space_joined"),
        "space_synced" => Some("space_synced"),
        "space_left" => Some("space_left"),
        "tick" => Some("tick"),
        _ => None,
    }
}

/// The error codes a refused command answers with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorCode {
    Forbidden,
    RateLimited,
    NotFound,
    Invalid,
    TimedOut,
    Paced,
    BlockedByAutomod,
    /// The bot's key-value store is full.
    Quota,
    Internal,
}

impl ErrorCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Forbidden => "forbidden",
            Self::RateLimited => "rate_limited",
            Self::NotFound => "not_found",
            Self::Invalid => "invalid",
            Self::TimedOut => "timed_out",
            Self::Paced => "paced",
            Self::BlockedByAutomod => "blocked_by_automod",
            Self::Quota => "quota",
            Self::Internal => "internal",
        }
    }

    /// The protocol code for one of the app's stable refusal codes.
    pub fn from_app(code: &str) -> Self {
        match code {
            "scoped_send_paced" => Self::Paced,
            "scoped_word_filter_blocked"
            | "scoped_newcomer_probation"
            | "scoped_attachment_newcomer_held" => Self::BlockedByAutomod,
            "scoped_rejected"
            | "scoped_no_channel_access"
            | "scoped_not_member"
            | "scoped_mirror_not_permitted"
            | "scoped_timed_out"
            | "scoped_space_locked_down" => Self::Forbidden,
            "scoped_not_found" => Self::NotFound,
            code if code.ends_with("invalid_input")
                || code.starts_with("invalid_")
                || code == "scoped_reply_target_outside_channel"
                || code == "scoped_change_too_large" =>
            {
                Self::Invalid
            }
            _ => Self::Internal,
        }
    }
}

/// A refusal: its code and a human message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub code: ErrorCode,
    pub message: String,
}

impl Refusal {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Invalid, message)
    }
}

/// One option of a typed slash command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandOption {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(rename = "type")]
    pub kind: OptionKind,
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<Choice>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptionKind {
    String,
    Integer,
    Number,
    Boolean,
    User,
    Channel,
    Role,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub name: String,
    pub value: Value,
}

/// One slash command a bot registers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlashCommand {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<CommandOption>,
    /// Only the Space's owner or an Admin may invoke it (typed or run by the bot's AI agent on
    /// their behalf); the host refuses anyone else before the script sees it. Not published.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub admin: bool,
    /// It deletes or takes something away: the AI agent's `run_command` waits for the owner's
    /// approval (while approval is on). Not published.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub destructive: bool,
}

/// A command or option name: 1 to 32 characters of `[a-z0-9_-]`.
pub fn valid_name(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

/// One embed a bot sends (`docs/bots.md`, "Embeds and components"). Its fields are the
/// friendly wire shape; [`Self::into_embed`] builds the hub-core carrier.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct MessageEmbed {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub color: Option<EmbedColor>,
    #[serde(default)]
    pub fields: Vec<MessageEmbedField>,
    #[serde(default)]
    pub footer: Option<String>,
    #[serde(default)]
    pub thumbnail: Option<u8>,
    #[serde(default)]
    pub timestamp_ms: Option<u64>,
}

/// An embed's colour: an accent index 0 to 7, `#rrggbb`, or `0xRRGGBB`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum EmbedColor {
    Number(u32),
    Hex(String),
}

impl EmbedColor {
    fn into_color(self) -> Result<BotEmbedColor, String> {
        let (kind, value) = match self {
            Self::Number(value) if value < 8 => (BotEmbedColor::ACCENT, value),
            Self::Number(value) if value <= 0x00ff_ffff => (BotEmbedColor::RGB, value),
            Self::Number(_) => return Err("a colour is an accent 0 to 7 or 0xRRGGBB".into()),
            Self::Hex(text) => {
                let digits = text.strip_prefix('#').unwrap_or(&text);
                let value = u32::from_str_radix(digits, 16)
                    .ok()
                    .filter(|_| digits.len() == 6)
                    .ok_or("a colour is an accent 0 to 7, #rrggbb or 0xRRGGBB")?;
                (BotEmbedColor::RGB, value)
            }
        };
        Ok(BotEmbedColor { kind, value })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct MessageEmbedField {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub inline: bool,
}

fn bounded<const N: usize>(
    field: &str,
    value: Option<String>,
) -> Result<Option<BoundedString<N>>, String> {
    value
        .map(|value| {
            BoundedString::new(value).map_err(|_| format!("{field} is longer than {N} bytes"))
        })
        .transpose()
}

impl MessageEmbed {
    /// The hub-core embed, with every text at its own bound.
    pub fn into_embed(self) -> Result<BotEmbed, String> {
        let fields = self
            .fields
            .into_iter()
            .map(|field| {
                Ok(BotEmbedField {
                    name: BoundedString::new(field.name).map_err(|_| "a field name is too long")?,
                    value: BoundedString::new(field.value)
                        .map_err(|_| "a field value is too long")?,
                    inline: field.inline,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(BotEmbed {
            title: bounded("title", self.title)?,
            description: bounded("description", self.description)?,
            url: bounded("url", self.url)?,
            color: self.color.map(EmbedColor::into_color).transpose()?,
            fields: BoundedVec::new(fields).map_err(|_| "an embed has at most 10 fields")?,
            footer: bounded("footer", self.footer)?,
            thumbnail: self.thumbnail,
            timestamp_ms: self.timestamp_ms,
            ext: BotEmbedExt::default(),
        })
    }
}

/// One row of components: up to five buttons, or exactly one select menu.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct ComponentRow {
    #[serde(default)]
    pub buttons: Vec<ComponentButton>,
    #[serde(default)]
    pub select: Option<ComponentSelect>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct ComponentButton {
    #[serde(default)]
    pub style: Option<ButtonStyle>,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub custom_id: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub disabled: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum ButtonStyle {
    Name(String),
    Number(u8),
}

impl ButtonStyle {
    fn into_style(self) -> Result<BotButtonStyle, String> {
        let value = match self {
            Self::Number(value) => value,
            Self::Name(name) => match name.as_str() {
                "primary" => 1,
                "secondary" => 2,
                "success" => 3,
                "danger" => 4,
                "link" => 5,
                _ => return Err(format!("unknown button style {name:?}")),
            },
        };
        if (1..=5).contains(&value) {
            Ok(BotButtonStyle(value))
        } else {
            Err("a button style is primary, secondary, success, danger or link".into())
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct ComponentSelect {
    #[serde(default)]
    pub custom_id: String,
    #[serde(default)]
    pub placeholder: Option<String>,
    #[serde(default)]
    pub options: Vec<SelectOption>,
    #[serde(default)]
    pub min: Option<u8>,
    #[serde(default)]
    pub max: Option<u8>,
    #[serde(default)]
    pub disabled: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct SelectOption {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub description: Option<String>,
}

impl ComponentRow {
    pub fn into_row(self) -> Result<BotComponentRow, String> {
        let buttons = self
            .buttons
            .into_iter()
            .map(|button| {
                Ok(BotButton {
                    style: button
                        .style
                        .map(ButtonStyle::into_style)
                        .transpose()?
                        .unwrap_or(BotButtonStyle::SECONDARY),
                    label: BoundedString::new(button.label)
                        .map_err(|_| "a button label is at most 40 bytes")?,
                    custom_id: bounded("custom_id", button.custom_id)?,
                    url: bounded("url", button.url)?,
                    disabled: button.disabled,
                    ext: BotButtonExt::default(),
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let select = self
            .select
            .map(|select| {
                let min = select.min.unwrap_or(1);
                let max = select.max.unwrap_or(min);
                Ok::<_, String>(BotSelect {
                    custom_id: BoundedString::new(select.custom_id)
                        .map_err(|_| "a select custom id is at most 64 bytes")?,
                    placeholder: bounded("placeholder", select.placeholder)?,
                    options: BoundedVec::new(
                        select
                            .options
                            .into_iter()
                            .map(|option| {
                                Ok(BotSelectOption {
                                    label: BoundedString::new(option.label).map_err(
                                        |_| "a select option label is at most 100 bytes",
                                    )?,
                                    value: BoundedString::new(option.value).map_err(
                                        |_| "a select option value is at most 100 bytes",
                                    )?,
                                    description: bounded("description", option.description)?,
                                })
                            })
                            .collect::<Result<Vec<_>, String>>()?,
                    )
                    .map_err(|_| "a select menu offers at most 25 options")?,
                    min,
                    max,
                    disabled: select.disabled,
                    ext: BotSelectExt::default(),
                })
            })
            .transpose()?;
        Ok(BotComponentRow {
            buttons: BoundedVec::new(buttons).map_err(|_| "a row holds at most five buttons")?,
            select,
            ext: BotComponentRowExt::default(),
        })
    }
}

/// What a script registers for hub interactions (`bot.onComponent` and
/// `bot.yapp(id).handle`). The host turns it into the hub-app declarations.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct HostDeclaration {
    #[serde(default)]
    pub components: Vec<String>,
    #[serde(default)]
    pub yapp: Vec<YappMethodDeclaration>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct YappMethodDeclaration {
    #[serde(default)]
    pub instance: String,
    #[serde(default)]
    pub method: String,
    #[serde(default)]
    pub roles: Vec<String>,
    #[serde(default)]
    pub params: Option<Value>,
    #[serde(default)]
    pub cooldown_ms: u64,
}

/// The embeds of a `send_message` or `edit_message` body, or `None`; `attachments` is how many
/// files that message has (a thumbnail names one by index). Bounds and text are checked here,
/// before anything reaches the account.
pub fn parse_embeds(
    body: &Value,
    field: &str,
    attachments: usize,
) -> Result<Option<hub_core::bot_messages::BotEmbeds>, String> {
    let value = match body.get(field) {
        None | Some(Value::Null) => return Ok(None),
        Some(value) => value,
    };
    if !safe_keys(value) {
        return Err(format!("{field}: a forbidden key"));
    }
    let input: Vec<MessageEmbed> =
        serde_json::from_value(value.clone()).map_err(|error| format!("{field}: {error}"))?;
    let embeds = BoundedVec::new(
        input
            .into_iter()
            .map(MessageEmbed::into_embed)
            .collect::<Result<Vec<_>, String>>()?,
    )
    .map_err(|_| format!("{field}: at most 3 embeds"))?;
    hub_core::bot_messages::validate_embeds(&embeds, attachments)
        .map_err(|error| format!("{field}: {error}"))?;
    Ok(Some(embeds))
}

/// The component rows of a body, or `None`, checked against the hub-core bounds.
pub fn parse_components(
    body: &Value,
    field: &str,
) -> Result<Option<hub_core::bot_messages::BotComponents>, String> {
    let value = match body.get(field) {
        None | Some(Value::Null) => return Ok(None),
        Some(value) => value,
    };
    if !safe_keys(value) {
        return Err(format!("{field}: a forbidden key"));
    }
    let input: Vec<ComponentRow> =
        serde_json::from_value(value.clone()).map_err(|error| format!("{field}: {error}"))?;
    let components = BoundedVec::new(
        input
            .into_iter()
            .map(ComponentRow::into_row)
            .collect::<Result<Vec<_>, String>>()?,
    )
    .map_err(|_| format!("{field}: at most 3 rows"))?;
    hub_core::bot_messages::validate_components(&components)
        .map_err(|error| format!("{field}: {error}"))?;
    Ok(Some(components))
}

/// Checks a registration: names, counts, unique names, choice values of the option's type.
pub fn validate_commands(commands: &[SlashCommand]) -> Result<(), String> {
    if commands.len() > MAX_COMMANDS {
        return Err(format!("at most {MAX_COMMANDS} commands"));
    }
    let mut names = std::collections::BTreeSet::new();
    for command in commands {
        if !valid_name(&command.name) || !names.insert(command.name.as_str()) {
            return Err(format!("bad or repeated command name {:?}", command.name));
        }
        if command.description.chars().count() > MAX_DESCRIPTION {
            return Err(format!("/{}: description too long", command.name));
        }
        if command.options.len() > MAX_OPTIONS {
            return Err(format!("/{}: at most {MAX_OPTIONS} options", command.name));
        }
        let mut options = std::collections::BTreeSet::new();
        for option in &command.options {
            if !valid_name(&option.name) || !options.insert(option.name.as_str()) {
                return Err(format!(
                    "/{}: bad or repeated option name {:?}",
                    command.name, option.name
                ));
            }
            for choice in &option.choices {
                if coerce(option.kind, &choice.value).is_none() {
                    return Err(format!(
                        "/{} {}: a choice's value is not of the option's type",
                        command.name, option.name
                    ));
                }
            }
        }
    }
    Ok(())
}

/// `commands` (checked by [`validate_commands`]) as the signed-profile command list members'
/// pickers read: an empty description shows the command's name, required options come first,
/// and a choice's value is its canonical text.
pub fn command_list(
    commands: &[SlashCommand],
) -> Result<hub_core::bot_commands::BotCommandList, String> {
    use hub_core::bot_commands::{
        BotCommand, BotCommandExt, BotCommandList, BotCommandListExt, BotCommandName,
        BotCommandOption, BotCommandOptionExt, BotOptionChoice, BotOptionKind,
    };
    let text = |text: &str, fallback: &str| {
        let shown = if text.trim().is_empty() {
            fallback
        } else {
            text
        };
        BoundedString::new(shown.to_owned()).map_err(|_| format!("{shown:?} is too long"))
    };
    let name = |name: &str| BotCommandName::new(name).ok_or_else(|| format!("bad name {name:?}"));
    let mut list = Vec::with_capacity(commands.len());
    for command in commands {
        let mut options: Vec<&CommandOption> = command.options.iter().collect();
        options.sort_by_key(|option| !option.required);
        let mut built = Vec::with_capacity(options.len());
        for option in options {
            let mut choices = Vec::with_capacity(option.choices.len());
            for choice in &option.choices {
                let value = match &choice.value {
                    Value::String(value) => value.clone(),
                    other => other.to_string(),
                };
                choices.push(BotOptionChoice {
                    name: text(&choice.name, &value)?,
                    value: BoundedString::new(value)
                        .map_err(|_| "a choice value is too long".to_owned())?,
                });
            }
            built.push(BotCommandOption {
                name: name(&option.name)?,
                description: text(&option.description, &option.name)?,
                kind: match option.kind {
                    OptionKind::String => BotOptionKind::STRING,
                    OptionKind::Integer => BotOptionKind::INTEGER,
                    OptionKind::Number => BotOptionKind::NUMBER,
                    OptionKind::Boolean => BotOptionKind::BOOLEAN,
                    OptionKind::User => BotOptionKind::USER,
                    OptionKind::Channel => BotOptionKind::CHANNEL,
                    OptionKind::Role => BotOptionKind::ROLE,
                },
                required: option.required,
                choices: BoundedVec::new(choices).map_err(|_| "too many choices".to_owned())?,
                ext: BotCommandOptionExt::default(),
            });
        }
        list.push(BotCommand {
            name: name(&command.name)?,
            description: text(&command.description, &command.name)?,
            options: BoundedVec::new(built).map_err(|_| "too many options".to_owned())?,
            ext: BotCommandExt::default(),
        });
    }
    let list = BotCommandList {
        version: hub_core::wire::WireVersion::new(),
        commands: BoundedVec::new(list).map_err(|_| "too many commands".to_owned())?,
        ext: BotCommandListExt::default(),
    };
    list.validate_shape().map_err(|error| error.to_string())?;
    Ok(list)
}

/// `value` as an option of `kind`, or `None` when it is not one.
fn coerce(kind: OptionKind, value: &Value) -> Option<Value> {
    match (kind, value) {
        (OptionKind::Integer, Value::Number(n)) if n.is_i64() => Some(value.clone()),
        (OptionKind::Number, Value::Number(_)) | (OptionKind::Boolean, Value::Bool(_)) => {
            Some(value.clone())
        }
        (
            OptionKind::String | OptionKind::User | OptionKind::Channel | OptionKind::Role,
            Value::String(_),
        ) => Some(value.clone()),
        (_, Value::String(text)) => parse_text(kind, text),
        _ => None,
    }
}

fn parse_text(kind: OptionKind, text: &str) -> Option<Value> {
    match kind {
        OptionKind::Integer => text.parse::<i64>().ok().map(Value::from),
        OptionKind::Number => text
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .map(Value::from),
        OptionKind::Boolean => match text {
            "true" | "yes" | "on" => Some(Value::Bool(true)),
            "false" | "no" | "off" => Some(Value::Bool(false)),
            _ => None,
        },
        OptionKind::User | OptionKind::Channel | OptionKind::Role => {
            let id = text.trim_start_matches(['@', '#']);
            (id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()))
                .then(|| Value::String(id.to_ascii_lowercase()))
        }
        OptionKind::String => Some(Value::String(text.to_owned())),
    }
}

/// A member's invocation of `command`, read from a message's text fallback
/// (`/<name> a b name:value ...`): `name:value` tokens set that option; the other tokens fill
/// the options in order, the last string option taking the rest of the line. Answers the
/// options, or why they do not fit.
pub fn parse_invocation(
    command: &SlashCommand,
    args: &str,
) -> Result<serde_json::Map<String, Value>, String> {
    let mut options = serde_json::Map::new();
    let mut positional = Vec::new();
    for token in args.split_whitespace() {
        match token.split_once(':') {
            Some((name, value)) if command.options.iter().any(|o| o.name == name) => {
                let option = command
                    .options
                    .iter()
                    .find(|o| o.name == name)
                    .unwrap_or_else(|| unreachable!());
                let parsed = parse_choice(option, value)?;
                options.insert(name.to_owned(), parsed);
            }
            _ => positional.push(token),
        }
    }
    let free: Vec<&CommandOption> = command
        .options
        .iter()
        .filter(|o| !options.contains_key(&o.name))
        .collect();
    let mut tokens = positional.into_iter().peekable();
    for (index, option) in free.iter().enumerate() {
        let Some(first) = tokens.next() else {
            break;
        };
        let text = if option.kind == OptionKind::String && index + 1 == free.len() {
            let mut rest = vec![first];
            rest.extend(tokens.by_ref());
            rest.join(" ")
        } else {
            first.to_owned()
        };
        options.insert(option.name.clone(), parse_choice(option, &text)?);
    }
    if tokens.peek().is_some() && !command.options.is_empty() {
        return Err("too many arguments".into());
    }
    if let Some(missing) = command
        .options
        .iter()
        .find(|o| o.required && !options.contains_key(&o.name))
    {
        return Err(format!("missing {}", missing.name));
    }
    Ok(options)
}

fn parse_choice(option: &CommandOption, text: &str) -> Result<Value, String> {
    if !option.choices.is_empty() {
        return option
            .choices
            .iter()
            .find(|c| {
                c.name == text
                    || c.value.as_str() == Some(text)
                    || serde_json::from_str::<Value>(text).ok().as_ref() == Some(&c.value)
            })
            .map(|c| c.value.clone())
            .ok_or_else(|| format!("{} must be one of its choices", option.name));
    }
    parse_text(option.kind, text)
        .ok_or_else(|| format!("{} is not a valid {:?}", option.name, option.kind))
}

/// One line the bot sent, read.
#[derive(Debug, PartialEq)]
pub enum Incoming {
    Request {
        id: String,
        kind: String,
        body: Value,
    },
    Pong {
        t: u64,
    },
    /// A known version with a type this server does not use, or a request without an id.
    Ignored,
}

/// Whether a JSON value holds no `__proto__`, `constructor` or `prototype` key anywhere.
pub fn safe_keys(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.iter().all(|(key, value)| {
            !matches!(key.as_str(), "__proto__" | "constructor" | "prototype") && safe_keys(value)
        }),
        Value::Array(items) => items.iter().all(safe_keys),
        _ => true,
    }
}

/// Reads one line; an object of another version, or one that is not JSON, is an error the
/// caller logs and drops. A key written twice anywhere in the line is refused, never silently
/// read as the last one.
pub fn decode(line: &[u8]) -> Result<Incoming, String> {
    let value: Value = serde_json::from_slice::<StrictValue>(line)
        .map_err(|e| format!("not JSON: {e}"))?
        .0;
    let Some(object) = value.as_object() else {
        return Err("not a JSON object".into());
    };
    if object.get("v").and_then(Value::as_u64) != Some(VERSION) {
        return Err("not protocol version 1".into());
    }
    let kind = object
        .get("type")
        .and_then(Value::as_str)
        .ok_or("no type")?
        .to_owned();
    if kind == "pong" {
        return Ok(Incoming::Pong {
            t: object.get("t").and_then(Value::as_u64).unwrap_or(0),
        });
    }
    match object.get("id").and_then(Value::as_str) {
        Some(id) if !id.is_empty() && id.len() <= 128 => Ok(Incoming::Request {
            id: id.to_owned(),
            kind,
            body: value,
        }),
        _ => Ok(Incoming::Ignored),
    }
}

/// A line's JSON read strictly: a key written twice is an error, not a silent overwrite.
struct StrictValue(Value);

impl<'de> serde::Deserialize<'de> for StrictValue {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer
            .deserialize_any(StrictValueVisitor)
            .map(StrictValue)
    }
}

struct StrictValueVisitor;

impl<'de> serde::de::Visitor<'de> for StrictValueVisitor {
    type Value = Value;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a JSON value")
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_none<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_some<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        deserializer.deserialize_any(self)
    }

    fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
        Ok(Value::Bool(value))
    }

    fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
        Ok(Value::from(value))
    }

    fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
        Ok(Value::from(value))
    }

    fn visit_f64<E: serde::de::Error>(self, value: f64) -> Result<Value, E> {
        serde_json::Number::from_f64(value)
            .map(Value::Number)
            .ok_or_else(|| E::custom("a number is not finite"))
    }

    fn visit_str<E>(self, value: &str) -> Result<Value, E> {
        Ok(Value::String(value.to_owned()))
    }

    fn visit_string<E>(self, value: String) -> Result<Value, E> {
        Ok(Value::String(value))
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let mut items = Vec::new();
        while let Some(StrictValue(item)) = seq.next_element()? {
            items.push(item);
        }
        Ok(Value::Array(items))
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut entries = serde_json::Map::new();
        while let Some(key) = map.next_key::<String>()? {
            let StrictValue(value) = map.next_value()?;
            if entries.insert(key, value).is_some() {
                return Err(serde::de::Error::custom("a key is written twice"));
            }
        }
        Ok(Value::Object(entries))
    }
}

/// Encodes one line, newline included.
/// Whether `value` is a plain JSON payload a bot may receive: objects, arrays and
/// primitives only, at most eight levels deep, with no `__proto__`, `constructor` or
/// `prototype` key anywhere (they are how a script's object model would be poisoned).
pub fn safe_json(value: &Value, depth: usize) -> bool {
    if depth > 8 {
        return false;
    }
    match value {
        Value::Object(map) => map.iter().all(|(key, value)| {
            !matches!(key.as_str(), "__proto__" | "constructor" | "prototype")
                && safe_json(value, depth + 1)
        }),
        Value::Array(items) => items.iter().all(|item| safe_json(item, depth + 1)),
        _ => true,
    }
}

pub fn encode(value: &Value) -> Vec<u8> {
    let mut line = serde_json::to_vec(value).unwrap_or_default();
    line.push(b'\n');
    line
}

pub fn ok(id: &str, result: Value) -> Value {
    json!({"v": VERSION, "type": "reply", "id": id, "ok": true, "result": result})
}

pub fn error(id: &str, refusal: &Refusal) -> Value {
    json!({"v": VERSION, "type": "reply", "id": id, "ok": false,
        "error": refusal.code.as_str(), "message": refusal.message})
}

pub fn ping(t: u64) -> Value {
    json!({"v": VERSION, "type": "ping", "t": t})
}

pub fn hello(bot: &str, account: &str, spaces: Value) -> Value {
    json!({"v": VERSION, "type": "hello", "bot": bot, "account": account, "spaces": spaces})
}

/// An event in its envelope: `{"v":1,"type":"event","event":<name>,...fields}`.
pub fn event(name: &str, fields: Value) -> Value {
    let mut value = json!({"v": VERSION, "type": "event", "event": name});
    if let (Some(object), Value::Object(fields)) = (value.as_object_mut(), fields) {
        object.extend(fields);
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dice() -> SlashCommand {
        serde_json::from_value(json!({"name":"roll","description":"Roll dice","options":[
            {"name":"sides","type":"integer","required":true},
            {"name":"label","type":"string"}]}))
        .unwrap()
    }

    #[test]
    fn lines_decode_requests_pongs_and_refuse_other_versions() {
        assert_eq!(
            decode(br#"{"v":1,"type":"pong","t":7}"#).unwrap(),
            Incoming::Pong { t: 7 }
        );
        let Incoming::Request { id, kind, body } =
            decode(br#"{"v":1,"type":"send_message","id":"a1","text":"hi","extra":1}"#).unwrap()
        else {
            panic!()
        };
        assert_eq!((id.as_str(), kind.as_str()), ("a1", "send_message"));
        assert_eq!(body["text"], "hi");
        assert_eq!(
            decode(br#"{"v":1,"type":"future_thing"}"#).unwrap(),
            Incoming::Ignored
        );
        assert!(decode(br#"{"v":2,"type":"pong"}"#).is_err());
        assert!(decode(b"running 1 test").is_err());
        assert!(decode(b"[1]").is_err());
        let line = encode(&error("a1", &Refusal::new(ErrorCode::Paced, "slow")));
        assert!(line.ends_with(b"\n"));
        let back: Value = serde_json::from_slice(&line).unwrap();
        assert_eq!(back["error"], "paced");
        assert_eq!(back["ok"], false);
        let event = event("message_deleted", json!({"message_id":"m"}));
        assert_eq!(event["type"], "event");
        assert_eq!(event["message_id"], "m");
    }

    #[test]
    fn registrations_are_checked() {
        assert!(validate_commands(&[dice()]).is_ok());
        let mut bad = dice();
        bad.name = "Roll".into();
        assert!(validate_commands(&[bad]).is_err());
        assert!(validate_commands(&[dice(), dice()]).is_err());
        let many: Vec<SlashCommand> = (0..51)
            .map(|i| SlashCommand {
                name: format!("c{i}"),
                description: String::new(),
                options: vec![],
                admin: false,
                destructive: false,
            })
            .collect();
        assert!(validate_commands(&many).is_err());
        let wrong_choice: SlashCommand = serde_json::from_value(json!({"name":"x","options":[
            {"name":"n","type":"integer","choices":[{"name":"a","value":"text"}]}]}))
        .unwrap();
        assert!(validate_commands(&[wrong_choice]).is_err());
    }

    #[test]
    fn text_invocations_fill_typed_options() {
        let options = parse_invocation(&dice(), "20 my big roll").unwrap();
        assert_eq!(options["sides"], 20);
        assert_eq!(options["label"], "my big roll");
        let named = parse_invocation(&dice(), "label:x sides:6").unwrap();
        assert_eq!(named["sides"], 6);
        assert!(parse_invocation(&dice(), "").is_err());
        assert!(parse_invocation(&dice(), "six").is_err());
        let user: SlashCommand = serde_json::from_value(json!({"name":"kick","options":[
            {"name":"who","type":"user","required":true}]}))
        .unwrap();
        let id = "Ab".repeat(32);
        assert_eq!(
            parse_invocation(&user, &format!("@{id}")).unwrap()["who"],
            id.to_ascii_lowercase()
        );
        assert!(parse_invocation(&user, "@someone").is_err());
    }

    #[test]
    fn payloads_refuse_prototype_keys_and_excess_depth() {
        assert!(safe_json(&json!({"type": "move", "nested": [{"x": 1}]}), 0));
        assert!(!safe_json(&json!({"__proto__": {}}), 0));
        assert!(!safe_json(&json!({"a": {"constructor": {}}}), 0));
        assert!(!safe_json(&json!([{"prototype": 1}]), 0));
        let mut deep = json!(0);
        for _ in 0..9 {
            deep = json!([deep]);
        }
        assert!(!safe_json(&deep, 0));
        assert_eq!(canonical_event("message"), Some("message_created"));
        assert_eq!(canonical_event("poll_closed"), Some("poll_closed"));
        assert_eq!(canonical_event("interaction"), Some("interaction"));
        assert_eq!(canonical_event("future_event"), None);
    }

    #[test]
    fn a_line_with_a_duplicate_key_is_refused() {
        assert!(
            decode(br#"{"v":1,"type":"kv_set","id":"a","key":"k","value":{"a":1,"a":2}}"#).is_err()
        );
        assert!(
            decode(br#"{"v":1,"type":"kv_set","id":"a","key":"k","value":[{"a":1,"a":1}]}"#)
                .is_err()
        );
        assert!(
            decode(br#"{"v":1,"type":"kv_set","id":"a","key":"k","value":{"b":2,"a":1}}"#).is_ok()
        );
    }

    #[test]
    fn registered_commands_become_the_published_list() {
        let commands: Vec<SlashCommand> = serde_json::from_value(json!([
            {"name": "roll", "description": "", "options": [
                {"name": "note", "description": "A note", "type": "string"},
                {"name": "sides", "description": "", "type": "integer", "required": true,
                 "choices": [{"name": "six", "value": 6}, {"name": "", "value": 20}]},
            ]},
        ]))
        .unwrap();
        validate_commands(&commands).unwrap();
        let list = command_list(&commands).unwrap();
        let roll = list.command("roll").unwrap();
        assert_eq!(roll.description.as_str(), "roll");
        let options = roll.options.as_slice();
        assert_eq!(options[0].name.as_str(), "sides");
        assert!(options[0].required);
        assert_eq!(
            options[0].kind,
            hub_core::bot_commands::BotOptionKind::INTEGER
        );
        let choices = options[0].choices.as_slice();
        assert_eq!(choices[0].value.as_str(), "6");
        assert_eq!(choices[1].name.as_str(), "20");
        assert_eq!(options[1].name.as_str(), "note");
        list.reference().unwrap();
    }

    #[test]
    fn rich_messages_parse_into_the_hub_core_carriers() {
        let body = json!({
            "embeds": [{
                "title": "Poll",
                "description": "Pick one",
                "url": "https://example.com",
                "color": "#00abcc",
                "fields": [{"name": "A", "value": "1", "inline": true}],
                "footer": "end",
                "thumbnail": 0,
                "timestamp_ms": 5
            }],
            "components": [
                {"buttons": [
                    {"label": "Yes", "custom_id": "vote:yes", "style": "success"},
                    {"label": "Docs", "style": "link", "url": "https://example.com"}
                ]},
                {"select": {"custom_id": "vote:menu", "options": [
                    {"label": "One", "value": "1"}
                ], "min": 1, "max": 1}}
            ]
        });
        let embeds = parse_embeds(&body, "embeds", 1).unwrap().unwrap();
        assert_eq!(embeds.len(), 1);
        let components = parse_components(&body, "components").unwrap().unwrap();
        assert_eq!(components.len(), 2);
        assert_eq!(components.as_slice()[0].buttons.len(), 2);
        assert!(components.as_slice()[1].select.is_some());

        // A thumbnail must name one of the message's attachments.
        assert!(parse_embeds(&body, "embeds", 0).is_err());
        // Prototype keys and unknown styles are refused.
        assert!(
            parse_components(
                &json!({"components": [{"buttons": [
            {"label": "x", "custom_id": "a", "style": "glowing"}]}]}),
                "components"
            )
            .is_err()
        );
        assert!(
            parse_embeds(
                &json!({"embeds": [{"title": "x", "__proto__": {}}]}),
                "embeds",
                0
            )
            .is_err()
        );
    }

    #[test]
    fn declarations_read_their_friendly_shape() {
        let declaration: HostDeclaration = serde_json::from_value(json!({
            "components": ["vote:", "poll:"],
            "yapp": [{
                "instance": "a".repeat(32),
                "method": "draw",
                "roles": ["b".repeat(64)],
                "params": {"type": "object", "properties": {"n": {"type": "integer"}}},
                "cooldown_ms": 1000
            }]
        }))
        .unwrap();
        assert_eq!(declaration.components.len(), 2);
        assert_eq!(declaration.yapp[0].method, "draw");
        assert_eq!(declaration.yapp[0].cooldown_ms, 1000);
    }

    #[test]
    fn app_refusals_map_to_protocol_codes() {
        assert_eq!(ErrorCode::from_app("scoped_send_paced"), ErrorCode::Paced);
        assert_eq!(
            ErrorCode::from_app("scoped_word_filter_blocked"),
            ErrorCode::BlockedByAutomod
        );
        assert_eq!(ErrorCode::from_app("scoped_rejected"), ErrorCode::Forbidden);
        assert_eq!(ErrorCode::from_app("scoped_not_found"), ErrorCode::NotFound);
        assert_eq!(
            ErrorCode::from_app("scoped_invalid_input"),
            ErrorCode::Invalid
        );
        assert_eq!(ErrorCode::from_app("whatever"), ErrorCode::Internal);
    }
}
