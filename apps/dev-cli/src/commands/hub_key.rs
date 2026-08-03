use std::{
    env,
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use clap::Subcommand;
use hub_app::{DefaultMailboxRoute, HubApp, PreparedLocalHubCard};
use hub_core::{
    bounded::BoundedString,
    ids::IrohEndpointId,
    manifest::{DirectAddresses, RelayUrls},
};
use hub_net::{EndpointMode, endpoint_addr_from_hints};
use serde::Deserialize;

use super::{OutputMode, encode_id, write_json};

pub const HUB_DEFAULT_MAILBOX_CONFIG_ENV: &str = "HUB_DEFAULT_MAILBOX_CONFIG";
const MAX_MAILBOX_CONFIG_BYTES: u64 = 16 * 1024;

#[derive(Debug, Subcommand)]
pub enum HubKeyCommand {
    /// Publish the current signed HubCard and print its friend code.
    Publish {
        /// Hub-owned mailbox endpoint JSON. Defaults to HUB_DEFAULT_MAILBOX_CONFIG.
        #[arg(long)]
        mailbox_config: Option<PathBuf>,
        /// Use loopback-only Iroh transport for local development.
        #[arg(long)]
        local_only: bool,
    },
    /// Print the already prepared friend code without network access.
    Show,
}

pub async fn run(command: HubKeyCommand, output: OutputMode) -> Result<(), HubKeyCommandError> {
    match command {
        HubKeyCommand::Publish {
            mailbox_config,
            local_only,
        } => publish(mailbox_config.as_deref(), local_only, output).await,
        HubKeyCommand::Show => show(output),
    }
}

async fn publish(
    mailbox_config: Option<&Path>,
    local_only: bool,
    output: OutputMode,
) -> Result<(), HubKeyCommandError> {
    let route = load_mailbox_route(mailbox_config)?;
    let app = HubApp::open(None)?;
    let unlocked = app.unlock_local_device_platform_user().await?;
    let mode = if local_only {
        EndpointMode::LocalOnly
    } else {
        EndpointMode::Public
    };
    let node = unlocked.bind(mode).await?;
    let result = async {
        let now_ms = current_time_ms()?;
        let prepared = node.prepare_local_hub_card(&app, &route, now_ms)?;
        node.publish_local_hub_card(&app, &route, &prepared, now_ms)
            .await?;
        Ok::<_, HubKeyCommandError>(prepared)
    }
    .await;
    node.shutdown().await;
    emit(result?, true, output)
}

fn show(output: OutputMode) -> Result<(), HubKeyCommandError> {
    let app = HubApp::open(None)?;
    let prepared = app
        .prepared_local_hub_card(current_time_ms()?)?
        .ok_or(HubKeyCommandError::HubKeyUnavailable)?;
    emit(prepared, false, output)
}

fn emit(
    prepared: PreparedLocalHubCard,
    published_now: bool,
    output: OutputMode,
) -> Result<(), HubKeyCommandError> {
    let card = prepared.card();
    if output.is_json() {
        write_json(&serde_json::json!({
            "account_id": encode_id(card.unsigned.account_id.as_bytes()),
            "friend_code": prepared.friend_code().encode(),
            "rotation_epoch": card.unsigned.rotation_epoch,
            "published_now": published_now,
        }))?;
    } else {
        println!(
            "account_id={}",
            encode_id(card.unsigned.account_id.as_bytes())
        );
        println!("friend_code={}", prepared.friend_code().encode());
        println!("rotation_epoch={}", card.unsigned.rotation_epoch);
        println!("published_now={published_now}");
    }
    Ok(())
}

pub(super) fn load_mailbox_route(
    path: Option<&Path>,
) -> Result<DefaultMailboxRoute, HubKeyCommandError> {
    let path = match path {
        Some(path) => path.to_path_buf(),
        None => env::var_os(HUB_DEFAULT_MAILBOX_CONFIG_ENV)
            .map(PathBuf::from)
            .ok_or(HubKeyCommandError::MailboxConfigMissing)?,
    };
    let mut encoded = String::new();
    File::open(path)?
        .take(MAX_MAILBOX_CONFIG_BYTES + 1)
        .read_to_string(&mut encoded)?;
    if encoded.len() as u64 > MAX_MAILBOX_CONFIG_BYTES {
        return Err(HubKeyCommandError::MailboxConfigTooLarge);
    }
    let config: MailboxClientConfig = serde_json::from_str(&encoded)?;
    let endpoint_bytes = data_encoding::HEXLOWER
        .decode(config.endpoint_id.as_bytes())
        .map_err(|_| HubKeyCommandError::InvalidEndpointId)?;
    let endpoint_bytes: [u8; 32] = endpoint_bytes
        .try_into()
        .map_err(|_| HubKeyCommandError::InvalidEndpointId)?;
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
    Ok(DefaultMailboxRoute::from_endpoint_addr(destination)?)
}

pub(super) fn current_time_ms() -> Result<u64, HubKeyCommandError> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| HubKeyCommandError::SystemClockBeforeEpoch)?
        .as_millis();
    u64::try_from(millis).map_err(|_| HubKeyCommandError::SystemClockOverflow)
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
pub enum HubKeyCommandError {
    #[error(
        "default mailbox config is required through --mailbox-config or HUB_DEFAULT_MAILBOX_CONFIG"
    )]
    MailboxConfigMissing,
    #[error("default mailbox config exceeds 16384 bytes")]
    MailboxConfigTooLarge,
    #[error("default mailbox endpoint_id must be 64 lowercase hexadecimal characters")]
    InvalidEndpointId,
    #[error("no local hub-key has been prepared; run hub-key publish first")]
    HubKeyUnavailable,
    #[error("system clock is before the Unix epoch")]
    SystemClockBeforeEpoch,
    #[error("system clock does not fit the protocol timestamp")]
    SystemClockOverflow,
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Limit(#[from] hub_core::bounded::LimitError),
    #[error(transparent)]
    EndpointHints(#[from] hub_net::EndpointHintError),
    #[error(transparent)]
    Store(#[from] hub_store::StoreError),
    #[error(transparent)]
    Unlock(#[from] hub_app::LocalDeviceUnlockError),
    #[error(transparent)]
    Bind(#[from] hub_app::LocalDeviceBindError),
    #[error(transparent)]
    HubCard(#[from] hub_app::LocalHubCardError),
}
