//! Test-only adapters. The parent module declaration is gated by `swarm-hooks`.
use super::DesktopState;
use hub_store::mailbox::receipt_intent::ReceiptPreference;

/// Uses the real policy repository; returns the previous choice for cleanup.
pub fn receipt_preference(state: &DesktopState, enabled: Option<bool>) -> Result<bool, String> {
    let store = state.app.store();
    let account = store
        .local_identity()
        .map_err(|e| e.to_string())?
        .ok_or("account missing")?
        .account_id();
    let repo = store.mailbox();
    let previous = repo
        .receipt_preference(account)
        .map_err(|e| e.to_string())?
        == ReceiptPreference::Enabled;
    if let Some(enabled) = enabled {
        repo.set_receipt_preference(
            account,
            if enabled {
                ReceiptPreference::Enabled
            } else {
                ReceiptPreference::Disabled
            },
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(previous)
}

/// Test-only targeted session demand, without copying the hidden-Space policy.
pub async fn ensure_space_session(
    state: &DesktopState,
    room: String,
    peer: String,
) -> Result<bool, String> {
    let room = super::scoped_spaces::parse_scoped_room_id(&room).map_err(|e| e.to_string())?;
    let peer = super::parse_account_id(&peer).map_err(|e| e.to_string())?;
    let sessions = state
        .network
        .lock()
        .await
        .scoped_sessions(
            state.app.clone(),
            hub_app::AccountNetworkSupervisorError::Stopped,
        )
        .await
        .map_err(|e| e.to_string())?;
    Ok(sessions.swarm_ensure_session(room, peer).await)
}

#[cfg(test)]
mod tests {
    #[test]
    fn adapters_are_in_feature_gated_modules() {
        let state = include_str!("../state.rs");
        assert!(
            state
                .lines()
                .collect::<Vec<_>>()
                .windows(2)
                .any(|lines| lines
                    == [
                        r#"#[cfg(feature = "swarm-hooks")]"#,
                        "pub(crate) mod swarm_coverage;"
                    ])
        );
        let root = include_str!("../lib.rs");
        assert!(
            root.lines()
                .collect::<Vec<_>>()
                .windows(3)
                .any(|lines| lines
                    == [
                        r#"#[cfg(feature = "swarm-hooks")]"#,
                        "#[doc(hidden)]",
                        "pub mod swarm_hooks;"
                    ])
        );
    }
}

/// Read-only view of the actual relay plan, not a reimplementation of trust policy.
pub fn effective_space_relays(state: &DesktopState) -> Result<Vec<String>, String> {
    hub_app::swarm_hooks::effective_space_relays(
        &state.app,
        &state.relay_settings.choice(),
        state.connection_privacy.mode(),
    )
}
