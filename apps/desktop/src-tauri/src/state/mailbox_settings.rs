//! The account's mailbox choice (plan slice M07i, owner decision 58): which
//! mailbox the account's HubCard names, so friends and Space members who are
//! not online together with this device still reach it.
//!
//! ## The operator's mailbox
//!
//! The mailbox the operator of this build hosts is the default. Its route is
//! the Hub-owned route file `hub-mailbox --write-client-config` writes
//! (`hub_mailbox::MailboxRouteFile`), found in order: the file the
//! `HUB_OPERATOR_MAILBOX` environment variable names (development and
//! tests), then `operator-mailbox.json` in the app's resource directory,
//! which the build bundles when the operator provides one. A file that does
//! not read, parse or suit the network's transport is logged and treated as
//! absent; it never stops the app.
//!
//! ## The choice
//!
//! `mailbox-settings.json` in the data directory holds this machine's
//! choice: `operator`, the default; `this_device`, the embedded mailbox
//! alone; or `custom`, with a route in the route file's own shape. A missing
//! or invalid file is the default. With `operator` and no operator route,
//! the card names the embedded mailbox, and the settings say why.
//!
//! ## Applying it
//!
//! A full network start on public transport has the card adopt a chosen
//! hosted mailbox (`DesktopAdoptedMailbox`), which the Space routes
//! advertise; with `this_device`, or `operator` without an operator route, a
//! start keeps whatever the card names, so the devices of one account never
//! rotate it back and forth between their own embedded mailboxes, and only
//! choosing `this_device` in the settings moves the card to this device's
//! embedded mailbox. The embedded mailbox runs in every case, polled through
//! a rotation's grace. A card that cannot take the chosen mailbox keeps its
//! own, and the settings show why (`AccountMailboxAdoption`). A changed
//! choice restarts a running network with it, after refusing one the card
//! cannot take now (a rotation still in its grace). The local-only network
//! adopts nothing: its card keeps the mailbox it names.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError, atomic::Ordering},
};

use hub_app::{AccountMailboxAdoption, AccountNetworkSupervisor, DefaultMailboxRoute};
use hub_core::ids::IrohEndpointId;
use hub_mailbox::MailboxRouteFile;
use hub_net::EndpointMode;
use serde::{Deserialize, Serialize};

use crate::network::{
    DesktopAdoptedMailbox, DesktopNetworkRestartError, DesktopNetworkShutdownError,
};

use super::{
    DesktopNetworkFailure, DesktopState, DesktopStateError, NetworkCondition, NetworkStatus,
    encode_id, now_ms,
};

/// Names the operator's mailbox route file, before the bundled one.
pub(super) const HUB_OPERATOR_MAILBOX_ENV: &str = "HUB_OPERATOR_MAILBOX";

/// The operator's mailbox route file in the app's resource directory.
const OPERATOR_MAILBOX_RESOURCE: &str = "operator-mailbox.json";

/// Where the choice persists, in the data directory.
const MAILBOX_SETTINGS_FILE: &str = "mailbox-settings.json";

/// This machine's mailbox choice, as `mailbox-settings.json` holds it and as
/// `set_mailbox_settings` takes it: `{ "choice": "operator" }`,
/// `{ "choice": "this_device" }`, or `{ "choice": "custom", "route": ... }`
/// with the route in the route file's own shape.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "choice", rename_all = "snake_case")]
pub enum MailboxSetting {
    #[default]
    Operator,
    ThisDevice,
    Custom {
        route: MailboxRouteFile,
    },
}

impl MailboxSetting {
    const fn code(&self) -> &'static str {
        match self {
            Self::Operator => "operator",
            Self::ThisDevice => "this_device",
            Self::Custom { .. } => "custom",
        }
    }
}

/// A setting with its custom mailbox resolved for the network's transport.
#[derive(Clone)]
struct MailboxChoice {
    setting: MailboxSetting,
    custom: Option<DefaultMailboxRoute>,
}

impl MailboxChoice {
    /// `setting` checked for `mode`: a custom route that names no valid
    /// mailbox address, or no relay URL on public transport, is refused.
    fn resolve(setting: MailboxSetting, mode: EndpointMode) -> Result<Self, DesktopStateError> {
        let custom = match &setting {
            MailboxSetting::Custom { route } => Some(
                route
                    .endpoint_addr_for(mode)
                    .ok()
                    .and_then(|address| DefaultMailboxRoute::from_endpoint_addr(address).ok())
                    .ok_or(DesktopStateError::MailboxRouteInvalid)?,
            ),
            MailboxSetting::Operator | MailboxSetting::ThisDevice => None,
        };
        Ok(Self { setting, custom })
    }
}

/// This machine's mailbox choice (see the module doc), held by
/// [`DesktopState`].
pub(super) struct DesktopMailboxSettings {
    path: PathBuf,
    operator: Option<DefaultMailboxRoute>,
    choice: Mutex<MailboxChoice>,
}

impl DesktopMailboxSettings {
    /// The choice read back from `data_dir` for `mode`'s transport, beside
    /// the operator's mailbox route when there is one.
    pub(super) fn open(
        data_dir: &Path,
        mode: EndpointMode,
        operator: Option<DefaultMailboxRoute>,
    ) -> Self {
        let path = data_dir.join(MAILBOX_SETTINGS_FILE);
        let choice = MailboxChoice::resolve(read_setting(&path), mode).unwrap_or_else(|_| {
            eprintln!(
                "Hub desktop mailbox settings name an unusable custom mailbox; using the defaults"
            );
            MailboxChoice {
                setting: MailboxSetting::default(),
                custom: None,
            }
        });
        Self {
            path,
            operator,
            choice: Mutex::new(choice),
        }
    }

    fn choice(&self) -> MailboxChoice {
        self.choice
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Persists `choice` and makes it current.
    fn save(&self, choice: MailboxChoice) -> Result<(), DesktopStateError> {
        write_setting(&self.path, &choice.setting)
            .map_err(|_| DesktopStateError::MailboxSettingsUnavailable)?;
        *self.choice.lock().unwrap_or_else(PoisonError::into_inner) = choice;
        Ok(())
    }

    /// What every network start has the account's HubCard adopt: the chosen
    /// hosted mailbox, or nothing -- with `this_device`, or `operator`
    /// without an operator route, a start keeps whatever the card names (its
    /// own, one inherited when this device was paired, or the embedded
    /// fallback). Adopting this device's embedded mailbox on every start
    /// would have the devices of one account rotate the card back and forth
    /// between their own embedded mailboxes.
    pub(super) fn start_adoption(&self) -> Option<DesktopAdoptedMailbox> {
        self.hosted(&self.choice())
            .map(|route| DesktopAdoptedMailbox {
                route: route.clone(),
                hosted: Some(endpoint_id(route)),
            })
    }

    /// What a choice the user just made has the card adopt: its hosted
    /// mailbox, or this device's embedded one (`embedded`) -- leaving a hosted
    /// mailbox for this device is an explicit move, unlike a start.
    pub(super) fn chosen_adoption(&self, embedded: &DefaultMailboxRoute) -> DesktopAdoptedMailbox {
        self.adopted_for(&self.choice(), embedded)
    }

    /// The hosted mailbox `choice` names: the operator's or the custom one;
    /// `None` for `this_device`, and for `operator` without an operator
    /// route.
    fn hosted<'a>(&'a self, choice: &'a MailboxChoice) -> Option<&'a DefaultMailboxRoute> {
        match (&choice.setting, &self.operator, &choice.custom) {
            (MailboxSetting::Operator, Some(route), _)
            | (MailboxSetting::Custom { .. }, _, Some(route)) => Some(route),
            _ => None,
        }
    }

    /// The mailbox `choice` adopts: its hosted one, else `embedded`.
    fn adopted_for(
        &self,
        choice: &MailboxChoice,
        embedded: &DefaultMailboxRoute,
    ) -> DesktopAdoptedMailbox {
        match self.hosted(choice) {
            Some(route) => DesktopAdoptedMailbox {
                route: route.clone(),
                hosted: Some(endpoint_id(route)),
            },
            None => DesktopAdoptedMailbox {
                route: embedded.clone(),
                hosted: None,
            },
        }
    }
}

impl DesktopState {
    /// The mailbox choice and what the account's HubCard names (see the
    /// module doc).
    pub async fn mailbox_settings(&self) -> Result<MailboxSettingsResponse, DesktopStateError> {
        let (mode, embedded, adoption) = {
            let network = self.network.lock().await;
            (
                network.endpoint_mode(),
                network.embedded_mailbox().cloned(),
                network.mailbox_adoption(),
            )
        };
        let settings = &self.mailbox_settings;
        let choice = settings.choice();
        let card = self.card_mailboxes()?;
        let adopted = embedded
            .as_ref()
            .map(|embedded| settings.adopted_for(&choice, embedded));
        let effective = card.map(|(current, _)| current).or_else(|| {
            let route = if mode == EndpointMode::LocalOnly {
                embedded.as_ref()
            } else {
                adopted.as_ref().map(|adopted| &adopted.route)
            };
            route.map(endpoint_id)
        });
        let operator_unavailable =
            choice.setting == MailboxSetting::Operator && settings.operator.is_none();
        let fallback_reason = if operator_unavailable {
            Some(MailboxFallbackReason::OperatorUnavailable)
        } else {
            match adoption {
                Some(AccountMailboxAdoption::RotationInGrace { .. }) => {
                    Some(MailboxFallbackReason::RotationInGrace)
                }
                Some(AccountMailboxAdoption::Refused) => Some(MailboxFallbackReason::NotAdopted),
                Some(AccountMailboxAdoption::Adopted) | None => None,
            }
        };
        let kinds = [
            (
                adopted.as_ref().map(|adopted| endpoint_id(&adopted.route)),
                if operator_unavailable {
                    "this_device"
                } else {
                    choice.setting.code()
                },
            ),
            (settings.operator.as_ref().map(endpoint_id), "operator"),
            (embedded.as_ref().map(endpoint_id), "this_device"),
            (choice.custom.as_ref().map(endpoint_id), "custom"),
        ];
        Ok(MailboxSettingsResponse {
            choice: choice.setting.code(),
            custom_route: match choice.setting {
                MailboxSetting::Custom { route } => Some(route),
                MailboxSetting::Operator | MailboxSetting::ThisDevice => None,
            },
            operator_available: settings.operator.is_some(),
            effective: effective.map(|effective| {
                kinds
                    .into_iter()
                    .find(|(candidate, _)| *candidate == Some(effective))
                    .map_or("other", |(_, kind)| kind)
            }),
            effective_endpoint_id: effective.map(|effective| encode_id(effective.as_bytes())),
            fallback_reason: fallback_reason.map(MailboxFallbackReason::code),
            grace_ends_at_ms: card.and_then(|(_, grace)| grace),
        })
    }

    /// Persists `setting` and applies it (see the module doc): refused with
    /// [`DesktopStateError::MailboxRotationInGrace`], before anything
    /// changes, when the account's HubCard cannot take its mailbox now, and
    /// with [`DesktopStateError::MailboxRouteInvalid`] for an unusable custom
    /// route. A running network restarts with it, keeping the network state
    /// the frontend reads current through the restart.
    pub async fn set_mailbox_settings(
        &self,
        setting: MailboxSetting,
    ) -> Result<MailboxSettingsResponse, DesktopStateError> {
        let generation = {
            let _operation = self.operations.lock().await;
            if self.shutting_down.load(Ordering::Acquire) {
                return Err(DesktopStateError::MailboxSettingsUnavailable);
            }
            self.network_generation_value.load(Ordering::Acquire)
        };
        let restarted = {
            let _transition = self.network_owner_transition.lock().await;
            let mut network = self.network.lock().await;
            let mode = network.endpoint_mode();
            let choice = MailboxChoice::resolve(setting, mode)?;
            let embedded = network.embedded_mailbox().cloned();
            let target = self
                .mailbox_settings
                .hosted(&choice)
                .or(embedded.as_ref())
                .cloned();
            if let Some(target) = target.as_ref() {
                let adoption =
                    AccountNetworkSupervisor::check_mailbox_adoption(&self.app, target, now_ms()?)
                        .map_err(|_| DesktopStateError::MailboxSettingsUnavailable)?;
                if matches!(adoption, AccountMailboxAdoption::RotationInGrace { .. }) {
                    return Err(DesktopStateError::MailboxRotationInGrace);
                }
            }
            if self.shutting_down.load(Ordering::Acquire) {
                return Err(DesktopStateError::MailboxSettingsUnavailable);
            }
            self.mailbox_settings.save(choice)?;
            match embedded.as_ref() {
                // The local-only network, and one never configured, adopt
                // nothing; the choice applies once a public one starts.
                Some(embedded) if mode != EndpointMode::LocalOnly => {
                    network
                        .set_adopted_mailbox(Some(self.mailbox_settings.chosen_adoption(embedded)));
                    self.restart_network_for_mailbox(&mut network, generation)
                        .await
                }
                _ => false,
            }
        };
        if restarted {
            // The friend invite names the account's HubCard, whose mailbox
            // just changed; it is published again as after any start.
            let _ = self.prepare_friend_invite_if_network_running().await;
        }
        self.mailbox_settings().await
    }

    /// Restarts a running network so the account's HubCard adopts the
    /// changed mailbox, the network state following it as through any
    /// start; `true` once it runs again.
    async fn restart_network_for_mailbox(
        &self,
        network: &mut crate::network::DesktopNetwork,
        generation: u64,
    ) -> bool {
        if network.is_running() {
            self.set_network_condition_for_generation(
                generation,
                NetworkCondition::healthy(NetworkStatus::Starting),
            );
        }
        let condition = match network.restart(Arc::clone(&self.app)).await {
            Ok(true) => NetworkCondition::healthy(NetworkStatus::Ready),
            Ok(false) => return false,
            Err(
                DesktopNetworkRestartError::Start(error)
                | DesktopNetworkRestartError::Shutdown(DesktopNetworkShutdownError::Supervisor(
                    error,
                )),
            ) => NetworkCondition::failed(DesktopNetworkFailure::Supervisor(error.failure_class())),
            Err(DesktopNetworkRestartError::Shutdown(_)) => {
                NetworkCondition::failed(DesktopNetworkFailure::NetworkShutdown)
            }
        };
        self.set_network_condition_for_generation(generation, condition);
        condition.status == NetworkStatus::Ready
    }

    /// The mailbox the account's HubCard names now and, while its rotation
    /// from another is in its grace, when that grace ends; `None` without a
    /// local account or card.
    fn card_mailboxes(&self) -> Result<Option<(IrohEndpointId, Option<u64>)>, DesktopStateError> {
        let Some(identity) = self
            .app
            .store()
            .local_identity()
            .map_err(|_| DesktopStateError::MailboxSettingsUnavailable)?
        else {
            return Ok(None);
        };
        let routes = match self
            .app
            .store()
            .hub_cards()
            .mailbox_poll_routes(identity.account_id(), now_ms()?)
        {
            Ok(routes) => routes,
            Err(hub_store::HubCardStoreError::AuthorityMismatch) => None,
            Err(_) => return Err(DesktopStateError::MailboxSettingsUnavailable),
        };
        Ok(routes.map(|routes| {
            (
                routes.current().unsigned.mailbox_service_endpoint_id,
                routes.grace().map(|grace| grace.expires_at_ms()),
            )
        }))
    }
}

/// Why the account's HubCard names another mailbox than the chosen one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MailboxFallbackReason {
    /// `operator` is chosen, but this build names no operator mailbox.
    OperatorUnavailable,
    /// The card's rotation from another mailbox is still in its grace.
    RotationInGrace,
    /// Preparing the card with the chosen mailbox failed.
    NotAdopted,
}

impl MailboxFallbackReason {
    const fn code(self) -> &'static str {
        match self {
            Self::OperatorUnavailable => "operator_unavailable",
            Self::RotationInGrace => "rotation_in_grace",
            Self::NotAdopted => "mailbox_not_adopted",
        }
    }
}

/// The operator's mailbox route file (see the module doc's "The operator's
/// mailbox"): the one `env`, the `HUB_OPERATOR_MAILBOX` value, names when it
/// is set, else the bundled one when `resource_dir` holds it.
pub(super) fn operator_mailbox_path(
    env: Option<OsString>,
    resource_dir: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(path) = env.filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(path));
    }
    resource_dir
        .map(|directory| directory.join(OPERATOR_MAILBOX_RESOURCE))
        .filter(|path| path.is_file())
}

/// The operator's mailbox at `path` for `mode`'s transport; an absent path
/// is none, and a file that does not read, parse or suit the transport is
/// logged and none.
pub(super) fn load_operator_mailbox(
    path: Option<&Path>,
    mode: EndpointMode,
) -> Option<DefaultMailboxRoute> {
    let path = path?;
    let route = MailboxRouteFile::read(path)
        .and_then(|route| route.endpoint_addr_for(mode))
        .map_err(|error| error.to_string())
        .and_then(|address| {
            DefaultMailboxRoute::from_endpoint_addr(address).map_err(|error| error.to_string())
        });
    match route {
        Ok(route) => Some(route),
        Err(error) => {
            eprintln!(
                "Hub desktop operator mailbox route {} is unusable and ignored: {error}",
                path.display()
            );
            None
        }
    }
}

fn endpoint_id(route: &DefaultMailboxRoute) -> IrohEndpointId {
    IrohEndpointId::from_bytes(*route.destination().id.as_bytes())
}

fn read_setting(path: &Path) -> MailboxSetting {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Writes `setting` to `path` through a temporary file, so a crash never
/// leaves half a file.
fn write_setting(path: &Path, setting: &MailboxSetting) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(setting).map_err(std::io::Error::other)?;
    let staged = path.with_extension("json.tmp");
    std::fs::write(&staged, bytes)?;
    std::fs::rename(&staged, path)
}

// -- Response DTO --

/// The mailbox settings (see the module doc).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailboxSettingsResponse {
    /// `operator`, `this_device` or `custom`.
    choice: &'static str,
    /// The custom mailbox's route, in the route file's own shape, while it
    /// is the choice.
    custom_route: Option<MailboxRouteFile>,
    /// Whether this build names an operator mailbox.
    operator_available: bool,
    /// Which mailbox the account's HubCard names -- `operator`,
    /// `this_device`, `custom`, or `other` for one none of those is, such as
    /// one another of the account's devices chose -- or, before it has a
    /// card, will name; `None` when neither is known.
    effective: Option<&'static str>,
    effective_endpoint_id: Option<String>,
    /// `operator_unavailable`, `rotation_in_grace` or `mailbox_not_adopted`
    /// while the card names another mailbox than the chosen one.
    fallback_reason: Option<&'static str>,
    /// When the grace of the card's latest rotation ends, while it lasts.
    grace_ends_at_ms: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const RELAY: &str = "https://relay.example.com/";

    fn route_file(marker: u8) -> MailboxRouteFile {
        MailboxRouteFile {
            endpoint_id: encode_id(
                hub_net::IrohSecretKey::from_bytes(&[marker; 32])
                    .public()
                    .as_bytes(),
            ),
            direct_addresses: vec!["127.0.0.1:4433".to_owned()],
            relay_urls: vec![RELAY.to_owned()],
        }
    }

    fn route(marker: u8) -> DefaultMailboxRoute {
        DefaultMailboxRoute::from_endpoint_addr(route_file(marker).endpoint_addr().unwrap())
            .unwrap()
    }

    #[test]
    fn a_missing_settings_file_is_the_operator_default() {
        let directory = tempfile::tempdir().unwrap();
        let settings =
            DesktopMailboxSettings::open(directory.path(), EndpointMode::Public, Some(route(1)));
        assert_eq!(settings.choice().setting, MailboxSetting::Operator);
        assert!(!directory.path().join(MAILBOX_SETTINGS_FILE).exists());
    }

    #[test]
    fn a_saved_choice_reads_back() {
        let directory = tempfile::tempdir().unwrap();
        for setting in [
            MailboxSetting::ThisDevice,
            MailboxSetting::Custom {
                route: route_file(2),
            },
            MailboxSetting::Operator,
        ] {
            let settings =
                DesktopMailboxSettings::open(directory.path(), EndpointMode::Public, None);
            settings
                .save(MailboxChoice::resolve(setting.clone(), EndpointMode::Public).unwrap())
                .unwrap();
            let reopened =
                DesktopMailboxSettings::open(directory.path(), EndpointMode::Public, None);
            assert_eq!(reopened.choice().setting, setting);
        }
        assert_eq!(
            std::fs::read_to_string(directory.path().join(MAILBOX_SETTINGS_FILE)).unwrap(),
            r#"{"choice":"operator"}"#
        );
        assert!(!directory.path().join("mailbox-settings.json.tmp").exists());
    }

    #[test]
    fn an_invalid_settings_file_is_the_default() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(MAILBOX_SETTINGS_FILE);
        let local_route = serde_json::json!({
            "choice": "custom",
            "route": {
                "endpoint_id": route_file(3).endpoint_id,
                "direct_addresses": ["127.0.0.1:4433"],
            },
        });
        for contents in [
            b"not json".to_vec(),
            br#"{"choice":"elsewhere"}"#.to_vec(),
            br#"{"choice":"custom","route":{"endpoint_id":"short"}}"#.to_vec(),
            // A route without a relay URL cannot serve public transport.
            serde_json::to_vec(&local_route).unwrap(),
        ] {
            std::fs::write(&path, contents).unwrap();
            let settings =
                DesktopMailboxSettings::open(directory.path(), EndpointMode::Public, None);
            assert_eq!(settings.choice().setting, MailboxSetting::Operator);
        }
        let settings =
            DesktopMailboxSettings::open(directory.path(), EndpointMode::LocalOnly, None);
        assert!(matches!(
            settings.choice().setting,
            MailboxSetting::Custom { .. }
        ));
    }

    #[test]
    fn a_choice_adopts_its_mailbox_or_the_embedded_one() {
        let directory = tempfile::tempdir().unwrap();
        let embedded = route(4);
        let operator = route(5);
        let custom = MailboxChoice::resolve(
            MailboxSetting::Custom {
                route: route_file(6),
            },
            EndpointMode::Public,
        )
        .unwrap();
        let with_operator = DesktopMailboxSettings::open(
            directory.path(),
            EndpointMode::Public,
            Some(operator.clone()),
        );
        let without_operator =
            DesktopMailboxSettings::open(directory.path(), EndpointMode::Public, None);
        let choice = |setting| MailboxChoice::resolve(setting, EndpointMode::Public).unwrap();

        let adopted = with_operator.adopted_for(&choice(MailboxSetting::Operator), &embedded);
        assert_eq!(endpoint_id(&adopted.route), endpoint_id(&operator));
        assert_eq!(adopted.hosted, Some(endpoint_id(&operator)));
        let adopted = without_operator.adopted_for(&choice(MailboxSetting::Operator), &embedded);
        assert_eq!(endpoint_id(&adopted.route), endpoint_id(&embedded));
        assert_eq!(adopted.hosted, None);
        let adopted = with_operator.adopted_for(&choice(MailboxSetting::ThisDevice), &embedded);
        assert_eq!(endpoint_id(&adopted.route), endpoint_id(&embedded));
        assert_eq!(adopted.hosted, None);
        let adopted = with_operator.adopted_for(&custom, &embedded);
        assert_eq!(endpoint_id(&adopted.route), endpoint_id(&route(6)));
        assert_eq!(adopted.hosted, Some(endpoint_id(&route(6))));
    }

    /// A start adopts only a hosted mailbox: with `this_device`, or
    /// `operator` without an operator route, it keeps whatever the card
    /// names, so two devices of one account never rotate the card between
    /// their own embedded mailboxes.
    #[test]
    fn a_start_adopts_only_a_hosted_mailbox() {
        let directory = tempfile::tempdir().unwrap();
        let operator = route(5);
        let with_operator = DesktopMailboxSettings::open(
            directory.path(),
            EndpointMode::Public,
            Some(operator.clone()),
        );
        let adopted = with_operator
            .start_adoption()
            .expect("the operator's mailbox");
        assert_eq!(endpoint_id(&adopted.route), endpoint_id(&operator));
        assert_eq!(adopted.hosted, Some(endpoint_id(&operator)));

        let without_operator =
            DesktopMailboxSettings::open(directory.path(), EndpointMode::Public, None);
        assert!(without_operator.start_adoption().is_none());

        with_operator
            .save(MailboxChoice::resolve(MailboxSetting::ThisDevice, EndpointMode::Public).unwrap())
            .unwrap();
        assert!(with_operator.start_adoption().is_none());
    }

    #[test]
    fn a_custom_route_must_suit_the_transport() {
        let mut local = route_file(7);
        local.relay_urls.clear();
        assert!(matches!(
            MailboxChoice::resolve(
                MailboxSetting::Custom {
                    route: local.clone()
                },
                EndpointMode::Public
            ),
            Err(DesktopStateError::MailboxRouteInvalid)
        ));
        assert!(
            MailboxChoice::resolve(
                MailboxSetting::Custom { route: local },
                EndpointMode::LocalOnly
            )
            .is_ok()
        );
        let mut malformed = route_file(7);
        malformed.endpoint_id = malformed.endpoint_id.to_uppercase();
        assert!(matches!(
            MailboxChoice::resolve(
                MailboxSetting::Custom { route: malformed },
                EndpointMode::LocalOnly
            ),
            Err(DesktopStateError::MailboxRouteInvalid)
        ));
    }

    #[test]
    fn the_operator_route_comes_from_the_environment_then_the_resources() {
        let resources = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let bundled = resources.path().join(OPERATOR_MAILBOX_RESOURCE);
        let named = elsewhere.path().join("operator.json");

        assert_eq!(operator_mailbox_path(None, Some(resources.path())), None);
        assert_eq!(operator_mailbox_path(None, None), None);
        std::fs::write(&bundled, b"{}").unwrap();
        assert_eq!(
            operator_mailbox_path(None, Some(resources.path())),
            Some(bundled.clone())
        );
        assert_eq!(
            operator_mailbox_path(Some(OsString::new()), Some(resources.path())),
            Some(bundled)
        );
        assert_eq!(
            operator_mailbox_path(Some(named.clone().into_os_string()), Some(resources.path())),
            Some(named)
        );
    }

    #[test]
    fn an_unusable_operator_route_is_absent() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(OPERATOR_MAILBOX_RESOURCE);
        assert!(load_operator_mailbox(None, EndpointMode::Public).is_none());
        assert!(load_operator_mailbox(Some(&path), EndpointMode::Public).is_none());

        std::fs::write(&path, serde_json::to_vec(&route_file(8)).unwrap()).unwrap();
        let loaded = load_operator_mailbox(Some(&path), EndpointMode::Public).unwrap();
        assert_eq!(endpoint_id(&loaded), endpoint_id(&route(8)));

        let mut local = route_file(8);
        local.relay_urls.clear();
        std::fs::write(&path, serde_json::to_vec(&local).unwrap()).unwrap();
        assert!(load_operator_mailbox(Some(&path), EndpointMode::Public).is_none());
        assert!(load_operator_mailbox(Some(&path), EndpointMode::LocalOnly).is_some());

        for contents in [
            b"not json".to_vec(),
            br#"{"endpoint_id":"short","relay_urls":["https://relay.example.com/"]}"#.to_vec(),
            br#"{"endpoint_id":"00","unknown":true}"#.to_vec(),
        ] {
            std::fs::write(&path, contents).unwrap();
            assert!(load_operator_mailbox(Some(&path), EndpointMode::LocalOnly).is_none());
        }
    }

    /// A third mailbox while the HubCard's rotation is in its grace is
    /// refused with its typed code before anything changes; switching back
    /// to the mailbox in grace is taken and persisted.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_third_mailbox_during_a_grace_is_refused() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        let node = state
            .app
            .unlock_local_device_platform_user()
            .await
            .unwrap()
            .bind(EndpointMode::LocalOnly)
            .await
            .unwrap();
        for marker in [9, 10] {
            node.prepare_local_hub_card(&state.app, &route(marker), now_ms().unwrap())
                .unwrap();
        }
        node.shutdown().await;
        let settings_path = directory.path().join(MAILBOX_SETTINGS_FILE);

        let settings = state.mailbox_settings().await.unwrap();
        let settings = serde_json::to_value(settings).unwrap();
        assert_eq!(settings["choice"], "operator");
        assert_eq!(settings["effective"], "other");
        assert_eq!(
            settings["effectiveEndpointId"],
            encode_id(endpoint_id(&route(10)).as_bytes())
        );
        assert!(settings["graceEndsAtMs"].as_u64().unwrap() > now_ms().unwrap());

        assert!(matches!(
            state
                .set_mailbox_settings(MailboxSetting::Custom {
                    route: route_file(11),
                })
                .await,
            Err(DesktopStateError::MailboxRotationInGrace)
        ));
        assert!(!settings_path.exists());
        assert_eq!(
            state.mailbox_settings.choice().setting,
            MailboxSetting::Operator
        );

        let settings = state
            .set_mailbox_settings(MailboxSetting::Custom {
                route: route_file(9),
            })
            .await
            .unwrap();
        let settings = serde_json::to_value(settings).unwrap();
        assert_eq!(settings["choice"], "custom");
        assert_eq!(
            settings["customRoute"]["endpoint_id"],
            route_file(9).endpoint_id
        );
        assert_eq!(
            read_setting(&settings_path),
            MailboxSetting::Custom {
                route: route_file(9),
            }
        );
    }
}
