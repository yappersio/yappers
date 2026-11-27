//! Rank 65 (`--coverage space-flood`): Space flood #1 between real clients.
//! The owner O and member B share a Space; B floods one message with edits.
//!
//! 1. B posts a message and edits it in a burst: the honest client refuses
//!    the edit past the rate limit.
//! 2. B edits the same message many times at a calm pace, each edit a large
//!    text: O shows the last edit, and the object bytes O keeps of B in the
//!    channel stay those of the create and the current revision -- far below
//!    the sum of the edits.
use super::spaces::space_pair;
use super::{call, pair, poll};
use crate::orch::exec::Exec;
use serde_json::{Value, json};
use std::time::Duration;

/// The edits the calm phase sends.
const EDITS: usize = 40;
/// Each edit's text, near the text bound: the flood a member could store.
const EDIT_BYTES: usize = 12 * 1_024;

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (o, b, _oid, bid) = pair(exec)?;
    let owner = &o.devices[0];
    let member = &b.devices[0];
    let seed = exec.config.seed;
    let (space, channel) = space_pair(exec, &o, &b, &bid).await?;
    let nonce = crate::nonce::item_nonce(seed, "space-flood");
    let input = json!({"spaceId": space, "channelId": channel,
        "text": crate::nonce::item_marker(&nonce)});
    call(exec, member, "send_space", input).await?;
    let input = json!({"spaceId": space, "channelId": channel, "nonce": nonce});
    poll(exec, owner, "space_find", input, |v| {
        v["content"]["kind"] == "available"
    })
    .await
    .map_err(|e| format!("O never read B's message: {e}"))?;

    // 1. A burst past the rate limit is refused by the honest editor.
    let mut refused = false;
    for index in 0..8 {
        let text = format!("{} burst {index}", crate::nonce::item_marker(&nonce));
        if edit(exec, member, &space, &channel, &nonce, &text)
            .await
            .is_err()
        {
            refused = true;
            break;
        }
    }
    if !refused {
        return Err("eight edits in a burst were never paced".into());
    }
    tokio::time::sleep(Duration::from_secs(6)).await;

    // 2. A calm flood of large edits.
    let mut last = String::new();
    for index in 0..EDITS {
        let marker = crate::nonce::item_marker(&nonce);
        let mut text = format!("{marker} calm {index} ");
        // Four-byte characters: large, yet within the character limit.
        text.push_str(&"\u{1D54F}".repeat(EDIT_BYTES.saturating_sub(text.len()) / 4));
        edit(exec, member, &space, &channel, &nonce, &text).await?;
        last = format!("{marker} calm {index} ");
        tokio::time::sleep(Duration::from_millis(1_200)).await;
    }
    let input = json!({"spaceId": space, "channelId": channel, "nonce": nonce});
    poll(exec, owner, "space_find", input, |v| {
        v["content"]["text"]
            .as_str()
            .is_some_and(|text| text.starts_with(&last))
    })
    .await
    .map_err(|e| format!("O never showed B's last edit: {e}"))?;
    let input = json!({"spaceId": space, "channelId": channel, "accountId": bid});
    let kept = call(exec, owner, "space_object_budget", input).await?;
    let bytes = kept["bytes"].as_u64().unwrap_or(u64::MAX);
    let bound = u64::try_from(3 * (EDIT_BYTES + 1_024)).unwrap_or(u64::MAX);
    exec.log
        .write(&json!({"event": "coverage_space_flood_kept", "bytes": bytes}));
    if bytes > bound {
        return Err(format!(
            "O keeps {bytes} object bytes of B after {EDITS} edits, more than {bound}"
        ));
    }
    Ok(())
}

/// B edits its message carrying `nonce` to `text`.
async fn edit(
    exec: &Exec,
    device: &str,
    space: &Value,
    channel: &Value,
    nonce: &str,
    text: &str,
) -> Result<Value, String> {
    let input = json!({"spaceId": space, "channelId": channel, "nonce": nonce, "text": text});
    call(exec, device, "edit_space", input).await
}
