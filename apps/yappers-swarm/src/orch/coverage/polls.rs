//! Polls: three devices (the author's two and a member's), one group channel:
//! create a 3-option multiple-choice poll, every device votes (the author's
//! second device changing its account's vote), the member changes, withdraws
//! and votes again, the author ends it early, and every card converges. Restart
//! every device once and read the same counts. Assert no per-vote inbox
//! event: the author's dashboard unread and mention counts do not move while
//! votes arrive.
//!
//! Then the same in a DM: the author sends a single-choice poll, both vote, the
//! friend changes its vote, the author ends it, and both cards show the same
//! counts, ended, before and after both restart.

use super::spaces::space_pair;
use super::{call, online, pair, poll, wait_dm};
use crate::orch::exec::Exec;
use crate::orch::plan::PlanAccount;
use serde_json::json;

pub(super) async fn polls(exec: &Exec) -> Result<(), String> {
    let (a, b, aid, bid) = pair(exec)?;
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
    // The author votes at once; the member votes once the poll has reached it over the
    // network (a vote before its definition arrives is refused).
    for (device, choices) in [(&a.devices[0], 1), (&member, 2)] {
        poll(
            exec,
            device,
            "poll_vote",
            json!({"spaceId":space,"channelId":channel,"nonce":nonce,"choices":choices}),
            |_| true,
        )
        .await?;
    }
    // A vote is one latest-state record per account, ordered by (revision, device): the
    // author's second device changes the account's vote only once it holds the first, so its
    // revision is the newer one. Voting before that leaves the winner to the device ids.
    let want = read.clone();
    poll(exec, &observer, "poll_read", want, |value| {
        value["poll"]["myChoices"] == 1
    })
    .await
    .map_err(|error| format!("the author's vote never reached its other device: {error}"))?;
    call(
        exec,
        &observer,
        "poll_vote",
        json!({"spaceId":space,"channelId":channel,"nonce":nonce,"choices":4}),
    )
    .await?;
    let before = call(exec, &member, "dashboard", json!({"spaceId":space})).await?;
    // The member changes its vote, withdraws it (an empty choice set) and votes again.
    for choices in [3, 0, 2] {
        call(
            exec,
            &member,
            "poll_vote",
            json!({"spaceId":space,"channelId":channel,"nonce":nonce,"choices":choices}),
        )
        .await?;
    }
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
    dm_polls(exec, &a, &b, &aid, &bid).await
}

/// The DM half: a single-choice poll between the pair, read on both ends.
async fn dm_polls(
    exec: &Exec,
    a: &PlanAccount,
    b: &PlanAccount,
    aid: &str,
    bid: &str,
) -> Result<(), String> {
    let (author, friend) = (&a.devices[0], &b.devices[0]);
    let nonce = crate::nonce::item_nonce(exec.config.seed, "coverage-dm-poll");
    let question = format!("DM poll {}", crate::nonce::item_marker(&nonce));
    call(
        exec,
        author,
        "dm_poll_create",
        json!({
            "peer": bid,
            "question": question,
            "options": ["Yes", "No", "Later"],
            "multiple": false,
            "showVoters": true,
        }),
    )
    .await?;
    wait_dm(exec, friend, aid, &nonce).await?;
    // The friend's vote waits for the definition, which follows the fallback message.
    poll(
        exec,
        friend,
        "dm_poll_vote",
        json!({"peer": aid, "nonce": nonce, "choices": 1}),
        |_| true,
    )
    .await?;
    call(
        exec,
        author,
        "dm_poll_vote",
        json!({"peer": bid, "nonce": nonce, "choices": 2}),
    )
    .await?;
    call(
        exec,
        friend,
        "dm_poll_vote",
        json!({"peer": aid, "nonce": nonce, "choices": 4}),
    )
    .await?;
    let ended = |peer: &str| json!({"peer": peer, "nonce": nonce});
    // Each side's card: option 1 (author) and option 2 (friend, after its change), none on 0.
    let converged = |value: &serde_json::Value| {
        let poll = &value["poll"];
        poll["totalVotes"] == 2
            && poll["options"][0]["count"] == 0
            && poll["options"][1]["count"] == 1
            && poll["options"][2]["count"] == 1
    };
    for (device, peer) in [(author, bid), (friend, aid)] {
        poll(exec, device, "dm_find", ended(peer), converged).await?;
    }
    call(exec, author, "dm_poll_end", ended(bid)).await?;
    for round in 0..2 {
        if round == 1 {
            for (account, up) in [(a, false), (b, false), (a, true), (b, true)] {
                online(exec, account, up).await?;
            }
        }
        for (device, peer) in [(author, bid), (friend, aid)] {
            poll(exec, device, "dm_find", ended(peer), |value| {
                converged(value)
                    && value["poll"]["endedAtMs"].is_number()
                    && value["poll"]["canVote"] == false
            })
            .await
            .map_err(|e| format!("DM poll card (round {round}): {e}"))?;
        }
    }
    Ok(())
}
