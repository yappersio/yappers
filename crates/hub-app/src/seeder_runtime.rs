//! Multi-account Seeder (design `multiacct-seeder.md` sections 2 and 6): what an inactive
//! account runs when it also serves.
//!
//! A seeder is a light runtime that also keeps its Spaces and files available: its endpoint
//! serves the seeder profile ([`crate::AccountProtocolProfile::Seeder`]: device sync, history
//! share, backups, the Space session and preview ALPNs and the blob protocol), its Space
//! sessions answer and ingest, and the Spaces its owner mirrors are fetched. The app is
//! serving-only ([`HubApp::serving_only`]), so it authors nothing. Every seeder of the process
//! shares one [`SeederBudget`]: the upload of others' copies, mirror fetches and Space sessions,
//! and the pause on battery, a constrained network, a call or a start.
//!
//! Its presence follows the account's own setting from its first session: with sharing off it
//! greets every session offline and hidden; on, it shows online, which is true. Stop goes
//! offline before the sessions end.

use std::sync::Arc;

use hub_net::{EndpointMode, IrohScopedDialer, RelayChoice, ScopedDialer, ScopedListener};

use crate::account_attachment_fetcher::AccountAttachmentFetcher;
use crate::account_network_runtime::ChannelScopedListener;
use crate::scoped_attachment_fetch::ScopedAttachmentFetchGuards;
use crate::scoped_room::{
    CachedMirrorRuntime, MirrorFetchConfig, MirrorFiles, ScopedRoomSessionClient,
    ScopedRoomSessionRuntime,
};
use crate::{
    AccountContentRuntimeConfig, AccountProtocolServer, AccountProtocolServerError,
    ContentServePolicyRuntime, HubApp, SeederBudget,
};

/// What a seeder starts with.
pub struct SeederRuntimeConfig {
    /// The slot's own endpoint mode and relay choice, exactly as its light runtime binds them.
    pub mode: EndpointMode,
    pub relays: RelayChoice,
    /// The slot's blob store and the device's content conditions.
    pub content: AccountContentRuntimeConfig,
    /// The budget every seeder of this process shares.
    pub budget: Arc<SeederBudget>,
    /// Since when the account hides its status, while its sharing is off.
    pub hidden_since_ms: Option<u64>,
}

/// Why a seeder did not start.
#[derive(Debug, thiserror::Error)]
pub enum SeederRuntimeError {
    #[error(transparent)]
    Server(#[from] AccountProtocolServerError),
    #[error("the seeder's presence setting could not be applied")]
    Presence,
}

/// One inactive account's seeder (see the module doc).
pub struct SeederRuntime {
    app: Arc<HubApp>,
    server: AccountProtocolServer,
    content: ContentServePolicyRuntime,
    sessions: ScopedRoomSessionRuntime,
    /// `None` when the store's identity is not this device's: nothing is mirrored then.
    mirrors: Option<CachedMirrorRuntime>,
}

impl SeederRuntime {
    /// Starts the seeder of `app`, which must be serving-only. Everything it spawns runs on the
    /// runtime this is awaited on: the host awaits it on its seeder pool.
    pub async fn start(
        app: Arc<HubApp>,
        config: SeederRuntimeConfig,
    ) -> Result<Self, SeederRuntimeError> {
        config.budget.note_start();
        app.scoped_room_runtime
            .use_seeder_budget(Arc::clone(&config.budget));
        let content = config
            .content
            .with_seeder_budget(Arc::clone(&config.budget));
        let (server, serve) = AccountProtocolServer::start_seeder(
            Arc::clone(&app),
            config.mode,
            &config.relays,
            &content,
        )
        .await?;
        // Presence follows the account's setting from the first session on: no online flash.
        if app
            .scoped_rooms()
            .set_presence_sharing(config.hidden_since_ms)
            .is_err()
        {
            serve.shutdown().await;
            let _ = server.shutdown().await;
            return Err(SeederRuntimeError::Presence);
        }
        let inbound = server
            .take_scoped_room_inbound_sessions()
            .expect("a freshly started seeder server's scoped room receiver is taken once, here");
        let endpoint = server.endpoint().clone();
        let device = server.shared_signing_device();
        let identity = server.identity();
        let sessions = ScopedRoomSessionRuntime::spawn(
            Arc::clone(&app),
            identity,
            Arc::clone(&device),
            Arc::new(IrohScopedDialer::new(endpoint.clone())) as Arc<dyn ScopedDialer>,
            Arc::new(ChannelScopedListener::new(inbound)) as Arc<dyn ScopedListener>,
        );
        let guards = Arc::<ScopedAttachmentFetchGuards>::default();
        let fetcher = AccountAttachmentFetcher::new(
            Arc::clone(&app),
            endpoint,
            Some(content.blobs().clone()),
            ScopedRoomSessionClient::clone(&sessions),
            Arc::clone(&guards),
            Arc::clone(&device),
            identity.account_id(),
        );
        let mirrors = CachedMirrorRuntime::spawn(
            Arc::clone(&app),
            device,
            content.blobs().clone(),
            Some(MirrorFiles {
                source: Arc::new(fetcher),
                foreground: Arc::clone(&guards.foreground),
                config: MirrorFetchConfig::production()
                    .with_seeder_budget(Arc::clone(&config.budget)),
            }),
        );
        Ok(Self {
            app,
            server,
            content: serve,
            sessions,
            mirrors,
        })
    }

    /// The seeder's endpoint and router, which the mailbox poll and DM watchers share.
    #[must_use]
    pub const fn server(&self) -> &AccountProtocolServer {
        &self.server
    }

    /// Goes offline in every Space, then ends the sessions, the mirror, the content server and
    /// the endpoint, in that order. The blob store stays with its owner, which closes it next.
    pub async fn shutdown(self) {
        self.app.scoped_rooms().go_offline();
        if let Err(error) = self.sessions.shutdown().await {
            tracing::debug!(?error, "seeder: the Space sessions did not stop cleanly");
        }
        if let Some(mirrors) = self.mirrors
            && let Err(error) = mirrors.shutdown().await
        {
            tracing::debug!(?error, "seeder: the mirror did not stop cleanly");
        }
        self.content.shutdown().await;
        if let Err(error) = self.server.shutdown().await {
            tracing::debug!(?error, "seeder: the endpoint did not stop cleanly");
        }
    }
}
