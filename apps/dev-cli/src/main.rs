mod commands;
mod direct_spike;

use std::{path::PathBuf, process::ExitCode};

use clap::{Parser, Subcommand};
use hub_net::{alpn_label, hub_alpns};

use commands::{
    OutputMode, account::AccountCommand, device::DeviceCommand, friend::FriendCommand,
    g4::G4Command, hub_key::HubKeyCommand, store::StoreCommand,
};

#[derive(Debug, Parser)]
#[command(name = "hub-dev")]
#[command(about = "Development harness for the Iroh Hub MVP")]
struct Cli {
    /// Emit machine-readable JSON where the command supports it.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Print approved MVP Iroh ALPN labels.
    Alpns,
    /// Inspect or maintain the durable local store.
    Store {
        #[command(subcommand)]
        command: StoreCommand,
    },
    /// Create, import, or inspect the local account.
    Account {
        #[command(subcommand)]
        command: AccountCommand,
    },
    /// Pair and authorize account devices.
    Device {
        #[command(subcommand)]
        command: DeviceCommand,
    },
    /// Publish or show this account's shareable friend code.
    HubKey {
        #[command(subcommand)]
        command: HubKeyCommand,
    },
    /// Resolve friend codes and manage friendship state.
    Friend {
        #[command(subcommand)]
        command: FriendCommand,
    },
    /// Run the two-node direct and durable mailbox delivery smoke.
    DirectSpike {
        /// Fresh root under which node-a and node-b stores are created.
        #[arg(long)]
        data_root: PathBuf,
    },
    /// Run the G4 real-network kit: host or join a measured Space, or run
    /// the kit's local relay.
    G4 {
        #[command(subcommand)]
        command: Box<G4Command>,
    },
}

/// Unoptimized builds keep large command futures on the polling thread's stack, and the
/// Windows main thread has only 1 MiB, so the runtime is driven from a thread with an explicit
/// stack, as the desktop drives its commands from runtime threads.
const MAIN_THREAD_STACK_BYTES: usize = 16 * 1024 * 1024;

fn main() -> ExitCode {
    let main_thread = std::thread::Builder::new()
        .name("hub-dev".to_owned())
        .stack_size(MAIN_THREAD_STACK_BYTES)
        .spawn(run_main);
    match main_thread {
        Ok(handle) => match handle.join() {
            Ok(code) => code,
            Err(payload) => std::panic::resume_unwind(payload),
        },
        Err(error) => {
            eprintln!("error: cannot start the CLI thread: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run_main() -> ExitCode {
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("error: cannot start the async runtime: {error}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(run()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            let mut source = error.source();
            while let Some(cause) = source {
                eprintln!("caused by: {cause}");
                source = cause.source();
            }
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // Diagnostics go to stderr only when RUST_LOG asks for them (for example
    // `RUST_LOG=hub_app=debug` while a g4 run is debugged).
    if std::env::var_os("RUST_LOG").is_some() {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
            .with_writer(std::io::stderr)
            .try_init();
    }
    let cli = Cli::parse();
    let output = OutputMode::new(cli.json);

    match cli.command {
        Command::Alpns => {
            if output.is_json() {
                let values = hub_alpns()
                    .map(|alpn| {
                        serde_json::json!({
                            "label": alpn_label(alpn).expect("MVP ALPN must have a label"),
                            "alpn": String::from_utf8_lossy(alpn),
                        })
                    })
                    .collect::<Vec<_>>();
                commands::write_json(&serde_json::Value::Array(values))?;
            } else {
                for alpn in hub_alpns() {
                    let label = alpn_label(alpn).expect("MVP ALPN must have a label");
                    println!("{label} {}", String::from_utf8_lossy(alpn));
                }
            }
        }
        Command::Store { command } => commands::store::run(command, output)?,
        Command::Account { command } => Box::pin(commands::account::run(command, output)).await?,
        Command::Device { command } => Box::pin(commands::device::run(command, output)).await?,
        Command::HubKey { command } => Box::pin(commands::hub_key::run(command, output)).await?,
        Command::Friend { command } => Box::pin(commands::friend::run(command, output)).await?,
        Command::DirectSpike { data_root } => {
            if output.is_json() {
                return Err("direct-spike does not support --json".into());
            }
            Box::pin(direct_spike::run(&data_root)).await?;
        }
        Command::G4 { command } => {
            if output.is_json() {
                return Err("g4 does not support --json".into());
            }
            Box::pin(commands::g4::run(*command)).await?;
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::Cli;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn damaged_anchor_recovery_is_an_explicit_account_command() {
        use clap::Parser;
        assert!(
            Cli::try_parse_from(["hub-dev", "account", "ignore-damaged-restore-anchor"]).is_ok()
        );
    }
}
