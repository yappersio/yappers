//! Rank 74: approval and open Space joins with rules acceptance. The
//! `feat/space-onboarding` branch is not on master, so this build has no
//! rules-acceptance surface to drive; the rank reports a clean skip and runs
//! no join. A build that carries the branch can replace this body without
//! changing the registration, ledger or report category.
use crate::orch::exec::Exec;
use serde_json::json;
use std::time::Duration;

pub(super) const TIMEOUT: Duration = Duration::from_secs(5 * 60);

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    exec.log.write(&json!({
        "event":"coverage_skipped",
        "rank":74,
        "reason":"feat/space-onboarding is not on master",
    }));
    Ok(())
}
