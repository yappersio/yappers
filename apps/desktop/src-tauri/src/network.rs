use std::{
    env,
    fs::File,
    io::{self, Read},
    path::Path,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use hub_app::{
    AccountContentRuntimeConfig, AccountFriendCodeReport, AccountFriendControlError,
    AccountFriendControlReport, AccountNetworkRefresh, AccountNetworkSupervisor,
    AccountNetworkSupervisorError, AccountPacketError, AccountPairingApprovalError,
    AccountPairingApprovalReport, DefaultMailboxRoute, DeliveryCancelReport, DeliveryRetryReport,
    FriendPacketDelivery, HubApp, RelationshipPublicationRuntime,
    RelationshipPublicationRuntimeConfig, RelationshipPublicationRuntimeError,
    RelationshipPublicationRuntimeSnapshot,
};
use hub_core::{
    bounded::BoundedString,
    friend::FriendDisplayName,
    friend_code::FriendCode,
    ids::{AccountId, DeliveryId, FriendRequestId, IrohEndpointId},
    manifest::{DirectAddresses, RelayUrls},
    pairing::PairingQrPayload,
    wire::ContentType,
};
use hub_net::{EndpointMode, endpoint_addr_from_hints};
use serde::Deserialize;

pub const HUB_DEFAULT_MAILBOX_CONFIG_ENV: &str = "HUB_DEFAULT_MAILBOX_CONFIG";
pub const HUB_NETWORK_DISABLED_ENV: &str = "HUB_NETWORK_DISABLED";
pub const HUB_NETWORK_LOCAL_ONLY_ENV: &str = "HUB_NETWORK_LOCAL_ONLY";
const MAX_MAILBOX_CONFIG_BYTES: u64 = 16 * 1024;
const DEFAULT_MAILBOX_CONFIG: &str = include_str!("../resources/default-mailbox.json");

#[derive(Clone)]
pub struct DesktopNetworkConfig {
    mode: EndpointMode,
    mailbox: DefaultMailboxRoute,
}

impl DesktopNetworkConfig {
    pub fn from_environment() -> Result<Option<Self>, DesktopNetworkConfigError> {
        let disabled = env::var_os(HUB_NETWORK_DISABLED_ENV).is_some_and(|value| value == "1");
        let local_only = env::var_os(HUB_NETWORK_LOCAL_ONLY_ENV).is_some_and(|value| value == "1");
        let mailbox_path = env::var_os(HUB_DEFAULT_MAILBOX_CONFIG_ENV);
        Self::from_options(disabled, local_only, mailbox_path.as_deref())
    }

    fn from_options(
        disabled: bool,
        local_only: bool,
        mailbox_path: Option<&std::ffi::OsStr>,
    ) -> Result<Option<Self>, DesktopNetworkConfigError> {
        if disabled {
            return Ok(None);
        }
        let mode = if local_only {
            EndpointMode::LocalOnly
        } else {
            EndpointMode::Public
        };
        match mailbox_path {
            Some(path) => Self::load(Path::new(path), mode).map(Some),
            None if local_only => Err(DesktopNetworkConfigError::LocalConfigRequired),
            None => Self::decode(DEFAULT_MAILBOX_CONFIG, mode).map(Some),
        }
    }

    pub(crate) fn preserve_existing_route(
        mut self,
        app: &HubApp,
    ) -> Result<Self, DesktopNetworkConfigError> {
        let Some(prepared) = app.prepared_local_hub_card(current_time_ms()?)? else {
            return Ok(self);
        };
        let card = prepared.card();
        let destination = endpoint_addr_from_hints(
            card.unsigned.mailbox_service_endpoint_id,
            &card.unsigned.mailbox_service_direct_addresses,
            &card.unsigned.mailbox_service_relay_urls,
        )?;
        self.mailbox = DefaultMailboxRoute::from_endpoint_addr(destination)?;
        Ok(self)
    }

    fn load(path: &Path, mode: EndpointMode) -> Result<Self, DesktopNetworkConfigError> {
        let mut encoded = String::new();
        File::open(path)?
            .take(MAX_MAILBOX_CONFIG_BYTES + 1)
            .read_to_string(&mut encoded)?;
        if encoded.len() as u64 > MAX_MAILBOX_CONFIG_BYTES {
            return Err(DesktopNetworkConfigError::TooLarge);
        }

        Self::decode(&encoded, mode)
    }

    fn decode(encoded: &str, mode: EndpointMode) -> Result<Self, DesktopNetworkConfigError> {
        let config: MailboxClientConfig = serde_json::from_str(encoded)?;
        let endpoint_bytes = data_encoding::HEXLOWER
            .decode(config.endpoint_id.as_bytes())
            .map_err(|_| DesktopNetworkConfigError::InvalidEndpointId)?;
        let endpoint_bytes: [u8; 32] = endpoint_bytes
            .try_into()
            .map_err(|_| DesktopNetworkConfigError::InvalidEndpointId)?;
        let endpoint_id = IrohEndpointId::from_bytes(endpoint_bytes);
        let direct_addresses = DirectAddresses::new(
            config
                .direct_addresses
                .into_iter()
                .map(BoundedString::new)
                .collect::<Result<Vec<_>, _>>()?,
        )?;
        let relay_urls = RelayUrls::new(
            config
                .relay_urls
                .into_iter()
                .map(BoundedString::new)
                .collect::<Result<Vec<_>, _>>()?,
        )?;
        let destination = endpoint_addr_from_hints(endpoint_id, &direct_addresses, &relay_urls)?;
        let mailbox = DefaultMailboxRoute::from_endpoint_addr(destination)?;
        Ok(Self { mode, mailbox })
    }

    #[cfg(test)]
    pub(crate) fn local(mailbox: DefaultMailboxRoute) -> Self {
        Self {
            mode: EndpointMode::LocalOnly,
            mailbox,
        }
    }
}

pub struct DesktopNetwork {
    config: Option<DesktopNetworkConfig>,
    content: Option<AccountContentRuntimeConfig>,
    owner: Option<DesktopNetworkOwner>,
}

enum DesktopNetworkOwner {
    Full(Box<AccountNetworkSupervisor>),
    Recovery {
        account_id: AccountId,
        runtime: RelationshipPublicationRuntime,
    },
}

impl DesktopNetwork {
    pub const fn new(config: Option<DesktopNetworkConfig>) -> Self {
        Self {
            config,
            content: None,
            owner: None,
        }
    }

    pub fn install_content_runtime(&mut self, content: AccountContentRuntimeConfig) {
        self.content = Some(content);
    }

    #[cfg(test)]
    pub fn has_content_runtime(&self) -> bool {
        self.content.is_some()
    }

    pub const fn is_configured(&self) -> bool {
        self.config.is_some()
    }

    pub fn endpoint_mode(&self) -> EndpointMode {
        self.config
            .as_ref()
            .map_or(EndpointMode::Public, |config| config.mode)
    }

    pub fn is_running(&self) -> bool {
        matches!(
            self.owner.as_ref(),
            Some(DesktopNetworkOwner::Full(supervisor)) if supervisor.identity().is_some()
        )
    }

    pub fn ensure_recovery_running(
        &mut self,
        app: Arc<HubApp>,
        account_id: AccountId,
    ) -> Result<
        tokio::sync::watch::Receiver<Option<RelationshipPublicationRuntimeSnapshot>>,
        DesktopRecoveryNetworkError,
    > {
        match self.owner.as_ref() {
            Some(DesktopNetworkOwner::Full(_)) => {
                return Err(DesktopRecoveryNetworkError::FullNetworkActive);
            }
            Some(DesktopNetworkOwner::Recovery {
                account_id: active_account,
                runtime,
            }) if *active_account == account_id => {
                runtime.wake()?;
                return Ok(runtime.subscribe());
            }
            Some(DesktopNetworkOwner::Recovery { .. }) => {
                return Err(DesktopRecoveryNetworkError::AccountMismatch);
            }
            None => {}
        }

        let runtime = RelationshipPublicationRuntime::spawn(
            app,
            account_id,
            RelationshipPublicationRuntimeConfig::default(),
        )?;
        let snapshots = runtime.subscribe();
        self.owner = Some(DesktopNetworkOwner::Recovery {
            account_id,
            runtime,
        });
        Ok(snapshots)
    }

    pub fn take_recovery(
        &mut self,
        account_id: AccountId,
    ) -> Result<Option<RelationshipPublicationRuntime>, DesktopRecoveryNetworkError> {
        match self.owner.as_ref() {
            Some(DesktopNetworkOwner::Full(_)) => {
                return Err(DesktopRecoveryNetworkError::FullNetworkActive);
            }
            Some(DesktopNetworkOwner::Recovery {
                account_id: active_account,
                ..
            }) if *active_account != account_id => {
                return Err(DesktopRecoveryNetworkError::AccountMismatch);
            }
            _ => {}
        }
        Ok(match self.owner.take() {
            Some(DesktopNetworkOwner::Recovery { runtime, .. }) => Some(runtime),
            None => None,
            Some(DesktopNetworkOwner::Full(_)) => unreachable!("full owner checked above"),
        })
    }

    pub fn recovery_account_id(&self) -> Option<AccountId> {
        match self.owner.as_ref() {
            Some(DesktopNetworkOwner::Recovery { account_id, .. }) => Some(*account_id),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn wake_recovery(&self, account_id: AccountId) -> Result<(), DesktopRecoveryNetworkError> {
        match self.owner.as_ref() {
            Some(DesktopNetworkOwner::Recovery {
                account_id: active_account,
                runtime,
            }) if *active_account == account_id => runtime.wake().map_err(Into::into),
            Some(DesktopNetworkOwner::Recovery { .. }) => {
                Err(DesktopRecoveryNetworkError::AccountMismatch)
            }
            Some(DesktopNetworkOwner::Full(_)) => {
                Err(DesktopRecoveryNetworkError::FullNetworkActive)
            }
            None => Err(DesktopRecoveryNetworkError::RecoveryNotRunning),
        }
    }

    #[cfg(test)]
    pub fn owner_kind(&self) -> Option<&'static str> {
        match self.owner.as_ref() {
            Some(DesktopNetworkOwner::Full(_)) => Some("full"),
            Some(DesktopNetworkOwner::Recovery { .. }) => Some("recovery"),
            None => None,
        }
    }

    #[cfg(test)]
    pub fn authority_checkpoint(&self) -> Option<(hub_core::ids::ManifestId, u64)> {
        let DesktopNetworkOwner::Full(supervisor) = self.owner.as_ref()? else {
            return None;
        };
        Some((
            supervisor.authority_manifest_id()?,
            supervisor.restart_count(),
        ))
    }

    #[cfg(test)]
    pub fn route_report(&self) -> Option<hub_app::AccountNetworkRouteReport> {
        match self.owner.as_ref() {
            Some(DesktopNetworkOwner::Full(supervisor)) => supervisor.route_report(),
            _ => None,
        }
    }

    pub async fn ensure_running(
        &mut self,
        app: Arc<HubApp>,
    ) -> Result<bool, AccountNetworkSupervisorError> {
        self.ensure_running_inner(app, None).await
    }

    pub async fn ensure_running_for_session(
        &mut self,
        app: Arc<HubApp>,
        session: u64,
    ) -> Result<bool, AccountNetworkSupervisorError> {
        self.ensure_running_inner(app, Some(session)).await
    }

    async fn ensure_running_inner(
        &mut self,
        app: Arc<HubApp>,
        session: Option<u64>,
    ) -> Result<bool, AccountNetworkSupervisorError> {
        let Some(config) = self.config.as_ref() else {
            return Ok(false);
        };

        match self.owner.as_mut() {
            Some(DesktopNetworkOwner::Full(supervisor)) if supervisor.identity().is_some() => {
                Ok(true)
            }
            Some(DesktopNetworkOwner::Full(supervisor)) => {
                supervisor.recover().await?;
                Ok(true)
            }
            Some(DesktopNetworkOwner::Recovery { .. }) => {
                Err(AccountNetworkSupervisorError::Stopped)
            }
            None => {
                if !run_before_full_network_start_hook(&app, session) {
                    return Err(AccountNetworkSupervisorError::Stopped);
                }
                let supervisor = match self.content.clone() {
                    Some(content) => {
                        AccountNetworkSupervisor::start_with_content(
                            app,
                            config.mode,
                            config.mailbox.clone(),
                            content,
                        )
                        .await?
                    }
                    None => {
                        AccountNetworkSupervisor::start(app, config.mode, config.mailbox.clone())
                            .await?
                    }
                };
                self.owner = Some(DesktopNetworkOwner::Full(Box::new(supervisor)));
                Ok(true)
            }
        }
    }

    pub async fn refresh_after_mutation(
        &mut self,
        app: Arc<HubApp>,
    ) -> Result<bool, AccountNetworkSupervisorError> {
        let Some(owner) = self.owner.as_mut() else {
            return self.ensure_running(app).await;
        };
        let DesktopNetworkOwner::Full(supervisor) = owner else {
            return Err(AccountNetworkSupervisorError::Stopped);
        };
        if supervisor.identity().is_none() {
            supervisor.recover().await?;
        } else {
            let _: AccountNetworkRefresh = supervisor.refresh_after_mutation().await?;
        }
        Ok(true)
    }

    pub async fn approve_pairing(
        &mut self,
        app: Arc<HubApp>,
        qr: &PairingQrPayload,
    ) -> Result<AccountPairingApprovalReport, DesktopPairingNetworkError> {
        if !self.ensure_running(app).await? {
            return Err(DesktopPairingNetworkError::Unconfigured);
        }
        self.full_supervisor_mut()
            .ok_or(DesktopPairingNetworkError::Unconfigured)?
            .approve_pairing(qr)
            .await
            .map_err(Into::into)
    }

    pub async fn publish_friend_code(
        &mut self,
        app: Arc<HubApp>,
        now_ms: u64,
    ) -> Result<AccountFriendCodeReport, DesktopFriendNetworkError> {
        if !self.ensure_running(app).await? {
            return Err(DesktopFriendNetworkError::Unconfigured);
        }
        self.full_supervisor_mut()
            .ok_or(DesktopFriendNetworkError::Unconfigured)?
            .publish_friend_code(now_ms)
            .await
            .map_err(Into::into)
    }

    pub async fn request_friend(
        &mut self,
        app: Arc<HubApp>,
        code: FriendCode,
        display_name: FriendDisplayName,
        now_ms: u64,
    ) -> Result<AccountFriendControlReport, DesktopFriendNetworkError> {
        if !self.ensure_running(app).await? {
            return Err(DesktopFriendNetworkError::Unconfigured);
        }
        self.full_supervisor_mut()
            .ok_or(DesktopFriendNetworkError::Unconfigured)?
            .request_friend(code, display_name, now_ms)
            .await
            .map_err(Into::into)
    }

    pub async fn accept_friend(
        &mut self,
        app: Arc<HubApp>,
        request_id: FriendRequestId,
        now_ms: u64,
    ) -> Result<AccountFriendControlReport, DesktopFriendNetworkError> {
        if !self.ensure_running(app).await? {
            return Err(DesktopFriendNetworkError::Unconfigured);
        }
        self.full_supervisor_mut()
            .ok_or(DesktopFriendNetworkError::Unconfigured)?
            .accept_friend(request_id, now_ms)
            .await
            .map_err(Into::into)
    }

    pub async fn send_packet(
        &mut self,
        app: Arc<HubApp>,
        peer_account: AccountId,
        content_type: ContentType,
        payload: &[u8],
        now_ms: u64,
    ) -> Result<FriendPacketDelivery, DesktopPacketNetworkError> {
        if !self.ensure_running(app).await? {
            return Err(DesktopPacketNetworkError::Unconfigured);
        }
        self.full_supervisor()
            .ok_or(DesktopPacketNetworkError::Unconfigured)?
            .send_packet(peer_account, content_type, payload, now_ms)
            .await
            .map_err(Into::into)
    }

    pub async fn retry_delivery(
        &mut self,
        app: Arc<HubApp>,
        peer_account: AccountId,
        delivery_id: DeliveryId,
        now_ms: u64,
    ) -> Result<DeliveryRetryReport, DesktopPacketNetworkError> {
        if !self.ensure_running(app).await? {
            return Err(DesktopPacketNetworkError::Unconfigured);
        }
        self.full_supervisor()
            .ok_or(DesktopPacketNetworkError::Unconfigured)?
            .retry_delivery(peer_account, delivery_id, now_ms)
            .await
            .map_err(Into::into)
    }

    pub async fn cancel_delivery(
        &mut self,
        app: Arc<HubApp>,
        peer_account: AccountId,
        delivery_id: DeliveryId,
        now_ms: u64,
    ) -> Result<DeliveryCancelReport, DesktopPacketNetworkError> {
        if !self.ensure_running(app).await? {
            return Err(DesktopPacketNetworkError::Unconfigured);
        }
        self.full_supervisor()
            .ok_or(DesktopPacketNetworkError::Unconfigured)?
            .cancel_delivery(peer_account, delivery_id, now_ms)
            .await
            .map_err(Into::into)
    }

    pub async fn shutdown(&mut self) -> Result<bool, DesktopNetworkShutdownError> {
        let Some(owner) = self.owner.take() else {
            return Ok(false);
        };
        match owner {
            DesktopNetworkOwner::Full(supervisor) => supervisor.shutdown().await?,
            DesktopNetworkOwner::Recovery { runtime, .. } => runtime.shutdown().await?,
        }
        Ok(true)
    }

    fn full_supervisor(&self) -> Option<&AccountNetworkSupervisor> {
        match self.owner.as_ref() {
            Some(DesktopNetworkOwner::Full(supervisor)) => Some(supervisor),
            _ => None,
        }
    }

    fn full_supervisor_mut(&mut self) -> Option<&mut AccountNetworkSupervisor> {
        match self.owner.as_mut() {
            Some(DesktopNetworkOwner::Full(supervisor)) => Some(supervisor),
            _ => None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DesktopRecoveryNetworkError {
    #[error("full account network is active during relationship recovery")]
    FullNetworkActive,
    #[error("relationship recovery belongs to another account")]
    AccountMismatch,
    #[cfg(test)]
    #[error("relationship recovery is not running")]
    RecoveryNotRunning,
    #[error(transparent)]
    Runtime(#[from] RelationshipPublicationRuntimeError),
}

#[derive(Debug, thiserror::Error)]
pub enum DesktopNetworkShutdownError {
    #[error(transparent)]
    Supervisor(#[from] AccountNetworkSupervisorError),
    #[error(transparent)]
    Recovery(#[from] RelationshipPublicationRuntimeError),
}

#[cfg(test)]
type BeforeFullNetworkStartHook = Box<dyn FnOnce() -> bool + Send + 'static>;

#[cfg(test)]
static BEFORE_FULL_NETWORK_START_HOOKS: std::sync::OnceLock<
    std::sync::Mutex<std::collections::BTreeMap<(AccountId, u64), BeforeFullNetworkStartHook>>,
> = std::sync::OnceLock::new();

#[cfg(test)]
pub(crate) fn set_before_full_network_start_hook(
    account_id: AccountId,
    session: u64,
    hook: BeforeFullNetworkStartHook,
) {
    BEFORE_FULL_NETWORK_START_HOOKS
        .get_or_init(|| std::sync::Mutex::new(std::collections::BTreeMap::new()))
        .lock()
        .expect("full network start hook lock")
        .insert((account_id, session), hook);
}

#[cfg(test)]
pub(crate) fn clear_before_full_network_start_hook(account_id: AccountId, session: u64) {
    BEFORE_FULL_NETWORK_START_HOOKS
        .get_or_init(|| std::sync::Mutex::new(std::collections::BTreeMap::new()))
        .lock()
        .expect("full network start hook lock")
        .remove(&(account_id, session));
}

#[cfg(test)]
fn run_before_full_network_start_hook(app: &HubApp, session: Option<u64>) -> bool {
    let Ok(Some(identity)) = app.store().local_identity() else {
        return true;
    };
    let Some(session) = session else {
        return true;
    };
    let hook = BEFORE_FULL_NETWORK_START_HOOKS
        .get_or_init(|| std::sync::Mutex::new(std::collections::BTreeMap::new()))
        .lock()
        .expect("full network start hook lock")
        .remove(&(identity.account_id(), session));
    if let Some(hook) = hook {
        return hook();
    }
    true
}

#[cfg(not(test))]
fn run_before_full_network_start_hook(_app: &HubApp, _session: Option<u64>) -> bool {
    true
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct MailboxClientConfig {
    endpoint_id: String,
    #[serde(default)]
    direct_addresses: Vec<String>,
    #[serde(default)]
    relay_urls: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum DesktopNetworkConfigError {
    #[error("default mailbox config exceeds 16384 bytes")]
    TooLarge,
    #[error("default mailbox endpoint_id must be 64 lowercase hexadecimal characters")]
    InvalidEndpointId,
    #[error("local-only desktop networking requires HUB_DEFAULT_MAILBOX_CONFIG")]
    LocalConfigRequired,
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Limit(#[from] hub_core::bounded::LimitError),
    #[error(transparent)]
    EndpointHints(#[from] hub_net::EndpointHintError),
    #[error(transparent)]
    MailboxRoute(#[from] hub_app::LocalHubCardError),
    #[error("system clock is before the Unix epoch or exceeds protocol range")]
    Clock,
}

fn current_time_ms() -> Result<u64, DesktopNetworkConfigError> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| DesktopNetworkConfigError::Clock)?
        .as_millis();
    u64::try_from(millis).map_err(|_| DesktopNetworkConfigError::Clock)
}

#[derive(Debug, thiserror::Error)]
pub enum DesktopPairingNetworkError {
    #[error("desktop network is not configured")]
    Unconfigured,
    #[error(transparent)]
    Supervisor(#[from] AccountNetworkSupervisorError),
    #[error(transparent)]
    Approval(#[from] AccountPairingApprovalError),
}

#[derive(Debug, thiserror::Error)]
pub enum DesktopFriendNetworkError {
    #[error("desktop network is not configured")]
    Unconfigured,
    #[error(transparent)]
    Supervisor(#[from] AccountNetworkSupervisorError),
    #[error(transparent)]
    Friend(#[from] AccountFriendControlError),
}

#[derive(Debug, thiserror::Error)]
pub enum DesktopPacketNetworkError {
    #[error("desktop network is not configured")]
    Unconfigured,
    #[error(transparent)]
    Supervisor(#[from] AccountNetworkSupervisorError),
    #[error(transparent)]
    Packet(#[from] AccountPacketError),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mailbox_config_is_bounded_and_strict() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("mailbox.json");
        std::fs::write(
            &path,
            r#"{"endpoint_id":"0000000000000000000000000000000000000000000000000000000000000000","direct_addresses":[],"relay_urls":[],"extra":true}"#,
        )
        .unwrap();

        assert!(matches!(
            DesktopNetworkConfig::load(&path, EndpointMode::LocalOnly),
            Err(DesktopNetworkConfigError::Json(_))
        ));
    }

    #[test]
    fn bundled_default_mailbox_is_public_and_relay_dialable() {
        let config =
            DesktopNetworkConfig::decode(DEFAULT_MAILBOX_CONFIG, EndpointMode::Public).unwrap();

        assert_eq!(config.mode, EndpointMode::Public);
        assert_eq!(config.mailbox.destination().ip_addrs().count(), 0);
        assert_eq!(config.mailbox.destination().relay_urls().count(), 1);
    }

    #[test]
    fn explicit_local_only_mode_requires_and_uses_explicit_mailbox_config() {
        assert!(matches!(
            DesktopNetworkConfig::from_options(false, true, None),
            Err(DesktopNetworkConfigError::LocalConfigRequired)
        ));

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("mailbox.json");
        std::fs::write(
            &path,
            r#"{"endpoint_id":"0000000000000000000000000000000000000000000000000000000000000000","direct_addresses":["127.0.0.1:4433"],"relay_urls":[]}"#,
        )
        .unwrap();
        let config = DesktopNetworkConfig::from_options(false, true, Some(path.as_os_str()))
            .unwrap()
            .unwrap();

        assert_eq!(config.mode, EndpointMode::LocalOnly);
        assert_eq!(config.mailbox.destination().relay_urls().count(), 0);
        assert_eq!(config.mailbox.destination().ip_addrs().count(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn full_start_hooks_are_isolated_by_account_and_session() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let first_directory = tempfile::tempdir().unwrap();
        let second_directory = tempfile::tempdir().unwrap();
        let first = HubApp::open(Some(first_directory.path())).unwrap();
        let second = HubApp::open(Some(second_directory.path())).unwrap();
        first
            .create_account(hub_app::InitialVaultProtector::WindowsUser)
            .unwrap();
        second
            .create_account(hub_app::InitialVaultProtector::WindowsUser)
            .unwrap();
        let first_account = first
            .store()
            .local_identity()
            .unwrap()
            .unwrap()
            .account_id();
        let second_account = second
            .store()
            .local_identity()
            .unwrap()
            .unwrap()
            .account_id();
        let first_calls = std::sync::Arc::new(AtomicUsize::new(0));
        let second_calls = std::sync::Arc::new(AtomicUsize::new(0));
        let first_hook_calls = std::sync::Arc::clone(&first_calls);
        let second_hook_calls = std::sync::Arc::clone(&second_calls);
        set_before_full_network_start_hook(
            first_account,
            7,
            Box::new(move || {
                first_hook_calls.fetch_add(1, Ordering::SeqCst);
                false
            }),
        );
        set_before_full_network_start_hook(
            second_account,
            9,
            Box::new(move || {
                second_hook_calls.fetch_add(1, Ordering::SeqCst);
                false
            }),
        );

        assert!(run_before_full_network_start_hook(&first, Some(9)));
        assert!(!run_before_full_network_start_hook(&second, Some(9)));
        assert!(!run_before_full_network_start_hook(&first, Some(7)));
        assert_eq!(first_calls.load(Ordering::SeqCst), 1);
        assert_eq!(second_calls.load(Ordering::SeqCst), 1);
    }
}
