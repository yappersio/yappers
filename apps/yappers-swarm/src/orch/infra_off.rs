//! The "infra-off" gate (Wave R4, a v1 release gate): Yappers keeps working with our
//! relays, our pkarr servers and our mailbox gone, for two devices that are both online.
//!
//! Everything is the run's own, on this machine:
//! - **our relay**: a plain-HTTP relay on loopback, the bots' default relays;
//! - **the last resort**: a second one in n0's place;
//! - **our pkarr server**: the run's local pkarr relay;
//! - **the DHT**: a local test network the bots bootstrap from;
//! - **our mailbox**: a current pinned service, stopped at the cut.
//!
//! The run:
//! 1. **Infra on:** alice and bob become friends, alice makes a Space that carol joins,
//!    and alice mints a join link (naming our relay) for erin.
//! 2. **Cut:** our relay and our pkarr server stop; the bots keep running. Their
//!    last-resort monitors bring the stand-in in (after its grace), and their address
//!    records reach the DHT naming it.
//! 3. **Checks**, each with a deadline:
//!    - a DM each way between the friends;
//!    - a Space message reaching the other member;
//!    - delivery to a friend established by short code before the cut;
//!    - erin joining by the link minted before the cut;
//!    - a new device of alice's (alice2) paired.
//!
//! Every device runs the relay-only transport (privacy mode): on one machine the bots
//! would otherwise reach each other directly and never need a relay.
//!
//! The report is `infra-off.json` in the run directory; any failed check fails the run.

use std::{
    net::Ipv4Addr,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::Arc,
    time::Duration,
};

use serde::Serialize;
use serde_json::{Value, json};
use tokio::time::Instant;

use super::procs::{Fleet, LaunchConfig};
use crate::{nonce, now_ms};

/// How long each command may take.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);
/// How long a check waits for its outcome.
const CHECK_DEADLINE: Duration = Duration::from_secs(120);
/// How long the cut is given before the checks: the last resort's grace and one probe,
/// then a republish to the DHT.
const AFTER_CUT: Duration = Duration::from_secs(75);

/// The run's local DHT: `count` nodes on loopback.
pub fn start_local_dht(count: usize) -> Result<mainline::Testnet, String> {
    mainline::Testnet::builder(count)
        .bind_address(Ipv4Addr::LOCALHOST)
        .build()
        .map_err(|error| format!("local DHT: {error}"))
}

/// A relay of the run's own: plain HTTP on loopback, and its URL.
pub(super) async fn start_relay() -> Result<(iroh_relay::server::Server, String), String> {
    let mut config = iroh_relay::server::ServerConfig::default();
    config.relay = Some(iroh_relay::server::RelayConfig::new((
        Ipv4Addr::LOCALHOST,
        0,
    )));
    let server = iroh_relay::server::Server::spawn(config)
        .await
        .map_err(|error| format!("relay: {error}"))?;
    let address = server.http_addr().ok_or("relay: no HTTP address")?;
    Ok((server, format!("http://{address}/")))
}

/// A TCP proxy on loopback in front of our relay, so the cut takes the relay away from
/// every bot at once, open connections included, as a VPS that goes down would.
pub(super) struct Cuttable {
    pub(super) address: std::net::SocketAddr,
    tasks: tokio::task::JoinSet<()>,
}

impl Cuttable {
    pub(super) async fn start(target: std::net::SocketAddr) -> Result<Self, String> {
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(|error| format!("proxy: {error}"))?;
        let address = listener
            .local_addr()
            .map_err(|error| format!("proxy: {error}"))?;
        let mut tasks = tokio::task::JoinSet::new();
        tasks.spawn(async move {
            let mut connections = tokio::task::JoinSet::new();
            while let Ok((mut inbound, _)) = listener.accept().await {
                connections.spawn(async move {
                    if let Ok(mut outbound) = tokio::net::TcpStream::connect(target).await {
                        let _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound).await;
                    }
                });
            }
        });
        Ok(Self { address, tasks })
    }

    /// Closes the listener and every connection through it.
    pub(super) fn cut(mut self) {
        self.tasks.abort_all();
    }
}

/// One check of the gate.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Check {
    name: &'static str,
    pass: bool,
    detail: String,
    took_ms: u64,
}

/// The fleet and the accounts the run made.
struct Gate {
    fleet: Arc<Fleet>,
    seed: u64,
}

impl Gate {
    async fn call(&self, device: &str, cmd: &str, args: Value) -> Result<Value, String> {
        self.call_within(device, cmd, args, COMMAND_TIMEOUT).await
    }

    async fn call_within(
        &self,
        device: &str,
        cmd: &str,
        args: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        let slot = self
            .fleet
            .slot(device)
            .ok_or_else(|| format!("no device {device}"))?;
        self.fleet
            .call(&slot, cmd, args, timeout)
            .await
            .map(|answer| answer.result)
            .map_err(|error| format!("{device} {cmd}: {}", error.code()))
    }

    async fn start(&self, device: &str) -> Result<(), String> {
        let slot = self
            .fleet
            .slot(device)
            .ok_or_else(|| format!("no device {device}"))?;
        self.fleet.start(&slot).await?;
        if self.fleet.wait_online(&slot, COMMAND_TIMEOUT).await {
            Ok(())
        } else {
            Err(format!("{device} did not come online"))
        }
    }

    /// Starts `device` with a new account; its account id.
    async fn account(&self, device: &str) -> Result<String, String> {
        self.start(device).await?;
        let created = self
            .call(device, "create_account", json!({ "displayName": device }))
            .await?;
        created["accountId"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| format!("{device}: no account id"))
    }

    /// Repeats `attempt` until it answers or `deadline` passes.
    async fn retry<T, F>(
        &self,
        deadline: Duration,
        mut attempt: impl FnMut() -> F,
    ) -> Result<T, String>
    where
        F: std::future::Future<Output = Result<T, String>>,
    {
        let until = Instant::now() + deadline;
        loop {
            match attempt().await {
                Ok(value) => return Ok(value),
                Err(error) if Instant::now() >= until => return Err(error),
                Err(_) => tokio::time::sleep(Duration::from_secs(2)).await,
            }
        }
    }

    /// Whether `device` read the item `nonce` within `deadline`.
    async fn wait_seen(&self, device: &str, nonce: &str, deadline: Duration) -> Result<(), String> {
        self.retry(deadline, || async {
            let seen = self.call(device, "seen", json!({})).await?;
            if seen["seen"].get(nonce).is_some() {
                Ok(())
            } else {
                Err(format!("{device} never read {nonce}"))
            }
        })
        .await
    }

    /// `requester` asks `target` for friendship by `target`'s short code, and `target`
    /// accepts once the request arrived.
    async fn befriend(
        &self,
        requester: &str,
        target: &str,
        target_id: &str,
        requester_id: &str,
    ) -> Result<(), String> {
        let code = self
            .retry(CHECK_DEADLINE, || {
                self.call(target, "friend_code", json!({ "kind": "short" }))
            })
            .await?;
        let code = code["code"].as_str().unwrap_or_default().to_owned();
        // Resolving the code may take the DHT's time; the request itself returns within its
        // submit wait and the delivery retry carries it on.
        self.retry(CHECK_DEADLINE, || {
            self.call_within(
                requester,
                "request_friend",
                json!({
                    "kind": "short",
                    "code": code,
                    "displayName": requester,
                    "expectedAccountId": target_id,
                }),
                CHECK_DEADLINE,
            )
        })
        .await?;
        self.retry(CHECK_DEADLINE, || async {
            self.call(target, "accept_friend", json!({ "peer": requester_id }))
                .await
        })
        .await?;
        Ok(())
    }

    /// One marked text and its nonce.
    fn text(&self, key: &str) -> (String, String) {
        let nonce = nonce::item_nonce(self.seed, key);
        (
            format!("{} infra-off {key}", nonce::item_marker(&nonce)),
            nonce,
        )
    }
}

/// Runs the gate in `run_dir` with `bot_exe`; see the module doc.
pub async fn run(run_dir: &Path, bot_exe: PathBuf, seed: u64) -> ExitCode {
    match run_inner(run_dir, bot_exe, seed).await {
        Ok(true) => {
            println!("infra-off: PASS");
            ExitCode::SUCCESS
        }
        Ok(false) => {
            println!("infra-off: FAIL (see infra-off.json)");
            ExitCode::from(1)
        }
        Err(error) => {
            eprintln!("yappers-swarm: infra-off: {error}");
            ExitCode::from(2)
        }
    }
}

async fn run_inner(run_dir: &Path, bot_exe: PathBuf, seed: u64) -> Result<bool, String> {
    let dht = start_local_dht(12)?;
    let (ours_server, ours_direct) = start_relay().await?;
    let ours_direct: std::net::SocketAddr = ours_direct
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .parse()
        .map_err(|error| format!("relay address: {error}"))?;
    let ours = Cuttable::start(ours_direct).await?;
    let ours_url = format!("http://{}/", ours.address);
    let (_last_resort, last_resort_url) = start_relay().await?;
    let pkarr = hub_net::local_pkarr::LocalPkarrRelay::start()
        .await
        .map_err(|error| format!("local pkarr: {error}"))?;
    hub_net::swarm_hooks::set_pkarr_relays(vec![pkarr.url().clone()]);
    hub_net::swarm_hooks::set_dht_bootstrap(dht.bootstrap.clone()).map_err(str::to_owned)?;
    let relays = hub_net::CustomRelays::parse(std::slice::from_ref(&ours_url))
        .map_err(|error| error.to_string())?;
    let (mailbox, catalog_file) = crate::mailbox::start(
        &run_dir.join("mailbox"),
        hub_net::EndpointMode::RelayOnly,
        hub_net::RelayChoice::Custom(relays),
    )
    .await?;
    println!(
        "infra-off: our relay {ours_url}, last resort {last_resort_url}, pkarr {}",
        pkarr.url()
    );

    let mut env = vec![
        (
            "HUB_MAILBOX_CATALOG".to_owned(),
            catalog_file.display().to_string(),
        ),
        ("RUST_BACKTRACE".to_owned(), "1".to_owned()),
        (
            hub_net::swarm_hooks::PKARR_RELAYS_ENV.to_owned(),
            pkarr.url().to_string(),
        ),
        (
            hub_net::swarm_hooks::DEFAULT_RELAYS_ENV.to_owned(),
            ours_url.clone(),
        ),
        (
            hub_net::swarm_hooks::LAST_RESORT_RELAYS_ENV.to_owned(),
            last_resort_url.clone(),
        ),
        (
            hub_net::swarm_hooks::DHT_BOOTSTRAP_ENV.to_owned(),
            dht.bootstrap.join(","),
        ),
    ];
    env.extend(super::profiled_bot_env());
    let devices = ["alice", "bob", "carol", "dave", "erin", "alice2"]
        .into_iter()
        .map(|device| (device.to_owned(), run_dir.join("bots").join(device)))
        .collect();
    let (events, mut drain) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move { while drain.recv().await.is_some() {} });
    let fleet = Fleet::new(
        LaunchConfig {
            bot_exe,
            bot_exes: std::collections::BTreeMap::new(),
            env,
            worker_threads: 2,
            log_filter: "info,hub_net::relays::last_resort=debug".to_owned(),
            poll_ms: 5_000,
            // Privacy mode for every device: no direct path between processes on one
            // machine, so everything goes through a relay, found by address lookup.
            relay_only: ["alice", "bob", "carol", "dave", "erin", "alice2"]
                .into_iter()
                .map(str::to_owned)
                .collect(),
            hosts: super::hosts::Hosts::local(),
        },
        devices,
        events,
    )?;
    let gate = Gate {
        fleet: Arc::clone(&fleet),
        seed,
    };
    let result = gate_run(&gate, ours, pkarr, mailbox).await;
    fleet.stop_all(true).await;
    drop(dht);
    let _ = ours_server.shutdown().await;
    let checks = result?;
    let pass = checks.iter().all(|check| check.pass);
    super::write_json(
        &run_dir.join("infra-off.json"),
        &json!({ "pass": pass, "at": now_ms(), "checks": checks }),
    );
    for check in &checks {
        println!(
            "infra-off: {} {} ({} ms) {}",
            if check.pass { "ok  " } else { "FAIL" },
            check.name,
            check.took_ms,
            check.detail
        );
    }
    Ok(pass)
}

/// Phase 1, the cut and the checks; the checks' outcomes.
async fn gate_run(
    gate: &Gate,
    ours: Cuttable,
    pkarr: hub_net::local_pkarr::LocalPkarrRelay,
    mailbox: hub_mailbox::hosting::HostedService,
) -> Result<Vec<Check>, String> {
    // -- Phase 1: infra on ------------------------------------------------------------
    println!("infra-off: phase 1, infra on");
    let alice = gate.account("alice").await?;
    let bob = gate.account("bob").await?;
    let carol = gate.account("carol").await?;
    gate.befriend("bob", "alice", &alice, &bob).await?;
    let space = gate
        .call(
            "alice",
            "create_space",
            json!({ "name": "Infra off", "joinPolicy": "open" }),
        )
        .await?;
    let space_id = space["spaceId"].as_str().unwrap_or_default().to_owned();
    let channel_id = space["channels"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|channel| channel["name"] == "general-chat")
        .and_then(|channel| channel["channelId"].as_str())
        .unwrap_or_default()
        .to_owned();
    let carols_link = gate
        .call("alice", "join_link", json!({ "spaceId": space_id }))
        .await?;
    gate.retry(CHECK_DEADLINE, || {
        gate.call(
            "carol",
            "redeem_join_link",
            json!({
                "linkText": carols_link["linkText"],
                "spaceId": space_id,
                "displayName": "carol",
            }),
        )
    })
    .await?;
    let erins_link = gate
        .call("alice", "join_link", json!({ "spaceId": space_id }))
        .await?;
    let erins_link = erins_link["linkText"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    gate.start("dave").await?;
    gate.start("erin").await?;
    let dave = gate
        .call("dave", "create_account", json!({ "displayName": "dave" }))
        .await?;
    let dave = dave["accountId"].as_str().unwrap_or_default().to_owned();
    gate.call("erin", "create_account", json!({ "displayName": "erin" }))
        .await?;

    // First contact needs current metadata; establish its consent before cutting the service.
    gate.befriend("dave", "alice", &alice, &dave).await?;

    // -- The cut ----------------------------------------------------------------------
    println!("infra-off: cutting the mailbox, our relay and our pkarr server");
    mailbox
        .shutdown()
        .await
        .map_err(|error| error.to_string())?;
    ours.cut();
    drop(pkarr);
    tokio::time::sleep(AFTER_CUT).await;

    // -- Checks -----------------------------------------------------------------------
    let mut checks = Vec::new();
    let started = Instant::now();
    let dm = async {
        let (to_bob, to_bob_nonce) = gate.text("dm alice to bob");
        gate.retry(CHECK_DEADLINE, || {
            gate.call("alice", "send_dm", json!({ "peer": bob, "text": to_bob }))
        })
        .await?;
        gate.wait_seen("bob", &to_bob_nonce, CHECK_DEADLINE).await?;
        let (to_alice, to_alice_nonce) = gate.text("dm bob to alice");
        gate.retry(CHECK_DEADLINE, || {
            gate.call("bob", "send_dm", json!({ "peer": alice, "text": to_alice }))
        })
        .await?;
        gate.wait_seen("alice", &to_alice_nonce, CHECK_DEADLINE)
            .await
    };
    checks.push(check("dm_existing_friend", started, dm.await));

    let started = Instant::now();
    let space_message = async {
        let (text, nonce) = gate.text("space carol");
        gate.retry(CHECK_DEADLINE, || {
            gate.call(
                "carol",
                "send_space",
                json!({ "spaceId": space_id, "channelId": channel_id, "text": text }),
            )
        })
        .await?;
        gate.wait_seen("alice", &nonce, CHECK_DEADLINE).await
    };
    checks.push(check("space_message", started, space_message.await));

    let started = Instant::now();
    let known_friend = async {
        let (text, nonce) = gate.text("pre-established code friend");
        gate.call("dave", "send_dm", json!({ "peer": alice, "text": text }))
            .await?;
        gate.wait_seen("alice", &nonce, CHECK_DEADLINE).await
    };
    checks.push(check(
        "friend_established_by_code_before_the_cut",
        started,
        known_friend.await,
    ));

    let started = Instant::now();
    let join = async {
        gate.retry(CHECK_DEADLINE, || {
            gate.call(
                "erin",
                "redeem_join_link",
                json!({ "linkText": erins_link, "spaceId": space_id, "displayName": "erin" }),
            )
        })
        .await?;
        gate.retry(CHECK_DEADLINE, || async {
            let spaces = gate.call("erin", "spaces", json!({})).await?;
            if spaces.to_string().contains(&space_id) {
                Ok(())
            } else {
                Err("erin does not list the Space".to_owned())
            }
        })
        .await
    };
    checks.push(check(
        "join_by_link_minted_before_the_cut",
        started,
        join.await,
    ));

    let started = Instant::now();
    let pairing = async {
        gate.start("alice2").await?;
        let code = gate.call("alice2", "start_pairing", json!({})).await?;
        let code = code["pairingCode"].as_str().unwrap_or_default().to_owned();
        gate.call_within(
            "alice",
            "approve_pairing",
            json!({ "code": code }),
            CHECK_DEADLINE,
        )
        .await?;
        let ready = gate
            .call_within(
                "alice2",
                "wait_ready",
                json!({ "timeoutMs": 110_000 }),
                CHECK_DEADLINE,
            )
            .await?;
        if ready["accountId"] == alice.as_str() {
            Ok(())
        } else {
            Err(format!("paired into {}", ready["accountId"]))
        }
    };
    checks.push(check("pair_new_device", started, pairing.await));
    let _ = carol;
    Ok(checks)
}

fn check(name: &'static str, started: Instant, outcome: Result<(), String>) -> Check {
    Check {
        name,
        pass: outcome.is_ok(),
        detail: outcome.err().unwrap_or_default(),
        took_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    }
}
