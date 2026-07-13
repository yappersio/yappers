use clap::Subcommand;
use hub_app::HubApp;

use super::{OutputMode, write_json};

#[derive(Debug, Subcommand)]
pub enum StoreCommand {
    /// Open, audit, and report the effective durable store.
    Status,
}

pub fn run(
    command: StoreCommand,
    output: OutputMode,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    match command {
        StoreCommand::Status => status(output),
    }
}

fn status(output: OutputMode) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let app = HubApp::open(None)?;
    let schema_version = app.store().schema_version()?;
    let supported_schema_version = hub_store::Store::supported_schema_version();
    if output.is_json() {
        write_json(&serde_json::json!({
            "store_open": true,
            "data_dir": app.store().data_dir().to_string_lossy(),
            "database_path": app.store().database_path().to_string_lossy(),
            "schema_version": schema_version,
            "supported_schema_version": supported_schema_version,
        }))?;
    } else {
        println!("store_open=true");
        println!("data_dir={}", app.store().data_dir().display());
        println!("database_path={}", app.store().database_path().display());
        println!("schema_version={schema_version}");
        println!("supported_schema_version={supported_schema_version}");
    }
    Ok(())
}
