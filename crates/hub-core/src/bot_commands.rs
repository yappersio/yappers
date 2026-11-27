//! A bot's slash commands (docs/design/bot-accounts.md, "Commands").
//!
//! An automated account publishes the commands it answers as one canonical
//! [`BotCommandList`]: names, descriptions and typed options, Discord-style.
//! The list is too large for a profile or a member card, so the account's
//! own signed profile operation names it by reference
//! ([`BotCommandsRef`]: the BLAKE3 hash of its canonical bytes and their
//! length), and both profile cards carry the same reference. A member
//! fetches the bytes by that hash from a device that holds them, as a member
//! photo is fetched ([`derive_bot_commands_content_id`]), and checks them
//! against the hash before reading them. One list per account: nothing is
//! stored or authored per Space or per member.
//!
//! A member runs a command with a message whose payload carries a
//! [`BotInvocation`] (even ext field 26 of the channel message payload) next
//! to a readable text fallback `/<name> <option>:<value> …`, which an older
//! build shows.
//!
//! These carriers check shape only. A list proves nothing about its author;
//! the reference in a verified card or profile does.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedBytes, BoundedString, BoundedVec, check_characters},
    codec::{CanonicalShapeError, canonical_body, encode_canonical_body, extensions},
    ids::{AccountId, CiphertextBlobHash, ContentId, RoomChannelId, RoomOperationId},
    wire::WireVersion,
};

/// The most commands one bot publishes.
pub const BOT_COMMANDS: usize = 50;
/// The most options one command takes.
pub const BOT_COMMAND_OPTIONS: usize = 25;
/// The most choices one option offers.
pub const BOT_OPTION_CHOICES: usize = 25;
/// The longest command or option name, in bytes (`[a-z0-9_-]`, so characters too).
pub const BOT_COMMAND_NAME_BYTES: usize = 32;
/// The longest description or choice label, in characters.
pub const BOT_COMMAND_DESCRIPTION_CHARS: usize = 100;
/// The byte bound of a description or a choice label: its characters at four bytes each.
pub const BOT_COMMAND_DESCRIPTION_BYTES: usize = 4 * BOT_COMMAND_DESCRIPTION_CHARS;
/// The longest choice value, in bytes.
pub const BOT_CHOICE_VALUE_BYTES: usize = 100;
/// The largest canonical command list, in bytes.
pub const BOT_COMMAND_LIST_BYTES: usize = 64 * 1024;
/// The extension region cap of a list, a command and an option.
pub const BOT_COMMAND_EXTENSION_BYTES: usize = 256;
/// The longest value one invocation option carries, in bytes.
pub const BOT_INVOCATION_VALUE_BYTES: usize = 256;
/// The largest encoded invocation, in bytes: it rides a message payload's
/// extension region beside the message's other fields.
pub const BOT_INVOCATION_BYTES: usize = 1_024;

/// The BLAKE3 derive-key context of a command list's content id.
const BOT_COMMANDS_CONTENT_ID_CONTEXT: &str = "hub.bot-commands-content-id.v1";

/// A command or option name: 1 to 32 of `[a-z0-9_-]`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct BotCommandName(String);

impl BotCommandName {
    /// `value` as a name, `None` when it is empty, longer than 32 bytes, or
    /// holds anything but `[a-z0-9_-]`.
    #[must_use]
    pub fn new(value: &str) -> Option<Self> {
        let valid = !value.is_empty()
            && value.len() <= BOT_COMMAND_NAME_BYTES
            && value.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
            });
        valid.then(|| Self(value.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for BotCommandName {
    type Error = CanonicalShapeError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(&value).ok_or_else(|| CanonicalShapeError::new("bot command name is invalid"))
    }
}

impl From<BotCommandName> for String {
    fn from(name: BotCommandName) -> Self {
        name.0
    }
}

/// A description or a choice label: at most 100 characters.
pub type BotCommandText = BoundedString<BOT_COMMAND_DESCRIPTION_BYTES>;

/// What an option takes. Kinds this build does not know decode and keep
/// their number: a client shows the command but cannot run it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BotOptionKind(pub u8);

impl BotOptionKind {
    pub const STRING: Self = Self(1);
    pub const INTEGER: Self = Self(2);
    pub const NUMBER: Self = Self(3);
    pub const BOOLEAN: Self = Self(4);
    /// A Space member, by account id.
    pub const USER: Self = Self(5);
    /// A channel of the Space, by channel id.
    pub const CHANNEL: Self = Self(6);
    /// A role of the Space, by its definition's operation id.
    pub const ROLE: Self = Self(7);

    /// Whether this build knows the kind.
    #[must_use]
    pub const fn is_known(self) -> bool {
        self.0 >= Self::STRING.0 && self.0 <= Self::ROLE.0
    }

    /// Whether an option of this kind may offer choices (Discord's rule).
    #[must_use]
    pub const fn takes_choices(self) -> bool {
        self.0 == Self::STRING.0 || self.0 == Self::INTEGER.0 || self.0 == Self::NUMBER.0
    }
}

/// One choice an option offers: the label a member sees and the value sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotOptionChoice {
    pub name: BotCommandText,
    pub value: BoundedString<BOT_CHOICE_VALUE_BYTES>,
}

extensions! {
    /// A command option's extension region (P-FORWARD-COMPAT).
    pub struct BotCommandOptionExt {}
}

/// One typed option of a command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotCommandOption {
    pub name: BotCommandName,
    pub description: BotCommandText,
    pub kind: BotOptionKind,
    pub required: bool,
    /// When not empty, the option takes one of these values only.
    pub choices: BoundedVec<BotOptionChoice, BOT_OPTION_CHOICES>,
    pub ext: BotCommandOptionExt,
}

extensions! {
    /// A command's extension region (P-FORWARD-COMPAT).
    pub struct BotCommandExt {}
}

/// One slash command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotCommand {
    pub name: BotCommandName,
    pub description: BotCommandText,
    /// Required options first, as Discord orders them.
    pub options: BoundedVec<BotCommandOption, BOT_COMMAND_OPTIONS>,
    pub ext: BotCommandExt,
}

extensions! {
    /// A command list's extension region (P-FORWARD-COMPAT).
    pub struct BotCommandListExt {}
}

/// The commands a bot answers, in the order it lists them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotCommandList {
    pub version: WireVersion,
    pub commands: BoundedVec<BotCommand, BOT_COMMANDS>,
    pub ext: BotCommandListExt,
}

/// Why a command list's shape is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum BotCommandListShapeError {
    #[error("two commands share a name")]
    DuplicateCommand,
    #[error("two options of a command share a name")]
    DuplicateOption,
    #[error("a description or choice label is empty or longer than 100 characters")]
    InvalidText,
    #[error("a required option follows an optional one")]
    RequiredAfterOptional,
    #[error("an option kind is zero")]
    ZeroKind,
    #[error("an option of this kind cannot offer choices")]
    ChoicesNotAllowed,
    #[error("a choice value does not fit its option's kind")]
    InvalidChoiceValue,
}

fn valid_text(text: &BotCommandText) -> bool {
    !text.as_str().trim().is_empty()
        && check_characters(text.as_str(), BOT_COMMAND_DESCRIPTION_CHARS).is_ok()
}

/// Whether `value` is the canonical text of a value of `kind` (a choice's value).
fn choice_value_fits(kind: BotOptionKind, value: &str) -> bool {
    match kind {
        BotOptionKind::INTEGER => value
            .parse::<i64>()
            .is_ok_and(|parsed| parsed.to_string() == value),
        BotOptionKind::NUMBER => finite_number(value),
        _ => !value.is_empty(),
    }
}

/// Whether `value` is a finite decimal number.
fn finite_number(value: &str) -> bool {
    !value.is_empty()
        && value.trim() == value
        && value.parse::<f64>().is_ok_and(f64::is_finite)
        && !value.contains(['e', 'E', '_', '+'])
        && !value.eq_ignore_ascii_case("inf")
}

impl BotCommandList {
    pub fn validate_shape(&self) -> Result<(), BotCommandListShapeError> {
        let mut names = std::collections::BTreeSet::new();
        for command in self.commands.as_slice() {
            if !names.insert(command.name.as_str()) {
                return Err(BotCommandListShapeError::DuplicateCommand);
            }
            if !valid_text(&command.description) {
                return Err(BotCommandListShapeError::InvalidText);
            }
            let mut options = std::collections::BTreeSet::new();
            let mut optional_seen = false;
            for option in command.options.as_slice() {
                if !options.insert(option.name.as_str()) {
                    return Err(BotCommandListShapeError::DuplicateOption);
                }
                if !valid_text(&option.description) {
                    return Err(BotCommandListShapeError::InvalidText);
                }
                if option.required && optional_seen {
                    return Err(BotCommandListShapeError::RequiredAfterOptional);
                }
                optional_seen |= !option.required;
                if option.kind.0 == 0 {
                    return Err(BotCommandListShapeError::ZeroKind);
                }
                if !option.choices.is_empty()
                    && option.kind.is_known()
                    && !option.kind.takes_choices()
                {
                    return Err(BotCommandListShapeError::ChoicesNotAllowed);
                }
                for choice in option.choices.as_slice() {
                    if !valid_text(&choice.name) {
                        return Err(BotCommandListShapeError::InvalidText);
                    }
                    if !choice_value_fits(option.kind, choice.value.as_str()) {
                        return Err(BotCommandListShapeError::InvalidChoiceValue);
                    }
                }
            }
        }
        Ok(())
    }

    /// The command named `name`.
    #[must_use]
    pub fn command(&self, name: &str) -> Option<&BotCommand> {
        self.commands
            .as_slice()
            .iter()
            .find(|command| command.name.as_str() == name)
    }

    /// The reference a profile names this list by: the BLAKE3 hash of its
    /// canonical bytes and their length.
    pub fn reference(&self) -> Result<(Vec<u8>, BotCommandsRef), crate::codec::CanonicalWireError> {
        // Encoding holds the list to its 64 KiB bound, and a list is never empty bytes.
        let bytes = encode_canonical_body(self)?;
        let reference = BotCommandsRef {
            hash: CiphertextBlobHash::from_bytes(*blake3::hash(&bytes).as_bytes()),
            bytes: u32::try_from(bytes.len()).unwrap_or(u32::MAX),
        };
        Ok((bytes, reference))
    }
}

/// Each command's and option's region is held to its cap, and a critical
/// field this build does not know in any of them refuses the list.
fn validate_command_regions(list: &BotCommandList) -> Result<(), crate::codec::CanonicalWireError> {
    for command in list.commands.as_slice() {
        crate::codec::validate_nested_region(
            &command.ext,
            BOT_COMMAND_EXTENSION_BYTES,
            "bot-command-v1",
        )?;
        for option in command.options.as_slice() {
            crate::codec::validate_nested_region(
                &option.ext,
                BOT_COMMAND_EXTENSION_BYTES,
                "bot-command-option-v1",
            )?;
        }
    }
    Ok(())
}

canonical_body!(
    BotCommandList,
    "bot-command-list-v1",
    BOT_COMMAND_LIST_BYTES,
    BotCommandList::validate_shape;
    ext = BOT_COMMAND_EXTENSION_BYTES;
    nested = validate_command_regions
);

/// The reference to a command list, which a profile and both profile cards
/// carry: the BLAKE3 hash of its canonical bytes, the blob's own hash, and
/// their length.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BotCommandsRef {
    pub hash: CiphertextBlobHash,
    /// 1 to [`BOT_COMMAND_LIST_BYTES`].
    pub bytes: u32,
}

impl BotCommandsRef {
    /// The reference `encoded` makes; `None` when it is empty or too large.
    #[must_use]
    pub fn of(encoded: &[u8]) -> Option<Self> {
        if encoded.is_empty() || encoded.len() > BOT_COMMAND_LIST_BYTES {
            return None;
        }
        Some(Self {
            hash: CiphertextBlobHash::from_bytes(*blake3::hash(encoded).as_bytes()),
            bytes: u32::try_from(encoded.len()).ok()?,
        })
    }

    /// Whether the reference names a possible list: a nonzero hash and 1 to
    /// [`BOT_COMMAND_LIST_BYTES`] bytes.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.hash.as_bytes().iter().any(|byte| *byte != 0)
            && self.bytes != 0
            && usize::try_from(self.bytes).is_ok_and(|bytes| bytes <= BOT_COMMAND_LIST_BYTES)
    }

    /// Whether `encoded` are the bytes this reference names.
    #[must_use]
    pub fn names(&self, encoded: &[u8]) -> bool {
        Self::of(encoded).is_some_and(|reference| reference == *self)
    }
}

/// The content id `account_id`'s command list `reference` is kept and
/// served under, whatever Space shows it.
#[must_use]
pub fn derive_bot_commands_content_id(
    account_id: AccountId,
    reference: &BotCommandsRef,
) -> ContentId {
    let mut transcript = [0_u8; 64];
    transcript[..32].copy_from_slice(account_id.as_bytes());
    transcript[32..].copy_from_slice(reference.hash.as_bytes());
    ContentId::from_bytes(blake3::derive_key(
        BOT_COMMANDS_CONTENT_ID_CONTEXT,
        &transcript,
    ))
}

/// One option value of an invocation, in its kind's canonical bytes: UTF-8
/// text for a string, the decimal text of an integer or a number, `0` or `1`
/// for a boolean, a 32-byte id for a user, a channel or a role. A value of a
/// kind this build does not know keeps its bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotOptionValue {
    pub kind: BotOptionKind,
    pub raw: BoundedBytes<BOT_INVOCATION_VALUE_BYTES>,
}

/// A value read in its kind.
#[derive(Clone, Debug, PartialEq)]
pub enum TypedBotOptionValue {
    String(String),
    Integer(i64),
    Number(f64),
    Boolean(bool),
    User(AccountId),
    Channel(RoomChannelId),
    Role(RoomOperationId),
}

impl BotOptionValue {
    /// The canonical value of `typed`; `None` for text past the bound or a
    /// number that is not finite.
    #[must_use]
    pub fn new(typed: &TypedBotOptionValue) -> Option<Self> {
        let (kind, raw) = match typed {
            TypedBotOptionValue::String(text) => (BotOptionKind::STRING, text.as_bytes().to_vec()),
            TypedBotOptionValue::Integer(value) => {
                (BotOptionKind::INTEGER, value.to_string().into_bytes())
            }
            TypedBotOptionValue::Number(value) => {
                if !value.is_finite() {
                    return None;
                }
                (BotOptionKind::NUMBER, value.to_string().into_bytes())
            }
            TypedBotOptionValue::Boolean(value) => (BotOptionKind::BOOLEAN, vec![u8::from(*value)]),
            TypedBotOptionValue::User(id) => (BotOptionKind::USER, id.as_bytes().to_vec()),
            TypedBotOptionValue::Channel(id) => (BotOptionKind::CHANNEL, id.as_bytes().to_vec()),
            TypedBotOptionValue::Role(id) => (BotOptionKind::ROLE, id.as_bytes().to_vec()),
        };
        let value = Self {
            kind,
            raw: BoundedBytes::new(raw).ok()?,
        };
        value.typed().is_some().then_some(value)
    }

    /// The value in its kind; `None` for a kind this build does not know or
    /// bytes that are not the kind's canonical form.
    #[must_use]
    pub fn typed(&self) -> Option<TypedBotOptionValue> {
        let raw = self.raw.as_slice();
        let text = || std::str::from_utf8(raw).ok();
        let id = || {
            <[u8; 32]>::try_from(raw)
                .ok()
                .filter(|bytes| bytes.iter().any(|byte| *byte != 0))
        };
        Some(match self.kind {
            BotOptionKind::STRING => {
                TypedBotOptionValue::String(text().filter(|text| !text.is_empty())?.to_owned())
            }
            BotOptionKind::INTEGER => {
                let text = text()?;
                let value = text.parse::<i64>().ok()?;
                (value.to_string() == text).then_some(TypedBotOptionValue::Integer(value))?
            }
            BotOptionKind::NUMBER => {
                let text = text().filter(|text| finite_number(text))?;
                TypedBotOptionValue::Number(text.parse().ok()?)
            }
            BotOptionKind::BOOLEAN => match raw {
                [0] => TypedBotOptionValue::Boolean(false),
                [1] => TypedBotOptionValue::Boolean(true),
                _ => return None,
            },
            BotOptionKind::USER => TypedBotOptionValue::User(AccountId::from_bytes(id()?)),
            BotOptionKind::CHANNEL => {
                TypedBotOptionValue::Channel(RoomChannelId::from_bytes(id()?))
            }
            BotOptionKind::ROLE => TypedBotOptionValue::Role(RoomOperationId::from_bytes(id()?)),
            _ => return None,
        })
    }
}

/// One option an invocation sets.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotInvocationOption {
    pub name: BotCommandName,
    pub value: BotOptionValue,
}

/// A slash command a member runs: the bot it is for, the command and the
/// options set, each once. It rides a message payload (ext field 26) whose
/// text is the fallback [`BotInvocation::fallback_text`] names.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotInvocation {
    pub bot: AccountId,
    pub name: BotCommandName,
    pub options: BoundedVec<BotInvocationOption, BOT_COMMAND_OPTIONS>,
}

/// Why an invocation's shape is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum BotInvocationShapeError {
    #[error("the invocation names no bot")]
    ZeroBot,
    #[error("an option is set twice")]
    DuplicateOption,
    #[error("an option value is not its kind's canonical form")]
    InvalidValue,
    #[error("the invocation is larger than its bound")]
    TooLarge,
}

impl BotInvocation {
    pub fn validate_shape(&self) -> Result<(), BotInvocationShapeError> {
        if self.bot.as_bytes().iter().all(|byte| *byte == 0) {
            return Err(BotInvocationShapeError::ZeroBot);
        }
        let mut names = std::collections::BTreeSet::new();
        for option in self.options.as_slice() {
            if !names.insert(option.name.as_str()) {
                return Err(BotInvocationShapeError::DuplicateOption);
            }
            if option.value.kind.0 == 0
                || (option.value.kind.is_known() && option.value.typed().is_none())
            {
                return Err(BotInvocationShapeError::InvalidValue);
            }
        }
        if postcard::to_allocvec(self).map_or(true, |encoded| encoded.len() > BOT_INVOCATION_BYTES)
        {
            return Err(BotInvocationShapeError::TooLarge);
        }
        Ok(())
    }

    /// The text an older build shows: `/<name>` and each option as
    /// `<name>:<value>`, a user, channel or role by `display` (the name the
    /// sender's client showed it by), quoted when it holds a space.
    #[must_use]
    pub fn fallback_text(
        &self,
        display: impl Fn(&TypedBotOptionValue) -> Option<String>,
    ) -> String {
        let mut text = format!("/{}", self.name.as_str());
        for option in self.options.as_slice() {
            let shown = match option.value.typed() {
                Some(typed) => display(&typed).unwrap_or_else(|| match &typed {
                    TypedBotOptionValue::String(value) => value.clone(),
                    TypedBotOptionValue::Integer(value) => value.to_string(),
                    TypedBotOptionValue::Number(value) => value.to_string(),
                    TypedBotOptionValue::Boolean(value) => value.to_string(),
                    TypedBotOptionValue::User(id) => hex_prefix(id.as_bytes()),
                    TypedBotOptionValue::Channel(id) => hex_prefix(id.as_bytes()),
                    TypedBotOptionValue::Role(id) => hex_prefix(id.as_bytes()),
                }),
                None => String::from("?"),
            };
            let quoted = if shown.contains(char::is_whitespace) {
                format!("\"{shown}\"")
            } else {
                shown
            };
            text.push(' ');
            text.push_str(option.name.as_str());
            text.push(':');
            text.push_str(&quoted);
        }
        text
    }
}

fn hex_prefix(bytes: &[u8]) -> String {
    bytes
        .iter()
        .take(6)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
