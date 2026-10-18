//! Our relay's clock (#37): the `Date` header of its health check, `GET /healthz` (iroh-relay
//! routes only `GET` there), fetched with the endpoint's own TLS trust and DNS resolver. It
//! has whole seconds only, so it is the check on the mailbox's millisecond time answer
//! (`hub_core::message_clock::agreed_offset`), not a time source of its own.

use std::{sync::Arc, time::Duration};

use hub_core::message_clock::{CLOCK_MAX_RTT_MS, date_offset};
use iroh::RelayUrl;

use crate::IrohEndpoint;

/// How long one health check may take, its DNS lookup and TLS handshake included.
const RELAY_DATE_TIMEOUT: Duration = Duration::from_secs(10);

/// The offset (relay minus local, ms) the relay at `relay` suggests, or `None` when it did not
/// answer its health check with one `Date` in time.
pub async fn relay_clock_offset(endpoint: &IrohEndpoint, relay: &RelayUrl) -> Option<i64> {
    let client = reqwest::Client::builder()
        .tls_backend_preconfigured(endpoint.tls_config().clone())
        .dns_resolver(Arc::new(EndpointDns(endpoint.dns_resolver().ok()?.clone())))
        .redirect(reqwest::redirect::Policy::none())
        .timeout(RELAY_DATE_TIMEOUT)
        .build()
        .ok()?;
    let mut url: url::Url = relay.clone().into();
    url.set_path("/healthz");
    url.set_query(None);
    // The connection comes first, so the round trip measured is the request's alone.
    let _ = client.get(url.clone()).send().await;
    let started = tokio::time::Instant::now();
    let response = match client.get(url).send().await {
        Ok(response) if response.status().is_success() => response,
        Ok(response) => {
            tracing::debug!(status = %response.status(), "relay clock: health check refused");
            return None;
        }
        Err(error) => {
            tracing::debug!(%error, "relay clock: health check failed");
            return None;
        }
    };
    let rtt_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let local_end_ms = hub_core::time::unix_now_ms().ok()?;
    if rtt_ms > CLOCK_MAX_RTT_MS {
        return None;
    }
    let mut dates = response.headers().get_all(reqwest::header::DATE).iter();
    let (Some(date), None) = (dates.next(), dates.next()) else {
        return None;
    };
    let date = httpdate::parse_http_date(date.to_str().ok()?).ok()?;
    let date_ms =
        u64::try_from(date.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis()).ok()?;
    Some(date_offset(date_ms, local_end_ms, rtt_ms))
}

/// The endpoint's DNS resolver for reqwest, as iroh's own pkarr client uses it.
struct EndpointDns(iroh_dns::dns::DnsResolver);

impl reqwest::dns::Resolve for EndpointDns {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let resolver = self.0.clone();
        let name = name.as_str().to_owned();
        Box::pin(async move {
            let addrs = resolver
                .lookup_ipv4_ipv6_staggered(name, iroh_dns::dns::DNS_TIMEOUT, &[200, 300])
                .await
                .map_err(|error| Box::new(error) as Box<dyn std::error::Error + Send + Sync>)?
                .map(|ip| std::net::SocketAddr::new(ip, 0))
                .collect::<Vec<_>>();
            Ok(Box::new(addrs.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

#[cfg(test)]
mod tests {
    use iroh::{SecretKey, test_utils::run_relay_server};

    use super::*;
    use crate::{EndpointConfig, EndpointMode, relays::CustomRelays, relays::RelayChoice};

    /// A real iroh-relay answers its health check with a `Date`: the probe reads an offset of
    /// about zero from a relay on this machine's own clock.
    #[tokio::test]
    async fn a_real_relay_s_health_check_gives_its_clock() {
        let (_map, relay, server) = run_relay_server().await.expect("start a local test relay");
        let endpoint =
            EndpointConfig::new(SecretKey::from_bytes(&[0x37; 32]), EndpointMode::Public)
                .relays(RelayChoice::Custom(
                    CustomRelays::parse(&[relay.as_str()]).unwrap(),
                ))
                .insecure_test_relays()
                .test_pkarr_relays(Vec::new())
                .bind()
                .await
                .unwrap();
        let offset = relay_clock_offset(&endpoint, &relay)
            .await
            .expect("the relay's health check carries a Date");
        assert!(
            offset.abs() <= 1_500,
            "offset {offset} ms against our own clock"
        );
        endpoint.close().await;
        server.shutdown().await.expect("stop the test relay");
    }
}
