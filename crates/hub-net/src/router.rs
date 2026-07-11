use std::collections::HashSet;

use hub_core::{
    ALPN_DEVICE_SYNC, ALPN_FRIEND_PACKET, ALPN_FRIEND_REQUEST, ALPN_MAILBOX, ALPN_PAIRING,
};
use iroh::{
    Endpoint,
    protocol::{DynProtocolHandler, ProtocolHandler, Router, RouterBuilder},
};

/// Versioned protocols owned by the Hub application.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HubProtocol {
    FriendRequest,
    FriendPacket,
    DeviceSync,
    Pairing,
    Mailbox,
}

impl HubProtocol {
    #[must_use]
    pub const fn alpn(self) -> &'static [u8] {
        match self {
            Self::FriendRequest => ALPN_FRIEND_REQUEST,
            Self::FriendPacket => ALPN_FRIEND_PACKET,
            Self::DeviceSync => ALPN_DEVICE_SYNC,
            Self::Pairing => ALPN_PAIRING,
            Self::Mailbox => ALPN_MAILBOX,
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::FriendRequest => "friend-request",
            Self::FriendPacket => "friend-packet",
            Self::DeviceSync => "device-sync",
            Self::Pairing => "pairing",
            Self::Mailbox => "mailbox",
        }
    }
}

/// Restricts Iroh Router registration to known, versioned Hub protocols.
#[derive(Debug)]
pub struct HubRouterBuilder {
    inner: RouterBuilder,
    protocols: HashSet<HubProtocol>,
}

impl HubRouterBuilder {
    #[must_use]
    pub fn new(endpoint: Endpoint) -> Self {
        Self {
            inner: Router::builder(endpoint),
            protocols: HashSet::new(),
        }
    }

    pub fn accept(
        mut self,
        protocol: HubProtocol,
        handler: impl Into<Box<dyn DynProtocolHandler>>,
    ) -> Result<Self, HubRouterBuildError> {
        if !self.protocols.insert(protocol) {
            return Err(HubRouterBuildError::DuplicateProtocol(protocol));
        }
        self.inner = self.inner.accept(protocol.alpn(), handler);
        Ok(self)
    }

    pub fn accept_handler(
        self,
        protocol: HubProtocol,
        handler: impl ProtocolHandler,
    ) -> Result<Self, HubRouterBuildError> {
        self.accept(protocol, handler)
    }

    pub fn spawn(self) -> Result<Router, HubRouterBuildError> {
        if self.protocols.is_empty() {
            return Err(HubRouterBuildError::EmptyRegistry);
        }
        Ok(self.inner.spawn())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HubRouterBuildError {
    EmptyRegistry,
    DuplicateProtocol(HubProtocol),
}

impl std::fmt::Display for HubRouterBuildError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyRegistry => formatter.write_str("at least one Hub protocol is required"),
            Self::DuplicateProtocol(protocol) => {
                write!(formatter, "duplicate Hub protocol: {}", protocol.label())
            }
        }
    }
}

impl std::error::Error for HubRouterBuildError {}
