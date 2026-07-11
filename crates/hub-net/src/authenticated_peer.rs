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
        Self::from_iroh_endpoint_id(connection.remote_id())
    }

    #[must_use]
    pub fn from_iroh_endpoint_id(endpoint_id: iroh::EndpointId) -> Self {
        Self {
            endpoint_id: IrohEndpointId::from_bytes(*endpoint_id.as_bytes()),
        }
    }

    #[must_use]
    pub const fn endpoint_id(self) -> IrohEndpointId {
        self.endpoint_id
    }
}
