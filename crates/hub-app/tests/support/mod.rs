use hub_net::{
    AuthenticatedTransportPeer, EndpointConfig, EndpointMode, HubConnection, HubDialer,
    HubProtocol, HubProtocolHandler, HubRouterBuilder, IrohEndpoint,
};
use iroh::{SecretKey, protocol::Router};

#[derive(Debug)]
struct AcceptConnection;

impl HubProtocolHandler for AcceptConnection {
    async fn accept(&self, _connection: HubConnection) -> Result<(), iroh::protocol::AcceptError> {
        Ok(())
    }
}

pub struct LiveAuthenticatedPeer {
    peer: AuthenticatedTransportPeer,
    _connection: HubConnection,
    _client: IrohEndpoint,
    _router: Router,
}

impl LiveAuthenticatedPeer {
    #[must_use]
    pub fn peer(&self) -> AuthenticatedTransportPeer {
        self.peer
    }
}

pub async fn live_authenticated_peer(server_secret: SecretKey) -> LiveAuthenticatedPeer {
    let server = EndpointConfig::new(server_secret, EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let router = HubRouterBuilder::new(server)
        .accept_handler(HubProtocol::Pairing, AcceptConnection)
        .unwrap()
        .spawn()
        .unwrap();
    let client = EndpointConfig::new(SecretKey::from_bytes(&[250; 32]), EndpointMode::LocalOnly)
        .bind()
        .await
        .unwrap();
    let connection = HubDialer::new(HubProtocol::Pairing)
        .connect(&client, router.endpoint().addr())
        .await
        .unwrap();
    LiveAuthenticatedPeer {
        peer: AuthenticatedTransportPeer::from_connection(&connection),
        _connection: connection,
        _client: client,
        _router: router,
    }
}
