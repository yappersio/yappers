//! R-PAIR-4: the inbound protocol services that hold the account's manifest,
//! behind cells the running server swaps when a sibling is paired, revoked
//! or recovered, so the router, its endpoint and every live session keep
//! running through the change.

use std::{
    fmt,
    sync::{Arc, RwLock},
};

use hub_core::{
    device_catalog::{CatalogPage, CatalogRequest},
    friend::FriendPacketBody,
    manifest_authority::{ManifestAuthorityCarrier, ManifestAuthorityPage},
    peer_governance_exchange::{PeerGovernancePage, PeerGovernanceRequest},
    sender_authority::FinalizedArtifactAuthorityEvidence,
};
use hub_crypto::DeviceKeyBundle;
use hub_net::{
    AuthenticatedTransportPeer, DeviceCatalogService, DeviceCatalogServiceError, FriendControlBody,
    FriendPacketService, FriendPacketServiceError, FriendRequestService, FriendRequestServiceError,
    PeerGovernanceService, PeerGovernanceServiceError, PreparedFriendReceipt,
};

use crate::{
    CurrentManifestAuthority, DeviceCatalogIngress, FriendPacketIngress, FriendRequestIngress,
    HubApp, PeerGovernanceIngress,
};

use super::AccountProtocolServerError;

/// One inbound service, replaced whole: a request runs to its end on the
/// service it started on, and the next one reads the replacement.
pub(super) struct Swappable<S> {
    current: Arc<RwLock<Arc<S>>>,
}

impl<S> Clone for Swappable<S> {
    fn clone(&self) -> Self {
        Self {
            current: Arc::clone(&self.current),
        }
    }
}

impl<S> Swappable<S> {
    fn new(service: S) -> Self {
        Self {
            current: Arc::new(RwLock::new(Arc::new(service))),
        }
    }

    fn current(&self) -> Arc<S> {
        Arc::clone(
            &self
                .current
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }

    fn replace(&self, service: S) {
        *self
            .current
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::new(service);
    }
}

impl<S: fmt::Debug> fmt::Debug for Swappable<S> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("Swappable")
            .field(&self.current())
            .finish()
    }
}

impl<S: FriendRequestService> FriendRequestService for Swappable<S> {
    fn stage_request(
        &self,
        peer: AuthenticatedTransportPeer,
        body: hub_core::friend::FriendRequestBody,
    ) -> impl Future<Output = Result<(), FriendRequestServiceError>> + Send {
        let service = self.current();
        async move { service.stage_request(peer, body).await }
    }
    fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendControlBody,
        authority: FinalizedArtifactAuthorityEvidence,
    ) -> impl Future<Output = Result<PreparedFriendReceipt, FriendRequestServiceError>> + Send {
        let service = self.current();
        async move { service.handle(peer, body, authority).await }
    }
}

impl<S: FriendPacketService> FriendPacketService for Swappable<S> {
    fn handle_typing(
        &self,
        peer: AuthenticatedTransportPeer,
        body: hub_core::dm_typing::DmTypingNotice,
    ) -> impl Future<Output = Result<(), FriendPacketServiceError>> + Send {
        let service = self.current();
        async move { service.handle_typing(peer, body).await }
    }
    fn admit_live_notice(
        &self,
        peer: AuthenticatedTransportPeer,
        kind: hub_net::LiveNoticeKind,
    ) -> bool {
        self.current().admit_live_notice(peer, kind)
    }
    fn handle_poke(
        &self,
        peer: AuthenticatedTransportPeer,
        body: hub_core::dm_poke::DmPokeNotice,
    ) -> impl Future<Output = Result<(), FriendPacketServiceError>> + Send {
        let service = self.current();
        async move { service.handle_poke(peer, body).await }
    }
    fn handle_app_realtime(
        &self,
        peer: AuthenticatedTransportPeer,
        frame: hub_core::webxdc_realtime::DmAppRealtimeFrame,
    ) -> impl Future<Output = Result<(), FriendPacketServiceError>> + Send {
        let service = self.current();
        async move { service.handle_app_realtime(peer, frame).await }
    }
    fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        body: FriendPacketBody,
        authority: FinalizedArtifactAuthorityEvidence,
    ) -> impl Future<Output = Result<PreparedFriendReceipt, FriendPacketServiceError>> + Send {
        let service = self.current();
        async move { service.handle(peer, body, authority).await }
    }
}

impl<S: DeviceCatalogService> DeviceCatalogService for Swappable<S> {
    fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        request: CatalogRequest,
        manifest_authority: ManifestAuthorityCarrier,
        authority_pages: Vec<ManifestAuthorityPage>,
    ) -> impl Future<Output = Result<Vec<CatalogPage>, DeviceCatalogServiceError>> + Send {
        let service = self.current();
        async move {
            service
                .handle(peer, request, manifest_authority, authority_pages)
                .await
        }
    }

    fn contact_profile_cards(
        &self,
        request: &CatalogRequest,
        known: &hub_core::device_catalog::CatalogProfileRevisions,
    ) -> impl Future<
        Output = Vec<hub_core::bounded::BoundedBytes<{ hub_core::limits::PROFILE_CARD_BYTES }>>,
    > + Send {
        let service = self.current();
        let (request, known) = (request.clone(), known.clone());
        async move { service.contact_profile_cards(&request, &known).await }
    }
}

impl<S: PeerGovernanceService> PeerGovernanceService for Swappable<S> {
    fn handle(
        &self,
        peer: AuthenticatedTransportPeer,
        request: PeerGovernanceRequest,
        manifest_authority: ManifestAuthorityCarrier,
        authority_pages: Vec<ManifestAuthorityPage>,
    ) -> impl Future<Output = Result<Vec<PeerGovernancePage>, PeerGovernanceServiceError>> + Send
    {
        let service = self.current();
        async move {
            service
                .handle(peer, request, manifest_authority, authority_pages)
                .await
        }
    }
}

/// The account's inbound services that hold its manifest.
pub(super) struct AuthorityIngress {
    pub(super) friend_request: Swappable<FriendRequestIngress>,
    pub(super) friend_packet: Swappable<FriendPacketIngress>,
    pub(super) catalog: Swappable<DeviceCatalogIngress>,
    pub(super) peer_governance: Swappable<PeerGovernanceIngress>,
}

/// The services of one authority, built before any is installed.
pub(super) struct AuthorityIngressServices {
    friend_request: FriendRequestIngress,
    friend_packet: FriendPacketIngress,
    catalog: DeviceCatalogIngress,
    peer_governance: PeerGovernanceIngress,
}

impl AuthorityIngressServices {
    /// Builds every service for `authority`, refusing it as a whole when
    /// `device` is not one of its active devices.
    pub(super) fn build(
        app: &Arc<HubApp>,
        device: &Arc<DeviceKeyBundle>,
        authority: &CurrentManifestAuthority,
    ) -> Result<Self, AccountProtocolServerError> {
        Ok(Self {
            friend_request: FriendRequestIngress::new_with_authority(
                Arc::clone(app),
                Arc::clone(device),
                authority.clone(),
            )?,
            friend_packet: FriendPacketIngress::new_with_authority(
                Arc::clone(app),
                Arc::clone(device),
                authority.clone(),
            )?,
            catalog: DeviceCatalogIngress::new_with_manifest(
                Arc::clone(app),
                Arc::clone(device),
                authority.manifest().clone(),
            )?,
            peer_governance: PeerGovernanceIngress::new_with_manifest(
                Arc::clone(app),
                Arc::clone(device),
                authority.manifest().clone(),
            )?,
        })
    }

    pub(super) fn into_ingress(self) -> AuthorityIngress {
        AuthorityIngress {
            friend_request: Swappable::new(self.friend_request),
            friend_packet: Swappable::new(self.friend_packet),
            catalog: Swappable::new(self.catalog),
            peer_governance: Swappable::new(self.peer_governance),
        }
    }
}

impl AuthorityIngress {
    /// Installs `services` in place of the running ones, all of them.
    pub(super) fn replace(&self, services: AuthorityIngressServices) {
        self.friend_request.replace(services.friend_request);
        self.friend_packet.replace(services.friend_packet);
        self.catalog.replace(services.catalog);
        self.peer_governance.replace(services.peer_governance);
    }
}
