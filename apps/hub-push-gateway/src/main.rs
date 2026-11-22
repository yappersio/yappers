//! The Yappers push gateway (R5): holds the APNs and FCM credentials and wakes
//! devices for the mailboxes that hold their sealed registrations. It sees a
//! device's push token, its platform and the time of each wake; never an
//! account, a sender or any content. It keeps nothing on disk but its config
//! and keys. `deploy/hub-push-gateway/` has its config and systemd unit.

mod apns;
mod config;
mod fcm;
mod jwt;
mod limits;
mod providers;
mod server;

use std::{
    io::Write,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::Arc,
};

use clap::{Parser, Subcommand};
use data_encoding::HEXLOWER;
use hub_core::ids::IrohEndpointId;
use hub_crypto::{OsEntropy, push::PushGatewaySecret};
use zeroize::Zeroizing;

#[derive(Debug, Parser)]
#[command(
    name = "hub-push-gateway",
    about = "Yappers content-free wake push gateway"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Serves `POST /v1/wake` as the config says.
    Serve {
        #[arg(long)]
        config: PathBuf,
    },
    /// Writes a new gateway key to a file that must not exist yet, and prints
    /// its public key and key id: the two values the app build pins.
    Keygen {
        #[arg(long)]
        out: PathBuf,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    let result = match Cli::parse().command {
        Command::Serve { config } => serve(&config).await,
        Command::Keygen { out } => keygen(&out),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("hub-push-gateway: {error}");
            ExitCode::FAILURE
        }
    }
}

fn keygen(out: &Path) -> Result<(), String> {
    let secret = PushGatewaySecret::generate(&mut OsEntropy).map_err(|error| error.to_string())?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options
        .open(out)
        .map_err(|error| format!("{}: {error}", out.display()))?;
    let hex = Zeroizing::new(HEXLOWER.encode(&secret.secret_bytes()[..]));
    writeln!(file, "{}", hex.as_str())
        .and_then(|()| file.sync_all())
        .map_err(|error| format!("{}: {error}", out.display()))?;
    println!(
        "push_gateway_public_key={}",
        HEXLOWER.encode(secret.public_key().as_bytes())
    );
    println!(
        "push_gateway_key_id={}",
        HEXLOWER.encode(&secret.key_id().0)
    );
    Ok(())
}

fn read_text(path: &Path) -> Result<Zeroizing<String>, String> {
    std::fs::read_to_string(path)
        .map(Zeroizing::new)
        .map_err(|error| format!("{}: {error}", path.display()))
}

fn load_key(path: &Path) -> Result<PushGatewaySecret, String> {
    let text = read_text(path)?;
    let bytes = Zeroizing::new(
        HEXLOWER
            .decode(text.trim().as_bytes())
            .map_err(|_| format!("{}: not a hex key", path.display()))?,
    );
    let secret: [u8; 32] = bytes
        .as_slice()
        .try_into()
        .map_err(|_| format!("{}: not a 32-byte key", path.display()))?;
    PushGatewaySecret::from_secret_bytes(Zeroizing::new(secret))
        .map_err(|error| format!("{}: {error}", path.display()))
}

async fn serve(config_path: &Path) -> Result<(), String> {
    let config = config::GatewayConfig::parse(&read_text(config_path)?)
        .map_err(|error| format!("{}: {error}", config_path.display()))?;
    for warning in &config.warnings {
        eprintln!(
            "hub-push-gateway: {}: warning: {warning}",
            config_path.display()
        );
    }
    let keys = config
        .hpke_keys
        .iter()
        .map(|path| load_key(path))
        .collect::<Result<Vec<_>, _>>()?;
    let apns = match &config.apns {
        Some(section) => Some(Arc::new(apns::Apns::new(
            apns::ApnsConfig {
                key_id: section.key_id.clone(),
                team_id: section.team_id.clone(),
                bundle_id: section.bundle_id.clone(),
                base_url: None,
            },
            &read_text(&section.key_path)?,
        )?)),
        None => None,
    };
    let fcm = match &config.fcm {
        Some(section) => {
            let account: fcm::ServiceAccount = serde_json::from_str(&read_text(
                &section.service_account_path,
            )?)
            .map_err(|error| format!("{}: {error}", section.service_account_path.display()))?;
            Some(Arc::new(fcm::Fcm::new(
                section.project_id.clone(),
                account,
                None,
            )?))
        }
        None => None,
    };
    if apns.is_none() && fcm.is_none() {
        return Err("the config names neither [apns] nor [fcm]".to_owned());
    }
    let mailboxes = config
        .mailboxes
        .iter()
        .map(|(id, rate)| {
            let bytes: [u8; 32] = HEXLOWER
                .decode(id.as_bytes())
                .ok()
                .and_then(|bytes| bytes.try_into().ok())
                .ok_or_else(|| format!("[mailboxes] {id}"))?;
            Ok((IrohEndpointId::from_bytes(bytes), *rate))
        })
        .collect::<Result<Vec<_>, String>>()?;
    for key in &keys {
        println!("push_gateway_key_id={}", HEXLOWER.encode(&key.key_id().0));
    }
    let gateway = Arc::new(server::Gateway::new(
        keys,
        Arc::new(providers::Providers { apns, fcm }),
        config.limits,
        &mailboxes,
    ));
    let listener = tokio::net::TcpListener::bind(config.listen)
        .await
        .map_err(|error| format!("{}: {error}", config.listen))?;
    println!("push_gateway_listen={}", config.listen);
    axum::serve(listener, server::router(gateway))
        .with_graceful_shutdown(shutdown_signal())
        .await
        .map_err(|error| error.to_string())
}

/// SIGTERM or SIGINT; Ctrl+C elsewhere.
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let (Ok(mut terminate), Ok(mut interrupt)) = (
            signal(SignalKind::terminate()),
            signal(SignalKind::interrupt()),
        ) else {
            // Without handlers the gateway runs until it is killed.
            return std::future::pending().await;
        };
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
