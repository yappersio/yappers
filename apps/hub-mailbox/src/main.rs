//! Dedicated current mailbox process; signal handling precedes persistent startup.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod cli;
mod logging;
use clap::Parser;
use hub_mailbox::hosting::{HostError, HostIdentity, HostedService, ServeError};
use std::{future::Future, process::ExitCode, sync::Arc};

#[derive(Debug, thiserror::Error)]
enum RunError {
    #[error(transparent)]
    Metadata(#[from] hub_mailbox_store::StoreError),
    #[error(transparent)]
    Canonical(#[from] hub_core::codec::CanonicalWireError),
    #[error(transparent)]
    Cli(#[from] cli::CliError),
    #[error(transparent)]
    Host(#[from] HostError),
    #[error(transparent)]
    Serve(#[from] ServeError),
    #[error("mailbox startup worker failed")]
    Worker(#[from] tokio::task::JoinError),
    #[error("mailbox signal handler could not start")]
    Signal(#[from] std::io::Error),
}

#[tokio::main]
async fn main() -> ExitCode {
    if logging::install().is_err() {
        eprintln!("hub-mailbox: warning logger could not start");
        return ExitCode::FAILURE;
    }
    match run(cli::Cli::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("hub-mailbox: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: cli::Cli) -> Result<(), RunError> {
    let shutdown = shutdown_signal()?;
    tokio::pin!(shutdown);
    let clock_correction = cli.clock_correction();
    let (directory, store, options) = cli.resolve()?;
    if clock_correction {
        let health = tokio::task::spawn_blocking(move || {
            let identity = Arc::new(HostIdentity::open(&directory, store)?);
            Ok::<_, RunError>(hub_mailbox::hosting::acknowledge_clock_correction(
                &identity,
            )?)
        })
        .await??;
        println!(
            "mailbox_clock_floor_ms={} admission_frozen={}",
            health.floor_ms, health.admission_frozen
        );
        return Ok(());
    }
    if options.push_gateway.is_none() {
        tracing::warn!("Mailbox push is off: set HUB_MAILBOX_PUSH_GATEWAY or --push-gateway");
    }
    let start = async move {
        let identity =
            tokio::task::spawn_blocking(move || HostIdentity::open(&directory, store)).await??;
        Ok::<_, RunError>(HostedService::start(Arc::new(identity), options).await?)
    };
    let service = tokio::select! {
        biased;
        () = &mut shutdown => return Ok(()),
        result = start => result?,
    };
    println!(
        "mailbox_store_id={}",
        data_encoding::HEXLOWER.encode(service.service().store_id().as_bytes())
    );
    println!(
        "mailbox_service_key={}",
        data_encoding::HEXLOWER.encode(service.service().service_key().as_bytes())
    );
    println!("mailbox_endpoint_id={}", service.endpoint_addr().id);
    let description = service.service().public_description()?;
    let descriptor = description.descriptor.decode()?;
    println!(
        "mailbox_relays={}",
        descriptor
            .relays
            .as_slice()
            .iter()
            .map(|relay| String::from_utf8_lossy(relay.as_slice()))
            .collect::<Vec<_>>()
            .join(",")
    );
    println!(
        "mailbox_push={}",
        if descriptor.optional_flags & hub_core::mailbox::service::OPTIONAL_PUSH != 0 {
            "enabled"
        } else {
            "disabled"
        }
    );
    // Named stdout values select existing canonical body types; no endpoint-only
    // route file, additional envelope, schema discriminator or format is invented.
    println!(
        "mailbox_catalog_entry={}",
        data_encoding::HEXLOWER.encode(&hub_core::codec::encode_canonical_body(
            &service.service().catalog_entry()?
        )?)
    );
    println!(
        "mailbox_describe_reply={}",
        data_encoding::HEXLOWER.encode(&hub_core::codec::encode_canonical_body(&description)?)
    );
    tokio::select! {
        () = &mut shutdown => {},
        () = service.service().storage_failed() => {
            service.shutdown().await?;
            return Err(std::io::Error::other("mailbox database reopen failed").into());
        }
    }
    service.shutdown().await?;
    Ok(())
}

#[cfg(unix)]
fn shutdown_signal() -> std::io::Result<impl Future<Output = ()>> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    Ok(async move {
        tokio::select! { _ = terminate.recv() => {}, _ = interrupt.recv() => {} }
    })
}

#[cfg(windows)]
fn shutdown_signal() -> std::io::Result<impl Future<Output = ()>> {
    let mut interrupt = tokio::signal::windows::ctrl_c()?;
    let mut close = tokio::signal::windows::ctrl_close()?;
    let mut logoff = tokio::signal::windows::ctrl_logoff()?;
    let mut stop = tokio::signal::windows::ctrl_shutdown()?;
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => {}, _ = close.recv() => {},
            _ = logoff.recv() => {}, _ = stop.recv() => {},
        }
    })
}
