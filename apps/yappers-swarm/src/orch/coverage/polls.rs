//! Polls: three devices (the author's two and a member's), one group channel:
//! create a 3-option multiple-choice poll, every device votes, one changes,
//! one removes, the author ends it early, and every card converges. Restart
//! every device once and read the same counts. Assert no per-vote inbox
//! event: the author's dashboard unread and mention counts do not move while
//! votes arrive.

use super::spaces::space_pair;
use super::{call, online, pair, poll};
use crate::orch::exec::Exec;
use serde_json::json;

pub(super) async fn polls(exec: &Exec) -> Result<(), String> {
    let (a, b, _aid, bid) = pair(exec)?;
    let (space, channel) = space_pair(exec, &a, &b, &bid).await?;
    let observer = a.devices.get(1).unwrap_or(&a.devices[0]).clone();
    let member = b.devices[0].clone();
    let nonce = crate::nonce::item_nonce(exec.config.seed, "coverage-poll");
    let question = format!("Poll scale {}", crate::nonce::item_marker(&nonce));
    let created = call(
        exec,
        &a.devices[0],
        "poll_create",
        json!({
            "spaceId": space,
            "channelId": channel,
            "question": question,
            "options": ["Alpha", "Beta", "Gamma"],
            "multiple": true,
            "showVoters": true,
        }),
    )
    .await?;
    if created["messageId"].as_str().is_none() {
        return Err("poll_create answered no message".into());
    }
    let read = json!({"spaceId":space,"channelId":channel,"nonce":nonce});
    for (device, choices) in [(&a.devices[0], 1), (&member, 2), (&observer, 4)] {
        call(
            exec,
            device,
            "poll_vote",
            json!({"spaceId":space,"channelId":channel,"nonce":nonce,"choices":choices}),
        )
        .await?;
    }
    let before = call(exec, &member, "dashboard", json!({"spaceId":space})).await?;
    call(
        exec,
        &member,
        "poll_vote",
        json!({"spaceId":space,"channelId":channel,"nonce":nonce,"choices":3}),
    )
    .await?;
    call(
        exec,
        &member,
        "poll_vote",
        json!({"spaceId":space,"channelId":channel,"nonce":nonce,"choices":0}),
    )
    .await?;
    call(
        exec,
        &a.devices[0],
        "poll_end",
        json!({"spaceId":space,"channelId":channel,"nonce":nonce}),
    )
    .await?;
    let cards = [&a.devices[0], &member, &observer];
    for device in cards {
        let want = read.clone();
        let expected = question.clone();
        poll(exec, device, "poll_read", want, move |value| {
            let poll = &value["poll"];
            poll["question"] == expected
                && poll["totalVotes"] == 2
                && poll["endedAtMs"].is_number()
                && poll["canVote"] == false
                && poll["options"][0]["count"] == 0
                && poll["options"][1]["count"] == 1
                && poll["options"][2]["count"] == 1
        })
        .await?;
    }
    let after = call(exec, &member, "dashboard", json!({"spaceId":space})).await?;
    if before["unreadCount"] != after["unreadCount"]
        || before["mentionCount"] != after["mentionCount"]
    {
        return Err("a vote moved the member's inbox counts".into());
    }
    for (account, up) in [(&a, false), (&b, false), (&a, true), (&b, true)] {
        online(exec, account, up).await?;
    }
    for device in cards {
        let want = read.clone();
        let expected = question.clone();
        poll(exec, device, "poll_read", want, move |value| {
            let poll = &value["poll"];
            poll["question"] == expected
                && poll["totalVotes"] == 2
                && poll["endedAtMs"].is_number()
                && poll["canVote"] == false
                && poll["options"][1]["count"] == 1
                && poll["options"][2]["count"] == 1
        })
        .await?;
    }
    Ok(())
}
