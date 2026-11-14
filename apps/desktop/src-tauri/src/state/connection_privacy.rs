//! A device choice, deliberately absent from account backups and pairing payloads.
use super::{
    DesktopState, DesktopStateError,
    settings_file::{read_settings_file, write_settings_file},
};
use hub_net::EndpointMode;
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

const FILE: &str = "connection-privacy.json";

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionPrivacy {
    #[default]
    Standard,
    Private,
}

impl ConnectionPrivacy {
    fn endpoint_mode(self) -> EndpointMode {
        match self {
            Self::Standard => EndpointMode::Public,
            Self::Private => EndpointMode::RelayOnly,
        }
    }

    fn link_previews_default(self) -> bool {
        self == Self::Standard
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    connection_privacy: ConnectionPrivacy,
}

pub(super) struct DesktopConnectionPrivacy {
    path: PathBuf,
    choice: Mutex<Option<ConnectionPrivacy>>,
    read_failed: AtomicBool,
    /// Only supplied by the local-only environment override or test/swarm constructor.
    pub(super) mode_override: Option<EndpointMode>,
}

impl DesktopConnectionPrivacy {
    pub(super) fn open(data_dir: &Path) -> Self {
        let path = data_dir.join(FILE);
        let (choice, read_failed) = match read_settings_file::<Saved>(&path) {
            Ok(saved) => (saved.map(|saved| saved.connection_privacy), false),
            Err(error) => {
                tracing::warn!(%error, "connection privacy could not be read; using Private");
                (Some(ConnectionPrivacy::Private), true)
            }
        };
        Self {
            path,
            choice: Mutex::new(choice),
            read_failed: AtomicBool::new(read_failed),
            mode_override: None,
        }
    }

    fn choice(&self) -> ConnectionPrivacy {
        self.choice
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .unwrap_or_default()
    }

    pub(super) fn mode(&self) -> EndpointMode {
        self.mode_override
            .unwrap_or_else(|| self.choice().endpoint_mode())
    }

    pub(super) fn is_private(&self) -> bool {
        self.choice() == ConnectionPrivacy::Private
    }

    /// A salvaged choice through this owner's typed reader; the caller applies it as the
    /// Settings screen does.
    pub(super) fn read_salvaged(&self, from: &Path) -> Option<ConnectionPrivacy> {
        read_settings_file::<Saved>(from)
            .ok()
            .flatten()
            .map(|saved| saved.connection_privacy)
    }

    fn save(&self, choice: ConnectionPrivacy) -> Result<(), DesktopStateError> {
        write_settings_file(
            &self.path,
            &Saved {
                connection_privacy: choice,
            },
        )
        .map_err(|_| DesktopStateError::ConnectionPrivacyUnavailable)?;
        let mut current = self.choice.lock().unwrap_or_else(PoisonError::into_inner);
        *current = Some(choice);
        self.read_failed.store(false, Ordering::Release);
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionPrivacyResponse {
    pub connection_privacy: ConnectionPrivacy,
    pub configured: bool,
    pub read_failed: bool,
    pub applies: bool,
    pub link_previews_default: bool,
}

impl DesktopState {
    pub fn connection_privacy_get(&self) -> ConnectionPrivacyResponse {
        let setting = &self.connection_privacy;
        let choice = setting
            .choice
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let read_failed = setting.read_failed.load(Ordering::Acquire);
        ConnectionPrivacyResponse {
            connection_privacy: choice.unwrap_or_default(),
            configured: choice.is_some() && !read_failed,
            read_failed,
            applies: setting.mode_override.is_none(),
            link_previews_default: choice.unwrap_or_default().link_previews_default(),
        }
    }

    pub async fn connection_privacy_set(
        &self,
        choice: ConnectionPrivacy,
    ) -> Result<ConnectionPrivacyResponse, DesktopStateError> {
        let generation = {
            let _operation = self.operations.write().await;
            if self.shutting_down.load(Ordering::Acquire) {
                return Err(DesktopStateError::ConnectionPrivacyUnavailable);
            }
            self.network_generation_value.load(Ordering::Acquire)
        };
        {
            let _transition = self.network_owner_transition.lock().await;
            if self.shutting_down.load(Ordering::Acquire) {
                return Err(DesktopStateError::ConnectionPrivacyUnavailable);
            }
            let before = self.connection_privacy.mode();
            self.connection_privacy.save(choice)?;
            let mode = self.connection_privacy.mode();
            // Update the default immediately, including an unconfigured/offline network.
            if let Ok(push) = self.push_registration()
                && let Err(error) = push.network_changed(self.connection_privacy.is_private())
            {
                tracing::warn!(%error, "push privacy default could not be updated");
            }
            self.push_settings.network_changed();
            if before == mode {
                return Ok(self.connection_privacy_get());
            }
            self.network.lock().await.set_connection_mode(mode);
            let mut network = self.network.lock().await;
            let was_running = network.is_running();
            let restarted = self
                .restart_network_for_settings(&mut network, generation)
                .await;
            self.push_settings.network_changed();
            if was_running && !restarted {
                return Err(DesktopStateError::ConnectionPrivacyRestart);
            }
            restarted
        };
        Ok(self.connection_privacy_get())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_app::push_registration::effective_push_setting;

    #[test]
    fn connection_privacy_fails_private_and_replaces_the_file_whole() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        assert_eq!(
            DesktopConnectionPrivacy::open(dir.path()).choice(),
            ConnectionPrivacy::Standard
        );
        for bad in [
            "",
            "{",
            "null",
            "{}",
            "{\"connection_privacy\":\"unknown\"}",
            "{\"connection_privacy\":\"private\",\"extra\":1}",
        ] {
            std::fs::write(&path, bad).unwrap();
            assert_eq!(
                DesktopConnectionPrivacy::open(dir.path()).choice(),
                ConnectionPrivacy::Private
            );
            let setting = DesktopConnectionPrivacy::open(dir.path());
            assert_eq!(setting.mode(), EndpointMode::RelayOnly);
            assert!(setting.read_failed.load(Ordering::Acquire));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), bad);
        }
        let setting = DesktopConnectionPrivacy::open(dir.path());
        setting.save(ConnectionPrivacy::Private).unwrap();
        assert_eq!(
            DesktopConnectionPrivacy::open(dir.path()).choice(),
            ConnectionPrivacy::Private
        );
        setting.save(ConnectionPrivacy::Standard).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "{\"connection_privacy\":\"standard\"}"
        );
        assert!(!path.with_extension("json.tmp").exists());
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert_eq!(
            DesktopConnectionPrivacy::open(dir.path()).choice(),
            ConnectionPrivacy::Private
        );
        assert!(
            DesktopConnectionPrivacy::open(dir.path())
                .read_failed
                .load(Ordering::Acquire)
        );
        assert!(setting.save(ConnectionPrivacy::Private).is_err());
        assert_eq!(setting.choice(), ConnectionPrivacy::Standard);
    }

    #[test]
    fn connection_privacy_maps_modes_and_defaults_without_overriding_explicit_push() {
        let dir = tempfile::tempdir().unwrap();
        let mut setting = DesktopConnectionPrivacy::open(dir.path());
        for choice in [ConnectionPrivacy::Standard, ConnectionPrivacy::Private] {
            setting.save(choice).unwrap();
            assert_eq!(setting.mode(), choice.endpoint_mode());
            let private = choice == ConnectionPrivacy::Private;
            assert_eq!(
                effective_push_setting(None, true, setting.is_private()),
                !private
            );
            assert!(effective_push_setting(
                Some(true),
                true,
                setting.is_private()
            ));
            assert!(!effective_push_setting(
                Some(false),
                true,
                setting.is_private()
            ));
            assert!(!effective_push_setting(None, false, setting.is_private()));
            assert_eq!(choice.link_previews_default(), !private);
        }
        for mode in [
            EndpointMode::LocalOnly,
            EndpointMode::RelayOnly,
            EndpointMode::Public,
        ] {
            setting.mode_override = Some(mode);
            for choice in [ConnectionPrivacy::Standard, ConnectionPrivacy::Private] {
                setting.save(choice).unwrap();
                assert_eq!(setting.mode(), mode);
            }
        }
    }

    #[tokio::test]
    async fn connection_privacy_can_be_chosen_before_create_pair_or_restore_and_survives_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(dir.path())).unwrap();
        assert!(!state.connection_privacy_get().configured);
        let response = state
            .connection_privacy_set(ConnectionPrivacy::Private)
            .await
            .unwrap();
        assert!(response.configured);
        assert!(!response.link_previews_default);
        assert!(state.connection_privacy.is_private());
        assert!(state.push_network_context().await.1);
        drop(state);
        let reopened = DesktopState::open(Some(dir.path())).unwrap();
        assert_eq!(
            reopened.connection_privacy_get().connection_privacy,
            ConnectionPrivacy::Private
        );
        assert!(reopened.connection_privacy.is_private());
    }

    #[tokio::test]
    async fn connection_privacy_updates_a_stopped_network_and_preserves_transport_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = DesktopState::open(Some(dir.path())).unwrap();
        state
            .network
            .lock()
            .await
            .configure(crate::network::DesktopNetworkConfig::configured(
                EndpointMode::Public,
                hub_net::RelayChoice::Default,
                state.relay_status.clone(),
            ));
        state
            .connection_privacy_set(ConnectionPrivacy::Private)
            .await
            .unwrap();
        assert_eq!(
            state.network.lock().await.endpoint_mode(),
            EndpointMode::RelayOnly
        );
        state
            .connection_privacy_set(ConnectionPrivacy::Standard)
            .await
            .unwrap();
        assert_eq!(
            state.network.lock().await.endpoint_mode(),
            EndpointMode::Public
        );
        state.connection_privacy.mode_override = Some(EndpointMode::LocalOnly);
        state
            .network
            .lock()
            .await
            .set_connection_mode(EndpointMode::LocalOnly);
        let response = state
            .connection_privacy_set(ConnectionPrivacy::Private)
            .await
            .unwrap();
        assert!(!response.applies);
        assert_eq!(
            state.network.lock().await.endpoint_mode(),
            EndpointMode::LocalOnly
        );
        assert!(state.push_network_context().await.1);
    }

    #[tokio::test]
    async fn connection_privacy_bad_file_does_not_prevent_startup() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE), b"broken").unwrap();
        let state = DesktopState::open_runtime_base(Some(dir.path()))
            .await
            .unwrap();
        assert_eq!(state.connection_privacy.mode(), EndpointMode::RelayOnly);
        assert!(!state.connection_privacy_get().configured);
        assert!(state.connection_privacy_get().read_failed);
        assert!(state.push_network_context().await.1);
        assert!(!state.connection_privacy_get().link_previews_default);
    }
}
