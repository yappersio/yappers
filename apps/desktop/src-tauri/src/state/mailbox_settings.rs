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
//! which the build bundles when the operator provides one. Android, whose
//! resources no file path reaches, compiles that same file in instead. A file
//! that does not read, parse or suit the network's transport is logged and
//! treated as absent; it never stops the app.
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
//! hosted mailbox. `this_device`, and `operator` without an operator route, adopt
//! nothing at a start unless a move to this device's embedded mailbox still
//! waits (see "Which choice wins"): adopting it at every start would have the
//! devices of one account rotate the card back and forth between their own
//! embedded mailboxes, so a start otherwise keeps whatever the card names,
//! and only choosing `this_device` in the settings moves the card to this
//! device's embedded mailbox. The embedded mailbox runs in every case, polled
//! through a rotation's grace. A card that cannot take the chosen mailbox
//! keeps its own, and the settings show why (`AccountMailboxAdoption`). A
//! changed choice restarts a running network with it, after refusing one the
//! card cannot take now (a rotation still in its grace). The local-only
//! network adopts nothing: its card keeps the mailbox it names.
//!
//! ## Which choice wins
//!
//! The devices of one account may choose differently, and a start must not
//! have them rotate the card back and forth. A choice is adopted at a start
//! only until the card has named its mailbox: `mailbox-applied.json` holds
//! the mailbox the card was last seen naming while it was the choice's
//! target, and a saved choice starts without one. A start that finds the card
//! naming another mailbox than the target of a choice it applied before
//! leaves the card alone -- the card moved after this device's choice, so
//! another device chose more recently, and the latest choice wins -- and the
//! settings say so (`changed_elsewhere`). Choosing again in the settings is
//! the explicit move back. A choice saved while the network was down, or
//! before it ever started, is still pending after any number of restarts
//! (`this_device` included), and the next start moves the card
//! (`waits_for_network` until then).
//!
//! ## Probing a custom mailbox
//!
//! A custom route is probed before anything changes (`hub_net::probe_mailbox`,
//! on the transport and relays the account network runs on): one that does
//! not answer within [`MAILBOX_PROBE_TIMEOUT`] is refused with
//! [`DesktopStateError::MailboxUnreachable`], one whose endpoint answers as
//! no Hub mailbox with [`DesktopStateError::MailboxNotAMailbox`]. A card that
//! cannot take the route now is refused first, without a probe.
//! `test_mailbox` probes a route on its own, for the Test button of the
//! settings page.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError, atomic::Ordering},
    time::Duration,
};

use hub_app::{AccountMailboxAdoption, AccountNetworkSupervisor, DefaultMailboxRoute};
use hub_core::ids::IrohEndpointId;
use hub_mailbox::MailboxRouteFile;
use hub_net::{EndpointMode, MailboxProbeError, RelayChoice, probe_mailbox};
use serde::{Deserialize, Serialize};

use crate::network::DesktopNetwork;

use super::settings_file::{read_settings_file, write_settings_file};
use super::{DesktopState, DesktopStateError, encode_id, now_ms};

/// Names the operator's mailbox route file, before the bundled one.
pub(super) const HUB_OPERATOR_MAILBOX_ENV: &str = "HUB_OPERATOR_MAILBOX";

/// The operator's mailbox route file in the app's resource directory.
const OPERATOR_MAILBOX_RESOURCE: &str = "operator-mailbox.json";

/// Where the choice persists, in the data directory.
const MAILBOX_SETTINGS_FILE: &str = "mailbox-settings.json";

/// Where the mailbox the card was last seen naming persists (see the module
/// doc), in the data directory.
const MAILBOX_APPLIED_FILE: &str = "mailbox-applied.json";

/// How long a custom mailbox route has to answer a probe.
const MAILBOX_PROBE_TIMEOUT: Duration = Duration::from_secs(10);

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

/// `mailbox-applied.json`: `{ "mailbox": "<64 lowercase hex>" }`.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AppliedMailbox {
    mailbox: String,
}

/// How the account's HubCard stands with the mailbox a choice moves it to
/// (see "Which choice wins" in the module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CardStanding {
    /// The card names the mailbox, or there is none to move it to, or no card
    /// to move.
    Agrees,
    /// The card names another mailbox, and the move has not landed yet.
    Waiting,
    /// The card named the mailbox once, and names another now: it moved after
    /// this device's choice.
    MovedElsewhere,
}

/// This machine's mailbox choice (see the module doc), held by
/// [`DesktopState`].
pub(super) struct DesktopMailboxSettings {
    path: PathBuf,
    applied_path: PathBuf,
    operator: Option<DefaultMailboxRoute>,
    choice: Mutex<MailboxChoice>,
    /// The mailbox the card was last seen naming while it was the choice's
    /// target (see "Which choice wins" in the module doc).
    applied: Mutex<Option<IrohEndpointId>>,
    #[cfg(test)]
    stubbed_probe: Mutex<Option<StubbedProbe>>,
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
        let applied_path = data_dir.join(MAILBOX_APPLIED_FILE);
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
            applied: Mutex::new(read_applied(&applied_path)),
            path,
            applied_path,
            operator,
            choice: Mutex::new(choice),
            #[cfg(test)]
            stubbed_probe: Mutex::new(None),
        }
    }

    fn choice(&self) -> MailboxChoice {
        self.choice
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Persists `choice` and makes it current. A saved choice has not moved
    /// the card yet, so the mailbox the card was seen naming is forgotten.
    fn save(&self, choice: MailboxChoice) -> Result<(), DesktopStateError> {
        write_setting(&self.path, &choice.setting)
            .map_err(|_| DesktopStateError::MailboxSettingsUnavailable)?;
        *self.choice.lock().unwrap_or_else(PoisonError::into_inner) = choice;
        self.set_applied(None);
        Ok(())
    }

    fn applied(&self) -> Option<IrohEndpointId> {
        *self.applied.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Makes `mailbox` the one the card was last seen naming. A failed write
    /// is logged and costs a start that adopts the choice once more.
    fn set_applied(&self, mailbox: Option<IrohEndpointId>) {
        let mut applied = self.applied.lock().unwrap_or_else(PoisonError::into_inner);
        if *applied != mailbox {
            write_applied(&self.applied_path, mailbox);
            *applied = mailbox;
        }
    }

    /// Notes that the card names `card`: once it is the choice's `target`,
    /// the choice has moved the card.
    fn note_card(&self, target: IrohEndpointId, card: IrohEndpointId) {
        if card == target {
            self.set_applied(Some(target));
        }
    }

    /// How the card, naming `card`, stands with `target`, the mailbox the
    /// choice moves it to.
    fn standing(
        &self,
        target: Option<IrohEndpointId>,
        card: Option<IrohEndpointId>,
    ) -> CardStanding {
        match (target, card) {
            (Some(target), Some(card)) if target != card => {
                if self.applied() == Some(target) {
                    CardStanding::MovedElsewhere
                } else {
                    CardStanding::Waiting
                }
            }
            _ => CardStanding::Agrees,
        }
    }

    /// What every network start has the account's HubCard adopt, given the
    /// mailbox `card` it names now (`None` before it has a card):
    ///
    /// - the chosen hosted mailbox -- at every start, so a changed route file
    ///   reaches the card -- unless the card moved elsewhere after this
    ///   device applied the choice;
    /// - this device's `embedded` mailbox for `this_device`, only while the
    ///   move to it waits;
    /// - nothing otherwise: a start keeps whatever the card names (its own,
    ///   one inherited when this device was paired, or the embedded
    ///   fallback). Adopting this device's embedded mailbox at every start
    ///   would have the devices of one account rotate the card back and forth
    ///   between their own embedded mailboxes.
    pub(super) fn start_adoption(
        &self,
        embedded: &DefaultMailboxRoute,
        card: Option<IrohEndpointId>,
    ) -> Option<DefaultMailboxRoute> {
        let choice = self.choice();
        let target = self.target(&choice, embedded)?;
        let target_id = endpoint_id(target);
        let standing = self.standing(Some(target_id), card);
        if standing == CardStanding::MovedElsewhere {
            return None;
        }
        match self.hosted(&choice) {
            Some(route) => Some(route.clone()),
            None => (standing == CardStanding::Waiting).then(|| embedded.clone()),
        }
    }

    /// What a choice the user just made has the card adopt: its hosted
    /// mailbox, or this device's embedded one (`embedded`) -- leaving a hosted
    /// mailbox for this device is an explicit move, unlike a start.
    pub(super) fn chosen_adoption(&self, embedded: &DefaultMailboxRoute) -> DefaultMailboxRoute {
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

    /// The mailbox `choice` moves the card to: its hosted one, or `embedded`
    /// for `this_device`; `None` for `operator` without an operator route,
    /// which moves nothing.
    fn target<'a>(
        &'a self,
        choice: &'a MailboxChoice,
        embedded: &'a DefaultMailboxRoute,
    ) -> Option<&'a DefaultMailboxRoute> {
        match self.hosted(choice) {
            Some(route) => Some(route),
            None if choice.setting == MailboxSetting::ThisDevice => Some(embedded),
            None => None,
        }
    }

    /// The mailbox `choice` adopts: its hosted one, else `embedded`.
    fn adopted_for(
        &self,
        choice: &MailboxChoice,
        embedded: &DefaultMailboxRoute,
    ) -> DefaultMailboxRoute {
        self.hosted(choice).unwrap_or(embedded).clone()
    }

    /// Has the next probe answer as `probe` says, whatever the route.
    #[cfg(test)]
    pub(super) fn stub_probe(&self, probe: StubbedProbe) {
        *self
            .stubbed_probe
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(probe);
    }

    #[cfg(test)]
    fn stubbed_probe(&self) -> Option<StubbedProbe> {
        *self
            .stubbed_probe
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// What a probe stubbed for a test answers.
#[cfg(test)]
#[derive(Clone, Copy, Debug)]
pub(super) enum StubbedProbe {
    Answers,
    Silent,
    NoMailbox,
}

#[cfg(test)]
impl StubbedProbe {
    fn answer(self) -> Result<Duration, DesktopStateError> {
        match self {
            Self::Answers => Ok(Duration::from_millis(42)),
            Self::Silent => Err(DesktopStateError::MailboxUnreachable),
            Self::NoMailbox => Err(DesktopStateError::MailboxNotAMailbox),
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
        let card_id = card.map(|(current, _)| current);
        let adopted = embedded
            .as_ref()
            .map(|embedded| settings.adopted_for(&choice, embedded));
        let effective = card_id.or_else(|| {
            let route = if mode == EndpointMode::LocalOnly {
                embedded.as_ref()
            } else {
                adopted.as_ref()
            };
            route.map(endpoint_id)
        });
        let operator_unavailable =
            choice.setting == MailboxSetting::Operator && settings.operator.is_none();
        let target = embedded
            .as_ref()
            .and_then(|embedded| settings.target(&choice, embedded))
            .map(endpoint_id);
        let standing = if mode == EndpointMode::LocalOnly {
            CardStanding::Agrees
        } else {
            settings.standing(target, card_id)
        };
        let reason = fallback_reason(operator_unavailable, adoption, standing);
        let kinds = [
            (
                adopted.as_ref().map(endpoint_id),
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
            fallback_reason: reason.map(MailboxFallbackReason::code),
            grace_ends_at_ms: card.and_then(|(_, grace)| grace),
        })
    }

    /// Persists `setting` and applies it (see the module doc): refused with
    /// [`DesktopStateError::MailboxRotationInGrace`], before anything
    /// changes, when the account's HubCard cannot take its mailbox now, with
    /// [`DesktopStateError::MailboxRouteInvalid`] for an unusable custom
    /// route, and with [`DesktopStateError::MailboxUnreachable`] or
    /// [`DesktopStateError::MailboxNotAMailbox`] for a custom route that
    /// does not answer as a mailbox. A running network restarts with it,
    /// keeping the network state the frontend reads current through the
    /// restart; without one, the choice waits for the next start.
    pub async fn set_mailbox_settings(
        &self,
        setting: MailboxSetting,
    ) -> Result<MailboxSettingsResponse, DesktopStateError> {
        self.apply_mailbox_setting(setting, None).await?;
        self.mailbox_settings().await
    }

    /// [`Self::set_mailbox_settings`] without its answer, and with `relays`,
    /// the relay choice a server link brings (`server_link.rs`): once the
    /// mailbox is taken, a changed relay choice is saved and applied in the
    /// same restart, as `set_relay_settings` would apply it.
    pub(super) async fn apply_mailbox_setting(
        &self,
        setting: MailboxSetting,
        relays: Option<RelayChoice>,
    ) -> Result<(), DesktopStateError> {
        let generation = {
            let _operation = self.operations.lock().await;
            if self.shutting_down.load(Ordering::Acquire) {
                return Err(DesktopStateError::MailboxSettingsUnavailable);
            }
            self.network_generation_value.load(Ordering::Acquire)
        };
        // The probe can take seconds, so it runs before any lock is held.
        if let MailboxSetting::Custom { route } = &setting {
            self.vet_custom_mailbox(route).await?;
        }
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
            let previous_relays = self.relay_settings.choice();
            let relays_changed = match relays {
                Some(relays) => self.relay_settings.apply_changed(relays, &mut network)?,
                None => false,
            };
            if let Err(error) = self.mailbox_settings.save(choice) {
                // All or nothing: a server link's relays go back when its
                // mailbox cannot be saved.
                if relays_changed
                    && let Err(restore) = self
                        .relay_settings
                        .apply_changed(previous_relays, &mut network)
                {
                    eprintln!("Hub desktop could not restore the relay choice: {restore:?}");
                }
                return Err(error);
            }
            let public = mode != EndpointMode::LocalOnly;
            match embedded.as_ref() {
                // The local-only network, and one never configured, adopt
                // nothing; the choice applies once a public one starts.
                Some(embedded) if public => {
                    network
                        .set_adopted_mailbox(Some(self.mailbox_settings.chosen_adoption(embedded)));
                    let restarted = self
                        .restart_network_for_settings(&mut network, generation)
                        .await;
                    self.note_mailbox_applied(&network);
                    restarted
                }
                // Changed relays restart a public network on their own.
                _ if public && relays_changed => {
                    self.restart_network_for_settings(&mut network, generation)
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
        Ok(())
    }

    /// Probes `route` alone (see the module doc); a route the network's
    /// transport cannot use binds nothing. Answers with the test's outcome,
    /// never fails.
    pub async fn test_mailbox(&self, route: MailboxRouteFile) -> MailboxTestResponse {
        if self.shutting_down.load(Ordering::Acquire) {
            return MailboxTestResponse::failed("unavailable");
        }
        let mode = self.network.lock().await.endpoint_mode();
        let Ok(choice) = MailboxChoice::resolve(MailboxSetting::Custom { route }, mode) else {
            return MailboxTestResponse::failed("invalid_route");
        };
        let Some(route) = self.mailbox_settings.hosted(&choice) else {
            return MailboxTestResponse::failed("invalid_route");
        };
        match self.probe_mailbox_route(route, mode).await {
            Ok(took) => MailboxTestResponse::answered(took),
            Err(DesktopStateError::MailboxUnreachable) => {
                MailboxTestResponse::failed("unreachable")
            }
            Err(DesktopStateError::MailboxNotAMailbox) => {
                MailboxTestResponse::failed("not_a_mailbox")
            }
            Err(_) => MailboxTestResponse::failed("unavailable"),
        }
    }

    /// Refuses a custom route the account cannot use now, before anything is
    /// locked or changed: one the network's transport cannot use, one the
    /// card cannot take yet (its rotation is in a grace; asked before the
    /// probe, which would only wait), and one that does not answer.
    async fn vet_custom_mailbox(&self, route: &MailboxRouteFile) -> Result<(), DesktopStateError> {
        let mode = self.network.lock().await.endpoint_mode();
        let setting = MailboxSetting::Custom {
            route: route.clone(),
        };
        let choice = MailboxChoice::resolve(setting, mode)?;
        let Some(target) = self.mailbox_settings.hosted(&choice) else {
            return Ok(());
        };
        let adoption =
            AccountNetworkSupervisor::check_mailbox_adoption(&self.app, target, now_ms()?)
                .map_err(|_| DesktopStateError::MailboxSettingsUnavailable)?;
        if matches!(adoption, AccountMailboxAdoption::RotationInGrace { .. }) {
            return Err(DesktopStateError::MailboxRotationInGrace);
        }
        self.probe_mailbox_route(target, mode).await.map(|_| ())
    }

    /// Asks `route` whether it answers as a mailbox, over `mode`'s transport
    /// and the relays this machine chose; the time the answer took.
    async fn probe_mailbox_route(
        &self,
        route: &DefaultMailboxRoute,
        mode: EndpointMode,
    ) -> Result<Duration, DesktopStateError> {
        #[cfg(test)]
        if let Some(stubbed) = self.mailbox_settings.stubbed_probe() {
            return stubbed.answer();
        }
        let relays = self.relay_settings.choice();
        match probe_mailbox(route.destination(), mode, &relays, MAILBOX_PROBE_TIMEOUT).await {
            Ok(took) => Ok(took),
            Err(MailboxProbeError::Unreachable) => Err(DesktopStateError::MailboxUnreachable),
            Err(MailboxProbeError::NotAMailbox(error)) => {
                eprintln!("Hub desktop mailbox test: the route answers as no mailbox: {error}");
                Err(DesktopStateError::MailboxNotAMailbox)
            }
            Err(MailboxProbeError::Bind(error)) => {
                eprintln!("Hub desktop mailbox test could not start: {error}");
                Err(DesktopStateError::MailboxSettingsUnavailable)
            }
        }
    }

    /// What a network start has the account's HubCard adopt (see
    /// [`DesktopMailboxSettings::start_adoption`]): `embedded` is this
    /// device's own mailbox.
    pub(super) fn start_mailbox_adoption(
        &self,
        embedded: &DefaultMailboxRoute,
    ) -> Option<DefaultMailboxRoute> {
        let card = self.card_mailboxes().ok()?.map(|(current, _)| current);
        self.mailbox_settings
            .start_adoption(embedded, card)
            .or_else(|| {
                // The same embedded endpoint can acquire different address hints after a privacy
                // change. Refresh our own mailbox's hints without moving another device's mailbox.
                (card == Some(endpoint_id(embedded))).then(|| embedded.clone())
            })
    }

    /// Notes that the card names the choice's mailbox, once it does, after a
    /// start of `network` (see "Which choice wins" in the module doc).
    pub(super) fn note_mailbox_applied(&self, network: &DesktopNetwork) {
        self.push_settings.network_changed();
        if network.endpoint_mode() == EndpointMode::LocalOnly {
            return;
        }
        let Some(embedded) = network.embedded_mailbox() else {
            return;
        };
        let choice = self.mailbox_settings.choice();
        let Some(target) = self.mailbox_settings.target(&choice, embedded) else {
            return;
        };
        if let Ok(Some((card, _))) = self.card_mailboxes() {
            self.mailbox_settings.note_card(endpoint_id(target), card);
        }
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
    /// The choice is saved, and the next network start moves the card.
    WaitsForNetwork,
    /// The card named the chosen mailbox and was moved to another after
    /// that, so another device of the account chose more recently.
    ChangedElsewhere,
}

impl MailboxFallbackReason {
    const fn code(self) -> &'static str {
        match self {
            Self::OperatorUnavailable => "operator_unavailable",
            Self::RotationInGrace => "rotation_in_grace",
            Self::NotAdopted => "mailbox_not_adopted",
            Self::WaitsForNetwork => "waits_for_network",
            Self::ChangedElsewhere => "changed_elsewhere",
        }
    }
}

/// Why the card names another mailbox than the chosen one, if it does: this
/// build has no operator mailbox; the running network's start found the
/// card in a rotation's grace, or could not prepare it; or, without that
/// word from a running network, the move waits for a start or another device
/// moved the card since.
fn fallback_reason(
    operator_unavailable: bool,
    adoption: Option<AccountMailboxAdoption>,
    standing: CardStanding,
) -> Option<MailboxFallbackReason> {
    if operator_unavailable {
        return Some(MailboxFallbackReason::OperatorUnavailable);
    }
    match adoption {
        Some(AccountMailboxAdoption::RotationInGrace { .. }) => {
            Some(MailboxFallbackReason::RotationInGrace)
        }
        Some(AccountMailboxAdoption::Refused) => Some(MailboxFallbackReason::NotAdopted),
        Some(AccountMailboxAdoption::Adopted) => None,
        None => match standing {
            CardStanding::Agrees => None,
            CardStanding::Waiting => Some(MailboxFallbackReason::WaitsForNetwork),
            CardStanding::MovedElsewhere => Some(MailboxFallbackReason::ChangedElsewhere),
        },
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
    usable_operator_route(MailboxRouteFile::read(path), path.display(), mode)
}

/// The operator's route file embedded in mobile builds, where a bundled
/// resource path is not guaranteed to be a readable file.
#[cfg(any(test, target_os = "android", target_os = "ios"))]
const EMBEDDED_OPERATOR_MAILBOX: &[u8] = include_bytes!("../../operator/operator-mailbox.json");

/// The embedded operator's mailbox for `mode`'s transport, read like the
/// bundled file: one that does not parse or suit the transport is logged and none.
#[cfg(any(test, target_os = "android", target_os = "ios"))]
pub(super) fn load_embedded_operator_mailbox(mode: EndpointMode) -> Option<DefaultMailboxRoute> {
    usable_operator_route(
        MailboxRouteFile::decode(EMBEDDED_OPERATOR_MAILBOX),
        "embedded in the build",
        mode,
    )
}

fn usable_operator_route(
    file: Result<MailboxRouteFile, hub_mailbox::MailboxRouteFileError>,
    source: impl std::fmt::Display,
    mode: EndpointMode,
) -> Option<DefaultMailboxRoute> {
    let route = file
        .and_then(|route| route.endpoint_addr_for(mode))
        .map_err(|error| error.to_string())
        .and_then(|address| {
            DefaultMailboxRoute::from_endpoint_addr(address).map_err(|error| error.to_string())
        });
    match route {
        Ok(route) => Some(route),
        Err(error) => {
            eprintln!(
                "Hub desktop operator mailbox route {source} is unusable and ignored: {error}"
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

/// The mailbox `path` holds; none when there is no file, and, logged, when
/// it does not read, parse or name a mailbox.
fn read_applied(path: &Path) -> Option<IrohEndpointId> {
    let stored = match read_settings_file::<AppliedMailbox>(path) {
        Ok(stored) => stored?,
        Err(error) => {
            eprintln!("Hub desktop applied mailbox unreadable, ignored: {error}");
            return None;
        }
    };
    let bytes: [u8; 32] = data_encoding::HEXLOWER
        .decode(stored.mailbox.as_bytes())
        .ok()?
        .try_into()
        .ok()?;
    Some(IrohEndpointId::from_bytes(bytes))
}

/// Writes `mailbox` to `path` durably, or removes the file for none. A
/// failure is logged: the marker only spares a start one more adoption.
fn write_applied(path: &Path, mailbox: Option<IrohEndpointId>) {
    let written = match mailbox {
        Some(mailbox) => write_settings_file(
            path,
            &AppliedMailbox {
                mailbox: encode_id(mailbox.as_bytes()),
            },
        ),
        None => match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        },
    };
    if let Err(error) = written {
        eprintln!("Hub desktop could not save the applied mailbox: {error}");
    }
}

// -- Response DTOs --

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
    /// `operator_unavailable`, `rotation_in_grace`, `mailbox_not_adopted`,
    /// `waits_for_network` or `changed_elsewhere` while the card names
    /// another mailbox than the chosen one.
    fallback_reason: Option<&'static str>,
    /// When the grace of the card's latest rotation ends, while it lasts.
    grace_ends_at_ms: Option<u64>,
}

/// One mailbox test: `ok` with the time the probe took, or an `error` of
/// `invalid_route`, `unreachable`, `not_a_mailbox` or `unavailable`.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailboxTestResponse {
    ok: bool,
    connect_ms: Option<u64>,
    error: Option<&'static str>,
}

impl MailboxTestResponse {
    fn answered(took: Duration) -> Self {
        Self {
            ok: true,
            connect_ms: Some(u64::try_from(took.as_millis()).unwrap_or(u64::MAX)),
            error: None,
        }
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

    fn choice(setting: MailboxSetting) -> MailboxChoice {
        MailboxChoice::resolve(setting, EndpointMode::Public).unwrap()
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

        let adopted = with_operator.adopted_for(&choice(MailboxSetting::Operator), &embedded);
        assert_eq!(endpoint_id(&adopted), endpoint_id(&operator));
        let adopted = without_operator.adopted_for(&choice(MailboxSetting::Operator), &embedded);
        assert_eq!(endpoint_id(&adopted), endpoint_id(&embedded));
        let adopted = with_operator.adopted_for(&choice(MailboxSetting::ThisDevice), &embedded);
        assert_eq!(endpoint_id(&adopted), endpoint_id(&embedded));
        let adopted = with_operator.adopted_for(&custom, &embedded);
        assert_eq!(endpoint_id(&adopted), endpoint_id(&route(6)));
    }

    /// A start adopts a hosted mailbox, and keeps whatever the card names
    /// with `this_device` or `operator` without an operator route -- so two
    /// devices of one account never rotate the card between their own
    /// embedded mailboxes -- unless a move to this device waits.
    #[test]
    fn a_start_adopts_a_hosted_mailbox_and_moves_to_this_device_only_when_asked() {
        let directory = tempfile::tempdir().unwrap();
        let embedded = route(4);
        let operator = route(5);
        let elsewhere = Some(endpoint_id(&route(9)));
        let with_operator = DesktopMailboxSettings::open(
            directory.path(),
            EndpointMode::Public,
            Some(operator.clone()),
        );
        for card in [None, elsewhere, Some(endpoint_id(&operator))] {
            let adopted = with_operator
                .start_adoption(&embedded, card)
                .expect("the operator's mailbox");
            assert_eq!(endpoint_id(&adopted), endpoint_id(&operator));
        }

        let without_operator =
            DesktopMailboxSettings::open(directory.path(), EndpointMode::Public, None);
        for card in [None, elsewhere, Some(endpoint_id(&embedded))] {
            assert!(without_operator.start_adoption(&embedded, card).is_none());
        }

        // This device only: nothing to move while the card names this
        // device's mailbox, or none yet.
        with_operator
            .save(choice(MailboxSetting::ThisDevice))
            .unwrap();
        assert!(with_operator.start_adoption(&embedded, None).is_none());
        assert!(
            with_operator
                .start_adoption(&embedded, Some(endpoint_id(&embedded)))
                .is_none()
        );
        let moved = with_operator
            .start_adoption(&embedded, elsewhere)
            .expect("the move to this device waits");
        assert_eq!(endpoint_id(&moved), endpoint_id(&embedded));
    }

    /// The choice of `this_device`, made while the network was down: the
    /// card still names another mailbox at every restart until a start moves
    /// it, and then no start moves it again.
    #[test]
    fn this_device_chosen_while_the_network_was_down_survives_restarts() {
        let directory = tempfile::tempdir().unwrap();
        let embedded = route(4);
        let operator = route(5);
        let operator_id = endpoint_id(&operator);
        let open = || {
            DesktopMailboxSettings::open(
                directory.path(),
                EndpointMode::Public,
                Some(operator.clone()),
            )
        };
        open().save(choice(MailboxSetting::ThisDevice)).unwrap();

        for _ in 0..3 {
            let restarted = open();
            let moved = restarted
                .start_adoption(&embedded, Some(operator_id))
                .expect("the move to this device still waits");
            assert_eq!(endpoint_id(&moved), endpoint_id(&embedded));
        }

        // A start moves the card, and notes it.
        let started = open();
        started.note_card(endpoint_id(&embedded), endpoint_id(&embedded));
        assert_eq!(open().applied(), Some(endpoint_id(&embedded)));
        assert!(
            open()
                .start_adoption(&embedded, Some(endpoint_id(&embedded)))
                .is_none()
        );
    }

    /// Once the card has named the choice's mailbox, a start that finds it
    /// moved leaves it alone: another device chose later. Choosing again is
    /// the explicit move back.
    #[test]
    fn a_card_moved_by_another_device_is_left_alone_until_the_choice_is_made_again() {
        let directory = tempfile::tempdir().unwrap();
        let embedded = route(4);
        let operator = route(5);
        let operator_id = endpoint_id(&operator);
        let other_id = endpoint_id(&route(9));
        let settings = DesktopMailboxSettings::open(
            directory.path(),
            EndpointMode::Public,
            Some(operator.clone()),
        );

        // Before the card names the operator's mailbox: adopted.
        assert!(settings.start_adoption(&embedded, Some(other_id)).is_some());
        settings.note_card(operator_id, other_id);
        assert_eq!(settings.applied(), None);
        settings.note_card(operator_id, operator_id);
        assert_eq!(settings.applied(), Some(operator_id));
        assert_eq!(
            settings.standing(Some(operator_id), Some(other_id)),
            CardStanding::MovedElsewhere
        );

        // The card moved: left alone, across restarts too.
        for _ in 0..2 {
            let reopened = DesktopMailboxSettings::open(
                directory.path(),
                EndpointMode::Public,
                Some(operator.clone()),
            );
            assert!(reopened.start_adoption(&embedded, Some(other_id)).is_none());
        }
        // While it names the mailbox, a start refreshes it as before.
        assert!(
            settings
                .start_adoption(&embedded, Some(operator_id))
                .is_some()
        );

        // Choosing the same mailbox again forgets the old note.
        settings.save(choice(MailboxSetting::Operator)).unwrap();
        assert_eq!(settings.applied(), None);
        assert!(!directory.path().join(MAILBOX_APPLIED_FILE).exists());
        assert_eq!(
            settings.standing(Some(operator_id), Some(other_id)),
            CardStanding::Waiting
        );
        assert!(settings.start_adoption(&embedded, Some(other_id)).is_some());
    }

    /// Two devices of one account with different hosted choices, one card:
    /// the card changes when a device is asked to choose, never at a start.
    #[test]
    fn two_devices_with_different_hosted_choices_do_not_flip_the_card() {
        struct Device {
            _directory: tempfile::TempDir,
            settings: DesktopMailboxSettings,
            embedded: DefaultMailboxRoute,
        }

        impl Device {
            fn new(marker: u8, operator: Option<DefaultMailboxRoute>) -> Self {
                let directory = tempfile::tempdir().unwrap();
                let settings =
                    DesktopMailboxSettings::open(directory.path(), EndpointMode::Public, operator);
                Self {
                    _directory: directory,
                    settings,
                    embedded: route(marker),
                }
            }

            /// Notes what a start or an explicit move left on the card.
            fn note(&self, card: Option<IrohEndpointId>) {
                let choice = self.settings.choice();
                if let (Some(target), Some(card)) =
                    (self.settings.target(&choice, &self.embedded), card)
                {
                    self.settings.note_card(endpoint_id(target), card);
                }
            }

            /// A network start of this device on the account's `card`.
            fn start(&self, card: &mut Option<IrohEndpointId>, moves: &mut usize) {
                if let Some(adopted) = self.settings.start_adoption(&self.embedded, *card) {
                    let next = Some(endpoint_id(&adopted));
                    *moves += usize::from(next != *card);
                    *card = next;
                }
                self.note(*card);
            }

            /// The choice made in the settings while the network runs.
            fn choose(
                &self,
                setting: MailboxSetting,
                card: &mut Option<IrohEndpointId>,
                moves: &mut usize,
            ) {
                self.settings.save(choice(setting)).unwrap();
                let next = Some(endpoint_id(&self.settings.chosen_adoption(&self.embedded)));
                *moves += usize::from(next != *card);
                *card = next;
                self.note(*card);
            }
        }

        let operator = route(5);
        let custom = route(6);
        let first = Device::new(10, Some(operator.clone()));
        let second = Device::new(11, Some(operator.clone()));
        let mut card = None;
        let mut moves = 0;

        first.start(&mut card, &mut moves);
        assert_eq!(card, Some(endpoint_id(&operator)));
        second.start(&mut card, &mut moves);
        assert_eq!(moves, 1, "the operator's mailbox is adopted once");

        // The second device chooses a custom mailbox, the latest choice.
        second.choose(
            MailboxSetting::Custom {
                route: route_file(6),
            },
            &mut card,
            &mut moves,
        );
        assert_eq!(card, Some(endpoint_id(&custom)));
        assert_eq!(moves, 2);

        // Any number of starts on either device leave the card where the
        // latest choice put it.
        for _ in 0..3 {
            first.start(&mut card, &mut moves);
            second.start(&mut card, &mut moves);
        }
        assert_eq!(card, Some(endpoint_id(&custom)));
        assert_eq!(moves, 2, "no start rotated the card");

        // The first device chooses again and now wins.
        first.choose(MailboxSetting::Operator, &mut card, &mut moves);
        assert_eq!(card, Some(endpoint_id(&operator)));
        for _ in 0..3 {
            second.start(&mut card, &mut moves);
            first.start(&mut card, &mut moves);
        }
        assert_eq!(card, Some(endpoint_id(&operator)));
        assert_eq!(moves, 3);
    }

    #[test]
    fn the_applied_mailbox_reads_back_and_a_bad_file_names_none() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(MAILBOX_APPLIED_FILE);
        assert_eq!(read_applied(&path), None);

        let mailbox = endpoint_id(&route(7));
        write_applied(&path, Some(mailbox));
        assert_eq!(read_applied(&path), Some(mailbox));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            format!(r#"{{"mailbox":"{}"}}"#, encode_id(mailbox.as_bytes()))
        );
        assert!(!directory.path().join("mailbox-applied.json.tmp").exists());
        write_applied(&path, None);
        assert!(!path.exists());
        write_applied(&path, None);

        for contents in [
            b"not json".to_vec(),
            br#"{"mailbox":"short"}"#.to_vec(),
            br#"{"mailbox":"zz"}"#.to_vec(),
            br#"{"mailbox":null}"#.to_vec(),
            format!(r#"{{"mailbox":"{}","other":1}}"#, "a".repeat(64)).into_bytes(),
        ] {
            std::fs::write(&path, &contents).unwrap();
            assert_eq!(
                read_applied(&path),
                None,
                "{}",
                String::from_utf8_lossy(&contents)
            );
        }
    }

    #[test]
    fn the_settings_say_why_the_card_names_another_mailbox() {
        use AccountMailboxAdoption::{Adopted, Refused, RotationInGrace};
        use CardStanding::{Agrees, MovedElsewhere, Waiting};

        let grace = RotationInGrace {
            grace_ends_at_ms: 1,
        };
        let cases = [
            (false, None, Agrees, None),
            (false, None, Waiting, Some("waits_for_network")),
            (false, None, MovedElsewhere, Some("changed_elsewhere")),
            // A running network's own word comes first.
            (false, Some(grace), Waiting, Some("rotation_in_grace")),
            (
                false,
                Some(Refused),
                MovedElsewhere,
                Some("mailbox_not_adopted"),
            ),
            (false, Some(Adopted), Waiting, None),
            // A build without an operator's mailbox explains itself.
            (true, Some(grace), Waiting, Some("operator_unavailable")),
            (true, None, Agrees, Some("operator_unavailable")),
        ];
        for (operator_unavailable, adoption, standing, expected) in cases {
            assert_eq!(
                fallback_reason(operator_unavailable, adoption, standing)
                    .map(MailboxFallbackReason::code),
                expected,
                "{operator_unavailable} {adoption:?} {standing:?}"
            );
        }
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
    fn the_embedded_operator_route_is_the_bundled_file() {
        let file = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/operator/operator-mailbox.json"
        );
        let bundled = std::fs::read(file).unwrap();
        assert_eq!(EMBEDDED_OPERATOR_MAILBOX, bundled.as_slice());
        let embedded = load_embedded_operator_mailbox(EndpointMode::Public).unwrap();
        let id = endpoint_id(&embedded);
        let route = MailboxRouteFile::decode(&bundled).unwrap();
        assert_eq!(
            data_encoding::HEXLOWER.encode(id.as_bytes()),
            route.endpoint_id
        );
        assert!(load_embedded_operator_mailbox(EndpointMode::LocalOnly).is_some());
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

    /// A custom route the probe finds silent, or no mailbox, is refused
    /// before anything is saved; one that answers is taken and persisted.
    #[tokio::test]
    async fn a_custom_route_that_does_not_answer_is_refused_before_anything_changes() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        let path = state.app.store().data_dir().join(MAILBOX_SETTINGS_FILE);
        let custom = MailboxSetting::Custom {
            route: route_file(12),
        };

        state.mailbox_settings.stub_probe(StubbedProbe::Silent);
        assert!(matches!(
            state.set_mailbox_settings(custom.clone()).await,
            Err(DesktopStateError::MailboxUnreachable)
        ));
        state.mailbox_settings.stub_probe(StubbedProbe::NoMailbox);
        assert!(matches!(
            state.set_mailbox_settings(custom.clone()).await,
            Err(DesktopStateError::MailboxNotAMailbox)
        ));
        assert!(!path.exists());
        assert_eq!(
            state.mailbox_settings.choice().setting,
            MailboxSetting::Operator
        );

        state.mailbox_settings.stub_probe(StubbedProbe::Answers);
        let settings = state.set_mailbox_settings(custom.clone()).await.unwrap();
        let settings = serde_json::to_value(settings).unwrap();
        assert_eq!(settings["choice"], "custom");
        assert_eq!(read_setting(&path), custom);
    }

    /// Only a custom route is probed: the operator's mailbox is the build's
    /// own, and this device's answers by being here.
    #[tokio::test]
    async fn only_a_custom_route_is_probed() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.mailbox_settings.stub_probe(StubbedProbe::Silent);

        for setting in [MailboxSetting::ThisDevice, MailboxSetting::Operator] {
            let settings = state.set_mailbox_settings(setting.clone()).await.unwrap();
            let settings = serde_json::to_value(settings).unwrap();
            assert_eq!(settings["choice"], setting.code());
        }
    }

    /// `route` tested on `state`, as the command answers it.
    async fn tested(state: &DesktopState, route: MailboxRouteFile) -> serde_json::Value {
        serde_json::to_value(state.test_mailbox(route).await).unwrap()
    }

    #[tokio::test]
    async fn a_route_test_says_why_it_fails() {
        let directory = tempfile::tempdir().unwrap();
        let state = DesktopState::open(Some(directory.path())).unwrap();

        state.mailbox_settings.stub_probe(StubbedProbe::Answers);
        assert_eq!(
            tested(&state, route_file(13)).await,
            serde_json::json!({ "ok": true, "connectMs": 42, "error": null })
        );
        for (probe, error) in [
            (StubbedProbe::Silent, "unreachable"),
            (StubbedProbe::NoMailbox, "not_a_mailbox"),
        ] {
            state.mailbox_settings.stub_probe(probe);
            assert_eq!(
                tested(&state, route_file(13)).await,
                serde_json::json!({ "ok": false, "connectMs": null, "error": error })
            );
        }

        // A route public transport cannot use is refused before any probe.
        state.mailbox_settings.stub_probe(StubbedProbe::Answers);
        let mut local = route_file(13);
        local.relay_urls.clear();
        assert_eq!(
            tested(&state, local).await,
            serde_json::json!({ "ok": false, "connectMs": null, "error": "invalid_route" })
        );
    }

    /// A third mailbox while the HubCard's rotation is in its grace is
    /// refused with its typed code before anything changes, and before the
    /// route is probed; switching back to the mailbox in grace is taken and
    /// persisted.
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

        // A silent probe would refuse the route as unreachable if it ran
        // first.
        state.mailbox_settings.stub_probe(StubbedProbe::Silent);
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

        state.mailbox_settings.stub_probe(StubbedProbe::Answers);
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
