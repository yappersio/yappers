use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use clap::Subcommand;
use hub_app::{
    AccountNetworkSupervisor, AccountProtocolServer, DeviceAuthorityStatus, HubApp,
    PairingApproverServer, PairingComparisonGate, PendingDevicePairing,
};
use hub_core::ids::DeviceId;
use hub_core::pairing_code::{PairingCodeError, decode_pairing_qr};
use hub_crypto::OsEntropy;
use hub_net::EndpointMode;
use zeroize::Zeroizing;

use super::{OutputMode, encode_id};

const MAX_PAIRING_CODE_INPUT_BYTES: u64 = 2 * 1024;

#[derive(Debug, Subcommand)]
pub enum DeviceCommand {
    /// List current and historical account device generations.
    List,
    /// Revoke one active device generation at its last accepted head.
    Revoke {
        /// Device id as 64 lowercase hexadecimal characters.
        device_id: String,
        /// Exact device generation to revoke.
        generation: u32,
    },
    /// Show durable per-peer account sync state.
    SyncStatus,
    /// Serve the account's shared friend, governance, and sync endpoint.
    SyncListen {
        /// Use loopback-only transport for local multi-client testing.
        #[arg(long)]
        local: bool,
    },
    /// Pull and merge account documents with one active account device.
    Sync {
        /// Device id as 64 lowercase hexadecimal characters.
        device_id: String,
        /// Exact active device generation.
        generation: u32,
        /// Use loopback-only transport for local multi-client testing.
        #[arg(long)]
        local: bool,
        /// Add a live direct address advertised by the target listener.
        #[arg(long = "direct-address")]
        direct_addresses: Vec<SocketAddr>,
    },
    /// Show a QR payload and wait for an existing root device to pair this device.
    PairListen {
        /// Use loopback-only transport for local multi-client testing.
        #[arg(long)]
        local: bool,
    },
    /// Read a pairing QR payload from hidden input and authorize the new device.
    PairApprove {
        /// Use loopback-only transport for local multi-client testing.
        #[arg(long)]
        local: bool,
    },
    /// #79: show a `hubjoin:` code from this existing device and approve its first scanner.
    Invite {
        /// Use loopback-only transport for local multi-client testing.
        #[arg(long)]
        local: bool,
    },
    /// #79: join an existing account from its `hubjoin:` code.
    Join {
        /// The `hubjoin:` code shown on the existing device.
        code: String,
        /// Use loopback-only transport for local multi-client testing.
        #[arg(long)]
        local: bool,
    },
}

pub async fn run(command: DeviceCommand, output: OutputMode) -> Result<(), DeviceCommandError> {
    match command {
        DeviceCommand::List => list(output),
        DeviceCommand::Revoke {
            device_id,
            generation,
        } => revoke(&device_id, generation, output).await,
        DeviceCommand::SyncStatus => sync_status(output),
        DeviceCommand::SyncListen { local } => {
            reject_json(output)?;
            sync_listen(mode(local)).await
        }
        DeviceCommand::Sync {
            device_id,
            generation,
            local,
            direct_addresses,
        } => {
            sync(
                &device_id,
                generation,
                mode(local),
                &direct_addresses,
                output,
            )
            .await
        }
        DeviceCommand::PairListen { local } => {
            reject_json(output)?;
            pair_listen(mode(local)).await
        }
        DeviceCommand::PairApprove { local } => {
            reject_json(output)?;
            pair_approve(mode(local)).await
        }
        DeviceCommand::Invite { local } => {
            reject_json(output)?;
            invite(mode(local)).await
        }
        DeviceCommand::Join { code, local } => {
            reject_json(output)?;
            join(&code, mode(local)).await
        }
    }
}

async fn invite(mode: EndpointMode) -> Result<(), DeviceCommandError> {
    let app = Arc::new(HubApp::open(None)?);
    let mut supervisor = AccountNetworkSupervisor::start(Arc::clone(&app), mode)
        .await
        .map_err(|error| DeviceCommandError::Pairing(error.to_string()))?;
    let opened = supervisor
        .open_pairing_invitation()
        .await
        .map_err(|error| DeviceCommandError::Pairing(error.to_string()))?;
    println!("pairing_code={}", opened.code());
    println!("session_id={}", encode_id(opened.session_id.as_bytes()));
    io::stdout().flush()?;
    let claimed =
        opened.handle.claimed().await.map_err(|error| {
            DeviceCommandError::Pairing(format!("the shown code ended: {error:?}"))
        })?;
    let begun = supervisor
        .begin_pairing_approval(
            claimed.qr(),
            hub_app::PairingOrigin::OwnInvitation(opened.handle.clone()),
        )
        .await
        .map_err(|error| DeviceCommandError::Pairing(error.to_string()))?;
    let decision = tokio::time::timeout_at(
        begun.deadline(),
        CliComparisonGate.decide(begun.prompt().clone()),
    )
    .await
    .ok();
    let confirmed = begun
        .finish_comparison(decision)
        .await
        .map_err(|error| DeviceCommandError::Pairing(error.to_string()))?;
    let report = supervisor
        .finish_pairing_approval(confirmed)
        .await
        .map_err(|error| DeviceCommandError::Pairing(error.to_string()))?;
    println!("authorized=true");
    println!(
        "account_id={}",
        encode_id(report.bootstrap.account_id.as_bytes())
    );
    println!(
        "device_id={}",
        encode_id(report.bootstrap.device_id.as_bytes())
    );
    println!("device_generation={}", report.bootstrap.device_generation);
    supervisor.shutdown().await.ok();
    Ok(())
}

async fn join(code: &str, mode: EndpointMode) -> Result<(), DeviceCommandError> {
    let code = Zeroizing::new(code.to_owned());
    let decoded = hub_core::pairing_code::decode_pairing_code(code.trim())?;
    let invitation = match decoded {
        hub_core::pairing_code::PairingCode::Invitation(invitation) => invitation,
        hub_core::pairing_code::PairingCode::Offer(_) => {
            return Err(DeviceCommandError::Pairing(
                "that is a hubpair: code, not a hubjoin: code".to_owned(),
            ));
        }
    };
    let app = Arc::new(HubApp::open(None)?);
    let pending = PendingDevicePairing::start_from_invitation(
        app,
        mode,
        &hub_net::RelayChoice::Default,
        invitation,
    )
    .await
    .map_err(|error| DeviceCommandError::Joiner(Box::new(error)))?;
    println!("session_id={}", encode_id(pending.session_id().as_bytes()));
    io::stdout().flush()?;
    let comparison = pending.comparison();
    let report = pending
        .complete_until(std::future::pending::<()>(), move |progress| {
            if let hub_app::DevicePairingProgress::ComparingWords(prompt) = progress {
                print_comparison(&prompt);
                let _ = comparison.answer(read_comparison_answer());
            }
        })
        .await
        .map_err(|error| DeviceCommandError::Joiner(Box::new(error)))?;
    println!("joined=true");
    println!(
        "account_id={}",
        encode_id(report.identity.account_id().as_bytes())
    );
    println!(
        "device_id={}",
        encode_id(report.identity.device_id().as_bytes())
    );
    Ok(())
}

fn sync_status(output: OutputMode) -> Result<(), DeviceCommandError> {
    let app = Arc::new(HubApp::open(None)?);
    let status = app.account_sync().status()?;
    if output.is_json() {
        let peers = status
            .peers
            .iter()
            .map(|peer| {
                serde_json::json!({
                    "device_id": encode_id(peer.device_id.as_bytes()),
                    "device_generation": peer.device_generation,
                    "recorded_documents": peer.recorded_documents,
                    "total_documents": peer.total_documents,
                })
            })
            .collect::<Vec<_>>();
        super::write_json(&serde_json::json!({
            "account_id": encode_id(status.account_id.as_bytes()),
            "manifest_id": encode_id(status.manifest_id.as_bytes()),
            "local_device_id": encode_id(status.local_device_id.as_bytes()),
            "local_device_generation": status.local_device_generation,
            "total_documents": status.total_documents,
            "peers": peers,
        }))?;
        return Ok(());
    }
    println!("account_id={}", encode_id(status.account_id.as_bytes()));
    println!("manifest_id={}", encode_id(status.manifest_id.as_bytes()));
    println!("total_documents={}", status.total_documents);
    for peer in status.peers {
        println!(
            "device_id={} generation={} recorded_documents={} total_documents={}",
            encode_id(peer.device_id.as_bytes()),
            peer.device_generation,
            peer.recorded_documents,
            peer.total_documents,
        );
    }
    Ok(())
}

async fn sync_listen(mode: EndpointMode) -> Result<(), DeviceCommandError> {
    let app = Arc::new(HubApp::open(None)?);
    // Device sync authorizes peers through the activated account authority, as the desktop
    // runtime activates the account before it serves.
    app.activate_local_account()?
        .ok_or(DeviceCommandError::AccountNotInitialized)?;
    let server = AccountProtocolServer::start(app, mode).await?;
    let identity = server.identity();
    let address = server.endpoint_addr();
    println!("sync_listening=true");
    println!("account_id={}", encode_id(identity.account_id().as_bytes()));
    println!("device_id={}", encode_id(identity.device_id().as_bytes()));
    println!("device_generation={}", identity.device_generation());
    println!(
        "iroh_endpoint_id={}",
        encode_id(identity.iroh_endpoint_id().as_bytes())
    );
    for direct in address.ip_addrs() {
        println!("direct_address={direct}");
    }
    for relay in address.relay_urls() {
        println!("relay_url={relay}");
    }
    io::stdout().flush()?;
    tokio::signal::ctrl_c().await?;
    server.shutdown().await?;
    Ok(())
}

async fn sync(
    encoded_device_id: &str,
    generation: u32,
    mode: EndpointMode,
    direct_addresses: &[SocketAddr],
    output: OutputMode,
) -> Result<(), DeviceCommandError> {
    let peer_device_id = parse_device_id(encoded_device_id)?;
    let app = Arc::new(HubApp::open(None)?);
    let mut destination = app.account_sync().destination(peer_device_id, generation)?;
    for address in direct_addresses {
        destination = destination.with_ip_addr(*address);
    }
    let node = app
        .unlock_local_device_platform_user()
        .await?
        .bind(mode)
        .await?;
    let observed_now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| DeviceCommandError::ClockBeforeUnixEpoch)?
        .as_millis()
        .try_into()
        .map_err(|_| DeviceCommandError::ClockMillisOverflow)?;
    node.refresh_device_route(&app, observed_now_ms)?;
    let report = app
        .account_sync()
        .sync_peer(
            &node,
            destination,
            peer_device_id,
            generation,
            &mut OsEntropy,
        )
        .await;
    node.shutdown().await;
    let report = report?;
    if output.is_json() {
        let documents = report
            .documents
            .iter()
            .map(|document| {
                serde_json::json!({
                    "document_id": encode_id(document.document_id.as_bytes()),
                    "sent_messages": document.sync.sent_messages,
                    "received_messages": document.sync.received_messages,
                    "applied_changes": document.sync.applied_changes,
                    "turns": document.sync.turns,
                })
            })
            .collect::<Vec<_>>();
        super::write_json(&serde_json::json!({
            "synced": true,
            "account_id": encode_id(report.account_id.as_bytes()),
            "manifest_id": encode_id(report.manifest_id.as_bytes()),
            "peer_device_id": encode_id(report.peer_device_id.as_bytes()),
            "peer_device_generation": report.peer_device_generation,
            "catalog_id": encode_id(report.catalog_id.as_bytes()),
            "manifest_refreshed": report.manifest_refreshed,
            "refreshed_peer_governance": report.refreshed_peer_governance,
            "documents": documents,
        }))?;
        return Ok(());
    }
    println!("synced=true");
    println!(
        "peer_device_id={}",
        encode_id(report.peer_device_id.as_bytes())
    );
    println!("peer_device_generation={}", report.peer_device_generation);
    println!("documents={}", report.documents.len());
    println!("manifest_refreshed={}", report.manifest_refreshed);
    println!(
        "refreshed_peer_governance={}",
        report.refreshed_peer_governance
    );
    Ok(())
}

fn list(output: OutputMode) -> Result<(), DeviceCommandError> {
    let app = HubApp::open(None)?;
    let list = app.devices().list()?;
    if output.is_json() {
        let devices = list
            .devices
            .iter()
            .map(|device| {
                serde_json::json!({
                    "device_id": encode_id(device.device_id.as_bytes()),
                    "device_generation": device.device_generation,
                    "status": status_label(device.status),
                    "is_local": device.is_local,
                    "iroh_endpoint_id": device
                        .iroh_endpoint_id
                        .map(|id| encode_id(id.as_bytes())),
                })
            })
            .collect::<Vec<_>>();
        super::write_json(&serde_json::json!({
            "account_id": encode_id(list.account_id.as_bytes()),
            "manifest_id": encode_id(list.manifest_id.as_bytes()),
            "devices": devices,
        }))?;
        return Ok(());
    }
    println!("account_id={}", encode_id(list.account_id.as_bytes()));
    println!("manifest_id={}", encode_id(list.manifest_id.as_bytes()));
    for device in list.devices {
        let endpoint = device
            .iroh_endpoint_id
            .map_or_else(|| "none".to_owned(), |id| encode_id(id.as_bytes()));
        println!(
            "device_id={} generation={} status={} local={} iroh_endpoint_id={endpoint}",
            encode_id(device.device_id.as_bytes()),
            device.device_generation,
            status_label(device.status),
            device.is_local,
        );
    }
    Ok(())
}

async fn revoke(
    encoded_device_id: &str,
    generation: u32,
    output: OutputMode,
) -> Result<(), DeviceCommandError> {
    let device_id = parse_device_id(encoded_device_id)?;
    let app = HubApp::open(None)?;
    let prepared = app.devices().prepare_revoke(device_id, generation)?;
    let root = app.unlock_local_root_platform_user().await?;
    let report = app.devices().commit_revoke(root, prepared)?;
    if output.is_json() {
        super::write_json(&serde_json::json!({
            "revoked": true,
            "account_id": encode_id(report.account_id.as_bytes()),
            "device_id": encode_id(report.device_id.as_bytes()),
            "device_generation": report.device_generation,
            "governance_op_id": encode_id(report.governance_op_id.as_bytes()),
            "manifest_id": encode_id(report.manifest_id.as_bytes()),
            "frozen_seq": report.frozen_seq,
            "frozen_head": report.frozen_head.map(|id| encode_id(id.as_bytes())),
            "view_refresh_degraded": report.view_refresh_degraded,
        }))?;
        return Ok(());
    }
    println!("revoked=true");
    println!("device_id={}", encode_id(report.device_id.as_bytes()));
    println!("device_generation={}", report.device_generation);
    println!("frozen_seq={}", report.frozen_seq);
    println!(
        "frozen_head={}",
        report
            .frozen_head
            .map_or_else(|| "none".to_owned(), |id| encode_id(id.as_bytes()))
    );
    println!("manifest_id={}", encode_id(report.manifest_id.as_bytes()));
    println!("view_refresh_degraded={}", report.view_refresh_degraded);
    Ok(())
}

fn reject_json(output: OutputMode) -> Result<(), DeviceCommandError> {
    if output.is_json() {
        return Err(DeviceCommandError::JsonUnsupported);
    }
    Ok(())
}

const fn status_label(status: DeviceAuthorityStatus) -> &'static str {
    match status {
        DeviceAuthorityStatus::Active => "active",
        DeviceAuthorityStatus::Pending => "pending",
        DeviceAuthorityStatus::Revoked => "revoked",
        DeviceAuthorityStatus::Conflict => "conflict",
        DeviceAuthorityStatus::Inactive => "inactive",
    }
}

fn parse_device_id(value: &str) -> Result<DeviceId, DeviceCommandError> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(DeviceCommandError::InvalidDeviceId);
    }
    let bytes = data_encoding::HEXLOWER
        .decode(value.as_bytes())
        .map_err(|_| DeviceCommandError::InvalidDeviceId)?;
    let bytes: [u8; 32] = bytes
        .try_into()
        .map_err(|_| DeviceCommandError::InvalidDeviceId)?;
    Ok(DeviceId::from_bytes(bytes))
}

async fn pair_listen(mode: EndpointMode) -> Result<(), DeviceCommandError> {
    let app = Arc::new(HubApp::open(None)?);
    let pending =
        PendingDevicePairing::start(Arc::clone(&app), mode, &hub_net::RelayChoice::Default)
            .await
            .map_err(|error| DeviceCommandError::Joiner(Box::new(error)))?;
    println!(
        "pairing_code={}",
        pending.pairing_code().expect("forward pairing code")
    );
    io::stdout().flush()?;
    let comparison = pending.comparison();
    let report = pending
        .complete_until(std::future::pending(), move |progress| {
            if let hub_app::DevicePairingProgress::ComparingWords(prompt) = progress {
                print_comparison(&prompt);
                let _ = comparison.answer(read_comparison_answer());
            }
        })
        .await
        .map_err(|error| DeviceCommandError::Joiner(Box::new(error)))?;
    println!("paired=true");
    println!(
        "account_id={}",
        encode_id(report.identity.account_id().as_bytes())
    );
    println!(
        "device_id={}",
        encode_id(report.identity.device_id().as_bytes())
    );
    println!("device_generation={}", report.identity.device_generation());
    println!(
        "iroh_endpoint_id={}",
        encode_id(report.identity.iroh_endpoint_id().as_bytes())
    );
    Ok(())
}

fn print_comparison(prompt: &hub_app::PairingComparisonPrompt) {
    println!("comparison_words={}", prompt.words.join(" "));
    println!(
        "approver_account={}",
        encode_id(prompt.account_id.as_bytes())
    );
    println!(
        "approver_name={}",
        prompt
            .display_name
            .as_ref()
            .map_or("No name set", |name| name.as_str())
    );
    println!("do_the_words_match_y_n=");
    io::stdout().flush().ok();
}

fn read_comparison_answer() -> hub_app::PairingComparisonDecision {
    let mut line = String::new();
    if io::stdin().read_line(&mut line).is_ok() && line.trim().eq_ignore_ascii_case("y") {
        hub_app::PairingComparisonDecision::Match
    } else {
        hub_app::PairingComparisonDecision::Mismatch
    }
}

struct CliComparisonGate;

impl hub_app::PairingComparisonGate for CliComparisonGate {
    fn decide(&self, prompt: hub_app::PairingComparisonPrompt) -> hub_app::PairingComparisonFuture {
        Box::pin(async move {
            print_comparison(&prompt);
            read_comparison_answer()
        })
    }
}

async fn pair_approve(mode: EndpointMode) -> Result<(), DeviceCommandError> {
    let code = read_pairing_code()?;
    let qr = decode_pairing_qr(code.trim())?;
    drop(code);
    let app = Arc::new(HubApp::open(None)?);
    let server = PairingApproverServer::approve(
        app,
        &qr,
        mode,
        &hub_net::RelayChoice::Default,
        &CliComparisonGate,
    )
    .await
    .map_err(|error| DeviceCommandError::Approver(Box::new(error)))?;
    drop(qr);
    let report = server.report();
    println!("authorized=true");
    println!("account_id={}", encode_id(report.account_id.as_bytes()));
    println!("device_id={}", encode_id(report.device_id.as_bytes()));
    println!("device_generation={}", report.device_generation);
    for direct in server.endpoint_addr().ip_addrs() {
        println!("direct_address={direct}");
    }
    println!("serving_catch_up=true");
    io::stdout().flush()?;
    tokio::signal::ctrl_c().await?;
    server
        .shutdown()
        .await
        .map_err(|error| DeviceCommandError::Approver(Box::new(error)))?;
    Ok(())
}

fn read_pairing_code() -> Result<Zeroizing<String>, DeviceCommandError> {
    let stdin = io::stdin();
    let input = if stdin.is_terminal() {
        Zeroizing::new(rpassword::prompt_password("Pairing QR payload: ")?)
    } else {
        // One line, not the whole stream: the comparison answer (T49) follows
        // on the same stdin.
        let mut input = Zeroizing::new(String::new());
        stdin
            .lock()
            .take(MAX_PAIRING_CODE_INPUT_BYTES + 1)
            .read_line(&mut input)?;
        input
    };
    if input.len() as u64 > MAX_PAIRING_CODE_INPUT_BYTES {
        return Err(DeviceCommandError::PairingCodeTooLarge);
    }
    if input.trim().is_empty() {
        return Err(DeviceCommandError::PairingCodeMissing);
    }
    Ok(input)
}

const fn mode(local: bool) -> EndpointMode {
    if local {
        EndpointMode::LocalOnly
    } else {
        EndpointMode::Public
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DeviceCommandError {
    #[error("device pairing commands do not support --json")]
    JsonUnsupported,
    #[error("local account is not initialized")]
    AccountNotInitialized,
    #[error("device id must be exactly 64 lowercase hexadecimal characters")]
    InvalidDeviceId,
    #[error("local wall clock is before Unix epoch")]
    ClockBeforeUnixEpoch,
    #[error("local wall clock milliseconds exceed u64 range")]
    ClockMillisOverflow,
    #[error("pairing QR payload is empty")]
    PairingCodeMissing,
    #[error("pairing QR payload exceeds 2048 bytes")]
    PairingCodeTooLarge,
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    PairingCode(#[from] PairingCodeError),
    #[error(transparent)]
    Joiner(Box<hub_app::DevicePairingError>),
    #[error(transparent)]
    Approver(Box<hub_app::PairingApproverError>),
    #[error("pairing failed: {0}")]
    Pairing(String),
    #[error(transparent)]
    DeviceManagement(Box<hub_app::DeviceManagementError>),
    #[error(transparent)]
    AccountSync(Box<hub_app::AccountSyncError>),
    #[error(transparent)]
    AccountProtocolServer(Box<hub_app::AccountProtocolServerError>),
    #[error(transparent)]
    Activation(#[from] hub_app::LocalAccountActivationError),
    #[error(transparent)]
    RootUnlock(#[from] hub_app::LocalRootUnlockError),
    #[error(transparent)]
    DeviceUnlock(#[from] hub_app::LocalDeviceUnlockError),
    #[error(transparent)]
    DeviceBind(#[from] hub_app::LocalDeviceBindError),
    #[error(transparent)]
    DeviceRouteEnvelope(#[from] hub_app::LocalDeviceRouteEnvelopeError),
    #[error(transparent)]
    Store(#[from] hub_store::StoreError),
}

impl From<hub_app::DeviceManagementError> for DeviceCommandError {
    fn from(error: hub_app::DeviceManagementError) -> Self {
        Self::DeviceManagement(Box::new(error))
    }
}

impl From<hub_app::AccountSyncError> for DeviceCommandError {
    fn from(error: hub_app::AccountSyncError) -> Self {
        Self::AccountSync(Box::new(error))
    }
}

impl From<hub_app::AccountProtocolServerError> for DeviceCommandError {
    fn from(error: hub_app::AccountProtocolServerError) -> Self {
        Self::AccountProtocolServer(Box::new(error))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_id_parser_is_strict_lower_hex() {
        let valid = "ab".repeat(32);
        assert_eq!(
            parse_device_id(&valid).unwrap(),
            DeviceId::from_bytes([0xab; 32])
        );
        assert!(parse_device_id(&valid.to_uppercase()).is_err());
        assert!(parse_device_id("01").is_err());
    }
}
