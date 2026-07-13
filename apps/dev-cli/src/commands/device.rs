use std::io::{self, IsTerminal, Read, Write};
use std::sync::Arc;

use clap::Subcommand;
use hub_app::{HubApp, PairingApproverServer, PendingDevicePairing};
use hub_core::pairing_code::{PairingCodeError, decode_pairing_qr};
use hub_net::EndpointMode;
use zeroize::Zeroizing;

use super::{OutputMode, encode_id};

const MAX_PAIRING_CODE_INPUT_BYTES: u64 = 2 * 1024;

#[derive(Debug, Subcommand)]
pub enum DeviceCommand {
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
    if output.is_json() {
        return Err(DeviceCommandError::JsonUnsupported);
    }
    match command {
        DeviceCommand::PairListen { local } => pair_listen(mode(local)).await,
        DeviceCommand::PairApprove { local } => pair_approve(mode(local)).await,
    }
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
    #[error("pairing QR payload is empty")]
    PairingCodeMissing,
    #[error("pairing QR payload exceeds 2048 bytes")]
    PairingCodeTooLarge,
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    PairingCode(#[from] PairingCodeError),
    #[error(transparent)]
    Joiner(Box<hub_app::DevicePairingError>),
    #[error(transparent)]
    Approver(Box<hub_app::PairingApproverError>),
    #[error(transparent)]
    Store(#[from] hub_store::StoreError),
}
