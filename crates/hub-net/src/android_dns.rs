//! Android reports the default link on a JVM thread. The endpoint can bind
//! and reset on any thread, including during the gap between networks.
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    sync::{Mutex, PoisonError},
    time::Duration,
};

use iroh_dns::dns::{
    BoxIter, DNS_TIMEOUT, DnsError, DnsResolver, FallbackMode, NameserverConfig, Resolver,
    TxtRecordData,
};
use n0_future::boxed::BoxFuture;

static LINK: Mutex<(u64, Vec<IpAddr>)> = Mutex::new((0, Vec::new()));

fn parse_servers(servers: &str) -> Vec<IpAddr> {
    let mut addresses = Vec::new();
    for ip in servers.split(',').filter_map(|s| s.parse::<IpAddr>().ok()) {
        if !ip.is_unspecified() && !ip.is_multicast() && !addresses.contains(&ip) {
            addresses.push(ip);
        }
    }
    addresses
}

/// Replace the DNS servers of the current Android default network. An empty
/// snapshot withdraws the previous network's servers immediately.
pub fn set_android_dns(servers: &str) {
    let addresses = parse_servers(servers);
    let mut link = LINK.lock().unwrap_or_else(PoisonError::into_inner);
    link.0 = link.0.wrapping_add(1);
    link.1 = addresses;
}

#[derive(Debug)]
struct AndroidDns {
    system: Mutex<(u64, Option<DnsResolver>)>,
    fallback: DnsResolver,
}

impl AndroidDns {
    fn new() -> Self {
        // Use iroh's existing public UDP/HTTPS tier, with its TLS provider.
        // No system defaults here: those would enter the nullable JNI path.
        let mut builder = DnsResolver::builder().with_fallback_mode(FallbackMode::IfSystemEmpty);
        if let Ok(tls) =
            iroh::tls::CaTlsConfig::default().client_config(iroh::tls::default_provider())
        {
            builder = builder.tls_client_config(tls);
        }
        Self {
            system: Mutex::new((0, None)),
            fallback: builder.build(),
        }
    }

    fn system(&self) -> Option<DnsResolver> {
        let mut current = self.system.lock().unwrap_or_else(PoisonError::into_inner);
        let (revision, addresses) = {
            let link = LINK.lock().unwrap_or_else(PoisonError::into_inner);
            if current.0 == link.0 {
                return current.1.clone();
            }
            link.clone()
        };
        let resolver = (!addresses.is_empty()).then(|| {
            DnsResolver::builder()
                .disable_fallback()
                .add_nameserver_configs(addresses.into_iter().map(NameserverConfig::udp))
                .build()
        });
        *current = (revision, resolver.clone());
        resolver
    }
}

pub(crate) fn resolver() -> DnsResolver {
    DnsResolver::custom(AndroidDns::new())
}

// Reserve part of iroh's lookup deadline for the fallback even when a
// previously valid server silently drops every query. Respect NXDOMAIN.
async fn resolve<T, F: std::future::Future<Output = Result<T, DnsError>>>(
    system: Option<DnsResolver>,
    fallback: DnsResolver,
    query: impl Fn(DnsResolver, Duration) -> F,
) -> Result<T, DnsError> {
    if let Some(primary) = system {
        match query(primary, Duration::from_secs(1)).await {
            result @ (Ok(_) | Err(DnsError::NxDomain { .. })) => return result,
            Err(_) => {}
        }
    }
    query(fallback, DNS_TIMEOUT).await
}

impl Resolver for AndroidDns {
    fn lookup_ipv4(&self, host: String) -> BoxFuture<Result<BoxIter<Ipv4Addr>, DnsError>> {
        Box::pin(resolve(
            self.system(),
            self.fallback.clone(),
            move |dns, timeout| {
                let name = host.clone();
                async move {
                    let ips = dns.lookup_ipv4(name, timeout).await?;
                    Ok(Box::new(ips.filter_map(|ip| match ip {
                        IpAddr::V4(v) => Some(v),
                        _ => None,
                    })) as BoxIter<Ipv4Addr>)
                }
            },
        ))
    }

    fn lookup_ipv6(&self, host: String) -> BoxFuture<Result<BoxIter<Ipv6Addr>, DnsError>> {
        Box::pin(resolve(
            self.system(),
            self.fallback.clone(),
            move |dns, timeout| {
                let name = host.clone();
                async move {
                    let ips = dns.lookup_ipv6(name, timeout).await?;
                    Ok(Box::new(ips.filter_map(|ip| match ip {
                        IpAddr::V6(v) => Some(v),
                        _ => None,
                    })) as BoxIter<Ipv6Addr>)
                }
            },
        ))
    }

    fn lookup_txt(&self, host: String) -> BoxFuture<Result<BoxIter<TxtRecordData>, DnsError>> {
        Box::pin(resolve(
            self.system(),
            self.fallback.clone(),
            move |dns, timeout| {
                let name = host.clone();
                async move {
                    let records: Vec<_> = dns.lookup_txt(name, timeout).await?.collect();
                    Ok(Box::new(records.into_iter()) as BoxIter<TxtRecordData>)
                }
            },
        ))
    }

    fn clear_cache(&self) {
        if let Some(primary) = self.system() {
            primary.clear_cache();
        }
        self.fallback.clear_cache();
    }

    fn reset(&self) -> Box<dyn Resolver> {
        Box::new(Self::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::UdpSocket;

    #[tokio::test]
    async fn an_existing_resolver_observes_loss_and_replacement() {
        set_android_dns("");
        let android = AndroidDns::new();
        assert!(android.system().is_none());
        set_android_dns("192.0.2.1");
        assert!(android.system().is_some());
        set_android_dns("");
        assert!(android.system().is_none());
        resolver().reset();
    }

    #[test]
    fn missing_and_invalid_link_properties_clear_the_previous_network() {
        assert!(parse_servers("").is_empty());
        assert!(parse_servers("invalid,::,0.0.0.0,224.0.0.1").is_empty());
        assert_eq!(parse_servers("192.0.2.1,192.0.2.1,2001:db8::1").len(), 2);
    }

    // A real DNS exchange over loopback, with no external nameserver or JVM.
    #[tokio::test]
    async fn empty_or_silent_system_dns_still_returns_the_fallback_answer() {
        let silent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let local = |socket: &UdpSocket| {
            let addr = socket.local_addr().unwrap();
            DnsResolver::builder()
                .add_nameserver_config(NameserverConfig::udp(addr.ip()).with_port(addr.port()))
                .disable_fallback()
                .build()
        };
        for system in [None, Some(local(&silent))] {
            let answer = async {
                let mut packet = [0; 1024];
                let (n, peer) = server.recv_from(&mut packet).await.unwrap();
                let question = packet.get(12..n).unwrap();
                let end = question.iter().position(|byte| *byte == 0).unwrap() + 5;
                let mut reply = packet.get(..2).unwrap().to_vec();
                reply.extend_from_slice(&[0x81, 0x80, 0, 1, 0, 1, 0, 0, 0, 0]);
                reply.extend_from_slice(question.get(..end).unwrap());
                reply.extend_from_slice(&[0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 30, 0, 4, 192, 0, 2, 45]);
                server.send_to(&reply, peer).await.unwrap();
            };
            let query = resolve(system, local(&server), |resolver, timeout| async move {
                resolver
                    .lookup_ipv4("relay.example", timeout)
                    .await
                    .map(|mut ips| ips.next())
            });
            let (result, ()) = tokio::time::timeout(Duration::from_secs(3), async {
                tokio::join!(query, answer)
            })
            .await
            .unwrap();
            assert_eq!(
                result.unwrap(),
                Some(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 45)))
            );
        }
    }
}
