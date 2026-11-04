//! Fresh-account friendship without mailbox access, followed by real mailbox recovery.
use super::{call, enrollment, friends::wait_contact, pair, poll, wait_dm};
use crate::{mailbox::coverage::Stores, orch::exec::Exec};
use serde_json::{Value, json};

pub(super) async fn run(exec: &Exec, stores: &mut Stores) -> Result<(), String> {
    let mut invites = Vec::new();
    for account in &exec.plan.accounts {
        let device = &account.devices[0];
        // Each invite has its own bounded deadline while both configured stores are stopped.
        let invite = tokio::time::timeout(
            std::time::Duration::from_secs(60),
            poll(exec, device, "friend_code", json!({"kind":"invite"}), |v| {
                v["code"].as_str().is_some_and(|code| !code.is_empty())
            }),
        )
        .await
        .map_err(|_| format!("{device}: no friend invite within 60 seconds without mailboxes"))??;
        invites.push(invite);
    }
    exec.befriend(&exec.plan.friendships[0], "befriend").await;
    let (a, b, aid, bid) = pair(exec)?;
    wait_contact(exec, &a.devices[0], &bid, "accepted").await?;
    wait_contact(exec, &b.devices[0], &aid, "accepted").await?;
    let nonce = crate::nonce::item_nonce(exec.config.seed, "coverage-offline-signup-direct");
    call(
        exec,
        &a.devices[0],
        "send_dm",
        json!({"peer":bid,
        "text":crate::nonce::item_marker(&nonce)}),
    )
    .await?;
    // Both stores remain physically stopped: this receive cannot be mailbox fallback.
    wait_dm(exec, &b.devices[0], &aid, &nonce).await?;
    for account in &exec.plan.accounts {
        let state = call(
            exec,
            &account.devices[0],
            "coverage_mailbox_state",
            json!({}),
        )
        .await?;
        if state["sources"]
            .as_array()
            .is_none_or(|rows| rows.iter().any(|s| s["published"] == true))
        {
            return Err("direct friendship unexpectedly obtained published mailbox access".into());
        }
    }
    stores.up(0).await?;
    stores.up(1).await?;
    for (account, old) in exec.plan.accounts.iter().zip(&invites) {
        poll(
            exec,
            &account.devices[0],
            "friend_code",
            json!({"kind":"invite"}),
            |v| v["code"] != old["code"] && full_invite(v, &stores.sources),
        )
        .await?;
        enrollment::ready(exec, &account.devices[0], 2).await?;
    }
    // Signup must acquire peer tickets without an explicit foreground transition.
    for (account, peer) in [(&a, &bid), (&b, &aid)] {
        poll(
            exec,
            &account.devices[0],
            "coverage_mailbox_state",
            json!({"peer":peer}),
            |v| v["peerTicket"]["current"] == true && v["peerTicket"]["ticket"] == true,
        )
        .await?;
    }
    super::mailbox::confirm_handoff(exec, &a, &b, &aid, &bid).await?;
    // The existing check requires Sent before stopping the sender and restarting the recipient.
    enrollment::offline_delivery(exec).await
}

fn full_invite(value: &Value, sources: &[Value]) -> bool {
    let bootstrap = value["code"]
        .as_str()
        .and_then(|code| hub_core::friend_invite::FriendInvite::parse(code).ok())
        .and_then(|invite| invite.discovery().ok())
        .and_then(|discovery| discovery.ext.mailbox?.bootstrap.decode().ok());
    bootstrap.is_some_and(|bootstrap| {
        bootstrap.entries.len() == sources.len()
            && sources.iter().all(|source| {
                bootstrap.entries.as_slice().iter().any(|entry| {
                    entry
                        .decode()
                        .is_ok_and(|entry| json!(entry.store_id) == source["storeId"])
                })
            })
    })
}
