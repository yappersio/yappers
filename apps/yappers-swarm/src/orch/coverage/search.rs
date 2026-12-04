//! Coverage 83, `search` (2026-12-04): message and member search in a Space. A owns it, B is a
//! member, C (A's friend) is not.
//!
//! - **Messages.** B finds A's message in the open channel by a word it holds.
//! - **Hidden channel.** A says the same word in a private channel B has no access to: B's
//!   search of that channel returns nothing of it (or is refused).
//! - **Outsider.** C's search of the Space is refused.
//! - **Members.** B finds A by name; C, no member, is not found by its name.

use super::{call, pair, poll, refused, spaces};
use crate::orch::exec::Exec;
use serde_json::{Value, json};

fn finds(results: &Value, word: &str) -> bool {
    results["results"].as_array().is_some_and(|rows| {
        rows.iter().any(|row| {
            row["content"]["text"]
                .as_str()
                .is_some_and(|text| text.contains(word))
        })
    })
}

fn lists(members: &Value, account: &str) -> bool {
    members["members"]
        .as_array()
        .is_some_and(|rows| rows.iter().any(|row| row["accountId"] == account))
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (a, b, aid, bid) = pair(exec)?;
    let c = exec
        .plan
        .accounts
        .get(2)
        .cloned()
        .ok_or("the search probe needs an outsider")?;
    let cid = exec.real_account(&c.id).ok_or("C is not ready")?;
    let (owner, member, outsider) = (&a.devices[0], &b.devices[0], &c.devices[0]);
    let (space, channel) = spaces::space_pair(exec, &a, &b, &bid).await?;
    let word = format!("needle{:x}", exec.config.seed & 0xff_ffff);

    let nonce = crate::nonce::item_nonce(exec.config.seed, "coverage-83-open");
    let text = format!("{} the {word} is here", crate::nonce::item_marker(&nonce));
    call(
        exec,
        owner,
        "send_space",
        json!({"spaceId": space, "channelId": channel, "text": text}),
    )
    .await?;
    let private = call(
        exec,
        owner,
        "create_private_channel",
        json!({"spaceId": space, "name": "staff", "members": []}),
    )
    .await?;
    let hidden = private["channelId"].clone();
    call(
        exec,
        owner,
        "send_space",
        json!({"spaceId": space, "channelId": hidden, "text": format!("hidden {word}")}),
    )
    .await?;

    let query = json!({"spaceId": space, "channelId": channel, "query": word});
    let found = poll(exec, member, "search_messages", query.clone(), |v| {
        finds(v, &word)
    })
    .await
    .map_err(|error| format!("B's search never found A's message: {error}"))?;
    if found["results"].as_array().map_or(0, Vec::len) != 1 {
        return Err(format!(
            "B's search found more than the one message: {found}"
        ));
    }
    // The owner's own search finds the hidden one, so the word is searchable there.
    let hidden_query = json!({"spaceId": space, "channelId": hidden, "query": word});
    poll(exec, owner, "search_messages", hidden_query.clone(), |v| {
        finds(v, "hidden")
    })
    .await?;
    match call(exec, member, "search_messages", hidden_query).await {
        Ok(results) if finds(&results, "hidden") => {
            return Err(format!(
                "B found a message of a channel it cannot read: {results}"
            ));
        }
        Ok(_) | Err(_) => {}
    }
    let refusal = refused(call(exec, outsider, "search_messages", query).await)
        .map_err(|error| format!("a non-member searched the Space: {error}"))?;

    let by_name = json!({"spaceId": space, "query": a.display_name});
    poll(exec, member, "search_members", by_name, |v| lists(v, &aid)).await?;
    let outsider_name = json!({"spaceId": space, "query": c.display_name});
    let members = call(exec, member, "search_members", outsider_name).await?;
    if lists(&members, &cid) {
        return Err(format!(
            "a non-member is found among the members: {members}"
        ));
    }
    exec.log.write(&json!({
        "event":"coverage_83",
        "spaceId":space,
        "outsiderRefused":refusal,
    }));
    Ok(())
}
