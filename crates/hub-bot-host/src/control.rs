//! The bot control commands: what an owner (in the app, or at the server's CLI) may ask of a
//! bot. The same commands travel, end to end encrypted, from a paired owner to a server bot
//! (`hub_core::bot_control`), and run in-process for a local bot or the CLI.
//!
//! **No command runs arbitrary code.** Only `script_set_from` installs code, and only after a
//! `script_confirm` that names the hash of the exact manifest it showed. A remote owner may
//! install only from GitHub or an https zip, never from the bot machine's own files.
use crate::account::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The kinds reserved for the 0.0.3 automations (`automation_set` and its family). This build
/// answers them `unsupported`.
pub const AUTOMATION_KINDS: std::ops::RangeInclusive<u16> = 0x100..=0x1ff;
/// The most log lines one `logs_tail` answers.
pub const MAX_LOG_LINES: u16 = 200;

/// One control command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ControlCommand {
    Status,
    LogsTail {
        lines: u16,
    },
    Start,
    Stop,
    Restart,
    SetProfile {
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        about: Option<String>,
        /// A PNG avatar, base64.
        #[serde(default)]
        avatar_png: Option<String>,
    },
    JoinSpace {
        invite: String,
        /// The Space's mode for this bot; the bot's default when absent (a server bot mirrors,
        /// a local bot is standard).
        #[serde(default)]
        mode: Option<SpaceMode>,
    },
    LeaveSpace {
        space: String,
    },
    FriendAdd {
        code: String,
    },
    FriendRemove {
        account: String,
    },
    FriendList,
    OwnerList,
    OwnerRemove {
        account: String,
    },
    /// Fetches a package and answers its manifest summary and hash; installs nothing.
    ScriptSetFrom {
        source: String,
    },
    /// Installs the package `script_set_from` fetched, when `hash` names its manifest.
    ScriptConfirm {
        hash: String,
    },
    ScriptRemove,
    MirrorSet {
        space: String,
        on: bool,
        #[serde(default)]
        files: Option<String>,
        #[serde(default)]
        limit: Option<String>,
    },
}

/// How a bot holds one Space it is in.
///
/// - `mirror`: the bot is the Space's mirror on its host (full history, files by its file
///   mode, mirror standing); one bot per host per Space.
/// - `standard`: a member's storage from the join on, no backfill beyond the newest week, no
///   file downloads.
///
/// New modes are new values: an older bot refuses a mode it does not know.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpaceMode {
    Mirror,
    Standard,
}

impl ControlCommand {
    /// The command's kind number on the wire (`hub_core::bot_control::BotControlRequest::kind`).
    pub const fn kind(&self) -> u16 {
        match self {
            Self::Status => 1,
            Self::LogsTail { .. } => 2,
            Self::Start => 3,
            Self::Stop => 4,
            Self::Restart => 5,
            Self::SetProfile { .. } => 6,
            Self::JoinSpace { .. } => 7,
            Self::LeaveSpace { .. } => 8,
            Self::FriendAdd { .. } => 9,
            Self::FriendRemove { .. } => 10,
            Self::FriendList => 11,
            Self::OwnerList => 12,
            Self::OwnerRemove { .. } => 13,
            Self::ScriptSetFrom { .. } => 14,
            Self::ScriptConfirm { .. } => 15,
            Self::ScriptRemove => 16,
            Self::MirrorSet { .. } => 17,
        }
    }

    /// The command of wire `kind` with JSON `body` (the command's fields).
    pub fn decode(kind: u16, body: &[u8]) -> Result<Self, ControlError> {
        if AUTOMATION_KINDS.contains(&kind) {
            return Err(ControlError::new(
                "unsupported",
                "automations come in a later version",
            ));
        }
        let mut fields: serde_json::Map<String, Value> = if body.is_empty() {
            serde_json::Map::new()
        } else {
            serde_json::from_slice(body)
                .map_err(|_| ControlError::invalid("the body is not a JSON object"))?
        };
        let name = KINDS
            .iter()
            .find(|(number, _)| *number == kind)
            .map(|(_, name)| *name)
            .ok_or_else(|| ControlError::new("unsupported", "unknown command kind"))?;
        // The kind is the wire number's, whatever the body says.
        fields.remove("kind");
        let had_fields = !fields.is_empty();
        fields.insert("kind".into(), Value::String(name.into()));
        let command: Self = serde_json::from_value(Value::Object(fields))
            .map_err(|e| ControlError::invalid(format!("{name}: {e}")))?;
        debug_assert_eq!(command.kind(), kind);
        // A command without fields takes none: serde's tagged unit variants would ignore them.
        if had_fields && command.body().is_empty() {
            return Err(ControlError::invalid(format!("{name} takes no fields")));
        }
        Ok(command)
    }

    /// The command's JSON body without its kind.
    pub fn body(&self) -> Vec<u8> {
        let mut value = serde_json::to_value(self).unwrap_or_default();
        if let Some(object) = value.as_object_mut() {
            object.remove("kind");
            if object.is_empty() {
                return Vec::new();
            }
        }
        serde_json::to_vec(&value).unwrap_or_default()
    }
}

const KINDS: [(u16, &str); 17] = [
    (1, "status"),
    (2, "logs_tail"),
    (3, "start"),
    (4, "stop"),
    (5, "restart"),
    (6, "set_profile"),
    (7, "join_space"),
    (8, "leave_space"),
    (9, "friend_add"),
    (10, "friend_remove"),
    (11, "friend_list"),
    (12, "owner_list"),
    (13, "owner_remove"),
    (14, "script_set_from"),
    (15, "script_confirm"),
    (16, "script_remove"),
    (17, "mirror_set"),
];

/// A refused command: a stable code and a human message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlError {
    pub code: String,
    pub message: String,
}

impl ControlError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("invalid", message)
    }
}

impl std::fmt::Display for ControlError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ControlError {}

/// Who manages one bot: in-process for a local bot or the CLI, or over the encrypted control
/// channel for a paired server bot. The "My bots" views talk only to this.
pub trait BotController: Send + Sync {
    fn control(&self, command: ControlCommand) -> BoxFuture<'_, Result<Value, ControlError>>;
}

/// The owner's end of the control channel: sends one encoded command (`kind`, `body`) to the
/// bot `bot` this account owns and waits for its reply. The app implements it over friend
/// packets ([`hub_core::bot_owner::BotControlRequest`]).
pub trait OwnerLink: Send + Sync {
    fn send_control(
        &self,
        bot: &str,
        kind: u16,
        body: Vec<u8>,
    ) -> BoxFuture<'_, Result<hub_core::bot_owner::BotControlReply, ControlError>>;
}

/// A paired bot managed over [`OwnerLink`].
pub struct RemoteController {
    link: std::sync::Arc<dyn OwnerLink>,
    bot: String,
}

impl RemoteController {
    pub fn new(link: std::sync::Arc<dyn OwnerLink>, bot: impl Into<String>) -> Self {
        Self {
            link,
            bot: bot.into(),
        }
    }
}

impl BotController for RemoteController {
    fn control(&self, command: ControlCommand) -> BoxFuture<'_, Result<Value, ControlError>> {
        let (kind, body) = (command.kind(), command.body());
        Box::pin(async move {
            let reply = self.link.send_control(&self.bot, kind, body).await?;
            reply_result(&reply)
        })
    }
}

/// What a bot's reply says: the result, or the refusal with its code and message.
pub fn reply_result(reply: &hub_core::bot_owner::BotControlReply) -> Result<Value, ControlError> {
    let body: Value = serde_json::from_slice(reply.body.as_ref()).unwrap_or(Value::Null);
    if reply.ok {
        return Ok(body);
    }
    Err(ControlError::new(
        reply.code.as_str(),
        body.as_str().unwrap_or_default(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A link that answers like a bot: refuses `start`, lists owners otherwise.
    struct EchoLink(std::sync::Mutex<Vec<(String, u16, Vec<u8>)>>);

    impl OwnerLink for EchoLink {
        fn send_control(
            &self,
            bot: &str,
            kind: u16,
            body: Vec<u8>,
        ) -> BoxFuture<'_, Result<hub_core::bot_owner::BotControlReply, ControlError>> {
            self.0.lock().unwrap().push((bot.to_owned(), kind, body));
            let refused = kind == ControlCommand::Start.kind();
            Box::pin(async move {
                let (code, body) = if refused {
                    ("no_script", br#""no script is set""#.to_vec())
                } else {
                    ("", br#"{"owners":[]}"#.to_vec())
                };
                Ok(hub_core::bot_owner::BotControlReply {
                    version: hub_core::wire::WireVersion::new(),
                    request_id: [1; 16],
                    ok: !refused,
                    code: hub_core::bounded::BoundedString::new(code.to_owned()).unwrap(),
                    body: hub_core::bounded::BoundedBytes::new(body).unwrap(),
                    ext: hub_core::codec::OpaqueExtensions::default(),
                })
            })
        }
    }

    #[tokio::test]
    async fn a_remote_controller_sends_the_encoded_command_and_reads_the_reply() {
        let link = std::sync::Arc::new(EchoLink(std::sync::Mutex::new(Vec::new())));
        let remote = RemoteController::new(link.clone(), "ab");
        let listed = remote.control(ControlCommand::OwnerList).await.unwrap();
        assert_eq!(listed, serde_json::json!({"owners": []}));
        let refused = remote.control(ControlCommand::Start).await.unwrap_err();
        assert_eq!(
            (refused.code.as_str(), refused.message.as_str()),
            ("no_script", "no script is set")
        );
        let sent = link.0.lock().unwrap();
        assert_eq!(
            sent[0],
            (
                "ab".to_owned(),
                ControlCommand::OwnerList.kind(),
                Vec::new()
            )
        );
    }

    #[test]
    fn every_kind_round_trips_through_its_wire_number_and_body() {
        let commands = [
            ControlCommand::Status,
            ControlCommand::LogsTail { lines: 20 },
            ControlCommand::Start,
            ControlCommand::Stop,
            ControlCommand::Restart,
            ControlCommand::SetProfile {
                name: Some("Dice".into()),
                about: None,
                avatar_png: None,
            },
            ControlCommand::JoinSpace {
                invite: "x".into(),
                mode: Some(SpaceMode::Mirror),
            },
            ControlCommand::LeaveSpace { space: "aa".into() },
            ControlCommand::FriendAdd { code: "c".into() },
            ControlCommand::FriendRemove {
                account: "aa".into(),
            },
            ControlCommand::FriendList,
            ControlCommand::OwnerList,
            ControlCommand::OwnerRemove {
                account: "aa".into(),
            },
            ControlCommand::ScriptSetFrom {
                source: "github:o/r".into(),
            },
            ControlCommand::ScriptConfirm { hash: "h".into() },
            ControlCommand::ScriptRemove,
            ControlCommand::MirrorSet {
                space: "aa".into(),
                on: true,
                files: Some("recent:7".into()),
                limit: None,
            },
        ];
        for (index, command) in commands.iter().enumerate() {
            assert_eq!(usize::from(command.kind()), index + 1);
            assert_eq!(
                &ControlCommand::decode(command.kind(), &command.body()).unwrap(),
                command
            );
        }
    }

    #[test]
    fn unknown_reserved_and_malformed_commands_are_refused() {
        assert_eq!(
            ControlCommand::decode(0, b"").unwrap_err().code,
            "unsupported"
        );
        assert_eq!(
            ControlCommand::decode(99, b"").unwrap_err().code,
            "unsupported"
        );
        assert_eq!(
            ControlCommand::decode(0x100, b"{}").unwrap_err().code,
            "unsupported"
        );
        assert_eq!(
            ControlCommand::decode(0x1ff, b"{}").unwrap_err().code,
            "unsupported"
        );
        assert_eq!(
            ControlCommand::decode(7, b"{}").unwrap_err().code,
            "invalid"
        );
        assert_eq!(
            ControlCommand::decode(7, b"[1]").unwrap_err().code,
            "invalid"
        );
        // A field another kind has is refused, never silently taken.
        assert_eq!(
            ControlCommand::decode(1, br#"{"invite":"x"}"#)
                .unwrap_err()
                .code,
            "invalid"
        );
        // A body cannot choose another kind.
        assert_eq!(
            ControlCommand::decode(1, br#"{"kind":"script_remove"}"#).unwrap(),
            ControlCommand::Status
        );
    }
}
