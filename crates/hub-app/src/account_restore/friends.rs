//! Friend-held public authority is discovered on route failures and one bounded startup audit.
use super::*;
use hub_core::{
    mailbox::MailboxOutcomeResponse,
    restore_locator::RecoveryHolderHint,
    wire::{MailboxOperation, MailboxOutcome, WireVersion},
};
use hub_net::{
    HubConnection, HubDialer, HubProtocol, HubProtocolHandler, IrohEndpoint, IrohEndpointAddr,
    MailboxPeer, MailboxProtocolHandler, MailboxProtocolRequest, MailboxProtocolResponse,
    MailboxProtocolService, MailboxProtocolServiceError, ProtocolAcceptError, ProtocolLimits,
    read_wire_body, write_wire_body,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    sync::{broadcast, mpsc},
    task::{JoinHandle, JoinSet},
};
use tokio_util::sync::CancellationToken;

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as u64)
}

pub(crate) fn route_hints(
    endpoint: &IrohEndpoint,
) -> (
    hub_core::manifest::DirectAddresses,
    hub_core::manifest::RelayUrls,
) {
    let addr = endpoint.addr();
    let mut ips = addr
        .ip_addrs()
        .map(|address| address.to_string())
        .collect::<Vec<_>>();
    ips.sort();
    ips.dedup();
    let mut relays = addr
        .relay_urls()
        .map(|url| url.to_string())
        .collect::<Vec<_>>();
    relays.sort();
    relays.dedup();
    (
        hub_core::manifest::DirectAddresses::new(
            ips.into_iter()
                .take(1)
                .filter_map(|address| hub_core::bounded::BoundedString::new(address).ok())
                .collect(),
        )
        .expect("one bounded hint"),
        hub_core::manifest::RelayUrls::new(
            relays
                .into_iter()
                .filter(|url| url.len() <= 192)
                .take(1)
                .filter_map(|url| hub_core::bounded::BoundedString::new(url).ok())
                .collect(),
        )
        .expect("one bounded relay"),
    )
}

pub(crate) struct FriendRecoveryHints {
    sender: broadcast::Sender<(AccountId, AccountId)>,
}
impl Default for FriendRecoveryHints {
    fn default() -> Self {
        let (sender, _) = broadcast::channel(64);
        Self { sender }
    }
}
impl crate::HubApp {
    pub(crate) fn signal_friend_recovery_probe(&self, local: AccountId, peer: AccountId) {
        let _ = self.friend_recovery_hints.sender.send((local, peer));
    }
}

pub(crate) struct FriendHistoryService {
    app: Arc<crate::HubApp>,
    local: AccountId,
    endpoint: IrohEndpointId,
}
impl std::fmt::Debug for FriendHistoryService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FriendHistoryService")
            .field("local", &self.local)
            .finish()
    }
}
impl MailboxProtocolService for FriendHistoryService {
    async fn handle(
        &self,
        peer: MailboxPeer,
        request: MailboxProtocolRequest,
    ) -> Result<MailboxProtocolResponse, MailboxProtocolServiceError> {
        let MailboxProtocolRequest::RecoveryRead {
            request_id,
            request,
        } = request
        else {
            return Err(MailboxProtocolServiceError::InvalidRequest);
        };
        let app = Arc::clone(&self.app);
        let local = self.local;
        let endpoint = self.endpoint;
        let claimant = peer.transport().endpoint_id();
        let limit = request.unsigned.limit;
        let history = tokio::task::spawn_blocking(move || {
            app.store()
                .prepare_peer_account_restore_history(local, &request, claimant, endpoint)
        })
        .await
        .map_err(|_| MailboxProtocolServiceError::Rejected("recovery worker stopped"))?
        .map_err(|_| MailboxProtocolServiceError::InvalidRequest)?;
        match history {
            Some(history) => MailboxProtocolResponse::from_recovery_history(
                history.snapshot().clone(),
                history.governance(),
                limit,
            ),
            None => Ok(MailboxProtocolResponse::Outcome {
                operation: MailboxOperation::RECOVERY_READ,
                request_id,
                response: MailboxOutcomeResponse {
                    version: WireVersion::new(),
                    outcome: MailboxOutcome::NOT_FOUND,
                },
            }),
        }
    }
}
pub(crate) fn history_handler(
    app: Arc<crate::HubApp>,
    local: AccountId,
    endpoint: IrohEndpointId,
) -> MailboxProtocolHandler<FriendHistoryService> {
    MailboxProtocolHandler::new_friend_recovery(FriendHistoryService {
        app,
        local,
        endpoint,
    })
}

#[derive(Clone, Debug)]
pub(crate) struct RendezvousHandler {
    pub(crate) account: AccountId,
    pub(crate) nonce: [u8; 32],
    pub(crate) candidates: mpsc::Sender<IrohEndpointAddr>,
}
impl HubProtocolHandler for RendezvousHandler {
    async fn accept(&self, connection: HubConnection) -> Result<(), ProtocolAcceptError> {
        let limits = ProtocolLimits::for_protocol(HubProtocol::RestoreRendezvous);
        let mut stream = connection.accept_bi().await.map_err(|_| {
            ProtocolAcceptError::from_err(std::io::Error::other("restore hint stream"))
        })?;
        let hint: RecoveryHolderHint = read_wire_body(stream.recv_mut(), limits.frame_read_timeout)
            .await
            .map_err(|_| {
                ProtocolAcceptError::from_err(std::io::Error::other("restore hint frame"))
            })?;
        hint.validate_at(now()).map_err(|_| {
            ProtocolAcceptError::from_err(std::io::Error::other("restore hint expired"))
        })?;
        if hint.recovered_account_id != self.account
            || hint.restore_nonce != self.nonce
            || hint.holder_endpoint_id.as_bytes() != connection.remote_id().as_bytes()
        {
            return Err(ProtocolAcceptError::from_err(std::io::Error::other(
                "restore hint binding",
            )));
        }
        stream
            .require_request_end(limits.frame_read_timeout)
            .await
            .map_err(|_| {
                ProtocolAcceptError::from_err(std::io::Error::other("restore hint end"))
            })?;
        let destination = hub_net::endpoint_addr_from_hints(
            hint.holder_endpoint_id,
            &hint.direct_addresses,
            &hint.relay_urls,
        )
        .map_err(|_| ProtocolAcceptError::from_err(std::io::Error::other("restore hint route")))?;
        let _ = self.candidates.try_send(destination);
        stream
            .finish_response(limits.frame_write_timeout)
            .await
            .map_err(|_| {
                ProtocolAcceptError::from_err(std::io::Error::other("restore hint finish"))
            })?;
        Ok(())
    }
}

pub(crate) struct FriendRecoveryDiscovery {
    cancel: CancellationToken,
    task: Option<JoinHandle<()>>,
}
impl FriendRecoveryDiscovery {
    pub(crate) fn spawn(
        app: &Arc<crate::HubApp>,
        endpoint: IrohEndpoint,
        local: AccountId,
    ) -> Self {
        let cancel = CancellationToken::new();
        let receiver = app.friend_recovery_hints.sender.subscribe();
        let weak = Arc::downgrade(app);
        let token = cancel.clone();
        let task = tokio::spawn(async move {
            let Ok(registry) = hub_net::short_code_registry::PkarrShortCodeRegistry::new(&endpoint)
            else {
                return;
            };
            let registry = Arc::new(registry);
            let mut receiver = receiver;
            let mut active = JoinSet::new();
            let mut active_peers = BTreeSet::new();
            let mut pending = BTreeMap::<AccountId, bool>::new();
            let mut cooldown = BTreeMap::<AccountId, u64>::new();
            let mut retry = BTreeSet::<(u64, AccountId)>::new();
            let mut attempts = BTreeMap::<AccountId, u32>::new();
            let mut audit = true;
            let mut cursor = None;
            loop {
                let Some(app) = weak.upgrade() else {
                    break;
                };
                if audit && pending.len() < 128 {
                    if let Some(projection) = app.network_route_changes.projection(local) {
                        let contacts = projection.checkpoint().snapshot.id_body.contacts.as_slice();
                        let start = cursor.map_or(0, |peer| {
                            contacts.partition_point(|contact| contact.peer_account <= peer)
                        });
                        for contact in contacts.iter().skip(start).take(8) {
                            cursor = Some(contact.peer_account);
                            if contact.state == hub_core::wire::ContactState::ACCEPTED {
                                pending.entry(contact.peer_account).or_insert(false);
                            }
                        }
                        if start + 8 >= contacts.len() {
                            audit = false;
                        }
                    } else {
                        audit = false;
                    }
                }
                while active.len() < 4 {
                    let Some((&peer, &recover)) = pending.first_key_value() else {
                        break;
                    };
                    pending.remove(&peer);
                    if active_peers.contains(&peer) {
                        pending.insert(peer, recover);
                        break;
                    }
                    if cooldown.get(&peer).is_some_and(|until| *until > now()) {
                        continue;
                    }
                    active_peers.insert(peer);
                    let registry = Arc::clone(&registry);
                    let endpoint = endpoint.clone();
                    active.spawn(async move{
                        let result: Result<bool, hub_net::short_code_registry::ShortCodeRegistryError> = async {
                            let Some(locator)=registry.resolve_restore_locator(peer,now()).await? else{return Ok(false);};
                            let destination=hub_net::endpoint_addr_from_hints(locator.claimant_endpoint_id,&locator.direct_addresses,&locator.relay_urls).map_err(|_|hub_net::short_code_registry::ShortCodeRegistryError::Corrupt)?;
                            let connection=HubDialer::new(HubProtocol::RestoreRendezvous).connect(&endpoint,destination).await.map_err(|_|hub_net::short_code_registry::ShortCodeRegistryError::Unreachable)?;
                            let mut stream=connection.open_bi().await.map_err(|_|hub_net::short_code_registry::ShortCodeRegistryError::Unreachable)?;
                            let (direct_addresses,relay_urls)=route_hints(&endpoint);
                            let hint=RecoveryHolderHint{version:WireVersion::new(),recovered_account_id:peer,restore_nonce:locator.nonce,holder_endpoint_id:IrohEndpointId::from_bytes(*endpoint.id().as_bytes()),expires_at_ms:locator.expires_at_ms,direct_addresses,relay_urls};
                            let limits=ProtocolLimits::for_protocol(HubProtocol::RestoreRendezvous);
                            write_wire_body(stream.send_mut(),&hint,limits.frame_write_timeout).await.map_err(|_|hub_net::short_code_registry::ShortCodeRegistryError::Unreachable)?;
                            stream.finish_request().map_err(|_|hub_net::short_code_registry::ShortCodeRegistryError::Unreachable)?;
                            stream.require_response_end(limits.frame_read_timeout).await.map_err(|_|hub_net::short_code_registry::ShortCodeRegistryError::Unreachable)?;
                            Ok(true)
                        }.await;
                        (peer,recover,result)
                    });
                }
                drop(app);
                let deadline = retry.first().map(|(at, _)| {
                    tokio::time::Instant::now() + Duration::from_millis(at.saturating_sub(now()))
                });
                tokio::select! {
                    _=token.cancelled()=>break,
                    event=receiver.recv()=>match event {
                        Ok((account,peer)) if account==local=>{if pending.len()<128{cooldown.remove(&peer);pending.insert(peer,true);}},
                        Err(broadcast::error::RecvError::Lagged(_))=>{audit=true;cursor=None;},Err(broadcast::error::RecvError::Closed)=>break,_=>{}
                    },
                    result=active.join_next(),if !active.is_empty()=>{if let Some(Ok((peer,recover,result)))=result{active_peers.remove(&peer);if cooldown.len()==256&&!cooldown.contains_key(&peer){if let Some((&old,_))=cooldown.first_key_value(){cooldown.remove(&old);attempts.remove(&old);retry.retain(|(_,peer)|*peer!=old);}}cooldown.insert(peer,now()+300_000);if result.is_err()&&recover{let count=attempts.entry(peer).or_default();*count=count.saturating_add(1);let at=now()+2_000_u64.saturating_mul(1<<count.saturating_sub(1).min(7)).min(300_000);retry.retain(|(_,candidate)|*candidate!=peer);retry.insert((at,peer));}}},
                    _=async{if let Some(deadline)=deadline{tokio::time::sleep_until(deadline).await;}else{std::future::pending::<()>().await;}},if deadline.is_some()=>{if let Some((_,peer))=retry.pop_first(){cooldown.remove(&peer);if pending.len()<128{pending.insert(peer,true);}}},
                    _=tokio::task::yield_now(),if audit&&pending.len()<128=>{}
                }
                if cooldown.len() > 256 {
                    let expired = cooldown
                        .iter()
                        .filter(|(_, until)| **until <= now())
                        .map(|(peer, _)| *peer)
                        .take(128)
                        .collect::<Vec<_>>();
                    for peer in expired {
                        cooldown.remove(&peer);
                        attempts.remove(&peer);
                    }
                }
            }
            active.abort_all();
            while active.join_next().await.is_some() {}
        });
        Self {
            cancel,
            task: Some(task),
        }
    }
    pub(crate) async fn shutdown(mut self) {
        self.cancel.cancel();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}
impl Drop for FriendRecoveryDiscovery {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}
