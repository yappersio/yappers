//! Settings > Storage's compaction controls (P-7): what the last startup
//! compaction did, and a request that the next start runs one. Neither takes a
//! host lock: the store answers both without the account being ready.

use hub_store::{CompactionOutcome, CompactionStatus};
use serde::Serialize;

use super::{DesktopState, DesktopStateError};

/// What `storage_compaction_status` answers.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageCompactionResponse {
    pub file_bytes: u64,
    pub requested: bool,
    /// `started`, `compacted`, `too_large`, `not_worth`, or null.
    pub last_outcome: Option<&'static str>,
    pub last_compacted_at_ms: Option<u64>,
}

impl DesktopState {
    /// The database file's size and what the last startup compaction did.
    pub async fn storage_compaction_status(
        &self,
    ) -> Result<StorageCompactionResponse, DesktopStateError> {
        let status = hub_app::run_store_work(|| self.app.store().compaction_status())
            .map_err(|_| DesktopStateError::StateUnavailable)?;
        Ok(StorageCompactionResponse::from(status))
    }

    /// Asks for a compaction at the next start; this only sets the flag.
    pub async fn request_storage_compaction(&self) -> Result<(), DesktopStateError> {
        hub_app::run_store_work(|| self.app.store().request_compaction())
            .map_err(|_| DesktopStateError::StateUnavailable)
    }
}

impl From<CompactionStatus> for StorageCompactionResponse {
    fn from(status: CompactionStatus) -> Self {
        Self {
            file_bytes: status.file_bytes,
            requested: status.requested,
            last_outcome: status.last_outcome.map(outcome_name),
            last_compacted_at_ms: status
                .last_success_s
                .map(|seconds| seconds.saturating_mul(1_000)),
        }
    }
}

/// The wire name of a compaction outcome.
fn outcome_name(outcome: CompactionOutcome) -> &'static str {
    match outcome {
        CompactionOutcome::Started => "started",
        CompactionOutcome::Compacted => "compacted",
        CompactionOutcome::TooLarge => "too_large",
        CompactionOutcome::NotWorth => "not_worth",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_outcome_names_are_the_ones_the_settings_page_reads() {
        assert_eq!(outcome_name(CompactionOutcome::Started), "started");
        assert_eq!(outcome_name(CompactionOutcome::Compacted), "compacted");
        assert_eq!(outcome_name(CompactionOutcome::TooLarge), "too_large");
        assert_eq!(outcome_name(CompactionOutcome::NotWorth), "not_worth");
    }
}
