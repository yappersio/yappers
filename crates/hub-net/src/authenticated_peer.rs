use hub_core::ids::IrohEndpointId;

use crate::HubConnection;

/// Transport identity authenticated by the established Iroh connection.
///
/// This proves only the remote EndpointId. Account and device authority must
/// still be established by the protocol-specific application proof.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuthenticatedTransportPeer {
    endpoint_id: IrohEndpointId,
}

impl AuthenticatedTransportPeer {
    #[must_use]
    pub fn from_connection(connection: &HubConnection) -> Self {
        Self {
            endpoint_id: IrohEndpointId::from_bytes(*connection.remote_id().as_bytes()),
        }
    }

    /// Wraps an endpoint identity authenticated by a transport seam that has
    /// no `HubConnection`, such as the scoped-protocol Iroh link (which is
    /// not resource-bounded through `HubProtocol`) or its in-memory double.
    #[must_use]
    pub const fn from_endpoint_id(endpoint_id: IrohEndpointId) -> Self {
        Self { endpoint_id }
    }

    #[must_use]
    pub const fn endpoint_id(self) -> IrohEndpointId {
        self.endpoint_id
    }
}
