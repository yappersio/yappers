use super::{
    DesktopState, DesktopStateError, encode_id, now_ms,
    settings_file::{SettingsFileError, read_settings_file, write_settings_file},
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
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use tokio::sync::watch;

struct SettingsFile(PathBuf);
impl PushSettingsStorage for SettingsFile {
    fn load(&self) -> io::Result<Option<Vec<u8>>> {
        // Never-brick D02: a damaged envelope reads as a record that does not decode, so it
        // opens as a damaged record (push off, unregister owed) and the next save replaces it;
        // a newer app's file stays refused.
        match read_settings_file(&self.0) {
            Ok(bytes) => Ok(bytes),
            Err(SettingsFileError::Parse(error)) => {
                tracing::warn!(%error, "push settings file is damaged");
                Ok(Some(Vec::new()))
            }
            Err(error @ SettingsFileError::NeedsNewerApp { .. }) => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                error.to_string(),
            )),
            Err(SettingsFileError::Io(error)) => Err(error),
        }
    }
    fn save(&self, bytes: &[u8]) -> io::Result<()> {
        write_settings_file(&self.0, &bytes)
    }
}

pub(super) struct DesktopPushSettings {
    registration: Option<Arc<PushRegistration>>,
    network_changed: watch::Sender<()>,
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
        }
    }
    pub(super) fn network_changed(&self) {
        self.network_changed.send_replace(());
    }
}
impl DesktopState {
    #[cfg(feature = "gui")]
    pub(crate) fn background_policy_account_matches(&self, account: &str) -> bool {
        super::parse_account_id(account)
            .ok()
            .is_some_and(|account| self.background_notice_identity(account).is_some())
    }

    pub(crate) fn sibling_wake_interests(
        &self,
        interests: crate::background_notify::WakeInterests,
        notifications_allowed: bool,
    ) -> Result<(), String> {
        self.apply_sibling_wake_interests(
            interests,
            cfg!(target_os = "ios").then_some(notifications_allowed),
        )
        .map_err(|error| {
            tracing::warn!(%error, "sibling wake interests were not updated");
            "background_policy_publication_failed".to_owned()
        })
    }

    fn apply_sibling_wake_interests(
        &self,
        crate::background_notify::WakeInterests {
            account_id,
            enabled,
            all_spaces,
            channels,
            muted,
        }: crate::background_notify::WakeInterests,
        notifications_allowed: Option<bool>,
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
        if let Some(notifications_allowed) = notifications_allowed {
            self.push_registration()
                .map_err(|_| "push_notification_policy_unavailable".to_owned())?
                .set_notifications_allowed(notifications_allowed)
                .map_err(|_| "push_notification_policy_unavailable".to_owned())?;
        }
        Ok(())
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
impl PushSettingsResponse {
    /// Whether this account's push is on after the change.
    pub(crate) const fn enabled(&self) -> bool {
        self.enabled
    }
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
    /// The call this wake watched was answered on another device before it rang here.
    answered_elsewhere: bool,
    /// The call this wake watched was cancelled before it rang here.
    cancelled: bool,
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
    /// Whether a call this wake watched ended without ringing here, so native call UI must end.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub(crate) const fn call_ended_elsewhere(&self) -> bool {
        self.answered_elsewhere || self.cancelled
    }
}
fn elapsed_ms(started: tokio::time::Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}
impl From<PushWakeOutcome> for PushWakeResponse {
    fn from(value: PushWakeOutcome) -> Self {
        Self {
            fetched_items: value.fetched_items,
            timed_out: value.timed_out,
            answered_elsewhere: value.answered_elsewhere,
            cancelled: value.cancelled,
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
        route: Option<[u8; 8]>,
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
            created_at_ms: now_ms(),
            ext: PushRegistrationPlainExt {
                route_key: route.map(hub_core::push::push_route_key),
                ..Default::default()
            },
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
    #[cfg(feature = "gui")]
    pub(crate) fn start_push_registration(
        &self,
        app: tauri::AppHandle,
        runtime: &std::sync::Arc<crate::account_host::AccountRuntime>,
    ) {
        if !cfg!(any(target_os = "android", target_os = "ios")) {
            return;
        }
        let Ok(registration) = self.push_registration() else {
            return;
        };
        let changes = self.push_settings.network_changed.subscribe();
        runtime.spawn(
            "push-registration",
            crate::push_commands::run(
                app,
                std::sync::Arc::clone(runtime.state()),
                runtime.slot().clone(),
                registration,
                changes,
            ),
        );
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
            if class == PushWakeClass::CALL {
                let network_ready_ms: Option<u64> = None;
                tracing::info!(
                    network_ready_ms = ?network_ready_ms,
                    "push: call wake ended without a ring"
                );
            }
            return PushWakeResponse {
                keys_sealed: true,
                ..PushWakeOutcome::default().into()
            };
        }
        let started = tokio::time::Instant::now();
        let mut changed = self.push_settings.network_changed.subscribe();
        let deadline = started + budget;
        let mut network_ready_ms = None;
        let outcome = tokio::time::timeout_at(deadline, async {
            loop {
                changed.borrow_and_update();
                let (generation, _, context) = self.push_network_context().await;
                if let Some(context) = context {
                    network_ready_ms.get_or_insert_with(|| elapsed_ms(started));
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
        if class == PushWakeClass::CALL
            && outcome.incoming_call.is_none()
            && network_ready_ms.is_none()
        {
            tracing::info!(
                fetched = outcome.fetched_items,
                timed_out = outcome.timed_out,
                network_ready_ms = ?network_ready_ms,
                "push: call wake ended without a ring"
            );
        }
        tracing::info!(
            class = if class == PushWakeClass::CALL {
                "call"
            } else {
                "message"
            },
            fetched = outcome.fetched_items,
            timed_out = outcome.timed_out,
            incoming_call = outcome.incoming_call.is_some(),
            network_ready_ms = ?network_ready_ms,
            waited_ms = elapsed_ms(started),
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
    fn registration_003_unresolved_all_space_still_enables_ios_push() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = DesktopState::open(Some(dir.path())).unwrap();
        let password = hub_crypto::VaultPassword::new("TEST iOS push policy");
        let account = state
            .app
            .create_account(hub_app::InitialVaultProtector::Password(&password))
            .unwrap()
            .account()
            .identity()
            .account_id();
        // A fresh iOS registration starts off until the WebView supplies its policy.
        let storage = Arc::new(SettingsFile(dir.path().join("push-settings.json")));
        let push = Arc::new(PushRegistration::open(storage, true, false, None).unwrap());
        state.push_settings.registration = Some(Arc::clone(&push));
        let before = push.start(false, true).unwrap();
        assert!(!before.enabled);
        assert_eq!(before.state, PushState::Off);

        let interests = crate::background_notify::WakeInterests {
            account_id: encode_id(account.as_bytes()),
            enabled: true,
            // No genesis or membership has been projected for this Space.
            all_spaces: vec![encode_id(&[7; 32])],
            channels: vec![],
            muted: vec![],
        };
        let result = state.apply_sibling_wake_interests(interests, Some(true));
        let after = push.snapshot();
        assert!(
            after.enabled,
            "push remained off after policy update: {result:?}"
        );
        assert_eq!(after.state, PushState::Pending);
        assert_eq!(after.explicit, before.explicit);
        assert_eq!(result, Ok(()));
    }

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
    /// D02 (never-brick): a damaged `push-settings.json` opens push with the default record
    /// instead of disabling it until Start fresh.
    #[test]
    fn a_damaged_settings_file_keeps_push_available() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("push-settings.json"), b"{ torn").unwrap();
        let push = DesktopPushSettings::open(dir.path(), false);
        assert!(push.registration.is_some(), "push stays available");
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
