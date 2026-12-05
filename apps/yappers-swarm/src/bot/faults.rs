//! The commands the fault schedule adds (audit assurance item AS-2):
//! hub's test-only fault switches (`swarm_hooks::faults`), the relay choice
//! a network change applies (a changed choice restarts the network on a new
//! endpoint), this device's endpoint id, resuming or discarding a pairing a
//! restart interrupted, and the backup buddy calls.

use std::sync::Arc;

use hub_desktop_lib::swarm_hooks::{self, RelaySetting, faults};
use serde_json::{Value, json};

use super::{Bot, CmdError, CmdResult, view::to_json};

/// The fault commands; `None` for a command that is not one.
pub async fn dispatch(bot: &Arc<Bot>, cmd: &str, args: &Value) -> Option<CmdResult> {
    let text = |key: &str| -> Result<String, CmdError> {
        args.get(key)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| CmdError::bad_args(format!("missing string `{key}`")))
    };
    Some(match cmd {
        "coverage_deny" => {
            let result = switches(args);
            if result.is_ok()
                && let Err(error) =
                    std::fs::write(bot.data_dir.join("coverage-faults.json"), args.to_string())
            {
                return Some(Err(CmdError::new("coverage_fault_save", error.to_string())));
            }
            result
        }
        "fault_switches" => switches(args),
        "fault_counters" => Ok(json!({ "counters": counters() })),
        "fault_relays" => relays(bot, args).await,
        "fault_endpoint_id" => endpoint_id(bot),
        "fault_network_change" => Ok(swarm_hooks::network_change(&bot.state).await),
        // Privacy-mode binds from now on skip (or use again) the local network, as a device
        // whose peers are on other networks (`hub_net::swarm_hooks::set_private_lan_off`).
        "coverage_private_lan" => {
            let off = args["off"].as_bool().unwrap_or(false);
            hub_net::swarm_hooks::set_private_lan_off(off);
            Ok(json!({ "off": hub_net::swarm_hooks::private_lan_off() }))
        }
        "coverage_inbound_pressure" => {
            let endpoint = endpoint_id(bot).and_then(|v| {
                v["endpointId"]
                    .as_str()
                    .ok_or_else(|| CmdError::bad_args("endpoint missing"))?
                    .parse::<iroh::EndpointId>()
                    .map_err(|e| CmdError::bad_args(e.to_string()))
            });
            let enabled = args["enabled"].as_bool().unwrap_or(false);
            endpoint.and_then(|endpoint| {
                hub_net::swarm_inbound::occupy(endpoint, enabled)
                    .map(|state| {
                        json!({"held":state.held, "released":state.released,
                        "limit":state.limit, "unknownRefused":state.unknown_refused})
                    })
                    .map_err(|e| CmdError::new("inbound_fixture", e))
            })
        }
        "pairing_resume" => {
            async {
                let snapshot =
                    swarm_hooks::resume_device_pairing(&bot.state, &text("sessionId")?).await?;
                Ok(json!({ "pairing": to_json(&snapshot)?["account"]["pairing"] }))
            }
            .await
        }
        "pairing_cancel" => {
            async {
                let snapshot =
                    swarm_hooks::cancel_device_pairing(&bot.state, &text("sessionId")?).await?;
                Ok(json!({ "pairing": to_json(&snapshot)?["account"]["pairing"] }))
            }
            .await
        }
        "backup_enable" => faults::backup_set_enabled(&bot.state, true)
            .await
            .map(|()| json!({}))
            .map_err(|code| CmdError::new(&code, "backup_set_enabled")),
        "backup_trust" => {
            async {
                let peers = args
                    .get("peers")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                faults::backup_trust(
                    &bot.state,
                    text("accountId")?,
                    peers,
                    super::commands::root_password(),
                )
                .await
                .map(|()| json!({}))
                .map_err(|code| CmdError::new(&code, "set_backup_buddies"))
            }
            .await
        }
        "backup_wake" => {
            swarm_hooks::coverage::backup_wake(&bot.state);
            Ok(json!({"woken": true}))
        }
        "backup_trust_refusals" => Ok(json!({
            "refusals": swarm_hooks::coverage::backup_trust_refusals(),
        })),
        "backup_trust_refusals_reset" => {
            swarm_hooks::coverage::reset_backup_trust_refusals();
            Ok(json!({"refusals": 0}))
        }
        "backup_untrust" => {
            async {
                let peers = args
                    .get("peers")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                faults::backup_untrust(
                    &bot.state,
                    text("accountId")?,
                    peers,
                    super::commands::root_password(),
                )
                .await
                .map(|()| json!({}))
                .map_err(|code| CmdError::new(&code, "set_backup_buddies"))
            }
            .await
        }
        "backup_now" => {
            async {
                let account = text("accountId")?;
                // The webview's capture: every preference store it must
                // name (defaults), plus a layout that changes each time so
                // every backup is a new one.
                let mut documents: Vec<Value> = [
                    "appearance",
                    "notifications",
                    "notification-levels",
                    "interface-sounds",
                    "idle-lock",
                    "link-policy",
                ]
                .iter()
                .map(|key| json!({ "key": key, "value": "{}" }))
                .collect();
                documents.push(json!({
                    "key": "ui-layout",
                    "value": json!({ "swarmBackupAt": crate::now_ms() }).to_string(),
                }));
                let input = json!({
                    "accountId": account,
                    "language": "en",
                    "theme": "default",
                    "documents": documents,
                    "spaces": [],
                });
                faults::backup_now(&bot.state, input)
                    .await
                    .map(|()| json!({}))
                    .map_err(|code| CmdError::new(&code, "back_up_to_buddies"))
            }
            .await
        }
        "backup_status" => faults::backup_status(&bot.state)
            .map_err(|code| CmdError::new(&code, "account_backup_status")),
        "backup_held" => faults::held_backups(&bot.state)
            .map(|held| json!({ "held": held }))
            .map_err(|detail| CmdError::new("backup_held_unavailable", detail)),
        _ => return None,
    })
}

fn switches(args: &Value) -> CmdResult {
    let deny: Vec<String> = args
        .get("deny")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let flag = |key: &str| args.get(key).and_then(Value::as_bool).unwrap_or(false);
    let switches = faults::Switches {
        deny_endpoints: deny,
        duplicate_sends: flag("duplicate"),
        delay_ms: args.get("delayMs").and_then(Value::as_u64).unwrap_or(0),
        storage_full: flag("storageFull"),
        corrupt_backup_offers: flag("corruptBackupOffers"),
    };
    tracing::warn!(target: "swarm", ?switches, "fault switches set");
    faults::set(switches).map_err(CmdError::bad_args)?;
    Ok(json!({ "counters": counters() }))
}

fn counters() -> Value {
    let counters = faults::counters();
    json!({
        "refusedDials": counters.refused_dials,
        "refusedAccepts": counters.refused_accepts,
        "duplicatedSends": counters.duplicated_sends,
        "delayedSends": counters.delayed_sends,
        "refusedWrites": counters.refused_writes,
        "corruptedBackupOffers": counters.corrupted_backup_offers,
    })
}

/// Sets the relay choice: `{ "choice": "default" }` or `{ "choice":
/// "custom", "urls": [...] }`. A changed choice restarts a running network.
async fn relays(bot: &Bot, args: &Value) -> CmdResult {
    let setting: RelaySetting = serde_json::from_value(args.clone())
        .map_err(|error| CmdError::bad_args(error.to_string()))?;
    to_json(&bot.state.set_relay_settings(setting).await?)
}

/// This device's iroh endpoint id, as its account's device list names it.
fn endpoint_id(bot: &Bot) -> CmdResult {
    let snapshot = to_json(&bot.state.snapshot()?)?;
    let account = &snapshot["account"];
    let own = account["deviceId"].clone();
    let endpoint = account["devices"]["items"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|device| device["deviceId"] == own)
        .and_then(|device| device["irohEndpointId"].as_str().map(str::to_owned))
        .ok_or_else(|| CmdError::new("endpoint_unknown", "the device list names no endpoint"))?;
    Ok(json!({ "endpointId": endpoint, "deviceId": own }))
}

/// Restore only the directed coverage probe's partition before any endpoint starts.
pub(super) fn restore_coverage(directory: &std::path::Path) -> Result<(), String> {
    let path = directory.join("coverage-faults.json");
    match std::fs::read(path) {
        Ok(bytes) => {
            let value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
            switches(&value).map(|_| ()).map_err(|e| e.code)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}
