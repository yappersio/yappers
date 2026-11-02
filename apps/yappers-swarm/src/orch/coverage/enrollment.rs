use super::friends::wait_contact;
use super::{call, poll};
use crate::mailbox::coverage::Stores;
use crate::orch::exec::Exec;
use serde_json::{Value, json};

pub(super) async fn ready(exec: &Exec, device: &str, count: usize) -> Result<Value, String> {
    poll(exec, device, "coverage_mailbox_state", json!({}), |v| {
        v["certificate"] == true
            && v["sources"].as_array().is_some_and(|sources| {
                sources.len() == count && sources.iter().all(|s| s["published"] == true)
            })
    })
    .await
}

pub(super) async fn late_store(exec: &Exec, stores: &mut Stores) -> Result<(), String> {
    let a = &exec.plan.accounts[0];
    let b = &exec.plan.accounts[1];
    let aid = exec.real_account(&a.id).ok_or("sender missing")?;
    let bid = exec.real_account(&b.id).ok_or("recipient missing")?;
    ready(exec, &a.devices[0], 1).await?;
    ready(exec, &b.devices[0], 1).await?;
    let code = call(exec, &b.devices[0], "friend_code", json!({"kind":"invite"})).await?;
    call(
        exec,
        &a.devices[0],
        "request_friend",
        json!({"kind":"invite", "code":code["code"],
        "displayName":a.display_name, "expectedAccountId":bid}),
    )
    .await?;
    wait_contact(exec, &b.devices[0], &aid, "pending").await?;
    stores.up(1).await?;
    ready(exec, &a.devices[0], 2).await?;
    call(exec, &b.devices[0], "accept_friend", json!({"peer":aid})).await?;
    wait_contact(exec, &a.devices[0], &bid, "accepted").await?;
    wait_contact(exec, &b.devices[0], &aid, "accepted").await
}
