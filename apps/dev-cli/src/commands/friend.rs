use std::path::PathBuf;

use clap::Subcommand;
use hub_app::{HubApp, resolve_friend_code};
use hub_core::friend_code::FriendCode;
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
}

pub async fn run(command: FriendCommand, output: OutputMode) -> Result<(), FriendCommandError> {
    match command {
        FriendCommand::Resolve {
            code,
            mailbox_config,
            local_only,
        } => resolve(code, mailbox_config, local_only, output).await,
    }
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
    Resolution(#[from] hub_app::FriendCodeResolutionError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}
