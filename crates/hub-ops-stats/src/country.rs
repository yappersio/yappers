//! Optional coarse country counts from an operator-provided local GeoIP CSV.
//!
//! The file has one `CIDR,CC` row per line, for example `203.0.113.0/24,TR`.
//! Only the coarsened mailbox source prefix is looked up; the address itself
//! is never retained, logged or written.

use std::{
    collections::BTreeMap,
    fmt,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    sync::Mutex,
};

use crate::snapshot::CountrySample;

/// The minimum count emitted for one country.
pub const COUNTRY_MINIMUM: u64 = 10;
const OTHER: &str = "other";

/// A mailbox source prefix, already coarsened by the transport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoarseAddress {
    /// A direct IPv4 /24.
    V4([u8; 3]),
    /// A direct IPv6 /64.
    V6([u8; 8]),
}

/// A GeoIP table parse failure with its one-based line number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CountryError {
    /// One-based CSV line.
    pub line: usize,
    /// What was wrong, without echoing file contents beyond the line number.
    pub reason: &'static str,
}

impl fmt::Display for CountryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "GeoIP line {}: {}", self.line, self.reason)
    }
}

impl std::error::Error for CountryError {}

#[derive(Clone, Debug)]
struct Prefix {
    network: IpAddr,
    bits: u8,
    country: String,
}

/// A longest-prefix local GeoIP table, bucketed by the first address octet(s).
#[derive(Debug)]
pub struct GeoIp {
    v4_short: [Vec<Prefix>; 256],
    v4_long: std::collections::HashMap<u16, Vec<Prefix>>,
    v6_short: std::collections::HashMap<u16, Vec<Prefix>>,
    v6_long: std::collections::HashMap<u32, Vec<Prefix>>,
}

impl GeoIp {
    /// Parses `CIDR,CC` rows. Blank lines and `#` comments are ignored.
    pub fn parse(text: &str) -> Result<Self, CountryError> {
        let mut v4_short: [Vec<Prefix>; 256] = std::array::from_fn(|_| Vec::new());
        let mut v4_long: std::collections::HashMap<u16, Vec<Prefix>> =
            std::collections::HashMap::new();
        let mut v6_short: std::collections::HashMap<u16, Vec<Prefix>> =
            std::collections::HashMap::new();
        let mut v6_long: std::collections::HashMap<u32, Vec<Prefix>> =
            std::collections::HashMap::new();
        for (index, raw) in text.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut fields = line.split(',');
            let cidr = fields.next().unwrap_or("").trim();
            let country = fields.next().unwrap_or("").trim().to_ascii_uppercase();
            if fields.next().is_some()
                || country.len() != 2
                || !country.bytes().all(|byte| byte.is_ascii_uppercase())
            {
                return Err(CountryError {
                    line: index + 1,
                    reason: "expected CIDR,CC",
                });
            }
            let (address, bits) = cidr.split_once('/').ok_or(CountryError {
                line: index + 1,
                reason: "CIDR needs a prefix length",
            })?;
            let network: IpAddr = address.parse().map_err(|_| CountryError {
                line: index + 1,
                reason: "invalid network address",
            })?;
            let bits: u8 = bits.parse().map_err(|_| CountryError {
                line: index + 1,
                reason: "invalid prefix length",
            })?;
            let maximum = match network {
                IpAddr::V4(_) => 32,
                IpAddr::V6(_) => 128,
            };
            if bits > maximum {
                return Err(CountryError {
                    line: index + 1,
                    reason: "prefix length is too large",
                });
            }
            let prefix = Prefix {
                network,
                bits,
                country,
            };
            match network {
                IpAddr::V4(address) => {
                    let octets = address.octets();
                    if prefix.bits < 16 {
                        let bucket = usize::from(octets.first().copied().unwrap_or(0));
                        if let Some(bucket) = v4_short.get_mut(bucket) {
                            bucket.push(prefix);
                        }
                    } else {
                        let key = u16::from_be_bytes([
                            octets.first().copied().unwrap_or(0),
                            octets.get(1).copied().unwrap_or(0),
                        ]);
                        v4_long.entry(key).or_default().push(prefix);
                    }
                }
                IpAddr::V6(address) => {
                    let octets = address.octets();
                    if prefix.bits < 32 {
                        let key = u16::from_be_bytes([
                            octets.first().copied().unwrap_or(0),
                            octets.get(1).copied().unwrap_or(0),
                        ]);
                        v6_short.entry(key).or_default().push(prefix);
                    } else {
                        let key = u32::from_be_bytes([
                            octets.first().copied().unwrap_or(0),
                            octets.get(1).copied().unwrap_or(0),
                            octets.get(2).copied().unwrap_or(0),
                            octets.get(3).copied().unwrap_or(0),
                        ]);
                        v6_long.entry(key).or_default().push(prefix);
                    }
                }
            }
        }
        for bucket in &mut v4_short {
            bucket.sort_by_key(|prefix| std::cmp::Reverse(prefix.bits));
        }
        for bucket in v4_long.values_mut() {
            bucket.sort_by_key(|prefix| std::cmp::Reverse(prefix.bits));
        }
        for bucket in v6_short.values_mut() {
            bucket.sort_by_key(|prefix| std::cmp::Reverse(prefix.bits));
        }
        for bucket in v6_long.values_mut() {
            bucket.sort_by_key(|prefix| std::cmp::Reverse(prefix.bits));
        }
        Ok(Self {
            v4_short,
            v4_long,
            v6_short,
            v6_long,
        })
    }

    /// Returns the longest matching country code for a coarsened source.
    #[must_use]
    pub fn lookup(&self, address: CoarseAddress) -> Option<&str> {
        match address {
            CoarseAddress::V4(octets) => {
                let first = octets.first().copied().unwrap_or(0);
                let second = octets.get(1).copied().unwrap_or(0);
                let ip = IpAddr::V4(Ipv4Addr::new(
                    first,
                    second,
                    octets.get(2).copied().unwrap_or(0),
                    0,
                ));
                let key = u16::from_be_bytes([first, second]);
                self.v4_long
                    .get(&key)
                    .into_iter()
                    .flatten()
                    .chain(self.v4_short.get(usize::from(first)).into_iter().flatten())
                    .find(|prefix| contains(prefix, ip))
                    .map(|prefix| prefix.country.as_str())
            }
            CoarseAddress::V6(octets) => {
                let mut bytes = [0_u8; 16];
                if let Some(destination) = bytes.get_mut(..octets.len()) {
                    destination.copy_from_slice(&octets);
                }
                let key = u32::from_be_bytes([
                    octets.first().copied().unwrap_or(0),
                    octets.get(1).copied().unwrap_or(0),
                    octets.get(2).copied().unwrap_or(0),
                    octets.get(3).copied().unwrap_or(0),
                ]);
                let short_key = u16::from_be_bytes([
                    octets.first().copied().unwrap_or(0),
                    octets.get(1).copied().unwrap_or(0),
                ]);
                self.v6_long
                    .get(&key)
                    .into_iter()
                    .flatten()
                    .chain(self.v6_short.get(&short_key).into_iter().flatten())
                    .find(|prefix| contains(prefix, IpAddr::V6(Ipv6Addr::from(bytes))))
                    .map(|prefix| prefix.country.as_str())
            }
        }
    }

    #[cfg(test)]
    fn candidate_count(&self, address: CoarseAddress) -> usize {
        match address {
            CoarseAddress::V4(octets) => {
                let first = octets.first().copied().unwrap_or(0);
                let second = octets.get(1).copied().unwrap_or(0);
                let key = u16::from_be_bytes([first, second]);
                self.v4_long.get(&key).map_or(0, Vec::len)
                    + self.v4_short.get(usize::from(first)).map_or(0, Vec::len)
            }
            CoarseAddress::V6(octets) => {
                let key = u32::from_be_bytes([
                    octets.first().copied().unwrap_or(0),
                    octets.get(1).copied().unwrap_or(0),
                    octets.get(2).copied().unwrap_or(0),
                    octets.get(3).copied().unwrap_or(0),
                ]);
                let short_key = u16::from_be_bytes([
                    octets.first().copied().unwrap_or(0),
                    octets.get(1).copied().unwrap_or(0),
                ]);
                self.v6_long.get(&key).map_or(0, Vec::len)
                    + self.v6_short.get(&short_key).map_or(0, Vec::len)
            }
        }
    }
}

fn contains(prefix: &Prefix, ip: IpAddr) -> bool {
    match (prefix.network, ip) {
        (IpAddr::V4(network), IpAddr::V4(ip)) => {
            let mask = u32::MAX
                .checked_shl(u32::from(32 - prefix.bits))
                .unwrap_or(0);
            (u32::from(network) & mask) == (u32::from(ip) & mask)
        }
        (IpAddr::V6(network), IpAddr::V6(ip)) => {
            let mask = u128::MAX
                .checked_shl(u32::from(128 - prefix.bits))
                .unwrap_or(0);
            (u128::from(network) & mask) == (u128::from(ip) & mask)
        }
        _ => false,
    }
}

/// Cumulative country counts, with the small-count threshold applied at snapshot.
#[derive(Default)]
pub struct CountryCounts {
    counts: Mutex<BTreeMap<String, u64>>,
}

impl CountryCounts {
    /// Adds one observation for a country or `other`.
    pub fn add(&self, country: &str) {
        let country = if country.len() == 2 && country.bytes().all(|byte| byte.is_ascii_uppercase())
        {
            country
        } else {
            OTHER
        };
        let Ok(mut counts) = self.counts.lock() else {
            return;
        };
        let count = counts.entry(country.to_owned()).or_default();
        *count = count.saturating_add(1);
    }

    /// Returns countries at or above the threshold, plus one folded `other`.
    #[must_use]
    pub fn snapshot(&self) -> Vec<CountrySample> {
        let Ok(counts) = self.counts.lock() else {
            return Vec::new();
        };
        let mut visible = Vec::new();
        let mut other = counts.get(OTHER).copied().unwrap_or(0);
        for (country, count) in counts.iter() {
            if country == OTHER {
                continue;
            }
            if *count >= COUNTRY_MINIMUM {
                visible.push(CountrySample {
                    country: country.clone(),
                    count: *count,
                });
            } else {
                other = other.saturating_add(*count);
            }
        }
        if other >= COUNTRY_MINIMUM {
            visible.push(CountrySample {
                country: OTHER.to_owned(),
                count: other,
            });
        }
        visible.sort_by(|left, right| {
            right
                .count
                .cmp(&left.count)
                .then_with(|| left.country.cmp(&right.country))
        });
        visible
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn lookup_uses_the_longest_matching_prefix() {
        let geoip =
            GeoIp::parse("# local table\n10.0.0.0/8,FR\n10.1.0.0/16,US\n203.0.113.0/24,TR\n")
                .unwrap();
        assert_eq!(geoip.lookup(CoarseAddress::V4([10, 1, 2])), Some("US"));
        assert_eq!(geoip.lookup(CoarseAddress::V4([10, 2, 2])), Some("FR"));
        assert_eq!(geoip.lookup(CoarseAddress::V4([198, 51, 100])), None);
    }

    #[test]
    fn first_octet_buckets_keep_lookups_small() {
        let mut text = String::new();
        for second in 0_u16..200 {
            text.push_str(&format!("10.{second}.0.0/16,TR\n"));
        }
        let geoip = GeoIp::parse(&text).unwrap();
        assert_eq!(geoip.candidate_count(CoarseAddress::V4([10, 7, 1])), 1);
    }

    #[test]
    fn a_sub_threshold_other_bucket_is_suppressed() {
        let counts = CountryCounts::default();
        counts.add("TR");
        assert!(counts.snapshot().is_empty());
    }

    #[test]
    fn malformed_rows_name_only_the_line() {
        let error = GeoIp::parse("10.0.0.0/8,FR\n300.0.0.0/8,DE\n").unwrap_err();
        assert_eq!(error.line, 2);
        assert_eq!(error.to_string(), "GeoIP line 2: invalid network address");
    }

    #[test]
    fn fewer_than_ten_observations_are_folded_into_other() {
        let counts = CountryCounts::default();
        for _ in 0..9 {
            counts.add("TR");
        }
        for _ in 0..10 {
            counts.add("DE");
        }
        counts.add("x");
        let snapshot = counts.snapshot();
        assert_eq!(
            snapshot,
            vec![
                CountrySample {
                    country: "DE".into(),
                    count: 10,
                },
                CountrySample {
                    country: "other".into(),
                    count: 10,
                },
            ]
        );
    }
}
