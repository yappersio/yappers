//! One headless G4 node: a fresh account on its own data directory running
//! the product's account network runtime exactly as the desktop starts it
//! (`AccountNetworkSupervisor` with the chosen endpoint mode and relays),
//! with its own embedded mailbox or a hub-mailbox route file.

use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use hub_app::{
    AccountInitializationOutcome, AccountNetworkRuntimeConfig, AccountNetworkSupervisor,
    DefaultMailboxRoute, HubApp,
};
use hub_core::ids::{AccountId, IrohEndpointId};
use hub_crypto::DeviceKeyBundle;
use hub_mailbox::{MailboxService, MailboxServiceConfig};
use hub_net::{RelayRouteStatus, RelayStatusPublisher};

use super::{G4Error, relay::Forwarder, scenario::RunPlan};

use crate::commands::hub_key::load_mailbox_route;

/// Bound on the account endpoint coming online (a home relay connected).
const TRANSPORT_READY_TIMEOUT: Duration = Duration::from_secs(60);
/// Bound on the embedded mailbox's endpoint coming online, so the route
/// its HubCard names carries a relay URL.
const MAILBOX_ONLINE_TIMEOUT: Duration = Duration::from_secs(30);
/// The embedded mailbox's directory inside the node's data directory.
const EMBEDDED_MAILBOX_DIRECTORY: &str = "mailbox";

pub struct G4Node {
    pub app: Arc<HubApp>,
    pub supervisor: AccountNetworkSupervisor,
    pub device: Arc<DeviceKeyBundle>,
    pub account_id: AccountId,
    relay_status: RelayStatusPublisher,
    mailbox: Option<MailboxService>,
    /// Held for its drop, which stops it.
    _forwarder: Option<Forwarder>,
}

impl G4Node {
    /// Creates a fresh account in `data_dir`, which must be new or empty,
    /// and starts its network. The account is protected by the operating
    /// system user, as the desktop's is; its recovery words are never
    /// shown or kept anywhere else.
    pub async fn start(
        plan: &RunPlan,
        data_dir: &Path,
        mailbox_config: Option<&Path>,
    ) -> Result<Self, G4Error> {
        prepare_fresh_dir(data_dir)?;
        let forwarder = match plan.relay_via {
            Some(target) => Some(Forwarder::start(target).await?),
            None => None,
        };
        let app = Arc::new(HubApp::open(Some(data_dir))?);
        match app.create_account_platform_user(None).await? {
            AccountInitializationOutcome::Ready(_) => {}
            AccountInitializationOutcome::RecoveryRequired { error, .. } => {
                return Err(error.into());
            }
        }
        let (mailbox, route) = match mailbox_config {
            Some(path) => (None, load_mailbox_route(Some(path))?),
            None => {
                let mailbox_dir = data_dir.join(EMBEDDED_MAILBOX_DIRECTORY);
                let config =
                    MailboxServiceConfig::load_or_create(Some(mailbox_dir.as_path()), plan.mode)?;
                let service = MailboxService::start(config).await?;
                let _ =
                    tokio::time::timeout(MAILBOX_ONLINE_TIMEOUT, service.wait_until_online()).await;
                let route = DefaultMailboxRoute::from_endpoint_addr(service.endpoint_addr())?;
                (Some(service), route)
            }
        };
        // A mailbox from a route file is a hosted one, which the account's
        // Space routes advertise, as the desktop does for a chosen hosted
        // mailbox; an embedded one is never advertised.
        let hosted_mailbox =
            mailbox_config.map(|_| IrohEndpointId::from_bytes(*route.destination().id.as_bytes()));
        let relay_status = RelayStatusPublisher::default();
        let started = AccountNetworkSupervisor::start_with_config(
            Arc::clone(&app),
            plan.mode,
            route,
            AccountNetworkRuntimeConfig {
                hosted_mailbox,
                relays: plan.relays.clone(),
                relay_status: Some(relay_status.clone()),
                ..AccountNetworkRuntimeConfig::default()
            },
        )
        .await;
        let supervisor = match started {
            Ok(supervisor) => supervisor,
            Err(error) => {
                stop_mailbox(mailbox).await;
                return Err(error.into());
            }
        };
        match signing_parts(&app, &supervisor).await {
            Ok((device, account_id)) => Ok(Self {
                app,
                supervisor,
                device,
                account_id,
                relay_status,
                mailbox,
                _forwarder: forwarder,
            }),
            Err(error) => {
                stop_network(supervisor, mailbox).await;
                Err(error)
            }
        }
    }

    /// The account endpoint's current direct addresses.
    #[must_use]
    pub fn direct_addresses(&self) -> Vec<SocketAddr> {
        self.supervisor
            .endpoint_addr()
            .map(|address| address.ip_addrs().copied().collect())
            .unwrap_or_default()
    }

    /// How many direct addresses and relay URLs the account endpoint
    /// reports now: a change means this machine's network moved.
    #[must_use]
    pub fn address_shape(&self) -> (usize, usize) {
        self.supervisor
            .endpoint_addr()
            .map(|address| (address.ip_addrs().count(), address.relay_urls().count()))
            .unwrap_or((0, 0))
    }

    /// What the account endpoint's relays are doing, by name only.
    #[must_use]
    pub fn relay_status(&self) -> &'static str {
        match self.relay_status.current().status {
            RelayRouteStatus::Off => "off",
            RelayRouteStatus::Default => "default",
            RelayRouteStatus::CustomConnecting => "custom-connecting",
            RelayRouteStatus::Custom { .. } => "custom",
            RelayRouteStatus::FallbackConnecting => "fallback-connecting",
            RelayRouteStatus::FallenBack { .. } => "fallen-back",
        }
    }

    /// Stops the network, the embedded mailbox and the relay forwarder,
    /// reporting failures on stderr only: a result is written either way.
    pub async fn shutdown(self) {
        stop_network(self.supervisor, self.mailbox).await;
    }
}

/// Waits for the transport, then takes the signing device and the
/// account id.
async fn signing_parts(
    app: &HubApp,
    supervisor: &AccountNetworkSupervisor,
) -> Result<(Arc<DeviceKeyBundle>, AccountId), G4Error> {
    supervisor
        .wait_transport_ready(TRANSPORT_READY_TIMEOUT)
        .await?;
    let unlocked = app.unlock_local_device_platform_user().await?;
    let identity = supervisor
        .identity()
        .ok_or("the account network stopped while starting")?;
    Ok((unlocked.into_shared_signing_device(), identity.account_id()))
}

async fn stop_network(supervisor: AccountNetworkSupervisor, mailbox: Option<MailboxService>) {
    if let Err(error) = supervisor.shutdown().await {
        eprintln!("warning: the account network did not stop cleanly: {error}");
    }
    stop_mailbox(mailbox).await;
}

async fn stop_mailbox(mailbox: Option<MailboxService>) {
    if let Some(mailbox) = mailbox
        && let Err(error) = mailbox.shutdown().await
    {
        eprintln!("warning: the embedded mailbox did not stop cleanly: {error}");
    }
}

/// Refuses a data directory that already holds anything: every run starts
/// a fresh account.
fn prepare_fresh_dir(dir: &Path) -> Result<(), G4Error> {
    if dir.exists() && fs_entries(dir)? > 0 {
        return Err(format!(
            "the data directory {} is not empty; every G4 run needs a fresh one",
            dir.display()
        )
        .into());
    }
    std::fs::create_dir_all(dir)?;
    Ok(())
}

fn fs_entries(dir: &Path) -> std::io::Result<usize> {
    Ok(std::fs::read_dir(dir)?.take(1).count())
}

/// The default data directory: a new one under the system's temporary
/// directory, named after the run.
#[must_use]
pub fn default_data_dir(stem: &str) -> PathBuf {
    std::env::temp_dir().join(format!("hub-g4-{stem}"))
}
