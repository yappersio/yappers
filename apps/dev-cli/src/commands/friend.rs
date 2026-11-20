use std::{path::PathBuf, sync::Arc};

use clap::Subcommand;
use hub_app::{
    FriendDeliveryPath, HubApp, MailboxInbox, resolve_friend_code, send_friend_accept,
    send_friend_request,
};
use hub_core::{friend::FriendDisplayName, friend_code::FriendCode, ids::FriendRequestId};
use hub_net::EndpointMode;
use hub_store::HubCardPutOutcome;

use super::{
    OutputMode, encode_id,
    hub_key::{HubKeyCommandError, configure_mailbox},
    write_json,
};

mod packet;

#[derive(Debug, Subcommand)]
pub enum FriendCommand {
    /// Resolve and durably import one signed peer HubCard.
    Resolve {
        /// Permanent YAPPERS: code (or its yappers.io link) or full hubfriend1 invite.
        code: String,
        /// Pinned signed mailbox catalog JSON. Defaults to HUB_MAILBOX_CATALOG.
        #[arg(long)]
        mailbox_config: Option<PathBuf>,
        /// Use loopback-only Iroh transport for local development.
        #[arg(long)]
        local_only: bool,
    },
    /// Resolve a code, author a durable request, then try direct and mailbox delivery.
    Request {
        /// Permanent YAPPERS: code (or its yappers.io link) or full hubfriend1 invite.
        code: String,
        /// Display name exposed with the pre-acceptance request.
        #[arg(long)]
        display_name: String,
        /// Pinned signed mailbox catalog JSON. Defaults to HUB_MAILBOX_CATALOG.
        #[arg(long)]
        mailbox_config: Option<PathBuf>,
        /// Use loopback-only Iroh transport for local development.
        #[arg(long)]
        local_only: bool,
    },
    /// Fetch and process one bounded mailbox batch.
    Poll {
        /// Pinned signed mailbox catalog JSON. Defaults to HUB_MAILBOX_CATALOG.
        #[arg(long)]
        mailbox_config: Option<PathBuf>,
        /// Use loopback-only Iroh transport for local development.
        #[arg(long)]
        local_only: bool,
    },
    /// List durable pending inbound friendship requests.
    Pending,
    /// Accept one durable pending friendship request.
    Accept {
        /// Request id printed by `friend pending`.
        request_id: String,
        /// Pinned signed mailbox catalog JSON. Defaults to HUB_MAILBOX_CATALOG.
        #[arg(long)]
        mailbox_config: Option<PathBuf>,
        /// Use loopback-only Iroh transport for local development.
        #[arg(long)]
        local_only: bool,
    },
    /// Send one encrypted generic byte packet to an accepted contact.
    Send {
        /// Accepted peer account id.
        peer_account_id: String,
        /// ASCII media/schema label.
        #[arg(long, default_value = "application/octet-stream")]
        content_type: String,
        /// Pinned signed mailbox catalog JSON. Defaults to HUB_MAILBOX_CATALOG.
        #[arg(long)]
        mailbox_config: Option<PathBuf>,
        /// Use loopback-only Iroh transport for local development.
        #[arg(long)]
        local_only: bool,
    },
    /// Retry all pending deliveries for one peer immediately.
    Retry {
        /// Peer account id.
        peer_account_id: String,
        /// Pinned signed mailbox catalog JSON. Defaults to HUB_MAILBOX_CATALOG.
        #[arg(long)]
        mailbox_config: Option<PathBuf>,
        /// Use loopback-only Iroh transport for local development.
        #[arg(long)]
        local_only: bool,
    },
    /// List up to 100 durable pending outbox deliveries.
    Outbox,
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
        FriendCommand::Poll {
            mailbox_config,
            local_only,
        } => poll(mailbox_config, local_only, output).await,
        FriendCommand::Pending => pending(output),
        FriendCommand::Accept {
            request_id,
            mailbox_config,
            local_only,
        } => accept(request_id, mailbox_config, local_only, output).await,
        FriendCommand::Send {
            peer_account_id,
            content_type,
            mailbox_config,
            local_only,
        } => {
            packet::send(
                peer_account_id,
                content_type,
                mailbox_config,
                local_only,
                output,
            )
            .await
        }
        FriendCommand::Retry {
            peer_account_id,
            mailbox_config,
            local_only,
        } => packet::retry(peer_account_id, mailbox_config, local_only, output).await,
        FriendCommand::Outbox => packet::outbox(output),
    }
}

async fn accept(
    request_id: String,
    mailbox_config: Option<PathBuf>,
    local_only: bool,
    output: OutputMode,
) -> Result<(), FriendCommandError> {
    let request_id = parse_request_id(&request_id)?;
    let app = HubApp::open(None)?;
    configure_mailbox(&app, mailbox_config.as_deref())?;
    let unlocked = app.unlock_local_device_platform_user().await?;
    let mode = if local_only {
        EndpointMode::LocalOnly
    } else {
        EndpointMode::Public
    };
    let node = unlocked.bind(mode).await?;
    let result = async {
        let now_ms = super::hub_key::current_time_ms()?;
        let local = node.prepare_local_hub_card(&app, now_ms)?;
        node.publish_local_hub_card(&app, &local, now_ms).await?;
        send_friend_accept(&app, &node, request_id, now_ms)
            .await
            .map_err(FriendCommandError::from)
    }
    .await;
    node.shutdown().await;
    write_delivery(result?, output)
}

async fn poll(
    mailbox_config: Option<PathBuf>,
    local_only: bool,
    output: OutputMode,
) -> Result<(), FriendCommandError> {
    let app = Arc::new(HubApp::open(None)?);
    configure_mailbox(&app, mailbox_config.as_deref())?;
    let unlocked = app.unlock_local_device_platform_user().await?;
    let mode = if local_only {
        EndpointMode::LocalOnly
    } else {
        EndpointMode::Public
    };
    let node = unlocked.bind(mode).await?;
    let result = async {
        let now_ms = super::hub_key::current_time_ms()?;
        let local = node.prepare_local_hub_card(&app, now_ms)?;
        node.publish_local_hub_card(&app, &local, now_ms).await?;
        let inbox = MailboxInbox::new(
            Arc::clone(&app),
            node.identity().account_id(),
            node.shared_signing_device(),
        );
        let report = inbox.fetch(node.endpoint()).await?;
        app.complete_incoming_controls(
            node.endpoint(),
            node.identity().account_id(),
            node.shared_signing_device(),
        )
        .await
        .map_err(|error| FriendCommandError::Control(Box::new(error)))?;
        Ok::<_, FriendCommandError>(report)
    }
    .await;
    node.shutdown().await;
    let report = result?;
    let value = serde_json::json!({
        "stores_selected": report.stores_selected,
        "stores_connected": report.stores_connected,
        "setup_failed": report.setup_failed,
        "items": report.items,
        "charged_bytes": report.charged_bytes,
        "bodies": report.bodies,
        "acknowledged": report.acknowledged,
        "bounded_stop": report.bounded_stop,
        "issues": report.issues,
    });
    if output.is_json() {
        write_json(&value)?;
    } else {
        println!("{}", serde_json::to_string_pretty(&value)?);
    }

    Ok(())
}

fn pending(output: OutputMode) -> Result<(), FriendCommandError> {
    let app = HubApp::open(None)?;
    let identity = app
        .activate_local_account()?
        .ok_or(FriendCommandError::AccountNotInitialized)?;
    let contacts = app
        .store()
        .account_views()
        .materialize_current_checkpoint(identity.account_id())?
        .map(|checkpoint| {
            checkpoint
                .snapshot
                .id_body
                .contacts
                .as_slice()
                .iter()
                .filter(|contact| contact.state == hub_core::wire::ContactState::PENDING)
                .cloned()
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if output.is_json() {
        let values = contacts
            .iter()
            .map(|contact| {
                serde_json::json!({
                    "peer_account_id": encode_id(contact.peer_account.as_bytes()),
                    "request_id": contact.request_id.map(|id| encode_id(id.as_bytes())),
                })
            })
            .collect::<Vec<_>>();
        write_json(&serde_json::json!({
            "pending_count": values.len(),
            "requests": values,
        }))?;
    } else {
        println!("pending_count={}", contacts.len());
        for contact in contacts {
            println!(
                "peer_account_id={}",
                encode_id(contact.peer_account.as_bytes())
            );
            if let Some(request_id) = contact.request_id {
                println!("request_id={}", encode_id(request_id.as_bytes()));
            }
        }
    }
    Ok(())
}

async fn request(
    code: String,
    display_name: String,
    mailbox_config: Option<PathBuf>,
    local_only: bool,
    output: OutputMode,
) -> Result<(), FriendCommandError> {
    let display_name = FriendDisplayName::new(display_name)?;
    let app = HubApp::open(None)?;
    configure_mailbox(&app, mailbox_config.as_deref())?;
    let unlocked = app.unlock_local_device_platform_user().await?;
    let mode = if local_only {
        EndpointMode::LocalOnly
    } else {
        EndpointMode::Public
    };
    let node = unlocked.bind(mode).await?;
    let result = async {
        let now_ms = super::hub_key::current_time_ms()?;
        let local = node.prepare_local_hub_card(&app, now_ms)?;
        node.publish_local_hub_card(&app, &local, now_ms).await?;
        let peer = resolve_input(&app, &node, &code).await?;
        send_friend_request(
            &app,
            &node,
            peer.imported().card(),
            display_name,
            None,
            now_ms,
        )
        .await
        .map_err(FriendCommandError::from)
    }
    .await;
    node.shutdown().await;
    let delivery = result?;
    write_delivery(delivery, output)
}

fn write_delivery(
    delivery: hub_app::FriendControlDelivery,
    output: OutputMode,
) -> Result<(), FriendCommandError> {
    let path = delivery_path(delivery.path);
    if output.is_json() {
        write_json(&serde_json::json!({
            "peer_account_id": encode_id(delivery.peer_account.as_bytes()),
            "request_id": encode_id(delivery.request_id.as_bytes()),
            "delivery_id": delivery.delivery_id.map(|id| encode_id(id.as_bytes())),
            "packet_id": delivery.packet_id.map(|id| encode_id(id.as_bytes())),
            "delivery_path": path,
            "receipt_verified": delivery.path == FriendDeliveryPath::DirectReceipt,
            "outbox_pending": delivery.path != FriendDeliveryPath::DirectReceipt,
        }))?;
    } else {
        println!(
            "peer_account_id={}",
            encode_id(delivery.peer_account.as_bytes())
        );
        println!("request_id={}", encode_id(delivery.request_id.as_bytes()));
        if let Some(id) = delivery.delivery_id {
            println!("delivery_id={}", encode_id(id.as_bytes()));
        }
        if let Some(id) = delivery.packet_id {
            println!("packet_id={}", encode_id(id.as_bytes()));
        }
        println!("delivery_path={path}");
        println!(
            "receipt_verified={}",
            delivery.path == FriendDeliveryPath::DirectReceipt
        );
        println!(
            "outbox_pending={}",
            delivery.path != FriendDeliveryPath::DirectReceipt
        );
    }
    Ok(())
}

const fn delivery_path(path: FriendDeliveryPath) -> &'static str {
    match path {
        FriendDeliveryPath::DirectReceipt => "direct_receipt",
        FriendDeliveryPath::DirectDelivered => "direct_delivered",
        FriendDeliveryPath::MailboxSubmitted => "mailbox_submitted",
        FriendDeliveryPath::Deferred => "deferred",
        FriendDeliveryPath::DirectOnly => "direct_only",
        FriendDeliveryPath::RetryLater => "retry_later",
    }
}

fn parse_request_id(value: &str) -> Result<FriendRequestId, FriendCommandError> {
    let bytes = data_encoding::HEXLOWER
        .decode(value.as_bytes())
        .map_err(|_| FriendCommandError::InvalidRequestId)?;
    let bytes: [u8; 16] = bytes
        .try_into()
        .map_err(|_| FriendCommandError::InvalidRequestId)?;
    Ok(FriendRequestId::from_bytes(bytes))
}

async fn resolve(
    code: String,
    mailbox_config: Option<PathBuf>,
    local_only: bool,
    output: OutputMode,
) -> Result<(), FriendCommandError> {
    let app = HubApp::open(None)?;
    configure_mailbox(&app, mailbox_config.as_deref())?;
    let unlocked = app.unlock_local_device_platform_user().await?;
    let mode = if local_only {
        EndpointMode::LocalOnly
    } else {
        EndpointMode::Public
    };
    let node = unlocked.bind(mode).await?;
    let result = resolve_input(&app, &node, &code).await;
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

async fn resolve_input(
    app: &HubApp,
    node: &hub_app::LocalDeviceNode,
    input: &str,
) -> Result<hub_app::ResolvedFriendCode, FriendCommandError> {
    if input.starts_with(hub_core::friend_invite::FRIEND_INVITE_PREFIX) {
        let invite = hub_core::friend_invite::FriendInvite::parse(input)?;
        Ok(hub_app::import_friend_invite_on_endpoint(
            app,
            node.endpoint(),
            node.identity().account_id(),
            &invite,
        )
        .await?)
    } else {
        Ok(resolve_friend_code(app, node, FriendCode::parse(input)?).await?)
    }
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
    #[error("local account is not initialized")]
    AccountNotInitialized,
    #[error("request id must be 32 lowercase hexadecimal characters")]
    InvalidRequestId,
    #[error("account id must be 64 lowercase hexadecimal characters")]
    InvalidAccountId,
    #[error("payload must be URL-safe base64 without padding")]
    InvalidPayloadBase64,
    #[error("payload input is empty")]
    PayloadMissing,
    #[error("payload input exceeds the inline packet limit")]
    PayloadTooLarge,
    #[error(transparent)]
    FriendCode(#[from] hub_core::friend_code::FriendCodeError),
    #[error(transparent)]
    FriendInvite(#[from] hub_core::friend_invite::FriendInviteError),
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
    Activation(#[from] hub_app::LocalAccountActivationError),
    #[error(transparent)]
    AccountView(#[from] hub_store::AccountViewCheckpointStoreError),
    #[error(transparent)]
    MailboxInbox(#[from] hub_app::MailboxInboxError),
    #[error(transparent)]
    Control(Box<hub_app::mailbox::requests::ControlError>),
    #[error(transparent)]
    Entropy(#[from] hub_crypto::EntropyError),
    #[error(transparent)]
    Resolution(#[from] hub_app::FriendCodeResolutionError),
    #[error(transparent)]
    Outbound(Box<hub_app::FriendControlOutboundError>),
    #[error(transparent)]
    PacketOutbound(Box<hub_app::FriendPacketOutboundError>),
    #[error(transparent)]
    Outbox(#[from] hub_store::OutboxStoreError),
    #[error(transparent)]
    ContentType(#[from] hub_core::wire::ContentTypeError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Limit(#[from] hub_core::bounded::LimitError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

impl From<hub_app::FriendControlOutboundError> for FriendCommandError {
    fn from(error: hub_app::FriendControlOutboundError) -> Self {
        Self::Outbound(Box::new(error))
    }
}

impl From<hub_app::FriendPacketOutboundError> for FriendCommandError {
    fn from(error: hub_app::FriendPacketOutboundError) -> Self {
        Self::PacketOutbound(Box::new(error))
    }
}
