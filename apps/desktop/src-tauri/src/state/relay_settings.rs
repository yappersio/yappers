//! The relay choice (plan slice N1, ADR 0055 decision 60): the build's default
//! relays, or one to three relays the user runs, with the default relays as an
//! automatic fallback while those are down.
//!
//! ## The choice
//!
//! `relay-settings.json` in the data directory holds this machine's choice:
//! `{ "choice": "default" }`, the default, or `{ "choice": "custom", "urls":
//! [...] }` with URLs `hub_net::CustomRelays::parse` accepts, stored in their
//! canonical form, and written durably (`settings_file.rs`). A custom choice
//! from a server link adds `"pkarr"`, the link's pkarr relay, published to
//! and resolved from beside the bundled ones; a manual save of custom relays
//! keeps it, the default choice drops it. A missing file is the default; one
//! that does not read, parse or pass those rules is logged and the default,
//! never fatal; a pkarr URL alone that is not usable is logged and dropped,
//! the relays kept.
//!
//! ## Applying it
//!
//! Every full network start binds the account endpoint on the choice. A
//! changed choice restarts a running network with it; an unchanged one
//! restarts nothing. The local-only network uses no relays, so the choice
//! applies once a public one starts. Fresh and resumed pairing endpoints, the
//! approver's and a recovering device's use this choice with the default
//! relays beside it (`hub_net::RelayChoice::with_default_relays`). The
//! embedded mailbox keeps the default relays.
//!
//! A changed custom choice is saved only after each of its relays answered
//! a probe, as the relay test does; one that does not is refused with
//! [`DesktopStateError::RelayUnreachable`] and changes nothing.
//!
//! ## Status and tests
//!
//! [`RelaySettingsResponse`] carries what the relays do now, and the
//! `relay-status-changed` event (`relay_commands.rs`) follows every change.
//! `test_relay` probes one URL from a throwaway endpoint.

use std::{
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError, atomic::Ordering},
    time::Duration,
};

use hub_net::{
    CustomRelays, CustomRelaysError, EndpointMode, RelayChoice, RelayProbeError, RelayRouteStatus,
    RelayStatusUpdate, probe_relay,
};
use serde::{Deserialize, Serialize};

use crate::network::DesktopNetwork;

use super::settings_file::{read_settings_file, write_settings_file};
use super::{DesktopState, DesktopStateError};

/// Where the choice persists, in the data directory.
const RELAY_SETTINGS_FILE: &str = "relay-settings.json";

/// How long `test_relay` waits for a relay to connect.
const RELAY_TEST_TIMEOUT: Duration = Duration::from_secs(10);

/// This machine's relay choice, as `relay-settings.json` holds it and as
/// `set_relay_settings` takes it: `{ "choice": "default" }` or
/// `{ "choice": "custom", "urls": [...] }`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "choice", rename_all = "snake_case")]
pub enum RelaySetting {
    #[default]
    Default,
    Custom {
        urls: Vec<String>,
        /// The pkarr relay of the server link the relays came with.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pkarr: Option<String>,
    },
}

impl RelaySetting {
    /// The choice this setting names, its URLs checked; a pkarr URL that is
    /// not usable is logged and dropped.
    fn resolve(self) -> Result<RelayChoice, CustomRelaysError> {
        match self {
            Self::Default => Ok(RelayChoice::Default),
            Self::Custom { urls, pkarr } => {
                let pkarr = pkarr.and_then(|text| {
                    let url = super::server_link::https_url(&text)
                        .and_then(|url| reqwest::Url::parse(&url).ok());
                    if url.is_none() {
                        eprintln!("Hub desktop relay settings: unusable pkarr relay dropped");
                    }
                    url
                });
                CustomRelays::parse(&urls)
                    .map(|relays| RelayChoice::Custom(relays.with_pkarr(pkarr)))
            }
        }
    }

    /// `choice` as the file holds it, with canonical URLs.
    fn of(choice: &RelayChoice) -> Self {
        match choice {
            RelayChoice::Default | RelayChoice::Space { custom: None, .. } => Self::Default,
            RelayChoice::Custom(custom)
            | RelayChoice::Space {
                custom: Some(custom),
                ..
            } => Self::Custom {
                urls: relay_urls(custom),
                pkarr: custom.pkarr().map(ToString::to_string),
            },
        }
    }
}

fn relay_urls(custom: &CustomRelays) -> Vec<String> {
    custom.urls().iter().map(ToString::to_string).collect()
}

/// `next` when it differs from `current`: an unchanged choice is neither
/// saved nor applied again.
fn changed_choice(current: &RelayChoice, next: RelayChoice) -> Option<RelayChoice> {
    (*current != next).then_some(next)
}

/// This machine's relay choice (see the module doc), held by
/// [`DesktopState`].
pub(super) struct DesktopRelaySettings {
    path: PathBuf,
    choice: Mutex<RelayChoice>,
    /// The relays a test's probes find silent; every other one answers. No
    /// probe leaves the machine while it is set.
    #[cfg(test)]
    stubbed_silent: Mutex<Option<Vec<String>>>,
}

impl DesktopRelaySettings {
    /// The choice read back from `data_dir`.
    pub(super) fn open(data_dir: &Path) -> Self {
        let path = data_dir.join(RELAY_SETTINGS_FILE);
        let setting = read_settings_file::<RelaySetting>(&path);
        let choice = match setting.map(|setting| setting.map(RelaySetting::resolve)) {
            Ok(None) => RelayChoice::Default,
            Ok(Some(Ok(choice))) => choice,
            Ok(Some(Err(error))) => {
                eprintln!("Hub desktop relay settings refused, defaults used: {error}");
                RelayChoice::Default
            }
            Err(error) => {
                eprintln!("Hub desktop relay settings unreadable, defaults used: {error}");
                RelayChoice::Default
            }
        };
        Self {
            path,
            choice: Mutex::new(choice),
            #[cfg(test)]
            stubbed_silent: Mutex::new(None),
        }
    }

    /// Has every later probe answer, but of the relays in `silent`.
    #[cfg(test)]
    pub(super) fn stub_probes(&self, silent: &[&str]) {
        *self
            .stubbed_silent
            .lock()
            .unwrap_or_else(PoisonError::into_inner) =
            Some(silent.iter().map(|url| (*url).to_owned()).collect());
    }

    #[cfg(test)]
    fn stubbed_probe(&self, url: &str) -> Option<RelayTestResponse> {
        let silent = self
            .stubbed_silent
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        silent.as_ref().map(|silent| {
            if silent.iter().any(|entry| entry == url) {
                RelayTestResponse::failed("unreachable")
            } else {
                RelayTestResponse::connected(Duration::from_millis(42))
            }
        })
    }

    pub(super) fn choice(&self) -> RelayChoice {
        self.choice
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Imports a salvaged file through this owner's typed reader and save path; whether it did.
    pub(super) fn import_salvaged(&self, from: &Path) -> bool {
        let Ok(Some(setting)) = read_settings_file::<RelaySetting>(from) else {
            return false;
        };
        let Ok(choice) = setting.resolve() else {
            return false;
        };
        self.save(choice).is_ok()
    }

    /// Persists `choice` and makes it current.
    fn save(&self, choice: RelayChoice) -> Result<(), DesktopStateError> {
        write_settings_file(&self.path, &RelaySetting::of(&choice))
            .map_err(|_| DesktopStateError::RelaySettingsUnavailable)?;
        *self.choice.lock().unwrap_or_else(PoisonError::into_inner) = choice;
        Ok(())
    }

    /// Persists `choice` and hands it to `network` when it differs from the
    /// current one; whether it did. Restarting the network is the caller's.
    pub(super) fn apply_changed(
        &self,
        choice: RelayChoice,
        network: &mut DesktopNetwork,
    ) -> Result<bool, DesktopStateError> {
        let Some(choice) = changed_choice(&self.choice(), choice) else {
            return Ok(false);
        };
        self.save(choice.clone())?;
        network.set_relay_choice(choice);
        Ok(true)
    }
}

impl DesktopState {
    /// The relay choice and what the relays do now (see the module doc).
    pub async fn relay_settings(&self) -> Result<RelaySettingsResponse, DesktopStateError> {
        let mode = self.network.lock().await.endpoint_mode();
        Ok(RelaySettingsResponse::new(
            &self.relay_settings.choice(),
            &self.relay_status.current(),
            mode != EndpointMode::LocalOnly,
        ))
    }

    /// Persists `setting` and applies it (see the module doc): refused with
    /// [`DesktopStateError::RelayUrlsInvalid`], before anything changes, when
    /// a custom URL breaks the rules, and with
    /// [`DesktopStateError::RelayUnreachable`] when a relay of a changed
    /// custom choice does not answer. Custom relays saved without a pkarr
    /// relay keep the current one. A running public network restarts with a
    /// changed choice, keeping the network state the frontend reads current
    /// through the restart.
    pub async fn set_relay_settings(
        &self,
        setting: RelaySetting,
    ) -> Result<RelaySettingsResponse, DesktopStateError> {
        let choice = match setting
            .resolve()
            .map_err(DesktopStateError::RelayUrlsInvalid)?
        {
            RelayChoice::Custom(custom) if custom.pkarr().is_none() => {
                let current = self.relay_settings.choice().pkarr().cloned();
                RelayChoice::Custom(custom.with_pkarr(current))
            }
            choice => choice,
        };
        // Probed before any lock, as a server link's relays are: a relay that
        // does not answer changes nothing.
        if let RelayChoice::Custom(custom) = &choice
            && choice != self.relay_settings.choice()
        {
            for (index, url) in custom.urls().iter().enumerate() {
                if !self.test_relay(url.to_string()).await.connected_ok() {
                    return Err(DesktopStateError::RelayUnreachable { index });
                }
            }
        }
        let generation = {
            let _operation = self.operations.write().await;
            if self.shutting_down.load(Ordering::Acquire) {
                return Err(DesktopStateError::RelaySettingsUnavailable);
            }
            self.network_generation_value.load(Ordering::Acquire)
        };
        {
            let _transition = self.network_owner_transition.lock().await;
            let mut network = self.network.lock().await;
            if self.shutting_down.load(Ordering::Acquire) {
                return Err(DesktopStateError::RelaySettingsUnavailable);
            }
            if self.relay_settings.apply_changed(choice, &mut network)? {
                // The local-only network uses no relays; the choice applies
                // once a public one starts.
                let restarted = network.endpoint_mode() != EndpointMode::LocalOnly
                    && self
                        .restart_network_for_settings(&mut network, generation)
                        .await;
                if restarted {
                    // The start may have moved the card to a mailbox chosen
                    // while the network was down.
                    self.push_settings.network_changed();
                }
                restarted
            } else {
                false
            }
        };
        self.relay_settings().await
    }

    /// Probes `url` alone (see the module doc); a URL that breaks the rules
    /// binds nothing.
    pub async fn test_relay(&self, url: String) -> RelayTestResponse {
        if self.shutting_down.load(Ordering::Acquire) {
            return RelayTestResponse::failed("unavailable");
        }
        let Some(url) = CustomRelays::parse(&[url])
            .ok()
            .and_then(|relays| relays.urls().first().cloned())
        else {
            return RelayTestResponse::failed("invalid_url");
        };
        #[cfg(test)]
        if let Some(stubbed) = self.relay_settings.stubbed_probe(url.as_str()) {
            return stubbed;
        }
        if !relay_host_is_public(&url).await {
            return RelayTestResponse::failed("private_address");
        }
        match probe_relay(&url, RELAY_TEST_TIMEOUT).await {
            Ok(connect_time) => RelayTestResponse::connected(connect_time),
            Err(error @ RelayProbeError::Unreachable { .. }) => {
                eprintln!("Hub desktop relay test: {url} is unreachable: {error}");
                RelayTestResponse::failed("unreachable")
            }
            Err(error @ RelayProbeError::Bind(_)) => {
                eprintln!("Hub desktop relay test of {url} could not start: {error}");
                RelayTestResponse::failed("unavailable")
            }
        }
    }
}

/// Whether every address `url`'s host names is public, the same rule link
/// images follow (M10): the renderer cannot make this device probe its own
/// network. A loopback relay (`iroh-relay --dev`) is allowed in debug builds
/// only. The probe resolves the name again; this check is the guard against a
/// typed or pasted private address, not against a name that changes answer.
async fn relay_host_is_public(url: &reqwest::Url) -> bool {
    let allowed = |address: std::net::IpAddr| {
        hub_net::is_public_address(address)
            || (cfg!(debug_assertions) && address.to_canonical().is_loopback())
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    let literal = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(address) = literal.parse::<std::net::IpAddr>() {
        return allowed(address);
    }
    let port = url.port_or_known_default().unwrap_or(443);
    match tokio::net::lookup_host((host, port)).await {
        Ok(addresses) => {
            let mut any = false;
            for address in addresses {
                if !allowed(address.ip()) {
                    return false;
                }
                any = true;
            }
            any
        }
        // Unresolvable: the probe reports it unreachable.
        Err(_) => true,
    }
}

// -- DTOs --

/// What the account endpoint's relays do: `kind` is `off`, `default`,
/// `custom_connecting`, `custom`, `fallback_connecting` or `fallen_back`;
/// `home`, the connected home relay's URL, is set for `custom` and
/// `fallen_back` only. `seq` grows with every change in this process, so the
/// frontend keeps the status with the highest whichever way it came (the
/// settings, a save's answer or the event).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct RelayStatusDto {
    kind: &'static str,
    home: Option<String>,
    seq: u64,
    /// n0's public relays stand in for ours (Wave R3).
    #[serde(rename = "lastResort")]
    last_resort: bool,
}

impl From<&RelayStatusUpdate> for RelayStatusDto {
    fn from(update: &RelayStatusUpdate) -> Self {
        let (kind, home) = match &update.status {
            RelayRouteStatus::Off => ("off", None),
            RelayRouteStatus::Default => ("default", None),
            RelayRouteStatus::CustomConnecting => ("custom_connecting", None),
            RelayRouteStatus::Custom { home } => ("custom", Some(home.to_string())),
            RelayRouteStatus::SpaceConnecting => ("space_connecting", None),
            RelayRouteStatus::Space { home } => ("space", Some(home.to_string())),
            RelayRouteStatus::FallbackConnecting => ("fallback_connecting", None),
            RelayRouteStatus::FallenBack { home } => ("fallen_back", Some(home.to_string())),
        };
        Self {
            kind,
            home,
            seq: update.seq,
            last_resort: update.last_resort,
        }
    }
}

/// The relay settings (see the module doc).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RelaySettingsResponse {
    /// `default` or `custom`.
    choice: &'static str,
    /// The custom relays, canonical, while they are the choice.
    urls: Vec<String>,
    /// Their server's pkarr relay, used beside the bundled ones, if any.
    pkarr: Option<String>,
    status: RelayStatusDto,
    /// `false` on the local-only network, which uses no relays.
    applies: bool,
}

impl RelaySettingsResponse {
    fn new(choice: &RelayChoice, status: &RelayStatusUpdate, applies: bool) -> Self {
        let (choice, urls, pkarr) = match choice {
            RelayChoice::Default | RelayChoice::Space { custom: None, .. } => {
                ("default", Vec::new(), None)
            }
            RelayChoice::Custom(custom)
            | RelayChoice::Space {
                custom: Some(custom),
                ..
            } => (
                "custom",
                relay_urls(custom),
                custom.pkarr().map(ToString::to_string),
            ),
        };
        Self {
            choice,
            urls,
            pkarr,
            status: status.into(),
            applies,
        }
    }
}

/// One relay test: `ok` with the time connecting to the relay took, a
/// throwaway endpoint's bind and net report included, or an `error` of
/// `invalid_url`, `unreachable` or `unavailable`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayTestResponse {
    ok: bool,
    connect_ms: Option<u64>,
    error: Option<&'static str>,
}

impl RelayTestResponse {
    fn connected(connect_time: Duration) -> Self {
        Self {
            ok: true,
            connect_ms: Some(u64::try_from(connect_time.as_millis()).unwrap_or(u64::MAX)),
            error: None,
        }
    }

    /// Whether the relay answered.
    pub(super) const fn connected_ok(&self) -> bool {
        self.ok
    }

    const fn failed(error: &'static str) -> Self {
        Self {
            ok: false,
            connect_ms: None,
            error: Some(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn custom(urls: &[&str]) -> RelaySetting {
        RelaySetting::Custom {
            urls: urls.iter().map(|url| (*url).to_owned()).collect(),
            pkarr: None,
        }
    }

    const PKARR: &str = "https://relay.example.org:8443/pkarr";

    /// `urls` from a server link whose pkarr relay is [`PKARR`].
    fn linked(urls: &[&str]) -> RelayChoice {
        let RelayChoice::Custom(relays) = custom(urls).resolve().unwrap() else {
            unreachable!();
        };
        RelayChoice::Custom(relays.with_pkarr(Some(PKARR.parse().unwrap())))
    }

    #[test]
    fn a_missing_settings_file_is_the_default_choice() {
        let directory = tempfile::tempdir().unwrap();
        let settings = DesktopRelaySettings::open(directory.path());
        assert_eq!(settings.choice(), RelayChoice::Default);
        assert!(!directory.path().join(RELAY_SETTINGS_FILE).exists());
    }

    #[test]
    fn a_salvaged_choice_is_refused_when_invalid_and_applied_when_valid() {
        let source = tempfile::tempdir().unwrap();
        let destination = tempfile::tempdir().unwrap();
        let from = source.path().join(RELAY_SETTINGS_FILE);
        write_settings_file(&from, &custom(&["not a relay url"])).unwrap();
        let settings = DesktopRelaySettings::open(destination.path());
        assert!(!settings.import_salvaged(&from));
        assert_eq!(settings.choice(), RelayChoice::Default);
        assert!(!destination.path().join(RELAY_SETTINGS_FILE).exists());

        write_settings_file(&from, &custom(&["https://Relay.Example.org"])).unwrap();
        assert!(settings.import_salvaged(&from));
        let expected = custom(&["https://Relay.Example.org"]).resolve().unwrap();
        assert_eq!(settings.choice(), expected);
        assert_eq!(
            DesktopRelaySettings::open(destination.path()).choice(),
            expected
        );
    }

    #[test]
    fn a_saved_choice_reads_back() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(RELAY_SETTINGS_FILE);
        let settings = DesktopRelaySettings::open(directory.path());
        let chosen = custom(&["https://Relay.Example.org", "http://localhost:3340"])
            .resolve()
            .unwrap();
        settings.save(chosen.clone()).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            r#"{"choice":"custom","urls":["https://relay.example.org/","http://localhost:3340/"]}"#
        );
        assert_eq!(
            DesktopRelaySettings::open(directory.path()).choice(),
            chosen
        );

        settings.save(RelayChoice::Default).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            r#"{"choice":"default"}"#
        );
        assert_eq!(
            DesktopRelaySettings::open(directory.path()).choice(),
            RelayChoice::Default
        );
        assert!(!directory.path().join("relay-settings.json.tmp").exists());
    }

    #[test]
    fn an_invalid_settings_file_is_the_default() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(RELAY_SETTINGS_FILE);
        for contents in [
            b"not json".to_vec(),
            br#"{"choice":"elsewhere"}"#.to_vec(),
            br#"{"choice":"custom"}"#.to_vec(),
            br#"{"choice":"custom","urls":[]}"#.to_vec(),
            br#"{"choice":"custom","urls":["http://relay.example.org"]}"#.to_vec(),
            br#"{"choice":"custom","urls":["https://a.example.org","https://a.example.org/"]}"#
                .to_vec(),
        ] {
            std::fs::write(&path, &contents).unwrap();
            assert_eq!(
                DesktopRelaySettings::open(directory.path()).choice(),
                RelayChoice::Default,
                "{}",
                String::from_utf8_lossy(&contents)
            );
        }
    }

    #[test]
    fn an_unchanged_choice_is_not_applied_again() {
        let first = custom(&["https://relay.example.org"]).resolve().unwrap();
        let same = custom(&[" https://RELAY.example.org:443/ "])
            .resolve()
            .unwrap();
        let other = custom(&["https://other.example.org"]).resolve().unwrap();
        assert_eq!(changed_choice(&first, same), None);
        assert_eq!(changed_choice(&first, other.clone()), Some(other));
        assert_eq!(
            changed_choice(&first, RelayChoice::Default),
            Some(RelayChoice::Default)
        );
        assert_eq!(
            changed_choice(&RelayChoice::Default, RelayChoice::Default),
            None
        );
    }

    #[tokio::test]
    async fn setting_the_same_relays_again_saves_nothing() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.relay_settings.stub_probes(&[]);
        let path = state.app.store().data_dir().join(RELAY_SETTINGS_FILE);

        let settings = state
            .set_relay_settings(custom(&["https://relay.example.org"]))
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(settings).unwrap(),
            serde_json::json!({
                "choice": "custom",
                "urls": ["https://relay.example.org/"],
                "pkarr": null,
                "status": { "kind": "off", "home": null, "seq": 0, "lastResort": false },
                "applies": true,
            })
        );
        assert!(path.exists());
        std::fs::remove_file(&path).unwrap();
        state
            .set_relay_settings(custom(&["https://RELAY.example.org/"]))
            .await
            .unwrap();
        assert!(!path.exists());

        let refused = state
            .set_relay_settings(custom(&[
                "https://relay.example.org",
                "ftp://x.example.org",
            ]))
            .await;
        assert!(matches!(
            refused,
            Err(DesktopStateError::RelayUrlsInvalid(
                CustomRelaysError::Scheme { index: 1 }
            ))
        ));
        assert!(!path.exists());
    }

    /// A server link's pkarr relay is saved with its relays and read back; a
    /// file from before it reads as it did, and one whose pkarr relay alone is
    /// unusable keeps the relays without it.
    #[test]
    fn the_pkarr_relay_reads_back_and_an_unusable_one_is_dropped() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(RELAY_SETTINGS_FILE);
        let settings = DesktopRelaySettings::open(directory.path());
        settings
            .save(linked(&["https://relay.example.org"]))
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!(
                r#"{{"choice":"custom","urls":["https://relay.example.org/"],"pkarr":"{PKARR}"}}"#
            )
        );
        assert_eq!(
            DesktopRelaySettings::open(directory.path()).choice(),
            linked(&["https://relay.example.org"])
        );
        let plain = custom(&["https://relay.example.org"]).resolve().unwrap();
        for contents in [
            r#"{"choice":"custom","urls":["https://relay.example.org/"]}"#,
            r#"{"choice":"custom","urls":["https://relay.example.org/"],"pkarr":"http://relay.example.org:8443/pkarr"}"#,
            r#"{"choice":"custom","urls":["https://relay.example.org/"],"pkarr":"not a url"}"#,
        ] {
            std::fs::write(&path, contents).unwrap();
            assert_eq!(
                DesktopRelaySettings::open(directory.path()).choice(),
                plain,
                "{contents}"
            );
        }
    }

    /// Custom relays saved by hand keep the server link's pkarr relay; the
    /// default relays drop it.
    #[tokio::test]
    async fn a_manual_save_keeps_the_pkarr_relay_and_the_default_drops_it() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.relay_settings.stub_probes(&[]);
        state
            .relay_settings
            .save(linked(&["https://relay.example.org"]))
            .unwrap();
        let settings = state
            .set_relay_settings(custom(&[
                "https://relay.example.org",
                "https://b.example.org",
            ]))
            .await
            .unwrap();
        assert_eq!(serde_json::to_value(settings).unwrap()["pkarr"], PKARR);
        assert_eq!(
            state.relay_settings.choice(),
            linked(&["https://relay.example.org", "https://b.example.org"])
        );
        state
            .set_relay_settings(RelaySetting::Default)
            .await
            .unwrap();
        state
            .set_relay_settings(custom(&["https://relay.example.org"]))
            .await
            .unwrap();
        assert_eq!(state.relay_settings.choice().pkarr(), None);
    }

    /// A changed custom choice is saved only once every relay answered; the
    /// first silent one is named and nothing changes.
    #[tokio::test]
    async fn a_relay_that_does_not_answer_is_not_saved() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let path = state.app.store().data_dir().join(RELAY_SETTINGS_FILE);
        state
            .relay_settings
            .stub_probes(&["https://b.example.org/"]);
        let refused = state
            .set_relay_settings(custom(&["https://a.example.org", "https://b.example.org"]))
            .await;
        assert!(matches!(
            refused,
            Err(DesktopStateError::RelayUnreachable { index: 1 })
        ));
        assert!(!path.exists());
        assert_eq!(state.relay_settings.choice(), RelayChoice::Default);
    }

    #[tokio::test]
    async fn a_malformed_url_is_refused_before_any_probe() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        for url in ["relay.example.org", "http://relay.example.org", ""] {
            assert_eq!(
                serde_json::to_value(state.test_relay(url.to_owned()).await).unwrap(),
                serde_json::json!({ "ok": false, "connectMs": null, "error": "invalid_url" })
            );
        }
    }

    #[tokio::test]
    async fn a_relay_on_a_private_address_is_never_probed() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        for url in [
            "https://10.0.0.1",
            "https://192.168.1.10:8443",
            "https://[fd00::1]",
            "https://169.254.169.254",
        ] {
            assert_eq!(
                serde_json::to_value(state.test_relay(url.to_owned()).await).unwrap(),
                serde_json::json!({ "ok": false, "connectMs": null, "error": "private_address" }),
                "{url}"
            );
        }
    }

    #[test]
    fn every_relay_status_has_its_code() {
        let home = CustomRelays::parse(&["https://relay.example.org"])
            .unwrap()
            .urls()[0]
            .clone();
        let cases = [
            (RelayRouteStatus::Off, "off", None),
            (RelayRouteStatus::Default, "default", None),
            (
                RelayRouteStatus::CustomConnecting,
                "custom_connecting",
                None,
            ),
            (
                RelayRouteStatus::Custom { home: home.clone() },
                "custom",
                Some("https://relay.example.org/"),
            ),
            (
                RelayRouteStatus::FallbackConnecting,
                "fallback_connecting",
                None,
            ),
            (
                RelayRouteStatus::FallenBack { home },
                "fallen_back",
                Some("https://relay.example.org/"),
            ),
        ];
        for (seq, (status, kind, home)) in (1..).zip(cases) {
            let update = RelayStatusUpdate {
                seq,
                choice: RelayChoice::Default,
                status,
                last_resort: seq == 2,
            };
            assert_eq!(
                serde_json::to_value(RelayStatusDto::from(&update)).unwrap(),
                serde_json::json!({
                    "kind": kind,
                    "home": home,
                    "seq": seq,
                    "lastResort": seq == 2,
                })
            );
        }
        assert_eq!(
            serde_json::to_value(RelayTestResponse::connected(Duration::from_millis(284))).unwrap(),
            serde_json::json!({ "ok": true, "connectMs": 284, "error": null })
        );
    }
}
