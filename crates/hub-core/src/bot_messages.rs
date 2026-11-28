//! Rich bot messages (docs/design/bot-accounts.md, "Embeds and components").
//!
//! A message may carry up to three embeds (even ext field 28 of the channel message payload)
//! and up to three rows of components (even ext field 30): buttons, or one select menu a row.
//! Both are ignorable: an older build shows the message's text. Nothing in an embed is ever
//! fetched: its link opens only through the reader's external-link confirmation, and its
//! thumbnail is one of the message's own attachments, which the bot uploaded. A client draws
//! embeds and components for messages its author's card marks automated.
//!
//! These carriers check shape only.

use serde::{Deserialize, Serialize};

use crate::{
    bounded::{BoundedString, BoundedVec},
    codec::extensions,
};

/// The most embeds one message carries.
pub const BOT_EMBEDS: usize = 3;
/// The latest embed time: the last millisecond a JavaScript `Date` holds (ECMA-262's time
/// range), so every reader can show any embed time a bot may write.
pub const BOT_EMBED_LATEST_TIMESTAMP_MS: u64 = 8_640_000_000_000_000;
/// The most fields one embed carries.
pub const BOT_EMBED_FIELDS: usize = 10;
pub const BOT_EMBED_TITLE_BYTES: usize = 256;
pub const BOT_EMBED_DESCRIPTION_BYTES: usize = 2_048;
pub const BOT_EMBED_URL_BYTES: usize = 512;
pub const BOT_EMBED_FIELD_NAME_BYTES: usize = 64;
pub const BOT_EMBED_FIELD_VALUE_BYTES: usize = 512;
pub const BOT_EMBED_FOOTER_BYTES: usize = 128;
/// The largest encoded embeds one message carries.
pub const BOT_EMBEDS_BYTES: usize = 6_144;
/// The extension region cap of an embed, a component row, a button, a select and its options.
pub const BOT_PART_EXTENSION_BYTES: usize = 64;

/// The most component rows one message carries.
pub const BOT_COMPONENT_ROWS: usize = 3;
/// The most buttons one row holds.
pub const BOT_ROW_BUTTONS: usize = 5;
/// The most options one select menu offers.
pub const BOT_SELECT_OPTIONS: usize = 25;
pub const BOT_CUSTOM_ID_BYTES: usize = 64;
pub const BOT_BUTTON_LABEL_BYTES: usize = 40;
pub const BOT_SELECT_TEXT_BYTES: usize = 100;
/// The largest encoded components one message carries.
pub const BOT_COMPONENTS_BYTES: usize = 3_072;

/// An embed's colour: an index into the reader's look's accent palette, which the look maps
/// onto its own colours, or an RGB value the look may map too.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotEmbedColor {
    /// 1: `value` is an accent index (0 to 7); 2: `value` is `0xRRGGBB`.
    pub kind: u8,
    pub value: u32,
}

impl BotEmbedColor {
    pub const ACCENT: u8 = 1;
    pub const RGB: u8 = 2;

    fn is_valid(self) -> bool {
        match self.kind {
            Self::ACCENT => self.value < 8,
            Self::RGB => self.value <= 0x00ff_ffff,
            _ => false,
        }
    }
}

/// One field of an embed: a name, a value and whether it shares a row with its neighbours.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotEmbedField {
    pub name: BoundedString<BOT_EMBED_FIELD_NAME_BYTES>,
    pub value: BoundedString<BOT_EMBED_FIELD_VALUE_BYTES>,
    pub inline: bool,
}

extensions! {
    /// An embed's extension region (P-FORWARD-COMPAT).
    pub struct BotEmbedExt {}
}

/// One embed card.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotEmbed {
    pub title: Option<BoundedString<BOT_EMBED_TITLE_BYTES>>,
    /// The message markdown subset, drawn as the message text is (sanitized the same way).
    pub description: Option<BoundedString<BOT_EMBED_DESCRIPTION_BYTES>>,
    /// An `https://` or `http://` link, shown as a link and never fetched.
    pub url: Option<BoundedString<BOT_EMBED_URL_BYTES>>,
    pub color: Option<BotEmbedColor>,
    pub fields: BoundedVec<BotEmbedField, BOT_EMBED_FIELDS>,
    pub footer: Option<BoundedString<BOT_EMBED_FOOTER_BYTES>>,
    /// The index of one of the message's own image attachments, drawn as the thumbnail.
    pub thumbnail: Option<u8>,
    /// Milliseconds since the Unix epoch, shown in the reader's time zone.
    pub timestamp_ms: Option<u64>,
    pub ext: BotEmbedExt,
}

/// A message's embeds.
pub type BotEmbeds = BoundedVec<BotEmbed, BOT_EMBEDS>;

/// Whether `url` is an absolute `https://` or `http://` link with a host and no control or
/// whitespace characters.
#[must_use]
pub fn safe_link(url: &str) -> bool {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    rest.is_some_and(|rest| {
        !rest.is_empty()
            && !rest.starts_with('/')
            && !url
                .chars()
                .any(|character| character.is_control() || character.is_whitespace())
    })
}

/// Why a message's embeds or components are refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum BotMessageShapeError {
    #[error("an embed is empty")]
    EmptyEmbed,
    #[error("a text is empty or holds a control character")]
    InvalidText,
    #[error("a link is no http or https link")]
    InvalidLink,
    #[error("an embed colour is out of range")]
    InvalidColor,
    #[error("a thumbnail names no attachment of the message")]
    InvalidThumbnail,
    #[error("an embed time is past the latest time a reader can show")]
    InvalidTimestamp,
    #[error("the embeds or components are larger than their bound")]
    TooLarge,
    #[error("a component row holds neither buttons nor exactly one select")]
    InvalidRow,
    #[error("a button is invalid")]
    InvalidButton,
    #[error("a select menu is invalid")]
    InvalidSelect,
    #[error("two components share a custom id")]
    DuplicateCustomId,
}

/// A single-line text: not empty, no control characters.
fn line(text: &str) -> bool {
    !text.trim().is_empty() && !text.chars().any(char::is_control)
}

/// A multi-line text: not empty, no control characters but line breaks and tabs.
fn block(text: &str) -> bool {
    !text.trim().is_empty()
        && !text
            .chars()
            .any(|character| character.is_control() && character != '\n' && character != '\t')
}

/// Checks `embeds` against their bounds; `attachments` is how many attachments the message has.
pub fn validate_embeds(embeds: &BotEmbeds, attachments: usize) -> Result<(), BotMessageShapeError> {
    for embed in embeds.as_slice() {
        if embed.title.is_none()
            && embed.description.is_none()
            && embed.fields.is_empty()
            && embed.thumbnail.is_none()
        {
            return Err(BotMessageShapeError::EmptyEmbed);
        }
        let texts_valid = embed
            .title
            .as_ref()
            .is_none_or(|title| line(title.as_str()))
            && embed
                .description
                .as_ref()
                .is_none_or(|description| block(description.as_str()))
            && embed
                .footer
                .as_ref()
                .is_none_or(|footer| line(footer.as_str()))
            && embed
                .fields
                .as_slice()
                .iter()
                .all(|field| line(field.name.as_str()) && block(field.value.as_str()));
        if !texts_valid {
            return Err(BotMessageShapeError::InvalidText);
        }
        if embed
            .url
            .as_ref()
            .is_some_and(|url| !safe_link(url.as_str()))
        {
            return Err(BotMessageShapeError::InvalidLink);
        }
        if embed.color.is_some_and(|color| !color.is_valid()) {
            return Err(BotMessageShapeError::InvalidColor);
        }
        if embed
            .thumbnail
            .is_some_and(|index| usize::from(index) >= attachments)
        {
            return Err(BotMessageShapeError::InvalidThumbnail);
        }
        if embed
            .timestamp_ms
            .is_some_and(|time| time > BOT_EMBED_LATEST_TIMESTAMP_MS)
        {
            return Err(BotMessageShapeError::InvalidTimestamp);
        }
    }
    if postcard::to_allocvec(embeds).map_or(true, |encoded| encoded.len() > BOT_EMBEDS_BYTES) {
        return Err(BotMessageShapeError::TooLarge);
    }
    Ok(())
}

/// A component's custom id: what the bot receives when it is pressed or chosen from.
pub type BotCustomId = BoundedString<BOT_CUSTOM_ID_BYTES>;

/// How a button is drawn: the design system's button variants, and a link.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BotButtonStyle(pub u8);

impl BotButtonStyle {
    pub const PRIMARY: Self = Self(1);
    pub const SECONDARY: Self = Self(2);
    pub const SUCCESS: Self = Self(3);
    pub const DANGER: Self = Self(4);
    /// Opens `url` through the external-link confirmation; sends nothing to the bot.
    pub const LINK: Self = Self(5);
}

extensions! {
    /// A button's extension region (P-FORWARD-COMPAT).
    pub struct BotButtonExt {}
}

/// One button: a custom id the bot receives, or, for a link button, a link.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotButton {
    pub style: BotButtonStyle,
    pub label: BoundedString<BOT_BUTTON_LABEL_BYTES>,
    pub custom_id: Option<BotCustomId>,
    pub url: Option<BoundedString<BOT_EMBED_URL_BYTES>>,
    pub disabled: bool,
    pub ext: BotButtonExt,
}

/// One option of a select menu.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotSelectOption {
    pub label: BoundedString<BOT_SELECT_TEXT_BYTES>,
    pub value: BoundedString<BOT_SELECT_TEXT_BYTES>,
    pub description: Option<BoundedString<BOT_SELECT_TEXT_BYTES>>,
}

extensions! {
    /// A select menu's extension region (P-FORWARD-COMPAT).
    pub struct BotSelectExt {}
}

/// A select menu: the member chooses `min` to `max` of its options.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotSelect {
    pub custom_id: BotCustomId,
    pub placeholder: Option<BoundedString<BOT_SELECT_TEXT_BYTES>>,
    pub options: BoundedVec<BotSelectOption, BOT_SELECT_OPTIONS>,
    pub min: u8,
    pub max: u8,
    pub disabled: bool,
    pub ext: BotSelectExt,
}

extensions! {
    /// A component row's extension region (P-FORWARD-COMPAT).
    pub struct BotComponentRowExt {}
}

/// One row: up to five buttons, or exactly one select menu.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotComponentRow {
    pub buttons: BoundedVec<BotButton, BOT_ROW_BUTTONS>,
    pub select: Option<BotSelect>,
    pub ext: BotComponentRowExt,
}

/// A message's component rows.
pub type BotComponents = BoundedVec<BotComponentRow, BOT_COMPONENT_ROWS>;

fn valid_custom_id(id: &BotCustomId) -> bool {
    line(id.as_str())
}

/// Checks `components` against their bounds; every custom id is unique in the message.
pub fn validate_components(components: &BotComponents) -> Result<(), BotMessageShapeError> {
    let mut ids = std::collections::BTreeSet::new();
    for row in components.as_slice() {
        match (&row.select, row.buttons.is_empty()) {
            (None, false) => {
                for button in row.buttons.as_slice() {
                    let link = button.style == BotButtonStyle::LINK;
                    let valid = line(button.label.as_str())
                        && (BotButtonStyle::PRIMARY.0..=BotButtonStyle::LINK.0)
                            .contains(&button.style.0)
                        && if link {
                            button.custom_id.is_none()
                                && button
                                    .url
                                    .as_ref()
                                    .is_some_and(|url| safe_link(url.as_str()))
                        } else {
                            button.url.is_none()
                                && button.custom_id.as_ref().is_some_and(valid_custom_id)
                        };
                    if !valid {
                        return Err(BotMessageShapeError::InvalidButton);
                    }
                    if let Some(id) = &button.custom_id
                        && !ids.insert(id.as_str())
                    {
                        return Err(BotMessageShapeError::DuplicateCustomId);
                    }
                }
            }
            (Some(select), true) => {
                let count = select.options.len();
                let valid = valid_custom_id(&select.custom_id)
                    && count > 0
                    && select.min <= select.max
                    && usize::from(select.max) <= count
                    && select.max >= 1
                    && select
                        .placeholder
                        .as_ref()
                        .is_none_or(|placeholder| line(placeholder.as_str()))
                    && select.options.as_slice().iter().all(|option| {
                        line(option.label.as_str())
                            && line(option.value.as_str())
                            && option
                                .description
                                .as_ref()
                                .is_none_or(|description| line(description.as_str()))
                    })
                    && {
                        let mut values = std::collections::BTreeSet::new();
                        select
                            .options
                            .as_slice()
                            .iter()
                            .all(|option| values.insert(option.value.as_str()))
                    };
                if !valid {
                    return Err(BotMessageShapeError::InvalidSelect);
                }
                if !ids.insert(select.custom_id.as_str()) {
                    return Err(BotMessageShapeError::DuplicateCustomId);
                }
            }
            _ => return Err(BotMessageShapeError::InvalidRow),
        }
    }
    if postcard::to_allocvec(components)
        .map_or(true, |encoded| encoded.len() > BOT_COMPONENTS_BYTES)
    {
        return Err(BotMessageShapeError::TooLarge);
    }
    Ok(())
}

/// The component of `components` whose custom id is `custom_id`, when it can be pressed or
/// chosen from: a button that is no link and not disabled, or a select that is not disabled.
#[must_use]
pub fn interactive_component<'a>(
    components: &'a BotComponents,
    custom_id: &str,
) -> Option<InteractiveComponent<'a>> {
    components.as_slice().iter().find_map(|row| {
        if let Some(select) = &row.select {
            return (select.custom_id.as_str() == custom_id && !select.disabled)
                .then_some(InteractiveComponent::Select(select));
        }
        row.buttons.as_slice().iter().find_map(|button| {
            (button
                .custom_id
                .as_ref()
                .is_some_and(|id| id.as_str() == custom_id)
                && !button.disabled)
                .then_some(InteractiveComponent::Button(button))
        })
    })
}

/// A component a member can press or choose from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InteractiveComponent<'a> {
    Button(&'a BotButton),
    Select(&'a BotSelect),
}

/// Each embed's, row's, button's and select's region is held to its cap, and a critical field
/// this build does not know in any of them makes the message unknown.
pub fn validate_bot_message_regions(
    embeds: Option<&BotEmbeds>,
    components: Option<&BotComponents>,
) -> Result<(), crate::codec::CanonicalWireError> {
    for embed in embeds.map(BoundedVec::as_slice).unwrap_or_default() {
        crate::codec::validate_nested_region(&embed.ext, BOT_PART_EXTENSION_BYTES, "bot-embed-v1")?;
    }
    for row in components.map(BoundedVec::as_slice).unwrap_or_default() {
        crate::codec::validate_nested_region(
            &row.ext,
            BOT_PART_EXTENSION_BYTES,
            "bot-component-row-v1",
        )?;
        for button in row.buttons.as_slice() {
            crate::codec::validate_nested_region(
                &button.ext,
                BOT_PART_EXTENSION_BYTES,
                "bot-button-v1",
            )?;
        }
        if let Some(select) = &row.select {
            crate::codec::validate_nested_region(
                &select.ext,
                BOT_PART_EXTENSION_BYTES,
                "bot-select-v1",
            )?;
        }
    }
    Ok(())
}
