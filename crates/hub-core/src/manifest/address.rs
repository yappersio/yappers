//! Existing literal route primitives preserve their wire codes and ordering.
//! No account authority, routing trust or network activity is granted here.

#![deny(missing_docs)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{self, SeqAccess, Visitor},
    ser::SerializeTuple,
};
use std::{cmp::Ordering, fmt};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// Existing route-hint selector; codes 1 through 4 preserve their established meanings.
pub struct DeviceRouteHintMode(u8);

impl DeviceRouteHintMode {
    /// Carry only the stable endpoint identity.
    pub const ENDPOINT_ONLY: Self = Self(1);
    /// Carry direct IP addresses.
    pub const DIRECT_ONLY: Self = Self(2);
    /// Carry relay hints without granting relay trust.
    pub const RELAY_ONLY: Self = Self(3);
    /// Carry both direct and relay hints.
    pub const DIRECT_AND_RELAY: Self = Self(4);

    /// Existing unsigned selector code.
    #[must_use]
    pub const fn code(self) -> u8 {
        self.0
    }

    /// Accepts only established route-hint codes.
    #[must_use]
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::ENDPOINT_ONLY),
            2 => Some(Self::DIRECT_ONLY),
            3 => Some(Self::RELAY_ONLY),
            4 => Some(Self::DIRECT_AND_RELAY),
            _ => None,
        }
    }
}

impl Serialize for DeviceRouteHintMode {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u8(self.code())
    }
}

impl<'de> Deserialize<'de> for DeviceRouteHintMode {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        Self::from_code(u8::deserialize(deserializer)?)
            .ok_or_else(|| de::Error::custom("invalid device route hint mode"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
/// One literal IP route; the enclosing signed route validates its port and ordering.
pub enum DirectRouteAddress {
    /// An IPv4 socket address.
    Ipv4 {
        /// Four network-order address bytes.
        octets: [u8; 4],
        /// UDP port, checked by route validation.
        port: u16,
    },
    /// An IPv6 socket address.
    Ipv6 {
        /// Sixteen network-order address bytes.
        octets: [u8; 16],
        /// UDP port, checked by route validation.
        port: u16,
    },
}

impl DirectRouteAddress {
    /// Existing address-family code: IPv4 is 1 and IPv6 is 2.
    #[must_use]
    pub const fn family_code(self) -> u8 {
        match self {
            Self::Ipv4 { .. } => 1,
            Self::Ipv6 { .. } => 2,
        }
    }
    /// NW-8: whether a peer may dial this address at all: never an unspecified, multicast or
    /// IPv4 broadcast address. Loopback and private addresses stay: a local-only endpoint's
    /// route names its loopback address, and the LAN-direct rule keeps private ones.
    #[must_use]
    pub fn is_unicast(self) -> bool {
        match self {
            Self::Ipv4 { octets, .. } => {
                let ip = std::net::Ipv4Addr::from(octets);
                !(ip.is_unspecified() || ip.is_multicast() || ip.is_broadcast())
            }
            Self::Ipv6 { octets, .. } => {
                let ip = std::net::Ipv6Addr::from(octets);
                !(ip.is_unspecified() || ip.is_multicast())
            }
        }
    }
    /// UDP port represented by this address.
    #[must_use]
    pub const fn port(self) -> u16 {
        match self {
            Self::Ipv4 { port, .. } | Self::Ipv6 { port, .. } => port,
        }
    }
    fn canonical_cmp(&self, other: &Self) -> Ordering {
        self.family_code()
            .cmp(&other.family_code())
            .then_with(|| match (self, other) {
                (Self::Ipv4 { octets: left, .. }, Self::Ipv4 { octets: right, .. }) => {
                    left.cmp(right)
                }
                (Self::Ipv6 { octets: left, .. }, Self::Ipv6 { octets: right, .. }) => {
                    left.cmp(right)
                }
                _ => Ordering::Equal,
            })
            .then_with(|| self.port().cmp(&other.port()))
    }
}
impl PartialOrd for DirectRouteAddress {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for DirectRouteAddress {
    fn cmp(&self, other: &Self) -> Ordering {
        self.canonical_cmp(other)
    }
}
impl Serialize for DirectRouteAddress {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut tuple = serializer.serialize_tuple(3)?;
        tuple.serialize_element(&self.family_code())?;
        match self {
            Self::Ipv4 { octets, .. } => tuple.serialize_element(octets)?,
            Self::Ipv6 { octets, .. } => tuple.serialize_element(octets)?,
        }
        tuple.serialize_element(&self.port())?;
        tuple.end()
    }
}
struct DirectRouteAddressVisitor;
impl<'de> Visitor<'de> for DirectRouteAddressVisitor {
    type Value = DirectRouteAddress;
    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a tagged direct route address")
    }
    fn visit_seq<A>(self, mut sequence: A) -> Result<Self::Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        let family = sequence
            .next_element::<u8>()?
            .ok_or_else(|| de::Error::invalid_length(0, &self))?;
        match family {
            1 => Ok(DirectRouteAddress::Ipv4 {
                octets: sequence
                    .next_element()?
                    .ok_or_else(|| de::Error::invalid_length(1, &self))?,
                port: sequence
                    .next_element()?
                    .ok_or_else(|| de::Error::invalid_length(2, &self))?,
            }),
            2 => Ok(DirectRouteAddress::Ipv6 {
                octets: sequence
                    .next_element()?
                    .ok_or_else(|| de::Error::invalid_length(1, &self))?,
                port: sequence
                    .next_element()?
                    .ok_or_else(|| de::Error::invalid_length(2, &self))?,
            }),
            value => Err(de::Error::invalid_value(
                de::Unexpected::Unsigned(u64::from(value)),
                &"direct route address family 1 or 2",
            )),
        }
    }
}
impl<'de> Deserialize<'de> for DirectRouteAddress {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_tuple(3, DirectRouteAddressVisitor)
    }
}
