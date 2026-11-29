use std::{
    env,
    path::{Path, PathBuf},
};

use clap::Subcommand;
use hub_app::{
    HubApp, PreparedLocalHubCard,
    mailbox::{codes::own_discovery, configuration::catalog},
};
use hub_core::friend_invite::FriendInvite;
use hub_net::EndpointMode;

use super::{OutputMode, encode_id, write_json};

pub const HUB_MAILBOX_CATALOG_ENV: &str = "HUB_MAILBOX_CATALOG";

#[derive(Debug, Subcommand)]
pub enum HubKeyCommand {
    /// Publish current authority and print its full friend invite.
    Publish {
        /// Pinned signed mailbox catalog JSON. Defaults to HUB_MAILBOX_CATALOG.
        #[arg(long)]
        mailbox_config: Option<PathBuf>,
        /// Use loopback-only Iroh transport for local development.
        #[arg(long)]
        local_only: bool,
    },
    /// Print the current invite without networking; use a live invite when mailbox access is unavailable.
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
    let app = HubApp::open(None)?;
    configure_mailbox(&app, mailbox_config)?;
    let unlocked = app.unlock_local_device_platform_user().await?;
    let mode = if local_only {
        EndpointMode::LocalOnly
    } else {
        EndpointMode::Public
    };
    let node = unlocked.bind(mode).await?;
    let result = async {
        let now_ms = current_time_ms()?;
        let prepared = node.prepare_local_hub_card(&app, now_ms)?;
        node.publish_local_hub_card(&app, &prepared, now_ms).await?;
        Ok::<_, HubKeyCommandError>(prepared)
    }
    .await;
    node.shutdown().await;
    emit(&app, result?, true, output)
}

fn show(output: OutputMode) -> Result<(), HubKeyCommandError> {
    let app = HubApp::open(None)?;
    configure_mailbox(&app, None)?;
    let prepared = app
        .prepared_local_hub_card(current_time_ms()?)?
        .ok_or(HubKeyCommandError::HubKeyUnavailable)?;
    emit(&app, prepared, false, output)
}

fn emit(
    app: &HubApp,
    prepared: PreparedLocalHubCard,
    published_now: bool,
    output: OutputMode,
) -> Result<(), HubKeyCommandError> {
    let card = prepared.card();
    let catalog = app.mailbox_catalog()?;
    // Account-bound roster pins are useful to the account runtime, but an
    // explicit CLI catalog still controls which mailbox routes this command shares.
    let configured_pin = |id| {
        catalog
            .stores()
            .find(|s| s.pin().store_id() == id)
            .map(|s| s.pin().service_key())
    };
    let owner = app
        .store()
        .mailbox()
        .current_control_image(card.unsigned.account_id)?;
    let configured = owner
        .as_ref()
        .map(|owner| {
            owner.row().root_bootstrap.decode().map(|bootstrap| {
                bootstrap.entries.as_slice().iter().all(|entry| {
                    entry
                        .decode()
                        .is_ok_and(|entry| configured_pin(entry.store_id).is_some())
                })
            })
        })
        .transpose()?
        .unwrap_or(false);
    let mailbox = configured
        && app
            .store()
            .mailbox()
            .discovery_publication_confirmed(card.unsigned.account_id)?;
    let discovery = if mailbox {
        own_discovery(app.store(), card.unsigned.account_id, "", configured_pin)?
    } else {
        hub_crypto::verify_hub_card_signature(card)
            .map_err(hub_app::mailbox::codes::CodeError::from)?;
        hub_core::mailbox::request::FriendDiscovery {
            account_id: card.unsigned.account_id,
            name: hub_core::bounded::BoundedBytes::new(Vec::new())?,
            ext: hub_core::mailbox::request::FriendDiscoveryExtensions {
                direct_card: Some(hub_core::bounded::BoundedBytes::new(
                    hub_core::codec::encode_canonical_body(card)?,
                )?),
                ..Default::default()
            },
        }
    };
    let invite = FriendInvite::new(&discovery)?.encode();
    if output.is_json() {
        write_json(&serde_json::json!({
            "account_id": encode_id(card.unsigned.account_id.as_bytes()),
            "friend_invite": invite,
            "rotation_epoch": card.unsigned.rotation_epoch,
            "published_now": published_now,
            "transport": if mailbox { "mailbox" } else { "direct" },
        }))?;
    } else {
        println!(
            "account_id={}",
            encode_id(card.unsigned.account_id.as_bytes())
        );
        println!("friend_invite={invite}");
        println!("rotation_epoch={}", card.unsigned.rotation_epoch);
        println!("published_now={published_now}");
        println!("transport={}", if mailbox { "mailbox" } else { "direct" });
    }
    Ok(())
}

pub(super) fn configure_mailbox(
    app: &HubApp,
    path: Option<&Path>,
) -> Result<(), HubKeyCommandError> {
    let path = path
        .map(Path::to_path_buf)
        .or_else(|| env::var_os(HUB_MAILBOX_CATALOG_ENV).map(PathBuf::from));
    let Some(path) = path else {
        return Ok(());
    };
    let sources =
        catalog::read_published(&path)?.ok_or(HubKeyCommandError::MailboxConfigMissing)?;
    let loaded = catalog::compile(sources.as_slice())?;
    app.configure_mailbox_catalog(loaded.catalog)?;
    Ok(())
}

pub(super) fn current_time_ms() -> Result<u64, HubKeyCommandError> {
    use hub_core::time::{ClockError, unix_now_ms};
    unix_now_ms().map_err(|error| match error {
        ClockError::BeforeEpoch => HubKeyCommandError::SystemClockBeforeEpoch,
        ClockError::Overflow => HubKeyCommandError::SystemClockOverflow,
    })
}

#[derive(Debug, thiserror::Error)]
pub enum HubKeyCommandError {
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error(transparent)]
    Bound(#[from] hub_core::bounded::LimitError),
    #[error("mailbox catalog file was not found")]
    MailboxConfigMissing,
    #[error("no local authority has been prepared; run hub-key publish first")]
    HubKeyUnavailable,
    #[error("system clock is before the Unix epoch")]
    SystemClockBeforeEpoch,
    #[error("system clock does not fit the protocol timestamp")]
    SystemClockOverflow,
    #[error(transparent)]
    Catalog(#[from] catalog::CatalogFileError),
    #[error(transparent)]
    CatalogCapacity(#[from] hub_net::mailbox_catalog::CatalogCapacity),
    #[error(transparent)]
    Mailbox(#[from] hub_store::mailbox::MailboxError),
    #[error(transparent)]
    Discovery(#[from] hub_app::mailbox::codes::CodeError),
    #[error(transparent)]
    Invite(#[from] hub_core::friend_invite::FriendInviteError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Store(#[from] hub_store::StoreError),
    #[error(transparent)]
    Unlock(#[from] hub_app::LocalDeviceUnlockError),
    #[error(transparent)]
    Bind(#[from] hub_app::LocalDeviceBindError),
    #[error(transparent)]
    HubCard(#[from] hub_app::LocalHubCardError),
}
