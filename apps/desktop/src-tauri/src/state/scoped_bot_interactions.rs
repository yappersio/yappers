//! A bot's embeds and components on the desktop, and a member's interactions with them
//! (docs/design/bot-accounts.md, "Embeds and components", "Interactions", "Yapp host calls"):
//! the timeline's card and button shapes, a press or choice sent to the bot and its answer, and
//! a Yapp's host call with its JSON params turned into the canonical host value and back.

use hub_app::{BotInteractionOutcome, ScopedBotRich};
use hub_core::{
    bot_host_value::HostValue,
    bot_interaction::{BotEphemeral, BotReplyError, YAPP_PARAMS_BYTES, YAPP_RESULT_BYTES},
    bot_messages::{BotButtonStyle, BotEmbed, BotEmbedColor},
    ids::{AccountId, RoomChannelId, RoomOperationId},
};
use serde::Serialize;
use serde_json::Value;

use super::scoped_spaces::{
    map_scoped_room_error, parse_scoped_channel_id, parse_scoped_operation_id,
    parse_scoped_room_id, scoped_stale_binding,
};
use super::{DesktopState, DesktopStateError};

/// One embed field.
#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ScopedBotEmbedFieldDto {
    name: String,
    value: String,
    inline: bool,
}

/// An embed's colour: an accent index the look maps, or an `#rrggbb` value.
#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum ScopedBotColorDto {
    Accent { index: u8 },
    Rgb { hex: String },
}

/// One embed card. `thumbnail` names one of the message's attachments by index.
#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ScopedBotEmbedDto {
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    color: Option<ScopedBotColorDto>,
    fields: Vec<ScopedBotEmbedFieldDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    footer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thumbnail: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timestamp_ms: Option<u64>,
}

/// One button: `primary`, `secondary`, `success`, `danger` or `link` (which carries `url`).
#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) struct ScopedBotButtonDto {
    style: &'static str,
    label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    custom_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    disabled: bool,
}

/// One option of a select menu.
#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) struct ScopedBotSelectOptionDto {
    label: String,
    value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
}

/// A select menu.
#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) struct ScopedBotSelectDto {
    custom_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    placeholder: Option<String>,
    options: Vec<ScopedBotSelectOptionDto>,
    min: u8,
    max: u8,
    disabled: bool,
}

/// One component row: buttons, or one select menu.
#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) struct ScopedBotRowDto {
    buttons: Vec<ScopedBotButtonDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    select: Option<ScopedBotSelectDto>,
}

/// A message's embeds and component rows, as the timeline draws them for a bot's message.
#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) struct ScopedBotRichDto {
    embeds: Vec<ScopedBotEmbedDto>,
    rows: Vec<ScopedBotRowDto>,
}

const fn style_name(style: BotButtonStyle) -> &'static str {
    match style.0 {
        1 => "primary",
        3 => "success",
        4 => "danger",
        5 => "link",
        _ => "secondary",
    }
}

fn embed_dto(embed: &BotEmbed) -> ScopedBotEmbedDto {
    ScopedBotEmbedDto {
        title: embed.title.as_ref().map(|text| text.as_str().to_owned()),
        description: embed
            .description
            .as_ref()
            .map(|text| text.as_str().to_owned()),
        url: embed.url.as_ref().map(|text| text.as_str().to_owned()),
        color: embed.color.map(|color| match color.kind {
            BotEmbedColor::ACCENT => ScopedBotColorDto::Accent {
                index: u8::try_from(color.value).unwrap_or(0),
            },
            _ => ScopedBotColorDto::Rgb {
                hex: format!("#{:06x}", color.value & 0x00ff_ffff),
            },
        }),
        fields: embed
            .fields
            .as_slice()
            .iter()
            .map(|field| ScopedBotEmbedFieldDto {
                name: field.name.as_str().to_owned(),
                value: field.value.as_str().to_owned(),
                inline: field.inline,
            })
            .collect(),
        footer: embed.footer.as_ref().map(|text| text.as_str().to_owned()),
        thumbnail: embed.thumbnail,
        timestamp_ms: embed.timestamp_ms,
    }
}

pub(super) fn scoped_bot_rich_dto(rich: &ScopedBotRich) -> ScopedBotRichDto {
    ScopedBotRichDto {
        embeds: rich
            .embeds
            .as_ref()
            .map(|embeds| embeds.as_slice().iter().map(embed_dto).collect())
            .unwrap_or_default(),
        rows: rich
            .components
            .as_ref()
            .map(|rows| {
                rows.as_slice()
                    .iter()
                    .map(|row| ScopedBotRowDto {
                        buttons: row
                            .buttons
                            .as_slice()
                            .iter()
                            .map(|button| ScopedBotButtonDto {
                                style: style_name(button.style),
                                label: button.label.as_str().to_owned(),
                                custom_id: button
                                    .custom_id
                                    .as_ref()
                                    .map(|id| id.as_str().to_owned()),
                                url: button.url.as_ref().map(|url| url.as_str().to_owned()),
                                disabled: button.disabled,
                            })
                            .collect(),
                        select: row.select.as_ref().map(|select| ScopedBotSelectDto {
                            custom_id: select.custom_id.as_str().to_owned(),
                            placeholder: select
                                .placeholder
                                .as_ref()
                                .map(|text| text.as_str().to_owned()),
                            options: select
                                .options
                                .as_slice()
                                .iter()
                                .map(|option| ScopedBotSelectOptionDto {
                                    label: option.label.as_str().to_owned(),
                                    value: option.value.as_str().to_owned(),
                                    description: option
                                        .description
                                        .as_ref()
                                        .map(|text| text.as_str().to_owned()),
                                })
                                .collect(),
                            min: select.min,
                            max: select.max,
                            disabled: select.disabled,
                        }),
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// What a press or choice came to: `ack` (the bot answers in the channel, if at all),
/// `ephemeral` (a message only this member sees, never stored), or `failed` with one code of
/// the closed set (`timeout` is the UI's "<bot> didn't respond").
#[derive(Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum ScopedBotInteractionResponse {
    Ack,
    #[serde(rename_all = "camelCase")]
    Ephemeral {
        #[serde(skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        embeds: Vec<ScopedBotEmbedDto>,
    },
    Failed {
        code: &'static str,
    },
}

fn ephemeral_response(message: &BotEphemeral) -> ScopedBotInteractionResponse {
    ScopedBotInteractionResponse::Ephemeral {
        text: message.text.as_ref().map(|text| text.as_str().to_owned()),
        embeds: message.embeds.as_slice().iter().map(embed_dto).collect(),
    }
}

/// A Yapp's JSON params read straight into a host value: integers that fit 64 bits stay
/// integers, other numbers are floats, map keys go in byte order, and a key written twice is
/// refused (serde_json would keep the last one silently). The value's own bounds (depth, keys,
/// forbidden keys) are checked when it is encoded.
struct StrictJson(HostValue);

impl<'de> serde::Deserialize<'de> for StrictJson {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer
            .deserialize_any(StrictJsonVisitor)
            .map(StrictJson)
    }
}

struct StrictJsonVisitor;

impl<'de> serde::de::Visitor<'de> for StrictJsonVisitor {
    type Value = HostValue;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a JSON value")
    }

    fn visit_unit<E>(self) -> Result<HostValue, E> {
        Ok(HostValue::Null)
    }

    fn visit_bool<E>(self, value: bool) -> Result<HostValue, E> {
        Ok(HostValue::Bool(value))
    }

    fn visit_i64<E>(self, value: i64) -> Result<HostValue, E> {
        Ok(HostValue::Integer(value))
    }

    fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<HostValue, E> {
        Ok(i64::try_from(value).map_or(HostValue::Float(value as f64), HostValue::Integer))
    }

    fn visit_f64<E: serde::de::Error>(self, value: f64) -> Result<HostValue, E> {
        if value.is_finite() {
            Ok(HostValue::Float(value))
        } else {
            Err(E::custom("a number is not finite"))
        }
    }

    fn visit_str<E>(self, value: &str) -> Result<HostValue, E> {
        Ok(HostValue::String(value.to_owned()))
    }

    fn visit_string<E>(self, value: String) -> Result<HostValue, E> {
        Ok(HostValue::String(value))
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<HostValue, A::Error> {
        let mut items = Vec::new();
        while let Some(StrictJson(item)) = seq.next_element()? {
            items.push(item);
        }
        Ok(HostValue::List(items))
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<HostValue, A::Error> {
        let mut entries = std::collections::BTreeMap::new();
        while let Some(key) = map.next_key::<String>()? {
            let StrictJson(value) = map.next_value()?;
            if entries.insert(key, value).is_some() {
                return Err(serde::de::Error::custom("a key is written twice"));
            }
        }
        // A `String` map orders by bytes: the canonical order.
        Ok(HostValue::Map(entries.into_iter().collect()))
    }
}

/// A host value as JSON. A float JSON cannot hold (none: every float is finite) reads as null.
fn json_value(value: &HostValue) -> Value {
    match value {
        HostValue::Null => Value::Null,
        HostValue::Bool(value) => Value::Bool(*value),
        HostValue::Integer(integer) => Value::from(*integer),
        HostValue::Float(float) => {
            serde_json::Number::from_f64(*float).map_or(Value::Null, Value::Number)
        }
        HostValue::String(text) => Value::String(text.clone()),
        HostValue::List(items) => Value::Array(items.iter().map(json_value).collect()),
        HostValue::Map(entries) => Value::Object(
            entries
                .iter()
                .map(|(key, value)| (key.clone(), json_value(value)))
                .collect(),
        ),
    }
}

/// The most JSON bytes a Yapp may hand the host for one call's params before conversion.
const MAX_PARAMS_JSON_BYTES: usize = 64 * 1024;

/// A Yapp's params as canonical bytes, or `invalid_params`.
pub(crate) fn canonical_params(json: &str) -> Result<Vec<u8>, &'static str> {
    if json.len() > MAX_PARAMS_JSON_BYTES {
        return Err("invalid_params");
    }
    let StrictJson(value) = serde_json::from_str(json).map_err(|_| "invalid_params")?;
    value
        .encode(YAPP_PARAMS_BYTES)
        .map_err(|_| "invalid_params")
}

impl DesktopState {
    /// Presses the button, or chooses `values` from the select menu, whose custom id is
    /// `custom_id` on the bot's message `create_operation_id` in `channel_id` of `space_id`, and
    /// waits up to five seconds for the bot's answer. The operations lock is held only while the
    /// interaction is signed and queued, never while it waits.
    pub async fn scoped_press_bot_component(
        &self,
        space_id: String,
        channel_id: String,
        create_operation_id: String,
        custom_id: String,
        values: Vec<String>,
    ) -> Result<ScopedBotInteractionResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id: RoomChannelId = parse_scoped_channel_id(&channel_id)?;
        let message: RoomOperationId = parse_scoped_operation_id(&create_operation_id)?;
        let waiter = {
            let device = self
                .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
                .await?;
            hub_app::run_store_work(|| {
                self.app.scoped_rooms().press_bot_component(
                    device.signing_device(),
                    room_id,
                    channel_id,
                    message,
                    &custom_id,
                    &values,
                )
            })
        };
        let waiter = match waiter {
            Ok(waiter) => waiter,
            Err(hub_app::ScopedRoomError::BotCall(code)) => {
                return Ok(ScopedBotInteractionResponse::Failed { code: code.name() });
            }
            Err(error) => return Err(map_scoped_room_error(error)),
        };
        Ok(match waiter.outcome().await {
            BotInteractionOutcome::Ack => ScopedBotInteractionResponse::Ack,
            BotInteractionOutcome::Ephemeral(message) => ephemeral_response(&message),
            BotInteractionOutcome::Failed(code) => {
                ScopedBotInteractionResponse::Failed { code: code.name() }
            }
            // A result answers no press.
            BotInteractionOutcome::YappResult(_) => ScopedBotInteractionResponse::Failed {
                code: BotReplyError::INTERNAL.name(),
            },
        })
    }

    /// Sends a bot's message with embeds and components in `channel_id` of `space_id`, as the bot
    /// runtime does through `hub_app::ScopedRoomUseCases::send_bot_message`; returns its create.
    #[cfg(feature = "swarm-hooks")]
    pub async fn swarm_send_bot_message(
        &self,
        space_id: String,
        channel_id: String,
        text: String,
        rich: ScopedBotRich,
    ) -> Result<String, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id: RoomChannelId = parse_scoped_channel_id(&channel_id)?;
        let now = super::now_ms()?;
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let sent = hub_app::run_store_work(|| {
            let scoped = self.app.scoped_rooms();
            scoped.ensure_writer_lane(device.signing_device(), room_id, channel_id, now)?;
            scoped.send_bot_message(
                device.signing_device(),
                room_id,
                channel_id,
                None,
                None,
                &text,
                rich,
                now,
            )
        })
        .map_err(map_scoped_room_error)?;
        Ok(super::encode_id(sent.operation_id.as_bytes()))
    }

    /// The scoped use cases a swarm bot declares its surface, reads its interactions and
    /// answers them through.
    #[cfg(feature = "swarm-hooks")]
    pub fn swarm_bot_use_cases(&self) -> hub_app::ScopedRoomUseCases {
        self.app.scoped_rooms()
    }

    /// A Yapp's `webxdc.host.call(method, params)` (docs/design/bot-accounts.md, "Yapp host
    /// calls"): the instance must be a group or Space channel's whose deployer is a bot. The
    /// result is JSON; every failure is one code of the closed set, `host_unavailable` for a
    /// deployer that is no bot or an instance this device cannot call from.
    pub(crate) async fn webxdc_host_call(
        &self,
        account: AccountId,
        instance: hub_core::webxdc::WebxdcInstanceId,
        method: String,
        params_json: String,
    ) -> Result<Value, &'static str> {
        let params = canonical_params(&params_json)?;
        let host_unavailable = BotReplyError::HOST_UNAVAILABLE.name();
        self.require_app_unlocked().map_err(|_| host_unavailable)?;
        let record = self
            .app
            .webxdc()
            .instance(account, &instance)
            .ok()
            .flatten()
            .ok_or(host_unavailable)?;
        if self.chat_lock_blocks(super::webxdc::webxdc_lock_target(&record)) {
            return Err(host_unavailable);
        }
        let hub_store::WebxdcPlace::Channel {
            room_id,
            channel_id,
            create_operation_id,
            ..
        } = record.place
        else {
            return Err(host_unavailable);
        };
        let waiter = {
            let device = self
                .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
                .await
                .map_err(|_| host_unavailable)?;
            hub_app::run_store_work(|| {
                self.app.scoped_rooms().yapp_host_call(
                    device.signing_device(),
                    room_id,
                    channel_id,
                    create_operation_id,
                    &method,
                    &params,
                )
            })
        };
        let waiter = match waiter {
            Ok(waiter) => waiter,
            Err(hub_app::ScopedRoomError::BotCall(code)) => return Err(code.name()),
            Err(_) => return Err(host_unavailable),
        };
        match waiter.outcome().await {
            BotInteractionOutcome::YappResult(bytes) => {
                HostValue::decode(&bytes, YAPP_RESULT_BYTES)
                    .map(|value| json_value(&value))
                    .map_err(|_| BotReplyError::INTERNAL.name())
            }
            BotInteractionOutcome::Failed(code) => Err(code.name()),
            BotInteractionOutcome::Ack | BotInteractionOutcome::Ephemeral(_) => {
                Err(BotReplyError::INTERNAL.name())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::{
        bot_messages::{BotButton, BotButtonExt, BotComponentRow, BotComponentRowExt, BotEmbedExt},
        bounded::{BoundedString, BoundedVec},
    };

    fn text<const N: usize>(value: &str) -> BoundedString<N> {
        BoundedString::new(value.to_owned()).unwrap()
    }

    #[test]
    fn json_params_become_canonical_host_values_and_hostile_ones_refuse() {
        let bytes = canonical_params(r#"{"b": [1, 2.5, "x", null, true], "a": -3}"#).unwrap();
        assert_eq!(
            HostValue::decode(&bytes, YAPP_PARAMS_BYTES).unwrap(),
            HostValue::Map(vec![
                ("a".to_owned(), HostValue::Integer(-3)),
                (
                    "b".to_owned(),
                    HostValue::List(vec![
                        HostValue::Integer(1),
                        HostValue::Float(2.5),
                        HostValue::String("x".to_owned()),
                        HostValue::Null,
                        HostValue::Bool(true),
                    ])
                ),
            ])
        );
        for hostile in [
            r#"{"__proto__": 1}"#,
            r#"{"constructor": {}}"#,
            "[[[[[[[[[1]]]]]]]]]",
            "not json",
            r#"{"a": 1, "a": 2}"#,
            r#"{"b": {"x": 1, "x": 1}}"#,
        ] {
            assert_eq!(
                canonical_params(hostile),
                Err("invalid_params"),
                "{hostile}"
            );
        }
        let many: String = format!(
            "{{{}}}",
            (0..65)
                .map(|index| format!("\"k{index:02}\": 0"))
                .collect::<Vec<_>>()
                .join(",")
        );
        assert_eq!(canonical_params(&many), Err("invalid_params"));
        let large = format!("\"{}\"", "x".repeat(9_000));
        assert_eq!(canonical_params(&large), Err("invalid_params"));
        assert_eq!(
            json_value(&HostValue::Map(vec![(
                "n".to_owned(),
                HostValue::List(vec![HostValue::Float(0.5), HostValue::Integer(i64::MIN)])
            )])),
            serde_json::json!({"n": [0.5, i64::MIN]})
        );
    }

    #[test]
    fn a_bot_message_s_cards_and_buttons_read_as_the_timeline_draws_them() {
        let rich = ScopedBotRich {
            embeds: Some(
                BoundedVec::new(vec![BotEmbed {
                    title: Some(text("Poll")),
                    description: None,
                    url: Some(text("https://example.com")),
                    color: Some(BotEmbedColor {
                        kind: BotEmbedColor::RGB,
                        value: 0x00ab_cdef,
                    }),
                    fields: BoundedVec::default(),
                    footer: None,
                    thumbnail: Some(0),
                    timestamp_ms: Some(5),
                    ext: BotEmbedExt::default(),
                }])
                .unwrap(),
            ),
            components: Some(
                BoundedVec::new(vec![BotComponentRow {
                    buttons: BoundedVec::new(vec![BotButton {
                        style: BotButtonStyle::DANGER,
                        label: text("Stop"),
                        custom_id: Some(text("stop")),
                        url: None,
                        disabled: true,
                        ext: BotButtonExt::default(),
                    }])
                    .unwrap(),
                    select: None,
                    ext: BotComponentRowExt::default(),
                }])
                .unwrap(),
            ),
        };
        assert_eq!(
            serde_json::to_value(scoped_bot_rich_dto(&rich)).unwrap(),
            serde_json::json!({
                "embeds": [{
                    "title": "Poll",
                    "url": "https://example.com",
                    "color": {"kind": "rgb", "hex": "#abcdef"},
                    "fields": [],
                    "thumbnail": 0,
                    "timestampMs": 5
                }],
                "rows": [{
                    "buttons": [{"style": "danger", "label": "Stop", "customId": "stop", "disabled": true}]
                }]
            })
        );
        assert_eq!(
            serde_json::to_value(ScopedBotInteractionResponse::Failed { code: "timeout" }).unwrap(),
            serde_json::json!({"kind": "failed", "code": "timeout"})
        );
    }
}
