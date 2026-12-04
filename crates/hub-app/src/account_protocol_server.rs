use std::{
    fmt,
    sync::{Arc, Mutex},
};

#[cfg(test)]
use std::collections::BTreeMap;

use hub_core::{
    ALPN_ROOM_SCOPED_PREVIEW, ALPN_ROOM_SCOPED_SESSION,
    ids::{AccountId, IrohEndpointId, ManifestId},
};
use hub_net::{
    AuthenticatedTransportPeer, BotAddHandler, BotAddService, BotAddServiceError,
    DeviceCatalogHandler, EndpointMode, FriendPacketHandler, FriendRequestHandler, HubProtocol,
    HubRouter, HubRouterBuilder, IrohEndpoint, IrohEndpointAddr, IrohScopedAcceptHandler,
    ManifestRefreshHandler, PairingAccountHandler, PeerGovernanceHandler, RelayChoice, ScopedLink,
    live_audio::LiveAudioProtocolHandler,
    voice_link::{IrohVoiceLinkAcceptHandler, IrohVoiceLinkDialer},
};
use hub_store::LocalIdentity;
use tokio::sync::mpsc;

use crate::{
    AccountContentRuntimeConfig, AudioSessionResponderAuthService, ContentServePolicyRuntime,
    CurrentManifestAuthority, DeviceCatalogError, DmCallNetwork, FriendIngressError,
    FriendPacketIngressError, HubApp, IncomingAudioSessions, LocalDeviceBindError,
    LocalDeviceRouteEnvelopeError, LocalDeviceUnlockError, LocalHubCardError,
    ManifestRefreshIngress, ManifestRefreshRoute, PairingInvitationIngress,
    PairingInvitationRegistry, PairingRecoveryIngress, PairingRuntimeError, PeerGovernanceError,
    account_recovery::{AccountRecoveryContext, AccountRecoveryHandler},
    incoming_audio_responder,
    sync::{DeviceSyncHandler, DeviceSyncRuntimeConfig},
};

mod authority_ingress;

use authority_ingress::{AuthorityIngress, AuthorityIngressServices};

/// The `/hub/bot-add/1` service: the running bot host answers; an account
/// with none answers that it is unavailable.
struct BotAddProtocolService {
    app: Arc<HubApp>,
}

impl std::fmt::Debug for BotAddProtocolService {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("BotAddProtocolService")
    }
}

impl BotAddProtocolService {
    fn is_for_this_account(&self, bot: AccountId) -> bool {
        self.app
            .store()
            .local_identity()
            .ok()
            .flatten()
            .is_some_and(|identity| identity.account_id() == bot)
    }
}

impl BotAddService for BotAddProtocolService {
    fn preview(
        &self,
        _peer: AuthenticatedTransportPeer,
        request: hub_core::bot_add::BotAddPreviewRequest,
    ) -> impl std::future::Future<
        Output = Result<hub_core::bot_add::BotAddPreviewResponse, BotAddServiceError>,
    > + Send {
        let app = Arc::clone(&self.app);
        let for_this = self.is_for_this_account(request.bot);
        async move {
            if !for_this {
                return Err(BotAddServiceError::Unavailable);
            }
            app.request_bot_add_preview(request)
                .await
                .ok_or(BotAddServiceError::Unavailable)
        }
    }

    fn add(
        &self,
        _peer: AuthenticatedTransportPeer,
        source: Option<std::net::IpAddr>,
        request: hub_core::bot_add::BotAddRequest,
    ) -> impl std::future::Future<
        Output = Result<hub_core::bot_add::BotAddResponse, BotAddServiceError>,
    > + Send {
        let app = Arc::clone(&self.app);
        let for_this = self.is_for_this_account(request.unsigned.bot);
        async move {
            if !for_this {
                return Err(BotAddServiceError::Unavailable);
            }
            Ok(app.request_bot_add(request, source).await)
        }
    }
}

/// Which inbound protocols one account endpoint installs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountProtocolProfile {
    /// The open account: every account protocol.
    Full,
    /// An inactive account's light runtime: the DM, call and mailbox protocols only.
    /// Space, voice, backup, device-sync and history-share are declined at once.
    Light,
    /// Multi-account Seeder: an inactive account that also serves. Everything the light profile
    /// serves, plus device sync, history share, backups, the Space session and preview ALPNs and
    /// the blob protocol; voice links stay declined (no calls while not in use).
    Seeder,
}

impl AccountProtocolProfile {
    /// Whether this profile installs `protocol`.
    #[must_use]
    pub const fn serves(self, protocol: HubProtocol) -> bool {
        match self {
            Self::Full | Self::Seeder => true,
            Self::Light => !matches!(
                protocol,
                HubProtocol::DeviceSync | HubProtocol::DmHistoryShare | HubProtocol::AccountBackup
            ),
        }
    }

    /// Whether this profile accepts the raw Space session and preview ALPNs.
    #[must_use]
    pub const fn serves_space_sessions(self) -> bool {
        matches!(self, Self::Full | Self::Seeder)
    }

    /// Whether this profile accepts the voice-link ALPN.
    #[must_use]
    pub const fn serves_voice_links(self) -> bool {
        matches!(self, Self::Full)
    }

    /// Whether the router closes every protocol this profile leaves out at once, instead of
    /// refusing it in the handshake.
    const fn declines_unserved(self) -> bool {
        !matches!(self, Self::Full)
    }
}

/// Owns one unlocked account device endpoint and its configured inbound account ALPNs.
///
/// The account network runtime supplies the saved [`RelayChoice`]. Standalone
/// starts without an explicit choice use the default relays.
pub struct AccountProtocolServer {
    app: Arc<HubApp>,
    identity: LocalIdentity,
    authority_manifest_id: ManifestId,
    /// R-PAIR-4: the inbound services holding the account's manifest, which
    /// [`Self::apply_authority`] replaces while the router runs on.
    ingress: AuthorityIngress,
    device: Arc<hub_crypto::DeviceKeyBundle>,
    /// #79: the one live `hubjoin:` code and its terminal set.
    invitation_registry: Arc<PairingInvitationRegistry>,
    incoming_audio: Mutex<Option<IncomingAudioSessions>>,
    // ADR 0055 plan slice S11c: the production router's own accept side for
    // the scoped room session ALPN, registered below via `accept_raw` next
    // to every other protocol. Every accepted link is forwarded here rather
    // than driven inline, so a separate, later-started runtime
    // (`crate::scoped_room::ScopedRoomSessionRuntime`, from
    // `crate::account_network_runtime`) can take the receiver and drive
    // `scoped_session_accept`/the join exchange itself; taken at most once,
    // the same "take" shape `incoming_audio` right above already uses.
    scoped_room_inbound: Mutex<Option<mpsc::Receiver<Arc<dyn ScopedLink>>>>,
    router: HubRouter,
    recovery: Option<AccountRecoveryContext>,
    friend_recovery: Option<crate::account_restore::friends::FriendRecoveryDiscovery>,
    /// #32: the trusted-friend backup search of a device restored from the words, while open.
    restore_search: Option<crate::account_restore::backup_search::RestoreBackupSearch>,
    /// Rank 35, path 3: keeps the account's Space directory on the DHT, on a device that holds
    /// the root's derived recovery material.
    sibling_locator: Option<crate::account_restore::sibling_locator::SiblingLocatorPublisher>,
    /// DM calls ring out from the router's endpoint until this is dropped
    /// (`crate::dm_call`): first thing at shutdown, so no clone of the
    /// endpoint outlives it and the next start binds the same port.
    dm_call_network: DmCallNetwork,
    /// The number the router's voice link transport is attached under
    /// (`crate::scoped_room::attach_voice_link_transport`), detached at
    /// shutdown for the same reason as `dm_call_network`.
    voice_link_transport: Option<u64>,
    /// The profile this server was started with, for the handler-set test.
    #[cfg(all(test, windows))]
    profile: AccountProtocolProfile,
    dm_typing: crate::dm_typing::DmTypingRuntime,
    dm_poke: crate::dm_poke::DmPokeRuntime,
}

impl AccountProtocolServer {
    pub async fn start(
        app: Arc<HubApp>,
        mode: EndpointMode,
    ) -> Result<Self, AccountProtocolServerError> {
        Ok(Self::start_inner(
            app,
            mode,
            &RelayChoice::Default,
            None,
            AccountProtocolProfile::Full,
        )
        .await?
        .0)
    }

    /// The full account server with the account's saved relay choice.
    pub async fn start_with_relays(
        app: Arc<HubApp>,
        mode: EndpointMode,
        relays: &RelayChoice,
    ) -> Result<Self, AccountProtocolServerError> {
        Ok(
            Self::start_inner(app, mode, relays, None, AccountProtocolProfile::Full)
                .await?
                .0,
        )
    }

    /// Starts the endpoint and router an inactive account's light runtime needs: the DM, call
    /// and mailbox protocols only. Space, voice, backup, device-sync and history-share are
    /// declined at once, so their links never queue inside this server.
    pub async fn start_light(
        app: Arc<HubApp>,
        mode: EndpointMode,
        relays: &RelayChoice,
    ) -> Result<Self, AccountProtocolServerError> {
        Ok(
            Self::start_inner(app, mode, relays, None, AccountProtocolProfile::Light)
                .await?
                .0,
        )
    }

    pub(crate) async fn start_with_content(
        app: Arc<HubApp>,
        mode: EndpointMode,
        relays: &RelayChoice,

        content: &AccountContentRuntimeConfig,
    ) -> Result<(Self, ContentServePolicyRuntime), AccountProtocolServerError> {
        Self::start_content_profile(app, mode, relays, content, AccountProtocolProfile::Full).await
    }

    /// Multi-account Seeder: the endpoint, router and content serving of an inactive account
    /// that serves ([`AccountProtocolProfile::Seeder`]). `app` must already be serving-only
    /// ([`HubApp::serving_only`]) and `content` carry the shared seeder budget; anything else is
    /// refused before anything binds.
    pub(crate) async fn start_seeder(
        app: Arc<HubApp>,
        mode: EndpointMode,
        relays: &RelayChoice,
        content: &AccountContentRuntimeConfig,
    ) -> Result<(Self, ContentServePolicyRuntime), AccountProtocolServerError> {
        if !app.serving_only() || content.seeder_budget().is_none() {
            return Err(AccountProtocolServerError::SeederNeedsServingOnly);
        }
        Self::start_content_profile(app, mode, relays, content, AccountProtocolProfile::Seeder)
            .await
    }

    async fn start_content_profile(
        app: Arc<HubApp>,
        mode: EndpointMode,
        relays: &RelayChoice,
        content: &AccountContentRuntimeConfig,
        profile: AccountProtocolProfile,
    ) -> Result<(Self, ContentServePolicyRuntime), AccountProtocolServerError> {
        let (server, runtime) =
            Self::start_inner(app, mode, relays, Some(content), profile).await?;
        let Some(runtime) = runtime else {
            server.shutdown().await?;
            return Err(AccountProtocolServerError::ContentRuntimeUnavailable);
        };
        Ok((server, runtime))
    }

    /// The services the device vault's derived recovery material (SEC-2) runs, each in its own
    /// failure scope: the account recovery service's context (`None`, logged, when this device
    /// cannot offer recovery; `load_context` is [`AccountRecoveryContext::load`] outside tests),
    /// the restore rendezvous grants due this session and the open backup search's secrets. A
    /// recovery context that fails to load never turns the grants or the search off. Grants are
    /// signed with the root the app password already opened, or else, off a local-only network,
    /// with a keystore-sealed root opened for them alone while one is due
    /// ([`Self::keystore_root_grants`]).
    async fn load_recovery_context(
        app: &Arc<HubApp>,
        account_id: AccountId,
        recovery: Option<&hub_crypto::DeviceRecoveryMaterial>,
        mode: EndpointMode,
        load_context: impl FnOnce(
            &HubApp,
            hub_crypto::AccountRecoveryMaterial,
        ) -> Result<
            AccountRecoveryContext,
            crate::account_recovery::AccountRecoveryError,
        >,
    ) -> Result<
        (
            Option<AccountRecoveryContext>,
            Option<crate::account_restore::friends::GrantIssuer>,
            Option<Arc<hub_crypto::RestoreRendezvousSecrets>>,
        ),
        AccountProtocolServerError,
    > {
        let recovery = recovery.ok_or(AccountProtocolServerError::RecoveryMaterialMissing)?;
        if recovery.account_id() != account_id {
            return Err(AccountProtocolServerError::RecoveryRootMismatch);
        }
        app.signal_mailbox_work(account_id);
        let material = recovery.recovery_material();
        let grants = match app
            .app_password_open_root(account_id)
            .map_err(AccountProtocolServerError::AppPassword)?
        {
            Some(root) => {
                let grants =
                    crate::account_restore::friends::GrantIssuer::prepare(app, account_id, &root);
                root.lock();
                grants
            }
            // A local-only network hands no grant out (no friend recovery runs there), so it
            // opens no root for them.
            None if mode == EndpointMode::LocalOnly => None,
            None => Self::keystore_root_grants(app, account_id, recovery).await,
        };
        // #32: the open backup search's locator secrets, never the root itself.
        let search = app
            .store()
            .local_identity()
            .ok()
            .flatten()
            .filter(|identity| {
                app.restore_backup_search_open(*identity)
                    || app
                        .account_restore_status()
                        .ok()
                        .flatten()
                        .is_some_and(|status| status.phase != crate::AccountRestorePhase::Ready)
            })
            .map(|_| Arc::new(recovery.restore_rendezvous()));
        let context = match load_context(app, material) {
            Ok(context) => Some(context),
            Err(error) => {
                tracing::warn!(
                    ?error,
                    "account network: the account recovery service is off on this device"
                );
                None
            }
        };
        Ok((context, grants, search))
    }

    /// The grants due on a device whose root the OS keystore seals (no app password), signed
    /// with the root opened for them alone: a friend accepted since the last root operation
    /// would otherwise never get one on a passwordless device. Nothing is opened when no grant
    /// is due, for a password-sealed root (its password entry signs them) or for an inactive
    /// account's serving-only runtime, which authors nothing.
    pub(crate) async fn keystore_root_grants(
        app: &Arc<HubApp>,
        account_id: AccountId,
        recovery: &hub_crypto::DeviceRecoveryMaterial,
    ) -> Option<crate::account_restore::friends::GrantIssuer> {
        if app.serving_only() {
            return None;
        }
        let locator_key = recovery.restore_rendezvous().locator_key();
        if !crate::account_restore::friends::GrantIssuer::due(app, account_id, locator_key) {
            return None;
        }
        let key = hub_store::VaultKey::new(account_id, hub_crypto::VaultRecordKind::Root);
        if app.store().vault().load(key).ok()?.protector_kind()
            == hub_crypto::VaultProtectorKind::PasswordArgon2id
        {
            return None;
        }
        let root = app
            .store()
            .vault()
            .unlock_root_platform_user(key)
            .await
            .inspect_err(|error| {
                tracing::debug!(
                    ?error,
                    "account network: the restore grants wait for the root"
                );
            })
            .ok()?;
        let grants = crate::account_restore::friends::GrantIssuer::prepare(app, account_id, &root);
        root.lock();
        grants
    }

    async fn start_inner(
        app: Arc<HubApp>,
        mode: EndpointMode,
        relays: &RelayChoice,
        content: Option<&AccountContentRuntimeConfig>,
        profile: AccountProtocolProfile,
    ) -> Result<(Self, Option<ContentServePolicyRuntime>), AccountProtocolServerError> {
        let spaces = profile.serves_space_sessions();
        let voice_links = profile.serves_voice_links();
        let unlocked = app.unlock_local_device_platform_user().await?;
        let recovery_material = unlocked.vault().recovery_material().cloned();
        run_protocol_bind_hook(&app, unlocked.identity().account_id())?;
        let node = unlocked.bind_account_runtime(&app, mode, relays).await?;
        macro_rules! try_with_node_shutdown {
            ($result:expr) => {
                match $result {
                    Ok(value) => value,
                    Err(error) => {
                        node.shutdown().await;
                        return Err(error.into());
                    }
                }
            };
        }
        // Direct capability-authenticated recovery also works on local-only
        // endpoints. Discovery remains separately disabled in LocalOnly mode.
        let (recovery, restore_grants, search_secrets) =
            if app.has_local_root(node.identity().account_id())? {
                // The recovery service is optional: a device that cannot offer it still runs
                // every other protocol.
                match Self::load_recovery_context(
                    &app,
                    node.identity().account_id(),
                    recovery_material.as_ref(),
                    mode,
                    AccountRecoveryContext::load,
                )
                .await
                {
                    Ok(services) => services,
                    // Without the vault's recovery material (or with another account's) none of
                    // the three can run.
                    Err(error) => {
                        tracing::warn!(
                            ?error,
                            "account network: the recovery material is unavailable on this device"
                        );
                        (None, None, None)
                    }
                }
            } else {
                (None, None, None)
            };
        let now_ms = try_with_node_shutdown!(system_now_ms());
        // Live card/route installation belongs to account networking even when
        // mailbox setup is pending or no service catalog is configured.
        let prepared_card = Some(try_with_node_shutdown!(
            node.prepare_local_hub_card(&app, now_ms)
        ));
        let identity = node.identity();
        let authority =
            try_with_node_shutdown!(app.current_manifest_authority(identity.account_id()));
        let authority_manifest_id = authority.manifest().manifest_id;
        let device = node.shared_signing_device();
        let dm_typing = try_with_node_shutdown!(crate::dm_typing::DmTypingRuntime::spawn(
            &app,
            identity,
            &device,
            node.endpoint().clone()
        ));
        let dm_poke = try_with_node_shutdown!(crate::dm_poke::DmPokeRuntime::spawn(
            &app,
            identity,
            &device,
            node.endpoint().clone()
        ));
        let ingress =
            try_with_node_shutdown!(AuthorityIngressServices::build(&app, &device, &authority))
                .into_ingress();
        let endpoint_id = node.endpoint().id();
        let local_endpoint_id = IrohEndpointId::from_bytes(*endpoint_id.as_bytes());
        if local_endpoint_id != identity.iroh_endpoint_id() {
            node.shutdown().await;
            return Err(AccountProtocolServerError::EndpointIdentityMismatch);
        }
        let pairing_recovery = PairingRecoveryIngress::new(
            Arc::clone(&app),
            Arc::clone(&device),
            node.endpoint().clone(),
        );
        let (audio_responder, incoming_audio) =
            incoming_audio_responder(AudioSessionResponderAuthService::new(
                Arc::clone(&app),
                identity.account_id(),
                Arc::clone(&device),
            ));
        // ADR 0055 plan slice S11c: built here (not inside the router
        // builder closure below) so `scoped_room_receiver` survives to be
        // stored on `Self`, exactly why `incoming_audio` above is also
        // split from its own handler at this same point.
        let (scoped_room_handler, scoped_room_receiver) = if spaces {
            let (handler, receiver) = IrohScopedAcceptHandler::channel();
            (Some(handler), Some(receiver))
        } else {
            (None, None)
        };
        // Test round 1, T8: Space join previews get their own ALPN beside
        // the session; the app answers them once the router runs.
        let (join_preview_handler, join_preview_receiver) = if spaces {
            let (handler, receiver) = IrohScopedAcceptHandler::channel();
            (Some(handler), Some(receiver))
        } else {
            (None, None)
        };
        // Plan slice V5b: voice links get their own ALPN on the same router;
        // the app's voice links drain the receiver once the router runs.
        // BE-01: the router admits each link into the device's capacity
        // before anything is done for it.
        let (voice_link_handler, voice_link_receiver) = if voice_links {
            let (handler, receiver) =
                IrohVoiceLinkAcceptHandler::channel(crate::scoped_room::voice_link_capacity(&app));
            (Some(handler), Some(receiver))
        } else {
            (None, None)
        };
        let manifest_refresh_route = prepared_card.map(|prepared| {
            let card = prepared.card();
            ManifestRefreshRoute::new(card.unsigned.rotation_epoch)
        });
        let (_, _, endpoint) = node.into_runtime_parts();
        let invitation_registry = Arc::new(PairingInvitationRegistry::new(
            mode,
            IrohEndpointId::from_bytes(*endpoint.id().as_bytes()),
        ));
        let invitation_ingress = PairingInvitationIngress::new(Arc::clone(&invitation_registry));
        let shutdown_endpoint = endpoint.clone();
        let voice_link_dialer = voice_links.then(|| IrohVoiceLinkDialer::new(endpoint.clone()));
        let builder = (|| -> Result<HubRouterBuilder, hub_net::HubRouterBuildError> {
            let mut builder = HubRouterBuilder::new(endpoint.clone())
                // R-NET-1: the account's devices, contacts and Space members
                // keep a handshake budget strangers cannot use up.
                .with_known_peers(app.known_peer_endpoints())
                .accept_handler(
                    HubProtocol::FriendRecovery,
                    crate::account_restore::friends::history_handler(
                        Arc::clone(&app),
                        identity.account_id(),
                        local_endpoint_id,
                    ),
                )?
                .accept_handler(
                    HubProtocol::Pairing,
                    PairingAccountHandler::new(endpoint_id, pairing_recovery, invitation_ingress),
                )?
                .accept_handler(
                    HubProtocol::FriendRequest,
                    FriendRequestHandler::new(ingress.friend_request.clone()),
                )?
                .accept_handler(
                    HubProtocol::FriendPacket,
                    FriendPacketHandler::new(ingress.friend_packet.clone()),
                )?
                .accept_handler(
                    HubProtocol::DeviceCatalog,
                    DeviceCatalogHandler::new(ingress.catalog.clone()),
                )?
                .accept_handler(
                    HubProtocol::DmHistory,
                    crate::dm_history::DmHistoryHandler::new(
                        Arc::clone(&app),
                        identity,
                        Arc::clone(&device),
                        crate::dm_history::DmHistorySessionConfig::production(),
                    ),
                )?
                .accept_handler(
                    HubProtocol::PeerGovernance,
                    PeerGovernanceHandler::new(ingress.peer_governance.clone()),
                )?
                .accept_handler(
                    HubProtocol::LiveAudio,
                    LiveAudioProtocolHandler::new(identity.iroh_endpoint_id(), audio_responder),
                )?
                .accept_handler(
                    HubProtocol::ProfilePhoto,
                    crate::profile_photo::ProfilePhotoHandler::new(
                        Arc::clone(&app),
                        identity.account_id(),
                        identity.iroh_endpoint_id(),
                    ),
                )?
                .accept_handler(
                    HubProtocol::StickerPack,
                    crate::sticker_pack_net::StickerPackHandler::new(Arc::clone(&app)),
                )?
                .accept_handler(
                    HubProtocol::BotAdd,
                    BotAddHandler::new(BotAddProtocolService {
                        app: Arc::clone(&app),
                    }),
                )?;
            if profile.serves(HubProtocol::DeviceSync) {
                builder = builder.accept_handler(
                    HubProtocol::DeviceSync,
                    DeviceSyncHandler::new(
                        Arc::clone(&app),
                        Arc::clone(&device),
                        DeviceSyncRuntimeConfig::production(),
                    )
                    .with_local_diagnostics(identity.account_id()),
                )?;
            }
            if profile.serves(HubProtocol::DmHistoryShare) {
                builder = builder.accept_handler(
                    HubProtocol::DmHistoryShare,
                    crate::dm_history_share::DmHistoryShareHandler::new(
                        Arc::clone(&app),
                        identity,
                        Arc::clone(&device),
                    ),
                )?;
            }
            if profile.serves(HubProtocol::AccountBackup) {
                builder = builder.accept_handler(
                    HubProtocol::AccountBackup,
                    crate::account_backup_buddies::BackupBuddyHandler::new(
                        Arc::clone(&app),
                        identity.account_id(),
                        identity.iroh_endpoint_id(),
                        Arc::clone(&device),
                    ),
                )?;
            }
            // ADR 0055 plan slice S11c: the scoped room session
            // transport has no `HubProtocol` variant -- it carries its
            // own connection/session-level admission already (S11a's
            // handshake, S27's inbound fan-out cap) and needs the
            // bare Iroh connection `accept_raw` hands its handler,
            // never a resource-bounded `HubConnection`.
            if let Some(handler) = scoped_room_handler {
                builder = builder.accept_raw(ALPN_ROOM_SCOPED_SESSION, handler)?;
            }
            if let Some(handler) = join_preview_handler {
                builder = builder.accept_raw(ALPN_ROOM_SCOPED_PREVIEW, handler)?;
            }
            if let Some(handler) = voice_link_handler {
                builder = builder.accept_voice_link(handler)?;
            }
            if profile.declines_unserved() {
                // A dialer of a protocol this profile leaves out is closed at
                // once as not served now, never queued inside this server.
                builder = builder.decline_unserved_protocols();
            }
            Ok(builder)
        })();
        let mut builder = match builder {
            Ok(builder) => builder,
            Err(error) => {
                shutdown_endpoint.close().await;
                return Err(error.into());
            }
        };
        if let Some(recovery) = recovery.clone() {
            builder = match builder.accept_handler(
                HubProtocol::AccountRecoveryPaged,
                AccountRecoveryHandler::new(Arc::clone(&app), recovery.clone()),
            ) {
                Ok(builder) => builder,
                Err(error) => {
                    shutdown_endpoint.close().await;
                    return Err(error.into());
                }
            };
        }
        let restore_search = search_secrets.and_then(|secrets| {
            crate::account_restore::backup_search::PreparedRestoreBackupSearch::new(
                identity, secrets,
            )
        });
        if let Some(search) = restore_search.as_ref() {
            builder = match builder.accept_handler(HubProtocol::RestoreRendezvous, search.handler())
            {
                Ok(builder) => builder,
                Err(error) => {
                    shutdown_endpoint.close().await;
                    return Err(error.into());
                }
            };
        }
        if let Some(route) = manifest_refresh_route {
            builder = match builder.accept_handler(
                HubProtocol::ManifestRefresh,
                ManifestRefreshHandler::new(ManifestRefreshIngress::new(
                    Arc::clone(&app),
                    Arc::clone(&device),
                    route,
                )),
            ) {
                Ok(builder) => builder,
                Err(error) => {
                    shutdown_endpoint.close().await;
                    return Err(error.into());
                }
            };
        }
        let content_runtime = content.map(|content| {
            ContentServePolicyRuntime::spawn_with_seeder(
                Arc::clone(&app),
                identity.account_id(),
                Arc::clone(&device),
                identity.iroh_endpoint_id(),
                content.blobs().clone(),
                content.signals(),
                content.seeder_budget(),
            )
        });
        if let (Some(content), Some(runtime)) = (content, content_runtime.as_ref()) {
            let blobs = content
                .blobs()
                .protocol_with_managed_admission(runtime.events());
            // A seeder's endpoint has a relay client of its own: its relayed blobs are paced
            // apart from the open account's.
            let blobs = if profile == AccountProtocolProfile::Seeder {
                blobs.with_relay_budget(hub_net::RelayBudget::new())
            } else {
                blobs
            };
            builder = match builder.accept_blob_protocol(blobs) {
                Ok(builder) => builder,
                Err(error) => {
                    if let Some(runtime) = content_runtime {
                        runtime.shutdown().await;
                    }
                    shutdown_endpoint.close().await;
                    return Err(error.into());
                }
            };
        }
        let router = match builder.spawn() {
            Ok(router) => router,
            Err(error) => {
                if let Some(runtime) = content_runtime {
                    runtime.shutdown().await;
                }
                shutdown_endpoint.close().await;
                return Err(error.into());
            }
        };
        // Drained for as long as the router lives; the shutdown forgets this
        // dialer before the router ends. A light server installs neither.
        let voice_link_transport = match (voice_link_dialer, voice_link_receiver) {
            (Some(dialer), Some(receiver)) => Some(
                crate::scoped_room::attach_voice_link_transport(&app, Arc::new(dialer), receiver),
            ),
            _ => None,
        };
        if let Some(receiver) = join_preview_receiver {
            crate::scoped_room::attach_join_preview_server(&app, receiver);
        }
        // DM calls (`docs/design/dm-calls.md`) ring out from this endpoint
        // and find a callee device by its endpoint id, as voice links do;
        // their rings arrive through the live-audio responder above.
        let dm_call_network = app.dm_calls().attach_network(
            router.endpoint().clone(),
            identity.account_id(),
            Arc::clone(&device),
            Arc::new(|endpoint_id: IrohEndpointId| {
                hub_net::endpoint_addr_from_id(endpoint_id).ok()
            }),
        );
        let friend_recovery = (mode != EndpointMode::LocalOnly).then(|| {
            crate::account_restore::friends::FriendRecoveryDiscovery::spawn(
                &app,
                endpoint.clone(),
                mode,
                identity.account_id(),
                Arc::clone(&device),
                restore_grants,
            )
        });
        let restore_search = restore_search.map(|search| {
            search.spawn(&app, endpoint.clone(), mode, identity, Arc::clone(&device))
        });
        let sibling_locator = recovery_material
            .as_ref()
            .filter(|material| material.account_id() == identity.account_id())
            .zip(crate::account_restore::friends::locator_registry(
                &app, &endpoint, mode,
            ))
            .map(|(material, registry)| {
                crate::account_restore::sibling_locator::SiblingLocatorPublisher::spawn(
                    &app,
                    registry,
                    material.restore_rendezvous().sibling_locator_keys(),
                    endpoint.clone(),
                )
            });
        Ok((
            Self {
                app,
                identity,
                authority_manifest_id,
                ingress,
                device,
                invitation_registry,
                incoming_audio: Mutex::new(Some(incoming_audio)),
                scoped_room_inbound: Mutex::new(scoped_room_receiver),
                router,
                recovery,
                friend_recovery,
                restore_search,
                sibling_locator,
                dm_call_network,
                voice_link_transport,
                #[cfg(all(test, windows))]
                profile,
                dm_typing,
                dm_poke,
            },
            content_runtime,
        ))
    }

    #[must_use]
    pub const fn identity(&self) -> LocalIdentity {
        self.identity
    }

    /// The profile this server selected; the handler-set test asserts it.
    #[cfg(all(test, windows))]
    pub(crate) const fn profile(&self) -> AccountProtocolProfile {
        self.profile
    }

    #[must_use]
    pub(crate) fn invitation_registry(&self) -> Arc<PairingInvitationRegistry> {
        Arc::clone(&self.invitation_registry)
    }

    #[must_use]
    pub fn endpoint(&self) -> &IrohEndpoint {
        self.router.endpoint()
    }

    #[must_use]
    pub(crate) fn transport_is_active(&self) -> bool {
        !self.router.is_shutdown() && !self.router.endpoint().is_closed()
    }

    #[must_use]
    pub fn endpoint_addr(&self) -> IrohEndpointAddr {
        self.router.endpoint().addr()
    }

    pub(crate) fn signing_device(&self) -> Arc<hub_crypto::DeviceKeyBundle> {
        Arc::clone(&self.device)
    }

    pub(crate) fn recovery_context(&self) -> Option<AccountRecoveryContext> {
        self.recovery.clone()
    }

    #[must_use]
    pub fn shared_signing_device(&self) -> Arc<hub_crypto::DeviceKeyBundle> {
        Arc::clone(&self.device)
    }

    pub(crate) const fn authority_manifest_id(&self) -> ManifestId {
        self.authority_manifest_id
    }

    /// R-PAIR-4: carries the account's current `authority` -- a sibling
    /// paired, revoked or recovered -- into every inbound service that holds
    /// the manifest, all of them or none, while the router, its endpoint and
    /// every session run on. Refused with nothing replaced when this device
    /// is not one of the authority's active devices with the keys it runs
    /// with. The local HubCard is prepared for the authority first, as a
    /// start prepares it, so whatever reads the card next -- a pairing
    /// bootstrap, a friend invite -- finds it naming the current manifest.
    pub(crate) fn apply_authority(
        &mut self,
        authority: &CurrentManifestAuthority,
    ) -> Result<(), AccountProtocolServerError> {
        let services = AuthorityIngressServices::build(&self.app, &self.device, authority)?;
        let now_ms = system_now_ms()?;
        let minimum_selection_expires_at_ms = now_ms
            .checked_add(1)
            .ok_or(AccountProtocolServerError::ClockOverflow)?;
        self.app
            .refresh_local_hub_card_route_through_for_active_device(
                self.identity,
                self.router.endpoint(),
                &self.device,
                now_ms,
                minimum_selection_expires_at_ms,
            )?;
        self.ingress.replace(services);
        self.authority_manifest_id = authority.manifest().manifest_id;
        Ok(())
    }

    pub fn take_incoming_audio_sessions(
        &self,
    ) -> Result<Option<IncomingAudioSessions>, AccountProtocolServerError> {
        self.incoming_audio
            .lock()
            .map(|mut incoming| incoming.take())
            .map_err(|_| AccountProtocolServerError::IncomingAudioState)
    }

    /// Hands out the receiver every inbound scoped room session link
    /// (accepted on the production router next to every other protocol) is
    /// forwarded to, for `crate::account_network_runtime` to hand to a
    /// freshly spawned `ScopedRoomSessionRuntime`. `None` once already
    /// taken. Never taking it is not a build failure, but the receiver
    /// then stays alive inside this server, so a bounded backlog waits for
    /// its consumer and further links are closed with BUSY
    /// (see `IrohScopedAcceptHandler::channel`); production always
    /// takes it in `AccountNetworkRuntime::start_backgrounds`.
    pub(crate) fn take_scoped_room_inbound_sessions(
        &self,
    ) -> Option<mpsc::Receiver<Arc<dyn ScopedLink>>> {
        self.scoped_room_inbound
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }

    pub(crate) fn dm_typing_sender(&self) -> crate::DmTypingSender {
        self.dm_typing.sender()
    }
    pub(crate) fn dm_poke_sender(&self) -> crate::DmPokeSender {
        self.dm_poke.sender()
    }
    pub(crate) fn cancel_dm_typing(&self) {
        self.dm_typing.cancel();
        self.dm_poke.cancel();
    }
    pub async fn send_dm_typing(
        &self,
        peer: hub_core::ids::AccountId,
        active: bool,
    ) -> Result<crate::DmTypingSendOutcome, crate::DmTypingError> {
        self.dm_typing.sender().send(peer, active).await
    }
    pub async fn send_dm_poke(
        &self,
        peer: hub_core::ids::AccountId,
    ) -> Result<crate::DmPokeSendOutcome, crate::DmPokeError> {
        self.dm_poke.sender().send(peer).await
    }
    pub async fn shutdown(self) -> Result<(), AccountProtocolServerError> {
        self.invitation_registry.cancel_all();
        self.dm_typing.shutdown().await;
        self.dm_poke.shutdown().await;
        if let Some(discovery) = self.friend_recovery {
            discovery.shutdown().await;
        }
        if let Some(search) = self.restore_search {
            search.shutdown().await;
        }
        if let Some(publisher) = self.sibling_locator {
            publisher.shutdown().await;
        }
        // The call in progress ends while the network still carries it, and
        // DM calls and voice links let go of the endpoint before it closes.
        drop(self.dm_call_network);
        if let Some(transport) = self.voice_link_transport {
            crate::scoped_room::detach_voice_link_transport(&self.app, transport);
        }
        let endpoint_id = self.router.endpoint().id();
        self.app.mailbox_resources.close_from(endpoint_id);
        let stopped = self.router.shutdown().await;
        // A connection holds its endpoint's sockets for as long as it is
        // held: the friend-packet connections this endpoint pooled, closed
        // with it, go now, so the next start binds the same port.
        self.app.friend_packet_connections.close_from(endpoint_id);
        stopped.map_err(|_| AccountProtocolServerError::RouterShutdown)
    }
}

impl fmt::Debug for AccountProtocolServer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AccountProtocolServer")
            .field("identity", &self.identity)
            .field("endpoint_id", &self.router.endpoint().id())
            .finish_non_exhaustive()
    }
}

fn system_now_ms() -> Result<u64, AccountProtocolServerError> {
    use hub_core::time::{ClockError, unix_now_ms};
    unix_now_ms().map_err(|ClockError::Overflow| AccountProtocolServerError::ClockOverflow)
}

#[derive(Debug, thiserror::Error)]
pub enum AccountProtocolServerError {
    /// The requested optional content worker was not constructed.
    #[error("requested content runtime is unavailable")]
    ContentRuntimeUnavailable,
    /// Multi-account Seeder: a seeder server starts only for a serving-only app, within the
    /// shared seeder budget.
    #[error("a seeder server needs a serving-only app and the seeder budget")]
    SeederNeedsServingOnly,
    #[error(transparent)]
    DmTyping(#[from] crate::DmTypingError),
    #[error(transparent)]
    DmPoke(#[from] crate::DmPokeError),
    #[error("account network runtime failed to shut down")]
    RouterShutdown,
    #[error("bound endpoint does not match local identity")]
    EndpointIdentityMismatch,
    #[error("incoming live-audio session state is unavailable")]
    IncomingAudioState,
    #[error("recovery root identity does not match local account")]
    RecoveryRootMismatch,
    #[error("the device vault holds no recovery material for this account")]
    RecoveryMaterialMissing,
    #[error("system clock is unavailable")]
    ClockUnavailable,
    #[error("system clock exceeds the supported range")]
    ClockOverflow,
    #[cfg(test)]
    #[error("protocol bind failed by test hook")]
    TestBindFailure,
    #[error(transparent)]
    DeviceUnlock(#[from] LocalDeviceUnlockError),
    #[error(transparent)]
    AppPassword(#[from] crate::AppPasswordError),
    #[error(transparent)]
    VaultAccess(#[from] hub_store::VaultAccessError),
    #[error(transparent)]
    Store(#[from] hub_store::StoreError),
    #[error(transparent)]
    Crypto(#[from] hub_crypto::CryptoError),
    #[error(transparent)]
    AccountRecovery(Box<crate::account_recovery::AccountRecoveryError>),
    #[error(transparent)]
    DeviceBind(#[from] LocalDeviceBindError),
    #[error(transparent)]
    DeviceRouteEnvelope(#[from] LocalDeviceRouteEnvelopeError),
    #[error(transparent)]
    PairingRuntime(#[from] PairingRuntimeError),
    #[error(transparent)]
    ManifestAuthority(#[from] crate::ManifestAuthorityError),
    #[error(transparent)]
    LocalHubCard(#[from] LocalHubCardError),
    #[error(transparent)]
    FriendRequest(Box<FriendIngressError>),
    #[error(transparent)]
    FriendPacket(Box<FriendPacketIngressError>),
    #[error(transparent)]
    Catalog(Box<DeviceCatalogError>),
    #[error(transparent)]
    PeerGovernance(#[from] PeerGovernanceError),
    #[error(transparent)]
    RouterBuild(#[from] hub_net::HubRouterBuildError),
}

#[cfg(test)]
type ProtocolBindHook = Box<dyn FnOnce(&HubApp) -> bool + Send + 'static>;

#[cfg(test)]
static PROTOCOL_BIND_HOOKS: std::sync::OnceLock<Mutex<BTreeMap<AccountId, ProtocolBindHook>>> =
    std::sync::OnceLock::new();

#[cfg(all(test, windows))]
pub(crate) fn set_protocol_bind_hook(account_id: AccountId, hook: ProtocolBindHook) {
    PROTOCOL_BIND_HOOKS
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .expect("protocol bind test hook lock")
        .insert(account_id, hook);
}

#[cfg(all(test, windows))]
pub(crate) fn clear_protocol_bind_hook(account_id: AccountId) {
    if let Some(hooks) = PROTOCOL_BIND_HOOKS.get() {
        hooks
            .lock()
            .expect("protocol bind test hook lock")
            .remove(&account_id);
    }
}

#[cfg(test)]
pub(crate) fn process_state_hooks() -> usize {
    PROTOCOL_BIND_HOOKS.get().map_or(0, |hooks| {
        hooks.lock().expect("protocol bind test hook lock").len()
    })
}

#[cfg(test)]
fn run_protocol_bind_hook(
    app: &HubApp,
    account_id: AccountId,
) -> Result<(), AccountProtocolServerError> {
    let hook = PROTOCOL_BIND_HOOKS
        .get_or_init(|| Mutex::new(BTreeMap::new()))
        .lock()
        .expect("protocol bind test hook lock")
        .remove(&account_id);
    if hook.is_none_or(|hook| hook(app)) {
        Ok(())
    } else {
        Err(AccountProtocolServerError::TestBindFailure)
    }
}

impl From<FriendIngressError> for AccountProtocolServerError {
    fn from(error: FriendIngressError) -> Self {
        Self::FriendRequest(Box::new(error))
    }
}

impl From<crate::account_recovery::AccountRecoveryError> for AccountProtocolServerError {
    fn from(error: crate::account_recovery::AccountRecoveryError) -> Self {
        Self::AccountRecovery(Box::new(error))
    }
}

impl From<FriendPacketIngressError> for AccountProtocolServerError {
    fn from(error: FriendPacketIngressError) -> Self {
        Self::FriendPacket(Box::new(error))
    }
}

impl From<DeviceCatalogError> for AccountProtocolServerError {
    fn from(error: DeviceCatalogError) -> Self {
        Self::Catalog(Box::new(error))
    }
}

#[cfg(not(test))]
fn run_protocol_bind_hook(
    _app: &HubApp,
    _account_id: AccountId,
) -> Result<(), AccountProtocolServerError> {
    Ok(())
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    use std::{
        sync::Arc,
        time::{Duration, SystemTime},
    };

    use hub_net::HubProtocol;
    #[cfg(windows)]
    use hub_net::{EndpointMode, IrohScopedDialer, ScopedDialer};
    #[cfg(windows)]
    use tokio::time::timeout;

    use super::AccountProtocolProfile;
    #[cfg(windows)]
    use super::AccountProtocolServer;
    #[cfg(windows)]
    use crate::{
        HubApp, InitialVaultProtector,
        scoped_room::{
            scoped_session_accept, scoped_session_initiate,
            test_support::space_scope_operations_for_tests,
        },
    };

    /// A recovery context that fails to load turns only the recovery service off: the call
    /// still succeeds, and the restore grants and the backup search scopes come out as they do
    /// when the context loads.
    #[tokio::test]
    async fn a_failed_recovery_context_leaves_grants_and_the_backup_search_on() {
        const MNEMONIC: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
        let directory = tempfile::tempdir().unwrap();
        let app = std::sync::Arc::new(crate::HubApp::open(Some(directory.path())).unwrap());
        app.short_codes().use_registry(std::sync::Arc::new(
            hub_net::short_code_registry::MemoryShortCodeRegistry::default(),
        ));
        let identity = app
            .create_seeded_password_account_fixture(
                MNEMONIC,
                &hub_crypto::VaultPassword::new("scope test password"),
            )
            .account()
            .identity();
        let recovery = hub_crypto::DeviceRecoveryMaterial::derive_from_mnemonic(
            &hub_crypto::AccountMnemonic::import(MNEMONIC).unwrap(),
        )
        .unwrap();
        let mode = hub_net::EndpointMode::LocalOnly;
        let (loaded, loaded_grants, loaded_search) =
            super::AccountProtocolServer::load_recovery_context(
                &app,
                identity.account_id(),
                Some(&recovery),
                mode,
                crate::account_recovery::AccountRecoveryContext::load,
            )
            .await
            .unwrap();
        assert!(loaded.is_some());
        let (failed, failed_grants, failed_search) =
            super::AccountProtocolServer::load_recovery_context(
                &app,
                identity.account_id(),
                Some(&recovery),
                mode,
                |_, _| {
                    Err(crate::account_recovery::AccountRecoveryError::LocalAuthorizationUnavailable)
                },
            )
            .await
            .expect("a failed recovery context is not a failure of the other services");
        assert!(failed.is_none());
        assert_eq!(failed_grants.is_some(), loaded_grants.is_some());
        assert_eq!(failed_search.is_some(), loaded_search.is_some());
        // Missing material is still the one failure all three share.
        assert!(
            super::AccountProtocolServer::load_recovery_context(
                &app,
                identity.account_id(),
                None,
                mode,
                crate::account_recovery::AccountRecoveryContext::load,
            )
            .await
            .is_err()
        );
    }

    /// M2: a light server installs only the DM, call and mailbox protocols. Space,
    /// voice, backup, device-sync and history-share are not in its handler set and
    /// are declined at once instead of queueing a link for a consumer that never runs.
    #[test]
    fn a_light_server_serves_only_dm_call_and_mailbox_protocols() {
        let light = AccountProtocolProfile::Light;
        let full = AccountProtocolProfile::Full;
        for protocol in [
            HubProtocol::DeviceSync,
            HubProtocol::DmHistoryShare,
            HubProtocol::AccountBackup,
        ] {
            assert!(full.serves(protocol), "the full server serves {protocol:?}");
            assert!(
                !light.serves(protocol),
                "the light server must not serve {protocol:?}"
            );
        }
        for protocol in [
            HubProtocol::FriendPacket,
            HubProtocol::DmHistory,
            HubProtocol::LiveAudio,
            HubProtocol::ManifestRefresh,
            HubProtocol::ProfilePhoto,
        ] {
            assert!(
                light.serves(protocol),
                "the light server serves {protocol:?}"
            );
        }
        assert!(!light.serves_space_sessions());
        assert!(!light.serves_voice_links());
        assert!(full.serves_space_sessions());
        assert!(full.serves_voice_links());
    }

    /// Multi-account Seeder: a seeder serves everything a light server serves, plus device
    /// sync, history share, backups and the Space session/preview ALPNs; voice links stay
    /// declined, and the router closes them at once.
    #[test]
    fn a_seeder_server_serves_spaces_and_files_but_no_voice_links() {
        let seeder = AccountProtocolProfile::Seeder;
        for protocol in hub_net::HubProtocol::ALL {
            assert!(seeder.serves(protocol), "the seeder serves {protocol:?}");
        }
        assert!(seeder.serves_space_sessions());
        assert!(!seeder.serves_voice_links());
        assert!(seeder.declines_unserved());
        assert!(AccountProtocolProfile::Light.declines_unserved());
        assert!(!AccountProtocolProfile::Full.declines_unserved());
    }

    /// Multi-account Seeder: a seeder server is refused for an app that may still author.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_seeder_server_needs_a_serving_only_app() {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        app.create_account(InitialVaultProtector::WindowsUser)
            .unwrap();
        let (_signals, signals) = tokio::sync::watch::channel(crate::ContentResourceSignals {
            network: crate::ContentResourceCondition::Allowed,
            battery: crate::ContentResourceCondition::Allowed,
        });
        let blobs_dir = tempfile::tempdir().unwrap();
        let blobs = hub_net::FilesystemBlobStore::load(blobs_dir.path())
            .await
            .unwrap();
        let budget = Arc::new(crate::SeederBudget::new(signals.clone()));
        let content = crate::AccountContentRuntimeConfig::new(blobs.clone(), signals)
            .with_seeder_budget(budget);
        let refused = AccountProtocolServer::start_seeder(
            Arc::clone(&app),
            EndpointMode::LocalOnly,
            &hub_net::RelayChoice::Default,
            &content,
        )
        .await;
        assert!(matches!(
            refused,
            Err(crate::AccountProtocolServerError::SeederNeedsServingOnly)
        ));
        app.set_serving_only();
        let (server, runtime) = AccountProtocolServer::start_seeder(
            app,
            EndpointMode::LocalOnly,
            &hub_net::RelayChoice::Default,
            &content,
        )
        .await
        .unwrap();
        assert_eq!(server.profile(), AccountProtocolProfile::Seeder);
        runtime.shutdown().await;
        server.shutdown().await.unwrap();
        blobs.shutdown().await.unwrap();
    }

    /// The light constructor selects the light profile; the full constructor keeps
    /// every handler.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_light_server_selects_the_light_profile() {
        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        app.create_account(InitialVaultProtector::WindowsUser)
            .unwrap();
        let server = AccountProtocolServer::start_light(
            app,
            EndpointMode::LocalOnly,
            &hub_net::RelayChoice::Default,
        )
        .await
        .unwrap();
        assert_eq!(
            server.profile(),
            AccountProtocolProfile::Light,
            "the light runtime must not start the full account server"
        );
        assert!(!server.profile().serves(HubProtocol::DeviceSync));
        server.shutdown().await.unwrap();
    }

    /// ADR 0055 plan slice S11c: proves the scoped room session ALPN is
    /// registered on the *shared* production router (via `accept_raw`, next
    /// to every other protocol above) and that an inbound link handed off
    /// through `take_scoped_room_inbound_sessions` can complete a real S11a
    /// handshake -- the one piece of S11c that cannot be exercised over
    /// `hub_net::MemoryNetwork` (see `scoped_room::session_runtime_tests`
    /// for everything else, entirely in memory). The client side is a bare
    /// `LocalDeviceNode` (no second `AccountProtocolServer`), driving
    /// `scoped_session_initiate` directly, exactly
    /// `scoped_room::session_tests`'s own in-memory tests do over
    /// `MemoryNetwork`; only the transport underneath is real here.
    #[cfg(windows)]
    #[tokio::test]
    async fn scoped_alpn_accepts_a_local_only_session() {
        let server_dir = tempfile::tempdir().unwrap();
        let server_app = Arc::new(HubApp::open(Some(server_dir.path())).unwrap());
        server_app
            .create_account(InitialVaultProtector::WindowsUser)
            .unwrap();
        let server = AccountProtocolServer::start(Arc::clone(&server_app), EndpointMode::LocalOnly)
            .await
            .unwrap();
        let server_device = server.shared_signing_device();

        let client_dir = tempfile::tempdir().unwrap();
        let client_app = Arc::new(HubApp::open(Some(client_dir.path())).unwrap());
        client_app
            .create_account(InitialVaultProtector::WindowsUser)
            .unwrap();
        let client_unlocked = client_app
            .unlock_local_device_platform_user()
            .await
            .unwrap();
        let client_node = client_unlocked.bind(EndpointMode::LocalOnly).await.unwrap();
        let client_device = client_node.shared_signing_device();

        let now_ms = u64::try_from(
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_millis(),
        )
        .unwrap();
        let space = server_app
            .scoped_rooms()
            .create_space(&server_device, "S11c LocalOnly", now_ms)
            .expect("create space");
        let room_id = space.room_id;
        // Bootstrap cross-account trust directly, exactly
        // `scoped_room::session_tests`'s own handshake tests do: the
        // handshake under test is what this slice actually proves, not the
        // S8-S11 authority exchange this registration substitutes for.
        client_app.scoped_rooms().register_account_authority(
            server_app
                .scoped_rooms()
                .local_account_authority(room_id)
                .expect("server local authority"),
        );
        server_app.scoped_rooms().register_account_authority(
            client_app
                .scoped_rooms()
                .local_account_authority(room_id)
                .expect("client local authority"),
        );
        // Give the client (the dialing/initiating side) *real* membership --
        // invite, import, accept, and the server importing that acceptance
        // back -- exactly `scoped_room::session_runtime_tests::join_space`'s
        // own sequence, so the server's own `classify_visibility` (owner
        // decision 19) admits the dial as `Member`, not `Unauthorized`: a
        // registered authority alone (above) is only enough to verify a
        // handshake proof, never membership itself.
        let client_account_id = client_node.identity().account_id();
        let ticket = server_app
            .scoped_rooms()
            .invite(&server_device, room_id, client_account_id, now_ms)
            .expect("invite client");
        let space_ops = space_scope_operations_for_tests(server_app.store(), room_id)
            .expect("read server's space scope operations");
        client_app
            .scoped_rooms()
            .import_operations(room_id, space_ops, Vec::new())
            .expect("client imports space ops");
        let request = client_app
            .scoped_rooms()
            .request_join(&client_device, &ticket, now_ms)
            .expect("build join request");
        let accept_op = client_app
            .scoped_rooms()
            .accept_join(&client_device, &ticket, request, now_ms)
            .expect("client accepts invite");
        let report = server_app
            .scoped_rooms()
            .import_operations(room_id, vec![accept_op.clone()], Vec::new())
            .expect("server imports client's acceptance");
        assert!(report.admitted.contains(&accept_op.unsigned.operation_id));

        let mut inbound = server
            .take_scoped_room_inbound_sessions()
            .expect("scoped room inbound receiver is present exactly once");

        let dialer = IrohScopedDialer::new(client_node.endpoint().clone());
        let dialed_link = timeout(
            Duration::from_secs(10),
            dialer.dial(server.endpoint_addr(), hub_core::ALPN_ROOM_SCOPED_SESSION),
        )
        .await
        .expect("dial timeout")
        .expect("dial the scoped room session ALPN");
        let accepted_link = timeout(Duration::from_secs(10), inbound.recv())
            .await
            .expect("accept timeout")
            .expect("production router forwards the accepted scoped link");

        let (initiated, accepted) = tokio::join!(
            scoped_session_initiate(&client_app, dialed_link, room_id, &client_device, now_ms),
            scoped_session_accept(&server_app, accepted_link, &server_device, now_ms),
        );
        initiated.expect("client completes the handshake as initiator");
        accepted.expect("server completes the handshake as responder");

        server.shutdown().await.unwrap();
        client_node.endpoint().close().await;
    }
}
