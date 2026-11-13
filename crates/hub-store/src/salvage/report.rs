//! What a salvage scan found, per category and per seed table. Counts only: a damaged row is
//! never named, and the report is safe to show or log.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// One seed category the recovery screen offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SalvageCategory {
    Keys,
    Identity,
    Profile,
    Friends,
    Blocks,
    Spaces,
    DmHistory,
    Mailbox,
    BackupBuddies,
    HeldCopies,
    Settings,
    SentFiles,
}

impl SalvageCategory {
    /// Every category, in the order the recovery table shows them.
    pub const ALL: [Self; 12] = [
        Self::Keys,
        Self::Identity,
        Self::Profile,
        Self::Friends,
        Self::Blocks,
        Self::Spaces,
        Self::DmHistory,
        Self::Mailbox,
        Self::BackupBuddies,
        Self::HeldCopies,
        Self::Settings,
        Self::SentFiles,
    ];

    /// The stable name the host and the journal use.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Keys => "keys",
            Self::Identity => "identity",
            Self::Profile => "profile",
            Self::Friends => "friends",
            Self::Blocks => "blocks",
            Self::Spaces => "spaces",
            Self::DmHistory => "dm_history",
            Self::Mailbox => "mailbox",
            Self::BackupBuddies => "backup_buddies",
            Self::HeldCopies => "held_copies",
            Self::Settings => "settings",
            Self::SentFiles => "sent_files",
        }
    }

    /// Parses a journal or command name.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|category| category.as_str() == value)
    }
}

/// One category's result.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CategoryReport {
    /// Rows that decoded and verified.
    pub read: u64,
    /// Rows that did not decode, or failed their signature check, and were dropped.
    pub damaged: u64,
    /// The scan stopped at a broken page; rows after it were not counted, so `damaged` is at
    /// least one but the number behind the break is unknown.
    pub truncated: bool,
    /// The table is not in the old store, or opened under another key/value type.
    pub not_found: bool,
    /// The database was written by another schema; nothing in it was read.
    pub another_version: bool,
    /// The database file could not be opened at all.
    pub unreadable: bool,
    /// The table scan hit its row or byte budget.
    pub capped: bool,
}

impl CategoryReport {
    /// Whether the category has anything the user could import.
    #[must_use]
    pub const fn offered(&self) -> bool {
        self.read > 0 && !self.another_version && !self.unreadable
    }

    fn merge(&mut self, table: &TableReport) {
        self.read = self.read.saturating_add(table.read);
        self.damaged = self.damaged.saturating_add(table.damaged);
        self.truncated |= table.truncated;
        self.not_found |= table.not_found;
        self.capped |= table.capped;
    }
}

/// One seed table's result.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableReport {
    pub name: String,
    pub read: u64,
    pub damaged: u64,
    pub bytes: u64,
    pub truncated: bool,
    pub not_found: bool,
    pub capped: bool,
}

/// Whether the database body was read, repaired on a copy, or refused.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatabaseReport {
    /// The schema stamp read from the old store, when its meta table decoded.
    pub schema_version: Option<u64>,
    /// The old store opened read-only and unbmodified.
    pub read_only: bool,
    /// redb refused the old file unmodified, so a working copy was repaired instead.
    pub repaired_copy: bool,
    /// The file could not be opened at all.
    pub unreadable: bool,
    /// The stamp is another schema; no seed table was opened.
    pub another_version: bool,
    /// A reason for a support detail line. Never contains a path.
    pub detail: Option<String>,
}

/// The whole scan.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SalvageReport {
    pub database: DatabaseReport,
    pub categories: BTreeMap<SalvageCategory, CategoryReport>,
    pub tables: BTreeMap<String, TableReport>,
}

impl SalvageReport {
    /// Turns per-table counts into per-category counts.
    pub(crate) fn finish_categories(
        &mut self,
        seeds: &[super::seeds::SeedTable],
        categories: &[SalvageCategory],
    ) {
        for category in categories {
            // The vault and the settings files have their own formats and are read even when the
            // database is another version or does not open.
            let independent = matches!(
                category,
                SalvageCategory::Keys | SalvageCategory::Identity | SalvageCategory::Settings
            );
            let mut report = CategoryReport {
                another_version: !independent && self.database.another_version,
                unreadable: !independent && self.database.unreadable,
                ..Default::default()
            };
            if independent || (!self.database.another_version && !self.database.unreadable) {
                for seed in seeds
                    .iter()
                    .filter(|seed| seed.categories.contains(category))
                {
                    if let Some(table) = self.tables.get(seed.name) {
                        report.merge(table);
                    }
                }
            }
            self.categories.insert(*category, report);
        }
    }
}
