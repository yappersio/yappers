//! The app's own health (R-STORE-8): what the store's checks found
//! (`hub_store`'s `store_health`), how full the content storage is, and the
//! optional network subsystems the running network runs without
//! (`hub_app`'s R-NET-4 degradations). Since R-STORE-3 the store opens with a
//! damaged table and the feature it backs fails closed on the bad rows, so
//! this is how the person learns of it: `get_app_health` feeds the shell's
//! health notice and the diagnostics report "Save logs" writes.
//!
//! `attention` names what the notice shows, in the order it is said:
//!
//! - `store_degraded`: a table of the user's own or a peer's authoritative
//!   data failed its check (a repaired cache does not count: it works);
//! - `storage_full`: the user's own content alone exceeds the budget;
//! - `subsystem_stopped`: a network subsystem stopped and is no longer
//!   retried, inbox processing in its fatal state among them.

use hub_app::AccountNetworkDegradation;
use hub_store::{StoreHealthReport, StoreTableState};
use serde::Serialize;

use super::DesktopState;

/// The app's health, as `get_app_health` answers it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppHealthResponse {
    /// `null` when the store could not be read for it.
    store: Option<StoreHealthDto>,
    subsystems: Vec<SubsystemHealthDto>,
    attention: Vec<&'static str>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct StoreHealthDto {
    tables: Vec<TableHealthDto>,
    deferred_audits_done: bool,
    storage: StorageHealthDto,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TableHealthDto {
    table: &'static str,
    /// `repaired` or `degraded`.
    state: &'static str,
    reason: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct StorageHealthDto {
    budget_bytes: u64,
    own_bytes: u64,
    cache_bytes: u64,
    pending_bytes: u64,
    full: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SubsystemHealthDto {
    subsystem: &'static str,
    error: String,
    retrying: bool,
}

impl DesktopState {
    /// The app's health now (see the module doc). The `network` lock is held
    /// only to read the subsystems; the store is read off the runtime worker.
    pub async fn app_health(&self) -> AppHealthResponse {
        let subsystems = self.network.lock().await.degraded_subsystems();
        let store = hub_app::run_store_work(|| self.app.store().health())
            .inspect_err(|error| tracing::warn!(?error, "store health could not be read"))
            .ok();
        app_health_response(store, &subsystems)
    }
}

fn app_health_response(
    store: Option<StoreHealthReport>,
    subsystems: &[AccountNetworkDegradation],
) -> AppHealthResponse {
    let attention = attention(store.as_ref(), subsystems);
    AppHealthResponse {
        store: store.map(|report| StoreHealthDto {
            tables: report
                .tables
                .into_iter()
                .map(|table| TableHealthDto {
                    table: table.table,
                    state: match table.state {
                        StoreTableState::Repaired => "repaired",
                        StoreTableState::Degraded => "degraded",
                    },
                    reason: table.reason,
                })
                .collect(),
            deferred_audits_done: report.deferred_audits_done,
            storage: StorageHealthDto {
                budget_bytes: report.storage.budget_bytes,
                own_bytes: report.storage.own_bytes,
                cache_bytes: report.storage.cache_bytes,
                pending_bytes: report.storage.pending_bytes,
                full: report.storage.full,
            },
        }),
        subsystems: subsystems
            .iter()
            .map(|degradation| SubsystemHealthDto {
                subsystem: degradation.child.as_code(),
                error: degradation.error.clone(),
                retrying: degradation.retrying,
            })
            .collect(),
        attention,
    }
}

/// What the shell's notice shows (see the module doc).
fn attention(
    store: Option<&StoreHealthReport>,
    subsystems: &[AccountNetworkDegradation],
) -> Vec<&'static str> {
    let mut attention = Vec::new();
    if store.is_some_and(|report| {
        report
            .tables
            .iter()
            .any(|table| table.state == StoreTableState::Degraded)
    }) {
        attention.push("store_degraded");
    }
    if store.is_some_and(|report| report.storage.full) {
        attention.push("storage_full");
    }
    if subsystems.iter().any(|degradation| !degradation.retrying) {
        attention.push("subsystem_stopped");
    }
    attention
}

#[cfg(test)]
mod tests {
    use hub_app::AccountNetworkChildRuntime as Child;
    use hub_store::{StorageBudgetStatus, StoreTableHealth};

    use super::*;

    fn report(tables: Vec<StoreTableHealth>, full: bool) -> StoreHealthReport {
        StoreHealthReport {
            tables,
            deferred_audits_done: true,
            storage: StorageBudgetStatus {
                budget_bytes: 100,
                own_bytes: if full { 120 } else { 10 },
                cache_bytes: 0,
                pending_bytes: 0,
                full,
            },
        }
    }

    fn table(name: &'static str, state: StoreTableState) -> StoreTableHealth {
        StoreTableHealth {
            table: name,
            state,
            reason: "fixture".to_owned(),
        }
    }

    fn subsystem(child: Child, retrying: bool) -> AccountNetworkDegradation {
        AccountNetworkDegradation {
            child,
            error: "fixture".to_owned(),
            retrying,
        }
    }

    #[test]
    fn a_healthy_or_repaired_app_needs_no_attention() {
        let repaired = report(
            vec![table("profile_cache", StoreTableState::Repaired)],
            false,
        );
        let retrying = [subsystem(Child::MailboxPoll, true)];
        assert!(attention(Some(&repaired), &retrying).is_empty());
        assert!(attention(None, &[]).is_empty());
    }

    #[test]
    fn a_degraded_table_full_storage_and_a_stopped_subsystem_each_need_attention() {
        let damaged = report(
            vec![
                table("profile_cache", StoreTableState::Repaired),
                table("peer_governance", StoreTableState::Degraded),
            ],
            true,
        );
        let stopped = [
            subsystem(Child::MailboxPoll, true),
            subsystem(Child::RoutePublication, false),
        ];
        assert_eq!(
            attention(Some(&damaged), &stopped),
            ["store_degraded", "storage_full", "subsystem_stopped"]
        );
    }

    #[test]
    fn the_response_names_tables_storage_and_subsystems_by_their_codes() {
        let damaged = report(
            vec![table("peer_governance", StoreTableState::Degraded)],
            false,
        );
        let stopped = [subsystem(Child::RoutePublication, false)];
        let json = serde_json::to_value(app_health_response(Some(damaged), &stopped)).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "store": {
                    "tables": [{
                        "table": "peer_governance",
                        "state": "degraded",
                        "reason": "fixture",
                    }],
                    "deferredAuditsDone": true,
                    "storage": {
                        "budgetBytes": 100,
                        "ownBytes": 10,
                        "cacheBytes": 0,
                        "pendingBytes": 0,
                        "full": false,
                    },
                },
                "subsystems": [{
                    "subsystem": "route_publication",
                    "error": "fixture",
                    "retrying": false,
                }],
                "attention": ["store_degraded", "subsystem_stopped"],
            })
        );
    }
}
