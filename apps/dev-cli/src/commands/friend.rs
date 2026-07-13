use std::path::PathBuf;

use clap::Subcommand;
use hub_app::{FriendRequestDeliveryPath, HubApp, resolve_friend_code, send_friend_request};
use hub_core::{friend::FriendDisplayName, friend_code::FriendCode};
use hub_net::EndpointMode;
use hub_store::HubCardPutOutcome;

use super::{
    OutputMode, encode_id,
    hub_key::{HubKeyCommandError, load_mailbox_route},
    write_json,
};

#[derive(Debug, Subcommand)]
pub enum FriendCommand {
    /// Resolve and durably import one signed peer HubCard.
    Resolve {
        /// Shareable hub1 friend code.
        code: String,
        /// Hub-owned mailbox endpoint JSON. Defaults to HUB_DEFAULT_MAILBOX_CONFIG.
        #[arg(long)]
        mailbox_config: Option<PathBuf>,
        /// Use loopback-only Iroh transport for local development.
        #[arg(long)]
        local_only: bool,
    },
    /// Resolve a code, author a durable request, then try direct and mailbox delivery.
    Request {
        /// Shareable hub1 friend code.
        code: String,
        /// Display name exposed with the pre-acceptance request.
        #[arg(long)]
        display_name: String,
        /// Hub-owned mailbox endpoint JSON. Defaults to HUB_DEFAULT_MAILBOX_CONFIG.
        #[arg(long)]
        mailbox_config: Option<PathBuf>,
        /// Use loopback-only Iroh transport for local development.
        #[arg(long)]
        local_only: bool,
    },
}

pub async fn run(command: FriendCommand, output: OutputMode) -> Result<(), FriendCommandError> {
    match command {
        FriendCommand::Resolve {
            code,
            mailbox_config,
            local_only,
        } => resolve(code, mailbox_config, local_only, output).await,
        FriendCommand::Request {
            code,
            display_name,
            mailbox_config,
            local_only,
        } => request(code, display_name, mailbox_config, local_only, output).await,
    }
}

async fn request(
    code: String,
    display_name: String,
    mailbox_config: Option<PathBuf>,
    local_only: bool,
    output: OutputMode,
) -> Result<(), FriendCommandError> {
    let code = FriendCode::parse(&code)?;
    let display_name = FriendDisplayName::new(display_name)?;
    let route = load_mailbox_route(mailbox_config.as_deref())?;
    let app = HubApp::open(None)?;
    let unlocked = app.unlock_local_device_windows()?;
    let mode = if local_only {
        EndpointMode::LocalOnly
    } else {
        EndpointMode::Public
    };
    let node = unlocked.bind(mode).await?;
    let result = async {
        let now_ms = super::hub_key::current_time_ms()?;
        let local = node.prepare_local_hub_card(&app, &route, now_ms)?;
        node.publish_local_hub_card(&app, &route, &local, now_ms)
            .await?;
        let peer = resolve_friend_code(&app, &node, &route, code).await?;
        send_friend_request(&app, &node, peer.imported().card(), display_name, now_ms)
            .await
            .map_err(FriendCommandError::from)
    }
    .await;
    node.shutdown().await;
    let delivery = result?;
    let path = match delivery.path {
        FriendRequestDeliveryPath::DirectReceipt => "direct_receipt",
        FriendRequestDeliveryPath::MailboxQueued => "mailbox_queued",
        FriendRequestDeliveryPath::Deferred => "deferred",
    };
    if output.is_json() {
        write_json(&serde_json::json!({
            "peer_account_id": encode_id(delivery.peer_account.as_bytes()),
            "request_id": encode_id(delivery.request_id.as_bytes()),
            "delivery_id": encode_id(delivery.delivery_id.as_bytes()),
            "packet_id": encode_id(delivery.packet_id.as_bytes()),
            "delivery_path": path,
            "receipt_verified": delivery.path == FriendRequestDeliveryPath::DirectReceipt,
            "outbox_pending": delivery.path != FriendRequestDeliveryPath::DirectReceipt,
        }))?;
    } else {
        println!(
            "peer_account_id={}",
            encode_id(delivery.peer_account.as_bytes())
        );
        println!("request_id={}", encode_id(delivery.request_id.as_bytes()));
        println!("delivery_id={}", encode_id(delivery.delivery_id.as_bytes()));
        println!("packet_id={}", encode_id(delivery.packet_id.as_bytes()));
        println!("delivery_path={path}");
        println!(
            "receipt_verified={}",
            delivery.path == FriendRequestDeliveryPath::DirectReceipt
        );
        println!(
            "outbox_pending={}",
            delivery.path != FriendRequestDeliveryPath::DirectReceipt
        );
    }
    Ok(())
}

async fn resolve(
    code: String,
    mailbox_config: Option<PathBuf>,
    local_only: bool,
    output: OutputMode,
) -> Result<(), FriendCommandError> {
    let code = FriendCode::parse(&code)?;
    let route = load_mailbox_route(mailbox_config.as_deref())?;
    let app = HubApp::open(None)?;
    let unlocked = app.unlock_local_device_windows()?;
    let mode = if local_only {
        EndpointMode::LocalOnly
    } else {
        EndpointMode::Public
    };
    let node = unlocked.bind(mode).await?;
    let result = resolve_friend_code(&app, &node, &route, code).await;
    node.shutdown().await;
    let resolved = result?;
    let imported = resolved.imported();
    let card = imported.card();
    let outcome = put_outcome(imported.put_outcome());
    if output.is_json() {
        write_json(&serde_json::json!({
            "account_id": encode_id(imported.account_id().as_bytes()),
            "manifest_id": encode_id(card.unsigned.manifest_id.as_bytes()),
            "manifest_generation": card.unsigned.manifest_generation,
            "rotation_epoch": card.unsigned.rotation_epoch,
            "import_outcome": outcome,
        }))?;
    } else {
        println!("account_id={}", encode_id(imported.account_id().as_bytes()));
        println!(
            "manifest_id={}",
            encode_id(card.unsigned.manifest_id.as_bytes())
        );
        println!("manifest_generation={}", card.unsigned.manifest_generation);
        println!("rotation_epoch={}", card.unsigned.rotation_epoch);
        println!("import_outcome={outcome}");
    }
    Ok(())
}

const fn put_outcome(outcome: HubCardPutOutcome) -> &'static str {
    match outcome {
        HubCardPutOutcome::Inserted => "inserted",
        HubCardPutOutcome::Updated => "updated",
        HubCardPutOutcome::AlreadyPresent => "already_present",
    }
}

#[derive(Debug, thiserror::Error)]
pub enum FriendCommandError {
    #[error(transparent)]
    FriendCode(#[from] hub_core::friend_code::FriendCodeError),
    #[error(transparent)]
    MailboxConfig(#[from] HubKeyCommandError),
    #[error(transparent)]
    Store(#[from] hub_store::StoreError),
    #[error(transparent)]
    Unlock(#[from] hub_app::LocalDeviceUnlockError),
    #[error(transparent)]
    Bind(#[from] hub_app::LocalDeviceBindError),
    #[error(transparent)]
    HubCard(#[from] hub_app::LocalHubCardError),
    #[error(transparent)]
    Resolution(#[from] hub_app::FriendCodeResolutionError),
    #[error(transparent)]
    Outbound(#[from] hub_app::FriendRequestOutboundError),
    #[error(transparent)]
    Limit(#[from] hub_core::bounded::LimitError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}
