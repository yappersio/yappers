mod direct_spike;

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use hub_app::baseline_status;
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
    /// Print the current implementation checkpoint.
    Baseline,
    /// Print approved MVP Iroh ALPN labels.
    Alpns,
    /// Run the two-node direct and offline-mailbox delivery spike.
    DirectSpike {
        /// Fresh root under which node-a and node-b stores are created.
        #[arg(long)]
        data_root: PathBuf,
    },
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let cli = Cli::parse();

    match cli.command {
        Command::Baseline => {
            let status = baseline_status();
            println!("baseline_phase={}", status.baseline_phase);
            println!("planned_mvp_alpns={}", status.planned_mvp_alpns);
            println!("backend_implemented={}", status.backend_implemented);
        }
        Command::Alpns => {
            for alpn in hub_alpns() {
                let label = alpn_label(alpn).expect("MVP ALPN must have a label");
                println!("{label} {}", String::from_utf8_lossy(alpn));
            }
        }
        Command::DirectSpike { data_root } => direct_spike::run(&data_root).await?,
    }

    Ok(())
}
