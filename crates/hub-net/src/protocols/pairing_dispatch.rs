use hub_core::{ids::IrohEndpointId, wire::PairingCarrierKind};
use iroh::protocol::AcceptError;

use crate::{
    AuthenticatedTransportPeer, HubConnection, HubProtocol, HubProtocolHandler, ProtocolLimits,
};

use super::{
    pairing::{PairingBootstrapService, handle_pairing_from_first, read_pairing_body},
    pairing_recovery::{PairingRecoveryService, handle_recovery_from_first},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PairingRoute {
    Existing,
    Recovery,
}

fn pairing_route(kind: PairingCarrierKind) -> PairingRoute {
    if kind == PairingCarrierKind::RECOVERY_REQUEST {
        PairingRoute::Recovery
    } else {
        PairingRoute::Existing
    }
}

/// Single `/hub/pairing/1` handler dispatching QR and authorized recovery.
#[derive(Debug)]
pub struct PairingCombinedHandler<P, R> {
    local_endpoint_id: IrohEndpointId,
    pairing_service: P,
    recovery_service: R,
    limits: ProtocolLimits,
}

/// Recovery-only `/hub/pairing/1` handler for an account runtime.
///
/// Register this or [`PairingCombinedHandler`], never both, for the pairing
/// ALPN.
#[derive(Debug)]
pub struct PairingRecoveryHandler<R> {
    local_endpoint_id: IrohEndpointId,
    recovery_service: R,
    limits: ProtocolLimits,
}

impl<R> PairingRecoveryHandler<R> {
    #[must_use]
    pub fn new(local_endpoint_id: iroh::EndpointId, recovery_service: R) -> Self {
        Self {
            local_endpoint_id: IrohEndpointId::from_bytes(*local_endpoint_id.as_bytes()),
            recovery_service,
            limits: ProtocolLimits::for_protocol(HubProtocol::Pairing),
        }
    }
}

impl<R: PairingRecoveryService> HubProtocolHandler for PairingRecoveryHandler<R> {
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        let exchange = async {
            let peer = AuthenticatedTransportPeer::from_connection(&connection);
            let mut stream = connection
                .accept_bi()
                .await
                .map_err(AcceptError::from_err)?;
            let first = read_pairing_body(&mut stream, self.limits)
                .await
                .map_err(AcceptError::from_err)?;
            if first.control_kind != PairingCarrierKind::RECOVERY_REQUEST {
                return Err(AcceptError::from_err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "pairing recovery requires recovery request",
                )));
            }
            handle_recovery_from_first(
                &connection,
                self.local_endpoint_id,
                peer,
                stream,
                first,
                &self.recovery_service,
                self.limits,
            )
            .await
            .map_err(AcceptError::from_err)
        };
        tokio::time::timeout(self.limits.connection_timeout, exchange)
            .await
            .map_err(|_| {
                AcceptError::from_err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "pairing exchange deadline elapsed",
                ))
            })?
    }
}

impl<P, R> PairingCombinedHandler<P, R> {
    #[must_use]
    pub fn new(
        local_endpoint_id: iroh::EndpointId,
        pairing_service: P,
        recovery_service: R,
    ) -> Self {
        Self {
            local_endpoint_id: IrohEndpointId::from_bytes(*local_endpoint_id.as_bytes()),
            pairing_service,
            recovery_service,
            limits: ProtocolLimits::for_protocol(HubProtocol::Pairing),
        }
    }
}

impl<P, R> HubProtocolHandler for PairingCombinedHandler<P, R>
where
    P: PairingBootstrapService,
    R: PairingRecoveryService,
{
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        let exchange = async {
            let peer = AuthenticatedTransportPeer::from_connection(&connection);
            let mut stream = connection
                .accept_bi()
                .await
                .map_err(AcceptError::from_err)?;
            let first = read_pairing_body(&mut stream, self.limits)
                .await
                .map_err(AcceptError::from_err)?;
            if pairing_route(first.control_kind) == PairingRoute::Recovery {
                handle_recovery_from_first(
                    &connection,
                    self.local_endpoint_id,
                    peer,
                    stream,
                    first,
                    &self.recovery_service,
                    self.limits,
                )
                .await
                .map_err(AcceptError::from_err)
            } else {
                handle_pairing_from_first(
                    &connection,
                    peer,
                    stream,
                    first,
                    &self.pairing_service,
                    self.limits,
                )
                .await
                .map_err(AcceptError::from_err)
            }
        };
        tokio::time::timeout(self.limits.connection_timeout, exchange)
            .await
            .map_err(|_| {
                AcceptError::from_err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "pairing exchange deadline elapsed",
                ))
            })?
    }
}

#[cfg(test)]
mod tests {
    use hub_core::wire::PairingCarrierKind;

    use super::{PairingRoute, pairing_route};

    #[test]
    fn one_pairing_handler_routes_only_recovery_request_to_recovery() {
        assert_eq!(
            pairing_route(PairingCarrierKind::RECOVERY_REQUEST),
            PairingRoute::Recovery
        );
        for kind in [
            PairingCarrierKind::PRE_AUTHORIZATION,
            PairingCarrierKind::CONFIRMATION,
            PairingCarrierKind::COMPLETION,
            PairingCarrierKind::AUTHORIZATION_REQUEST,
            PairingCarrierKind::AUTHORIZATION_PROPOSAL,
            PairingCarrierKind::BOOTSTRAP_ENVELOPE,
            PairingCarrierKind::ACCOUNT_GOVERNANCE_REQUEST,
            PairingCarrierKind::ACCOUNT_GOVERNANCE_PAGE,
            PairingCarrierKind::BOOTSTRAP_CONFIRMATION,
            PairingCarrierKind::RECOVERY_BOOTSTRAP,
            PairingCarrierKind::RECOVERY_INSTALLED,
        ] {
            assert_eq!(pairing_route(kind), PairingRoute::Existing);
        }
    }
}
