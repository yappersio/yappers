//! Desktop protocol fixtures use a real isolated service and explicit signed catalog settings.
//! The guard isolates process-wide loopback hints; no product window or external service is opened.
use super::{
    DesktopState,
    mailbox_settings::{CatalogSources, MailboxCatalogSource, MailboxSetting},
};
use hub_core::codec::CanonicalBytes;
use hub_mailbox::hosting::HostedService;
#[path = "../../../../../crates/hub-app/tests/support/current_mailbox.rs"]
mod current_mailbox;

static SERVICE_TEST: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Owns one isolated service and its exclusive loopback hint lifetime.
pub(super) struct Mailbox {
    service: HostedService,
    _directory: tempfile::TempDir,
    _guard: tokio::sync::MutexGuard<'static, ()>,
}
impl Mailbox {
    /// Starts the actual current host in its own temporary directory.
    pub(super) async fn new() -> Self {
        let guard = SERVICE_TEST.lock().await;
        if let Ok(filter) = std::env::var("RUST_LOG") {
            let _ = tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_test_writer()
                .try_init();
        }
        let directory = tempfile::tempdir().unwrap();
        let service = current_mailbox::start(directory.path()).await;
        Self {
            service,
            _directory: directory,
            _guard: guard,
        }
    }
    /// Saves the service pin and signed catalog through normal desktop settings.
    pub(super) async fn configure(&self, state: &DesktopState) {
        let catalog = current_mailbox::catalog(&self.service);
        let entry = self.service.service().catalog_entry().unwrap();
        let pin = catalog.pin(entry.store_id).unwrap();
        state
            .set_mailbox_settings(MailboxSetting::Custom {
                sources: CatalogSources::new(vec![MailboxCatalogSource {
                    store_id: pin.store_id(),
                    service_key: pin.service_key(),
                    catalog_entry: CanonicalBytes::from_value(&entry).unwrap(),
                }])
                .unwrap(),
            })
            .await
            .unwrap();
    }
    /// Waits for durable discovery and recovery before changing providers or stopping the owner.
    pub(super) async fn wait_published(&self, state: &DesktopState) {
        let identity = state.app.store().local_identity().unwrap().unwrap();
        let account = identity.account_id();
        let job = hub_store::mailbox::restore::publication_job(
            account,
            identity.device_id(),
            identity.device_generation(),
            self.service.service().catalog_entry().unwrap().store_id,
            hub_core::mailbox::records::RecordKind::RECOVERY,
        );
        tokio::time::timeout(std::time::Duration::from_secs(20), async {
            loop {
                let repo = state.app.store().mailbox();
                if repo.discovery_publication_confirmed(account).unwrap()
                    && repo
                        .current_publication(account, job)
                        .unwrap()
                        .is_some_and(|record| record.published())
                {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("mailbox discovery and recovery must be published");
    }
    /// Joins the host after all configured account networks have stopped.
    pub(super) async fn shutdown(self) {
        self.service.shutdown().await.unwrap();
    }
}

/// Waits for the real foreground owner to publish R; transport EOF alone is insufficient.
pub(super) async fn wait_pending_request(state: &DesktopState) -> String {
    let account = state
        .app
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .account_id();
    tokio::time::timeout(std::time::Duration::from_secs(15), async {
        loop {
            if let Some(checkpoint) = state
                .app
                .store()
                .account_views()
                .materialize_current_checkpoint(account)
                .unwrap()
                && let Some(request) = checkpoint
                    .snapshot
                    .id_body
                    .contacts
                    .as_slice()
                    .iter()
                    .find(|contact| contact.state == hub_core::wire::ContactState::PENDING)
                    .and_then(|contact| contact.request_id)
            {
                return super::encode_id(request.as_bytes());
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("foreground request admission must publish its pending node")
}

/// Waits for the existing retry/ingress owners, rather than treating queued acceptance as delivery.
pub(super) async fn wait_accepted(state: &DesktopState) {
    let account = state
        .app
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .account_id();
    tokio::time::timeout(std::time::Duration::from_secs(15), async {
        loop {
            if state
                .app
                .store()
                .account_views()
                .materialize_current_checkpoint(account)
                .unwrap()
                .is_some_and(|checkpoint| {
                    checkpoint
                        .snapshot
                        .id_body
                        .contacts
                        .as_slice()
                        .iter()
                        .any(|contact| contact.state == hub_core::wire::ContactState::ACCEPTED)
                })
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("background decision delivery establishes the friendship");
}
