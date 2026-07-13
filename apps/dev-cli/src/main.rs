mod direct_spike;

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use hub_app::HubApp;
use hub_net::{alpn_label, hub_alpns};

#[derive(Debug, Parser)]
#[command(name = "hub-dev")]
#[command(about = "Development harness for the Iroh Hub MVP")]
struct Cli {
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
    /// Run the two-node direct and offline-mailbox delivery spike.
    DirectSpike {
        /// Fresh root under which node-a and node-b stores are created.
        #[arg(long)]
        data_root: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
enum StoreCommand {
    /// Open, audit, and report the effective durable store.
    Status,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let cli = Cli::parse();

    match cli.command {
        Command::Alpns => {
            for alpn in hub_alpns() {
                let label = alpn_label(alpn).expect("MVP ALPN must have a label");
                println!("{label} {}", String::from_utf8_lossy(alpn));
            }
        }
        Command::Store {
            command: StoreCommand::Status,
        } => {
            let app = HubApp::open(None)?;
            println!("store_open=true");
            println!("data_dir={}", app.store().data_dir().display());
            println!("database_path={}", app.store().database_path().display());
            println!("schema_version={}", app.store().schema_version()?);
            println!(
                "supported_schema_version={}",
                hub_store::Store::supported_schema_version()
            );
        }
        Command::DirectSpike { data_root } => direct_spike::run(&data_root).await?,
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
}
