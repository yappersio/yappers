//! The bot's commands: each maps to the `DesktopState` calls the matching
//! Tauri command (or UI flow) makes, in the same order. See
//! `docs/operations/bot-swarm.md` for the list.

use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use hub_desktop_lib::swarm_hooks::{
    self, DmAttachmentSelectionRef, ReceivedAttachmentExpectedMetadata,
    ReceivedAttachmentFetchPurpose, ScopedAttachmentSelectionRef, ScopedChannelAccessChoice,
    ScopedChannelGranteeInput, ScopedTextReferenceInput,
};
use serde_json::{Value, json};

use super::{
    Bot, CmdError, CmdResult,
    view::{self, str_field, to_json},
    watcher,
};
use crate::{files, now_ms};

/// The outcome of the last fetch started for a `(nonce, file)` pair. The
/// start commands answer at once, so this is how a probe sees the actual
/// product result instead of a generic progress timeout.
static FETCH_STATUS: Mutex<BTreeMap<String, Value>> = Mutex::new(BTreeMap::new());

fn fetch_key(nonce: &str, file_name: &str) -> String {
    format!("{nonce}:{file_name}")
}

fn note_fetch(key: &str, status: Value) {
    if let Ok(mut statuses) = FETCH_STATUS.lock() {
        statuses.insert(key.to_owned(), status);
    }
}

struct Args<'a>(&'a Value);

impl Args<'_> {
    fn str(&self, key: &str) -> Result<String, CmdError> {
        self.0
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| CmdError::bad_args(format!("missing string `{key}`")))
    }

    fn opt_str(&self, key: &str) -> Option<String> {
        self.0.get(key).and_then(Value::as_str).map(str::to_owned)
    }

    fn u64_or(&self, key: &str, default: u64) -> u64 {
        self.0.get(key).and_then(Value::as_u64).unwrap_or(default)
    }

    fn bool_or(&self, key: &str, default: bool) -> bool {
        self.0.get(key).and_then(Value::as_bool).unwrap_or(default)
    }

    fn strings(&self, key: &str) -> Vec<String> {
        self.0
            .get(key)
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    }
}

fn restore_offer_error(code: &'static str) -> CmdError {
    CmdError::new(code, "friend backup offer")
}

async fn restore_ask<T: serde::Serialize>(
    action: impl Future<Output = Result<T, CmdError>>,
) -> CmdResult {
    let (response, offer_id) =
        hub_app::HubApp::request_backup_merge_offer(action, restore_offer_error).await?;
    let mut response = to_json(&response)?;
    response["offerId"] = json!(offer_id);
    Ok(response)
}

async fn merge_friend_backup<T: serde::Serialize>(
    offer_id: String,
    action: impl Future<Output = Result<T, CmdError>>,
) -> CmdResult {
    let result =
        hub_app::HubApp::act_on_backup_merge_offer(offer_id, action, restore_offer_error).await?;
    to_json(&result)
}

pub async fn dispatch(bot: &Arc<Bot>, cmd: &str, args: Value) -> CmdResult {
    let a = Args(&args);
    match cmd {
        "ping" => ping(bot),
        // Cross-version suite only: send a DM body carrying an extension field
        // this build knows only as an unknown field.
        "cross_version_inject_unknown" => cross_version_inject_unknown(bot, &a).await,
        "coverage_push_buckets" => crate::push::buckets::run()
            .await
            .map_err(|e| CmdError::new("push_buckets", e)),
        // Rank 66: remote control's grant, batch and revoke with the fake injector.
        "coverage_remote_control" => {
            swarm_hooks::remote_control_probe().map_err(|e| CmdError::new("remote_control", e))
        }
        // S7/S8's join probe: reset before the measured join, read after it.
        "coverage_join_probe" => {
            if a.bool_or("reset", false) {
                swarm_hooks::reset_join_probe();
            }
            let probe = swarm_hooks::join_probe();
            Ok(json!({
                "governanceClosedMs": probe.governance_closed_ms,
                "firstMessageMs": probe.first_message_ms,
                "firstMessageFromHistory": probe.first_message_from_history,
                "firstLiveMessageMs": probe.first_live_message_ms,
                "pageSeedTimesMs": probe.page_seed_times_ms,
                "bytesAtFirstScreen": probe.bytes_at_first_screen,
                "passDoneMs": probe.pass_done_ms,
            }))
        }
        "info" => info(bot).await,
        "privacy" => {
            if let Some(choice) = args.get("choice") {
                let choice = serde_json::from_value(choice.clone())
                    .map_err(|e| CmdError::bad_args(e.to_string()))?;
                Ok(to_json(&bot.state.connection_privacy_set(choice).await?)?)
            } else {
                Ok(to_json(&bot.state.connection_privacy_get())?)
            }
        }
        "relay_plan" => Ok(
            json!({"relays": swarm_hooks::effective_space_relays(&bot.state).map_err(|e| CmdError::new("relay_plan", e))?}),
        ),
        "relay_settings" => {
            if let Some(setting) = args.get("settings") {
                let setting = serde_json::from_value(setting.clone())
                    .map_err(|e| CmdError::bad_args(e.to_string()))?;
                Ok(to_json(&bot.state.set_relay_settings(setting).await?)?)
            } else {
                Ok(to_json(&bot.state.relay_settings().await?)?)
            }
        }
        "relay_route" => Ok(to_json(&bot.state.relay_route(a.opt_str("peer")).await?)?),
        "space_relay_status" => Ok(to_json(
            &bot.state
                .scoped_space_relay_status(a.str("spaceId")?)
                .await?,
        )?),
        "connected_peers" => Ok(to_json(&bot.state.connected_peers().await?)?),
        "space_relays" => Ok(to_json(
            &bot.state.scoped_space_relays(a.str("spaceId")?).await?,
        )?),
        "space_relays_set" => Ok(to_json(
            &bot.state
                .scoped_set_space_relays(a.str("spaceId")?, a.strings("relays"))
                .await?,
        )?),
        "space_relay_trust" => Ok(to_json(
            &bot.state
                .scoped_set_space_relay_trust(
                    a.str("spaceId")?,
                    a.strings("relays"),
                    a.bool_or("trusted", false),
                )
                .await?,
        )?),
        "coverage_corrupt_trust" => {
            std::fs::write(bot.data_dir.join("space-relay-trust.json"), b"{broken")
                .map_err(|e| CmdError::new("trust_fixture", e.to_string()))?;
            Ok(json!({}))
        }
        "mailbox_catalog" => mailbox_catalog(bot).await,
        "coverage_directory_left" => {
            swarm_hooks::directory_left_fixture(&bot.state, a.str("spaceId")?)
                .await
                .map_err(|e| CmdError::new("directory_fixture", e))
        }
        "dm_find" => view::find_dm(bot, &a.str("peer")?, &a.str("nonce")?).await,
        "receipt_preferences" => Ok(
            json!({"previous": swarm_hooks::receipt_preference(&bot.state, args["enabled"].as_bool()).map_err(|e| CmdError::new("receipt_policy", e))?}),
        ),
        "dm_mark_read" => Ok(to_json(
            &bot.state
                .mark_conversation_read(a.str("peer")?, a.str("archiveSeq")?)
                .await?,
        )?),
        "dm_activity" => Ok(to_json(&bot.state.recent_activity().await?)?),
        "delivery_invalidated" => {
            Ok(json!({"invalidated": bot.watcher.delivery_invalidated(&a.str("deliveryId")?)}))
        }
        "coverage_expired_request" => swarm_hooks::expired_request(&bot.state, &a.str("code")?)
            .await
            .map_err(|e| CmdError::new("expiry_fixture", e)),
        "coverage_network_start_fault" => {
            swarm_hooks::network_start_fault(&bot.state, a.bool_or("arm", false))
                .map_err(|e| CmdError::new("network_start_fixture", e))
        }
        "coverage_sibling_interests" => swarm_hooks::sibling_wake_fixture(
            &bot.state,
            a.opt_str("spaceId"),
            a.bool_or("inspect", false),
        )
        .map_err(|e| CmdError::new("sibling_interests_fixture", e)),
        "coverage_foreground_mailbox" => {
            swarm_hooks::foreground_mailbox(&bot.state);
            Ok(json!({"queued":true}))
        }
        "coverage_mailbox_state" => {
            swarm_hooks::mailbox_state(&bot.state, a.opt_str("peer").as_deref())
                .map_err(|e| CmdError::new("mailbox_fixture", e))
        }
        "coverage_pending_friend_requests" => Ok(json!({
            "pending": swarm_hooks::pending_friend_requests(&bot.state)
                .map_err(|e| CmdError::new("pending_friend_requests", e))?,
        })),
        "coverage_relationship_events" => Ok(json!({
            "events": swarm_hooks::relationship_event_count(&bot.state),
        })),
        "coverage_delivery_copies" => swarm_hooks::delivery_copies(&a.str("deliveryId")?)
            .map_err(|e| CmdError::new("delivery_copies", e)),
        "mailbox_status" => Ok(to_json(&bot.state.mailbox_settings().await?)?),
        "mailbox_check" => {
            let setting =
                serde_json::from_value(args).map_err(|e| CmdError::bad_args(e.to_string()))?;
            Ok(to_json(&bot.state.check_mailbox_change(setting).await?)?)
        }
        "mailbox_confirm" => {
            let setting = serde_json::from_value(args["settings"].clone())
                .map_err(|e| CmdError::bad_args(e.to_string()))?;
            Ok(to_json(
                &bot.state
                    .confirm_mailbox_change(setting, a.str("confirmation")?, a.str("language")?)
                    .await?,
            )?)
        }
        "mailbox_set" => {
            let setting =
                serde_json::from_value(args).map_err(|e| CmdError::bad_args(e.to_string()))?;
            Ok(to_json(&bot.state.set_mailbox_settings(setting).await?)?)
        }
        "dm_page" => Ok(to_json(
            &bot.state
                .conversation_page(a.str("peer")?, a.opt_str("beforeSeq"))
                .await?,
        )?),
        "dm_count" => view::count_dm(bot, &a.str("peer")?, &a.str("nonce")?).await,
        "dm_history_share_state" => Ok(to_json(
            &bot.state.dm_history_share_state(a.str("peer")?).await?,
        )?),
        "dm_history_share_ask" => Ok(to_json(
            &bot.state
                .dm_history_share_ask(
                    a.str("peer")?,
                    u32::try_from(a.u64_or("days", 0)).map_err(|_| CmdError::bad_args("days"))?,
                )
                .await?,
        )?),
        "dm_history_share_pending" => Ok(to_json(&bot.state.dm_history_share_pending().await?)?),
        "dm_history_share_approve" => Ok(to_json(
            &bot.state
                .dm_history_share_approve(a.str("peer")?, a.str("requestId")?)
                .await?,
        )?),
        "dm_history_share_decline" => {
            bot.state
                .dm_history_share_decline(a.str("peer")?, a.str("requestId")?)
                .await?;
            Ok(json!({}))
        }
        "dm_history_share_stop" => Ok(to_json(
            &bot.state.dm_history_share_stop(a.str("peer")?).await?,
        )?),
        "dm_history_share_cancel" => {
            bot.state.dm_history_share_cancel(a.str("peer")?).await?;
            Ok(json!({}))
        }
        "snapshot" => Ok(to_json(&bot.state.snapshot()?)?),
        "create_account" => create_account(bot, &a).await,
        "keystore_probe" => keystore_probe().await,
        "start_pairing" => start_pairing(bot).await,
        "show_pairing_code" => {
            let snapshot =
                to_json(&swarm_hooks::show_pairing_code(&bot.state, root_password()).await?)?;
            Ok(json!({ "pairingInvitation": snapshot["account"]["pairingInvitation"] }))
        }
        "start_device_pairing_from_code" => {
            let code = a.str("code")?;
            let snapshot =
                to_json(&swarm_hooks::start_device_pairing_from_code(&bot.state, &code).await?)?;
            Ok(json!({ "pairing": snapshot["account"]["pairing"] }))
        }
        "cancel_pairing_code" => {
            let snapshot = to_json(&swarm_hooks::cancel_pairing_code(
                &bot.state,
                &a.str("sessionId")?,
            )?)?;
            Ok(json!({ "pairingInvitation": snapshot["account"]["pairingInvitation"] }))
        }
        "wait_ready" => wait_ready(bot, &a).await,
        "approve_pairing" => approve_pairing(bot, &a).await,
        "answer_pairing_words" => answer_pairing_words(bot, &a).await,
        "set_profile" => set_profile(bot, &a).await,
        "friend_code" => friend_code(bot, &a).await,
        "resolve_code" => Ok(to_json(
            &bot.state.resolve_short_code(a.str("code")?).await?,
        )?),
        "request_friend" => request_friend(bot, &a).await,
        // The lookup code flows: rotating the permanent friend code (Change
        // link), a Space's code for its join link or one person's invite,
        // the code of a join link made earlier, and joining by a code.
        "rotate_permanent_code" => Ok(to_json(&bot.state.rotate_permanent_friend_code().await?)?),
        "space_code" => Ok(to_json(
            &bot.state
                .create_space_short_code(
                    a.str("spaceId")?,
                    a.opt_str("targetAccountId"),
                    a.opt_str("shortLifetime"),
                )
                .await?,
        )?),
        "space_link_code" => Ok(to_json(
            &bot.state
                .space_join_link_code(
                    a.str("spaceId")?,
                    a.str("linkOperationId")?,
                    a.opt_str("shortLifetime"),
                )
                .await?,
        )?),
        "rotate_space_code" => Ok(to_json(
            &bot.state
                .rotate_space_short_code(a.str("code")?, a.opt_str("shortLifetime"))
                .await?,
        )?),
        "join_space_by_code" => {
            choose_history(bot, &a).await?;
            Ok(to_json(
                &bot.state
                    .join_space_by_code(
                        a.str("code")?,
                        a.opt_str("displayName"),
                        a.opt_str("note"),
                        a.str("expectedSpaceId")?,
                    )
                    .await?,
            )?)
        }
        "contacts" => contacts(bot),
        "accept_friend" => accept_friend(bot, &a).await,
        "decline_friend" => decline_friend(bot, &a).await,
        "unfriend" => Ok(to_json(&bot.state.remove_friend(a.str("peer")?).await?)?),
        "block" => {
            bot.state.block_contact(a.str("peer")?).await?;
            Ok(json!({}))
        }
        "unblock" => {
            bot.state.unblock_contact(a.str("peer")?).await?;
            Ok(json!({}))
        }
        "send_dm" => send_dm(bot, &a).await,
        "send_dm_files" => send_dm_files(bot, &a).await,
        // Audio lab: this bot is built headless, where pokes (a GUI feature) do not exist.
        "poke_accept" | "send_poke" | "poke_state" | "poke_mute" | "poke_forced" | "poke_flood"
        | "poke_stats" => Err(CmdError::new("headless", "pokes need the GUI build")),
        "edit_dm" => edit_dm(bot, &a).await,
        "delete_dm" => delete_dm(bot, &a).await,
        "react_dm" => react_dm(bot, &a).await,
        "space_session" => Ok(
            json!({"connected":swarm_hooks::ensure_space_session(&bot.state,a.str("spaceId")?,a.str("peer")?).await.map_err(|e|CmdError::new("space_session",e))?}),
        ),
        "space_find" => {
            view::find_space_message(
                bot,
                &a.str("spaceId")?,
                &a.str("channelId")?,
                &a.str("nonce")?,
            )
            .await
        }
        "space_around" => to_json(
            &bot.state
                .scoped_channel_messages_around(
                    a.str("spaceId")?,
                    a.str("channelId")?,
                    a.str("operationId")?,
                    20,
                )
                .await?,
        ),
        "spaces" => Ok(to_json(&bot.state.scoped_list_spaces().await?)?),
        "space_history" => swarm_hooks::history_evidence(&bot.state, a.str("spaceId")?)
            .map_err(|e| CmdError::new("history_evidence", e)),
        "peer_devices" => swarm_hooks::peer_devices(&bot.state, a.str("peer")?)
            .map_err(|e| CmdError::new("peer_devices", e)),
        "relationship_lane_evidence" => {
            swarm_hooks::relationship_lane_evidence(&bot.state, a.str("peer")?)
                .map_err(|e| CmdError::new("relationship_lane_evidence", e))
        }
        "create_space" => create_space(bot, &a).await,
        "space_channels" => Ok(to_json(
            &bot.state.scoped_space_channels(a.str("spaceId")?).await?,
        )?),
        // An open text channel, as the channel dialog creates one.
        "create_channel" => Ok(to_json(
            &bot.state
                .scoped_create_channel(
                    a.str("spaceId")?,
                    a.str("name")?,
                    ScopedChannelAccessChoice::Open,
                    None,
                )
                .await?,
        )?),
        "invite_link" => Ok(to_json(
            &bot.state
                .scoped_create_invite_link(a.str("spaceId")?, a.str("targetAccountId")?)
                .await?,
        )?),
        "redeem_invite" => redeem_invite(bot, &a).await,
        "join_link" => join_link(bot, &a).await,
        "redeem_join_link" => redeem_join_link(bot, &a).await,
        "pending_requests" => Ok(to_json(
            &bot.state
                .scoped_pending_join_requests(a.str("spaceId")?)
                .await?,
        )?),
        "approve_request" => Ok(to_json(
            &bot.state
                .scoped_approve_join_request(a.str("spaceId")?, a.str("requester")?)
                .await?,
        )?),
        "send_space" => send_space(bot, &a).await,
        "webxdc_send_channel_app" => Ok(swarm_hooks::webxdc_send_channel_app(
            &bot.state,
            &a.str("spaceId")?,
            &a.str("channelId")?,
            b"PK probe bundle".to_vec(),
        )
        .await?),
        "webxdc_channel_payloads" => Ok(json!({
            "payloads": swarm_hooks::webxdc_channel_payloads(
                &bot.state,
                &a.str("spaceId")?,
                &a.str("channelId")?,
                &a.str("operationId")?,
            )
            .await?
        })),
        "webxdc_channel_update" => {
            swarm_hooks::webxdc_channel_update(
                &bot.state,
                &a.str("spaceId")?,
                &a.str("channelId")?,
                &a.str("operationId")?,
                &a.str("payload")?,
            )
            .await?;
            Ok(json!({}))
        }
        "webxdc_channel_update_log" => Ok(json!({
            "log": swarm_hooks::webxdc_channel_update_log(
                &bot.state,
                &a.str("spaceId")?,
                &a.str("channelId")?,
                &a.str("operationId")?,
            )
            .await?
        })),
        "press_bot_component" => Ok(to_json(
            &swarm_hooks::press_bot_component(
                &bot.state,
                a.str("spaceId")?,
                a.str("channelId")?,
                a.str("operationId")?,
                a.str("customId")?,
                a.strings("values"),
            )
            .await?,
        )?),
        "yapp_host_call" => Ok(swarm_hooks::yapp_host_call(
            &bot.state,
            a.str("instance")?,
            a.str("method")?,
            a.str("params")?,
        )
        .await
        // The host's own refusal is the code (`host_unavailable`, `unknown_method`,
        // `invalid_params`, ...), as the probes judge it.
        .map_err(|code| CmdError::new(&code, "yapp_host_call"))?),
        "webxdc_create_app_room" => Ok(json!({
            "channelId": swarm_hooks::webxdc_create_app_room(
                &bot.state,
                &a.str("spaceId")?,
                &a.str("name")?,
            )
            .await?
        })),
        "webxdc_set_room_app" => Ok(json!({
            "pinOperationId": swarm_hooks::webxdc_set_room_app(
                &bot.state,
                &a.str("spaceId")?,
                &a.str("channelId")?,
                format!("PK probe room bundle {}", a.str("version")?).into_bytes(),
                a.opt_str("reset").as_deref() == Some("true"),
            )
            .await?
        })),
        "webxdc_room_payloads" => Ok(
            match swarm_hooks::webxdc_room_payloads(
                &bot.state,
                &a.str("spaceId")?,
                &a.str("channelId")?,
            )
            .await?
            {
                Some((epoch, payloads)) => json!({"epoch": epoch, "payloads": payloads}),
                None => json!({"epoch": null, "payloads": null}),
            },
        ),
        "webxdc_room_compact" => Ok(json!({
            "pin": swarm_hooks::webxdc_room_compact(
                &bot.state,
                &a.str("spaceId")?,
                &a.str("channelId")?,
                &a.str("state")?,
            )
            .await?
        })),
        "webxdc_room_update" => {
            swarm_hooks::webxdc_room_update(
                &bot.state,
                &a.str("spaceId")?,
                &a.str("channelId")?,
                &a.str("payload")?,
            )
            .await?;
            Ok(json!({}))
        }
        "webxdc_room_realtime_join" => Ok(json!({
            "outcome": swarm_hooks::webxdc_room_realtime_join(
                &bot.state,
                &a.str("spaceId")?,
                &a.str("channelId")?,
            )
            .await?
        })),
        "webxdc_room_realtime_send" => {
            swarm_hooks::webxdc_room_realtime_send(
                &bot.state,
                &a.str("spaceId")?,
                &a.str("channelId")?,
                &a.str("payload")?,
            )
            .await?;
            Ok(json!({}))
        }
        "webxdc_room_realtime_received" => Ok(json!({
            "frames": swarm_hooks::webxdc_room_realtime_received(&bot.state)
        })),
        "webxdc_room_realtime_leave" => {
            swarm_hooks::webxdc_room_realtime_leave(
                &bot.state,
                &a.str("spaceId")?,
                &a.str("channelId")?,
            )
            .await?;
            Ok(json!({}))
        }
        // Yapps realtime in a text channel (`--coverage app-live`).
        "webxdc_live_join" => {
            swarm_hooks::app_live::join(
                &bot.state,
                &a.str("spaceId")?,
                &a.str("channelId")?,
                &a.str("operationId")?,
            )
            .await?;
            Ok(json!({}))
        }
        "webxdc_live_burst" => Ok(json!({
            "sent": swarm_hooks::app_live::burst(
                &bot.state,
                &a.str("tag")?,
                u32::try_from(a.u64_or("count", 1)).unwrap_or(u32::MAX),
                a.u64_or("intervalMs", 0),
                usize::try_from(a.u64_or("bytes", 0)).unwrap_or(usize::MAX),
            )
            .await?
        })),
        "webxdc_live_received" => Ok(json!({
            "frames": swarm_hooks::app_live::received(&bot.state),
            "seen": swarm_hooks::app_live::frames_seen(),
        })),
        "webxdc_live_leave" => {
            swarm_hooks::app_live::leave(&bot.state);
            Ok(json!({}))
        }
        "poll_create" => poll_create(bot, &a).await,
        "poll_vote" => poll_vote(bot, &a).await,
        "poll_end" => poll_end(bot, &a).await,
        "poll_read" => poll_read(bot, &a).await,
        // The busy Space's polls carry no item marker: they name the card by its message id.
        "poll_vote_id" => to_json(
            &bot.state
                .scoped_set_poll_vote(
                    a.str("spaceId")?,
                    a.str("channelId")?,
                    a.str("messageId")?,
                    u16::try_from(a.u64_or("choices", 0))
                        .map_err(|_| CmdError::bad_args("choices out of range"))?,
                )
                .await?,
        ),
        "poll_end_id" => to_json(
            &bot.state
                .scoped_end_poll(a.str("spaceId")?, a.str("channelId")?, a.str("messageId")?)
                .await?,
        ),
        "dm_poll_create" => dm_poll_create(bot, &a).await,
        "dm_poll_vote" => dm_poll_vote(bot, &a).await,
        "dm_poll_end" => dm_poll_end(bot, &a).await,
        "send_space_files" => send_space_files(bot, &a).await,
        "edit_space" => edit_space(bot, &a).await,
        // Space flood #1 (rank 65): the object bytes an author keeps here.
        "space_object_budget" => Ok(json!({
            "bytes": swarm_hooks::space_object_budget(
                &bot.state,
                a.str("spaceId")?,
                a.str("channelId")?,
                a.str("accountId")?,
            )
            .map_err(|e| CmdError::new("space_object_budget", e))?
        })),
        "delete_space" => delete_space(bot, &a).await,
        "react_space" => react_space(bot, &a).await,
        "react_space_id" => to_json(
            &bot.state
                .scoped_set_reaction(
                    a.str("spaceId")?,
                    a.str("channelId")?,
                    a.str("messageId")?,
                    a.str("emoji")?,
                    a.bool_or("present", true),
                )
                .await?,
        ),
        // A reaction to the message a bot's send named: the bot protocol's `message_id` is the
        // message's create operation id, which a reaction resolves to its message id first, as
        // the bot host does for the bot's own reactions.
        "react_space_op" => react_space_op(bot, &a).await,
        "pin_space" => pin_space(bot, &a).await,
        "unpin_space" => {
            let message = view::find_space_message(
                bot,
                &a.str("spaceId")?,
                &a.str("channelId")?,
                &a.str("nonce")?,
            )
            .await?;
            Ok(to_json(
                &bot.state
                    .scoped_unpin_message(
                        a.str("spaceId")?,
                        a.str("channelId")?,
                        str_field(&message, "messageId")
                            .ok_or_else(|| CmdError::bad_args("messageId"))?
                            .to_owned(),
                    )
                    .await?,
            )?)
        }
        "pins" => Ok(to_json(
            &bot.state
                .scoped_pinned_messages(a.str("spaceId")?, a.str("channelId")?, None)
                .await?,
        )?),
        "prune" => Ok(to_json(
            &bot.state
                .scoped_prune_content(
                    a.str("spaceId")?,
                    Some(a.strings("channelIds")),
                    a.u64_or("beforeMs", 0),
                    a.bool_or("keepPinned", true),
                )
                .await?,
        )?),
        "unban" => Ok(to_json(
            &bot.state
                .scoped_unban_member(a.str("spaceId")?, a.str("accountId")?)
                .await?,
        )?),
        "space_moderation" => Ok(to_json(
            &bot.state.scoped_space_moderation(a.str("spaceId")?).await?,
        )?),
        // ADR 0063: the owner offers, the heir accepts, either closes.
        "offer_owner" => Ok(to_json(
            &bot.state
                .scoped_offer_ownership(
                    a.str("spaceId")?,
                    a.str("accountId")?,
                    a.opt_str("rootPassword").or_else(root_password),
                )
                .await?,
        )?),
        "accept_owner" => Ok(to_json(
            &bot.state
                .scoped_accept_ownership(
                    a.str("spaceId")?,
                    a.str("offerId")?,
                    a.opt_str("rootPassword").or_else(root_password),
                )
                .await?,
        )?),
        "close_owner_offer" => Ok(to_json(
            &bot.state
                .scoped_close_ownership_offer(
                    a.str("spaceId")?,
                    a.str("offerId")?,
                    a.opt_str("rootPassword").or_else(root_password),
                )
                .await?,
        )?),
        "report_submit" => {
            let input = serde_json::from_value(args.clone())
                .map_err(|e| CmdError::bad_args(e.to_string()))?;
            Ok(to_json(&bot.state.submit_private_report(input).await?)?)
        }
        "reports" => Ok(to_json(
            &bot.state.private_reports(a.str("spaceId")?, None).await?,
        )?),
        "report_resolve" => {
            let state = serde_json::from_value(args["state"].clone())
                .map_err(|e| CmdError::bad_args(e.to_string()))?;
            bot.state
                .resolve_private_report(a.str("spaceId")?, a.str("reportId")?, state)
                .await?;
            Ok(json!({}))
        }
        "define_role" => define_role(bot, &a).await,
        "assign_role" => Ok(to_json(
            &bot.state
                .scoped_assign_role(a.str("spaceId")?, a.str("roleId")?, a.str("accountId")?)
                .await?,
        )?),
        "unassign_role" => Ok(to_json(
            &bot.state
                .scoped_unassign_role(a.str("spaceId")?, a.str("roleId")?, a.str("accountId")?)
                .await?,
        )?),
        "kick" => Ok(to_json(
            &bot.state
                .scoped_kick_member(a.str("spaceId")?, a.str("accountId")?)
                .await?,
        )?),
        // Moderation pack (rank 63): a timeout, or its lift without
        // `durationMs`, and the join guard.
        "timeout" => Ok(to_json(
            &bot.state
                .scoped_time_out_member(
                    a.str("spaceId")?,
                    a.str("accountId")?,
                    a.0.get("durationMs").and_then(Value::as_u64),
                )
                .await?,
        )?),
        "join_guard" => Ok(to_json(
            &bot.state
                .scoped_set_join_guard(
                    a.str("spaceId")?,
                    a.bool_or("lockdown", false),
                    u32::try_from(a.u64_or("maxJoins", 0)).unwrap_or(u32::MAX),
                    u32::try_from(a.u64_or("perMinutes", 0)).unwrap_or(u32::MAX),
                )
                .await?,
        )?),
        "leave" => Ok(to_json(
            &bot.state.scoped_leave_space(a.str("spaceId")?).await?,
        )?),
        "members" => members(bot, &a.str("spaceId")?).await,
        "log_export_probe" => swarm_hooks::log_export_probe(&a.str("messageCanary")?)
            .map_err(|e| CmdError::new("log_export", e)),
        "backup_export" => {
            swarm_hooks::backup_export(
                &bot.state,
                a.str("accountId")?,
                &bot.work_dir.join("coverage.yappers-backup"),
                root_password(),
            )
            .await
            .map_err(|e| CmdError::new("backup_export", e))?;
            // A probe that carries the file to another machine asks for its bytes.
            if a.bool_or("inline", false) {
                let bytes = std::fs::read(bot.work_dir.join("coverage.yappers-backup"))
                    .map_err(|e| CmdError::new("backup_export", e.to_string()))?;
                return Ok(json!({"saved":true,
                    "backupBase64": data_encoding::BASE64.encode(&bytes)}));
            }
            Ok(json!({"saved":true}))
        }
        // The restore fixture's recovery words, for a restore on another device.
        "recovery_words" => {
            let words = std::fs::read_to_string(bot.work_dir.join("recovery-words"))
                .map_err(|e| CmdError::new("restore_fixture", e.to_string()))?;
            Ok(json!({"words": words.trim()}))
        }
        "restore_begin" => {
            if std::env::var("HUB_SWARM_RESTORE_FIXTURE").as_deref() != Ok("1") {
                return Err(CmdError::bad_args("restore fixture not enabled"));
            }
            // Words and a backup file another device carried here (a restore on another
            // machine), else this device's own fixture files.
            let words = match a.opt_str("words") {
                Some(words) => words,
                None => std::fs::read_to_string(bot.work_dir.join("recovery-words"))
                    .map_err(|e| CmdError::new("restore_fixture", e.to_string()))?,
            };
            if let Some(backup) = a.opt_str("backupBase64") {
                let bytes = data_encoding::BASE64
                    .decode(backup.as_bytes())
                    .map_err(|_| CmdError::bad_args("backupBase64"))?;
                std::fs::create_dir_all(&bot.work_dir)
                    .and_then(|()| {
                        std::fs::write(bot.work_dir.join("coverage.yappers-backup"), bytes)
                    })
                    .map_err(|e| CmdError::new("restore_fixture", e.to_string()))?;
            }
            bot.state.import_account_with_password(words, None).await?;
            if a.bool_or("file", false) {
                swarm_hooks::restore_file(
                    &bot.state,
                    a.str("accountId")?,
                    &bot.work_dir.join("coverage.yappers-backup"),
                )
                .await
                .map_err(|e| CmdError::new("restore_file", e))?;
            }
            swarm_hooks::spawn_network_start(Arc::clone(&bot.state));
            Ok(json!({"started":true}))
        }
        "restore_status" => Ok(to_json(&bot.state.restore_backup_search().await?)?),
        // How many enrolled stores hold this device's recovery record.
        "recovery_published" => swarm_hooks::recovery_published(&bot.state)
            .map_err(|error| CmdError::new("recovery_published", error)),
        "restore_confirm" => {
            let action = serde_json::from_value(a.0["action"].clone())
                .map_err(|_| CmdError::bad_args("action"))?;
            Ok(to_json(
                &bot.state
                    .confirm_restore_backup(action, root_password())
                    .await?,
            )?)
        }
        // #59: the "Get your backup from a trusted friend" dialog's ask.
        "restore_ask" => {
            restore_ask(async {
                bot.state
                    .ask_friend_for_restore_backup(
                        a.opt_str("code"),
                        a.opt_str("accountId"),
                        root_password(),
                    )
                    .await
                    .map_err(CmdError::from)
            })
            .await
        }
        // Owner request 2026-11-06: merge a friend's copy into a working device.
        "merge_friend_backup" => {
            merge_friend_backup(a.str("offerId")?, async {
                bot.state
                    .merge_friend_backup()
                    .await
                    .map_err(CmdError::from)
            })
            .await
        }
        "restore_skip" => {
            bot.state.skip_restore_backup_search()?;
            Ok(json!({}))
        }
        // RT-2 (fix 3): the holders that answered the restore as friends, waiting for a choice.
        "restore_answered" => Ok(json!({
            "friends": to_json(&bot.state.restore_answered_friends()?)?
        })),
        // RT-2 (fix 3): "Send friend requests" with one answered holder checked.
        "restore_keep" => {
            bot.state
                .decide_restore_answered_friends(&[a.str("accountId")?], &[])?;
            Ok(json!({}))
        }
        "salvage_status" => {
            swarm_hooks::salvage_status(&bot.state).map_err(|e| CmdError::new("salvage_status", e))
        }
        "salvage_scan" => {
            swarm_hooks::salvage_scan(&bot.state).map_err(|e| CmdError::new("salvage_scan", e))
        }
        "salvage_import" => {
            swarm_hooks::salvage_import(&bot.state, a.strings("categories"), a.opt_str("password"))
                .map_err(|e| CmdError::new("salvage_import", e))
        }
        "salvage_skip" => {
            swarm_hooks::salvage_skip(&bot.state).map_err(|e| CmdError::new("salvage_skip", e))
        }
        "restore_devices" => Ok(to_json(&bot.state.restore_device_review()?)?),
        "remove_devices" => {
            let targets = args
                .get("devices")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| {
                            Some((
                                item.get("deviceId")?.as_str()?.to_owned(),
                                u32::try_from(item.get("deviceGeneration")?.as_u64()?).ok()?,
                            ))
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            // The bot waits for the background part too, so a probe reads the finished removal.
            let (response, follow_up) = bot.state.remove_devices(targets, root_password()).await?;
            bot.state.finish_device_removal(follow_up).await;
            Ok(to_json(&response)?)
        }
        "backdated" => swarm_hooks::backdated_record(
            &bot.state,
            a.str("kind")?,
            a.str("spaceId")?,
            a.str("target")?,
            a.u64_or("createdAtMs", 0),
        )
        .await
        .map_err(|e| CmdError::new("backdated", e)),
        "relay_ops" => swarm_hooks::relay_operations(
            &bot.state,
            a.str("spaceId")?,
            a.strings("operations"),
            a.strings("objects"),
        )
        .map_err(|e| CmdError::new("relay_ops", e)),
        "export_channel_records" => swarm_hooks::export_channel_records(
            &bot.state,
            a.str("spaceId")?,
            a.str("channelId")?,
            a.strings("operations"),
        )
        .map_err(|e| CmdError::new("export_channel_records", e)),
        "enable_admin" => {
            bot.state
                .enable_device_admin(a.str("words")?, root_password())
                .await?;
            Ok(json!({}))
        }
        "count_device_messages" | "delete_device_messages" => {
            let device = a.str("deviceId")?;
            let generation = u32::try_from(a.u64_or("deviceGeneration", 1))
                .map_err(|_| CmdError::bad_args("deviceGeneration"))?;
            let window = a.u64_or("windowMs", 3_600_000);
            let count = if cmd == "count_device_messages" {
                bot.state
                    .count_device_messages(device, generation, window)
                    .await?
            } else {
                bot.state
                    .delete_device_messages(device, generation, window)
                    .await?
            };
            Ok(json!({ "count": count }))
        }
        "restore_finish" => {
            swarm_hooks::restore_finish(&bot.state, a.str("accountId")?, a.str("hash")?)
                .await
                .map_err(|e| CmdError::new("restore_finish", e))?;
            Ok(json!({}))
        }
        "push_test_register" | "push_test_wake" => {
            // Reject before parsing token arguments or invoking any app registration path.
            if std::env::var("HUB_SWARM_MAILBOX_MODE").as_deref() != Ok("local") {
                return Err(CmdError::new(
                    "synthetic_push_local_only",
                    "local run required",
                ));
            }
            let cap: crate::push::Capability = serde_json::from_str(
                &std::env::var("HUB_SWARM_PUSH_LOCAL")
                    .map_err(|_| CmdError::bad_args("local push capability missing"))?,
            )
            .map_err(|_| CmdError::bad_args("invalid local push capability"))?;
            let catalog = std::fs::read(
                std::env::var("HUB_MAILBOX_CATALOG")
                    .map_err(|_| CmdError::bad_args("catalog missing"))?,
            )
            .map_err(|e| CmdError::new("catalog", e.to_string()))?;
            if !crate::push::permitted("local", &cap, &catalog) {
                return Err(CmdError::new(
                    "synthetic_push_local_only",
                    "local push capability changed",
                ));
            }
            if cmd == "push_test_wake" {
                swarm_hooks::push_test_wake(&bot.state).await
            } else {
                swarm_hooks::push_test_register(
                    &bot.state,
                    a.opt_str("token").map(String::into_bytes),
                )
                .await
            }
            .map_err(|e| CmdError::new("push_probe", e))?;
            Ok(json!({"settled":true}))
        }
        "call_state" => Ok(to_json(&bot.state.dm_call_state().await?)?),
        "call_log" => Ok(to_json(&bot.state.dm_call_log(a.str("peer")?)?)?),
        "call_start" | "call_accept" | "call_decline" | "call_hang_up" => {
            let state = to_json(&bot.state.dm_call_state().await?)?;
            let owner = serde_json::from_value(call_owner(&state)?)
                .map_err(|e| CmdError::bad_args(e.to_string()))?;
            match cmd {
                "call_start" => Ok(to_json(
                    &bot.state
                        .dm_call_start(a.str("peer")?, owner, a.bool_or("video", false))
                        .await?,
                )?),
                "call_accept" => Ok(to_json(
                    &bot.state
                        .dm_call_accept(a.str("callId")?, owner, a.bool_or("video", false))
                        .await?,
                )?),
                "call_decline" => Ok(to_json(
                    &bot.state.dm_call_decline(a.str("callId")?, owner).await?,
                )?),
                _ => Ok(to_json(
                    &bot.state.dm_call_hang_up(a.str("callId")?, owner).await?,
                )?),
            }
        }
        "bot_add_preview" => Ok(to_json(&bot.state.bot_add_preview(a.str("code")?).await?)?),
        "bot_add_request" => Ok(to_json(
            &bot.state
                .bot_add_request(
                    a.str("code")?,
                    a.str("spaceId")?,
                    a.str("mode")?,
                    a.str("expectedBot")?,
                )
                .await?,
        )?),
        "group_create" => Ok(to_json(
            &bot.state
                .scoped_create_group(a.str("name")?, a.strings("members"))
                .await?,
        )?),
        "groups" => Ok(to_json(&bot.state.scoped_list_groups().await?)?),
        // A rename or description edit, as the group settings dialog saves it; an empty name unnames.
        "group_update" => Ok(to_json(
            &bot.state
                .scoped_update_group_info(
                    a.str("groupId")?,
                    a.opt_str("name"),
                    a.opt_str("description"),
                )
                .await?,
        )?),
        "group_action" => Ok(to_json(
            &bot.state
                .scoped_group_action(a.str("groupId")?, a.str("action")?, a.opt_str("accountId"))
                .await?,
        )?),
        "group_info" => Ok(to_json(
            &bot.state.scoped_group_info(a.str("groupId")?).await?,
        )?),
        "group_members" => Ok(to_json(
            &bot.state
                .scoped_group_members(a.str("groupId")?, None, 500)
                .await?,
        )?),
        // A join link for a group, as the group settings dialog makes it.
        "group_link" => Ok(to_json(
            &bot.state
                .scoped_create_group_link(
                    a.str("groupId")?,
                    a.0.get("expiresInMs").and_then(Value::as_u64),
                    a.0.get("maxUses")
                        .and_then(Value::as_u64)
                        .and_then(|uses| u16::try_from(uses).ok()),
                    a.bool_or("requiresApproval", false),
                )
                .await?,
        )?),
        "group_call" => Ok(to_json(
            &bot.state.scoped_group_call(a.str("groupId")?).await?,
        )?),
        "group_call_join" => {
            let group = a.str("groupId")?;
            let joined = to_json(&bot.state.scoped_join_group_call(group.clone()).await?)?;
            swarm_hooks::prefetch_space_sounds(&bot.state, &group);
            Ok(joined)
        }
        "group_call_decline" => {
            bot.state
                .scoped_decline_group_call(a.str("groupId")?)
                .await?;
            Ok(json!({}))
        }
        "voice_join" => voice_join(bot, &a).await,
        "voice_leave" => Ok(to_json(&bot.state.scoped_voice_leave().await?)?),
        "voice_flags" => Ok(to_json(
            &bot.state
                .scoped_voice_set_flags(a.bool_or("muted", false), a.bool_or("deafened", false))
                .await?,
        )?),
        "voice_state" => Ok(to_json(&bot.state.scoped_voice_state().await?)?),
        // The busy Space (`orch::busy`): live voice counters, the synthetic
        // screen share and a counting viewer, and who the channel shows live.
        "voice_totals" => Ok(bot.voice.totals()),
        "video_start" => swarm_hooks::video_start(
            &bot.state,
            &a.opt_str("label").unwrap_or_else(|| "BOT".to_owned()),
            u8::try_from(a.u64_or("fps", 10)).unwrap_or(10),
            a.0.get("uploadBps").and_then(Value::as_u64),
        )
        .await
        .map_err(|error| CmdError::new("video_start", error)),
        "video_stop" => swarm_hooks::video_stop(&bot.state)
            .await
            .map_err(|error| CmdError::new("video_stop", error)),
        "video_watch" => swarm_hooks::video_watch(
            &bot.state,
            a.opt_str("sharer").as_deref(),
            a.opt_str("sharerDevice").as_deref(),
            a.0["spaceId"].as_str().zip(a.0["channelId"].as_str()),
        )
        .await
        .map_err(|error| {
            let code = match error.as_str() {
                "video_no_stream" => "video_no_stream",
                "video_link_pending" => "video_link_pending",
                _ => "video_watch",
            };
            CmdError::new(code, error)
        }),
        "video_unwatch" => swarm_hooks::video_unwatch(&bot.state)
            .await
            .map_err(|error| CmdError::new("video_unwatch", error)),
        "video_stats" => Ok(swarm_hooks::video_stats()),
        "video_tree" => Ok(swarm_hooks::video_tree(&bot.state)),
        "video_streams" => Ok(swarm_hooks::video_streams(&bot.state)),
        "video_streamers" => Ok(to_json(
            &bot.state
                .screen_share_streamers(a.str("spaceId")?, a.str("channelId")?)?,
        )?),
        "delete_space_op" => to_json(
            &bot.state
                .scoped_delete_message(
                    a.str("spaceId")?,
                    a.str("channelId")?,
                    a.str("operationId")?,
                )
                .await?,
        ),
        "voice_participants" => Ok(to_json(
            &bot.state
                .scoped_voice_participants(a.str("spaceId")?, a.str("channelId")?)
                .await?,
        )?),
        "voice_speaker" => {
            bot.voice.set_speaker(a.bool_or("on", true));
            Ok(json!({ "speaker": bot.voice.is_speaker() }))
        }
        "voice_noise_suppression" => Ok(to_json(
            &bot.state
                .scoped_voice_set_noise_suppression(a.bool_or("enabled", true))
                .await?,
        )?),
        "clock_offset" => {
            swarm_hooks::coverage::set_clock_offset(
                a.0.get("offsetMs").and_then(Value::as_i64).unwrap_or(0),
            );
            Ok(json!({"offsetMs": a.0.get("offsetMs").and_then(Value::as_i64).unwrap_or(0)}))
        }
        // Rank 72: the server estimate behind the clock-wrong notice. A
        // numeric offset sets it; null clears it; omitting it only reads.
        "clock_notice" => {
            if let Some(offset) = args.get("offsetMs") {
                let offset = if offset.is_null() {
                    None
                } else {
                    Some(
                        offset
                            .as_i64()
                            .ok_or_else(|| CmdError::bad_args("offsetMs must be an integer"))?,
                    )
                };
                swarm_hooks::set_message_clock_offset(&bot.state, offset);
            }
            Ok(json!({"noticeMs": bot.state.message_clock_notice()}))
        }
        // ADR 0066 coverage (rank 57): the stale device's backdated records.
        "sign_at" => {
            let at_ms = a.0.get("atMs").and_then(Value::as_u64);
            swarm_hooks::coverage::sign_at(at_ms);
            Ok(json!({ "atMs": at_ms }))
        }
        "create_private_channel" => create_private_channel(bot, &a).await,
        "grant_channel_access" => Ok(to_json(
            &bot.state
                .scoped_grant_channel_access(
                    a.str("spaceId")?,
                    a.str("channelId")?,
                    ScopedChannelGranteeInput::Member {
                        account_id: a.str("accountId")?,
                        membership_operation_id: a.str("membershipOperationId")?,
                    },
                    "read_write".to_owned(),
                    None,
                )
                .await?,
        )?),
        "moderation_log" => Ok(to_json(
            &bot.state
                .scoped_moderation_log(a.str("spaceId")?, None)
                .await?,
        )?),
        "attachment_throttle" => {
            let step = a.u64_or("stepBytes", 0);
            let delay = a.u64_or("delayMs", 0);
            swarm_hooks::coverage::set_attachment_throttle(step, delay);
            Ok(json!({"stepBytes":step,"delayMs":delay}))
        }
        "friend_safety_words" => {
            swarm_hooks::coverage::friend_safety_words(&bot.state, &a.str("peer")?)
                .map_err(|code| CmdError::new(&code, "friend_safety_words"))
        }
        "safety_verify" => swarm_hooks::coverage::set_friend_safety_verified(
            &bot.state,
            &a.str("peer")?,
            a.bool_or("verified", true),
        )
        .map_err(|code| CmdError::new(&code, "set_friend_safety_verified")),
        "join_link_info" => join_link_info(&a.str("linkText")?),
        "join_link_mirror" => join_link_mirror(bot, &a).await,
        "join_link_state" => swarm_hooks::coverage::join_link_state(
            &bot.state,
            &a.str("spaceId")?,
            &a.str("linkOperationId")?,
        )
        .map_err(|code| CmdError::new(&code, "join_link_state")),
        "mailbox_sources" => mailbox_sources(),
        "backup_trust_standing" => {
            swarm_hooks::coverage::backup_trust_standing(&bot.state, &a.str("peer")?)
                .map_err(|code| CmdError::new(&code, "backup_trust_standing"))
        }
        "backup_trust_statement" => {
            swarm_hooks::coverage::backup_trust_statement(&bot.state, &a.str("peer")?)
                .map_err(|code| CmdError::new(&code, "backup_trust_statement"))
        }
        "backup_trust_replay" => swarm_hooks::coverage::backup_trust_replay(
            &bot.state,
            &a.str("statement")?,
            a.u64_or("receivedAtMs", now_ms()),
        )
        .map_err(|code| CmdError::new(&code, "backup_trust_replay")),
        "webxdc_probe_bundle" => Ok(json!({
            "bundle": swarm_hooks::coverage::webxdc_probe_bundle(&a.str("kind")?)
                .map_err(|code| CmdError::new(&code, "webxdc_probe_bundle"))?,
        })),
        "webxdc_set_room_app_bundle" => swarm_hooks::coverage::webxdc_set_room_app_bundle(
            &bot.state,
            &a.str("spaceId")?,
            &a.str("channelId")?,
            &a.str("kind")?,
            a.bool_or("reset", false),
        )
        .await
        .map_err(|code| CmdError::new(&code, "webxdc_set_room_app_bundle")),
        "webxdc_send_dm_app" => {
            let bundle = serde_json::from_value::<Vec<u8>>(args["bundle"].clone())
                .map_err(|error| CmdError::bad_args(error.to_string()))?;
            swarm_hooks::coverage::webxdc_send_dm_app(&bot.state, &a.str("peer")?, bundle)
                .await
                .map_err(|code| CmdError::new(&code, "webxdc_send_dm_app"))
        }
        "webxdc_open_probe" => swarm_hooks::coverage::webxdc_open_probe(&bot.state, &args)
            .await
            .map_err(|code| CmdError::new(&code, "webxdc_open_probe")),
        "webxdc_find_dm_instance" => swarm_hooks::coverage::webxdc_find_dm_instance(
            &bot.state,
            &a.str("peer")?,
            &a.str("bundleHash")?,
        )
        .map_err(|code| CmdError::new(&code, "webxdc_find_dm_instance")),
        "webxdc_instance_info" => {
            swarm_hooks::coverage::webxdc_instance_info(&bot.state, &a.str("instance")?)
                .map_err(|code| CmdError::new(&code, "webxdc_instance_info"))
        }
        "webxdc_fetch_dm_bundle" => {
            swarm_hooks::coverage::webxdc_fetch_dm_bundle(&bot.state, &a.str("instance")?)
                .await
                .map_err(|code| CmdError::new(&code, "webxdc_fetch_dm_bundle"))
        }
        "webxdc_fetch_channel_bundle" => swarm_hooks::coverage::webxdc_fetch_channel_bundle(
            &bot.state,
            &a.str("spaceId")?,
            &a.str("channelId")?,
            &a.str("operationId")?,
        )
        .await
        .map_err(|code| CmdError::new(&code, "webxdc_fetch_channel_bundle")),
        "webxdc_fetch_room_bundle" => swarm_hooks::coverage::webxdc_fetch_room_bundle(
            &bot.state,
            &a.str("spaceId")?,
            &a.str("channelId")?,
        )
        .await
        .map_err(|code| CmdError::new(&code, "webxdc_fetch_room_bundle")),
        "webxdc_tamper_room_bundle" => swarm_hooks::coverage::webxdc_tamper_room_bundle(
            &bot.state,
            &a.str("spaceId")?,
            &a.str("channelId")?,
        )
        .await
        .map_err(|code| CmdError::new(&code, "webxdc_tamper_room_bundle")),
        "attachment_progress" => Ok(to_json(&bot.state.attachment_download_progress().await)?),
        "fetch_status" => {
            let key = fetch_key(&a.str("nonce")?, &a.str("fileName")?);
            let status = FETCH_STATUS
                .lock()
                .ok()
                .and_then(|statuses| statuses.get(&key).cloned())
                .unwrap_or_else(|| json!({"state":"unknown"}));
            Ok(status)
        }
        "space_fetch_start" => space_fetch_start(bot, &a).await,
        "space_fetch_cancel" => Ok(to_json(
            &bot.state
                .scoped_cancel_attachment_fetch(
                    a.str("spaceId")?,
                    a.str("channelId")?,
                    a.str("originOperationId")?,
                )
                .await?,
        )?),
        "dm_fetch_start" => dm_fetch_start(bot, &a).await,
        "dm_fetch_cancel" => Ok(json!({
            "cancelled": bot
                .state
                .dm_cancel_attachment_fetch(
                    a.str("peer")?,
                    a.str("deliveryId")?,
                    a.str("contentId")?,
                    a.str("fetchCancelId")?,
                )
                .await?,
        })),
        "dm_wait_cancel" => Ok(json!({
            "cancelled": bot.state.dm_cancel_attachment_wait(
                &a.str("peer")?,
                &a.str("deliveryId")?,
                &a.str("contentId")?,
            )?,
        })),
        "remove_download" => swarm_hooks::coverage::remove_download(
            &bot.state,
            args["target"].clone(),
            args["expected"].clone(),
        )
        .await
        .map_err(|code| CmdError::new(&code, "remove_download")),
        "dump" => dump(bot, &a).await,
        "file_safety_probe" => file_safety_probe(bot, &args).await,
        "fetch_verify" => fetch_verify(bot, &a).await,
        "seen" => Ok(json!({ "seen": bot.watcher.seen() })),
        "rescan" => {
            bot.watcher.mark_all();
            let found = watcher::scan_round(bot).await;
            Ok(json!({ "found": found }))
        }
        "quit" => {
            let bot = Arc::clone(bot);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(100)).await;
                bot.quit.notify_one();
            });
            Ok(json!({}))
        }
        other => dispatch_module(bot, other, &args).await,
    }
}

/// The commands another bot module owns, asked in turn; `unknown_command` when none has it.
async fn dispatch_module(bot: &Arc<Bot>, cmd: &str, args: &Value) -> CmdResult {
    if let Some(result) = super::spam::dispatch(bot, cmd, args).await {
        return result;
    }
    if let Some(result) = super::faults::dispatch(bot, cmd, args).await {
        return result;
    }
    if let Some(result) = super::intensive::dispatch(bot, cmd, args).await {
        return result;
    }
    if let Some(result) = super::moderation::dispatch(bot, cmd, args).await {
        return result;
    }
    if let Some(result) = super::bloat::dispatch(bot, cmd, args).await {
        return result;
    }
    if let Some(result) = super::mirror::dispatch(bot, cmd, args).await {
        return result;
    }
    if let Some(result) = super::seeder::dispatch(bot, cmd, args).await {
        return result;
    }
    if let Some(result) = super::expressions::dispatch(bot, cmd, args).await {
        return result;
    }
    if let Some(result) = super::hosted::dispatch(bot, cmd, args).await {
        return result;
    }
    if let Some(result) = super::local_ai::dispatch(bot, cmd, args).await {
        return result;
    }
    if let Some(result) = super::covers::dispatch(bot, cmd, args).await {
        return result;
    }
    if let Some(result) = super::features::dispatch(bot, cmd, args).await {
        return result;
    }
    if let Some(result) = super::soundboard::dispatch(bot, cmd, args).await {
        return result;
    }
    if let Some(result) = super::speed::dispatch(bot, cmd, args).await {
        return result;
    }
    if let Some(result) = super::threads::dispatch(bot, cmd, args).await {
        return result;
    }
    Err(CmdError::new("unknown_command", cmd))
}

fn ping(bot: &Bot) -> CmdResult {
    Ok(json!({
        "pid": std::process::id(),
        "name": bot.name,
        "revision": bot.state.revision(),
        "apiVersion": crate::protocol::API_VERSION,
    }))
}

/// The account and network as the app's snapshot states them.
pub async fn info(bot: &Bot) -> CmdResult {
    let snapshot = to_json(&bot.state.snapshot()?)?;
    let account = &snapshot["account"];
    Ok(json!({
        "pid": std::process::id(),
        // The cross-version runner's handshake (protocol::api_verdict).
        "apiVersion": crate::protocol::API_VERSION,
        "buildCommit": option_env!("HUB_SWARM_BUILD_COMMIT"),
        "accountState": account["state"],
        "accountReady": account["state"] == "ready",
        "accountId": account["accountId"],
        "deviceId": account["deviceId"],
        "deviceGeneration": account["deviceGeneration"],
        "isAdmin": account["isAdmin"],
        "backupPending": account["backupPending"],
        "devices": account["devices"]["items"],
        "pairing": account["pairing"],
        // A restore in progress shows as `recovery_required` with its phase and reason here.
        "restore": account["restoreStatus"],
        "network": snapshot["backend"]["network"]["state"],
        "mailbox": snapshot["backend"]["mailbox"]["state"],
        "contentStorageDegraded": snapshot["backend"]["contentStorageDegraded"],
        "revision": snapshot["revision"],
    }))
}

/// Onboarding as the UI walks it: create, confirm the backup words, start
/// the network (as `create_account` and `spawn_network_start` do), then set
/// the profile name.
async fn create_account(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let display_name = a.str("displayName")?;
    // Audio lab: no OS keystore on a headless host, so the account vault takes the password too.
    let password = std::env::var("HUB_SWARM_DATA_KEY_PASSWORD").ok();
    let created = to_json(&bot.state.create_account_with_password(password).await?)?;
    let words: Vec<String> = created["backupWords"]
        .as_str()
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    if std::env::var("HUB_SWARM_RESTORE_FIXTURE").as_deref() == Ok("1") {
        std::fs::write(bot.work_dir.join("recovery-words"), words.join(" "))
            .map_err(|e| CmdError::new("restore_fixture", e.to_string()))?;
    }
    let verification = created["verificationPositions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_u64)
        .map(|position| {
            usize::try_from(position)
                .ok()
                .and_then(|position| words.get(position).cloned())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>();
    bot.state.confirm_account_backup(verification).await?;
    swarm_hooks::network_start(&bot.state).await;
    let profile = update_profile_with_retry(bot, &display_name).await;
    let mut info = info(bot).await?;
    info["profileError"] = profile.err().map_or(Value::Null, |error| json!(error.code));
    Ok(info)
}

async fn update_profile_with_retry(bot: &Bot, display_name: &str) -> Result<(), CmdError> {
    let mut last = None;
    for attempt in 0..5 {
        match bot
            .state
            .update_profile(
                display_name.to_owned(),
                String::new(),
                String::new(),
                None,
                None,
            )
            .await
        {
            Ok(_) => return Ok(()),
            Err(error) => last = Some(CmdError::from(error)),
        }
        tokio::time::sleep(Duration::from_millis(500 * (attempt + 1))).await;
    }
    Err(last.unwrap_or_else(|| CmdError::new("profile_update_failed", "no attempt")))
}

async fn set_profile(bot: &Bot, a: &Args<'_>) -> CmdResult {
    update_profile_with_retry(bot, &a.str("displayName")?).await?;
    Ok(json!({}))
}

/// Multi-host preflight: seals a throwaway device record with this machine's OS keystore, the
/// way a joining device's pairing and a restore store their keys, and deletes it again. A
/// password-sealed bot creates accounts without the keystore, but a device that joins by
/// pairing or comes back through a restore always uses it: a macOS login keychain that is
/// locked in the ssh session refuses with "User interaction is not allowed", and the pairing
/// then ends as "words rejected" on the approver's side.
async fn keystore_probe() -> CmdResult {
    let mut entropy = hub_crypto::OsEntropy;
    let mut account = [0_u8; 32];
    hub_crypto::EntropySource::fill(&mut entropy, &mut account)
        .map_err(|error| CmdError::new("keystore_probe", format!("{error:?}")))?;
    let device = hub_crypto::DeviceKeyBundle::generate(1, &mut entropy)
        .map_err(|error| CmdError::new("keystore_probe", format!("{error:?}")))?;
    let endpoint = hub_crypto::IrohEndpointSecret::generate(&mut entropy)
        .map_err(|error| CmdError::new("keystore_probe", format!("{error:?}")))?;
    let prepared = hub_crypto::VaultRecord::prepare_device_platform_user_async(
        hub_core::ids::AccountId::from_bytes(account),
        &device,
        &endpoint,
        &mut entropy,
    )
    .await
    .map_err(|error| CmdError::new("keystore_unavailable", format!("{error:?}")))?;
    let published = prepared
        .publish()
        .await
        .map_err(|error| CmdError::new("keystore_unavailable", format!("{error:?}")))?;
    published
        .discard()
        .await
        .map_err(|error| CmdError::new("keystore_unavailable", format!("{error:?}")))?;
    Ok(json!({ "keystore": "ok" }))
}

async fn start_pairing(bot: &Arc<Bot>) -> CmdResult {
    let snapshot = to_json(&swarm_hooks::start_device_pairing(&bot.state).await?)?;
    let pairing = &snapshot["account"]["pairing"];
    let code = pairing
        .get("pairing_code")
        .or_else(|| pairing.get("pairingCode"))
        .and_then(Value::as_str)
        .ok_or_else(|| CmdError::new("pairing_code_missing", pairing.to_string()))?;
    Ok(json!({
        "pairingCode": code,
        // UX-2: the short code standing for it, when a registry took one.
        "shortCode": pairing.get("short_code").cloned().unwrap_or(Value::Null),
        "sessionId": pairing.get("session_id").or_else(|| pairing.get("sessionId")),
    }))
}

/// Waits until the account is ready (a joiner's pairing finished).
async fn wait_ready(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let deadline = now_ms() + a.u64_or("timeoutMs", 120_000);
    loop {
        let info = info(bot).await?;
        if info["accountReady"] == true {
            return Ok(info);
        }
        // A completed owner leaves Recovery/DiscardRequired/Failed. Waiting for
        // Ready cannot make that owner run again; return its actual outcome so
        // the caller can choose Resume or an explicit Cancel instead of waiting
        // out a fixed timeout. Starting recovery is projected as Recovery too,
        // so the native owner must confirm it has stopped before this is used.
        if swarm_hooks::pairing_attempt_stopped(&bot.state) {
            return Err(CmdError::new(
                "pairing_stopped",
                format!("state {} pairing {}", info["accountState"], info["pairing"]),
            ));
        }
        if now_ms() > deadline {
            return Err(CmdError::new(
                "account_not_ready",
                format!("state {} pairing {}", info["accountState"], info["pairing"]),
            ));
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// The app password a person types where the app asks for it (pairing approval, device
/// removal, restores, ownership): a password-sealed bot's (`HUB_SWARM_DATA_KEY_PASSWORD`);
/// a keystore account needs none.
pub(super) fn root_password() -> Option<String> {
    std::env::var("HUB_SWARM_DATA_KEY_PASSWORD").ok()
}

async fn approve_pairing(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let approved = to_json(
        &bot.state
            .approve_pairing(a.str("code")?, root_password())
            .await?,
    )?;
    Ok(json!({
        "pairedDeviceId": approved["pairedDeviceId"],
        "pairedDeviceGeneration": approved["pairedDeviceGeneration"],
    }))
}

async fn answer_pairing_words(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let snapshot = to_json(&bot.state.answer_pairing_words(
        a.str("sessionId")?,
        a.bool_or("matches", false),
        // HUNT-pairing-1: a picker sends the four words it picked for the host to judge.
        Some(a.strings("pickedWords")).filter(|words| !words.is_empty()),
    )?)?;
    Ok(json!({ "revision": snapshot["revision"] }))
}

async fn friend_code(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let kind = a.str("kind")?;
    let code = match kind.as_str() {
        "short" => to_json(&bot.state.friend_short_code().await?)?["code"].clone(),
        "permanent" => to_json(&bot.state.permanent_friend_code().await?)?["code"].clone(),
        "invite" => {
            let snapshot = to_json(&bot.state.prepare_friend_invite().await?)?;
            snapshot["account"]["friendInvite"].clone()
        }
        other => return Err(CmdError::bad_args(format!("unknown code kind {other}"))),
    };
    if !code.is_string() {
        return Err(CmdError::new("friend_code_missing", kind));
    }
    Ok(json!({ "kind": kind, "code": code }))
}

fn friend_summary(response: &Value) -> Value {
    json!({
        "requestId": response["requestId"],
        "deliveryId": response["deliveryId"],
        "deliveryPath": response["deliveryPath"],
        "receiptVerified": response["receiptVerified"],
        "outboxPending": response["outboxPending"],
        "networkRefreshFailed": response["networkRefreshFailed"],
    })
}

/// A friend request as the UI makes it: a short or permanent code is
/// resolved and previewed first, then the request names the account the
/// preview showed; a long invite is requested directly.
async fn request_friend(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let kind = a.str("kind")?;
    let code = a.str("code")?;
    let display_name = a.str("displayName")?;
    let expected = a.opt_str("expectedAccountId");
    let response = match kind.as_str() {
        "short" | "permanent" => {
            let resolved = to_json(&bot.state.resolve_short_code(code.clone()).await?)?;
            if resolved["kind"] != "friend" {
                return Err(CmdError::new("code_wrong_kind", resolved.to_string()));
            }
            let account = resolved["accountId"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            if let Some(expected) = &expected
                && *expected != account
            {
                return Err(CmdError::new(
                    "code_resolved_to_other_account",
                    format!("expected {expected}, resolved {account}"),
                ));
            }
            bot.state
                .request_friend_by_code(code, display_name, account)
                .await?
        }
        "invite" => bot.state.request_friend(code, display_name).await?,
        other => return Err(CmdError::bad_args(format!("unknown code kind {other}"))),
    };
    Ok(friend_summary(&to_json(&response)?))
}

fn contact_list(bot: &Bot) -> Result<Vec<Value>, CmdError> {
    let snapshot = to_json(&bot.state.snapshot()?)?;
    Ok(snapshot["account"]["contacts"]
        .as_array()
        .cloned()
        .unwrap_or_default())
}

fn contacts(bot: &Bot) -> CmdResult {
    Ok(json!({ "contacts": contact_list(bot)? }))
}

fn pending_request(bot: &Bot, peer: &str, flag: &str) -> Result<String, CmdError> {
    let contacts = contact_list(bot)?;
    let contact = contacts
        .iter()
        .find(|contact| str_field(contact, "accountId") == Some(peer));
    match contact {
        Some(contact)
            if contact["state"] == "pending"
                && contact[flag] == true
                && contact["requestId"].is_string() =>
        {
            Ok(contact["requestId"].as_str().unwrap_or_default().to_owned())
        }
        Some(contact) => Err(CmdError::new(
            "request_not_found",
            format!(
                "contact state {} {flag} {}",
                contact["state"], contact[flag]
            ),
        )),
        None => Err(CmdError::new("request_not_found", "no such contact")),
    }
}

async fn accept_friend(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let peer = a.str("peer")?;
    let request_id = pending_request(bot, &peer, "canAccept")?;
    if a.0
        .get("requestId")
        .is_some_and(|expected| expected != request_id.as_str())
    {
        return Err(CmdError::new(
            "request_not_found",
            "the pending request changed",
        ));
    }
    let response = bot.state.accept_contact(request_id).await?;
    Ok(friend_summary(&to_json(&response)?))
}

async fn decline_friend(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let peer = a.str("peer")?;
    let request_id = pending_request(bot, &peer, "canIgnore")?;
    bot.state.ignore_contact(peer, request_id).await?;
    Ok(json!({}))
}

fn delivery_summary(response: &Value) -> Value {
    json!({
        "deliveryId": response["deliveryId"],
        "packetId": response["packetId"],
        "deliveryPath": response["deliveryPath"],
        "receiptVerified": response["receiptVerified"],
        "outboxPending": response["outboxPending"],
        "deliveryStateDegraded": response["deliveryStateDegraded"],
    })
}

async fn send_dm(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let response = bot
        .state
        .send_direct_message_for_request(a.str("peer")?, a.str("text")?, None, None)
        .await?;
    Ok(delivery_summary(&to_json(&response)?))
}

/// A text DM's canonical plaintext with one extra extension field: field 2
/// (even, ignorable) is what the cross-version suite sends; field 3 (odd) is
/// critical and an older reader refuses the body as unknown.
fn dm_with_unknown_field(text: &str, field: u16) -> Result<Vec<u8>, CmdError> {
    if field == 0 || field > 0x7f {
        return Err(CmdError::bad_args("field must be 1..=127"));
    }
    let id_salt = hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy)
        .map_err(|_| CmdError::bad_args("no entropy for the DM id"))?;
    let mut bytes = hub_core::direct_message::DirectMessage::encode_text(text, None, id_salt)
        .map_err(|error| CmdError::bad_args(format!("DM text: {error:?}")))?;
    // One region entry: the field's varint, the value's length, the value.
    let value = [0x42_u8];
    let entries = [u8::try_from(field).unwrap_or(1), 1, value[0]];
    bytes.push(u8::try_from(entries.len()).unwrap_or(3));
    bytes.extend_from_slice(&entries);
    Ok(bytes)
}

/// Cross-version suite only (new builds): send a DM body with an unknown ext
/// field through the real send path, so an older build must tolerate it.
async fn cross_version_inject_unknown(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let field = u16::try_from(a.u64_or("field", 2))
        .map_err(|_| CmdError::bad_args("field must fit a u16"))?;
    let payload = dm_with_unknown_field(&a.str("text")?, field)?;
    let response = bot
        .state
        .send_packet(
            a.str("peer")?,
            hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned(),
            payload,
        )
        .await?;
    let mut summary = delivery_summary(&to_json(&response)?);
    summary["field"] = json!(field);
    Ok(summary)
}

/// The files of a send: `[{ name, size, seed }]`, written into a fresh
/// folder and hashed.
pub(super) async fn write_files(
    bot: &Bot,
    args: &Value,
) -> Result<(PathBuf, Vec<PathBuf>, Vec<Value>), CmdError> {
    let specs = args
        .get("files")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if specs.is_empty() {
        return Err(CmdError::bad_args("no files"));
    }
    let folder = bot.work_dir.join("out").join(format!(
        "{}-{}",
        now_ms(),
        crate::prng::fnv1a(args.to_string().as_bytes())
    ));
    let (written, spent) = tokio::task::spawn_blocking(super::busy::timing({
        let folder = folder.clone();
        move || -> Result<(Vec<PathBuf>, Vec<Value>), CmdError> {
            std::fs::create_dir_all(&folder)
                .map_err(|error| CmdError::new("work_dir", error.to_string()))?;
            let mut paths = Vec::new();
            let mut summaries = Vec::new();
            for spec in specs {
                let name = spec["name"].as_str().unwrap_or("file.bin").to_owned();
                let size = spec["size"].as_u64().unwrap_or(1024);
                let seed = spec["seed"].as_u64().unwrap_or(0);
                let kind = spec["kind"].as_str().unwrap_or("bin");
                let path = folder.join(&name);
                // `kind` (the bloat scenario's): typed text, JSON or JPEG;
                // else random bytes. The hash and size are what the send
                // carries; `sourceSha256` the file's own, when they differ.
                let written = files::kinds::write_kind(&path, kind, seed, size)
                    .map_err(|error| CmdError::new("work_dir", error.to_string()))?;
                paths.push(path);
                let mut summary =
                    json!({ "name": name, "size": written.size, "sha256": written.sha256 });
                if let Some(source) = written.source_sha256 {
                    summary["sourceSha256"] = json!(source);
                }
                summaries.push(summary);
            }
            Ok((paths, summaries))
        }
    }))
    .await
    .map_err(|error| CmdError::new("work_dir", error.to_string()))?;
    bot.busy.add(super::busy::GENERATE_FILES, spent);
    let written = written?;
    Ok((folder, written.0, written.1))
}

pub(super) fn selection_ref(selection: &Value) -> Value {
    json!({
        "selectionToken": selection["selectionToken"],
        "generation": selection["generation"],
    })
}

async fn send_dm_files(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let peer = a.str("peer")?;
    let text = a.str("text")?;
    let (folder, paths, summaries) = write_files(bot, a.0).await?;
    let result = async {
        let selection = to_json(
            &bot.state
                .register_dm_attachment_selection(peer.clone(), paths)?,
        )?;
        let token = selection["selectionToken"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let selection: DmAttachmentSelectionRef = serde_json::from_value(selection_ref(&selection))
            .map_err(|error| CmdError::new("selection", error.to_string()))?;
        let response = bot
            .state
            .dm_send_attachments(peer.clone(), Some(text), None, selection)
            .await;
        if response.is_err() {
            // A failed send keeps its selection for the user's retry; the
            // harness retries with a new one, so it lets the old one go.
            let _ = bot.state.discard_dm_attachment_selection(peer, token);
        }
        to_json(&response?)
    }
    .await;
    let _ = std::fs::remove_dir_all(&folder);
    let mut summary = delivery_summary(&result?);
    summary["files"] = Value::Array(summaries);
    Ok(summary)
}

async fn own_dm(bot: &Bot, peer: &str, nonce: &str) -> Result<Value, CmdError> {
    let message = view::find_dm(bot, peer, nonce).await?;
    if message["direction"] != "outgoing" {
        return Err(CmdError::new("not_own_message", nonce));
    }
    Ok(message)
}

async fn edit_dm(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let peer = a.str("peer")?;
    let message = own_dm(bot, &peer, &a.str("nonce")?).await?;
    let delivery = str_field(&message, "deliveryId")
        .unwrap_or_default()
        .to_owned();
    let response = bot
        .state
        .edit_direct_message(peer, delivery, a.str("text")?)
        .await?;
    Ok(delivery_summary(&to_json(&response)?))
}

async fn delete_dm(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let peer = a.str("peer")?;
    let message = own_dm(bot, &peer, &a.str("nonce")?).await?;
    let delivery = str_field(&message, "deliveryId")
        .unwrap_or_default()
        .to_owned();
    let response = bot.state.delete_direct_message(peer, delivery).await?;
    Ok(delivery_summary(&to_json(&response)?))
}

async fn react_dm(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let peer = a.str("peer")?;
    let message = view::find_dm(bot, &peer, &a.str("nonce")?).await?;
    let delivery = str_field(&message, "deliveryId")
        .unwrap_or_default()
        .to_owned();
    let response = bot
        .state
        .react_to_direct_message(peer, delivery, a.str("emoji")?, a.bool_or("present", true))
        .await?;
    Ok(delivery_summary(&to_json(&response)?))
}

async fn create_space(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let created = to_json(
        &bot.state
            .scoped_create_space_with_default_channels(
                a.str("name")?,
                a.opt_str("joinPolicy")
                    .unwrap_or_else(|| "approval".to_owned()),
            )
            .await?,
    )?;
    let space = created["spaceId"].as_str().unwrap_or_default().to_owned();
    if let Some(policy) = a.opt_str("historyPolicy") {
        bot.state
            .scoped_set_history_policy(space.clone(), policy)
            .await?;
    }
    for name in a.strings("extraChannels") {
        bot.state
            .scoped_create_channel(space.clone(), name, ScopedChannelAccessChoice::Open, None)
            .await?;
    }
    for name in a.strings("extraVoiceChannels") {
        bot.state
            .scoped_create_voice_channel(space.clone(), name, ScopedChannelAccessChoice::Open, None)
            .await?;
    }
    let channels = view::text_channels(bot, &space).await?;
    let listed = to_json(&bot.state.scoped_space_channels(space.clone()).await?)?;
    let voice: Vec<Value> = listed["channels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|channel| channel["channelType"] == "voice")
        .map(|channel| json!({ "channelId": channel["channelId"], "name": channel["name"] }))
        .collect();
    Ok(json!({
        "spaceId": space,
        "defaultChannelsError": created["defaultChannelsError"],
        "channels": channels
            .into_iter()
            .map(|(id, name)| json!({ "channelId": id, "name": name }))
            .collect::<Vec<_>>(),
        "voiceChannels": voice,
    }))
}

/// A joiner's history choice is stored before the join, as the join dialog
/// stores it (P-RANGED-HISTORY).
async fn choose_history(bot: &Bot, a: &Args<'_>) -> Result<(), CmdError> {
    if let (Some(space), Some(history)) = (a.opt_str("spaceId"), a.opt_str("joinHistory")) {
        bot.state.scoped_choose_join_history(space, history).await?;
    }
    Ok(())
}

async fn redeem_invite(bot: &Bot, a: &Args<'_>) -> CmdResult {
    choose_history(bot, a).await?;
    to_json(
        &bot.state
            .scoped_redeem_invite_link(a.str("linkText")?)
            .await?,
    )
}

async fn react_space_op(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let (space, channel, operation) = (
        a.str("spaceId")?,
        a.str("channelId")?,
        a.str("operationId")?,
    );
    let around = to_json(
        &bot.state
            .scoped_channel_messages_around(space.clone(), channel.clone(), operation.clone(), 1)
            .await?,
    )?;
    let message_id = around["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|message| message["createOperationId"].as_str() == Some(operation.as_str()))
        .and_then(|message| message["messageId"].as_str().map(str::to_owned))
        .ok_or_else(|| CmdError::new("scoped_not_found", "no such message here yet"))?;
    to_json(
        &bot.state
            .scoped_set_reaction(
                space,
                channel,
                message_id,
                a.str("emoji")?,
                a.bool_or("present", true),
            )
            .await?,
    )
}

async fn join_link(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let max_uses =
        a.0.get("maxUses")
            .and_then(Value::as_u64)
            .and_then(|uses| u16::try_from(uses).ok());
    let expires = a.0.get("expiresInMs").and_then(Value::as_u64);
    to_json(
        &bot.state
            .scoped_create_join_link(
                a.str("spaceId")?,
                expires,
                max_uses,
                a.bool_or("requiresApproval", false),
            )
            .await?,
    )
}

fn join_link_info(link_text: &str) -> CmdResult {
    let version = link_text
        .strip_prefix(hub_app::SCOPED_JOIN_LINK_PREFIX)
        .and_then(|body| data_encoding::BASE64URL_NOPAD.decode(body.as_bytes()).ok())
        .and_then(|binary| binary.first().copied())
        .ok_or_else(|| CmdError::bad_args("join link shape"))?;
    match hub_app::ScopedJoinLink::parse(link_text) {
        Ok(link) => Ok(json!({
            "ok": true,
            "version": version,
            "roomId": crate::hex(link.room_id().as_bytes()),
            "linkOperationId": crate::hex(link.link_operation_id().as_bytes()),
        })),
        Err(error) => Ok(json!({
            "ok": false,
            "version": version,
            "error": format!("{error:?}"),
        })),
    }
}

/// Creates a join link whose signed record names a mirror role, through the
/// test-only switch (the product has no way to ask for one yet).
async fn join_link_mirror(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let role = data_encoding::HEXLOWER
        .decode(a.str("mirrorRole")?.as_bytes())
        .map_err(|_| CmdError::bad_args("mirrorRole"))?;
    let role: [u8; 32] = role
        .try_into()
        .map_err(|_| CmdError::bad_args("mirrorRole length"))?;
    if role == [0; 32] {
        return Err(CmdError::bad_args("mirrorRole must be nonzero"));
    }
    hub_app::swarm_hooks::set_join_link_mirror_role(Some(
        hub_core::ids::RoomOperationId::from_bytes(role),
    ));
    let created = bot
        .state
        .scoped_create_join_link(
            a.str("spaceId")?,
            a.0.get("expiresInMs").and_then(Value::as_u64),
            a.0.get("maxUses")
                .and_then(Value::as_u64)
                .and_then(|uses| u16::try_from(uses).ok()),
            a.bool_or("requiresApproval", false),
        )
        .await;
    hub_app::swarm_hooks::set_join_link_mirror_role(None);
    to_json(&created?)
}

fn read_mailbox_sources(path: &std::path::Path) -> Result<Value, String> {
    let sources = hub_app::mailbox::configuration::catalog::read_published(path)
        .map_err(|error| format!("{error:?}"))?
        .ok_or_else(|| "missing catalog".to_owned())?;
    serde_json::to_value(&sources).map_err(|error| error.to_string())
}

fn mailbox_sources() -> CmdResult {
    let path =
        std::env::var_os("HUB_MAILBOX_CATALOG").ok_or_else(|| CmdError::bad_args("no catalog"))?;
    let sources = read_mailbox_sources(std::path::Path::new(&path))
        .map_err(|error| CmdError::new("catalog", error))?;
    Ok(json!({"sources": sources}))
}

async fn space_fetch_start(bot: &Arc<Bot>, a: &Args<'_>) -> CmdResult {
    let space = a.str("spaceId")?;
    let channel = a.str("channelId")?;
    let nonce = a.str("nonce")?;
    let file_name = a.str("fileName")?;
    let message = view::find_space_message(bot, &space, &channel, &nonce).await?;
    let operation = str_field(&message, "createOperationId")
        .ok_or_else(|| CmdError::new("attachment_descriptor_missing", "createOperationId"))?
        .to_owned();
    let attachment = message["content"]["attachments"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|attachment| str_field(attachment, "fileName") == Some(file_name.as_str()))
        .cloned()
        .ok_or_else(|| CmdError::new("attachment_not_listed", file_name.clone()))?;
    let origin = str_field(&attachment, "originOperationId")
        .ok_or_else(|| CmdError::new("attachment_descriptor_missing", "originOperationId"))?
        .to_owned();
    let metadata = expected_metadata(&attachment)?;
    let key = fetch_key(&nonce, &file_name);
    note_fetch(&key, json!({"state":"running"}));
    let state = Arc::clone(&bot.state);
    let task_key = key.clone();
    tokio::spawn(async move {
        let result = state
            .scoped_fetch_attachment(
                space,
                channel,
                operation,
                origin,
                ReceivedAttachmentFetchPurpose::Manual,
                metadata,
            )
            .await;
        let status = match result {
            Ok(_) => json!({"state":"ok"}),
            Err(error) => json!({"state":"error","code":CmdError::from(error).code}),
        };
        note_fetch(&task_key, status);
    });
    Ok(json!({"started":true,"key":key}))
}

async fn dm_fetch_start(bot: &Arc<Bot>, a: &Args<'_>) -> CmdResult {
    let peer = a.str("peer")?;
    let nonce = a.str("nonce")?;
    let file_name = a.str("fileName")?;
    let message = view::find_dm(bot, &peer, &nonce).await?;
    let delivery = str_field(&message, "deliveryId")
        .ok_or_else(|| CmdError::new("attachment_descriptor_missing", "deliveryId"))?
        .to_owned();
    let attachment = message["attachments"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|attachment| str_field(attachment, "fileName") == Some(file_name.as_str()))
        .cloned()
        .ok_or_else(|| CmdError::new("attachment_not_listed", file_name.clone()))?;
    let content = str_field(&attachment, "contentId")
        .ok_or_else(|| CmdError::new("attachment_descriptor_missing", "contentId"))?
        .to_owned();
    let metadata = expected_metadata(&attachment)?;
    let key = fetch_key(&nonce, &file_name);
    note_fetch(&key, json!({"state":"running"}));
    let state = Arc::clone(&bot.state);
    let task_key = key.clone();
    tokio::spawn(async move {
        let result = state
            .dm_fetch_attachment(
                peer,
                delivery,
                content,
                ReceivedAttachmentFetchPurpose::Manual,
                metadata,
            )
            .await;
        let status = match result {
            Ok(_) => json!({"state":"ok"}),
            Err(error) => json!({"state":"error","code":CmdError::from(error).code}),
        };
        note_fetch(&task_key, status);
    });
    Ok(json!({"started":true,"key":key}))
}

async fn redeem_join_link(bot: &Bot, a: &Args<'_>) -> CmdResult {
    choose_history(bot, a).await?;
    to_json(
        &bot.state
            .scoped_redeem_join_link(
                a.str("linkText")?,
                a.opt_str("displayName"),
                a.opt_str("note"),
            )
            .await?,
    )
}

/// A private text channel whose access list is the creator plus each member
/// `{accountId, membershipOperationId}` of `members`, as the channel dialog
/// creates one (rank 57).
async fn create_private_channel(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let grantees =
        a.0.get("members")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|member| {
                let text = |key: &str| {
                    member[key]
                        .as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| CmdError::bad_args(format!("member missing `{key}`")))
                };
                Ok(ScopedChannelGranteeInput::Member {
                    account_id: text("accountId")?,
                    membership_operation_id: text("membershipOperationId")?,
                })
            })
            .collect::<Result<Vec<_>, CmdError>>()?;
    to_json(
        &bot.state
            .scoped_create_channel(
                a.str("spaceId")?,
                a.str("name")?,
                ScopedChannelAccessChoice::Private { grantees },
                None,
            )
            .await?,
    )
}

async fn send_space(bot: &Bot, a: &Args<'_>) -> CmdResult {
    // The composer's references (`[{start, end, kind, id}]`, UTF-16 spans): a mention picked in
    // the app is one, and only a reference names a member to readers and bots.
    let references = match a.0.get("references") {
        Some(value) => Some(
            serde_json::from_value::<Vec<ScopedTextReferenceInput>>(value.clone())
                .map_err(|error| CmdError::bad_args(format!("references: {error}")))?,
        ),
        None => None,
    };
    // A reply names its target's item nonce; a target this device does not show (yet) sends a
    // plain message, as a person would.
    let mut reply_to = None;
    if let Some(target) = a.opt_str("replyTo")
        && let Ok(message) =
            view::find_space_message(bot, &a.str("spaceId")?, &a.str("channelId")?, &target).await
    {
        reply_to = str_field(&message, "createOperationId").map(str::to_owned);
    }
    let replied = reply_to.is_some();
    let mut sent = to_json(
        &bot.state
            .scoped_send_text_for_request(
                a.str("spaceId")?,
                a.str("channelId")?,
                a.str("text")?,
                reply_to,
                None,
                a.strings("mentions"),
                references,
                a.opt_str("requestId"),
            )
            .await?,
    )?;
    signed_space_time(bot, &a.str("spaceId")?, &mut sent);
    sent["replied"] = json!(replied);
    Ok(sent)
}

pub(super) fn signed_space_time(bot: &Bot, space: &str, sent: &mut Value) {
    let Some(id) = sent["operationId"].as_str().map(str::to_owned) else {
        return;
    };
    match swarm_hooks::space_message_time(&bot.state, space.to_owned(), id) {
        Ok(created) => sent["createdAtMs"] = json!(created),
        Err(error) => sent["historyEvidenceError"] = json!(error),
    }
}

async fn send_space_files(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let space = a.str("spaceId")?;
    let channel = a.str("channelId")?;
    let text = a.str("text")?;
    let (folder, paths, summaries) = write_files(bot, a.0).await?;
    let result = async {
        let selection = to_json(&bot.state.register_space_attachment_selection(
            space.clone(),
            channel.clone(),
            paths,
        )?)?;
        let token = selection["selectionToken"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let selection: ScopedAttachmentSelectionRef =
            serde_json::from_value(selection_ref(&selection))
                .map_err(|error| CmdError::new("selection", error.to_string()))?;
        let response = bot
            .state
            .scoped_send_attachments(
                space.clone(),
                channel.clone(),
                Some(text),
                None,
                None,
                Vec::new(),
                None,
                selection,
            )
            .await;
        if response.is_err() {
            // A failed send keeps its selection for the user's retry; the
            // harness retries with a new one, so it lets the old one go.
            let _ = bot
                .state
                .discard_space_attachment_selection(space.clone(), channel, token);
        }
        to_json(&response?)
    }
    .await;
    let _ = std::fs::remove_dir_all(&folder);
    let mut sent = result?;
    signed_space_time(bot, &space, &mut sent);
    sent["files"] = Value::Array(summaries);
    Ok(sent)
}

async fn edit_space(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let space = a.str("spaceId")?;
    let channel = a.str("channelId")?;
    let message = view::find_space_message(bot, &space, &channel, &a.str("nonce")?).await?;
    let operation = str_field(&message, "createOperationId")
        .unwrap_or_default()
        .to_owned();
    to_json(
        &bot.state
            .scoped_edit_message(space, channel, operation, a.str("text")?, None)
            .await?,
    )
}

async fn delete_space(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let space = a.str("spaceId")?;
    let channel = a.str("channelId")?;
    let message = view::find_space_message(bot, &space, &channel, &a.str("nonce")?).await?;
    let operation = str_field(&message, "createOperationId")
        .unwrap_or_default()
        .to_owned();
    to_json(
        &bot.state
            .scoped_delete_message(space, channel, operation)
            .await?,
    )
}

async fn react_space(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let space = a.str("spaceId")?;
    let channel = a.str("channelId")?;
    let message = view::find_space_message(bot, &space, &channel, &a.str("nonce")?).await?;
    let message_id = str_field(&message, "messageId")
        .unwrap_or_default()
        .to_owned();
    to_json(
        &bot.state
            .scoped_set_reaction(
                space,
                channel,
                message_id,
                a.str("emoji")?,
                a.bool_or("present", true),
            )
            .await?,
    )
}

async fn poll_create(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let space = a.str("spaceId")?;
    let channel = a.str("channelId")?;
    let question = a.str("question")?;
    let options = a.strings("options");
    let ends_at = a.0.get("endsAtMs").and_then(Value::as_u64);
    to_json(
        &bot.state
            .scoped_create_poll(
                space,
                channel,
                question,
                options,
                a.bool_or("multiple", false),
                a.bool_or("showVoters", true),
                ends_at,
            )
            .await?,
    )
}

async fn poll_vote(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let space = a.str("spaceId")?;
    let channel = a.str("channelId")?;
    let message = view::find_space_message(bot, &space, &channel, &a.str("nonce")?).await?;
    let message_id = str_field(&message, "messageId")
        .unwrap_or_default()
        .to_owned();
    let choices = a.u64_or("choices", 0);
    to_json(
        &bot.state
            .scoped_set_poll_vote(
                space,
                channel,
                message_id,
                u16::try_from(choices).map_err(|_| CmdError::bad_args("choices out of range"))?,
            )
            .await?,
    )
}

async fn poll_end(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let space = a.str("spaceId")?;
    let channel = a.str("channelId")?;
    let message = view::find_space_message(bot, &space, &channel, &a.str("nonce")?).await?;
    let message_id = str_field(&message, "messageId")
        .unwrap_or_default()
        .to_owned();
    to_json(
        &bot.state
            .scoped_end_poll(space, channel, message_id)
            .await?,
    )
}

async fn poll_read(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let space = a.str("spaceId")?;
    let channel = a.str("channelId")?;
    let message = view::find_space_message(bot, &space, &channel, &a.str("nonce")?).await?;
    let message_id = str_field(&message, "messageId").unwrap_or_default();
    let page = bot
        .state
        .scoped_channel_messages(space.clone(), channel.clone(), None, 50)
        .await?;
    let page = serde_json::to_value(page)
        .map_err(|error| CmdError::new("poll_read", error.to_string()))?;
    let found = page["messages"]
        .as_array()
        .and_then(|messages| {
            messages
                .iter()
                .find(|candidate| candidate["messageId"] == message_id)
        })
        .ok_or_else(|| CmdError::new("poll_read", "poll message not in the page"))?;
    Ok(json!({
        "messageId": message_id,
        "poll": found.get("poll").cloned().unwrap_or(Value::Null),
    }))
}

/// Sends a DM poll whose question carries the item marker, so `dm_find` finds its card.
async fn dm_poll_create(bot: &Bot, a: &Args<'_>) -> CmdResult {
    to_json(
        &bot.state
            .send_direct_poll(
                a.str("peer")?,
                a.str("question")?,
                a.strings("options"),
                a.bool_or("multiple", false),
                a.bool_or("showVoters", true),
                a.0.get("endsAtMs").and_then(Value::as_u64),
                None,
            )
            .await?,
    )
}

/// The delivery id of the DM poll carrying `nonce` in the conversation with `peer`.
async fn dm_poll_delivery(bot: &Bot, a: &Args<'_>) -> Result<(String, String), CmdError> {
    let peer = a.str("peer")?;
    let message = view::find_dm(bot, &peer, &a.str("nonce")?).await?;
    let delivery = str_field(&message, "deliveryId")
        .ok_or_else(|| CmdError::new("dm_poll", "the poll message has no delivery id"))?
        .to_owned();
    Ok((peer, delivery))
}

/// Sets this account's whole choice set on a DM poll (zero withdraws it).
async fn dm_poll_vote(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let (peer, delivery) = dm_poll_delivery(bot, a).await?;
    let choices =
        u16::try_from(a.u64_or("choices", 0)).map_err(|_| CmdError::bad_args("choices"))?;
    let response = bot
        .state
        .set_direct_poll_vote(peer, delivery, choices)
        .await?;
    Ok(delivery_summary(&to_json(&response)?))
}

/// Ends the author's DM poll early.
async fn dm_poll_end(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let (peer, delivery) = dm_poll_delivery(bot, a).await?;
    let response = bot.state.end_direct_poll(peer, delivery).await?;
    Ok(delivery_summary(&to_json(&response)?))
}

async fn pin_space(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let space = a.str("spaceId")?;
    let channel = a.str("channelId")?;
    let message = view::find_space_message(bot, &space, &channel, &a.str("nonce")?).await?;
    let message_id = str_field(&message, "messageId")
        .unwrap_or_default()
        .to_owned();
    to_json(
        &bot.state
            .scoped_pin_message(space, channel, message_id)
            .await?,
    )
}

async fn define_role(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let mut permissions = a.strings("permissions");
    permissions.sort();
    permissions.dedup();
    to_json(
        &bot.state
            .scoped_define_role(
                a.str("spaceId")?,
                a.str("name")?,
                permissions,
                None,
                None,
                false,
            )
            .await?,
    )
}

async fn members(bot: &Bot, space: &str) -> CmdResult {
    let mut members = Vec::new();
    let mut after = None;
    for _ in 0..100 {
        let page = to_json(
            &bot.state
                .scoped_space_members_page(space.to_owned(), after.clone(), 500)
                .await?,
        )?;
        members.extend(page["members"].as_array().cloned().unwrap_or_default());
        after = page["next"].as_str().map(str::to_owned);
        if after.is_none() {
            break;
        }
    }
    Ok(json!({ "members": members }))
}

/// Joins a voice channel as the UI's join does, and refuses a join that
/// left the device in the channel without media (`mediaError`).
async fn voice_join(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let space = a.str("spaceId")?;
    let joined = to_json(
        &bot.state
            .scoped_voice_join(space.clone(), a.str("channelId")?)
            .await?,
    )?;
    // As the join command does: the pack's clips load for the call (real-network rank 49: a
    // fetched clip was never decoded, so the first play was dropped as missing).
    swarm_hooks::prefetch_space_sounds(&bot.state, &space);
    if let Some(error) = joined["mediaError"].as_str() {
        return Err(CmdError::new("voice_media_error", error));
    }
    Ok(joined)
}

/// Everything this device shows that the verification reads: the account
/// snapshot, every conversation with `peers` and the contacts, and every
/// Space with its channels' whole history, members, roles, history and join
/// policy and word filter. A part that fails carries its error code instead.
async fn dump(bot: &Bot, a: &Args<'_>) -> CmdResult {
    let started = now_ms();
    let snapshot = to_json(&bot.state.snapshot()?)?;
    let own = snapshot["account"]["accountId"].as_str().map(str::to_owned);
    let mut peers: BTreeSet<String> = a.strings("peers").into_iter().collect();
    for contact in snapshot["account"]["contacts"]
        .as_array()
        .into_iter()
        .flatten()
    {
        if let Some(peer) = str_field(contact, "accountId") {
            peers.insert(peer.to_owned());
        }
    }
    if let Some(own) = &own {
        peers.remove(own);
    }
    let mut dms = Vec::new();
    for peer in peers {
        match view::conversation_pages(bot, &peer, 1_000, |_| false).await {
            Ok((messages, complete)) => {
                if !messages.is_empty() {
                    dms.push(json!({ "peer": peer, "messages": messages, "complete": complete }));
                }
            }
            Err(error) => dms.push(json!({ "peer": peer, "error": error.code })),
        }
    }
    let spaces = match bot.state.scoped_list_spaces().await {
        Ok(spaces) => to_json(&spaces)?,
        Err(error) => json!({ "error": crate::bot::CmdError::from(error).code }),
    };
    let mut details = Vec::new();
    for space in spaces["spaces"].as_array().into_iter().flatten() {
        let Some(space_id) = str_field(space, "spaceId") else {
            continue;
        };
        details.push(space_detail(bot, space_id).await);
    }
    Ok(json!({
        "at": now_ms(),
        "ms": now_ms().saturating_sub(started),
        "snapshot": snapshot,
        "dms": dms,
        "spaces": spaces,
        "spaceDetails": details,
    }))
}

async fn space_detail(bot: &Bot, space: &str) -> Value {
    let mut detail = json!({ "spaceId": space });
    match swarm_hooks::history_evidence(&bot.state, space.to_owned()) {
        Ok(evidence) => detail["history"] = evidence,
        Err(error) => detail["historyError"] = json!(error),
    }
    match bot.state.scoped_space_channels(space.to_owned()).await {
        Ok(channels) => {
            let channels = to_json(&channels).unwrap_or_default();
            let mut read = Vec::new();
            for channel in channels["channels"].as_array().into_iter().flatten() {
                if channel["channelType"] != "text" {
                    continue;
                }
                let Some(channel_id) = str_field(channel, "channelId") else {
                    continue;
                };
                match view::channel_pages(bot, space, channel_id, 1_000, |_| false).await {
                    Ok((messages, complete)) => read.push(json!({
                        "channelId": channel_id,
                        "name": channel["name"],
                        "messages": messages,
                        "complete": complete,
                    })),
                    Err(error) => {
                        read.push(json!({ "channelId": channel_id, "error": error.code }))
                    }
                }
            }
            detail["channels"] = Value::Array(read);
        }
        Err(error) => detail["channelsError"] = json!(CmdError::from(error).code),
    }
    match members(bot, space).await {
        Ok(members) => detail["members"] = members["members"].clone(),
        Err(error) => detail["membersError"] = json!(error.code),
    }
    match bot.state.scoped_space_roles(space.to_owned()).await {
        Ok(roles) => detail["roles"] = to_json(&roles).unwrap_or_default()["roles"].clone(),
        Err(error) => detail["rolesError"] = json!(CmdError::from(error).code),
    }
    match bot.state.scoped_history_policy(space.to_owned()).await {
        Ok(policy) => {
            detail["historyPolicy"] = to_json(&policy).unwrap_or_default()["policy"].clone()
        }
        Err(error) => detail["historyPolicyError"] = json!(CmdError::from(error).code),
    }
    match bot.state.scoped_join_policy(space.to_owned()).await {
        Ok(policy) => detail["joinPolicy"] = to_json(&policy).unwrap_or_default()["policy"].clone(),
        Err(error) => detail["joinPolicyError"] = json!(CmdError::from(error).code),
    }
    match bot.state.scoped_word_filter(space.to_owned()).await {
        Ok(filter) => detail["wordFilter"] = to_json(&filter).unwrap_or_default(),
        Err(error) => detail["wordFilterError"] = json!(CmdError::from(error).code),
    }
    if detail["wordFilter"]["canModerate"] == true {
        match bot.state.scoped_held_messages(space.to_owned()).await {
            Ok(held) => detail["heldMessages"] = to_json(&held).unwrap_or_default(),
            Err(error) => detail["heldMessagesError"] = json!(CmdError::from(error).code),
        }
    }
    if detail["wordFilter"]["canModerate"] == true {
        match bot.state.scoped_held_messages(space.to_owned()).await {
            Ok(held) => detail["heldMessages"] = to_json(&held).unwrap_or_default(),
            Err(error) => detail["heldMessagesError"] = json!(CmdError::from(error).code),
        }
    }
    detail
}

/// Fetches each named file as the viewer's download does, saves it as the
/// export does, and hashes what was saved: `items` are
/// `{ key, kind: "dm", peer, nonce, fileName }` or
/// `{ key, kind: "space", spaceId, channelId, nonce, fileName }`.
async fn fetch_verify(bot: &Arc<Bot>, a: &Args<'_>) -> CmdResult {
    let items =
        a.0.get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
    let mut tasks = tokio::task::JoinSet::new();
    let slots = Arc::new(tokio::sync::Semaphore::new(3));
    for (index, item) in items.into_iter().enumerate() {
        let bot = Arc::clone(bot);
        let slots = Arc::clone(&slots);
        tasks.spawn(async move {
            let _slot = slots.acquire_owned().await;
            (index, verify_one(&bot, &item).await)
        });
    }
    let mut results = Vec::new();
    while let Some(joined) = tasks.join_next().await {
        if let Ok(result) = joined {
            results.push(result);
        }
    }
    results.sort_by_key(|(index, _)| *index);
    Ok(json!({ "results": results.into_iter().map(|(_, result)| result).collect::<Vec<_>>() }))
}

fn expected_metadata(attachment: &Value) -> Result<ReceivedAttachmentExpectedMetadata, CmdError> {
    serde_json::from_value(json!({
        "fileName": attachment["fileName"],
        "mediaType": attachment["mediaType"],
        "plaintextBytes": attachment["plaintextBytes"],
    }))
    .map_err(|error| CmdError::new("attachment_metadata", error.to_string()))
}

/// Waits until the Space file `file_name` of the message carrying `nonce` is on this device,
/// fetched by the app's own retry; an error once it no longer waits without arriving. The
/// file check's own deadline bounds the wait.
async fn await_space_file(
    bot: &Bot,
    space: &str,
    channel: &str,
    nonce: &str,
    file_name: &str,
) -> Result<(), CmdError> {
    loop {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let message = view::find_space_message(bot, space, channel, nonce).await?;
        let state = message["content"]["attachments"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|attachment| str_field(attachment, "fileName") == Some(file_name))
            .and_then(|attachment| str_field(attachment, "state"))
            .unwrap_or_default()
            .to_owned();
        match state.as_str() {
            "available" => return Ok(()),
            "waiting" => {}
            other => {
                return Err(CmdError::new(
                    "scoped_attachment_wait_ended",
                    format!("{file_name} reads {other}"),
                ));
            }
        }
    }
}

/// Waits, at most `messageWaitMs` of a Space item that names it, until this device shows the
/// message carrying the item's nonce (its watcher read it); whether it did. An item without it
/// does not wait.
async fn await_message(bot: &Bot, item: &Value) -> bool {
    let (Some("space"), Some(nonce), Some(wait)) = (
        item["kind"].as_str(),
        item["nonce"].as_str(),
        item["messageWaitMs"].as_u64(),
    ) else {
        return true;
    };
    let deadline = tokio::time::Instant::now() + Duration::from_millis(wait);
    while bot.watcher.location(nonce).is_none() {
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    true
}

fn is_transient(code: &str) -> bool {
    code.contains("unreachable")
        || code.contains("network_unavailable")
        || code.contains("transfer")
        || code.contains("no_connected_peer")
        || code.contains("peers_refused")
        || code.contains("content_unavailable")
        || code == "state_unavailable"
        || code == "attachment_fetch_cancelled"
}

async fn verify_one(bot: &Bot, item: &Value) -> Value {
    let started = now_ms();
    let key = item["key"].clone();
    let folder = bot.work_dir.join("verify").join(format!(
        "{}-{}",
        now_ms(),
        crate::prng::fnv1a(item.to_string().as_bytes())
    ));
    // A fetch the app never answers must not hold the rest: each item has
    // its own deadline (`timeoutMs`, else 180 s), and its stages are logged.
    let deadline = Duration::from_millis(item["timeoutMs"].as_u64().unwrap_or(180_000));
    tracing::info!(target: "swarm", key = %key, "file verify: start");
    let stage = std::sync::Mutex::new("lookup");
    let set_stage = |name: &'static str| {
        if let Ok(mut stage) = stage.lock() {
            *stage = name;
        }
    };
    // A quit while the item is in flight (a planned churn restart) ends it as
    // the bot leaving: once the network shuts down, every read the item
    // still makes (a waiting file's next view poll) fails as stale.
    let mut stopping = bot.stopping.subscribe();
    // The message wait comes before the deadline; a message it never saw and
    // the first lookup cannot find either is `message_not_arrived`.
    let waited = AtomicU64::new(0);
    let fetch = async {
        set_stage("message wait");
        let shown = await_message(bot, item).await;
        waited.store(now_ms().saturating_sub(started), Ordering::Relaxed);
        set_stage("lookup");
        let outcome =
            tokio::time::timeout(deadline, verify_inner(bot, item, &folder, &stage)).await;
        let in_lookup = stage.lock().is_ok_and(|stage| *stage == "lookup");
        match outcome {
            Ok(Err(error)) if !shown && in_lookup && error.code == "nonce_not_found" => {
                Err(CmdError::new(
                    "message_not_arrived",
                    format!("not shown within {} ms", item["messageWaitMs"]),
                ))
            }
            Ok(result) => result,
            Err(_) => Err(CmdError::new(
                "fetch_hung",
                format!(
                    "no outcome within {} s, stuck in {}",
                    deadline.as_secs(),
                    stage.lock().map_or("?", |stage| *stage)
                ),
            )),
        }
    };
    let result = tokio::select! {
        biased;
        _ = stopping.wait_for(|stopping| *stopping) => Err(CmdError::new(
            "bot_exited",
            format!("the bot quit in {}", stage.lock().map_or("?", |stage| *stage)),
        )),
        outcome = fetch => outcome,
    };
    tracing::info!(
        target: "swarm",
        key = %key,
        ok = result.is_ok(),
        error = result.as_ref().err().map(|error| error.code.as_str()).unwrap_or(""),
        ms = now_ms().saturating_sub(started),
        "file verify: done"
    );
    let _ = std::fs::remove_dir_all(&folder);
    let waited_ms = waited.load(Ordering::Relaxed);
    match result {
        Ok((sha256, size, attempts)) => json!({
            "key": key,
            "ok": true,
            "sha256": sha256,
            "size": size,
            "attempts": attempts,
            "ms": now_ms().saturating_sub(started),
            "waitedMs": waited_ms,
        }),
        Err(error) => json!({
            "key": key,
            "ok": false,
            "error": error.code,
            "detail": error.detail,
            "ms": now_ms().saturating_sub(started),
            "waitedMs": waited_ms,
        }),
    }
}

async fn verify_inner(
    bot: &Bot,
    item: &Value,
    folder: &std::path::Path,
    stage: &std::sync::Mutex<&'static str>,
) -> Result<(String, u64, u32), CmdError> {
    let set_stage = |name: &'static str| {
        if let Ok(mut stage) = stage.lock() {
            *stage = name;
        }
    };
    let a = Args(item);
    let nonce = a.str("nonce")?;
    let file_name = a.str("fileName")?;
    std::fs::create_dir_all(folder)
        .map_err(|error| CmdError::new("work_dir", error.to_string()))?;
    let mut attempts = 0;
    let destination = match a.str("kind")?.as_str() {
        "dm" => {
            let peer = a.str("peer")?;
            let message = view::find_dm(bot, &peer, &nonce).await?;
            let delivery = str_field(&message, "deliveryId")
                .unwrap_or_default()
                .to_owned();
            let attachment = message["attachments"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|attachment| str_field(attachment, "fileName") == Some(file_name.as_str()))
                .cloned()
                .ok_or_else(|| CmdError::new("attachment_not_listed", file_name.clone()))?;
            let content = str_field(&attachment, "contentId")
                .unwrap_or_default()
                .to_owned();
            let metadata = expected_metadata(&attachment)?;
            tracing::info!(target: "swarm", nonce = %nonce, file = %file_name, "file verify: DM fetch");
            set_stage("dm_fetch_attachment");
            loop {
                attempts += 1;
                match bot
                    .state
                    .dm_fetch_attachment(
                        peer.clone(),
                        delivery.clone(),
                        content.clone(),
                        ReceivedAttachmentFetchPurpose::Manual,
                        metadata.clone(),
                    )
                    .await
                {
                    // The app fetches it again on its own; this check asks once more itself.
                    Ok(response) if response.waits_for_holder() => {
                        if attempts >= 4 {
                            return Err(CmdError::new(
                                "waits_for_holder",
                                "the DM file has no holder yet",
                            ));
                        }
                    }
                    Ok(_) => break,
                    Err(error) => {
                        let error = CmdError::from(error);
                        if attempts >= 4 || !is_transient(&error.code) {
                            return Err(error);
                        }
                    }
                }
                tokio::time::sleep(Duration::from_secs(5 * u64::from(attempts))).await;
            }
            set_stage("dm export");
            tracing::info!(target: "swarm", nonce = %nonce, file = %file_name, "file verify: DM export");
            let exported = to_json(
                &swarm_hooks::export_dm_attachment(&bot.state, peer, delivery, content, folder)
                    .await?,
            )?;
            exported["destination"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        }
        "space" => {
            let space = a.str("spaceId")?;
            let channel = a.str("channelId")?;
            let message = view::find_space_message(bot, &space, &channel, &nonce).await?;
            let operation = str_field(&message, "createOperationId")
                .unwrap_or_default()
                .to_owned();
            let attachment = message["content"]["attachments"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|attachment| str_field(attachment, "fileName") == Some(file_name.as_str()))
                .cloned()
                .ok_or_else(|| CmdError::new("attachment_not_listed", file_name.clone()))?;
            let origin = str_field(&attachment, "originOperationId")
                .unwrap_or_default()
                .to_owned();
            let metadata = expected_metadata(&attachment)?;
            tracing::info!(target: "swarm", nonce = %nonce, file = %file_name, "file verify: Space fetch");
            set_stage("scoped_fetch_attachment");
            loop {
                attempts += 1;
                match bot
                    .state
                    .scoped_fetch_attachment(
                        space.clone(),
                        channel.clone(),
                        operation.clone(),
                        origin.clone(),
                        ReceivedAttachmentFetchPurpose::Manual,
                        metadata.clone(),
                    )
                    .await
                {
                    Ok(response) if response.waits_for_holder() => {
                        // The app fetches it again on its own once a holder is back.
                        set_stage("space file waits for a holder");
                        tracing::info!(target: "swarm", nonce = %nonce, file = %file_name,
                            "file verify: Space file waits for a holder");
                        await_space_file(bot, &space, &channel, &nonce, &file_name).await?;
                        break;
                    }
                    Ok(_) => break,
                    Err(error) => {
                        let error = CmdError::from(error);
                        if attempts >= 4 || !is_transient(&error.code) {
                            return Err(error);
                        }
                    }
                }
                tokio::time::sleep(Duration::from_secs(5 * u64::from(attempts))).await;
            }
            set_stage("space export");
            tracing::info!(target: "swarm", nonce = %nonce, file = %file_name, "file verify: Space export");
            let exported = to_json(
                &swarm_hooks::export_scoped_attachment(
                    &bot.state, space, channel, operation, origin, folder,
                )
                .await?,
            )?;
            exported["destination"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        }
        other => return Err(CmdError::bad_args(format!("unknown kind {other}"))),
    };
    set_stage("hash");
    let path = PathBuf::from(destination);
    if a.bool_or("sanitizedPhoto", false) {
        let bytes = std::fs::read(&path).map_err(|e| CmdError::new("photo_read", e.to_string()))?;
        if !files::kinds::sanitized_photo(&bytes) {
            return Err(CmdError::new(
                "photo_privacy",
                "received image is undecodable or retains private metadata",
            ));
        }
    }
    let (hashed, spent) =
        tokio::task::spawn_blocking(super::busy::timing(move || files::sha256_file(&path)))
            .await
            .map_err(|error| CmdError::new("hash", error.to_string()))?;
    bot.busy.add(super::busy::HASH_FILES, spent);
    let (sha256, size) = hashed.map_err(|error| CmdError::new("hash", error.to_string()))?;
    Ok((sha256, size, attempts))
}

async fn mailbox_catalog(bot: &Bot) -> CmdResult {
    use hub_app::mailbox::configuration::catalog;
    let path =
        std::env::var_os("HUB_MAILBOX_CATALOG").ok_or_else(|| CmdError::bad_args("no catalog"))?;
    let sources = catalog::read_published(std::path::Path::new(&path))
        .map_err(|e| CmdError::bad_args(e.to_string()))?
        .ok_or_else(|| CmdError::bad_args("missing catalog"))?;
    let loaded =
        catalog::compile(sources.as_slice()).map_err(|e| CmdError::bad_args(e.to_string()))?;
    let mut stores = Vec::new();
    for source in sources.as_slice().iter() {
        let configured = loaded
            .catalog
            .get(source.store_id)
            .ok_or_else(|| CmdError::bad_args("invalid store"))?;
        let endpoints: Vec<String> = configured
            .endpoints()
            .iter()
            .map(|id| crate::hex(id.as_bytes()))
            .collect();
        let probe = to_json(&bot.state.test_mailbox(source.clone()).await)?;
        stores.push(json!({"endpoints": endpoints, "probe": probe}));
    }
    Ok(json!({"stores": stores}))
}

async fn file_safety_probe(bot: &Bot, args: &Value) -> CmdResult {
    let a = Args(args);
    if a.bool_or("oversized", false) {
        let message = view::find_dm(bot, &a.str("peer")?, &a.str("nonce")?).await?;
        let attachment = message["attachments"]
            .as_array()
            .and_then(|v| v.first())
            .ok_or_else(|| CmdError::bad_args("attachment missing"))?;
        let result = bot
            .state
            .dm_fetch_attachment(
                a.str("peer")?,
                str_field(&message, "deliveryId").unwrap_or_default().into(),
                str_field(attachment, "contentId")
                    .unwrap_or_default()
                    .into(),
                ReceivedAttachmentFetchPurpose::Automatic,
                expected_metadata(attachment)?,
            )
            .await;
        match result {
            Err(error) => {
                if CmdError::from(error).code != "attachment_automatic_download_limit" {
                    return Err(CmdError::new(
                        "automatic_policy",
                        "unexpected fetch refusal",
                    ));
                }
            }
            _ => {
                return Err(CmdError::new(
                    "automatic_policy",
                    "oversized automatic fetch was not refused by size policy",
                ));
            }
        }
    }
    let folder = bot.work_dir.join("safety-export");
    let (hash, size, _) = verify_inner(bot, args, &folder, &std::sync::Mutex::new("begin")).await?;
    Ok(json!({"sha256":hash,"size":size}))
}

/// The owner a DM call command names, as the app's own commands take it
/// (`dmCallActions.ts`): the one the call state shows -- the call's, or the
/// attached call network's -- whose `callSession` is that network's
/// attachment, which every network restart moves. A bot that made it up from
/// the desktop session instead named a lifetime the restarted network no
/// longer has, and every call command was refused `dm_call_state_changed`
/// (swarm s12: bz26's accept of bz17's ringing call). No owner: no network.
fn call_owner(state: &Value) -> Result<Value, CmdError> {
    state
        .get("owner")
        .filter(|owner| !owner.is_null())
        .cloned()
        .ok_or_else(|| {
            CmdError::new(
                "dm_call_network_unavailable",
                "the call state names no owner: the account network is not attached",
            )
        })
}

#[cfg(test)]
mod restore_offer_tests {
    use super::*;
    use hub_core::{
        account_state_export::ExportPreferences,
        bounded::{BoundedString, BoundedVec},
    };
    use hub_crypto::{OsEntropy, VaultPassword};

    fn protected_data_dir(directory: &tempfile::TempDir) -> PathBuf {
        let data_dir = directory.path().join("data");
        hub_store::data_key::unlock_or_create_with_password(
            &data_dir,
            &VaultPassword::new("disposable swarm command fixture"),
        )
        .unwrap();
        data_dir
    }

    #[test]
    fn bot_restore_offer_rejects_missing_and_stale_merge_ids() {
        // Run the full debug dispatcher with the same stack size as a bot worker.
        std::thread::Builder::new()
            .stack_size(8 * 1024 * 1024)
            .spawn(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap()
                    .block_on(check_bot_merge_offer_arguments());
            })
            .unwrap()
            .join()
            .unwrap();
    }

    async fn check_bot_merge_offer_arguments() {
        let directory = tempfile::tempdir().unwrap();
        let data_dir = protected_data_dir(&directory);
        let state = swarm_hooks::open(data_dir.clone(), None).await.unwrap();
        let voice =
            swarm_hooks::SyntheticVoice::install(&state, directory.path().join("voice.jsonl"));
        let bot = Arc::new(Bot {
            name: "restore-offer-test".to_owned(),
            state,
            out: super::super::Output::new(),
            data_dir,
            work_dir: directory.path().to_owned(),
            watcher: Arc::new(watcher::Watcher::new(Duration::from_secs(15))),
            quit: tokio::sync::Notify::new(),
            stopping: tokio::sync::watch::Sender::new(false),
            voice,
            mirror_revocations: super::super::mirror::Revocations::default(),
            seeders: super::super::seeder::Seeders::default(),
            hosted: super::super::hosted::Hosted::default(),
            busy: super::super::busy::Busy::default(),
            startup: std::sync::OnceLock::new(),
        });
        assert_eq!(
            dispatch(&bot, "merge_friend_backup", json!({}))
                .await
                .unwrap_err()
                .code,
            "bad_args"
        );
        assert_eq!(
            dispatch(
                &bot,
                "merge_friend_backup",
                json!({"offerId": "a".repeat(64)}),
            )
            .await
            .unwrap_err()
            .code,
            "account_import_selection_changed"
        );
    }

    #[tokio::test]
    async fn bot_restore_offer_commands_merge_only_the_matching_copy() {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(hub_app::HubApp::open(Some(&protected_data_dir(&directory))).unwrap());
        let password = VaultPassword::new("disposable swarm offer test");
        app.create_account(hub_app::InitialVaultProtector::Password(&password))
            .unwrap();
        let root = app
            .open_local_root_with_password(password, now_ms())
            .await
            .unwrap();
        let preferences = ExportPreferences {
            language: BoundedString::new("en".to_owned()).unwrap(),
            theme: BoundedString::new("dark".to_owned()).unwrap(),
            requests_with_code: None,
            requests_from_spaces: None,
            protect_trusted_friends: None,
            nicknames: BoundedVec::new(Vec::new()).unwrap(),
            spaces: BoundedVec::new(Vec::new()).unwrap(),
            desktop_documents: BoundedVec::new(Vec::new()).unwrap(),
            ext: Default::default(),
        };
        let a = app
            .export_account_state(Some(&root), preferences.clone(), &mut OsEntropy)
            .unwrap();
        let b = app
            .export_account_state(Some(&root), preferences, &mut OsEntropy)
            .unwrap();
        let ask = |bytes: Vec<u8>| {
            let app = &app;
            let root = &root;
            restore_ask(async move {
                app.stage_swarm_merge_offer(root, bytes)
                    .map_err(|e| CmdError::new("fixture", e.to_string()))?;
                Ok(json!({"outcome": "review"}))
            })
        };
        let a_reply = ask(a.bytes().to_vec()).await.unwrap();
        let b_reply = ask(b.bytes().to_vec()).await.unwrap();
        let a_id = Args(&a_reply).str("offerId").unwrap();
        let b_id = Args(&b_reply).str("offerId").unwrap();
        assert_ne!(a_id, b_id);

        let merge = || async {
            let merged = app
                .merge_reviewed_backup()
                .await
                .map_err(|e| CmdError::new("fixture", e.to_string()))?
                .unwrap();
            Ok(data_encoding::HEXLOWER.encode(&merged.ciphertext_hash))
        };
        assert_eq!(
            merge_friend_backup(a_id, merge()).await.unwrap_err().code,
            "account_import_selection_changed"
        );
        assert_eq!(
            merge_friend_backup(b_id, merge()).await.unwrap(),
            json!(
                data_encoding::HEXLOWER.encode(
                    &hub_core::account_backup::decode_account_backup(b.bytes())
                        .unwrap()
                        .envelope
                        .unsigned
                        .ciphertext_hash
                )
            )
        );
    }
}

#[cfg(test)]
mod call_owner_tests {
    use super::call_owner;
    use serde_json::json;

    /// After a network restart the call network is attached as 2 while the
    /// desktop session is still 1: the command must carry the state's 2.
    #[test]
    fn a_call_command_names_the_owner_the_call_state_shows() {
        let owner = json!({
            "accountId": "01".repeat(32),
            "localDeviceId": "02".repeat(32),
            "localDeviceGeneration": 1,
            "callSession": "2",
        });
        let state = json!({
            "owner": owner,
            "call": {"callId": "0a".repeat(16), "phase": "ringing", "direction": "incoming"},
        });
        assert_eq!(call_owner(&state).unwrap(), owner);
        let idle = json!({"owner": null, "call": null});
        assert_eq!(
            call_owner(&idle).unwrap_err().code,
            "dm_call_network_unavailable"
        );
    }
}

#[cfg(test)]
mod unknown_content_tests {
    use super::dm_with_unknown_field;
    use hub_core::{
        codec::{decode_canonical_body, encode_canonical_body},
        direct_message::DirectMessage,
    };

    #[test]
    fn an_ignorable_unknown_dm_field_round_trips_and_a_critical_one_is_unknown() {
        let bytes = dm_with_unknown_field("cross-version [n:2a2a2a2a2a2a]", 2).unwrap();
        let decoded = decode_canonical_body::<DirectMessage>(&bytes).unwrap();
        assert_eq!(
            decoded
                .ext
                .unknown
                .iter()
                .map(|(field, _)| field)
                .collect::<Vec<_>>(),
            [2]
        );
        assert_eq!(encode_canonical_body(&decoded).unwrap(), bytes);
        let critical = dm_with_unknown_field("cross-version critical", 3).unwrap();
        assert!(
            decode_canonical_body::<DirectMessage>(&critical).is_err(),
            "an odd field is critical"
        );
    }

    #[test]
    fn the_field_must_be_a_one_byte_nonzero_varint() {
        assert!(dm_with_unknown_field("x", 0).is_err());
        assert!(dm_with_unknown_field("x", 128).is_err());
    }
}

#[cfg(test)]
mod catalog_reader_tests {
    use super::read_mailbox_sources;

    /// `HUB_MAILBOX_CATALOG` names an operator-published catalog, the bare array the bundled
    /// `operator/mailbox-catalog.json` is (`catalog::read_published`); the versioned envelope
    /// is for catalog files the app writes itself, and is no operator catalog.
    #[test]
    fn the_probe_uses_the_published_catalog_reader() {
        let directory = tempfile::tempdir().unwrap();
        let raw = directory.path().join("raw.json");
        std::fs::write(&raw, "[]").unwrap();
        assert_eq!(read_mailbox_sources(&raw).unwrap(), serde_json::json!([]));
        let enveloped = directory.path().join("enveloped.json");
        std::fs::write(&enveloped, r#"{"version":1,"value":[]}"#).unwrap();
        assert!(read_mailbox_sources(&enveloped).is_err());
        let operator = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../desktop/src-tauri/operator/mailbox-catalog.json");
        assert_eq!(
            read_mailbox_sources(&operator)
                .unwrap()
                .as_array()
                .map(Vec::len),
            Some(2),
            "the bundled operator catalog reads through the same reader"
        );
    }
}
