//! Native agents install a NativePushAdapter when their platform plugin is available.
//! Builds without it return Unsupported("no native push") without requesting tokens.
use crate::account_host::Active;
use crate::{
    command_error::CommandError,
    state::{DesktopStateError, PushSettingsResponse, PushWakeResponse},
};
use hub_app::push_registration::{
    LastPushRegistration, PushAttemptError, PushFuture, PushHost, PushRegistration, PushSnapshot,
    PushUnsupported,
};
use hub_core::push::{PushRegistrationPlain, PushWakeClass};
use std::{sync::Arc, time::Duration};
use tauri::{AppHandle, Manager};

/// Install before start_services. Enable must report permission failure or request a fresh
/// token callback, and a late native answer as `Retry`; APNs/PushKit tokens are raw bytes, and
/// FCM tokens are UTF-8 bytes.
/// Enable/disable futures are serialized so a late disable cannot delete a new enable.
pub trait NativePushProvider: Send + Sync {
    fn enable(&self) -> PushFuture<'_, Result<(), PushAttemptError>>;
    fn disable(&self) -> PushFuture<'_, Result<(), PushUnsupported>>;
}
pub struct NativePushAdapter(pub Arc<dyn NativePushProvider>);
fn native_available(app: &AppHandle) -> bool {
    cfg!(any(target_os = "android", target_os = "ios"))
        && app.try_state::<NativePushAdapter>().is_some()
}
pub async fn push_native_enable(app: &AppHandle) -> Result<(), PushAttemptError> {
    if !native_available(app) {
        return Err(PushAttemptError::Unsupported(PushUnsupported::NoNativePush));
    }
    let result = app.state::<NativePushAdapter>().0.enable().await;
    match result {
        Ok(()) => tracing::info!("push: native push enabled, token requested"),
        Err(PushAttemptError::Unsupported(reason)) => {
            tracing::warn!(reason = reason.reason(), "push: native push unavailable")
        }
        Err(PushAttemptError::Retry) => {
            tracing::info!("push: native push answered late; will retry")
        }
    }
    result
}
pub async fn push_native_disable(app: &AppHandle) -> Result<(), PushUnsupported> {
    if !native_available(app) {
        return Err(PushUnsupported::NoNativePush);
    }
    app.state::<NativePushAdapter>().0.disable().await
}

/// Turns the device registration off only when no slot still has push on:
/// an inactive account keeps the shared token and the native "on" flag.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) async fn disable_native_push(app: &AppHandle) {
    const NATIVE_PUSH_WIPE: Duration = Duration::from_secs(5);
    if let Some(adapter) = app.try_state::<NativePushAdapter>() {
        let provider = Arc::clone(&adapter.0);
        if !matches!(
            tokio::time::timeout(NATIVE_PUSH_WIPE, provider.disable()).await,
            Ok(Ok(()))
        ) {
            tracing::warn!("push: the native registration could not be turned off");
        }
    }
    #[cfg(target_os = "android")]
    crate::android_push::forget_native().await;
}
/// Drops the delivered OS notifications of the account that is being left.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) fn clear_delivered_notifications() {
    #[cfg(target_os = "android")]
    crate::android_push::clear_delivered();
    #[cfg(target_os = "ios")]
    crate::ios_push::clear_delivered();
}

struct Host {
    app: AppHandle,
    state: Arc<crate::state::DesktopState>,
    slot: crate::account_slots::SlotId,
}
impl PushHost for Host {
    fn native_enable(&self) -> PushFuture<'_, Result<(), PushAttemptError>> {
        Box::pin(push_native_enable(&self.app))
    }
    fn native_disable(&self) -> PushFuture<'_, Result<(), PushUnsupported>> {
        Box::pin(async move {
            // The registry, not the current phase, decides: during a swap no runtime is
            // current, but another slot's push choice still needs the shared device token.
            if let Some(host) = self.app.try_state::<crate::account_host::AccountHost>()
                && host.another_slot_has_push(&self.slot)
            {
                // Another slot still needs the shared device token.
                return Ok(());
            }
            push_native_disable(&self.app).await
        })
    }
    fn register(
        &self,
        tokens: Option<PushRegistrationPlain>,
        issued_at_ms: u64,
    ) -> PushFuture<'_, Result<Option<LastPushRegistration>, PushAttemptError>> {
        Box::pin(async move {
            let clearing = tokens.is_none();
            let state = Arc::clone(&self.state);
            let result = tokio::time::timeout(Duration::from_secs(30), async {
                let (generation, _, context) = state.push_network_context().await;
                let context = context.ok_or(PushAttemptError::Retry)?;
                let selection = context.registration_selection().await?;
                let result = context.register(tokens, issued_at_ms).await;
                let (current, _, next) = state.push_network_context().await;
                let next = next.ok_or(PushAttemptError::Retry)?;
                if generation != current || selection != next.registration_selection().await? {
                    Err(PushAttemptError::Retry)
                } else {
                    result
                }
            })
            .await
            .unwrap_or(Err(PushAttemptError::Retry));
            match &result {
                Ok(Some(_)) => tracing::info!("push: mailbox accepted this device's push token"),
                Ok(None) => tracing::info!("push: mailbox cleared this device's push token"),
                Err(PushAttemptError::Unsupported(reason)) => tracing::warn!(
                    reason = reason.reason(),
                    clearing,
                    "push: mailbox registration is unsupported"
                ),
                Err(PushAttemptError::Retry) => {
                    tracing::warn!(clearing, "push: mailbox registration failed; will retry")
                }
            }
            result
        })
    }
    fn changed(&self, snapshot: PushSnapshot) {
        let response = PushSettingsResponse::from(snapshot);
        tracing::info!(
            enabled = snapshot.enabled,
            state = response.state_name(),
            reason = response.reason_name().unwrap_or("-"),
            "push: registration state"
        );
        #[cfg(target_os = "android")]
        if !snapshot.enabled {
            crate::crash_capture::spawn_logged(crate::android_push::suspend_delivery());
        }
        crate::account_events::emit_account(
            &self.app,
            self.state.event_session_id(),
            "push-settings-changed",
            &response,
        );
    }
}

pub(crate) async fn run(
    app: AppHandle,
    state: Arc<crate::state::DesktopState>,
    slot: crate::account_slots::SlotId,
    registration: Arc<PushRegistration>,
    mut changes: tokio::sync::watch::Receiver<()>,
) {
    let (mut generation, mut privacy, mut context) = state.push_network_context().await;
    // Nothing registers before this device runs an account (owner, 2026-10-25): the native
    // enable asks for notifications, and the first launch asks for them in onboarding's
    // permissions step, not over its first screen.
    while context.is_none() {
        if changes.changed().await.is_err() {
            return;
        }
        (generation, privacy, context) = state.push_network_context().await;
    }
    let selection = context
        .as_ref()
        .expect("running account context")
        .registration_selection()
        .await
        .ok()
        .flatten();
    let mut previous = (generation, privacy, context.is_some(), selection);
    let mut account_changes = state.subscribe_state_invalidations();
    if let Err(error) = registration.start(privacy, native_available(&app)) {
        tracing::warn!(%error, "push registration could not start");
        return;
    }
    let host = Host {
        app: app.clone(),
        state: Arc::clone(&state),
        slot,
    };
    let result = tokio::select! {
        result = registration.run(&host) => result,
        result = async {
            loop {
                tokio::select! {
                    changed = changes.changed() => { if changed.is_err() { break; } },
                    changed = account_changes.recv() => {
                        match changed {
                            Ok(change) if change.scopes.as_slice().iter().any(|scope|
                                matches!(scope, hub_app::StateInvalidationScope::AccountProjection | hub_app::StateInvalidationScope::NetworkRoutes)) => {},
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {},
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                            _ => continue,
                        }
                    }
                }
                let (generation, privacy, context) = state.push_network_context().await;
                let selection = match context.as_ref() {
                    Some(context) => context.registration_selection().await.unwrap_or(previous.3),
                    None => None,
                };
                let next = (generation, privacy, context.is_some(), selection);
                if next != previous { registration.network_changed(privacy)?; previous = next; }
            }
            Ok::<_, std::io::Error>(())
        } => result,
    };
    if let Err(error) = result {
        tracing::warn!(%error, "push registration stopped after a settings error");
    }
}

#[tauri::command]
pub(crate) async fn push_settings_get(state: Active) -> Result<PushSettingsResponse, CommandError> {
    state.push_settings_get().map_err(Into::into)
}
#[tauri::command]
pub(crate) async fn push_settings_set(
    enabled: bool,
    app: tauri::AppHandle,
    state: Active,
) -> Result<PushSettingsResponse, CommandError> {
    let result = state
        .push_settings_set(enabled)
        .map_err(CommandError::from)?;
    let host = app.state::<crate::account_host::AccountHost>();
    let slot = state.runtime().slot().clone();
    host.set_push_enabled(&slot, result.enabled())?;
    #[cfg(target_os = "android")]
    if !enabled {
        crate::android_push::suspend_delivery().await;
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    if !host.any_push_on() {
        disable_native_push(&app).await;
    }
    Ok(result)
}
#[tauri::command]
pub(crate) async fn push_token_updated(
    platform: u8,
    environment: u8,
    token: Vec<u8>,
    voip_token: Option<Vec<u8>>,
    app: AppHandle,
    state: Active,
) -> Result<PushSettingsResponse, CommandError> {
    if !native_available(&app) {
        return state.push_settings_get().map_err(Into::into);
    }
    // Only the host knows which slot this page belongs to, so its route is the one a wake can
    // carry, even if a swap starts between the token and the route lookup.
    let slot = state.runtime().slot().clone();
    let route = app
        .try_state::<crate::account_host::AccountHost>()
        .and_then(|host| host.push_route(&slot));
    state
        .push_token_updated(platform, environment, token, voip_token, route)
        .map_err(Into::into)
}
#[tauri::command]
pub(crate) async fn push_wake(
    class: u8,
    tag: Option<String>,
    app: AppHandle,
    state: Active,
) -> Result<PushWakeResponse, CommandError> {
    let class = match class {
        1 => PushWakeClass::MESSAGE,
        2 => PushWakeClass::CALL,
        _ => return Err(DesktopStateError::InvalidPushToken.into()),
    };
    let route = app
        .state::<crate::account_host::AccountHost>()
        .route_wake(tag.as_deref());
    crate::account_host::announce_push_wake(&app, &route);
    match route {
        crate::account_host::WakeRoute::Handled => {}
        crate::account_host::WakeRoute::Dropped => {
            return Ok(hub_app::push_registration::PushWakeOutcome::default().into());
        }
        crate::account_host::WakeRoute::ColdNotice
        | crate::account_host::WakeRoute::Routed { .. } => {
            return Ok(hub_app::push_registration::PushWakeOutcome {
                timed_out: true,
                ..Default::default()
            }
            .into());
        }
    }
    let budget = if cfg!(target_os = "ios") && class == PushWakeClass::CALL {
        25
    } else if cfg!(target_os = "ios") {
        10
    } else {
        20
    };
    Ok(state
        .handle_push_wake(class, Duration::from_secs(budget))
        .await)
}
