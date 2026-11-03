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
    Ok(json!({"owner":owner.is_some(), "certificate":certificate, "sources":sources}))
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
