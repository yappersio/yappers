use hub_core::{ids::IrohEndpointId, wire::PairingCarrierKind};
use iroh::protocol::AcceptError;

use crate::{
    AuthenticatedTransportPeer, HubConnection, HubProtocol, HubProtocolHandler,
    PairingPreAuthorizationResources, ProtocolLimits,
};

use super::{
    pairing::{
        PairingBootstrapService, PairingInvitationService, PairingServiceError,
        accept_pairing_stream, account_governance_exchange_timeout, first_frame_timeout,
        handle_invitation_offer, handle_pairing_from_first, pairing_exchange_timeout,
        read_pairing_body,
    },
    pairing_recovery::{PairingRecoveryService, handle_recovery_from_first},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PairingRoute {
    Existing,
    Recovery,
    Invitation,
}

fn pairing_route(kind: PairingCarrierKind) -> PairingRoute {
    match kind {
        PairingCarrierKind::RECOVERY_REQUEST => PairingRoute::Recovery,
        PairingCarrierKind::INVITATION_OFFER => PairingRoute::Invitation,
        _ => PairingRoute::Existing,
    }
}

/// Single `/hub/pairing/1` handler dispatching QR and authorized recovery.
#[derive(Debug)]
pub struct PairingCombinedHandler<P, R> {
    local_endpoint_id: IrohEndpointId,
    pairing_service: P,
    recovery_service: R,
    limits: ProtocolLimits,
    pre_authorization_resources: PairingPreAuthorizationResources,
}

/// `/hub/pairing/1` handler for an account runtime: recovery and invitation X0.
///
/// Register this or [`PairingCombinedHandler`], never both, for the pairing
/// ALPN.
#[derive(Debug)]
pub struct PairingAccountHandler<R, I> {
    local_endpoint_id: IrohEndpointId,
    recovery_service: R,
    invitation_service: I,
    limits: ProtocolLimits,
}

impl<R, I> PairingAccountHandler<R, I> {
    #[must_use]
    pub fn new(
        local_endpoint_id: iroh::EndpointId,
        recovery_service: R,
        invitation_service: I,
    ) -> Self {
        Self {
            local_endpoint_id: IrohEndpointId::from_bytes(*local_endpoint_id.as_bytes()),
            recovery_service,
            invitation_service,
            limits: ProtocolLimits::for_protocol(HubProtocol::Pairing),
        }
    }
}

impl<R, I> HubProtocolHandler for PairingAccountHandler<R, I>
where
    R: PairingRecoveryService,
    I: PairingInvitationService,
{
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        crate::connection_observer::tag_unverified_endpoint_purpose(
            connection.remote_id(),
            crate::connection_observer::ConnectionPurpose::pairing(),
        );
        let peer = AuthenticatedTransportPeer::from_connection(&connection);
        let (stream, first) = tokio::time::timeout(first_frame_timeout(self.limits), async {
            let mut stream = connection
                .accept_bi()
                .await
                .map_err(AcceptError::from_err)?;
            let first = read_pairing_body(&mut stream, self.limits)
                .await
                .map_err(AcceptError::from_err)?;
            Ok::<_, AcceptError>((stream, first))
        })
        .await
        .map_err(|_| pairing_timeout_error())??;
        match pairing_route(first.control_kind) {
            PairingRoute::Recovery => tokio::time::timeout(
                account_governance_exchange_timeout(),
                handle_recovery_from_first(
                    &connection,
                    self.local_endpoint_id,
                    peer,
                    stream,
                    first,
                    &self.recovery_service,
                    self.limits,
                ),
            )
            .await
            .map_err(|_| pairing_timeout_error())?
            .map_err(AcceptError::from_err),
            PairingRoute::Invitation => {
                let result = tokio::time::timeout(
                    pairing_exchange_timeout(&first, self.limits),
                    handle_invitation_offer(
                        peer,
                        stream,
                        first,
                        &self.invitation_service,
                        self.limits,
                    ),
                )
                .await
                .map_err(|_| pairing_timeout_error())?;
                match result {
                    Ok(()) => Ok(()),
                    Err(PairingServiceError::InvitationEnded) => {
                        connection.close(
                            super::pairing::PAIRING_INVITATION_ENDED_CLOSE_CODE.into(),
                            b"pairing invitation ended",
                        );
                        Ok(())
                    }
                    Err(error) => Err(AcceptError::from_err(error)),
                }
            }
            PairingRoute::Existing => Err(AcceptError::from_err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "the account pairing handler serves recovery and invitation offers only",
            ))),
        }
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
            pre_authorization_resources: PairingPreAuthorizationResources::default(),
        }
    }

    #[must_use]
    pub fn with_pre_authorization_resources(
        mut self,
        resources: PairingPreAuthorizationResources,
    ) -> Self {
        self.pre_authorization_resources = resources;
        self
    }
}

impl<P, R> HubProtocolHandler for PairingCombinedHandler<P, R>
where
    P: PairingBootstrapService,
    R: PairingRecoveryService,
{
    async fn accept(&self, connection: HubConnection) -> Result<(), AcceptError> {
        crate::connection_observer::tag_unverified_endpoint_purpose(
            connection.remote_id(),
            crate::connection_observer::ConnectionPurpose::pairing(),
        );
        let peer = AuthenticatedTransportPeer::from_connection(&connection);
        // 0.0.3 review A5: the first stream and its first frame within the handshake allowance
        // and one frame's read time, as `PairingAccountHandler` does, not the 120 s connection
        // limit: a silent stranger holds a pairing slot no longer.
        let (stream, first) = tokio::time::timeout(first_frame_timeout(self.limits), async {
            let mut stream = accept_pairing_stream(&connection, peer, &self.pairing_service)
                .await
                .map_err(AcceptError::from_err)?;
            let first = read_pairing_body(&mut stream, self.limits)
                .await
                .map_err(AcceptError::from_err)?;
            Ok::<_, AcceptError>((stream, first))
        })
        .await
        .map_err(|_| {
            AcceptError::from_err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "pairing exchange deadline elapsed",
            ))
        })??;
        if pairing_route(first.control_kind) == PairingRoute::Recovery {
            return tokio::time::timeout(
                account_governance_exchange_timeout(),
                handle_recovery_from_first(
                    &connection,
                    self.local_endpoint_id,
                    peer,
                    stream,
                    first,
                    &self.recovery_service,
                    self.limits,
                ),
            )
            .await
            .map_err(|_| pairing_timeout_error())?
            .map_err(AcceptError::from_err);
        }
        let result = tokio::time::timeout(
            pairing_exchange_timeout(&first, self.limits),
            handle_pairing_from_first(
                &connection,
                peer,
                stream,
                first,
                &self.pairing_service,
                &self.pre_authorization_resources,
                self.limits,
            ),
        )
        .await
        .map_err(|_| {
            AcceptError::from_err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "pairing exchange deadline elapsed",
            ))
        })?;
        match result {
            Ok(()) => Ok(()),
            Err(PairingServiceError::SessionFinished) => {
                connection.close(
                    super::pairing::PAIRING_SESSION_FINISHED_CLOSE_CODE.into(),
                    b"pairing session already finished",
                );
                Ok(())
            }
            Err(PairingServiceError::ComparisonEnded) => {
                connection.close(
                    super::pairing::PAIRING_COMPARISON_ENDED_CLOSE_CODE.into(),
                    b"pairing comparison ended",
                );
                Ok(())
            }
            Err(error) => Err(AcceptError::from_err(error)),
        }
    }
}

fn pairing_timeout_error() -> AcceptError {
    AcceptError::from_err(std::io::Error::new(
        std::io::ErrorKind::TimedOut,
        "pairing exchange deadline elapsed",
    ))
}

#[cfg(test)]
mod tests {
    use hub_core::wire::PairingCarrierKind;

    use super::{PairingRoute, pairing_route};

    #[test]
    fn account_handler_routes_recovery_and_invitation_and_refuses_the_rest() {
        assert_eq!(
            pairing_route(PairingCarrierKind::RECOVERY_REQUEST),
            PairingRoute::Recovery
        );
        assert_eq!(
            pairing_route(PairingCarrierKind::INVITATION_OFFER),
            PairingRoute::Invitation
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
            PairingCarrierKind::COMPARISON_COMMIT,
            PairingCarrierKind::COMPARISON_REVEAL,
            PairingCarrierKind::COMPARISON_CONFIRM,
            PairingCarrierKind::COMPARISON_PENDING,
            PairingCarrierKind::INVITATION_ACCEPTED,
        ] {
            assert_eq!(pairing_route(kind), PairingRoute::Existing);
        }
    }
}
