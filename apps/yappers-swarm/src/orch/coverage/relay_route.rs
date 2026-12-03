//! Rank 56, `relay_route`: prove a real connection goes through a Space's
//! pinned relay.
//!
//! Two fixture bots join one Space. The owner pins one real public n0 relay
//! (not one of this build's own), both members trust it, both switch to
//! Privacy mode and the default relay setting, so the derived relay choice is
//! the trusted Space tier. The probe waits for both endpoints to name that
//! relay as a connected home relay, checks the selected path to the peer is
//! relaying through it (no direct path), sends a message both ways and
//! downloads a small attachment, then un-trusts the Space on both sides and
//! checks neither homes on nor routes through it. It restores privacy and
//! relay settings at the end and writes one JSON evidence line per check plus
//! a short summary into the run directory.
//!
//! Privacy mode still connects directly on the local network (owner decision
//! 2026-11-13, `hub_net::endpoint::private_lan`), and every bot runs on one
//! machine, so before the switch both bots turn the swarm-only
//! `coverage_private_lan` switch on: their privacy endpoints bind no private
//! interface socket, as two devices on different networks, whose only path is
//! a relay. The LAN path itself is covered by `private_lan_tests`.
//!
//! Public network only: a loopback network has no relays. The coordinator
//! runs this probe; this file is compiled and unit-tested here.

use std::{
    path::{Path, PathBuf},
    time::Instant,
};

use hub_net::IrohRelayUrl;
use serde::Serialize;
use serde_json::{Value, json};

use super::spaces::space_pair;
use super::{call, pair, poll};
use crate::nonce;
use crate::orch::exec::Exec;

const SMALL_FILE_BYTES: u64 = 4_096;

/// One check's evidence, written as one JSON line.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Evidence {
    check: String,
    bot: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    account_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    home_relay: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    selected_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    relay_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    peer_account_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    elapsed_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bytes: Option<u64>,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
}

impl Evidence {
    fn new(check: &str, bot: &str) -> Self {
        Self {
            check: check.to_owned(),
            bot: bot.to_owned(),
            account_id: None,
            home_relay: None,
            selected_path: None,
            relay_url: None,
            peer_account_id: None,
            message: None,
            elapsed_ms: None,
            bytes: None,
            ok: true,
            detail: None,
        }
    }

    fn failed(check: &str, bot: &str, detail: impl Into<String>) -> Self {
        Self {
            detail: Some(detail.into()),
            ok: false,
            ..Self::new(check, bot)
        }
    }
}

/// A short human line for the same evidence.
fn summary_line(evidence: &Evidence) -> String {
    let verdict = if evidence.ok { "PASS" } else { "FAIL" };
    let mut parts = vec![
        format!("{verdict} {}", evidence.check),
        evidence.bot.clone(),
    ];
    if let Some(home) = &evidence.home_relay {
        parts.push(format!("home={home}"));
    }
    if let Some(path) = &evidence.selected_path {
        parts.push(format!("path={path}"));
    }
    if let Some(relay) = &evidence.relay_url {
        parts.push(format!("relay={relay}"));
    }
    if let Some(peer) = &evidence.peer_account_id {
        parts.push(format!("peer={peer}"));
    }
    if let Some(message) = &evidence.message {
        parts.push(format!("message={message}"));
    }
    if let Some(ms) = evidence.elapsed_ms {
        parts.push(format!("{ms} ms"));
    }
    if let Some(bytes) = evidence.bytes {
        parts.push(format!("{bytes} bytes"));
    }
    if let Some(detail) = &evidence.detail {
        parts.push(format!("({detail})"));
    }
    parts.join(" ")
}

/// The connected home relay URL, the first one iroh names.
fn connected_home(value: &Value) -> Option<String> {
    value["homeRelays"]
        .as_array()?
        .iter()
        .find(|relay| relay["connected"].as_bool() == Some(true))
        .and_then(|relay| relay["url"].as_str())
        .map(str::to_owned)
}

/// `(path, relay urls)` from a `relay_route` answer.
fn route_of(value: &Value) -> (String, Vec<String>) {
    let route = &value["route"];
    if route.is_null() {
        return ("none".to_owned(), Vec::new());
    }
    let direct = route["direct"].as_bool() == Some(true);
    let relay = route["relay"].as_bool() == Some(true);
    let path = match (direct, relay) {
        (true, true) => "mixed",
        (true, false) => "direct",
        (false, true) => "relay",
        (false, false) => "unknown",
    };
    let relay_urls = route["relayUrls"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    (path.to_owned(), relay_urls)
}

fn any_direct_candidate(value: &Value) -> bool {
    value["route"]["directCandidate"].as_bool() == Some(true)
}

/// A positive route: the selected path is the pin, and no candidate IP path
/// exists at all (not only the selected one).
fn positive_route_ok(value: &Value, relay: &str) -> bool {
    let (path, urls) = route_of(value);
    path == "relay" && !any_direct_candidate(value) && relay_in(&urls, relay)
}

/// A negative route: a live non-`none` route is observed, and none of its
/// selected relay URLs is the pin.
fn negative_route_ok(value: &Value, relay: &str) -> bool {
    let (path, urls) = route_of(value);
    path != "none" && !relay_in(&urls, relay)
}

fn same_relay(left: &str, right: &str) -> bool {
    match (left.parse::<IrohRelayUrl>(), right.parse::<IrohRelayUrl>()) {
        (Ok(left), Ok(right)) => left == right,
        _ => left == right,
    }
}

fn relay_in(urls: &[String], relay: &str) -> bool {
    urls.iter().any(|url| same_relay(url, relay))
}

fn run_root(exec: &Exec) -> Option<PathBuf> {
    Some(
        exec.fleet
            .slots()
            .next()?
            .data_dir
            .parent()?
            .parent()?
            .parent()?
            .to_path_buf(),
    )
}

fn write_evidence(run_dir: &Path, evidence: &[Evidence], relay: &str) -> Result<(), String> {
    let jsonl: String = evidence
        .iter()
        .map(serde_json::to_string)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?
        .join("\n");
    std::fs::write(run_dir.join("coverage-56-relay-route.jsonl"), jsonl + "\n")
        .map_err(|error| error.to_string())?;
    let passed = evidence.iter().filter(|line| line.ok).count();
    let failed = evidence.len() - passed;
    let mut report = format!(
        "# Relay route probe (rank 56)\n\n- Space relay: `{relay}`\n- checks: {passed} passed, {failed} failed\n\n"
    );
    for line in evidence {
        report.push_str("- ");
        report.push_str(&summary_line(line));
        report.push('\n');
    }
    report.push_str(if failed == 0 {
        "\nResult: PASS\n"
    } else {
        "\nResult: FAIL\n"
    });
    std::fs::write(run_dir.join("coverage-56-relay-route.md"), report)
        .map_err(|error| error.to_string())
}

pub(super) async fn run(exec: &Exec) -> Result<(), String> {
    if exec.config.local_only() {
        return Err("relay route coverage requires --network public".into());
    }
    let relay_choice = hub_net::CustomRelays::parse(std::slice::from_ref(&exec.config.space_relay))
        .map_err(|error| format!("--space-relay: {error}"))?;
    let relay = relay_choice
        .urls()
        .first()
        .cloned()
        .ok_or("--space-relay is empty")?
        .to_string();
    println!("relay route: Space relay {relay}");

    let (a, b, aid, bid) = pair(exec)?;
    let device_a = a.devices[0].clone();
    let device_b = b.devices[0].clone();
    let mut evidence = vec![Evidence::new("relay", &device_a)];
    evidence[0].relay_url = Some(relay.clone());
    evidence[0].detail = Some("configured public Space relay".to_owned());

    let before_a = call(exec, &device_a, "privacy", json!({})).await?;
    let before_b = call(exec, &device_b, "privacy", json!({})).await?;
    let settings_a = call(exec, &device_a, "relay_settings", json!({})).await?;
    let settings_b = call(exec, &device_b, "relay_settings", json!({})).await?;

    let result: Result<(), String> = async {
        let (space, channel) = space_pair(exec, &a, &b, &bid).await?;
        let mut joined = Evidence::new("space", &device_a);
        joined.message = space.as_str().map(str::to_owned);
        evidence.push(joined);

        call(
            exec,
            &device_a,
            "space_relays_set",
            json!({"spaceId":space,"relays":[relay]}),
        )
        .await?;
        poll(
            exec,
            &device_b,
            "space_relays",
            json!({"spaceId":space}),
            |value| {
                value["relays"].as_array().is_some_and(|relays| {
                    relay_in(
                        &relays
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect::<Vec<_>>(),
                        &relay,
                    )
                })
            },
        )
        .await?;
        for device in [&device_a, &device_b] {
            let trusted = call(
                exec,
                device,
                "space_relay_trust",
                json!({"spaceId":space,"relays":[relay],"trusted":true}),
            )
            .await?;
            if trusted["trust"] != "trusted" {
                return Err(format!("{device} did not trust the Space relay: {trusted}"));
            }
            let mut line = Evidence::new("trust", device);
            line.relay_url = Some(relay.clone());
            evidence.push(line);
        }

        for device in [&device_a, &device_b] {
            // Peers on other networks (see the module doc): the privacy bind below
            // finds no LAN path to the other bot.
            call(exec, device, "coverage_private_lan", json!({"off":true})).await?;
            call(
                exec,
                device,
                "relay_settings",
                json!({"settings":{"choice":"default"}}),
            )
            .await?;
            let privacy = call(exec, device, "privacy", json!({"choice":"private"})).await?;
            if privacy["applies"] != true || privacy["connectionPrivacy"] != "private" {
                return Err(format!(
                    "{device} could not switch to Privacy mode: {privacy}"
                ));
            }
            let mut line = Evidence::new("privacy", device);
            line.detail = Some("relay-only".to_owned());
            evidence.push(line);
        }

        for device in [&device_a, &device_b] {
            let route = match poll(exec, device, "relay_route", json!({}), |value| {
                connected_home(value).is_some_and(|home| same_relay(&home, &relay))
            })
            .await
            {
                Ok(route) => route,
                Err(error) => {
                    let mut line = Evidence::new("home", device);
                    line.ok = false;
                    line.relay_url = Some(relay.clone());
                    line.detail = Some(error.clone());
                    evidence.push(line);
                    return Err(error);
                }
            };
            let mut line = Evidence::new("home", device);
            line.home_relay = connected_home(&route);
            line.relay_url = Some(relay.clone());
            if line
                .home_relay
                .as_deref()
                .is_none_or(|home| !same_relay(home, &relay))
            {
                line.ok = false;
                line.detail = Some("did not home on the Space relay".to_owned());
                evidence.push(line);
                return Err(format!("{device} did not home on the Space relay: {route}"));
            }
            evidence.push(line);
        }

        for (device, peer) in [(&device_a, &bid), (&device_b, &aid)] {
            poll(
                exec,
                device,
                "space_session",
                json!({"spaceId":space,"peer":peer}),
                |value| value["connected"] == true,
            )
            .await?;
        }

        for (device, peer, peer_id) in [(&device_a, "B", &bid), (&device_b, "A", &aid)] {
            let route = match poll(
                exec,
                device,
                "relay_route",
                json!({"peer":peer_id}),
                |value| positive_route_ok(value, &relay),
            )
            .await
            {
                Ok(route) => route,
                Err(error) => {
                    let mut line = Evidence::new("route", device);
                    line.ok = false;
                    line.peer_account_id = Some((*peer_id).clone());
                    line.relay_url = Some(relay.clone());
                    line.detail = Some(format!("peer {peer}: {error}"));
                    evidence.push(line);
                    return Err(error);
                }
            };
            let (path, urls) = route_of(&route);
            let mut line = Evidence::new("route", device);
            line.peer_account_id = Some((*peer_id).clone());
            line.selected_path = Some(path.clone());
            line.relay_url = (!urls.is_empty()).then(|| urls.join(","));
            line.detail = Some(format!("peer {peer}"));
            if !positive_route_ok(&route, &relay) {
                line.ok = false;
                if any_direct_candidate(&route) {
                    line.detail = Some(format!("peer {peer}; a direct candidate path exists"));
                }
                evidence.push(line);
                return Err(format!(
                    "{device} to {peer} did not route through the Space relay cleanly: {route}"
                ));
            }
            evidence.push(line);
        }

        for (from, to, key) in [
            (&device_a, &device_b, "a-to-b"),
            (&device_b, &device_a, "b-to-a"),
        ] {
            let item = nonce::item_nonce(exec.config.seed, &format!("relay-route-{key}"));
            let started = Instant::now();
            call(
                exec,
                from,
                "send_space",
                json!({"spaceId":space,"channelId":channel,
                       "text":format!("relay route {key} {}", nonce::item_marker(&item))}),
            )
            .await?;
            poll(
                exec,
                to,
                "space_find",
                json!({"spaceId":space,"channelId":channel,"nonce":item}),
                |value| value["content"]["kind"] == "available",
            )
            .await?;
            let mut line = Evidence::new("message", to);
            line.message = Some(item);
            line.elapsed_ms =
                Some(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
            evidence.push(line);
        }

        let item = nonce::item_nonce(exec.config.seed, "relay-route-file");
        let file_name = format!("relay-route-{}.bin", &item[..8]);
        let started = Instant::now();
        let sent = call(
            exec,
            &device_a,
            "send_space_files",
            json!({"spaceId":space,"channelId":channel,
                   "text":format!("relay route file {}", nonce::item_marker(&item)),
                   "files":[{"name":file_name,"size":SMALL_FILE_BYTES,"seed":exec.config.seed}]}),
        )
        .await?;
        let sha256 = sent["files"][0]["sha256"]
            .as_str()
            .ok_or("send_space_files answered no sha256")?
            .to_owned();
        let found = call(
            exec,
            &device_b,
            "fetch_verify",
            json!({"items":[{
                "key":"relay-route-file",
                "kind":"space",
                "spaceId":space,
                "channelId":channel,
                "nonce":item,
                "fileName":file_name,
                "messageWaitMs":180_000,
                "timeoutMs":300_000
            }]}),
        )
        .await?;
        let result = &found["results"][0];
        let mut line = Evidence::new("attachment", &device_b);
        line.message = Some(item);
        line.bytes = Some(SMALL_FILE_BYTES);
        line.elapsed_ms = Some(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
        line.ok = result["ok"] == true && result["sha256"].as_str() == Some(sha256.as_str());
        if !line.ok {
            line.detail = Some(format!("fetch_verify: {result}"));
            evidence.push(line);
            return Err(format!("small attachment did not verify: {result}"));
        }
        evidence.push(line);

        for device in [&device_a, &device_b] {
            let untrusted = call(
                exec,
                device,
                "space_relay_trust",
                json!({"spaceId":space,"trusted":false}),
            )
            .await?;
            if untrusted["trust"] != "off" {
                return Err(format!(
                    "{device} did not un-trust the Space relay: {untrusted}"
                ));
            }
        }
        for device in [&device_a, &device_b] {
            let route = poll(exec, device, "relay_route", json!({}), |value| {
                connected_home(value).is_none_or(|home| !same_relay(&home, &relay))
            })
            .await?;
            let mut line = Evidence::new("negative-home", device);
            line.home_relay = connected_home(&route);
            line.relay_url = Some(relay.clone());
            line.ok = line
                .home_relay
                .as_deref()
                .is_none_or(|home| !same_relay(home, &relay));
            if !line.ok {
                evidence.push(line);
                return Err(format!("{device} still homes on the Space relay: {route}"));
            }
            evidence.push(line);
        }
        for (device, peer_id) in [(&device_a, &bid), (&device_b, &aid)] {
            let route = poll(
                exec,
                device,
                "relay_route",
                json!({"peer":peer_id}),
                |value| negative_route_ok(value, &relay),
            )
            .await?;
            let (path, urls) = route_of(&route);
            let mut line = Evidence::new("negative-route", device);
            line.peer_account_id = Some((*peer_id).clone());
            line.selected_path = Some(path.clone());
            line.relay_url = (!urls.is_empty()).then(|| urls.join(","));
            line.ok = negative_route_ok(&route, &relay);
            if !line.ok {
                line.detail = Some(if path == "none" {
                    "no live peer route was observed".to_owned()
                } else {
                    "still routes through the Space relay".to_owned()
                });
                evidence.push(line);
                return Err(format!(
                    "{device} did not show a live non-pinned route: {route}"
                ));
            }
            evidence.push(line);
        }
        Ok(())
    }
    .await;

    let restore_a = restore(exec, &device_a, &before_a, &settings_a, &mut evidence).await;
    let restore_b = restore(exec, &device_b, &before_b, &settings_b, &mut evidence).await;
    let result = match (result, restore_a, restore_b) {
        (Err(error), _, _) => Err(error),
        (_, Err(error), _) | (_, _, Err(error)) => Err(format!("restore: {error}")),
        _ => Ok(()),
    };
    if let Err(error) = &result {
        evidence.push(Evidence::failed("probe", &device_a, error.clone()));
    }
    let run_dir = run_root(exec).ok_or("relay route run directory missing")?;
    if let Err(error) = write_evidence(&run_dir, &evidence, &relay) {
        return Err(format!("{error}; {result:?}"));
    }
    result
}

async fn restore(
    exec: &Exec,
    device: &str,
    before_privacy: &Value,
    before_settings: &Value,
    evidence: &mut Vec<Evidence>,
) -> Result<(), String> {
    let mut line = Evidence::new("restore", device);
    let result: Result<(), String> = async {
        let setting = json!({
            "choice": before_settings["choice"],
            "urls": before_settings["urls"],
            "pkarr": before_settings["pkarr"],
        });
        call(exec, device, "relay_settings", json!({"settings":setting})).await?;
        call(exec, device, "coverage_private_lan", json!({"off":false})).await?;
        let privacy = before_privacy["connectionPrivacy"].clone();
        call(exec, device, "privacy", json!({"choice":privacy})).await?;
        Ok(())
    }
    .await;
    if let Err(error) = &result {
        line.ok = false;
        line.detail = Some(error.clone());
    }
    evidence.push(line);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Evidence {
        let mut line = Evidence::new("route", "cov56-a0-d1");
        line.account_id = Some("aa".repeat(32));
        line.home_relay = Some("https://euc1-1.relay.n0.iroh.link/".to_owned());
        line.selected_path = Some("relay".to_owned());
        line.relay_url = Some("https://euc1-1.relay.n0.iroh.link/".to_owned());
        line.peer_account_id = Some("bb".repeat(32));
        line.message = Some("0123456789ab".to_owned());
        line.elapsed_ms = Some(1234);
        line.bytes = Some(4096);
        line
    }

    #[test]
    fn evidence_is_one_json_line_with_the_route_fields() {
        let line = sample();
        let text = serde_json::to_string(&line).unwrap();
        assert!(!text.contains('\n'));
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["check"], "route");
        assert_eq!(value["bot"], "cov56-a0-d1");
        assert_eq!(value["homeRelay"], "https://euc1-1.relay.n0.iroh.link/");
        assert_eq!(value["selectedPath"], "relay");
        assert_eq!(value["relayUrl"], "https://euc1-1.relay.n0.iroh.link/");
        assert_eq!(value["message"], "0123456789ab");
        assert_eq!(value["elapsedMs"], 1234);
        assert_eq!(value["bytes"], 4096);
        assert_eq!(value["ok"], true);
        assert!(summary_line(&line).contains("PASS route"));
        assert!(summary_line(&line).contains("path=relay"));
    }

    #[test]
    fn a_failed_check_says_why() {
        let line = Evidence::failed("home", "cov56-b0-d1", "did not home");
        assert!(!line.ok);
        assert_eq!(line.detail.as_deref(), Some("did not home"));
        assert!(summary_line(&line).starts_with("FAIL home"));
    }

    #[test]
    fn relay_urls_compare_canonically_and_routes_summarize() {
        let relays = hub_net::CustomRelays::parse(&[crate::config::DEFAULT_SPACE_RELAY])
            .expect("the default n0 relay parses");
        let canonical = relays.urls()[0].to_string();
        assert!(same_relay(&canonical, &canonical));
        assert!(!same_relay(
            &canonical,
            "https://use1-1.relay.n0.iroh.link/"
        ));
        let value = json!({
            "route": {
                "direct": false,
                "relay": true,
                "relayUrls": ["https://euc1-1.relay.n0.iroh.link/"],
                "connectionCount": 2,
                "rttMs": 31
            }
        });
        assert_eq!(
            route_of(&value),
            (
                "relay".to_owned(),
                vec!["https://euc1-1.relay.n0.iroh.link/".to_owned()]
            )
        );
        assert_eq!(route_of(&json!({"route": null})).0, "none");
    }

    #[test]
    fn negative_and_positive_routes_are_judged_separately() {
        let pin = "https://euc1-1.relay.n0.iroh.link/";
        assert!(!negative_route_ok(&json!({"route": null}), pin));
        assert!(negative_route_ok(
            &json!({"route": {"direct": true, "relay": false, "relayUrls": []}}),
            pin
        ));
        assert!(!negative_route_ok(
            &json!({"route": {"direct": false, "relay": true,
                "relayUrls": [pin]}}),
            pin
        ));
        assert!(positive_route_ok(
            &json!({"route": {"direct": false, "relay": true,
                "directCandidate": false,
                "relayUrls": [pin]}}),
            pin
        ));
        assert!(!positive_route_ok(
            &json!({"route": {"direct": false, "relay": true,
                "directCandidate": true,
                "relayUrls": [pin]}}),
            pin
        ));
    }

    #[test]
    fn the_rank_fifty_six_name_and_number_pass_the_validator() {
        use clap::Parser;
        let args =
            crate::orch::SwarmArgs::try_parse_from(["swarm", "--coverage", "relay-route"]).unwrap();
        assert_eq!(args.coverage, [56]);
        assert!(crate::orch::coverage::implements(56));
        // The tracker's old rank 33 hole: the one rank list now makes it selectable.
        let rank33 = crate::orch::SwarmArgs::try_parse_from(["swarm", "--coverage", "33"]).unwrap();
        assert_eq!(rank33.coverage, [33]);
        assert!(crate::orch::coverage::implements(33));
        let config = crate::config::Config {
            coverage: vec![56],
            ..crate::config::Config::default()
        };
        assert_eq!(crate::orch::validate_coverage(&config, false), Ok(()));
        let local = crate::config::Config {
            coverage: vec![56],
            network: crate::config::NetworkConfig {
                mode: "local_only".to_owned(),
                ..crate::config::Config::default().network
            },
            ..crate::config::Config::default()
        };
        assert!(crate::orch::relay_route_network_ok(&local).is_err());
    }
}
