use super::{
    DesktopState, DesktopStateError, encode_id, now_ms,
    settings_file::{read_settings_file, write_settings_file},
};
use hub_app::push_registration::{
    PushDefaultReason, PushNetwork, PushRegistration, PushSettingsStorage, PushSnapshot, PushState,
    PushWakeOutcome,
};
use hub_core::{
    bounded::BoundedBytes,
    push::{
        PushEnvironment, PushPlatform, PushRegistrationPlain, PushRegistrationPlainExt,
        PushWakeClass,
    },
    wire::WireVersion,
};
use serde::Serialize;
use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError, atomic::Ordering},
    time::Duration,
};
use tokio::sync::watch;

struct SettingsFile(PathBuf);
impl PushSettingsStorage for SettingsFile {
    fn load(&self) -> io::Result<Option<Vec<u8>>> {
        read_settings_file(&self.0).map_err(io::Error::other)
    }
    fn save(&self, bytes: &[u8]) -> io::Result<()> {
        write_settings_file(&self.0, &bytes)
    }
}

pub(super) struct DesktopPushSettings {
    registration: Option<Arc<PushRegistration>>,
    network_changed: watch::Sender<()>,
    task: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
}
impl DesktopPushSettings {
    pub(super) fn open(data_dir: &Path, privacy: bool) -> Self {
        let registration = PushRegistration::open(
            Arc::new(SettingsFile(data_dir.join("push-settings.json"))),
            cfg!(any(target_os = "android", target_os = "ios")),
            privacy,
            // iOS cold wakes retain saved delivery until the WebView supplies its policy.
            (!cfg!(target_os = "ios")).then_some(true),
        );
        if let Err(error) = &registration {
            tracing::warn!(%error, "push settings could not be opened");
        }
        Self {
            registration: registration.ok().map(Arc::new),
            network_changed: watch::channel(()).0,
            task: Mutex::new(None),
        }
    }
    pub(super) fn network_changed(&self) {
        self.network_changed.send_replace(());
    }
    pub(super) fn stop(&self) {
        if let Some(task) = self
            .task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            task.abort();
        }
    }
}
impl DesktopState {
    pub(crate) fn sibling_wake_interests(
        &self,
        crate::background_notify::WakeInterests {
            account_id,
            enabled,
            all_spaces,
            channels,
            muted,
        }: crate::background_notify::WakeInterests,
        notifications_allowed: bool,
    ) -> Result<(), String> {
        let account =
            super::parse_account_id(&account_id).map_err(|_| "invalid_wake_selector".to_owned())?;
        if self
            .app
            .store()
            .local_identity()
            .map_err(|e| e.to_string())?
            .is_none_or(|id| id.account_id() != account)
        {
            return Err("account_mismatch".into());
        }
        let channels = channels
            .into_iter()
            .map(|(room, channel, all)| {
                Ok(hub_core::sibling_wake::WakeChannel {
                    room: super::attachment_selections::parse_room_id(&room)
                        .map_err(|_| "invalid_wake_selector".to_owned())?,
                    channel: super::attachment_selections::parse_channel_id(&channel)
                        .map_err(|_| "invalid_wake_selector".to_owned())?,
                    all,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let muted = muted
            .into_iter()
            .map(|room| {
                super::attachment_selections::parse_room_id(&room)
                    .map_err(|_| "invalid_wake_selector".to_owned())
            })
            .collect::<Result<Vec<_>, _>>()?;
        let all_spaces = all_spaces
            .into_iter()
            .map(|room| {
                super::attachment_selections::parse_room_id(&room)
                    .map_err(|_| "invalid_wake_selector".to_owned())
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.app
            .set_sibling_wake_space_interests(account, enabled, all_spaces, channels, muted)
            .map_err(str::to_owned)?;
        if cfg!(target_os = "ios") {
            self.push_registration()
                .map_err(|_| "push_notification_policy_unavailable".to_owned())?
                .set_notifications_allowed(notifications_allowed)
                .map_err(|_| "push_notification_policy_unavailable".to_owned())?;
        }
        Ok(())
    }
}

impl Drop for DesktopPushSettings {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PushSettingsResponse {
    enabled: bool,
    explicit: Option<bool>,
    default_reason: &'static str,
    state: &'static str,
    reason: Option<&'static str>,
    attempts: Option<u8>,
    revision: u64,
}
impl From<PushSnapshot> for PushSettingsResponse {
    fn from(value: PushSnapshot) -> Self {
        let (state, reason, attempts) = match value.state {
            PushState::Off => ("off", None, None),
            PushState::Pending => ("pending", None, None),
            PushState::Registered => ("registered", None, None),
            PushState::Unsupported(reason) => ("unsupported", Some(reason.reason()), None),
            PushState::Failed(attempts) => ("failed", None, Some(attempts)),
        };
        Self {
            enabled: value.enabled,
            explicit: value.explicit,
            revision: value.revision,
            state,
            reason,
            attempts,
            default_reason: match value.default_reason {
                PushDefaultReason::Desktop => "desktop",
                PushDefaultReason::Privacy => "privacy",
                PushDefaultReason::None => "none",
            },
        }
    }
}

impl PushSettingsResponse {
    pub(crate) const fn state_name(&self) -> &'static str {
        self.state
    }
    pub(crate) const fn reason_name(&self) -> Option<&'static str> {
        self.reason
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PushIncomingCall {
    pub(crate) call_id: String,
    peer_account_id: String,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PushWakeResponse {
    fetched_items: u32,
    pub(crate) incoming_call: Option<PushIncomingCall>,
    timed_out: bool,
    /// The app password seals the keys: nothing could be fetched or shown.
    keys_sealed: bool,
}
impl PushWakeResponse {
    /// M8: whether the wake did its work, so the native side shows no fallback notice. A wake
    /// that found the keys sealed or ran out of time did not, and the cold notice must stand in.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub(crate) const fn handled(&self) -> bool {
        !self.timed_out && !self.keys_sealed
    }
}
impl From<PushWakeOutcome> for PushWakeResponse {
    fn from(value: PushWakeOutcome) -> Self {
        Self {
            fetched_items: value.fetched_items,
            timed_out: value.timed_out,
            keys_sealed: false,
            incoming_call: value.incoming_call.map(|call| PushIncomingCall {
                call_id: encode_id(call.call_id.as_bytes()),
                peer_account_id: encode_id(call.peer_account_id.as_bytes()),
            }),
        }
    }
}

impl DesktopState {
    pub(crate) fn push_registration(&self) -> Result<Arc<PushRegistration>, DesktopStateError> {
        self.push_settings
            .registration
            .clone()
            .ok_or(DesktopStateError::PushSettingsUnavailable)
    }
    pub fn push_settings_get(&self) -> Result<PushSettingsResponse, DesktopStateError> {
        Ok(self.push_registration()?.snapshot().into())
    }
    pub fn push_settings_set(
        &self,
        enabled: bool,
    ) -> Result<PushSettingsResponse, DesktopStateError> {
        self.push_registration()?
            .set_choice(enabled)
            .map(Into::into)
            .map_err(|error| {
                tracing::warn!(%error, "push preference was not saved");
                DesktopStateError::PushSettingsUnavailable
            })
    }
    pub fn push_token_updated(
        &self,
        platform: u8,
        environment: u8,
        token: Vec<u8>,
        voip_token: Option<Vec<u8>>,
    ) -> Result<PushSettingsResponse, DesktopStateError> {
        let platform = match platform {
            1 => PushPlatform::APNS,
            2 => PushPlatform::FCM,
            _ => return Err(DesktopStateError::InvalidPushToken),
        };
        let environment = match environment {
            1 => PushEnvironment::PRODUCTION,
            2 => PushEnvironment::SANDBOX,
            _ => return Err(DesktopStateError::InvalidPushToken),
        };
        let tokens = PushRegistrationPlain {
            version: WireVersion::new(),
            platform,
            environment,
            token: BoundedBytes::new(token).map_err(|_| DesktopStateError::InvalidPushToken)?,
            voip_token: voip_token
                .map(BoundedBytes::new)
                .transpose()
                .map_err(|_| DesktopStateError::InvalidPushToken)?,
            created_at_ms: now_ms()?,
            ext: PushRegistrationPlainExt::default(),
        };
        tokens
            .validate_shape()
            .map_err(|_| DesktopStateError::InvalidPushToken)?;
        // Never the token itself: only that one arrived, for the owner's log export (m12).
        tracing::info!(
            platform = if platform == PushPlatform::APNS {
                "apns"
            } else {
                "fcm"
            },
            voip = tokens.voip_token.is_some(),
            "push: device token received"
        );
        self.push_registration()?
            .token_updated(tokens)
            .map(Into::into)
            .map_err(|_| DesktopStateError::PushSettingsUnavailable)
    }
    pub(crate) async fn push_network_context(&self) -> (u64, bool, Option<PushNetwork>) {
        let network = self.network.lock().await;
        (
            self.network_generation_value.load(Ordering::Acquire),
            self.connection_privacy.is_private(),
            (!self.shutting_down.load(Ordering::Acquire))
                .then(|| network.push_network())
                .flatten(),
        )
    }
    pub(crate) fn start_push_registration(&self, app: tauri::AppHandle) {
        if !cfg!(any(target_os = "android", target_os = "ios")) {
            return;
        }
        let Ok(registration) = self.push_registration() else {
            return;
        };
        let mut task = self
            .push_settings
            .task
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if task.is_some() {
            return;
        }
        let changes = self.push_settings.network_changed.subscribe();
        *task = Some(tauri::async_runtime::spawn(crate::push_commands::run(
            app,
            registration,
            changes,
        )));
    }
    pub async fn handle_push_wake(
        &self,
        class: PushWakeClass,
        budget: Duration,
    ) -> PushWakeResponse {
        if !cfg!(any(target_os = "android", target_os = "ios")) {
            return PushWakeOutcome::default().into();
        }
        tracing::info!(
            class = if class == PushWakeClass::CALL {
                "call"
            } else {
                "message"
            },
            "push: woken by a push"
        );
        if self.app_password_keys_sealed() {
            tracing::info!("push: wake left to the cold notice, the keys are sealed");
            return PushWakeResponse {
                keys_sealed: true,
                ..PushWakeOutcome::default().into()
            };
        }
        let mut changed = self.push_settings.network_changed.subscribe();
        let deadline = tokio::time::Instant::now() + budget;
        let outcome = tokio::time::timeout_at(deadline, async {
            loop {
                changed.borrow_and_update();
                let (generation, _, context) = self.push_network_context().await;
                if let Some(context) = context {
                    let outcome = context
                        .handle_push_wake(
                            class,
                            deadline.saturating_duration_since(tokio::time::Instant::now()),
                        )
                        .await;
                    return if self.network_generation_is_current(generation) {
                        outcome
                    } else {
                        PushWakeOutcome::default()
                    };
                }
                if self.shutting_down.load(Ordering::Acquire) || changed.changed().await.is_err() {
                    return PushWakeOutcome::default();
                }
            }
        })
        .await
        .unwrap_or(PushWakeOutcome {
            timed_out: true,
            ..PushWakeOutcome::default()
        });
        tracing::info!(
            fetched = outcome.fetched_items,
            timed_out = outcome.timed_out,
            incoming_call = outcome.incoming_call.is_some(),
            "push: wake handled, mailbox fetched"
        );
        outcome.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_app::push_registration::PushRecord;
    #[test]
    fn existing_settings_file_round_trips_push_state_without_store_tables() {
        let dir = tempfile::tempdir().unwrap();
        let storage = SettingsFile(dir.path().join("push-settings.json"));
        let saved = PushRecord {
            push_choice: Some(false),
            unregister_pending: true,
            ..PushRecord::default()
        };
        storage.save(&saved.encode().unwrap()).unwrap();
        let loaded = PushRecord::decode(&storage.load().unwrap().unwrap()).unwrap();
        assert_eq!(loaded.push_choice, Some(false));
        assert!(loaded.unregister_pending);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
    #[test]
    fn a_wake_is_handled_only_when_it_ran_with_open_keys_and_in_time() {
        let done = PushWakeResponse::from(PushWakeOutcome::default());
        assert!(done.handled());
        let late = PushWakeResponse::from(PushWakeOutcome {
            timed_out: true,
            ..PushWakeOutcome::default()
        });
        assert!(!late.handled());
        let sealed = PushWakeResponse {
            keys_sealed: true,
            ..PushWakeOutcome::default().into()
        };
        assert!(!sealed.handled());
    }
    #[test]
    fn desktop_snapshot_is_unsupported_without_exposing_tokens() {
        let dir = tempfile::tempdir().unwrap();
        let settings = DesktopPushSettings::open(dir.path(), false);
        let snapshot = settings.registration.as_ref().unwrap().snapshot();
        let value = serde_json::to_value(PushSettingsResponse::from(snapshot)).unwrap();
        assert_eq!(value["state"], "unsupported");
        assert_eq!(value["reason"], "no native push");
        assert!(value.get("platformTokens").is_none());
    }
}
