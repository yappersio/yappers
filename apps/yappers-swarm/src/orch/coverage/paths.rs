//! The path proof of a cross-machine run: every bot's path ledger
//! (`hub_net::swarm_hooks::path_ledger`, the bot's `path_ledger` command) says which way each
//! of its connections went and how many bytes each path carried. In the `relay` path mode no
//! byte may go direct; in `direct` no byte may go through a relay. `default` only records.

use super::call;
use crate::orch::{exec::Exec, verify::Finding};
use serde_json::{Map, Value, json};

/// What the devices' ledgers said, and the paths the mode forbids that they took.
pub struct Paths {
    pub evidence: Value,
    pub violations: Vec<(String, String)>,
}

impl Paths {
    /// One hard finding per violation, under `coverage_rank_<rank>_paths` or `paths`.
    pub fn findings(&self, rank: Option<u8>) -> Vec<Finding> {
        self.violations
            .iter()
            .map(|(device, detail)| Finding {
                category: rank.map_or_else(
                    || "paths".to_owned(),
                    |rank| format!("coverage_rank_{rank}_paths"),
                ),
                hard: true,
                device: Some(device.clone()),
                account: None,
                item: None,
                detail: detail.clone(),
            })
            .collect()
    }
}

/// The violations `ledger` holds for `mode`: a direct path that carried bytes (or that a
/// handshake selected) in `relay`, a relay path in `direct`.
#[must_use]
pub fn violations(mode: &str, ledger: &Value) -> Vec<String> {
    let forbidden = |class: &str| match mode {
        "relay" => class.starts_with("direct"),
        "direct" => class.starts_with("relay"),
        _ => false,
    };
    let mut found = Vec::new();
    for connection in ledger["connections"].as_array().into_iter().flatten() {
        let remote = connection["remote"].as_str().unwrap_or("?");
        let remote = &remote[..remote.len().min(12)];
        if let Some(handshake) = connection["handshake"].as_str()
            && forbidden(handshake)
        {
            found.push(format!(
                "path mode {mode}: the connection to {remote} was selected {handshake} at its handshake"
            ));
        }
        for path in connection["paths"].as_array().into_iter().flatten() {
            let class = path["class"].as_str().unwrap_or("");
            let bytes = path["bytes"].as_u64().unwrap_or(0);
            if forbidden(class) && bytes > 0 {
                found.push(format!(
                    "path mode {mode}: {bytes} bytes to {remote} went {class}"
                ));
            }
        }
    }
    found
}

/// Reads every device's ledger, keeps it as evidence, and judges it by `mode`. A device that
/// does not answer (offline, or a removed one) is recorded as such and judged on nothing.
pub async fn collect(exec: &Exec, devices: &[String], mode: &str) -> Paths {
    let mut evidence = Map::new();
    let mut violations_found = Vec::new();
    for device in devices {
        // A device the probe already stopped has no ledger to read: asking it would wait out
        // the whole answer bound per device.
        if !exec.fleet.slot(device).is_some_and(|slot| slot.is_online()) {
            evidence.insert(device.clone(), json!({"unavailable": "offline"}));
            continue;
        }
        match call(exec, device, "path_ledger", json!({})).await {
            Ok(ledger) => {
                for violation in violations(mode, &ledger) {
                    violations_found.push((device.clone(), violation));
                }
                evidence.insert(
                    device.clone(),
                    json!({"mode": ledger["mode"], "classes": ledger["classes"],
                        "connections": ledger["connections"]}),
                );
            }
            Err(error) => {
                evidence.insert(device.clone(), json!({"unavailable": error}));
            }
        }
    }
    exec.log.write(&json!({
        "event": "paths",
        "mode": mode,
        "devices": evidence.len(),
        "violations": violations_found.len(),
    }));
    Paths {
        evidence: json!({"mode": mode, "devices": evidence}),
        violations: violations_found,
    }
}

#[cfg(test)]
mod tests {
    use super::violations;
    use serde_json::json;

    fn ledger(class: &str, bytes: u64, handshake: &str) -> serde_json::Value {
        json!({"connections": [{"remote": "ab".repeat(32), "handshake": handshake,
            "paths": [{"class": class, "bytes": bytes, "selected": true}]}]})
    }

    #[test]
    fn each_mode_forbids_the_other_path() {
        let direct = ledger("direct-lan", 10, "direct-lan");
        let relayed = ledger("relay:eu1.example", 10, "relay:eu1.example");
        assert_eq!(violations("relay", &direct).len(), 2);
        assert!(violations("relay", &relayed).is_empty());
        assert_eq!(violations("direct", &relayed).len(), 2);
        assert!(violations("direct", &direct).is_empty());
        assert!(violations("default", &direct).is_empty());
        assert!(violations("default", &relayed).is_empty());
    }

    #[test]
    fn an_idle_candidate_path_is_no_violation() {
        let idle = ledger("direct-lan", 0, "relay:eu1.example");
        assert!(violations("relay", &idle).is_empty());
    }
}
