//! Test round 2026-10-15 #32: after a restore from the recovery words reaches Ready, the device
//! keeps looking for the backup its trusted friends hold, installs the newest verified copy, and
//! then stops.
//!
//! - **Open.** [`HubApp::open_restore_backup_search`] at Ready writes `restore-backup-search.bin`
//!   (when it opened, until when it runs: [`SEARCH_WINDOW_MS`]). A missing or unreadable file
//!   is a closed search: nothing is ever locked behind it. The UI holds the person on the
//!   restore step and offers [`HubApp::skip_restore_backup_search`] at any time.
//! - **Look.** While open, the account network serves the restore rendezvous on its endpoint
//!   (`AccountProtocolServer`) and publishes the restore locator: at the network's start, on
//!   [`HubApp::poke_restore_backup_search`], and every locator lifetime during the first
//!   [`FOREGROUND_MS`] after the restore. Past that window nothing runs on a timer.
//! - **Install.** A friend's hint is answered with the base `retrieve_backup_for_restore`; the
//!   first verified copy waits [`INSTALL_GRACE`] for newer ones, then the base
//!   `adopt_account_backup` installs the newest. Its preferences wait for the embedder
//!   ([`HubApp::take_restore_backup_preferences`]). A newer copy during the foreground window
//!   installs the same way; the search then closes.
//! - **Root.** The words' root stays open after Ready for the foreground window only
//!   ([`release_root_after_window`]); later the root opens for one retrieve or install and is
//!   locked again, as at every network start. A root that does not open without the person
//!   shows [`RestoreBackupSearchStatus::NeedsUnlock`].
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError, Weak},
    time::Duration,
};

use hub_core::{
    account_state_export::ExportPreferences, ids::IrohEndpointId, time::unix_now_ms_saturating,
};
use hub_crypto::{RestoreRendezvousSecrets, RootVaultSession, VaultRecordKind};
use hub_net::{EndpointMode, IrohEndpoint, IrohEndpointAddr};
use hub_store::{LocalIdentity, VaultKey};
use tokio::{sync::mpsc, task::JoinSet, time::Instant};
use tokio_util::sync::CancellationToken;

use super::{RestoreCredentials, friends};
use crate::HubApp;

/// How long a search stays open after the restore, unless a copy is installed or skipped.
pub const SEARCH_WINDOW_MS: u64 = 7 * 24 * 60 * 60 * 1_000;
/// The window after the restore in which the locator is kept live and the root stays open.
pub const FOREGROUND_MS: u64 = 30 * 60 * 1_000;
/// How long the first verified copy waits for a newer one from another friend.
pub(crate) const INSTALL_GRACE: Duration = Duration::from_secs(20);
const MAX_RETRIEVES: usize = 4;
const REACHABLE_WAIT: Duration = Duration::from_secs(10);
const RETRIEVE_TIMEOUT: Duration = Duration::from_secs(30);
const SEARCH_FILE: &str = "restore-backup-search.bin";
const STAGED_SEARCH_FILE: &str = "restore-backup-search.bin.tmp";
const SEARCH_MAGIC: &[u8; 8] = b"HUBRBS1\0";

/// What the backup search is doing, for the restore step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestoreBackupSearchStatus {
    /// Looking; `foreground` while the locator is kept live.
    Searching { until_ms: u64, foreground: bool },
    /// A friend answered with a verified copy; it installs shortly.
    Found { version: u64 },
    /// A friend answered, but the root does not open without the person.
    NeedsUnlock,
    /// The newest copy is installed: friends, blocks, Spaces and settings are back.
    Installed {
        version: u64,
        contacts: usize,
        spaces: usize,
    },
    /// The search ended: skipped, past its window, or after its install.
    Ended { installed: bool },
}

#[derive(Default)]
pub(crate) struct SearchState {
    status: Mutex<Option<RestoreBackupSearchStatus>>,
    poke: tokio::sync::Notify,
    cancel: Mutex<Option<CancellationToken>>,
    preferences: Mutex<Option<ExportPreferences>>,
}

/// The search file: when it opened and until when it runs (0: closed).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SearchWindow {
    opened_ms: u64,
    until_ms: u64,
}

fn search_path(app: &HubApp) -> PathBuf {
    app.store().data_dir().join(SEARCH_FILE)
}

fn read_window(app: &HubApp) -> Option<SearchWindow> {
    let bytes = std::fs::read(search_path(app)).ok()?;
    let body = bytes.strip_prefix(SEARCH_MAGIC.as_slice())?;
    let body: [u8; 16] = body.try_into().ok()?;
    Some(SearchWindow {
        opened_ms: u64::from_be_bytes(body[..8].try_into().ok()?),
        until_ms: u64::from_be_bytes(body[8..].try_into().ok()?),
    })
}

/// Replaces the file in one rename. A failure is logged: at worst the search ends early.
fn write_window(app: &HubApp, window: SearchWindow) {
    use std::io::Write as _;
    let directory = app.store().data_dir();
    let staged = directory.join(STAGED_SEARCH_FILE);
    let result = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&staged)?;
        file.write_all(SEARCH_MAGIC)?;
        file.write_all(&window.opened_ms.to_be_bytes())?;
        file.write_all(&window.until_ms.to_be_bytes())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&staged, directory.join(SEARCH_FILE))
    })();
    if let Err(error) = result {
        tracing::warn!(?error, "restore backup search state was not saved");
    }
}

/// When this device was restored from the words, while its search file says so.
pub(crate) fn restored_at_ms(app: &HubApp) -> Option<u64> {
    read_window(app).map(|window| window.opened_ms)
}

fn open_window(app: &HubApp, now_ms: u64) -> Option<SearchWindow> {
    read_window(app).filter(|window| window.until_ms > now_ms)
}

/// Keeps the words' root for the foreground window, then drops it.
pub(crate) fn release_root_after_window(app: &Arc<HubApp>) {
    let weak = Arc::downgrade(app);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(FOREGROUND_MS)).await;
        if let Some(app) = weak.upgrade() {
            app.account_restore.clear_credentials();
        }
    });
}

impl HubApp {
    /// Opens the backup search of a restore that just reached Ready.
    pub(crate) fn open_restore_backup_search(&self, now_ms: u64) {
        write_window(
            self,
            SearchWindow {
                opened_ms: now_ms,
                until_ms: now_ms.saturating_add(SEARCH_WINDOW_MS),
            },
        );
        self.set_search_status(Some(RestoreBackupSearchStatus::Searching {
            until_ms: now_ms.saturating_add(SEARCH_WINDOW_MS),
            foreground: true,
        }));
    }

    /// The search's progress; `None` when this device has none.
    pub fn restore_backup_search_status(&self) -> Option<RestoreBackupSearchStatus> {
        if let Some(status) = self
            .account_restore
            .search
            .status
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            return Some(status);
        }
        let now_ms = unix_now_ms_saturating();
        open_window(self, now_ms).map(|window| RestoreBackupSearchStatus::Searching {
            until_ms: window.until_ms,
            foreground: now_ms < window.opened_ms.saturating_add(FOREGROUND_MS),
        })
    }

    /// "Continue without backup": ends the search and drops the words' root.
    pub fn skip_restore_backup_search(&self) {
        self.close_restore_backup_search(false);
    }

    /// Publishes the restore locator once more, if a search is open: the person just asked a
    /// friend for something, so a friend may look soon. A no-op otherwise.
    pub fn poke_restore_backup_search(&self) {
        self.account_restore.search.poke.notify_one();
    }

    /// The preferences of the copy the search installed, once.
    pub fn take_restore_backup_preferences(&self) -> Option<ExportPreferences> {
        self.account_restore
            .search
            .preferences
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    fn close_restore_backup_search(&self, installed: bool) {
        if let Some(window) = read_window(self) {
            write_window(
                self,
                SearchWindow {
                    opened_ms: window.opened_ms,
                    until_ms: 0,
                },
            );
        }
        if let Some(cancel) = self
            .account_restore
            .search
            .cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            cancel.cancel();
        }
        self.account_restore.clear_credentials();
        self.set_search_status(Some(RestoreBackupSearchStatus::Ended { installed }));
    }

    fn set_search_status(&self, status: Option<RestoreBackupSearchStatus>) {
        *self
            .account_restore
            .search
            .status
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = status;
        if let Ok(Some(identity)) = self.store().local_identity() {
            let _ = self.publish_state_invalidation(
                identity.account_id(),
                [crate::StateInvalidationScope::AccountProjection],
            );
        }
    }

    /// Whether a search is open now and the network should serve it.
    pub(crate) fn restore_backup_search_open(&self, identity: LocalIdentity) -> bool {
        identity.kind() == hub_store::LocalIdentityKind::Restored
            && open_window(self, unix_now_ms_saturating()).is_some()
    }
}

/// The root a retrieve or install signs with: the words' root while it is held, else the one
/// the network start opens (app password session, then the platform keystore).
enum SearchRoot {
    Words(Arc<RestoreCredentials>),
    Opened(RootVaultSession),
}

impl SearchRoot {
    async fn open(app: &HubApp, identity: LocalIdentity) -> Option<Self> {
        let account = identity.account_id();
        let held = app
            .account_restore
            .credentials
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(keys) = held
            && keys.root.root().account_id() == account
        {
            return Some(Self::Words(keys));
        }
        if let Ok(Some(root)) = app.app_password_open_root(account) {
            return Some(Self::Opened(root));
        }
        app.store()
            .vault()
            .unlock_root_platform_user(VaultKey::new(account, VaultRecordKind::Root))
            .await
            .ok()
            .filter(|root| root.root().account_id() == account)
            .map(Self::Opened)
    }

    fn session(&self) -> &RootVaultSession {
        match self {
            Self::Words(keys) => &keys.root,
            Self::Opened(root) => root,
        }
    }

    fn release(self) {
        if let Self::Opened(root) = self {
            root.lock();
        }
    }
}

/// The search the account network runs while one is open (see the module doc).
pub(crate) struct RestoreBackupSearch {
    cancel: CancellationToken,
    task: Option<tokio::task::JoinHandle<()>>,
}

/// The rendezvous handler the network's router serves, and what the search then runs on.
pub(crate) struct PreparedRestoreBackupSearch {
    handler: friends::RendezvousHandler,
    candidates: mpsc::Receiver<IrohEndpointAddr>,
    secrets: Arc<RestoreRendezvousSecrets>,
    nonce: [u8; 32],
}

impl PreparedRestoreBackupSearch {
    pub(crate) fn new(
        identity: LocalIdentity,
        secrets: Arc<RestoreRendezvousSecrets>,
    ) -> Option<Self> {
        let mut nonce = [0; 32];
        hub_crypto::EntropySource::fill(&mut hub_crypto::OsEntropy, &mut nonce).ok()?;
        let (handler, candidates) = friends::RendezvousHandler::new(
            nonce,
            identity.iroh_endpoint_id(),
            Arc::clone(&secrets),
        );
        Some(Self {
            handler,
            candidates,
            secrets,
            nonce,
        })
    }

    pub(crate) fn handler(&self) -> friends::RendezvousHandler {
        self.handler.clone()
    }

    pub(crate) fn spawn(
        self,
        app: &Arc<HubApp>,
        endpoint: IrohEndpoint,
        mode: EndpointMode,
        identity: LocalIdentity,
    ) -> RestoreBackupSearch {
        let cancel = CancellationToken::new();
        if let Some(previous) = app
            .account_restore
            .search
            .cancel
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(cancel.clone())
        {
            previous.cancel();
        }
        let task = tokio::spawn(run(
            Arc::downgrade(app),
            Search {
                registry: friends::locator_registry(app, &endpoint, mode),
                endpoint,
                mode,
                identity,
                prepared: self,
            },
            cancel.clone(),
        ));
        RestoreBackupSearch {
            cancel,
            task: Some(task),
        }
    }
}

impl RestoreBackupSearch {
    pub(crate) async fn shutdown(mut self) {
        self.cancel.cancel();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for RestoreBackupSearch {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

struct Search {
    registry: Option<Arc<dyn hub_net::short_code_registry::ShortCodeRegistry>>,
    endpoint: IrohEndpoint,
    mode: EndpointMode,
    identity: LocalIdentity,
    prepared: PreparedRestoreBackupSearch,
}

impl Search {
    /// Publishes the locator; when it stops being live.
    async fn publish(&self) -> Option<Instant> {
        let registry = self.registry.as_ref()?;
        super::runtime::publish_locator(
            registry.as_ref(),
            &self.prepared.secrets,
            &self.endpoint,
            self.mode,
            (self.identity.account_id(), self.identity.iroh_endpoint_id()),
            self.prepared.nonce,
        )
        .await
    }
}

/// Retrieves the copy the holder at `candidate` keeps; `Some(kept)` when the root opened.
async fn retrieve(
    app: Arc<HubApp>,
    endpoint: IrohEndpoint,
    identity: LocalIdentity,
    candidate: IrohEndpointAddr,
) -> Option<bool> {
    let root = SearchRoot::open(&app, identity).await?;
    let claimant: IrohEndpointId = identity.iroh_endpoint_id();
    let kept = tokio::time::timeout(
        RETRIEVE_TIMEOUT,
        crate::account_backup_buddies::retrieve_backup_for_restore(
            &app,
            &endpoint,
            candidate,
            root.session().root(),
            claimant,
        ),
    )
    .await
    .unwrap_or(false);
    root.release();
    Some(kept)
}

/// Installs the copy the adoption journal holds; whether one was installed.
async fn install(app: &Arc<HubApp>, identity: LocalIdentity) -> Result<bool, ()> {
    let Some(root) = SearchRoot::open(app, identity).await else {
        return Err(());
    };
    let worker = Arc::clone(app);
    let session = match &root {
        SearchRoot::Words(keys) => keys.root.duplicate().ok(),
        SearchRoot::Opened(root) => root.duplicate().ok(),
    };
    root.release();
    let Some(session) = session else {
        return Err(());
    };
    let adopted = crate::run_store_work(move || {
        let result = (|| {
            let Some(pending) = worker.pending_account_backup_adoption().ok().flatten() else {
                return Ok(None);
            };
            worker
                .adopt_account_backup(Some(&session), pending.blob())
                .map(Some)
        })();
        session.lock();
        result
    });
    match adopted {
        Ok(Some(adoption)) => {
            *app.account_restore
                .search
                .preferences
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = adoption.preferences;
            app.set_search_status(Some(RestoreBackupSearchStatus::Installed {
                version: adoption.version.counter,
                contacts: adoption.contacts,
                spaces: adoption.spaces,
            }));
            tracing::info!(
                version = adoption.version.counter,
                "restore: installed the trusted friends' backup"
            );
            Ok(true)
        }
        Ok(None) => Ok(false),
        Err(error) => {
            tracing::warn!(?error, "restore: a friend's backup copy was not installed");
            Ok(false)
        }
    }
}

fn pending_version(app: &HubApp) -> Option<u64> {
    app.pending_account_backup_adoption()
        .ok()
        .flatten()
        .map(|pending| pending.backup_version.counter)
}

async fn sleep_until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

async fn run(app: Weak<HubApp>, mut search: Search, cancel: CancellationToken) {
    let Some(window) = app.upgrade().and_then(|app| read_window(&app)) else {
        return;
    };
    let wall_to_instant = |at_ms: u64| {
        Instant::now() + Duration::from_millis(at_ms.saturating_sub(unix_now_ms_saturating()))
    };
    let foreground_end = wall_to_instant(window.opened_ms.saturating_add(FOREGROUND_MS));
    let deadline = wall_to_instant(window.until_ms);
    // A locator read straight after the bind would name no relay to dial back by.
    let _ = hub_net::wait_until_reachable(&search.endpoint, search.mode, REACHABLE_WAIT).await;
    let mut live_until = search.publish().await;
    let mut retrieves = JoinSet::new();
    let mut grace = None;
    let mut installed = false;
    loop {
        let renew = live_until.filter(|_| Instant::now() < foreground_end);
        let close_at = if installed { foreground_end } else { deadline };
        tokio::select! {
            () = cancel.cancelled() => break,
            () = sleep_until(Some(close_at)) => {
                if let Some(app) = app.upgrade() {
                    tracing::info!(installed, "restore: the backup search ended");
                    app.close_restore_backup_search(installed);
                }
                break;
            }
            () = sleep_until(renew) => live_until = search.publish().await,
            () = async {
                match app.upgrade() {
                    Some(app) => app.account_restore.search.poke.notified().await,
                    None => std::future::pending().await,
                }
            } => {
                if live_until.is_none_or(|until| until <= Instant::now()) {
                    live_until = search.publish().await;
                }
            }
            candidate = search.prepared.candidates.recv(), if retrieves.len() < MAX_RETRIEVES => {
                let (Some(candidate), Some(app)) = (candidate, app.upgrade()) else {
                    break;
                };
                retrieves.spawn(retrieve(app, search.endpoint.clone(), search.identity, candidate));
            }
            Some(result) = retrieves.join_next(), if !retrieves.is_empty() => {
                let Some(app) = app.upgrade() else { break };
                match result.ok().flatten() {
                    None => app.set_search_status(Some(RestoreBackupSearchStatus::NeedsUnlock)),
                    Some(true) => {
                        if let Some(version) = pending_version(&app) {
                            app.set_search_status(Some(RestoreBackupSearchStatus::Found { version }));
                        }
                        grace.get_or_insert(Instant::now() + INSTALL_GRACE);
                    }
                    Some(false) => {}
                }
            }
            () = sleep_until(grace) => {
                grace = None;
                let Some(app) = app.upgrade() else { break };
                match install(&app, search.identity).await {
                    Ok(true) => installed = true,
                    Ok(false) => {}
                    Err(()) => app.set_search_status(Some(RestoreBackupSearchStatus::NeedsUnlock)),
                }
                if installed && Instant::now() >= foreground_end {
                    app.close_restore_backup_search(true);
                    break;
                }
            }
        }
    }
    retrieves.abort_all();
    while retrieves.join_next().await.is_some() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A lost or torn search file is a closed search, never a lock; skipping closes an open
    /// one and keeps when the restore happened.
    #[test]
    fn the_search_file_opens_closes_and_tolerates_damage() {
        let directory = tempfile::tempdir().unwrap();
        let app = HubApp::open(Some(directory.path())).unwrap();
        assert_eq!(app.restore_backup_search_status(), None);
        std::fs::write(directory.path().join(SEARCH_FILE), b"HUBRBS1\0torn").unwrap();
        assert_eq!(read_window(&app), None);
        let now = unix_now_ms_saturating();
        app.open_restore_backup_search(now);
        assert!(matches!(
            app.restore_backup_search_status(),
            Some(RestoreBackupSearchStatus::Searching {
                foreground: true,
                ..
            })
        ));
        assert!(open_window(&app, now + SEARCH_WINDOW_MS - 1).is_some());
        assert!(
            open_window(&app, now + SEARCH_WINDOW_MS).is_none(),
            "bounded"
        );
        app.skip_restore_backup_search();
        assert_eq!(
            app.restore_backup_search_status(),
            Some(RestoreBackupSearchStatus::Ended { installed: false })
        );
        assert!(open_window(&app, now).is_none());
        assert_eq!(restored_at_ms(&app), Some(now));
    }
}
