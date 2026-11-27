//! Rank 62: threads and forum channels across bots (docs/design/threads.md).
//! A and B share a Space. A starts a thread on a channel message and writes in
//! it; B sees the reply in the thread, never in the main timeline, and the
//! anchor's summary counts it; B answers in the thread and A sees it. A
//! creates a forum with a required tag and B posts in it. Then a third
//! account joins late and reads the thread, its messages and the forum post
//! without either writer resending anything.

use super::spaces::{joined_membership, space_pair};
use super::{call, pair, poll};
use crate::orch::exec::Exec;
use serde_json::{Value, json};

fn has_text(value: &Value, text: &str) -> bool {
    value["texts"]
        .as_array()
        .is_some_and(|texts| texts.iter().any(|candidate| candidate == text))
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    let (a, b, _, bid) = pair(exec)?;
    let c = exec
        .plan
        .accounts
        .iter()
        .find(|c| c.id != a.id && c.id != b.id && !exec.plan.deferred_accounts.contains(&c.id))
        .ok_or("rank 62 needs a third account")?;
    let cid = exec.real_account(&c.id).ok_or("third account not ready")?;
    let (space, channel) = space_pair(exec, &a, &b, &bid).await?;
    let nonce = crate::nonce::item_nonce(exec.config.seed, "coverage-threads");
    let marker = crate::nonce::item_marker(&nonce);
    let room = json!({"spaceId":space,"channelId":channel});

    let anchor_text = format!("anchor {marker}");
    let sent = call(
        exec,
        &a.devices[0],
        "send_space",
        json!({"spaceId":space,"channelId":channel,"text":anchor_text}),
    )
    .await?;
    let anchor = sent["operationId"]
        .as_str()
        .ok_or("the anchor send answered no operation")?
        .to_owned();
    call(
        exec,
        &a.devices[0],
        "thread_create",
        json!({"spaceId":space,"channelId":channel,"anchor":anchor,"title":"Coverage thread"}),
    )
    .await?;
    let from_a = format!("from a {marker}");
    call(
        exec,
        &a.devices[0],
        "thread_send",
        json!({"spaceId":space,"channelId":channel,"anchor":anchor,"text":from_a}),
    )
    .await?;

    let thread = json!({"spaceId":space,"channelId":channel,"anchor":anchor});
    let want = from_a.clone();
    poll(
        exec,
        &b.devices[0],
        "thread_texts",
        thread.clone(),
        move |value| has_text(value, &want),
    )
    .await
    .map_err(|error| format!("the thread message never reached b's thread: {error}"))?;
    let main = call(exec, &b.devices[0], "main_texts", room.clone()).await?;
    if !has_text(&main, &anchor_text) || has_text(&main, &from_a) {
        return Err(format!(
            "b's main timeline should hold the anchor and not the thread message: {main}"
        ));
    }
    poll(exec, &b.devices[0], "thread_list", room.clone(), |value| {
        value["threads"][0]["title"] == "Coverage thread" && value["threads"][0]["replyCount"] == 1
    })
    .await?;
    let from_b = format!("from b {marker}");
    call(
        exec,
        &b.devices[0],
        "thread_send",
        json!({"spaceId":space,"channelId":channel,"anchor":anchor,"text":from_b}),
    )
    .await?;
    let want = from_b.clone();
    poll(
        exec,
        &a.devices[0],
        "thread_texts",
        thread.clone(),
        move |value| has_text(value, &want),
    )
    .await?;

    // A forum with a required tag; B posts in it.
    let forum = call(
        exec,
        &a.devices[0],
        "create_forum_channel",
        json!({"spaceId":space,"name":"coverage forum"}),
    )
    .await?;
    let forum_channel = forum["channelId"].clone();
    call(
        exec,
        &a.devices[0],
        "forum_tags_set",
        json!({"spaceId":space,"channelId":forum_channel,
            "tags":[{"id":1,"name":"Bug","emoji":null}],"requireTag":true}),
    )
    .await?;
    let post_text = format!("post {marker}");
    let forum_room = json!({"spaceId":space,"channelId":forum_channel});
    let post = poll(
        exec,
        &b.devices[0],
        "thread_start",
        json!({"spaceId":space,"channelId":forum_channel,"title":"Coverage post",
            "text":post_text,"tags":[1]}),
        |value| value["anchor"].is_string(),
    )
    .await?;
    poll(
        exec,
        &a.devices[0],
        "thread_list",
        forum_room.clone(),
        |value| {
            value["threads"][0]["title"] == "Coverage post" && value["threads"][0]["tags"][0] == 1
        },
    )
    .await?;

    // The late joiner reads it all from history.
    let input = json!({"spaceId":space,"targetAccountId":cid});
    let invite = call(exec, &a.devices[0], "invite_link", input).await?;
    let input = json!({"linkText":invite["linkText"],"spaceId":space,"joinHistory":"all"});
    call(exec, &c.devices[0], "redeem_invite", input).await?;
    joined_membership(exec, &a, c, &cid, &space).await?;
    let (want_a, want_b) = (from_a.clone(), from_b.clone());
    poll(exec, &c.devices[0], "thread_texts", thread, move |value| {
        has_text(value, &want_a) && has_text(value, &want_b)
    })
    .await
    .map_err(|error| format!("the late joiner never read the thread: {error}"))?;
    let post_thread = json!({"spaceId":space,"channelId":forum_channel,"anchor":post["anchor"]});
    let want = post_text.clone();
    poll(
        exec,
        &c.devices[0],
        "thread_texts",
        post_thread,
        move |value| has_text(value, &want),
    )
    .await
    .map_err(|error| format!("the late joiner never read the forum post: {error}"))?;
    exec.log
        .write(&json!({"event":"coverage_threads","spaceId":space}));
    Ok(())
}
