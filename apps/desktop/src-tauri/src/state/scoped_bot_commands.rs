//! A bot's slash commands on the desktop (docs/design/bot-accounts.md, "Commands"): the
//! commands a member answers, read (and fetched first when this device lacks them, as a
//! member photo is), and a command run in a channel as a structured invocation with its
//! readable `/name …` text.

use std::sync::{Arc, atomic::Ordering};

use hub_app::{ScopedBotCommands, ScopedSpaceAvatarFetchError};
use hub_core::{
    bot_commands::{
        BotCommandList, BotCommandName, BotInvocation, BotInvocationOption, BotOptionKind,
        BotOptionValue, TypedBotOptionValue,
    },
    bounded::BoundedVec,
    ids::{AccountId, RoomChannelId, RoomId, RoomOperationId},
};
use serde::{Deserialize, Serialize};

use crate::network::DesktopScopedSpaceAvatarFetchNetworkError;

use super::scoped_space_settings::map_scoped_space_avatar_fetch_network_error;
use super::scoped_spaces::{
    ScopedErrorKind, ScopedMessageSentResponse, map_scoped_room_error, parse_scoped_account_id,
    parse_scoped_channel_id, parse_scoped_operation_id, parse_scoped_room_id, scoped_stale_binding,
};
use super::{DesktopState, DesktopStateError, encode_id, now_ms};

/// The slash command a message runs, as the timeline shows it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ScopedBotCommandRefDto {
    bot: String,
    name: String,
}

pub(super) fn scoped_bot_command_ref_dto(invocation: &BotInvocation) -> ScopedBotCommandRefDto {
    ScopedBotCommandRefDto {
        bot: encode_id(invocation.bot.as_bytes()),
        name: invocation.name.as_str().to_owned(),
    }
}

/// One choice of an option.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedBotOptionChoiceDto {
    name: String,
    value: String,
}

/// One option of a command. `kind` is `string`, `integer`, `number`, `boolean`, `user`,
/// `channel` or `role`; `unknown` for a kind this build does not know (the command cannot run).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedBotCommandOptionDto {
    name: String,
    description: String,
    kind: &'static str,
    required: bool,
    choices: Vec<ScopedBotOptionChoiceDto>,
}

/// One command.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedBotCommandDto {
    name: String,
    description: String,
    options: Vec<ScopedBotCommandOptionDto>,
}

/// A member's commands: `none` when its card names none, `notDownloaded` when this device
/// could not fetch them now, `ready` with the list.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedBotCommandsResponse {
    status: &'static str,
    commands: Vec<ScopedBotCommandDto>,
}

const fn kind_name(kind: BotOptionKind) -> &'static str {
    match kind {
        BotOptionKind::STRING => "string",
        BotOptionKind::INTEGER => "integer",
        BotOptionKind::NUMBER => "number",
        BotOptionKind::BOOLEAN => "boolean",
        BotOptionKind::USER => "user",
        BotOptionKind::CHANNEL => "channel",
        BotOptionKind::ROLE => "role",
        _ => "unknown",
    }
}

fn kind_of(name: &str) -> Option<BotOptionKind> {
    Some(match name {
        "string" => BotOptionKind::STRING,
        "integer" => BotOptionKind::INTEGER,
        "number" => BotOptionKind::NUMBER,
        "boolean" => BotOptionKind::BOOLEAN,
        "user" => BotOptionKind::USER,
        "channel" => BotOptionKind::CHANNEL,
        "role" => BotOptionKind::ROLE,
        _ => return None,
    })
}

fn commands_dto(list: &BotCommandList) -> Vec<ScopedBotCommandDto> {
    list.commands
        .as_slice()
        .iter()
        .map(|command| ScopedBotCommandDto {
            name: command.name.as_str().to_owned(),
            description: command.description.as_str().to_owned(),
            options: command
                .options
                .as_slice()
                .iter()
                .map(|option| ScopedBotCommandOptionDto {
                    name: option.name.as_str().to_owned(),
                    description: option.description.as_str().to_owned(),
                    kind: kind_name(option.kind),
                    required: option.required,
                    choices: option
                        .choices
                        .as_slice()
                        .iter()
                        .map(|choice| ScopedBotOptionChoiceDto {
                            name: choice.name.as_str().to_owned(),
                            value: choice.value.as_str().to_owned(),
                        })
                        .collect(),
                })
                .collect(),
        })
        .collect()
}

/// One option value a member set: its option's name and kind, and the value as text -- the
/// text itself for a string, the decimal for an integer or a number, `true` or `false` for a
/// boolean, the hex id for a user, a channel or a role.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScopedBotOptionInput {
    name: String,
    kind: String,
    value: String,
}

fn invalid_command() -> DesktopStateError {
    DesktopStateError::Scoped(ScopedErrorKind::InvalidBotCommand)
}

fn option_value(input: &ScopedBotOptionInput) -> Result<BotOptionValue, DesktopStateError> {
    let kind = kind_of(&input.kind).ok_or_else(invalid_command)?;
    let typed = match kind {
        BotOptionKind::STRING => TypedBotOptionValue::String(input.value.clone()),
        BotOptionKind::INTEGER => {
            TypedBotOptionValue::Integer(input.value.parse().map_err(|_| invalid_command())?)
        }
        BotOptionKind::NUMBER => {
            TypedBotOptionValue::Number(input.value.parse().map_err(|_| invalid_command())?)
        }
        BotOptionKind::BOOLEAN => match input.value.as_str() {
            "true" => TypedBotOptionValue::Boolean(true),
            "false" => TypedBotOptionValue::Boolean(false),
            _ => return Err(invalid_command()),
        },
        BotOptionKind::USER => TypedBotOptionValue::User(
            parse_scoped_account_id(&input.value).map_err(|_| invalid_command())?,
        ),
        BotOptionKind::CHANNEL => TypedBotOptionValue::Channel(
            parse_scoped_channel_id(&input.value).map_err(|_| invalid_command())?,
        ),
        _ => TypedBotOptionValue::Role(
            parse_scoped_operation_id(&input.value).map_err(|_| invalid_command())?,
        ),
    };
    BotOptionValue::new(&typed).ok_or_else(invalid_command)
}

/// The invocation the inputs make, checked against nothing but its own shape: the bot checks
/// what it receives against its own commands.
fn invocation(
    bot: AccountId,
    name: &str,
    options: &[ScopedBotOptionInput],
) -> Result<BotInvocation, DesktopStateError> {
    let options = options
        .iter()
        .map(|input| {
            Ok(BotInvocationOption {
                name: BotCommandName::new(&input.name).ok_or_else(invalid_command)?,
                value: option_value(input)?,
            })
        })
        .collect::<Result<Vec<_>, DesktopStateError>>()?;
    let invocation = BotInvocation {
        bot,
        name: BotCommandName::new(name).ok_or_else(invalid_command)?,
        options: BoundedVec::new(options).map_err(|_| invalid_command())?,
    };
    invocation.validate_shape().map_err(|_| invalid_command())?;
    Ok(invocation)
}

impl DesktopState {
    /// The slash commands the member `account_id` of `space_id` answers. A list this device
    /// does not hold yet is fetched first, as a member photo is (`scoped_member_photo`), never
    /// holding the network or operations lock across the download; one no device serves now
    /// reads as `notDownloaded`.
    pub async fn scoped_bot_commands(
        &self,
        space_id: String,
        account_id: String,
    ) -> Result<ScopedBotCommandsResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let account_id = parse_scoped_account_id(&account_id)?;
        match self.read_bot_commands(room_id, account_id).await? {
            ScopedBotCommands::List(list) => return Ok(ready(&list)),
            ScopedBotCommands::None => return Ok(none()),
            ScopedBotCommands::NotDownloaded => {}
        }
        self.open_network_content().await;
        let _slot = self.attachment_fetch_slot().await?;
        let mut network = self.network.lock().await;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(DesktopStateError::Scoped(
                ScopedErrorKind::NetworkUnavailable,
            ));
        }
        network
            .ensure_running(Arc::clone(&self.app))
            .await
            .map_err(|error| map_scoped_space_avatar_fetch_network_error(error.into()))?;
        let fetcher = network
            .attachment_fetcher(DesktopScopedSpaceAvatarFetchNetworkError::Unconfigured)
            .map_err(map_scoped_space_avatar_fetch_network_error)?;
        drop(network);
        let fetched = self
            .until_shutdown(fetcher.fetch_scoped_bot_commands(room_id, account_id))
            .await;
        match fetched {
            None => {
                return Err(DesktopStateError::Scoped(
                    ScopedErrorKind::NetworkUnavailable,
                ));
            }
            Some(Ok(()) | Err(ScopedSpaceAvatarFetchError::AlreadyAvailable)) => {}
            Some(Err(ScopedSpaceAvatarFetchError::NoBotCommands { .. })) => return Ok(none()),
            // No device of the bot serves the list now: the commands read as not here yet.
            Some(Err(_)) => return Ok(not_downloaded()),
        }
        Ok(match self.read_bot_commands(room_id, account_id).await? {
            ScopedBotCommands::List(list) => ready(&list),
            ScopedBotCommands::None => none(),
            ScopedBotCommands::NotDownloaded => not_downloaded(),
        })
    }

    async fn read_bot_commands(
        &self,
        room_id: RoomId,
        account_id: AccountId,
    ) -> Result<ScopedBotCommands, DesktopStateError> {
        // `content_blobs` before `operations`, as in `read_member_photo`.
        let blobs = self
            .content_blobs
            .lock()
            .await
            .as_ref()
            .cloned()
            .ok_or_else(|| DesktopStateError::Scoped(ScopedErrorKind::StorageUnavailable))?;
        let _operation = self.operations.write().await;
        self.ready_account()?;
        self.app
            .scoped_rooms()
            .bot_commands(&blobs, room_id, account_id)
            .await
            .map_err(map_scoped_room_error)
    }

    /// Runs the slash command `name` of the bot `bot_account_id` in `channel_id` of `space_id`
    /// (in the thread `thread` when one is named), with `options`, as one message whose text is
    /// `text`, the readable `/name …` line (`hub_app::ScopedRoomUseCases::send_bot_command`).
    #[allow(clippy::too_many_arguments)]
    pub async fn scoped_send_bot_command(
        &self,
        space_id: String,
        channel_id: String,
        thread: Option<String>,
        bot_account_id: String,
        name: String,
        options: Vec<ScopedBotOptionInput>,
        text: String,
    ) -> Result<ScopedMessageSentResponse, DesktopStateError> {
        let room_id = parse_scoped_room_id(&space_id)?;
        let channel_id: RoomChannelId = parse_scoped_channel_id(&channel_id)?;
        let thread: Option<RoomOperationId> = thread
            .as_deref()
            .map(parse_scoped_operation_id)
            .transpose()?;
        let bot = parse_scoped_account_id(&bot_account_id)?;
        let invocation = invocation(bot, &name, &options)?;
        let now = now_ms()?;
        let device = self
            .bind_device_for_write(DesktopStateError::DeviceUnlock, scoped_stale_binding)
            .await?;
        let result = hub_app::run_store_work(|| {
            let scoped = self.app.scoped_rooms();
            let signing = device.signing_device();
            scoped.refuse_unsendable_text(room_id, &text)?;
            scoped.ensure_writer_lane(signing, room_id, channel_id, now)?;
            scoped.send_bot_command(signing, room_id, channel_id, thread, invocation, &text, now)
        });
        let sent = result.map_err(map_scoped_room_error)?;
        let _ = self
            .app
            .scoped_rooms()
            .set_typing(room_id, channel_id, false);
        Ok(ScopedMessageSentResponse::new(sent))
    }
}

fn ready(list: &BotCommandList) -> ScopedBotCommandsResponse {
    ScopedBotCommandsResponse {
        status: "ready",
        commands: commands_dto(list),
    }
}

const fn none() -> ScopedBotCommandsResponse {
    ScopedBotCommandsResponse {
        status: "none",
        commands: Vec::new(),
    }
}

const fn not_downloaded() -> ScopedBotCommandsResponse {
    ScopedBotCommandsResponse {
        status: "notDownloaded",
        commands: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(name: &str, kind: &str, value: &str) -> ScopedBotOptionInput {
        ScopedBotOptionInput {
            name: name.to_owned(),
            kind: kind.to_owned(),
            value: value.to_owned(),
        }
    }

    #[test]
    fn the_inputs_make_a_typed_invocation_and_refuse_what_does_not_fit() {
        let bot = AccountId::from_bytes([7; 32]);
        let made = invocation(
            bot,
            "roll",
            &[
                input("sides", "integer", "20"),
                input("loud", "boolean", "true"),
            ],
        )
        .unwrap();
        assert_eq!(made.fallback_text(|_| None), "/roll sides:20 loud:true");
        assert!(invocation(bot, "roll", &[input("sides", "integer", "twenty")]).is_err());
        assert!(invocation(bot, "roll", &[input("loud", "boolean", "yes")]).is_err());
        assert!(invocation(bot, "roll", &[input("who", "user", "not-hex")]).is_err());
        assert!(invocation(bot, "Roll", &[]).is_err());
        assert!(invocation(bot, "roll", &[input("x", "mystery", "1")]).is_err());
        let user = encode_id(&[3; 32]);
        let made = invocation(bot, "slap", &[input("who", "user", &user)]).unwrap();
        assert_eq!(
            made.options.as_slice()[0].value.typed(),
            Some(TypedBotOptionValue::User(AccountId::from_bytes([3; 32])))
        );
    }
}
