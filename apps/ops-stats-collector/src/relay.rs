//! Prometheus text parsing for the stock iroh-relay 1.3.0 metrics endpoint.

use std::collections::BTreeMap;

use hub_ops_stats::{CounterKind, CounterSample};

/// Relay metrics gathered from one `127.0.0.1:9090/metrics` response.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct RelaySample {
    /// Raw and derived metrics.
    pub counters: Vec<CounterSample>,
}

/// Lines and distinct metric names one relay response may contain.
pub const MAX_LINES: usize = 100_000;
pub const MAX_METRICS: usize = 10_000;

/// Parses all numeric samples. Labels are dropped and duplicate names summed.
///
/// iroh-relay 1.3.0 registers its `relayserver` group without a registry
/// prefix, so its counters arrive as `relayserver_accepts_total`,
/// `relayserver_bytes_sent_total` and so on.
pub fn parse(text: &str) -> Result<RelaySample, String> {
    if text.lines().count() > MAX_LINES {
        return Err(format!("relay metrics exceed {MAX_LINES} lines"));
    }
    let mut types = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("# TYPE ") else {
            continue;
        };
        let mut fields = rest.split_whitespace();
        if let (Some(name), Some(kind)) = (fields.next(), fields.next()) {
            types.insert(name.to_owned(), kind.to_owned());
        }
    }
    let mut raw: BTreeMap<String, (f64, bool)> = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split_whitespace();
        let Some(name) = fields.next() else {
            continue;
        };
        let value: f64 = match fields.next().and_then(|value| value.parse().ok()) {
            Some(value) => value,
            None => continue,
        };
        if !value.is_finite() {
            continue;
        }
        let name = name.split('{').next().unwrap_or(name);
        let base = name.strip_suffix("_total").unwrap_or(name);
        let counter = name.ends_with("_total")
            || types
                .get(base)
                .is_some_and(|kind| kind == "counter" || kind == "histogram");
        let entry = raw.entry(name.to_owned()).or_insert((0.0, counter));
        entry.0 += value;
        entry.1 |= counter;
        if raw.len() > MAX_METRICS {
            return Err(format!("relay metrics exceed {MAX_METRICS} distinct names"));
        }
    }
    let mut counters = Vec::new();
    for (name, (value, counter)) in &raw {
        let metric = short_name(name);
        counters.push(CounterSample::new(
            metric,
            unit_for(name),
            if *counter {
                CounterKind::Counter
            } else {
                CounterKind::Gauge
            },
            value.max(0.0).round() as u64,
        ));
    }
    derive_gauges(&raw, &mut counters);
    counters.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(RelaySample { counters })
}

fn short_name(name: &str) -> String {
    let name = name.strip_prefix("relayserver_").unwrap_or(name);
    let name = name.strip_suffix("_total").unwrap_or(name);
    format!("relay.{name}")
}

fn unit_for(name: &str) -> &'static str {
    if name.contains("bytes") {
        "bytes"
    } else {
        "count"
    }
}

fn derive_gauges(raw: &BTreeMap<String, (f64, bool)>, counters: &mut Vec<CounterSample>) {
    let value = |name: &str| raw.get(name).map(|entry| entry.0).unwrap_or(0.0);
    let derived = [
        (
            "relay.clients_connected",
            value("relayserver_accepts_total") - value("relayserver_disconnects_total"),
        ),
        (
            "relay.qad_connections_active",
            value("relayserver_qad_connections_total")
                - value("relayserver_qad_connections_closed_total"),
        ),
        (
            "relay.http_connections_active",
            value("relayserver_http_connections_total")
                - value("relayserver_http_connections_closed_total"),
        ),
        (
            "relay.clients_inactive",
            value("relayserver_clients_inactive_added_total")
                - value("relayserver_clients_inactive_removed_total"),
        ),
    ];
    for (name, value) in derived {
        counters.push(CounterSample::new(
            name,
            "count",
            CounterKind::Gauge,
            value.max(0.0).round() as u64,
        ));
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    const SAMPLE: &str = "\
# HELP relayserver_bytes_sent Number of bytes sent.
# TYPE relayserver_bytes_sent counter
relayserver_bytes_sent_total 120
# HELP relayserver_bytes_recv Number of bytes received.
# TYPE relayserver_bytes_recv counter
relayserver_bytes_recv_total 80
# TYPE relayserver_accepts_total counter
relayserver_accepts_total 5
# TYPE relayserver_disconnects_total counter
relayserver_disconnects_total 2
";

    #[test]
    fn relay_counter_names_are_shortened_and_client_count_is_derived() {
        let sample = parse(SAMPLE).unwrap();
        let bytes = sample
            .counters
            .iter()
            .find(|counter| counter.name == "relay.bytes_sent")
            .unwrap();
        assert_eq!(bytes.value, 120);
        assert_eq!(bytes.kind, CounterKind::Counter);
        assert_eq!(bytes.unit, "bytes");
        let connected = sample
            .counters
            .iter()
            .find(|counter| counter.name == "relay.clients_connected")
            .unwrap();
        assert_eq!(connected.value, 3);
        assert_eq!(connected.kind, CounterKind::Gauge);
    }

    #[test]
    fn labels_are_aggregated_without_being_stored() {
        let sample = parse(
            "relayserver_send_packets_sent_total{kind=\"a\"} 2\nrelayserver_send_packets_sent_total{kind=\"b\"} 3\n",
        )
        .unwrap();
        let sent = sample
            .counters
            .iter()
            .find(|counter| counter.name == "relay.send_packets_sent")
            .unwrap();
        assert_eq!(sent.value, 5);
        let json = serde_json::to_string(&sample).unwrap();
        assert!(!json.contains("kind="));
        assert!(!json.contains("\"labels\""));
    }

    #[test]
    fn oversized_relay_bodies_are_refused_before_building_a_sample() {
        let lines = "relayserver_a_total 1\n".repeat(MAX_LINES + 1);
        assert!(parse(&lines).is_err());
        let mut names = String::new();
        for index in 0..=MAX_METRICS {
            names.push_str(&format!("relayserver_metric{index}_total 1\n"));
        }
        assert!(parse(&names).is_err());
    }
}
