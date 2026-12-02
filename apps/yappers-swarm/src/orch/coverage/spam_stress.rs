//! Rank 73: delivery latency under a signup and friend-request storm. Fresh
//! accounts sign up and ask to be A's friend while B keeps sending DMs to A.
//! The probe logs send-to-seen p50/p95/max and fails when the bounded latency
//! or the final delivery after the storm is lost.
use super::{call, load, poll};
use crate::orch::{exec::Exec, plan::PlanAccount};
use serde_json::json;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub(super) const TIMEOUT: Duration = Duration::from_secs(2 * 60 * 60);
const ACCOUNTS: usize = 512;
const PROBE_P95_MS: u64 = 10_000;
const PROBE_MAX_MS: u64 = 30_000;
const PROBE_INTERVAL: Duration = Duration::from_secs(1);

fn percentile(values: &mut [u64], percent: usize) -> u64 {
    if values.is_empty() {
        return 0;
    }
    values.sort_unstable();
    let index = (values.len().saturating_sub(1) * percent) / 100;
    values[index]
}

fn spawn_probe(
    exec: &Arc<Exec>,
    sender: &PlanAccount,
    target: &PlanAccount,
    sender_id: String,
    target_id: String,
    stop: Arc<AtomicBool>,
) -> tokio::task::JoinHandle<Result<Vec<u64>, String>> {
    let exec = Arc::clone(exec);
    let sender_device = sender.devices[0].clone();
    let target_device = target.devices[0].clone();
    tokio::spawn(async move {
        let mut seen = Vec::new();
        let mut index = 0_u64;
        while !stop.load(Ordering::Acquire) {
            let nonce =
                crate::nonce::item_nonce(exec.config.seed, &format!("coverage-spam-probe-{index}"));
            let started = Instant::now();
            call(
                &exec,
                &sender_device,
                "send_dm",
                json!({"peer":target_id.as_str(),"text":crate::nonce::item_marker(&nonce)}),
            )
            .await
            .map_err(|error| format!("probe send {index}: {error}"))?;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
            loop {
                if call(
                    &exec,
                    &target_device,
                    "dm_find",
                    json!({"peer":sender_id.as_str(),"nonce":nonce.as_str()}),
                )
                .await
                .is_ok()
                {
                    seen.push(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
                    break;
                }
                if tokio::time::Instant::now() >= deadline {
                    return Err(format!("probe DM {index} was not delivered"));
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            let wait = PROBE_INTERVAL.saturating_sub(started.elapsed());
            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
            index += 1;
        }
        Ok(seen)
    })
}

pub(super) async fn run(exec: &Arc<Exec>) -> Result<(), String> {
    let a = &exec.plan.accounts[0];
    let b = &exec.plan.accounts[1];
    let aid = exec.real_account(&a.id).ok_or("A missing")?;
    let bid = exec.real_account(&b.id).ok_or("B missing")?;
    let slots = exec
        .plan
        .accounts
        .iter()
        .skip(2)
        .take(load::SLOTS)
        .map(|account| {
            account
                .devices
                .first()
                .cloned()
                .ok_or("spam slot has no device")
        })
        .collect::<Result<Vec<_>, _>>()?;
    if slots.len() != load::SLOTS {
        return Err(format!("the fixture has {} spam slots", slots.len()));
    }
    let stop = Arc::new(AtomicBool::new(false));
    let probe = spawn_probe(exec, b, a, bid.clone(), aid.clone(), Arc::clone(&stop));
    let accounts = load::count("HUB_SWARM_SPAM_ACCOUNTS", ACCOUNTS);
    let burst = load::burst(exec, &slots, &a.devices[0], &aid, accounts, "spam-stress").await;
    stop.store(true, Ordering::Release);
    let mut seen = probe.await.map_err(|error| error.to_string())??;

    // The account still takes a real delivery after the storm.
    let final_nonce = crate::nonce::item_nonce(exec.config.seed, "coverage-spam-final");
    call(
        exec,
        &b.devices[0],
        "send_dm",
        json!({"peer":aid,"text":crate::nonce::item_marker(&final_nonce)}),
    )
    .await?;
    poll(
        exec,
        &a.devices[0],
        "dm_find",
        json!({"peer":bid,"nonce":final_nonce}),
        |_| true,
    )
    .await?;

    let p50 = percentile(&mut seen, 50);
    let p95 = percentile(&mut seen, 95);
    let max = seen.last().copied().unwrap_or(0);
    let p95_limit = load::millis("HUB_SWARM_SPAM_P95_MS", PROBE_P95_MS);
    let max_limit = load::millis("HUB_SWARM_SPAM_MAX_MS", PROBE_MAX_MS);
    exec.log.write(&json!({
        "event":"coverage_73_spam_stress",
        "accounts":burst.attempted,
        "sent":burst.sent,
        "failed":burst.failed,
        "errors":burst.errors,
        "elapsedMs":burst.elapsed_ms,
        "probes":seen.len(),
        "p50Ms":p50,
        "p95Ms":p95,
        "maxMs":max,
        "p95LimitMs":p95_limit,
        "maxLimitMs":max_limit,
    }));
    if burst.sent * 10 < burst.attempted * 9 {
        return Err(format!(
            "only {} of {} stranger requests were sent",
            burst.sent, burst.attempted
        ));
    }
    if seen.len() < 2 {
        return Err("the delivery probe saw fewer than two DMs".into());
    }
    if p95 > p95_limit || max > max_limit {
        return Err(format!(
            "delivery latency p95 {p95} ms / max {max} ms passed {p95_limit}/{max_limit} ms"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::percentile;

    #[test]
    fn percentiles_cover_the_sorted_range() {
        let mut values = vec![90_u64, 10, 50, 20, 80];
        assert_eq!(percentile(&mut values, 0), 10);
        assert_eq!(percentile(&mut values, 50), 50);
        assert_eq!(percentile(&mut values, 100), 90);
        assert_eq!(percentile(&mut [], 95), 0);
    }
}
