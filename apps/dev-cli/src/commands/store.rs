use std::path::PathBuf;

use clap::Subcommand;
use hub_app::HubApp;

use super::{OutputMode, write_json};

#[derive(Debug, Subcommand)]
pub enum StoreCommand {
    /// Open, audit, and report the effective durable store.
    Status,
    /// Print the persisted-row fingerprint of a data directory without starting the app.
    Fingerprint {
        /// The account data directory that holds `hub.redb`.
        #[arg(long)]
        data_dir: PathBuf,
        /// Read a closed store with a read-only handle; never migrate or create a table.
        #[arg(long)]
        read_only: bool,
    },
}

pub fn run(
    command: StoreCommand,
    output: OutputMode,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    match command {
        StoreCommand::Status => status(output),
        StoreCommand::Fingerprint {
            data_dir,
            read_only,
        } => fingerprint(&data_dir, read_only, output),
    }
}

fn fingerprint(
    data_dir: &std::path::Path,
    read_only: bool,
    output: OutputMode,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let (schema_version, full, data, data_table_names, table_digests) = if read_only {
        let views = hub_store::read_only_fingerprints(data_dir)?;
        (
            None,
            views.full,
            views.data,
            views.data_table_names,
            views.table_digests,
        )
    } else {
        let app = HubApp::open(Some(data_dir))?;
        let store = app.store();
        (
            Some(store.schema_version()?),
            store.persisted_rows_fingerprint()?,
            store.persisted_data_fingerprint()?,
            store.persisted_data_table_names()?,
            store.persisted_table_digests()?,
        )
    };
    let value = serde_json::json!({
        "schema_version": schema_version,
        "table_count": full.table_count,
        "row_count": full.row_count,
        "digest": data_encoding::HEXLOWER.encode(&full.digest),
        "data_table_count": data.table_count,
        "data_row_count": data.row_count,
        "data_digest": data_encoding::HEXLOWER.encode(&data.digest),
        "data_table_names": data_table_names,
        "table_digests": table_digests,
    });
    if output.is_json() {
        write_json(&value)?;
    } else {
        println!("schema_version={}", value["schema_version"]);
        println!("table_count={}", full.table_count);
        println!("row_count={}", full.row_count);
        println!("digest={}", value["digest"].as_str().unwrap_or_default());
        println!("data_table_count={}", data.table_count);
        println!("data_row_count={}", data.row_count);
        println!(
            "data_digest={}",
            value["data_digest"].as_str().unwrap_or_default()
        );
    }
    Ok(())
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
