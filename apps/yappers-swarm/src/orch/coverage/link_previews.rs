//! Coverage 78, `link-previews` (2026-12-04): private link previews through the mailbox
//! host's preview service (`hub-link-preview`, `/hub/link-preview/1`). A sends, B reads.
//!
//! - **Service.** A asks its own mailbox hosts for the page's preview directly. A host that
//!   refuses the protocol (or no host at all) means the mailbox has no preview service yet:
//!   the rank is recorded `skipped: mailbox has no preview service`, never passed.
//! - **DM.** A sends B a DM saying a page's link; the message carries A's preview (ext field
//!   34) and B shows exactly that preview.
//! - **DM with its thumbnail.** A page with an image: the preview names the thumbnail, which
//!   travels as the message's one attachment; B shows the same preview and the attachment.
//! - **Channel.** The same in a Space channel B is a member of.
//! - **Never dialed.** B's preview fetches stay at 0 throughout, with previews on: a reader
//!   shows the embedded preview and asks nothing of anyone. A made one fetch per link sent.
//!
//! The pages default to stable public ones (`HUB_SWARM_PREVIEW_URL`, default
//! `https://example.com/`; `HUB_SWARM_PREVIEW_IMAGE_URL`, default
//! `https://www.rust-lang.org/`); neither carries personal data.

use super::{SKIPPED, call, pair, poll, spaces, wait_dm};
use crate::orch::exec::Exec;
use serde_json::{Value, json};

fn page(var: &str, default: &str) -> String {
    std::env::var(var)
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| default.to_owned())
}

/// The preview B must show for a message A shows with `preview`: the same texts, url and
/// thumbnail index.
fn same_preview(shown: &Value, sent: &Value) -> bool {
    !sent.is_null() && shown == sent
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (a, b, aid, bid) = pair(exec)?;
    let (a_dev, b_dev) = (&a.devices[0], &b.devices[0]);
    let text_page = page("HUB_SWARM_PREVIEW_URL", "https://example.com/");
    let image_page = page("HUB_SWARM_PREVIEW_IMAGE_URL", "https://www.rust-lang.org/");
    for device in a.devices.iter().chain(&b.devices) {
        let set = call(exec, device, "link_previews_set", json!({"enabled": true})).await?;
        if set["allowed"] != true {
            return Err(format!("{device} may not build previews: {set}"));
        }
    }

    // The service, asked directly.
    let probe = call(exec, a_dev, "link_preview_probe", json!({"url": text_page})).await?;
    exec.log
        .write(&json!({"event":"coverage_78_service","probe":probe}));
    let answers = probe["answers"].as_array().cloned().unwrap_or_default();
    if answers.is_empty() {
        return Err(format!(
            "{SKIPPED}mailbox has no preview service (the account has no preview hosts)"
        ));
    }
    if !answers.iter().any(|answer| answer.get("outcome").is_some()) {
        return Err(format!(
            "{SKIPPED}mailbox has no preview service (every host refused the preview protocol: {})",
            Value::Array(answers)
        ));
    }
    if !answers.iter().any(|answer| answer["outcome"] == 1) {
        return Err(format!(
            "the preview service answered {} for {text_page}, never a preview",
            Value::Array(answers)
        ));
    }

    // A DM with a page's link.
    let seed = exec.config.seed;
    let nonce = crate::nonce::item_nonce(seed, "coverage-78-dm");
    let text = format!("{} {text_page}", crate::nonce::item_marker(&nonce));
    call(exec, a_dev, "send_dm", json!({"peer": bid, "text": text})).await?;
    let own = wait_dm(exec, a_dev, &bid, &nonce).await?;
    let sent = own["linkPreview"].clone();
    if sent.is_null()
        || sent["url"]
            .as_str()
            .is_none_or(|url| !url.starts_with("https://"))
    {
        return Err(format!("A's DM carries no preview of {text_page}: {own}"));
    }
    let want = sent.clone();
    let args = json!({"peer": aid, "nonce": nonce});
    poll(exec, b_dev, "dm_find", args, move |v| {
        same_preview(&v["linkPreview"], &want)
    })
    .await
    .map_err(|error| format!("B never showed A's DM preview {sent}: {error}"))?;

    // A DM whose preview has a thumbnail: one attachment carries it.
    let nonce = crate::nonce::item_nonce(seed, "coverage-78-thumbnail");
    let text = format!("{} {image_page}", crate::nonce::item_marker(&nonce));
    call(exec, a_dev, "send_dm", json!({"peer": bid, "text": text})).await?;
    let own = wait_dm(exec, a_dev, &bid, &nonce).await?;
    let sent = own["linkPreview"].clone();
    if sent["thumbnail"].as_u64().is_none()
        || own["attachments"].as_array().is_none_or(Vec::is_empty)
    {
        return Err(format!(
            "A's DM preview of {image_page} has no thumbnail attachment (set \
             HUB_SWARM_PREVIEW_IMAGE_URL to a page with an og:image): {own}"
        ));
    }
    let want = sent.clone();
    let attachments = own["attachments"].as_array().map_or(0, Vec::len);
    let args = json!({"peer": aid, "nonce": nonce});
    poll(exec, b_dev, "dm_find", args, move |v| {
        same_preview(&v["linkPreview"], &want)
            && v["attachments"].as_array().map_or(0, Vec::len) == attachments
    })
    .await
    .map_err(|error| format!("B never showed A's thumbnail preview {sent}: {error}"))?;

    // A channel message.
    let (space, channel) = spaces::space_pair(exec, &a, &b, &bid).await?;
    let nonce = crate::nonce::item_nonce(seed, "coverage-78-channel");
    let text = format!("{} {text_page}", crate::nonce::item_marker(&nonce));
    let find = json!({"spaceId": space, "channelId": channel, "nonce": nonce});
    call(
        exec,
        a_dev,
        "send_space",
        json!({"spaceId": space, "channelId": channel, "text": text}),
    )
    .await?;
    let own = poll(exec, a_dev, "space_find", find.clone(), |v| {
        !v["linkPreview"].is_null()
    })
    .await
    .map_err(|error| format!("A's channel message carries no preview: {error}"))?;
    let sent = own["linkPreview"].clone();
    let want = sent.clone();
    poll(exec, b_dev, "space_find", find, move |v| {
        same_preview(&v["linkPreview"], &want)
    })
    .await
    .map_err(|error| format!("B never showed A's channel preview {sent}: {error}"))?;

    // Nobody but the sender asked for anything.
    for device in &b.devices {
        let fetches = call(exec, device, "link_preview_probe", json!({})).await?;
        if fetches["fetches"] != 0 {
            return Err(format!(
                "reader {device} fetched a preview itself: {fetches}"
            ));
        }
    }
    let fetches = call(exec, a_dev, "link_preview_probe", json!({})).await?;
    if fetches["fetches"].as_u64().unwrap_or(0) < 2 {
        return Err(format!(
            "A built its previews without the service: {fetches}"
        ));
    }
    exec.log
        .write(&json!({"event":"coverage_78","spaceId":space}));
    Ok(())
}
