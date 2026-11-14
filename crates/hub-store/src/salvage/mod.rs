//! Read-only salvage of an old Hub data folder (the "Recover data" feature).
//!
//! [`reader::SalvageReader`] opens the old database read-only, or repairs a copy when redb
//! refuses it, and counts every seed table row by row. [`seeds`] is the frozen seed list;
//! [`report`] is what the recovery screen shows. Nothing in the old folder is written.

pub mod account;
pub mod decoder;
pub mod dm;
pub mod keys;
pub mod reader;
pub mod report;
pub mod seeds;

pub use keys::{SalvageKeyError, SalvageKeys};
pub use reader::{SALVAGE_WORK_DIR, SalvageReader, SalvageScan, free_space};
pub use report::{CategoryReport, DatabaseReport, SalvageCategory, SalvageReport, TableReport};
pub use seeds::{SEED_SCHEMA_VERSIONS, SEED_TABLES, SeedDecoder, SeedTable, SeedTableKind};

#[cfg(test)]
mod tests;
