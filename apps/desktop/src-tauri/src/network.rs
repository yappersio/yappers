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
    FriendPacketDelivery, HubApp,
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
const MAX_MAILBOX_CONFIG_BYTES: u64 = 16 * 1024;
const DEFAULT_MAILBOX_CONFIG: &str = include_str!("../resources/default-mailbox.json");

#[derive(Clone)]
pub struct DesktopNetworkConfig {
    mode: EndpointMode,
    mailbox: DefaultMailboxRoute,
}

impl DesktopNetworkConfig {
    pub fn from_environment() -> Result<Option<Self>, DesktopNetworkConfigError> {
        if env::var_os(HUB_NETWORK_DISABLED_ENV).is_some_and(|value| value == "1") {
            return Ok(None);
        }
        match env::var_os(HUB_DEFAULT_MAILBOX_CONFIG_ENV) {
            Some(path) => Self::load(Path::new(&path), EndpointMode::Public).map(Some),
            None => Self::decode(DEFAULT_MAILBOX_CONFIG, EndpointMode::Public).map(Some),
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
    supervisor: Option<AccountNetworkSupervisor>,
}

impl DesktopNetwork {
    pub const fn new(config: Option<DesktopNetworkConfig>) -> Self {
        Self {
            config,
            content: None,
            supervisor: None,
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
        self.supervisor
            .as_ref()
            .is_some_and(|supervisor| supervisor.identity().is_some())
    }

    #[cfg(test)]
    pub fn authority_checkpoint(&self) -> Option<(hub_core::ids::ManifestId, u64)> {
        let supervisor = self.supervisor.as_ref()?;
        Some((
            supervisor.authority_manifest_id()?,
            supervisor.restart_count(),
        ))
    }

    #[cfg(test)]
    pub fn route_report(&self) -> Option<hub_app::AccountNetworkRouteReport> {
        self.supervisor
            .as_ref()
            .and_then(AccountNetworkSupervisor::route_report)
    }

    pub async fn ensure_running(
        &mut self,
        app: Arc<HubApp>,
    ) -> Result<bool, AccountNetworkSupervisorError> {
        let Some(config) = self.config.as_ref() else {
            return Ok(false);
        };

        match self.supervisor.as_mut() {
            Some(supervisor) if supervisor.identity().is_some() => Ok(true),
            Some(supervisor) => {
                supervisor.recover().await?;
                Ok(true)
            }
            None => {
                self.supervisor = Some(match self.content.clone() {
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
                });
                Ok(true)
            }
        }
    }

    pub async fn refresh_after_mutation(
        &mut self,
        app: Arc<HubApp>,
    ) -> Result<bool, AccountNetworkSupervisorError> {
        let Some(supervisor) = self.supervisor.as_mut() else {
            return self.ensure_running(app).await;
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
        self.supervisor
            .as_mut()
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
        self.supervisor
            .as_mut()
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
        self.supervisor
            .as_mut()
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
        self.supervisor
            .as_mut()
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
        self.supervisor
            .as_ref()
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
        self.supervisor
            .as_ref()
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
        self.supervisor
            .as_ref()
            .ok_or(DesktopPacketNetworkError::Unconfigured)?
            .cancel_delivery(peer_account, delivery_id, now_ms)
            .await
            .map_err(Into::into)
    }

    pub async fn shutdown(&mut self) -> Result<bool, AccountNetworkSupervisorError> {
        let Some(supervisor) = self.supervisor.take() else {
            return Ok(false);
        };
        supervisor.shutdown().await?;
        Ok(true)
    }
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
}
