//! Coverage 86, `forward` (2026-12-04): Forward from a DM into a Space channel and into another
//! DM. S sends H a text and a file; H forwards both to T in their DM and in a Space channel
//! T is a member of. S and T are not friends.
//!
//! - **Text.** T shows each forwarded text, labelled forwarded, with the source's words.
//! - **File.** H's device copies its downloaded file into each target's selection and sends
//!   it labelled forwarded; T shows the file and fetches it byte for byte, from H (S never
//!   reached T).

use super::{call, poll, spaces, wait_dm};
use crate::orch::{exec::Exec, plan::PlanAccount};
use serde_json::{Value, json};

fn account(exec: &Exec, index: usize) -> Result<(PlanAccount, String), String> {
    let account = exec
        .plan
        .accounts
        .get(index)
        .cloned()
        .ok_or("the forward probe needs three accounts")?;
    let id = exec.real_account(&account.id).ok_or("account not ready")?;
    Ok((account, id))
}

async fn fetched(exec: &Exec, device: &str, item: Value, sha256: &Value) -> Result<(), String> {
    let got = call(exec, device, "fetch_verify", json!({"items": [item]})).await?;
    let result = &got["results"][0];
    if result["ok"] != true || result["sha256"] != *sha256 {
        return Err(format!(
            "{device} did not fetch the forwarded file: {result}"
        ));
    }
    Ok(())
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (h, hid) = account(exec, 0)?;
    let (s, sid) = account(exec, 1)?;
    let (t, tid) = account(exec, 2)?;
    let (h_dev, s_dev, t_dev) = (&h.devices[0], &s.devices[0], &t.devices[0]);
    let seed = exec.config.seed;

    // The source: S's text and file in its DM with H.
    let nonce = crate::nonce::item_nonce(seed, "coverage-86-source");
    let words = format!("{} forward these words", crate::nonce::item_marker(&nonce));
    call(exec, s_dev, "send_dm", json!({"peer": hid, "text": words})).await?;
    let file_nonce = crate::nonce::item_nonce(seed, "coverage-86-file");
    let file_name = format!("forward-{}.bin", &file_nonce[..8]);
    let sent = call(
        exec,
        s_dev,
        "send_dm_files",
        json!({
            "peer": hid,
            "text": crate::nonce::item_marker(&file_nonce),
            "files": [{"name": file_name, "size": 30_000, "seed": seed ^ 0x86}],
        }),
    )
    .await?;
    let sha = sent["files"][0]["sha256"].clone();
    // What H's device shows of the source is what its Forward sends on.
    let source_text = wait_dm(exec, h_dev, &sid, &nonce).await?["text"].clone();
    if source_text != json!(words) {
        return Err(format!("H shows the source text as {source_text}"));
    }
    // The file's DM first: under load it can reach H after the text did.
    let message = wait_dm(exec, h_dev, &sid, &file_nonce).await?;
    let held = json!({"kind": "dm", "peer": sid, "nonce": file_nonce, "fileName": file_name});
    fetched(exec, h_dev, held, &sha).await?;
    let source = json!({
        "kind": "directMessage",
        "peerAccountId": sid,
        "deliveryId": message["deliveryId"],
        "contentId": message["attachments"][0]["contentId"],
    });

    // Into the DM with T.
    call(
        exec,
        h_dev,
        "forward_dm_text",
        json!({"peer": tid, "text": source_text}),
    )
    .await?;
    let shown = wait_dm(exec, t_dev, &hid, &nonce).await?;
    if shown["forwarded"] != true {
        return Err(format!("T shows the forwarded DM text unlabelled: {shown}"));
    }
    let caption = crate::nonce::item_nonce(seed, "coverage-86-dm-file");
    call(
        exec,
        h_dev,
        "forward_attachment",
        json!({
            "source": source,
            "target": {"kind": "dm", "peerAccountId": tid},
            "text": crate::nonce::item_marker(&caption),
        }),
    )
    .await?;
    let shown = wait_dm(exec, t_dev, &hid, &caption).await?;
    let name = shown["attachments"][0]["fileName"].clone();
    if shown["forwarded"] != true || !name.is_string() {
        return Err(format!("T shows the forwarded DM file as {shown}"));
    }
    let item = json!({"kind": "dm", "peer": hid, "nonce": caption, "fileName": name});
    fetched(exec, t_dev, item, &sha).await?;

    // Into a Space channel.
    let (space, channel) = spaces::space_pair(exec, &h, &t, &tid).await?;
    call(
        exec,
        h_dev,
        "forward_space_text",
        json!({"spaceId": space, "channelId": channel, "text": source_text}),
    )
    .await?;
    let find = json!({"spaceId": space, "channelId": channel, "nonce": nonce});
    poll(exec, t_dev, "space_find", find, |v| v["forwarded"] == true)
        .await
        .map_err(|error| format!("T never showed the forwarded channel text: {error}"))?;
    let caption = crate::nonce::item_nonce(seed, "coverage-86-space-file");
    call(
        exec,
        h_dev,
        "forward_attachment",
        json!({
            "source": source,
            "target": {"kind": "space", "spaceId": space, "channelId": channel},
            "text": crate::nonce::item_marker(&caption),
        }),
    )
    .await?;
    let find = json!({"spaceId": space, "channelId": channel, "nonce": caption});
    let shown = poll(exec, t_dev, "space_find", find, |v| {
        v["forwarded"] == true && v["content"]["attachments"][0]["fileName"].is_string()
    })
    .await
    .map_err(|error| format!("T never showed the forwarded channel file: {error}"))?;
    let item = json!({
        "kind": "space", "spaceId": space, "channelId": channel, "nonce": caption,
        "fileName": shown["content"]["attachments"][0]["fileName"], "messageWaitMs": 60_000,
    });
    fetched(exec, t_dev, item, &sha).await?;
    exec.log
        .write(&json!({"event":"coverage_86","spaceId":space}));
    Ok(())
}
