use std::io::{self, IsTerminal, Read, Write};
use std::sync::Arc;

use clap::Subcommand;
use hub_app::{DeviceAuthorityStatus, HubApp, PairingApproverServer, PendingDevicePairing};
use hub_core::ids::DeviceId;
use hub_core::pairing_code::{PairingCodeError, decode_pairing_qr};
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
}

pub async fn run(command: DeviceCommand, output: OutputMode) -> Result<(), DeviceCommandError> {
    match command {
        DeviceCommand::List => list(output),
        DeviceCommand::Revoke {
            device_id,
            generation,
        } => revoke(&device_id, generation, output),
        DeviceCommand::PairListen { local } => {
            reject_json(output)?;
            pair_listen(mode(local)).await
        }
        DeviceCommand::PairApprove { local } => {
            reject_json(output)?;
            pair_approve(mode(local)).await
        }
    }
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

fn revoke(
    encoded_device_id: &str,
    generation: u32,
    output: OutputMode,
) -> Result<(), DeviceCommandError> {
    let device_id = parse_device_id(encoded_device_id)?;
    let app = HubApp::open(None)?;
    let prepared = app.devices().prepare_revoke(device_id, generation)?;
    let root = app.unlock_local_root_windows()?;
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
    let pending = PendingDevicePairing::start(Arc::clone(&app), mode)
        .await
        .map_err(|error| DeviceCommandError::Joiner(Box::new(error)))?;
    println!("pairing_code={}", pending.pairing_code());
    io::stdout().flush()?;
    let report = pending
        .complete()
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

async fn pair_approve(mode: EndpointMode) -> Result<(), DeviceCommandError> {
    let code = read_pairing_code()?;
    let qr = decode_pairing_qr(code.trim())?;
    drop(code);
    let app = Arc::new(HubApp::open(None)?);
    let server = PairingApproverServer::approve(app, &qr, mode)
        .await
        .map_err(|error| DeviceCommandError::Approver(Box::new(error)))?;
    drop(qr);
    let report = server.report();
    println!("authorized=true");
    println!("account_id={}", encode_id(report.account_id.as_bytes()));
    println!("device_id={}", encode_id(report.device_id.as_bytes()));
    println!("device_generation={}", report.device_generation);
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
        let mut input = Zeroizing::new(String::new());
        stdin
            .lock()
            .take(MAX_PAIRING_CODE_INPUT_BYTES + 1)
            .read_to_string(&mut input)?;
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
    #[error("device id must be exactly 64 lowercase hexadecimal characters")]
    InvalidDeviceId,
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
    #[error(transparent)]
    DeviceManagement(Box<hub_app::DeviceManagementError>),
    #[error(transparent)]
    RootUnlock(#[from] hub_app::LocalRootUnlockError),
    #[error(transparent)]
    Store(#[from] hub_store::StoreError),
}

impl From<hub_app::DeviceManagementError> for DeviceCommandError {
    fn from(error: hub_app::DeviceManagementError) -> Self {
        Self::DeviceManagement(Box::new(error))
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
