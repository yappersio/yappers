//! The account side of "Add a bot": the card a bot answers before anything is
//! added, and the call a running bot host takes to answer one.
//!
//! The network protocol is `hub_net`'s `/hub/bot-add/1`; the bot host
//! (`hub-bot-host`'s `add`) owns the policy, the rate limits, the join and the
//! verification against its own synced room copy. This module hands it the
//! call, reads the local profile for a card, and holds the two checks the bot
//! runs before it joins anything:
//!
//! - [`precheck_bot_add_request`]: the request is signed by the key it names,
//!   its invite is one targeted invite for this bot in the named room, and the
//!   invite was made and signed by the very device that signs the request. A
//!   forged or mismatched request is refused here, before any join.
//! - [`HubApp::bot_add_requester_device_known`]: the request's device is one
//!   of the requester's current devices in this account's own copy of the
//!   requester's governance (a paired owner is a friend). Only a request that
//!   passes it is treated as the owner's: the owner skips the strangers' rate
//!   limit and may ask for mirror mode.

use tokio::sync::{mpsc, oneshot};

use hub_core::{
    bot_add::{
        BotAddCardCommand, BotAddOutcome, BotAddPreviewResponse, BotAddRequest, BotAddResponse,
    },
    bounded::BoundedString,
    codec::{OpaqueExtensions, decode_canonical_body},
    ids::AccountId,
    wire::WireVersion,
};

use crate::{HubApp, ScopedInviteLink, bot_command_files::read as read_command_file};

/// The checks a bot runs on an add request before it joins anything, on the
/// request alone: its device signature verifies under the key it names, its
/// invite parses as a targeted invite for `request.unsigned.bot` in the named
/// room, and the request's own device authored and signed that invite. Anything else is refused with
/// the closed outcome the app shows. The requester's right and device are
/// checked after the join, on the bot's own synced copy
/// (`ScopedRoomUseCases::verify_bot_add_request`).
pub fn precheck_bot_add_request(request: &BotAddRequest) -> Result<(), BotAddOutcome> {
    precheck_bot_add_request_explained(request, request.unsigned.invite.as_str())
        .map(|_| ())
        .map_err(|(outcome, _)| outcome)
}

/// Check the signed request and the invite resolved by the bot's own account.
/// Returns its operation id for the membership check, or a reason for the operator's log.
pub fn precheck_bot_add_request_explained(
    request: &BotAddRequest,
    resolved_invite: &str,
) -> Result<hub_core::ids::RoomOperationId, (BotAddOutcome, String)> {
    use hub_core::room_scoped_control::{
        DecodedRoomScopedControlAction, decode_room_scoped_control_action,
    };
    let unsigned = &request.unsigned;
    hub_crypto::verify_bot_add_request_signature(unsigned.requester_public_key, request).map_err(
        |error| {
            (
                BotAddOutcome::Unverified,
                format!("the request's signature: {error}"),
            )
        },
    )?;
    // A code signs the reference. Check its resolved ticket against the same
    // signed room, bot, requester and device as an embedded ticket.
    if resolved_invite != unsigned.invite.as_str()
        && !crate::ScopedJoinPreviewer::is_space_code(unsigned.invite.as_str())
    {
        return Err((BotAddOutcome::Invalid, "the invite changed".to_owned()));
    }
    let link = ScopedInviteLink::parse(resolved_invite)
        .map_err(|error| (BotAddOutcome::Invalid, format!("the invite link: {error}")))?;
    if link.room_id() != unsigned.room_id {
        return Err((
            BotAddOutcome::Invalid,
            "the invite is for another room".to_owned(),
        ));
    }
    let operation = link.invite_operation();
    let author = &operation.unsigned.id_body;
    if author.author_account_id != unsigned.requester {
        return Err((
            BotAddOutcome::NotAllowed,
            "the invite's author is not the requester".to_owned(),
        ));
    }
    // The invite was made by the very device that signs the request: a
    // request can never borrow, or forge, another device's invite.
    if author.author_device_id != unsigned.requester_device_id
        || author.author_device_generation != unsigned.requester_device_generation
    {
        return Err((
            BotAddOutcome::Unverified,
            format!(
                "the invite's author device (same device: {}, generation {} for {})",
                author.author_device_id == unsigned.requester_device_id,
                author.author_device_generation,
                unsigned.requester_device_generation
            ),
        ));
    }
    hub_crypto::verify_room_scoped_operation_signature(unsigned.requester_public_key, operation)
        .map_err(|error| {
            (
                BotAddOutcome::Unverified,
                format!("the invite's signature: {error}"),
            )
        })?;
    match decode_room_scoped_control_action(operation) {
        Ok(DecodedRoomScopedControlAction::TargetInviteCreated(invite))
            if invite.target_account_id == unsigned.bot =>
        {
            Ok(operation.unsigned.operation_id)
        }
        _ => Err((
            BotAddOutcome::Invalid,
            "the invite is no targeted invite for this bot".to_owned(),
        )),
    }
}

/// One call the network service hands the running bot host.
pub enum BotAddCall {
    Preview {
        request: hub_core::bot_add::BotAddPreviewRequest,
        reply: oneshot::Sender<Option<BotAddPreviewResponse>>,
    },
    Add {
        request: Box<BotAddRequest>,
        /// The direct address it came from; `None` when relayed.
        source: Option<std::net::IpAddr>,
        reply: oneshot::Sender<BotAddResponse>,
    },
}

/// The local profile pieces a bot card shows; the bot host adds its policy
/// and owner check.
pub struct LocalBotCard {
    pub name: String,
    pub about: Option<String>,
    pub automated: bool,
    pub avatar: Option<Vec<u8>>,
    pub commands: Vec<BotAddCardCommand>,
}

impl HubApp {
    /// Every bot add call from now on. The first call makes the channel; a
    /// second would replace it, which the one bot host per account never
    /// needs.
    pub fn subscribe_bot_add_calls(&self) -> mpsc::UnboundedReceiver<BotAddCall> {
        let mut sender = self
            .bot_add_sender
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (tx, rx) = mpsc::unbounded_channel();
        *sender = Some(tx);
        rx
    }

    fn bot_add_sender(&self) -> Option<mpsc::UnboundedSender<BotAddCall>> {
        self.bot_add_sender
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Sends one preview call to the running bot host.
    pub async fn request_bot_add_preview(
        &self,
        request: hub_core::bot_add::BotAddPreviewRequest,
    ) -> Option<BotAddPreviewResponse> {
        let sender = self.bot_add_sender()?;
        let (reply, response) = oneshot::channel();
        sender.send(BotAddCall::Preview { request, reply }).ok()?;
        tokio::time::timeout(std::time::Duration::from_secs(15), response)
            .await
            .ok()?
            .ok()
            .flatten()
    }

    /// Sends one add call to the running bot host and waits for its answer.
    pub async fn request_bot_add(
        &self,
        request: BotAddRequest,
        source: Option<std::net::IpAddr>,
    ) -> BotAddResponse {
        let request_id = request.unsigned.request_id;
        let unavailable = || BotAddResponse {
            version: WireVersion::new(),
            request_id,
            outcome: BotAddOutcome::Unavailable,
            detail: BoundedString::new("no bot answers here".to_owned())
                .unwrap_or_else(|_| unreachable!("short detail fits")),
            ext: OpaqueExtensions::default(),
        };
        let Some(sender) = self.bot_add_sender() else {
            return unavailable();
        };
        let (reply, response) = oneshot::channel();
        if sender
            .send(BotAddCall::Add {
                request: Box::new(request),
                source,
                reply,
            })
            .is_err()
        {
            return unavailable();
        }
        tokio::time::timeout(std::time::Duration::from_secs(110), response)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_else(unavailable)
    }

    /// Whether `request`'s device is one of its requester's current devices
    /// in this account's own copy of the requester's governance, and the
    /// request's signature verifies under that device's key. False on any
    /// missing fact (no relationship, a refresh pending, an unknown device).
    pub fn bot_add_requester_device_known(&self, request: &BotAddRequest) -> bool {
        let unsigned = &request.unsigned;
        let Ok(Some(identity)) = self.store().local_identity() else {
            return false;
        };
        if identity.account_id() == unsigned.requester {
            return false;
        }
        let Ok(manifest) = crate::delivery_retry::recipient_devices::current_manifest(
            self,
            identity.account_id(),
            unsigned.requester,
        ) else {
            return false;
        };
        manifest
            .id_body
            .active_devices
            .as_slice()
            .iter()
            .find(|entry| {
                entry.device_id == unsigned.requester_device_id
                    && entry.device_generation == unsigned.requester_device_generation
            })
            .is_some_and(|entry| {
                entry.signing_public_key == unsigned.requester_public_key
                    && hub_crypto::verify_bot_add_request_signature(
                        entry.signing_public_key,
                        request,
                    )
                    .is_ok()
            })
    }

    /// The local account's profile pieces for a card, read from this device's
    /// own view and kept command list.
    pub fn local_bot_card(&self, account: AccountId) -> Option<LocalBotCard> {
        let view = self.current_view(account).ok()?;
        let profile = view.profile()?;
        let automated = self
            .profile_automated(account, profile.operation_id)
            .ok()
            .flatten()
            .unwrap_or(false);
        let avatar = self
            .profile_avatar(account)
            .ok()
            .flatten()
            .map(|avatar| avatar.as_slice().to_vec());
        let commands = self
            .profile_commands(account, profile.operation_id)
            .ok()
            .flatten()
            .flatten()
            .and_then(|commands| read_command_file(self, account, &commands))
            .and_then(|bytes| {
                decode_canonical_body::<hub_core::bot_commands::BotCommandList>(&bytes).ok()
            })
            .map(|list| {
                list.commands
                    .as_slice()
                    .iter()
                    .filter_map(|command| {
                        Some(BotAddCardCommand {
                            name: BoundedString::new(command.name.as_str().to_owned()).ok()?,
                            description: BoundedString::new(
                                command.description.as_str().to_owned(),
                            )
                            .ok()?,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(LocalBotCard {
            name: profile.display_name.as_str().to_owned(),
            about: profile
                .about
                .as_ref()
                .map(|about| about.as_str().to_owned()),
            automated,
            avatar,
            commands,
        })
    }
}
