use std::net::Ipv4Addr;

use iroh::{
    Endpoint, SecretKey,
    endpoint::{BindError, presets},
};

/// Discovery and relay policy applied when binding a Hub endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndpointMode {
    /// N0 DNS discovery and public relay assistance for normal clients.
    Public,
    /// Loopback-only direct transport with no discovery or relay services.
    LocalOnly,
}

/// Inputs required to bind one stable device transport identity.
pub struct EndpointConfig {
    secret_key: SecretKey,
    mode: EndpointMode,
}

impl std::fmt::Debug for EndpointConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("EndpointConfig")
            .field("endpoint_id", &self.secret_key.public())
            .field("mode", &self.mode)
            .finish()
    }
}

impl EndpointConfig {
    #[must_use]
    pub const fn new(secret_key: SecretKey, mode: EndpointMode) -> Self {
        Self { secret_key, mode }
    }

    #[must_use]
    pub fn endpoint_id(&self) -> iroh::EndpointId {
        self.secret_key.public()
    }

    /// Binds without silently replacing the caller-owned stable endpoint key.
    pub async fn bind(self) -> Result<Endpoint, BindError> {
        match self.mode {
            EndpointMode::Public => {
                Endpoint::builder(presets::N0)
                    .secret_key(self.secret_key)
                    .bind()
                    .await
            }
            EndpointMode::LocalOnly => {
                let builder = Endpoint::builder(presets::Minimal)
                    .secret_key(self.secret_key)
                    .clear_ip_transports()
                    .bind_addr((Ipv4Addr::LOCALHOST, 0))
                    .expect("the static loopback bind address is valid");
                builder.bind().await
            }
        }
    }
}
