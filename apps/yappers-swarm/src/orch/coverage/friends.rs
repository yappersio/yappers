use super::{call, online, poll};
use crate::orch::exec::Exec;
use crate::orch::plan::PlanAccount;
use serde_json::{Value, json};
use std::time::Duration;

async fn contact(exec: &Exec, device: &str, peer: &str) -> Result<Option<Value>, String> {
    let result = call(exec, device, "contacts", json!({})).await?;
    Ok(result["contacts"]
        .as_array()
        .ok_or("contacts missing")?
        .iter()
        .find(|c| c["accountId"] == peer)
        .cloned())
}
fn contact_is(result: &Value, peer: &str, state: &str) -> bool {
    result["contacts"].as_array().is_some_and(|contacts| {
        contacts
            .iter()
            .any(|c| c["accountId"] == peer && c["state"] == state)
    })
}

#[test]
fn a_pending_sibling_contact_or_another_acceptance_cannot_pass_the_fixture() {
    let contacts = json!({"contacts":[{"accountId":"a0","state":"pending"},{"accountId":"other","state":"accepted"}]});
    assert!(!contact_is(&contacts, "a0", "accepted"));
    assert!(contact_is(&contacts, "other", "accepted"));
}

pub(super) async fn wait_contact(
    exec: &Exec,
    device: &str,
    peer: &str,
    state: &str,
) -> Result<(), String> {
    // Siblings may need a new document pass. Use the rank's convergence
    // budget just like the other assertions on these same contacts.
    poll(exec, device, "contacts", json!({}), |v| {
        contact_is(v, peer, state)
    })
    .await
    .map(|_| ())
}
/// Waits until `device` holds no contact row for `peer`, as after an unblock: lifting a block
/// restores no friendship (`FriendPrivateDecisionAuthoring::unblock`).
pub(super) async fn wait_no_contact(exec: &Exec, device: &str, peer: &str) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let row = contact(exec, device, peer).await?;
        let Some(row) = row else {
            return Ok(());
        };
        if tokio::time::Instant::now() >= deadline {
            return Err(format!(
                "contact still shows {} after the unblock",
                row["state"]
            ));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}
pub(super) async fn friends(exec: &Exec) -> Result<(), String> {
    let mut failures = Vec::new();
    for (index, kind) in ["short", "permanent", "invite", "invite"]
        .into_iter()
        .enumerate()
    {
        let a = &exec.plan.accounts[index * 2];
        let b = &exec.plan.accounts[index * 2 + 1];
        if let Err(error) = friend_case(exec, a, b, kind, index).await {
            failures.push(format!("{kind} case {index}: {error}"));
        }
        // These pairs are never reused, including after a failed terminal action.
        online(exec, a, false).await?;
        online(exec, b, false).await?;
    }
    if let Err(error) = expired_requests(exec, 8).await {
        failures.push(error);
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; "))
    }
}

async fn friend_case(
    exec: &Exec,
    a: &PlanAccount,
    b: &PlanAccount,
    kind: &str,
    index: usize,
) -> Result<(), String> {
    let aid = exec.real_account(&a.id).ok_or("requester missing")?;
    let bid = exec.real_account(&b.id).ok_or("target missing")?;
    let code = call(exec, &b.devices[0], "friend_code", json!({"kind":kind})).await?;
    online(exec, b, false).await?;
    call(
        exec,
        &a.devices[0],
        "request_friend",
        json!({"kind":kind,
        "code":code["code"],
        "displayName":a.display_name,
        "expectedAccountId":bid}),
    )
    .await?;
    online(exec, b, true).await?;
    wait_contact(exec, &b.devices[0], &aid, "pending").await?;
    online(exec, a, false).await?;
    call(
        exec,
        &b.devices[0],
        if index == 3 {
            "decline_friend"
        } else {
            "accept_friend"
        },
        json!({"peer":aid}),
    )
    .await?;
    online(exec, a, true).await?;
    if index == 3 {
        poll(exec, &b.devices[0], "contacts", json!({}), |v| {
            v["contacts"].as_array().is_some_and(|rows| {
                !rows
                    .iter()
                    .any(|c| c["accountId"] == aid && c["state"] == "pending")
            })
        })
        .await?;
        return Ok(());
    }
    for (account, peer) in [(a, &bid), (b, &aid)] {
        for d in &account.devices {
            wait_contact(exec, d, peer, "accepted").await?;
        }
    }
    if index == 0 {
        super::mailbox::confirm_handoff(exec, a, b, &aid, &bid).await?;
        online(exec, a, false).await?;
        let prior = call(exec, &b.devices[0], "dm_activity", json!({})).await?;
        let prior: Vec<_> = prior["items"]
            .as_array()
            .ok_or("activity missing")?
            .iter()
            .map(|item| item["deliveryId"].clone())
            .collect();
        call(exec, &b.devices[0], "unfriend", json!({"peer":aid})).await?;
        // Local removal is synchronous; its mailbox publication is not. The
        // offline peer must reopen after custody, rather than miss its one
        // startup fetch and wait for the five-minute desktop backstop.
        poll(exec, &b.devices[0], "dm_activity", json!({}), |v| {
            v["items"].as_array().is_some_and(|items| {
                items.iter().any(|item| {
                    item["peerAccountId"] == aid
                        && item["direction"] == "outgoing"
                        && item["packetKind"] == "friend_decision"
                        && !prior.contains(&item["deliveryId"])
                        && matches!(
                            item["localDelivery"]["progress"].as_str(),
                            Some("sent" | "delivered" | "read")
                        )
                })
            })
        })
        .await?;
        for d in &b.devices {
            poll(exec, d, "contacts", json!({}), |v| {
                v["contacts"].as_array().is_some_and(|rows| {
                    !rows
                        .iter()
                        .any(|c| c["accountId"] == aid && c["state"] == "accepted")
                })
            })
            .await?;
        }
        online(exec, a, true).await?;
        poll(exec, &a.devices[0], "contacts", json!({}), |v| {
            v["contacts"].as_array().is_some_and(|rows| {
                !rows
                    .iter()
                    .any(|c| c["accountId"] == bid && c["state"] == "accepted")
            })
        })
        .await?;
    } else if index == 1 {
        block_restart(exec, b, a, &bid, &aid).await?;
        let nonce = crate::nonce::item_nonce(exec.config.seed, "coverage-block");
        let _ = call(
            exec,
            &a.devices[0],
            "send_dm",
            json!({"peer":bid,"text":crate::nonce::item_marker(&nonce)}),
        )
        .await;
        for _ in 0..20 {
            if call(
                exec,
                &b.devices[0],
                "dm_find",
                json!({"peer":aid,"nonce":nonce}),
            )
            .await
            .is_ok()
            {
                return Err("blocked DM leaked".into());
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        call(exec, &b.devices[0], "unblock", json!({"peer":aid})).await?;
    }
    Ok(())
}

pub(super) async fn expired_requests(exec: &Exec, start: usize) -> Result<(), String> {
    for (index, accounts) in exec.plan.accounts[start..].chunks_exact(2).enumerate() {
        let a = &accounts[0];
        let b = &accounts[1];
        let aid = exec.real_account(&a.id).ok_or("requester missing")?;
        let bid = exec.real_account(&b.id).ok_or("recipient missing")?;
        let code = call(exec, &b.devices[0], "friend_code", json!({"kind":"invite"})).await?;
        online(exec, b, false).await?;
        let old = call(
            exec,
            &a.devices[0],
            "coverage_expired_request",
            json!({"code":code["code"]}),
        )
        .await?;
        wait_contact(exec, &a.devices[0], &bid, "pending").await?;
        let author = if index == 0 {
            &a.devices[0]
        } else {
            wait_contact(exec, &a.devices[1], &bid, "pending").await?;
            &a.devices[1]
        };
        online(exec, b, true).await?;
        call(
            exec,
            author,
            "request_friend",
            json!({"kind":"invite", "code":code["code"],
            "displayName":a.display_name,"expectedAccountId":bid}),
        )
        .await?;
        wait_contact(exec, &b.devices[0], &aid, "pending").await?;
        let renewed = contact(exec, author, &bid)
            .await?
            .ok_or("renewed contact missing")?;
        if renewed["requestId"].is_null() || renewed["requestId"] == old["requestId"] {
            return Err("expired request was not replaced with a new request ID".into());
        }
        call(exec, &b.devices[0], "accept_friend", json!({"peer":aid})).await?;
        for device in &a.devices {
            wait_contact(exec, device, &bid, "accepted").await?;
        }
        wait_contact(exec, &b.devices[0], &aid, "accepted").await?;
    }
    Ok(())
}

pub(super) async fn block_restart(
    exec: &Exec,
    blocker: &PlanAccount,
    peer: &PlanAccount,
    blocker_id: &str,
    peer_id: &str,
) -> Result<(), String> {
    super::mailbox::confirm_handoff(exec, blocker, peer, blocker_id, peer_id).await?;
    online(exec, peer, false).await?;
    let old = call(exec, &blocker.devices[0], "dm_activity", json!({})).await?;
    let prior: Vec<_> = old["items"]
        .as_array()
        .ok_or("activity missing")?
        .iter()
        .map(|item| item["deliveryId"].clone())
        .collect();
    call(exec, &blocker.devices[0], "block", json!({"peer":peer_id})).await?;
    online(exec, blocker, false).await?;
    online(exec, blocker, true).await?;
    wait_contact(exec, &blocker.devices[0], peer_id, "blocked").await?;
    poll(exec, &blocker.devices[0], "dm_activity", json!({}), |v| {
        v["items"].as_array().is_some_and(|items| {
            items.iter().any(|item| {
                item["peerAccountId"] == peer_id
                    && item["direction"] == "outgoing"
                    && item["packetKind"] == "friend_decision"
                    && !prior.contains(&item["deliveryId"])
                    && item["localDelivery"]["progress"] == "sent"
            })
        })
    })
    .await?;
    online(exec, blocker, false).await?;
    online(exec, peer, true).await?;
    poll(exec, &peer.devices[0], "contacts", json!({}), |v| {
        v["contacts"].as_array().is_some_and(|rows| {
            !rows
                .iter()
                .any(|c| c["accountId"] == blocker_id && c["state"] == "accepted")
        })
    })
    .await?;
    online(exec, blocker, true).await
}
