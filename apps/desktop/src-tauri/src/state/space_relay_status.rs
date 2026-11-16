//! #197: what this device already knows of a Space's pinned relays, for the cover's
//! small popover. A relay this device uses (the bundled defaults, the user's own or a
//! pinned one in the running relay choice) reads with its connection state and, once a
//! source reports one, its latency; every other pin is address only. The read is a cheap
//! pass over cached statuses and monitor sets: it never opens a connection, so privacy mode
//! reveals nothing to a relay this device would not otherwise contact.
use std::collections::BTreeMap;

use hub_net::{IrohRelayUrl, RelayConnection, RelayReading};
use serde::Serialize;

use super::scoped_spaces::{map_scoped_room_error, parse_scoped_room_id};
use super::{DesktopState, DesktopStateError};

/// One Space's pinned relays in their pinned order, each with the live state this device
/// knows.
#[derive(Debug, Serialize)]
pub struct ScopedSpaceRelayStatusResponse {
    relays: Vec<ScopedSpaceRelayStatusRow>,
}

/// One pinned relay as the popover shows it: `trusted` means this device uses it; a trusted
/// relay carries its `connection` and `latencyMs` (when known), and an untrusted one neither.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedSpaceRelayStatusRow {
    url: String,
    trusted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    connection: Option<ScopedSpaceRelayConnection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    latency_ms: Option<u64>,
}

/// The connection states a trusted relay can show.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScopedSpaceRelayConnection {
    Connected,
    Connecting,
    Unreachable,
}

impl From<RelayConnection> for ScopedSpaceRelayConnection {
    fn from(connection: RelayConnection) -> Self {
        match connection {
            RelayConnection::Connected => Self::Connected,
            RelayConnection::Connecting => Self::Connecting,
            RelayConnection::Unreachable => Self::Unreachable,
        }
    }
}

impl ScopedSpaceRelayStatusRow {
    /// The row for the pinned `url`: its reading when this device uses it, address only
    /// otherwise.
    fn of(url: String, reading: Option<&RelayReading>) -> Self {
        let Some(connection) = reading.and_then(|reading| reading.state) else {
            return Self {
                url,
                trusted: false,
                connection: None,
                latency_ms: None,
            };
        };
        Self {
            url,
            trusted: true,
            connection: Some(connection.into()),
            latency_ms: reading.and_then(|reading| {
                reading
                    .latency
                    .map(|latency| u64::try_from(latency.as_millis()).unwrap_or(u64::MAX))
            }),
        }
    }
}

impl DesktopState {
    /// The Space's pinned relays with the live state this device already knows; O(relays),
    /// no network I/O.
    pub async fn scoped_space_relay_status(
        &self,
        space_id: String,
    ) -> Result<ScopedSpaceRelayStatusResponse, DesktopStateError> {
        let room = parse_scoped_room_id(&space_id)?;
        let _operation = self.operations.read().await;
        self.ready_account()?;
        let relays = self
            .app
            .scoped_rooms()
            .space_relays(room)
            .map_err(map_scoped_room_error)?;
        let parsed: Vec<Option<IrohRelayUrl>> = relays
            .iter()
            .map(|url| url.parse::<IrohRelayUrl>().ok())
            .collect();
        let requested: Vec<IrohRelayUrl> = parsed.iter().flatten().cloned().collect();
        let choice = self.relay_status.current().choice;
        let readings = {
            let network = self.network.lock().await;
            network.relay_states(&choice, &requested)
        };
        let by_relay: BTreeMap<IrohRelayUrl, RelayReading> = readings
            .into_iter()
            .map(|reading| (reading.relay.clone(), reading))
            .collect();
        let rows = relays
            .into_iter()
            .zip(parsed)
            .map(|(url, relay)| {
                ScopedSpaceRelayStatusRow::of(
                    url,
                    relay.as_ref().and_then(|relay| by_relay.get(relay)),
                )
            })
            .collect();
        Ok(ScopedSpaceRelayStatusResponse { relays: rows })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn relay(text: &str) -> IrohRelayUrl {
        text.parse().unwrap()
    }

    #[test]
    fn a_trusted_relay_carries_its_state_and_an_untrusted_one_only_its_address() {
        let url = relay("https://relay.example.org");
        let connected = RelayReading {
            relay: url.clone(),
            state: Some(RelayConnection::Connected),
            latency: Some(Duration::from_millis(42)),
        };
        assert_eq!(
            serde_json::to_value(ScopedSpaceRelayStatusRow::of(
                url.to_string(),
                Some(&connected)
            ))
            .unwrap(),
            serde_json::json!({
                "url": "https://relay.example.org/",
                "trusted": true,
                "connection": "connected",
                "latencyMs": 42,
            })
        );

        let connecting = RelayReading {
            relay: url.clone(),
            state: Some(RelayConnection::Connecting),
            latency: None,
        };
        assert_eq!(
            serde_json::to_value(ScopedSpaceRelayStatusRow::of(
                url.to_string(),
                Some(&connecting)
            ))
            .unwrap(),
            serde_json::json!({
                "url": "https://relay.example.org/",
                "trusted": true,
                "connection": "connecting",
            })
        );

        let untrusted = RelayReading::address_only(relay("https://other.example.org"));
        assert_eq!(
            serde_json::to_value(ScopedSpaceRelayStatusRow::of(
                untrusted.relay.to_string(),
                Some(&untrusted)
            ))
            .unwrap(),
            serde_json::json!({
                "url": "https://other.example.org/",
                "trusted": false,
            })
        );
    }

    #[test]
    fn every_connection_state_has_its_code() {
        for (state, code) in [
            (RelayConnection::Connected, "connected"),
            (RelayConnection::Connecting, "connecting"),
            (RelayConnection::Unreachable, "unreachable"),
        ] {
            let row = ScopedSpaceRelayStatusRow::of(
                "https://relay.example.org/".to_owned(),
                Some(&RelayReading {
                    relay: relay("https://relay.example.org"),
                    state: Some(state),
                    latency: None,
                }),
            );
            assert_eq!(
                serde_json::to_value(row).unwrap()["connection"],
                serde_json::json!(code)
            );
        }
    }
}
