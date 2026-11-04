//! Read-only coverage observations, excluded from normal desktop/mobile builds.
use super::DesktopState;
use serde_json::{Value, json};
pub fn mailbox_state(state: &DesktopState) -> Result<Value, String> {
    let store = state.app.store();
    let identity = store
        .local_identity()
        .map_err(|e| e.to_string())?
        .ok_or("account missing")?;
    let repo = store.mailbox();
    let owner = repo
        .current_control_image(identity.account_id())
        .map_err(|e| e.to_string())?;
    let mut sources = Vec::new();
    if let Some(owner) = &owner {
        for route in owner
            .row()
            .own_authority
            .decode()
            .map_err(|e| e.to_string())?
            .routes
            .as_slice()
        {
            let route = route.decode().map_err(|e| e.to_string())?;
            let id = route.store.decode().map_err(|e| e.to_string())?.store_id;
            let control = repo
                .store_control(identity.account_id(), id)
                .map_err(|e| e.to_string())?;
            sources.push(json!({"storeId":super::encode_id(id.as_bytes()),
                "published":route.record_id != [0;32], "ready":control.is_some_and(|c| c.ready)}));
        }
    }
    let certificate = repo
        .preferred_device_certificate(identity.account_id(), identity.device_id())
        .map_err(|e| e.to_string())?
        .is_some();
    let mut owned = Vec::new();
    for id in repo
        .owned_store_headers(identity.account_id())
        .map_err(|e| e.to_string())?
        .stores
    {
        let roster = repo
            .store_control(identity.account_id(), id)
            .map_err(|e| e.to_string())?
            .ok_or("missing roster")?
            .roster
            .decode()
            .map_err(|e| e.to_string())?;
        owned.push(json!({"storeId":super::encode_id(id.as_bytes()),"closed":roster.ext.closed==Some(true),
            "finalRead":repo.closed_mailbox_read(identity.account_id(),identity.device_id(),id,roster.revision).map_err(|e|e.to_string())?}));
    }
    let generation = owner
        .as_ref()
        .map_or(0, |owner| owner.row().authority_epoch);
    let (total, staged, stored) = repo
        .mailbox_update_progress(identity.account_id(), generation)
        .map_err(|e| e.to_string())?;
    Ok(
        json!({"owner":owner.is_some(), "certificate":certificate, "sources":sources,"owned":owned,
        "generation":generation,"updates":{"total":total,"staged":staged,"stored":stored}}),
    )
}
/// Author a genuinely expired signed request through the normal author at fixture time.
/// No stored signatures, deadlines or authentication results are rewritten.
pub async fn expired_request(state: &DesktopState, code: &str) -> Result<Value, String> {
    let invite = hub_core::friend_invite::FriendInvite::parse(code).map_err(|e| e.to_string())?;
    let now = hub_core::time::unix_now_ms_saturating();
    let created = now
        .checked_sub(hub_crypto::mailbox::REQUEST_LIFETIME_MS + 1)
        .ok_or("fixture clock too early")?;
    let name = hub_core::friend::FriendDisplayName::new("expiry fixture".to_owned())
        .map_err(|e| e.to_string())?;
    let result = state
        .network
        .lock()
        .await
        .request_friend_invite(state.app.clone(), invite, name, None, created)
        .await
        .map_err(|e| format!("{e:?}"))?;
    Ok(
        json!({"requestId":super::encode_id(result.delivery.request_id.as_bytes()),
        "createdAtMs":created, "expiredAtMs":created + hub_crypto::mailbox::REQUEST_LIFETIME_MS}),
    )
}

pub fn network_start_fault(state: &DesktopState, arm: bool) -> Result<Value, String> {
    let account = state
        .app
        .store()
        .local_identity()
        .map_err(|e| e.to_string())?
        .ok_or("account missing")?
        .account_id();
    if arm {
        hub_app::swarm_hooks::arm_network_start_failure(account);
    }
    Ok(json!({"attempts":hub_app::swarm_hooks::network_start_attempts(account)}))
}

pub fn sibling_wake_fixture(state: &DesktopState, space: Option<String>) -> Result<Value, String> {
    if let Some(space) = space {
        let account = state
            .app
            .store()
            .local_identity()
            .map_err(|e| e.to_string())?
            .ok_or("account missing")?
            .account_id();
        state.sibling_wake_interests(
            crate::background_notify::WakeInterests {
                account_id: super::encode_id(account.as_bytes()),
                enabled: true,
                all_spaces: vec![space],
                channels: vec![],
                muted: vec![],
            },
            true,
        )?;
    }
    Ok(json!({"ready":state.app.swarm_sibling_wake_ready()}))
}

#[cfg(test)]
mod tests {
    #[test]
    fn mailbox_hooks_require_swarm_feature() {
        assert!(
            include_str!("../state.rs")
                .replace("\r\n", "\n")
                .contains("#[cfg(feature = \"swarm-hooks\")]\npub(crate) mod swarm_mailbox;")
        );
    }
}
