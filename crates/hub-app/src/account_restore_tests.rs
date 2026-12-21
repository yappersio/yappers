use crate::{AccountRestoreOutcome, AccountRestorePhase, HubApp, InitialVaultProtector};
use hub_crypto::{AccountMnemonic, VaultPassword};

const WORDS: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
const TORN_WINDOW: &[u8] = &[0; 3];
const WINDOW_TEST_GREETING: &str = "Queued after restore handoff";
const WINDOW_TEST_REQUEST: [u8; 16] = [93; 16];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WindowBoundary {
    EarlyServiceOpen,
    TemporaryReady,
    ServiceReady,
}

#[derive(Clone, Copy)]
enum WindowFault {
    Observe,
    FailWrite,
}

struct WindowFaults {
    profile: std::path::PathBuf,
    pending: std::collections::VecDeque<(WindowBoundary, WindowFault)>,
}

static WINDOW_FAULTS: std::sync::Mutex<Option<WindowFaults>> = std::sync::Mutex::new(None);

pub(crate) fn window_fault(app: &HubApp, boundary: WindowBoundary) -> hub_store::StoreResult<()> {
    let mut faults = WINDOW_FAULTS.lock().unwrap();
    if let Some(faults) = faults.as_mut()
        && faults.profile.as_path() == app.store().data_dir()
        && let Some(&(expected, fault)) = faults.pending.front()
        && expected == boundary
    {
        faults.pending.pop_front();
        if matches!(fault, WindowFault::FailWrite) {
            return Err(hub_store::StoreError::IdentityInitConflict);
        }
    }
    Ok(())
}

fn track_window_boundaries(app: &HubApp, pending: &[(WindowBoundary, WindowFault)]) {
    *WINDOW_FAULTS.lock().unwrap() = Some(WindowFaults {
        profile: app.store().data_dir().to_owned(),
        pending: pending.iter().copied().collect(),
    });
}

fn assert_next_window_boundary(expected: Option<WindowBoundary>) {
    let faults = WINDOW_FAULTS.lock().unwrap();
    let pending = &faults.as_ref().unwrap().pending;
    assert_eq!(pending.front().map(|(boundary, _)| *boundary), expected);
}

fn replace_test_search_row(
    database: &std::path::Path,
    key: &[u8],
    row: Option<&[u8]>,
) -> Option<Vec<u8>> {
    let db = hub_store::open_database_file(database, false).unwrap();
    let write = db.begin_write().unwrap();
    let previous = {
        let mut table = write
            .open_table(redb::TableDefinition::<&[u8], &[u8]>::new(
                "restore_backup_search",
            ))
            .unwrap();
        let previous = match row {
            Some(row) => table.insert(key, row).unwrap(),
            None => table.remove(key).unwrap(),
        };
        previous.map(|value| value.value().to_vec())
    };
    write.commit().unwrap();
    previous
}

#[tokio::test]
async fn window_003_no_false_ready_after_failed_skip_and_start_empty_writes() {
    let directory = tempfile::tempdir().unwrap();
    let now = hub_core::time::unix_now_ms_saturating();
    let password = VaultPassword::new("TEST restore window choices");
    let app = HubApp::open(Some(directory.path())).unwrap();
    app.import_account(WORDS, InitialVaultProtector::Password(&password))
        .unwrap();
    assert!(app.open_restore_backup_search(now));
    let window = app.store().restore_backup_search_window().unwrap().unwrap();
    let nonce = app
        .store()
        .pending_restore_material()
        .unwrap()
        .unwrap()
        .nonce();
    let database = app.store().database_path();
    drop(app);

    // This fault leaves reads intact but prevents both choices from binding their writes.
    let good_binding = replace_test_search_row(&database, b"restore-binding/1", Some(&[0; 3]))
        .expect("the initial window bound this restore");
    let app = HubApp::open(Some(directory.path())).unwrap();
    app.unlock_app_password(password, now).await.unwrap();
    let asks = app.store().restore_history_asks().unwrap();
    let search = app.restore_backup_search_status();
    assert!(!app.skip_restore_backup_search());
    assert!(!app.start_account_restore_empty());
    assert!(!app.account_restore_start_empty_requested());
    assert!(app.restore_password_is_open(nonce));
    assert_eq!(app.restore_backup_search_status(), search);
    assert_eq!(app.store().restore_history_asks().unwrap(), asks);
    assert_eq!(
        app.store().restore_backup_search_window().unwrap(),
        Some(window)
    );
    drop(app);

    assert_eq!(
        replace_test_search_row(&database, b"restore-binding/1", Some(&good_binding)),
        Some(vec![0; 3])
    );
    let app = HubApp::open(Some(directory.path())).unwrap();
    assert_eq!(
        app.store().restore_backup_search_window().unwrap(),
        Some(window)
    );
    assert_eq!(
        app.store()
            .pending_restore_material()
            .unwrap()
            .unwrap()
            .nonce(),
        nonce
    );
    assert!(app.start_account_restore_empty());
    assert!(!crate::account_restore::backup_search::chose_fresh_start(
        &app
    ));
    assert!(app.skip_restore_backup_search());
    drop(app);
    let app = HubApp::open(Some(directory.path())).unwrap();
    let saved = app.store().restore_backup_search_window().unwrap().unwrap();
    assert_eq!(saved.opened_ms, window.opened_ms);
    assert!(saved.started_empty && saved.skipped);
}

#[tokio::test]
async fn window_003_no_false_ready() {
    check_window_at_temporary_ready(b"window", true).await;
}

#[tokio::test]
async fn window_003_temporary_completion_failed_write() {
    check_window_at_temporary_ready(b"window-revision/1", false).await;
}

async fn check_window_at_temporary_ready(fault_key: &[u8], corrupt_read: bool) {
    use crate::AccountRestoreReason::{ActivationFailed, MailboxUnavailable};
    use hub_net::EndpointMode;
    use std::{sync::Arc, time::Duration};

    tokio::time::timeout(Duration::from_secs(180), async {
        let fixture = WindowFixture::installed().await;
        let database = fixture.database();
        let original = replace_test_search_row(&database, fault_key, Some(&[0; 3]));
        let app = fixture.open();
        track_window_boundaries(
            &app,
            &[(WindowBoundary::TemporaryReady, WindowFault::Observe)],
        );
        let runtime = fixture.start(&app).await;
        let stopped = window_failure_or_ready(&app, 0, None).await;
        assert_next_window_boundary(None);
        // Desktop starts a joined local handoff on this precise incomplete signal.
        assert_eq!(stopped.phase, AccountRestorePhase::Incomplete);
        assert_eq!(stopped.reason, Some(MailboxUnavailable));
        assert!(!app.account_restore_start_empty_requested());
        if corrupt_read {
            assert!(app.store().restore_backup_search_window().is_err());
            assert!(!app.skip_restore_backup_search());
            assert!(!app.start_account_restore_empty());
        } else {
            assert!(
                app.store()
                    .restore_backup_search_window()
                    .unwrap()
                    .is_none()
            );
        }
        let handoff = runtime.shutdown_into_local_handoff().await.unwrap();
        let activated = app.consume_account_restore_local_handoff(handoff).unwrap();
        assert_eq!(activated.identity, fixture.identity);
        track_window_boundaries(
            &app,
            &[
                (WindowBoundary::EarlyServiceOpen, WindowFault::Observe),
                (WindowBoundary::ServiceReady, WindowFault::Observe),
            ],
        );
        let network =
            crate::AccountNetworkRuntime::start(Arc::clone(&app), EndpointMode::LocalOnly)
                .await
                .unwrap();
        assert_eq!(network.identity(), fixture.identity);
        let retrying =
            window_failure_or_ready(&app, activated.status.attempt_generation + 1, None).await;
        assert_eq!(retrying.phase, AccountRestorePhase::Incomplete);
        assert_eq!(retrying.reason, Some(ActivationFailed));
        if corrupt_read {
            let (sender, store, copy) = Box::pin(fixture.queue_mailbox_greeting()).await;
            let account = fixture.identity.account_id();
            let received = tokio::time::timeout(Duration::from_secs(75), async {
                loop {
                    let mailbox = app.store().mailbox();
                    if let Some(job) = mailbox.control_job(account, store, copy).unwrap() {
                        break job.body.as_slice().to_vec();
                    }
                    if let Some(event) = mailbox
                        .control_events(account, None, 64)
                        .unwrap()
                        .events
                        .into_iter()
                        .find(|event| event.peer == sender && event.logical == WINDOW_TEST_REQUEST)
                    {
                        break event.body.as_slice().to_vec();
                    }
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
            })
            .await
            .expect(
                "the restore service must receive the queued message while the window is corrupt",
            );
            let request = hub_core::codec::decode_canonical_body::<
                hub_core::mailbox::request::RequestPlain,
            >(&received)
            .unwrap();
            assert_eq!(request.request_id, WINDOW_TEST_REQUEST);
            assert_eq!(request.sender, sender);
            assert_eq!(request.greeting.as_slice(), WINDOW_TEST_GREETING.as_bytes());
            let status =
                window_failure_or_ready(&app, retrying.attempt_generation, Some(ActivationFailed))
                    .await;
            assert_eq!(status.phase, AccountRestorePhase::Incomplete);
            assert!(app.store().restore_backup_search_window().is_err());
            assert_next_window_boundary(None);
        }
        assert_eq!(
            window_fixture_authorizations(&app, fixture.identity),
            fixture.authorization
        );
        network.shutdown().await.unwrap();
        drop(app);

        // Read back the injected bytes through the encrypted backend before fixture repair.
        assert_eq!(
            replace_test_search_row(&database, fault_key, original.as_deref()),
            Some(vec![0; 3])
        );
        let app = fixture.open();
        let expired = corrupt_read.then_some(hub_store::RestoreBackupSearchWindow {
            opened_ms: 1,
            until_ms: 2,
            skipped: false,
            started_empty: false,
        });
        if let Some(window) = expired {
            app.store()
                .write_restore_backup_search_window(window)
                .unwrap();
        }
        let runtime = fixture.start(&app).await;
        wait_for_window_ready(&app).await;
        runtime.shutdown().await.unwrap();
        drop(app);
        fixture.check_ready(expired);
        fixture.mailbox.shutdown().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn window_003_service_retries_early_open_before_mailbox_and_failed_completion() {
    use crate::AccountRestoreReason::ActivationFailed;
    use hub_net::EndpointMode;
    use std::{sync::Arc, time::Duration};

    tokio::time::timeout(Duration::from_secs(180), async {
        let mut fixture = WindowFixture::installed().await;
        let app = fixture.open();
        let activated = fixture.handoff(&app).await;

        fixture.mailbox.pause().await;
        track_window_boundaries(
            &app,
            &[
                (WindowBoundary::EarlyServiceOpen, WindowFault::FailWrite),
                (WindowBoundary::ServiceReady, WindowFault::FailWrite),
            ],
        );
        let start = tokio::spawn({
            let app = Arc::clone(&app);
            async move { crate::AccountNetworkRuntime::start(app, EndpointMode::LocalOnly).await }
        });
        let status =
            window_failure_or_ready(&app, activated.status.attempt_generation + 1, None).await;
        assert_eq!(status.phase, AccountRestorePhase::Incomplete);
        assert_eq!(status.reason, Some(ActivationFailed));
        assert_next_window_boundary(Some(WindowBoundary::ServiceReady));

        // The same service must retry the initial open before the paused mailbox can finish.
        let window = loop {
            if let Some(window) = app.store().restore_backup_search_window().unwrap() {
                break window;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        };
        assert!(!window.skipped && !window.started_empty);
        let network = start.await.unwrap().unwrap();
        assert_eq!(network.identity(), fixture.identity);
        let endpoint = network.endpoint_addr().id;
        let before = app
            .account_restore_status()
            .unwrap()
            .unwrap()
            .attempt_generation;
        fixture.mailbox.lookup(network.endpoint());
        fixture.mailbox.resume().await;
        let status = window_failure_or_ready(&app, before, Some(ActivationFailed)).await;
        assert_eq!(status.phase, AccountRestorePhase::Incomplete);
        assert_eq!(status.reason, Some(ActivationFailed));
        assert_next_window_boundary(None);

        wait_for_window_ready(&app).await;
        assert_eq!(network.endpoint_addr().id, endpoint);
        network.shutdown().await.unwrap();
        drop(app);
        fixture.check_ready(Some(window));
        fixture.mailbox.shutdown().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn window_003_service_completion_rejects_a_window_torn_after_open() {
    use crate::AccountRestoreReason::ActivationFailed;
    use hub_net::EndpointMode;
    use std::{sync::Arc, time::Duration};

    tokio::time::timeout(Duration::from_secs(180), async {
        let mut fixture = WindowFixture::installed().await;
        let app = fixture.open();
        fixture.handoff(&app).await;
        fixture.mailbox.pause().await;
        track_window_boundaries(
            &app,
            &[
                (WindowBoundary::EarlyServiceOpen, WindowFault::Observe),
                (WindowBoundary::ServiceReady, WindowFault::Observe),
            ],
        );
        let network =
            crate::AccountNetworkRuntime::start(Arc::clone(&app), EndpointMode::LocalOnly)
                .await
                .unwrap();
        let window = app.store().restore_backup_search_window().unwrap().unwrap();
        assert_next_window_boundary(Some(WindowBoundary::ServiceReady));
        app.store()
            .write_raw_restore_backup_search_window(TORN_WINDOW)
            .unwrap();
        let before = app
            .account_restore_status()
            .unwrap()
            .unwrap()
            .attempt_generation;
        fixture.mailbox.lookup(network.endpoint());
        fixture.mailbox.resume().await;
        let status = window_failure_or_ready(&app, before, Some(ActivationFailed)).await;
        assert_eq!(status.phase, AccountRestorePhase::Incomplete);
        assert_next_window_boundary(None);
        network.shutdown().await.unwrap();
        drop(app);

        let app = fixture.open();
        assert_eq!(
            app.account_restore_status().unwrap().unwrap().phase,
            AccountRestorePhase::Incomplete
        );
        assert!(app.store().restore_backup_search_window().is_err());
        assert_eq!(
            window_fixture_authorizations(&app, fixture.identity),
            fixture.authorization
        );
        let database = app.store().database_path();
        drop(app);
        assert_eq!(
            read_test_window_row(&database).as_deref(),
            Some(TORN_WINDOW)
        );

        let app = fixture.open();
        app.store()
            .write_restore_backup_search_window(window)
            .unwrap();
        let runtime = fixture.start(&app).await;
        wait_for_window_ready(&app).await;
        runtime.shutdown().await.unwrap();
        drop(app);
        fixture.check_ready(Some(window));
        fixture.mailbox.shutdown().await;
    })
    .await
    .unwrap();
}

fn read_test_window_row(database: &std::path::Path) -> Option<Vec<u8>> {
    let db = hub_store::open_database_file(database, true).unwrap();
    let read = redb::ReadableDatabase::begin_read(&db).unwrap();
    let table = read
        .open_table(redb::TableDefinition::<&[u8], &[u8]>::new(
            "restore_backup_search",
        ))
        .unwrap();
    redb::ReadableTable::get(&table, b"window".as_slice())
        .unwrap()
        .map(|row| row.value().to_vec())
}

struct WindowFixture {
    mailbox: crate::service_test_support::CurrentService,
    directory: tempfile::TempDir,
    password: VaultPassword,
    identity: hub_store::LocalIdentity,
    authorization: Vec<hub_core::ids::GovernanceOpId>,
    discovery: hub_core::mailbox::request::FriendDiscovery,
}

impl WindowFixture {
    async fn installed() -> Self {
        use crate::service_test_support::CurrentService;
        use hub_core::time::unix_now_ms_saturating;
        use hub_net::EndpointMode;
        use std::sync::{Arc, atomic::Ordering};

        let mailbox = CurrentService::new(None).await;
        let source_dir = tempfile::tempdir().unwrap();
        let source = HubApp::open(Some(source_dir.path())).unwrap();
        let password = VaultPassword::new("TEST restore window completion");
        let source_account = source
            .create_account(InitialVaultProtector::Password(&password))
            .unwrap();
        assert!(source_account.is_ready());
        let node = source
            .unlock_local_device_password(&password, unix_now_ms_saturating())
            .unwrap()
            .bind(EndpointMode::LocalOnly)
            .await
            .unwrap();
        let root = source
            .store()
            .vault()
            .unlock_root_password(
                hub_store::VaultKey::new(
                    node.identity().account_id(),
                    hub_crypto::VaultRecordKind::Root,
                ),
                &password,
                unix_now_ms_saturating(),
            )
            .unwrap();
        mailbox.bootstrap(&source, &node, &root).await;
        let catalog = source.mailbox_catalog().unwrap();
        let discovery = crate::mailbox::codes::own_discovery(
            source.store(),
            node.identity().account_id(),
            "TEST restore recipient",
            |store| catalog.pin(store).map(|pin| pin.service_key()),
        )
        .unwrap();
        source.mailbox_resources.close_from(node.endpoint().id());
        node.shutdown().await;

        let directory = tempfile::tempdir().unwrap();
        let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
        mailbox.configure(&app);
        app.import_account(
            &root.backup_words(),
            InitialVaultProtector::Password(&password),
        )
        .unwrap();
        app.account_restore
            .fail_slot_admissions
            .store(1, Ordering::Release);
        let runtime = crate::AccountRestoreRuntime::start_with_password(
            Arc::clone(&app),
            EndpointMode::LocalOnly,
            password.clone(),
            unix_now_ms_saturating(),
        )
        .await
        .unwrap();
        let status = window_failure_or_ready(&app, 0, None).await;
        assert_eq!(
            status.reason,
            Some(crate::AccountRestoreReason::ActivationFailed)
        );
        assert_eq!(
            app.account_restore
                .fail_slot_admissions
                .load(Ordering::Acquire),
            0
        );
        let identity = app.store().local_identity().unwrap().unwrap();
        let authorization = window_fixture_authorizations(&app, identity);
        assert_eq!(authorization.len(), 1);
        runtime.shutdown().await.unwrap();
        assert!(
            app.store()
                .restore_backup_search_window()
                .unwrap()
                .is_none()
        );
        drop(app);
        Self {
            mailbox,
            directory,
            password,
            identity,
            authorization,
            discovery,
        }
    }

    async fn queue_mailbox_greeting(
        &self,
    ) -> (
        hub_core::ids::AccountId,
        hub_core::mailbox::ids::StoreId,
        hub_core::mailbox::ids::CopyId,
    ) {
        use crate::mailbox::{
            requests::{
                PinnedRequestTransport, RequestAuthorInput, RequestSendCoordinator,
                RequestSendTurn, author_request,
            },
            tickets::RequestDraft,
        };
        use hub_core::{codec::CanonicalBytes, time::unix_now_ms_saturating};
        use hub_crypto::OsEntropy;
        use hub_net::{IrohEndpointAddr, mailbox_probe::verify_probe_description};

        let (_directory, sender, node) = self.mailbox.account().await;
        let account = node.identity().account_id();
        let catalog = sender.mailbox_catalog().unwrap();
        let pins = |store| catalog.pin(store).map(|pin| pin.service_key());
        sender
            .store()
            .mailbox()
            .cache_request_discovery(
                account,
                &CanonicalBytes::from_value(&self.discovery).unwrap(),
                pins,
            )
            .unwrap();
        let now = unix_now_ms_saturating();
        let request = author_request(
            sender.store(),
            node.signing_device(),
            RequestAuthorInput {
                direct_card: None,
                account,
                draft: RequestDraft {
                    request_id: WINDOW_TEST_REQUEST,
                    recipient: self.identity.account_id(),
                    name: "TEST mailbox sender",
                    greeting: WINDOW_TEST_GREETING,
                    created_at: now,
                },
                work: None,
                growth: None,
                now_ms: now,
            },
            pins,
            &mut OsEntropy,
        )
        .unwrap();
        let destination = request
            .intent
            .destinations
            .as_slice()
            .first()
            .unwrap()
            .decode()
            .unwrap();
        let copy_id = destination
            .copy
            .decode()
            .unwrap()
            .header
            .decode()
            .unwrap()
            .copy_id;
        let configured = catalog.route(destination.store).unwrap();
        let pin = configured.pin();
        let resources = sender.mailbox_resources.get(account).unwrap();
        let session = resources
            .client
            .connect(
                node.endpoint(),
                IrohEndpointAddr::new(*configured.endpoints().first().unwrap()),
            )
            .await
            .unwrap();
        let mut opportunity = resources.fetch.begin().unwrap();
        let description = opportunity.describe(&session, [94; 16]).await.unwrap();
        let route =
            verify_probe_description(pin, *session.binding().remote_endpoint(), &description, now)
                .unwrap();
        let transport =
            PinnedRequestTransport::new(session, route.introduction(), pin.service_key(), now)
                .unwrap();
        // Only RequestPut carries the greeting. No direct send or test-side inbox fetch runs.
        assert_eq!(
            RequestSendCoordinator::default()
                .opportunity_admitted(
                    sender.shared_store(),
                    WINDOW_TEST_REQUEST,
                    &transport,
                    now,
                    &mut OsEntropy,
                    &opportunity,
                )
                .await
                .unwrap(),
            RequestSendTurn::Committed
        );
        drop(opportunity);
        sender.mailbox_resources.close_from(node.endpoint().id());
        node.shutdown().await;
        (account, destination.store, copy_id)
    }

    async fn handoff(&self, app: &std::sync::Arc<HubApp>) -> hub_store::FinalizedAccountRestore {
        use std::sync::atomic::Ordering;
        app.account_restore
            .fail_slot_admissions
            .store(1, Ordering::Release);
        let runtime = self.start(app).await;
        let status = window_failure_or_ready(app, 0, None).await;
        assert_eq!(
            status.reason,
            Some(crate::AccountRestoreReason::ActivationFailed)
        );
        let handoff = runtime.shutdown_into_local_handoff().await.unwrap();
        app.consume_account_restore_local_handoff(handoff).unwrap()
    }

    fn database(&self) -> std::path::PathBuf {
        let app = HubApp::open(Some(self.directory.path())).unwrap();
        app.store().database_path()
    }

    fn open(&self) -> std::sync::Arc<HubApp> {
        let app = std::sync::Arc::new(HubApp::open(Some(self.directory.path())).unwrap());
        self.mailbox.configure(&app);
        app
    }

    async fn start(&self, app: &std::sync::Arc<HubApp>) -> crate::AccountRestoreRuntime {
        crate::AccountRestoreRuntime::start_with_password(
            std::sync::Arc::clone(app),
            hub_net::EndpointMode::LocalOnly,
            self.password.clone(),
            hub_core::time::unix_now_ms_saturating(),
        )
        .await
        .unwrap()
    }

    fn check_ready(&self, expected: Option<hub_store::RestoreBackupSearchWindow>) {
        let app = self.open();
        assert_eq!(
            app.account_restore_status().unwrap().unwrap().phase,
            AccountRestorePhase::Ready
        );
        assert_eq!(app.store().local_identity().unwrap(), Some(self.identity));
        assert_eq!(
            window_fixture_authorizations(&app, self.identity),
            self.authorization
        );
        let window = app.store().restore_backup_search_window().unwrap().unwrap();
        assert!(!window.skipped && !window.started_empty);
        if let Some(expected) = expected {
            assert_eq!(window, expected);
        }
    }
}

fn window_fixture_authorizations(
    app: &HubApp,
    identity: hub_store::LocalIdentity,
) -> Vec<hub_core::ids::GovernanceOpId> {
    use hub_core::{
        codec::decode_canonical_body, governance::DeviceAuthorizedPayload,
        wire::GovernanceActionKind,
    };
    let page = app
        .store()
        .governance()
        .load_page(identity.account_id(), None, 32)
        .unwrap();
    assert!(page.next_operation_id.is_none());
    page.operations
        .into_iter()
        .filter_map(|operation| {
            let body = &operation.unsigned.id_body;
            if body.action_kind != GovernanceActionKind::AUTHORIZE {
                return None;
            }
            let device =
                decode_canonical_body::<DeviceAuthorizedPayload>(body.action_payload.as_slice())
                    .unwrap();
            (device.device_id == identity.device_id())
                .then_some(operation.unsigned.governance_op_id)
        })
        .collect()
}

async fn window_failure_or_ready(
    app: &HubApp,
    after_generation: u64,
    reason: Option<crate::AccountRestoreReason>,
) -> crate::AccountRestoreStatus {
    loop {
        let status = app.account_restore_status().unwrap().unwrap();
        if status.phase == AccountRestorePhase::Ready
            || (status.phase == AccountRestorePhase::Incomplete
                && status.retrying
                && status.retry_at_ms.is_some()
                && reason.is_none_or(|reason| status.reason == Some(reason))
                && status.attempt_generation > after_generation)
        {
            return status;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
}

async fn wait_for_window_ready(app: &HubApp) {
    loop {
        if app.account_restore_status().unwrap().unwrap().phase == AccountRestorePhase::Ready {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
}

#[test]
fn recovery_words_stage_restart_safe_credentials_without_authorizing_a_competing_root() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("staged restore fixture");
    let result = app
        .import_account(WORDS, InitialVaultProtector::Password(&password))
        .unwrap();
    let AccountRestoreOutcome::Pending(status) = result else {
        panic!("word restore without history must be pending");
    };
    let expected = AccountMnemonic::import(WORDS)
        .unwrap()
        .derive_root_signing_key()
        .unwrap()
        .account_id();
    assert_eq!(status.account_id, expected);
    assert_eq!(status.phase, AccountRestorePhase::Pending);
    assert!(!status.retrying);
    assert!(app.store().local_identity().unwrap().is_none());
    assert!(
        app.store()
            .governance()
            .frontier(expected)
            .unwrap()
            .is_empty()
    );
    assert_eq!(app.account_restore_status().unwrap(), Some(status.clone()));
    let pending = app.store().pending_restore_material().unwrap().unwrap();
    assert!(!format!("{status:?}").contains(WORDS));
    assert!(!format!("{:?}", pending.root_vault()).contains(WORDS));
    assert!(
        app.create_account(InitialVaultProtector::Password(&password))
            .is_err()
    );
    assert!(
        app.import_account(WORDS, InitialVaultProtector::Password(&password))
            .is_err()
    );
    drop(app);
    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert_eq!(reopened.account_restore_status().unwrap(), Some(status));
    assert!(reopened.store().local_identity().unwrap().is_none());
    assert!(
        reopened
            .store()
            .governance()
            .frontier(expected)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        reopened
            .store()
            .pending_restore_material()
            .unwrap()
            .unwrap()
            .nonce(),
        pending.nonce()
    );
}

#[cfg(windows)]
#[tokio::test]
async fn platform_word_restore_returns_pending_instead_of_an_initialized_account() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let result = app.import_account_platform_user(WORDS, None).await.unwrap();
    assert!(result.account().is_none());
    assert!(!result.is_ready());
    let pending = result.pending().unwrap();
    assert_eq!(pending.phase, AccountRestorePhase::Pending);
    assert!(!pending.retrying);
    assert!(app.store().local_identity().unwrap().is_none());
    assert!(
        app.store()
            .governance()
            .frontier(pending.account_id)
            .unwrap()
            .is_empty()
    );
    drop(app);
    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert!(reopened.account_restore_status().unwrap().is_some());
    assert!(reopened.activate_local_account().unwrap().is_none());
}

#[tokio::test]
async fn pending_restore_password_unlocks_exact_credentials_without_creating_an_identity_and_lock_cancels_owner()
 {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    app.import_account(
        WORDS,
        InitialVaultProtector::Password(&VaultPassword::new("restore password")),
    )
    .unwrap();
    let pending = app.store().pending_restore_material().unwrap().unwrap();
    assert!(app.app_password_status().unwrap().password_set());
    assert!(app.app_password_status().unwrap().keys_sealed());
    assert!(matches!(
        app.unlock_app_password(VaultPassword::new("wrong password"), 1)
            .await,
        Err(crate::AppPasswordError::Wrong { .. })
    ));
    assert!(app.app_password_status().unwrap().keys_sealed());
    let after = app
        .app_password_status()
        .unwrap()
        .retry_not_before_ms()
        .saturating_add(1);
    assert_eq!(
        app.unlock_app_password(VaultPassword::new("restore password"), after)
            .await
            .unwrap(),
        crate::AppPasswordEntry::Unlocked
    );
    assert!(!app.app_password_status().unwrap().keys_sealed());
    let keys = app.account_restore.credentials(pending.nonce()).unwrap();
    assert_eq!(keys.root.root().account_id(), pending.status().account_id);
    assert_eq!(keys.device.device().device_id(), pending.status().device_id);
    drop(keys);
    assert!(app.store().local_identity().unwrap().is_none());
    assert!(
        app.store()
            .governance()
            .frontier(pending.status().account_id)
            .unwrap()
            .is_empty()
    );
    let cancel = tokio_util::sync::CancellationToken::new();
    *app.account_restore.cancel.lock().unwrap() = Some(cancel.clone());
    app.lock_pending_account_restore();
    assert!(cancel.is_cancelled());
    assert!(app.app_password_status().unwrap().keys_sealed());
    assert!(app.account_restore.credentials(pending.nonce()).is_none());
}

#[cfg(windows)]
#[tokio::test]
async fn platform_root_and_password_device_pending_restore_use_the_existing_password_gate() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    app.import_account_platform_user(WORDS, Some(&VaultPassword::new("chosen restore password")))
        .await
        .unwrap();
    let pending = app.store().pending_restore_material().unwrap().unwrap();
    assert!(
        !app.app_password_status().unwrap().keys_sealed(),
        "the chosen password opens the exact staged device in memory"
    );
    app.lock_pending_account_restore();
    assert!(app.app_password_status().unwrap().keys_sealed());
    assert!(matches!(
        app.open_platform_restore_credentials(&pending).await,
        Err(crate::AppPasswordError::CurrentRequired)
    ));
    app.unlock_app_password(VaultPassword::new("chosen restore password"), 1)
        .await
        .unwrap();
    assert!(!app.app_password_status().unwrap().keys_sealed());
    assert!(
        app.open_platform_restore_credentials(&pending)
            .await
            .is_ok()
    );
    assert!(app.store().local_identity().unwrap().is_none());
    assert!(!app.account_restore_status().unwrap().unwrap().retrying);
    app.lock_pending_account_restore();
    assert!(app.app_password_status().unwrap().keys_sealed());
}

#[cfg(windows)]
#[tokio::test]
async fn restore_shutdown_joins_cancelled_transport_and_a_new_owner_can_retry_without_false_ready()
{
    let directory = tempfile::tempdir().unwrap();
    let app = std::sync::Arc::new(HubApp::open(Some(directory.path())).unwrap());
    app.import_account_platform_user(WORDS, None).await.unwrap();
    let first = crate::AccountRestoreRuntime::start(
        std::sync::Arc::clone(&app),
        hub_net::EndpointMode::LocalOnly,
    )
    .await
    .unwrap();
    let first_owner = first.owner_generation();
    let mut watch = first.subscribe();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while watch.borrow().phase == AccountRestorePhase::Pending {
            watch.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert_ne!(watch.borrow().phase, AccountRestorePhase::Ready);
    assert!(app.account_restore_status().unwrap().unwrap().retrying);
    assert!(matches!(
        crate::AccountRestoreRuntime::start(
            std::sync::Arc::clone(&app),
            hub_net::EndpointMode::LocalOnly
        )
        .await,
        Err(crate::AccountRestoreError::Busy)
    ));
    tokio::time::timeout(std::time::Duration::from_secs(2), first.shutdown())
        .await
        .unwrap()
        .unwrap();
    assert!(!watch.borrow().retrying);
    assert!(!app.account_restore_status().unwrap().unwrap().retrying);
    assert!(
        !app.store()
            .pending_account_restore()
            .unwrap()
            .unwrap()
            .retrying
    );
    assert!(app.store().local_identity().unwrap().is_none());
    let second = crate::AccountRestoreRuntime::start(
        std::sync::Arc::clone(&app),
        hub_net::EndpointMode::LocalOnly,
    )
    .await
    .unwrap();
    assert!(second.owner_generation() > first_owner);
    assert!(second.status().retrying);
    assert_ne!(second.status().phase, AccountRestorePhase::Ready);
    app.lock_pending_account_restore();
    tokio::time::timeout(std::time::Duration::from_secs(2), second.shutdown())
        .await
        .unwrap()
        .unwrap();
    assert!(!app.account_restore_status().unwrap().unwrap().retrying);
    assert!(app.store().local_identity().unwrap().is_none());
}

#[cfg(windows)]
#[tokio::test]
async fn friend_held_root_history_recovers_authority_without_a_mailbox_but_never_claims_service_ready()
 {
    use hub_net::{EndpointMode, HubDialer, HubProtocol, HubRouterBuilder, write_wire_body};
    use std::{
        sync::Arc,
        time::{Duration, SystemTime, UNIX_EPOCH},
    };
    let now = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
    };
    let owner_dir = tempfile::tempdir().unwrap();
    let holder_dir = tempfile::tempdir().unwrap();
    let restore_dir = tempfile::tempdir().unwrap();
    let owner = Arc::new(HubApp::open(Some(owner_dir.path())).unwrap());
    owner
        .create_seeded_account_fixture(WORDS, InitialVaultProtector::WindowsUser)
        .unwrap();
    let old_identity = owner.store().local_identity().unwrap().unwrap();
    let owner_node = owner
        .unlock_local_device_windows()
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let card = owner_node
        .prepare_local_hub_card(&owner, now())
        .unwrap()
        .card()
        .clone();
    let old_governance = crate::pairing_authorization::load_current_governance(
        owner.store(),
        old_identity.account_id(),
    )
    .unwrap()
    .operations()
    .to_vec();
    owner
        .mailbox_resources
        .close_from(owner_node.endpoint().id());
    owner_node.shutdown().await;
    let holder = Arc::new(HubApp::open(Some(holder_dir.path())).unwrap());
    holder
        .create_account(InitialVaultProtector::WindowsUser)
        .unwrap();
    let holder_identity = holder.store().local_identity().unwrap().unwrap();
    holder.import_hub_card(&card).unwrap();
    let held_governance = holder
        .store()
        .peer_governance()
        .snapshot(holder_identity.account_id(), old_identity.account_id())
        .unwrap()
        .unwrap();
    let held_card = holder
        .store()
        .hub_cards()
        .current(old_identity.account_id())
        .unwrap()
        .unwrap();
    // Retain the exact evidence commitment the offline holder serves, before
    // the restore appends its pending authorization and device activation.
    let held_commitment =
        hub_core::manifest_authority::ManifestAuthorityCommitment::from_manifest_and_envelopes(
            held_card.manifest(),
            &held_governance.operations,
        )
        .unwrap();
    let holder_node = holder
        .unlock_local_device_windows()
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let holder_router = HubRouterBuilder::new(holder_node.endpoint().clone())
        .accept_handler(
            HubProtocol::FriendRecovery,
            crate::account_restore::friends::history_handler(
                Arc::clone(&holder),
                holder_identity.account_id(),
                holder_identity.iroh_endpoint_id(),
            ),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let restored = Arc::new(HubApp::open(Some(restore_dir.path())).unwrap());
    let staged = restored
        .import_account_platform_user(WORDS, None)
        .await
        .unwrap()
        .pending()
        .unwrap()
        .clone();
    let nonce = restored
        .store()
        .pending_restore_material()
        .unwrap()
        .unwrap()
        .nonce();
    let runtime =
        crate::AccountRestoreRuntime::start(Arc::clone(&restored), EndpointMode::LocalOnly)
            .await
            .unwrap();
    let (signing_public_key, encryption_public_key) = {
        let credentials = restored.account_restore.credentials(nonce).unwrap();
        let device = credentials.device.device();
        (
            device.signing_key().public_key(),
            device.encryption_key().public_key(),
        )
    };
    let holder_addr = holder_node.endpoint().addr();
    let (direct_addresses, relay_urls) =
        crate::account_restore::friends::route_hints(holder_node.endpoint());
    // An observed holder dial-back reaches the actual pending transport; its hint
    // grants no history authority. The following root-read must verify the closure.
    tokio::time::timeout(Duration::from_secs(90), async {
        loop {
            if restored.store().local_identity().unwrap().is_some() {
                break;
            }
            if let Some(destination) = runtime.active_endpoint_addr()
                && let Ok(connection) = HubDialer::new(HubProtocol::RestoreRendezvous)
                    .connect(holder_node.endpoint(), destination)
                    .await
                && let Ok(mut stream) = connection.open_bi().await
            {
                let hint = friend_hint(
                    holder_identity.account_id(),
                    staged.endpoint_id,
                    nonce,
                    holder_identity.iroh_endpoint_id(),
                    (direct_addresses.clone(), relay_urls.clone()),
                    None,
                );
                if write_wire_body(
                    stream.send_mut(),
                    &hint,
                    hub_net::ProtocolLimits::for_protocol(HubProtocol::RestoreRendezvous)
                        .frame_write_timeout,
                )
                .await
                .is_ok()
                {
                    // Keep the authenticated connection alive until the
                    // receiver has consumed the complete hint and queued
                    // its candidate, exactly as the production dial-back.
                    if stream.finish_request().is_ok() {
                        let _ = stream
                            .require_response_end(
                                hub_net::ProtocolLimits::for_protocol(
                                    HubProtocol::RestoreRendezvous,
                                )
                                .frame_read_timeout,
                            )
                            .await;
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap_or_else(|error| {
        panic!(
            "friend-held authority did not install: {error}; status={:?}",
            runtime.status()
        )
    });
    let installed = restored.store().local_identity().unwrap().unwrap();
    assert_eq!(installed.account_id(), old_identity.account_id());
    assert_eq!(installed.device_id(), staged.device_id);
    assert_ne!(installed.device_id(), old_identity.device_id());
    let recovered =
        crate::pairing_authorization::load_current_governance(restored.store(), staged.account_id)
            .unwrap();
    for operation in &old_governance {
        assert!(
            recovered
                .operations()
                .iter()
                .any(|present| present == operation)
        );
    }
    assert_eq!(recovered.operations().len(), old_governance.len() + 2);
    let added = recovered
        .operations()
        .iter()
        .filter(|operation| !old_governance.iter().any(|old| old == *operation))
        .collect::<Vec<_>>();
    assert_eq!(added.len(), 2);
    let authorization = added
        .iter()
        .copied()
        .find(|operation| {
            operation.unsigned.id_body.action_kind
                == hub_core::wire::GovernanceActionKind::AUTHORIZE
        })
        .unwrap();
    let activation = added
        .iter()
        .copied()
        .find(|operation| {
            operation.unsigned.id_body.action_kind
                == hub_core::wire::GovernanceActionKind::DEVICE_ACTIVATED
        })
        .unwrap();
    assert_eq!(
        authorization.signer,
        hub_core::governance::GovernanceSigner::Root
    );
    assert_eq!(authorization.unsigned.id_body.action_schema_version, 2);
    assert_eq!(authorization.unsigned.id_body.account_id, staged.account_id);
    assert_eq!(
        authorization.unsigned.id_body.parents.as_slice(),
        held_commitment.target_governance_heads.as_slice()
    );
    let authorized: hub_core::governance::DeviceAuthorizedPayload =
        hub_core::codec::decode_canonical_body(
            authorization.unsigned.id_body.action_payload.as_slice(),
        )
        .unwrap();
    assert_eq!(authorized.device_id, staged.device_id);
    assert_eq!(authorized.device_generation, staged.device_generation);
    assert_eq!(authorized.device_generation, installed.device_generation());
    assert_eq!(authorized.signing_public_key, signing_public_key);
    assert_eq!(authorized.encryption_public_key, encryption_public_key);
    assert_eq!(authorized.iroh_endpoint_id, staged.endpoint_id);
    assert_eq!(held_card.manifest().id_body.account_id, staged.account_id);
    hub_crypto::verify_governance_operation_crypto(staged.account_id, authorization).unwrap();
    assert_eq!(
        installed.governance_op_id(),
        authorization.unsigned.governance_op_id
    );
    assert_eq!(
        activation.signer,
        hub_core::governance::GovernanceSigner::Device {
            signing_public_key: authorized.signing_public_key,
        }
    );
    assert_eq!(activation.unsigned.id_body.account_id, staged.account_id);
    assert_eq!(
        activation.unsigned.id_body.parents.as_slice(),
        &[authorization.unsigned.governance_op_id]
    );
    assert_eq!(
        activation.unsigned.id_body.logical_height,
        authorization
            .unsigned
            .id_body
            .logical_height
            .checked_add(1)
            .unwrap()
    );
    let activated: hub_core::governance::DeviceActivatedPayload =
        hub_core::codec::decode_canonical_body(
            activation.unsigned.id_body.action_payload.as_slice(),
        )
        .unwrap();
    assert_eq!(activated.account_id, staged.account_id);
    assert_eq!(activated.device_id, authorized.device_id);
    assert_eq!(activated.device_generation, authorized.device_generation);
    assert_eq!(
        activated.authorization_op_id,
        authorization.unsigned.governance_op_id
    );
    assert_eq!(
        activated.bootstrap_hash,
        hub_core::governance::derive_device_restore_install_hash(authorization, &held_commitment)
            .unwrap()
    );
    let reduction = recovered.complete().reduction();
    for operation in added {
        hub_crypto::verify_governance_operation_crypto(staged.account_id, operation).unwrap();
        assert!(
            reduction
                .accepted
                .iter()
                .any(|node| { node.governance_op_id == operation.unsigned.governance_op_id })
        );
    }
    let generation = reduction
        .devices
        .iter()
        .find(|device| device.device_id == staged.device_id)
        .unwrap()
        .generations
        .iter()
        .find(|generation| generation.device_generation == authorized.device_generation)
        .unwrap();
    assert!(generation.active);
    assert!(!generation.pending);
    assert_eq!(generation.authorization.as_ref(), Some(&authorized));
    assert_eq!(
        generation.selected_authorization_id,
        Some(authorization.unsigned.governance_op_id)
    );
    assert_eq!(
        generation.activation_id,
        Some(activation.unsigned.governance_op_id)
    );
    assert_ne!(runtime.status().phase, AccountRestorePhase::Ready);
    assert_ne!(
        restored.account_restore_status().unwrap().unwrap().phase,
        AccountRestorePhase::Ready
    );
    // The mailbox is still unavailable; identity recovery is not a hosted-service acknowledgement.
    let mut progress = runtime.subscribe();
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            if progress.borrow().phase == AccountRestorePhase::Incomplete
                && progress.borrow().reason == Some(crate::AccountRestoreReason::MailboxUnavailable)
            {
                break;
            }
            progress.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    runtime.shutdown().await.unwrap();
    assert!(!restored.account_restore_status().unwrap().unwrap().retrying);
    holder_router.shutdown().await.unwrap();
    holder_node.shutdown().await;
    drop(restored);
    let reopened = HubApp::open(Some(restore_dir.path())).unwrap();
    assert_eq!(reopened.store().local_identity().unwrap(), Some(installed));
    assert_ne!(
        reopened.account_restore_status().unwrap().unwrap().phase,
        AccountRestorePhase::Ready
    );
    assert!(holder_addr.ip_addrs().next().is_some());
}

/// The hint the friend `holder` sends the restore of [`WORDS`] at `claimant` under `nonce`,
/// proven with the grant the words derive for that friend.
#[cfg(windows)]
fn friend_hint(
    holder: hub_core::ids::AccountId,
    claimant: hub_core::ids::IrohEndpointId,
    nonce: [u8; 32],
    holder_endpoint: hub_core::ids::IrohEndpointId,
    routes: (
        hub_core::manifest::DirectAddresses,
        hub_core::manifest::RelayUrls,
    ),
    newest_backup: Option<hub_core::account_backup::AccountBackupVersion>,
) -> hub_core::restore_locator::RecoveryHolderHint {
    let secrets = AccountMnemonic::import(WORDS)
        .unwrap()
        .derive_restore_rendezvous()
        .unwrap();
    let mut grant = secrets.grant_for(holder).unwrap();
    grant.newest_backup = newest_backup;
    let issued_at_ms = hub_core::time::unix_now_ms_saturating();
    let locator = hub_core::restore_locator::RestoreLocatorBody {
        ext: Default::default(),
        version: hub_core::wire::WireVersion::new(),
        account_id: secrets.account_id(),
        claimant_endpoint_id: claimant,
        nonce,
        issued_at_ms,
        expires_at_ms: issued_at_ms + 60_000,
        direct_addresses: hub_core::manifest::DirectAddresses::new(vec![]).unwrap(),
        relay_urls: hub_core::manifest::RelayUrls::new(vec![]).unwrap(),
    };
    crate::account_restore::friends::holder_hint(&grant, &locator, holder_endpoint, routes)
}

/// The restore publishes its locator under the key the recovery words derive -- never under
/// the account id -- and, once the mailbox failed, keeps listening for the locator's whole
/// lifetime: a friend that finds the locator well past the old ten-second window still gets
/// through with its grant, and the restore installs the friend-held history.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_friend_finds_the_restore_by_its_sealed_locator_for_the_whole_lifetime() {
    use hub_net::{
        EndpointMode, HubProtocol, HubRouterBuilder,
        short_code_registry::{MemoryShortCodeRegistry, ShortCodeRegistry},
    };
    use std::{
        sync::Arc,
        time::{Duration, SystemTime, UNIX_EPOCH},
    };
    let now = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
    };
    let owner_dir = tempfile::tempdir().unwrap();
    let holder_dir = tempfile::tempdir().unwrap();
    let restore_dir = tempfile::tempdir().unwrap();
    let owner = Arc::new(HubApp::open(Some(owner_dir.path())).unwrap());
    owner
        .create_seeded_account_fixture(WORDS, InitialVaultProtector::WindowsUser)
        .unwrap();
    let old_identity = owner.store().local_identity().unwrap().unwrap();
    let owner_node = owner
        .unlock_local_device_windows()
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let card = owner_node
        .prepare_local_hub_card(&owner, now())
        .unwrap()
        .card()
        .clone();
    owner
        .mailbox_resources
        .close_from(owner_node.endpoint().id());
    owner_node.shutdown().await;
    let holder = Arc::new(HubApp::open(Some(holder_dir.path())).unwrap());
    holder
        .create_account(InitialVaultProtector::WindowsUser)
        .unwrap();
    let holder_identity = holder.store().local_identity().unwrap().unwrap();
    holder.import_hub_card(&card).unwrap();
    let holder_node = holder
        .unlock_local_device_windows()
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let holder_router = HubRouterBuilder::new(holder_node.endpoint().clone())
        .accept_handler(
            HubProtocol::FriendRecovery,
            crate::account_restore::friends::history_handler(
                Arc::clone(&holder),
                holder_identity.account_id(),
                holder_identity.iroh_endpoint_id(),
            ),
        )
        .unwrap()
        .spawn()
        .unwrap();

    let registry = Arc::new(MemoryShortCodeRegistry::default());
    let restored = Arc::new(HubApp::open(Some(restore_dir.path())).unwrap());
    restored
        .short_codes()
        .use_registry(Arc::clone(&registry) as Arc<dyn ShortCodeRegistry>);
    restored
        .import_account_platform_user(WORDS, None)
        .await
        .unwrap();
    let runtime =
        crate::AccountRestoreRuntime::start(Arc::clone(&restored), EndpointMode::LocalOnly)
            .await
            .unwrap();
    tokio::time::timeout(Duration::from_secs(30), async {
        while registry.record_count() == 0 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the restore published its locator");
    let secrets = AccountMnemonic::import(WORDS)
        .unwrap()
        .derive_restore_rendezvous()
        .unwrap();
    assert_eq!(
        registry
            .resolve_packet(old_identity.account_id().as_bytes())
            .await
            .unwrap(),
        None,
        "nothing lives under the account id"
    );
    assert!(
        registry
            .resolve_packet(&secrets.locator_key())
            .await
            .unwrap()
            .is_some()
    );

    // Well past the ten seconds a restore used to wait for friends after the mailbox failed.
    tokio::time::sleep(Duration::from_secs(16)).await;
    assert!(restored.store().local_identity().unwrap().is_none());
    assert!(runtime.active_endpoint_addr().is_some());
    // Without a grant from these words, a lookup finds nothing it can open.
    let stranger = AccountMnemonic::import(
        "legal winner thank year wave sausage worth useful legal winner thank yellow",
    )
    .unwrap()
    .derive_restore_rendezvous()
    .unwrap()
    .grant_for(holder_identity.account_id())
    .unwrap();
    assert_eq!(
        crate::account_restore::friends::probe(
            Arc::clone(&registry) as Arc<dyn ShortCodeRegistry>,
            holder_node.endpoint().clone(),
            stranger,
        )
        .await,
        Ok(crate::account_restore::friends::ProbeOutcome::NoRestore)
    );
    let grant = secrets.grant_for(holder_identity.account_id()).unwrap();
    assert_eq!(
        crate::account_restore::friends::probe(
            Arc::clone(&registry) as Arc<dyn ShortCodeRegistry>,
            holder_node.endpoint().clone(),
            grant,
        )
        .await,
        Ok(crate::account_restore::friends::ProbeOutcome::Offered)
    );
    tokio::time::timeout(Duration::from_secs(90), async {
        while restored.store().local_identity().unwrap().is_none() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap_or_else(|error| {
        panic!(
            "friend-held authority did not install: {error}; status={:?}",
            runtime.status()
        )
    });
    let installed = restored.store().local_identity().unwrap().unwrap();
    assert_eq!(installed.account_id(), old_identity.account_id());
    runtime.shutdown().await.unwrap();
    holder_router.shutdown().await.unwrap();
    holder_node.shutdown().await;
}

/// Sends `hint` from `holder` to the restore's current endpoint; whether the restoring device
/// took it.
#[cfg(windows)]
async fn send_friend_hint(
    runtime: &crate::AccountRestoreRuntime,
    holder: &hub_net::IrohEndpoint,
    hint: &hub_core::restore_locator::RecoveryHolderHint,
) -> bool {
    let Some(destination) = runtime.active_endpoint_addr() else {
        return false;
    };
    send_friend_hint_to(destination, holder, hint).await
}

#[cfg(windows)]
async fn send_friend_hint_to(
    destination: hub_net::IrohEndpointAddr,
    holder: &hub_net::IrohEndpoint,
    hint: &hub_core::restore_locator::RecoveryHolderHint,
) -> bool {
    use hub_net::{HubDialer, HubProtocol, ProtocolLimits, write_wire_body};
    let Ok(connection) = HubDialer::new(HubProtocol::RestoreRendezvous)
        .connect(holder, destination)
        .await
    else {
        return false;
    };
    let Ok(mut stream) = connection.open_bi().await else {
        return false;
    };
    let limits = ProtocolLimits::for_protocol(HubProtocol::RestoreRendezvous);
    write_wire_body(stream.send_mut(), hint, limits.frame_write_timeout)
        .await
        .is_ok()
        && stream.finish_request().is_ok()
        && stream
            .require_response_end(limits.frame_read_timeout)
            .await
            .is_ok()
}

/// A mailbox that takes the connection and never answers.
#[cfg(windows)]
#[derive(Debug)]
struct SilentMailbox;

#[cfg(windows)]
impl hub_net::HubProtocolHandler for SilentMailbox {
    async fn accept(
        &self,
        connection: hub_net::HubConnection,
    ) -> Result<(), hub_net::ProtocolAcceptError> {
        let _held = connection;
        std::future::pending::<()>().await;
        Ok(())
    }
}

/// #32 (was Finding 7): the restore publishes its locator at once, beside the mailbox read, so
/// trusted friends are asked even when the mailbox answers.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_locator_goes_out_while_the_mailbox_may_still_answer() {
    use hub_net::{
        EndpointMode, HubProtocol, HubRouterBuilder,
        short_code_registry::{MemoryShortCodeRegistry, ShortCodeRegistry},
    };
    use std::{sync::Arc, time::Duration};
    let mailbox_endpoint = hub_net::EndpointConfig::new(
        hub_net::IrohSecretKey::from_bytes(&[0x71; 32]),
        EndpointMode::LocalOnly,
    )
    .bind()
    .await
    .unwrap();
    let mailbox_router = HubRouterBuilder::new(mailbox_endpoint.clone())
        .accept_handler(HubProtocol::Mailbox, SilentMailbox)
        .unwrap()
        .spawn()
        .unwrap();
    let restore_dir = tempfile::tempdir().unwrap();
    let registry = Arc::new(MemoryShortCodeRegistry::default());
    let restored = Arc::new(HubApp::open(Some(restore_dir.path())).unwrap());
    restored
        .short_codes()
        .use_registry(Arc::clone(&registry) as Arc<dyn ShortCodeRegistry>);
    restored
        .import_account_platform_user(WORDS, None)
        .await
        .unwrap();
    let runtime =
        crate::AccountRestoreRuntime::start(Arc::clone(&restored), EndpointMode::LocalOnly)
            .await
            .unwrap();
    tokio::time::timeout(Duration::from_secs(30), async {
        while runtime.active_endpoint_addr().is_none() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(
        runtime.status().phase,
        AccountRestorePhase::FetchingHistory,
        "the mailbox read is still waiting"
    );
    // #32: a working mailbox must not keep the trusted friends from being asked.
    assert_eq!(
        registry.record_count(),
        1,
        "the locator goes out beside the mailbox read"
    );
    runtime.shutdown().await.unwrap();
    mailbox_router.shutdown().await.unwrap();
    mailbox_endpoint.close().await;
}

/// Finding 8: after the first verified friend history, the restore waits a short grace window
/// for other friends and installs the freshest history. A former friend serving an older
/// history that still verifies does not roll the account back.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_freshest_friend_history_wins_the_grace_window() {
    use hub_net::{EndpointMode, HubProtocol, HubRouterBuilder};
    use std::{
        sync::Arc,
        time::{Duration, SystemTime, UNIX_EPOCH},
    };
    let now = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
    };
    let owner_dir = tempfile::tempdir().unwrap();
    let owner = Arc::new(HubApp::open(Some(owner_dir.path())).unwrap());
    owner
        .create_seeded_account_fixture(WORDS, InitialVaultProtector::WindowsUser)
        .unwrap();
    let account = owner
        .store()
        .local_identity()
        .unwrap()
        .unwrap()
        .account_id();
    let owner_node = owner
        .unlock_local_device_windows()
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let older_card = owner_node
        .prepare_local_hub_card(&owner, now())
        .unwrap()
        .card()
        .clone();
    // The account moves on: its root authorizes another device.
    let root = AccountMnemonic::import(WORDS)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let loaded = crate::rebuild::load_governance(owner.store(), account).unwrap();
    let height = loaded
        .operations
        .iter()
        .map(|operation| operation.unsigned.id_body.logical_height)
        .max()
        .unwrap()
        + 1;
    let sibling = hub_crypto::DeviceKeyBundle::generate(1, &mut hub_crypto::OsEntropy).unwrap();
    let newer_op = root
        .authorize_device(
            &sibling,
            hub_core::ids::IrohEndpointId::from_bytes(
                *hub_net::IrohSecretKey::from_bytes(&[245; 32])
                    .public()
                    .as_bytes(),
            ),
            hub_core::governance::GovernanceRefs::new(loaded.frontier.clone()).unwrap(),
            height,
        )
        .unwrap();
    let mut operations = loaded.operations.clone();
    operations.push(newer_op.clone());
    let manifest = hub_viewbase::validate_complete_governance(account, &operations)
        .unwrap()
        .authority_snapshot()
        .unwrap()
        .manifest()
        .clone();
    let mut catalog = hub_viewbase::ManifestCatalog::new();
    catalog.validate_and_insert(&manifest, &operations).unwrap();
    owner
        .store()
        .append_governance_with_manifest(
            &newer_op,
            &loaded.frontier,
            &catalog.validated_manifest(manifest.manifest_id).unwrap(),
        )
        .unwrap();
    owner.rebuild_current_account_authority(account).unwrap();
    owner.rebuild_account_view(account).unwrap();
    let newer_card = owner_node
        .prepare_local_hub_card(&owner, now())
        .unwrap()
        .card()
        .clone();
    owner
        .mailbox_resources
        .close_from(owner_node.endpoint().id());
    owner_node.shutdown().await;

    // Two friends: one kept the older history, the other the newer.
    let mut holders = Vec::new();
    for card in [&older_card, &newer_card] {
        let dir = tempfile::tempdir().unwrap();
        let holder = Arc::new(HubApp::open(Some(dir.path())).unwrap());
        holder
            .create_account(InitialVaultProtector::WindowsUser)
            .unwrap();
        holder.import_hub_card(card).unwrap();
        let identity = holder.store().local_identity().unwrap().unwrap();
        let node = holder
            .unlock_local_device_windows()
            .unwrap()
            .bind(EndpointMode::LocalOnly)
            .await
            .unwrap();
        let router = HubRouterBuilder::new(node.endpoint().clone())
            .accept_handler(
                HubProtocol::FriendRecovery,
                crate::account_restore::friends::history_handler(
                    Arc::clone(&holder),
                    identity.account_id(),
                    identity.iroh_endpoint_id(),
                ),
            )
            .unwrap()
            .spawn()
            .unwrap();
        holders.push((dir, holder, identity, node, router));
    }

    let restore_dir = tempfile::tempdir().unwrap();
    let restored = Arc::new(HubApp::open(Some(restore_dir.path())).unwrap());
    let staged = restored
        .import_account_platform_user(WORDS, None)
        .await
        .unwrap()
        .pending()
        .unwrap()
        .clone();
    let nonce = restored
        .store()
        .pending_restore_material()
        .unwrap()
        .unwrap()
        .nonce();
    let runtime =
        crate::AccountRestoreRuntime::start(Arc::clone(&restored), EndpointMode::LocalOnly)
            .await
            .unwrap();
    let floor = hub_core::account_backup::AccountBackupVersion {
        counter: 23,
        author_device_id: hub_core::ids::DeviceId::from_bytes([5; 32]),
    };
    restored.account_restore.backup_anchor.fail_next_raise();
    let hint = |index: usize| {
        let (_, _, identity, node, _) = &holders[index];
        friend_hint(
            identity.account_id(),
            staged.endpoint_id,
            nonce,
            identity.iroh_endpoint_id(),
            crate::account_restore::friends::route_hints(node.endpoint()),
            (index == 0).then_some(floor),
        )
    };
    // The friend with the older history answers first.
    tokio::time::timeout(Duration::from_secs(30), async {
        while !send_friend_hint(&runtime, holders[0].3.endpoint(), &hint(0)).await {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("the older friend's hint was taken");
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert!(
        restored.store().local_identity().unwrap().is_none(),
        "the first friend history waits out the grace window"
    );
    tokio::time::timeout(Duration::from_secs(10), async {
        while !send_friend_hint(&runtime, holders[1].3.endpoint(), &hint(1)).await {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("the newer friend's hint was taken");
    tokio::time::timeout(Duration::from_secs(90), async {
        while restored.store().local_identity().unwrap().is_none() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap_or_else(|error| {
        panic!(
            "friend-held authority did not install: {error}; status={:?}",
            runtime.status()
        )
    });
    let recovered =
        crate::pairing_authorization::load_current_governance(restored.store(), account).unwrap();
    let journal = restored.store().account_backup_adoptions();
    let binding = journal.restore_identity(account).unwrap();
    assert_eq!(journal.restore_anchor(binding).unwrap(), Some(floor));
    assert!(
        recovered.operations().contains(&newer_op),
        "the newer history won"
    );
    runtime.shutdown().await.unwrap();
    for (_dir, _holder, _identity, node, router) in holders {
        router.shutdown().await.unwrap();
        node.shutdown().await;
    }
}

#[cfg(windows)]
pub(crate) struct JoinedFriendRestoreFixture {
    _dirs: [tempfile::TempDir; 3],
    pub(crate) restored: std::sync::Arc<HubApp>,
    pub(crate) runtime: crate::AccountRestoreRuntime,
    holder: std::sync::Arc<HubApp>,
    pub(crate) holder_node: crate::local_device::LocalDeviceNode,
    pub(crate) holder_router: hub_net::HubRouter,
    holder_identity: hub_store::LocalIdentity,
    holder_addr: hub_net::IrohEndpointAddr,
    nonce: [u8; 32],
    old_governance: Vec<hub_core::governance::GovernanceEnvelope>,
    /// The lost device's exported backup, when the fixture was asked for one.
    owner_backup: Option<Vec<u8>>,
}

#[cfg(windows)]
pub(crate) async fn joined_friend_restore_fixture() -> JoinedFriendRestoreFixture {
    joined_friend_restore_fixture_with(None, false).await
}

/// With `backup`, the lost device first sets a profile and exports an account backup.
#[cfg(windows)]
async fn joined_friend_restore_fixture_with(
    mut service: Option<&mut crate::service_test_support::CurrentService>,
    backup: bool,
) -> JoinedFriendRestoreFixture {
    use hub_net::{EndpointMode, HubDialer, HubProtocol, HubRouterBuilder, write_wire_body};
    use std::{
        sync::Arc,
        time::{Duration, SystemTime, UNIX_EPOCH},
    };
    let now = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
    };
    let owner_dir = tempfile::tempdir().unwrap();
    let holder_dir = tempfile::tempdir().unwrap();
    let restore_dir = tempfile::tempdir().unwrap();
    let owner = Arc::new(HubApp::open(Some(owner_dir.path())).unwrap());
    owner
        .create_seeded_account_fixture(WORDS, InitialVaultProtector::WindowsUser)
        .unwrap();
    let old_identity = owner.store().local_identity().unwrap().unwrap();
    let owner_backup = if backup {
        owner
            .profile_authoring()
            .set(
                owner
                    .unlock_local_device_windows()
                    .unwrap()
                    .signing_device(),
                crate::ProfileUpdate {
                    display_name: hub_core::bounded::BoundedString::new(
                        "Restored from backup".to_owned(),
                    )
                    .unwrap(),
                    about: None,
                    status: None,
                    avatar: crate::ProfileAvatarUpdate::Remove,
                    banner: crate::ProfileBannerUpdate::Remove,
                    automated: None,
                },
                now(),
            )
            .unwrap();
        let root = owner.unlock_local_root_platform_user().await.unwrap();
        let exported = owner
            .export_account_state(
                Some(&root),
                backup_fixture_preferences(),
                &mut hub_crypto::OsEntropy,
            )
            .unwrap()
            .bytes()
            .to_vec();
        root.lock();
        Some(exported)
    } else {
        None
    };
    let owner_node = owner
        .unlock_local_device_windows()
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    if let Some(service) = service.as_deref_mut() {
        let root = owner.unlock_local_root_windows().unwrap();
        service.bootstrap(&owner, &owner_node, &root).await;
        service.pause().await;
    }
    let card = owner_node
        .prepare_local_hub_card(&owner, now())
        .unwrap()
        .card()
        .clone();
    let old_governance = crate::pairing_authorization::load_current_governance(
        owner.store(),
        old_identity.account_id(),
    )
    .unwrap()
    .operations()
    .to_vec();
    owner
        .mailbox_resources
        .close_from(owner_node.endpoint().id());
    owner_node.shutdown().await;
    let holder = Arc::new(HubApp::open(Some(holder_dir.path())).unwrap());
    holder
        .create_account(InitialVaultProtector::WindowsUser)
        .unwrap();
    let holder_identity = holder.store().local_identity().unwrap().unwrap();
    holder.import_hub_card(&card).unwrap();
    assert!(
        holder
            .store()
            .peer_governance()
            .snapshot(holder_identity.account_id(), old_identity.account_id())
            .unwrap()
            .is_some()
    );
    let holder_node = holder
        .unlock_local_device_windows()
        .unwrap()
        .bind(EndpointMode::LocalOnly)
        .await
        .unwrap();
    let holder_router = HubRouterBuilder::new(holder_node.endpoint().clone())
        .accept_handler(
            HubProtocol::FriendRecovery,
            crate::account_restore::friends::history_handler(
                Arc::clone(&holder),
                holder_identity.account_id(),
                holder_identity.iroh_endpoint_id(),
            ),
        )
        .unwrap()
        .spawn()
        .unwrap();
    let password = VaultPassword::new("joined-local-handoff");
    let restored = Arc::new(HubApp::open(Some(restore_dir.path())).unwrap());
    if let Some(service) = service.as_deref() {
        service.configure(&restored);
    }
    let staged = restored
        .import_account_platform_user(WORDS, Some(&password))
        .await
        .unwrap()
        .pending()
        .unwrap()
        .clone();
    let nonce = restored
        .store()
        .pending_restore_material()
        .unwrap()
        .unwrap()
        .nonce();
    let runtime =
        crate::AccountRestoreRuntime::start(Arc::clone(&restored), EndpointMode::LocalOnly)
            .await
            .unwrap();
    let holder_addr = holder_node.endpoint().addr();
    let (direct_addresses, relay_urls) =
        crate::account_restore::friends::route_hints(holder_node.endpoint());
    // An observed holder dial-back reaches the actual pending transport; its hint
    // grants no history authority. The following root-read must verify the closure.
    tokio::time::timeout(Duration::from_secs(90), async {
        loop {
            if restored.store().local_identity().unwrap().is_some() {
                break;
            }
            if let Some(destination) = runtime.active_endpoint_addr()
                && let Ok(connection) = HubDialer::new(HubProtocol::RestoreRendezvous)
                    .connect(holder_node.endpoint(), destination)
                    .await
                && let Ok(mut stream) = connection.open_bi().await
            {
                let hint = friend_hint(
                    holder_identity.account_id(),
                    staged.endpoint_id,
                    nonce,
                    holder_identity.iroh_endpoint_id(),
                    (direct_addresses.clone(), relay_urls.clone()),
                    None,
                );
                if write_wire_body(
                    stream.send_mut(),
                    &hint,
                    hub_net::ProtocolLimits::for_protocol(HubProtocol::RestoreRendezvous)
                        .frame_write_timeout,
                )
                .await
                .is_ok()
                {
                    // Keep the authenticated connection alive until the
                    // receiver has consumed the complete hint and queued
                    // its candidate, exactly as the production dial-back.
                    if stream.finish_request().is_ok() {
                        let _ = stream
                            .require_response_end(
                                hub_net::ProtocolLimits::for_protocol(
                                    HubProtocol::RestoreRendezvous,
                                )
                                .frame_read_timeout,
                            )
                            .await;
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap_or_else(|error| {
        panic!(
            "friend-held authority did not install: {error}; status={:?}",
            runtime.status()
        )
    });
    let mut progress = runtime.subscribe();
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            if progress.borrow().phase == AccountRestorePhase::Incomplete
                && progress.borrow().reason == Some(crate::AccountRestoreReason::MailboxUnavailable)
            {
                break;
            }
            progress.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    JoinedFriendRestoreFixture {
        _dirs: [owner_dir, holder_dir, restore_dir],
        restored,
        runtime,
        holder,
        holder_node,
        holder_router,
        holder_identity,
        holder_addr,
        nonce,
        old_governance,
        owner_backup,
    }
}

#[cfg(windows)]
fn backup_fixture_preferences() -> hub_core::account_state_export::ExportPreferences {
    use hub_core::bounded::{BoundedString, BoundedVec};
    hub_core::account_state_export::ExportPreferences {
        language: BoundedString::new("en".to_owned()).unwrap(),
        theme: BoundedString::new("dark".to_owned()).unwrap(),
        requests_with_code: None,
        requests_from_spaces: None,
        protect_trusted_friends: None,
        nicknames: BoundedVec::new(Vec::new()).unwrap(),
        spaces: BoundedVec::new(Vec::new()).unwrap(),
        desktop_documents: BoundedVec::new(Vec::new()).unwrap(),
        ext: hub_core::codec::OpaqueExtensions::default(),
    }
}

/// R-PAIR-5 then P-ACCOUNT-BACKUP: the restored device adopts the lost device's exported
/// file. Its original profile record verifies under the recovered governance and applies;
/// nothing in the file authorizes a device or changes the recovered governance.
#[cfg(windows)]
#[tokio::test]
async fn restored_device_adopts_the_lost_devices_backup_without_new_authority() {
    use tokio::time::{Duration, timeout};
    timeout(Duration::from_secs(180), async {
        let fixture = joined_friend_restore_fixture_with(None, true).await;
        let backup = fixture.owner_backup.clone().unwrap();
        let restored = &fixture.restored;
        let identity = restored.store().local_identity().unwrap().unwrap();
        let frontier = restored
            .store()
            .governance()
            .frontier(identity.account_id())
            .unwrap();
        let root = restored
            .unlock_local_root_with_password(
                VaultPassword::new("joined-local-handoff"),
                hub_core::time::unix_now_ms_saturating(),
            )
            .await
            .unwrap();
        assert!(restored.open_restore_backup_search(hub_core::time::unix_now_ms_saturating()));
        restored
            .offer_retrieved_backup_for_restore(&backup)
            .unwrap();
        let held = restored.pending_account_backup_adoption().unwrap().unwrap();
        let (adoption, decision) = restored
            .adopt_restore_account_backup(&root, &backup, held.ciphertext_hash)
            .unwrap();
        assert_eq!(
            adoption.relation,
            crate::AccountBackupVersionRelation::Current
        );
        assert_eq!(
            restored.restore_attempt_source(),
            Some(hub_store::RestoreAttemptSource::Friend)
        );
        assert!(adoption.account_records_merged > 0);
        assert!(adoption.preferences.is_some());
        let view = restored.current_checkpoint(identity.account_id()).unwrap();
        assert_eq!(
            view.snapshot.id_body.profile.unwrap().display_name.as_str(),
            "Restored from backup"
        );
        assert_eq!(restored.store().local_identity().unwrap(), Some(identity));
        assert_eq!(
            restored
                .store()
                .governance()
                .frontier(identity.account_id())
                .unwrap(),
            frontier
        );
        // The next export of the restored device reserves above the adopted version.
        let floor = restored
            .store()
            .own_account_backup_versions()
            .state(identity.account_id())
            .unwrap()
            .signed_floor
            .unwrap();
        assert_eq!(floor.version, adoption.version);
        assert!(restored.finish_account_backup_reviewed(&decision).unwrap());
        root.lock();
        fixture.holder_router.shutdown().await.unwrap();
        fixture.holder_node.shutdown().await;
        fixture.runtime.shutdown().await.unwrap();
    })
    .await
    .unwrap();
}

/// #32: after "continue without backup" the search keeps its locator live; a trusted friend
/// that looks it up later (a request it sees from this account makes it look at once) is asked
/// for the copy it holds, which waits for the person's yes and then installs.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restored_device_finds_and_installs_its_trusted_friends_backup() {
    use crate::account_restore::{backup_search::PreparedRestoreBackupSearch, friends};
    use hub_net::{
        EndpointMode, HubProtocol, HubRouterBuilder,
        short_code_registry::{MemoryShortCodeRegistry, ShortCodeRegistry},
    };
    use std::{
        sync::Arc,
        time::{Duration, SystemTime, UNIX_EPOCH},
    };
    tokio::time::timeout(Duration::from_secs(240), async {
        let fixture = joined_friend_restore_fixture_with(None, true).await;
        let backup = fixture.owner_backup.clone().unwrap();
        let restored = Arc::clone(&fixture.restored);
        let identity = restored.store().local_identity().unwrap().unwrap();
        fixture.runtime.shutdown().await.unwrap();
        // The router's shutdown closed the friend's endpoint: it comes back with its backup
        // service too.
        fixture.holder_router.shutdown().await.unwrap();
        fixture.holder_node.shutdown().await;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        let holder = Arc::clone(&fixture.holder);
        let holder_account = fixture.holder_identity.account_id();
        let holder_account_id = holder_account;
        // Each side trusts the other with its backup, by its root.
        let trust = |root: &hub_crypto::RootSigningKey, grantee| {
            root.sign_backup_trust(hub_core::account_backup_buddy::BackupTrustUnsigned {
                version: hub_core::wire::WireVersion::new(),
                grantor: root.account_id(),
                grantee,
                sequence: 1,
                granted: true,
                ext: Default::default(),
            })
            .unwrap()
        };
        let owner_root = hub_crypto::AccountMnemonic::import(WORDS)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let holder_root = holder.unlock_local_root_platform_user().await.unwrap();
        let buddies = holder.store().backup_buddies();
        buddies
            .record_trust(holder_account, &trust(&owner_root, holder_account))
            .unwrap();
        buddies
            .record_trust(
                holder_account,
                &trust(holder_root.root(), identity.account_id()),
            )
            .unwrap();
        holder_root.lock();
        buddies
            .hold(holder_account, identity.account_id(), &backup, now)
            .unwrap();
        let holder_node = holder
            .unlock_local_device_windows()
            .unwrap()
            .bind(EndpointMode::LocalOnly)
            .await
            .unwrap();
        let holder_router = HubRouterBuilder::new(holder_node.endpoint().clone())
            .accept_handler(
                HubProtocol::AccountBackup,
                crate::account_backup_buddies::BackupBuddyHandler::new(
                    Arc::clone(&holder),
                    holder_account,
                    fixture.holder_identity.iroh_endpoint_id(),
                    holder_node.shared_signing_device(),
                ),
            )
            .unwrap()
            .spawn()
            .unwrap();
        let registry = Arc::new(MemoryShortCodeRegistry::default());
        restored
            .short_codes()
            .use_registry(Arc::clone(&registry) as Arc<dyn ShortCodeRegistry>);
        assert!(restored.open_restore_backup_search(now));
        let node = restored
            .unlock_local_device_password(&VaultPassword::new("joined-local-handoff"), now)
            .unwrap()
            .bind(EndpointMode::LocalOnly)
            .await
            .unwrap();
        let root = restored
            .open_local_root_with_password(
                VaultPassword::new("joined-local-handoff"),
                hub_core::time::unix_now_ms_saturating(),
            )
            .await
            .unwrap();
        let secrets = Arc::new(root.restore_rendezvous().unwrap());
        root.lock();
        let grant = secrets.grant_for(holder_account).unwrap();
        let prepared = PreparedRestoreBackupSearch::new(identity, Arc::clone(&secrets)).unwrap();
        let router = HubRouterBuilder::new(node.endpoint().clone())
            .accept_handler(HubProtocol::RestoreRendezvous, prepared.handler())
            .unwrap()
            .spawn()
            .unwrap();
        let search = prepared.spawn(
            &restored,
            node.endpoint().clone(),
            EndpointMode::LocalOnly,
            identity,
            node.shared_signing_device(),
        );
        restored.skip_restore_backup_search();
        // The friend finds the locator with its grant, as its network start or a request makes
        // it look, and answers it (dialed by the full local address: a test machine's firewall
        // may refuse the one hinted address).
        let locator = tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if let Ok(Some(packet)) = registry.resolve_packet(&grant.locator_key).await {
                    let record = hub_net::short_code_registry::restore_locator_record(
                        &packet,
                        &grant.locator_key,
                    )
                    .unwrap();
                    break hub_crypto::open_restore_locator(&grant, &record.sealed).unwrap();
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .expect("the search published its locator");
        assert_eq!(locator.claimant_endpoint_id, identity.iroh_endpoint_id());
        let hint = friend_hint(
            holder_account,
            identity.iroh_endpoint_id(),
            locator.nonce,
            fixture.holder_identity.iroh_endpoint_id(),
            friends::route_hints(holder_node.endpoint()),
            None,
        );
        assert!(send_friend_hint_to(node.endpoint().addr(), holder_node.endpoint(), &hint).await);
        tokio::time::timeout(Duration::from_secs(90), async {
            while !matches!(
                restored.restore_backup_search_status(),
                Some(crate::RestoreBackupSearchStatus::ConfirmInstall { holder_account, .. })
                    if holder_account == Some(holder_account_id)
            ) {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        })
        .await
        .expect("the friend's copy waits for the person");
        let Some(crate::RestoreBackupSearchStatus::ConfirmInstall {
            review_token: Some(token),
            ..
        }) = restored.restore_backup_search_status()
        else {
            panic!("no matching review");
        };
        assert!(restored.restore_backup_review_current(token));
        let root = restored.unlock_local_root_platform_user().await.unwrap();
        assert!(
            restored
                .install_reviewed_restore_backup(&root, token)
                .unwrap()
        );
        root.lock();
        assert!(matches!(
            restored.restore_backup_search_status(),
            Some(crate::RestoreBackupSearchStatus::Installed { .. })
        ));
        let view = restored.current_checkpoint(identity.account_id()).unwrap();
        assert_eq!(
            view.snapshot.id_body.profile.unwrap().display_name.as_str(),
            "Restored from backup"
        );
        // G1-01: reads do not consume the preferences; finishing the adoption does.
        assert!(restored.restore_backup_preferences().is_some());
        assert!(restored.restore_backup_preferences().is_some(), "kept");
        let pending = restored
            .pending_account_backup_adoption()
            .unwrap()
            .expect("the adoption waits for the preferences");
        let installed = restored.installed_restore_backup().unwrap();
        assert_eq!(installed.key.ciphertext_hash, pending.ciphertext_hash);
        assert!(
            restored
                .finish_installed_restore_backup(installed.key)
                .unwrap()
        );
        assert!(restored.restore_backup_preferences().is_none(), "finished");
        // RS-2: an install no longer ends the search: a higher version found later in its
        // window installs too.
        assert!(restored.restore_backup_search_open(identity));
        search.shutdown().await;
        router.shutdown().await.unwrap();
        node.shutdown().await;
        holder_router.shutdown().await.unwrap();
        holder_node.shutdown().await;
    })
    .await
    .unwrap();
}

#[cfg(windows)]
#[tokio::test]
async fn joined_friend_restore_handoff_starts_normal_p2p_without_claiming_mailbox_ready() {
    use hub_core::{friend_recovery::RecoveryReadUnsigned, wire::WireVersion};
    use hub_net::{EndpointMode, friend_recovery::FriendRecoveryClient};
    use std::sync::Arc;
    use tokio::time::{Duration, timeout};
    timeout(Duration::from_secs(180), async {
        let fixture = joined_friend_restore_fixture().await;
        let identity = fixture.restored.store().local_identity().unwrap().unwrap();
        assert!(
            fixture
                .restored
                .app_password_open_device(identity)
                .unwrap()
                .is_none()
        );
        let mut progress = fixture.runtime.subscribe();
        let handoff = fixture.runtime.shutdown_into_local_handoff().await.unwrap();
        assert!(!handoff.status().retrying);
        assert_ne!(handoff.status().phase, AccountRestorePhase::Ready);
        progress.borrow_and_update();
        assert!(
            progress.changed().await.is_err(),
            "the temporary driver must have joined"
        );
        assert!(
            fixture
                .restored
                .account_restore
                .cancel
                .lock()
                .unwrap()
                .is_none()
        );

        let activated = fixture
            .restored
            .consume_account_restore_local_handoff(handoff)
            .unwrap();
        assert_eq!(activated.identity, identity);
        assert!(
            fixture
                .restored
                .app_password_open_device(identity)
                .unwrap()
                .is_some()
        );
        let network = crate::AccountNetworkRuntime::start(
            Arc::clone(&fixture.restored),
            EndpointMode::LocalOnly,
        )
        .await
        .unwrap();
        assert_eq!(network.identity(), identity);
        assert_eq!(
            network.endpoint().id().as_bytes(),
            identity.iroh_endpoint_id().as_bytes()
        );
        // Exercise the new normal endpoint over real P2P transport while the
        // hosted mailbox remains unavailable. This is the existing root-proven
        // friend-history exchange, not a claimed DM/Space restoration test.
        let root = AccountMnemonic::import(WORDS)
            .unwrap()
            .derive_root_signing_key()
            .unwrap();
        let request = root
            .sign_friend_recovery_read(RecoveryReadUnsigned {
                version: WireVersion::new(),
                request_id: [186; 16],
                account_id: identity.account_id(),
                service_endpoint_id: fixture.holder_identity.iroh_endpoint_id(),
                claimant_endpoint_id: identity.iroh_endpoint_id(),
                nonce: fixture.nonce,
                expected: None,
                after: None,
                limit: 512,
                ext: hub_core::friend_recovery::RecoveryReadExt {
                    expires_at_ms: Some(
                        hub_core::time::unix_now_ms_saturating()
                            + hub_core::friend_recovery::RECOVERY_REQUEST_WINDOW_MS,
                    ),
                    ..Default::default()
                },
            })
            .unwrap();
        let history = FriendRecoveryClient::new()
            .fetch_recovery_closure(network.endpoint(), fixture.holder_addr.clone(), &request)
            .await
            .unwrap();
        assert_eq!(history.snapshot().account_id, identity.account_id());
        assert_eq!(history.governance(), fixture.old_governance.as_slice());
        let status = timeout(Duration::from_secs(90), async {
            loop {
                let status = fixture.restored.account_restore_status().unwrap().unwrap();
                if status.phase == AccountRestorePhase::Incomplete
                    && status.reason == Some(crate::AccountRestoreReason::MailboxUnavailable)
                    && status.retrying
                {
                    break status;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .unwrap();
        assert_ne!(status.phase, AccountRestorePhase::Ready);
        assert_eq!(
            status.reason,
            Some(crate::AccountRestoreReason::MailboxUnavailable)
        );
        assert!(
            status.retrying,
            "the normal runtime owns the actual mailbox retry child"
        );
        assert!(
            fixture
                .restored
                .store()
                .pending_restore_material()
                .unwrap()
                .is_some()
        );
        network.shutdown().await.unwrap();
        fixture.holder_router.shutdown().await.unwrap();
        fixture.holder_node.shutdown().await;
    })
    .await
    .expect("joined verified history must start normal P2P while mailbox recovery is incomplete");
}

#[cfg(windows)]
#[tokio::test]
async fn joined_local_handoff_is_rejected_after_lock_or_a_new_restore_owner() {
    use hub_net::EndpointMode;
    use std::sync::Arc;
    use tokio::time::{Duration, timeout};
    timeout(Duration::from_secs(360), async {
        for lock in [true, false] {
            let fixture = joined_friend_restore_fixture().await;
            let identity = fixture.restored.store().local_identity().unwrap().unwrap();
            let handoff = fixture.runtime.shutdown_into_local_handoff().await.unwrap();
            let successor = if lock {
                fixture.restored.lock_pending_account_restore();
                None
            } else {
                Some(
                    crate::AccountRestoreRuntime::start(
                        Arc::clone(&fixture.restored),
                        EndpointMode::LocalOnly,
                    )
                    .await
                    .unwrap(),
                )
            };
            assert!(matches!(
                fixture
                    .restored
                    .consume_account_restore_local_handoff(handoff),
                Err(crate::AccountRestoreError::OwnerStopped),
            ));
            assert!(
                fixture
                    .restored
                    .app_password_open_device(identity)
                    .unwrap()
                    .is_none()
            );
            if let Some(successor) = successor {
                successor.shutdown().await.unwrap();
            }
            assert_ne!(
                fixture
                    .restored
                    .account_restore_status()
                    .unwrap()
                    .unwrap()
                    .phase,
                AccountRestorePhase::Ready
            );
            fixture.holder_router.shutdown().await.unwrap();
            fixture.holder_node.shutdown().await;
        }
    })
    .await
    .expect("a joined local handoff must not cross a lock or owner replacement");
}

#[cfg(windows)]
#[tokio::test]
async fn normal_restore_service_reconnects_then_ready_keeps_the_same_endpoint() {
    use hub_net::EndpointMode;
    use std::sync::Arc;
    use tokio::time::{Duration, timeout};
    let mut mailbox = crate::service_test_support::CurrentService::new(None).await;
    timeout(Duration::from_secs(240), async {
        let fixture = joined_friend_restore_fixture_with(Some(&mut mailbox), true).await;
        let handoff = fixture.runtime.shutdown_into_local_handoff().await.unwrap();
        let activated = fixture
            .restored
            .consume_account_restore_local_handoff(handoff)
            .unwrap();
        fixture
            .restored
            .offer_retrieved_backup_for_restore(fixture.owner_backup.as_ref().unwrap())
            .unwrap();
        let mut network = crate::AccountNetworkRuntime::start(
            Arc::clone(&fixture.restored),
            EndpointMode::LocalOnly,
        )
        .await
        .unwrap();
        let before = network.endpoint_addr();
        assert!(
            fixture
                .restored
                .account_restore_status()
                .unwrap()
                .unwrap()
                .retrying
        );
        assert!(
            fixture
                .restored
                .account_restore
                .cancel
                .lock()
                .unwrap()
                .is_none()
        );
        assert_ne!(
            fixture
                .restored
                .account_restore_status()
                .unwrap()
                .unwrap()
                .phase,
            AccountRestorePhase::Ready
        );

        mailbox.lookup(network.endpoint());
        mailbox.resume().await;
        timeout(Duration::from_secs(120), async {
            loop {
                let status = fixture.restored.account_restore_status().unwrap().unwrap();
                if status.phase == AccountRestorePhase::Ready {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .unwrap_or_else(|error| {
            panic!(
                "real reconnect: {error}; {:?}",
                fixture.restored.account_restore_status().unwrap()
            )
        });
        network.reconcile_routes().await.unwrap();
        let after = network.endpoint_addr();
        assert_eq!(before.id, after.id);
        assert_eq!(
            before.ip_addrs().copied().collect::<Vec<_>>(),
            after.ip_addrs().copied().collect::<Vec<_>>()
        );
        assert_eq!(network.identity(), activated.identity);
        let status = fixture.restored.account_restore_status().unwrap().unwrap();
        assert_eq!(status.phase, AccountRestorePhase::Ready);
        assert!(!status.retrying);
        assert!(
            fixture
                .restored
                .store()
                .pending_restore_material()
                .unwrap()
                .is_none()
        );
        timeout(Duration::from_secs(15), async {
            loop {
                if matches!(
                    fixture.restored.restore_backup_search_status(),
                    Some(crate::RestoreBackupSearchStatus::Installed { .. })
                ) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("Ready starts the owned search and installs the journaled backup");
        network.shutdown().await.unwrap();
        fixture.holder_router.shutdown().await.unwrap();
        fixture.holder_node.shutdown().await;
        mailbox.shutdown().await;
    })
    .await
    .expect("the owned completion child must recover without replacing the normal endpoint");
}

/// A words restore entered through "Start empty" must still find the account view a sibling
/// device holds: its 1 friend and its 1 Space arrive through the normal account sync once the
/// restored device is in.
#[cfg(windows)]
#[tokio::test]
async fn start_empty_finds_the_siblings_friend_and_space() {
    use crate::service_test_support::{ACCOUNT_PASSWORD, CurrentService};
    use hub_core::friend::FriendDisplayName;
    use hub_crypto::{OsEntropy, VaultPassword};
    use hub_net::EndpointMode;
    use std::sync::Arc;
    use std::time::Duration;
    let service = CurrentService::new(None).await;
    let (_owner_dir, owner, owner_node) = service.account().await;
    let account = owner_node.identity().account_id();
    let now = hub_core::time::unix_now_ms_saturating();
    let device = owner_node.shared_signing_device();
    let owner_card = owner_node.prepare_local_hub_card(&owner, now).unwrap();
    let words = owner
        .store()
        .vault()
        .unlock_root_password(
            hub_store::VaultKey::new(account, hub_crypto::VaultRecordKind::Root),
            &VaultPassword::new(ACCOUNT_PASSWORD),
            now,
        )
        .unwrap()
        .backup_words();
    let space = owner
        .scoped_rooms()
        .create_space(&device, "Sibling Space", now)
        .unwrap()
        .room_id;
    owner
        .scoped_rooms()
        .reconcile_space_directory_for_test(&device, now);
    let carol = crate::friend_test_support::account::Account::new(
        "letter advice cage absurd amount doctor acoustic avoid letter advice cage above",
        73,
    );
    crate::friend_test_support::install_peer_authority(&owner, carol.id, &carol.operations);
    crate::friend_test_support::install_peer_card(&owner, &carol.card, &carol.operations);
    let owner_authority = owner.current_manifest_authority(account).unwrap();
    crate::friend_test_support::install_peer_authority(
        &carol.app,
        account,
        owner_authority.operations(),
    );
    crate::friend_test_support::install_peer_card(
        &carol.app,
        owner_card.card(),
        owner_authority.operations(),
    );
    let owner_catalog = owner.mailbox_catalog().unwrap();
    let discovery =
        crate::mailbox::codes::own_discovery(owner.store(), account, "Owner", |store| {
            owner_catalog.pin(store).map(|pin| pin.service_key())
        })
        .unwrap();
    let pins = owner_catalog.clone();
    carol
        .app
        .store()
        .mailbox()
        .cache_request_discovery(
            carol.id,
            &hub_core::codec::CanonicalBytes::from_value(&discovery).unwrap(),
            |store| pins.pin(store).map(|pin| pin.service_key()),
        )
        .unwrap();
    let requested = carol
        .app
        .friend_authoring()
        .request(
            carol.device.as_ref(),
            carol.app.current_manifest_authority(carol.id).unwrap(),
            &carol.card,
            owner_card.card(),
            FriendDisplayName::new("Carol".to_owned()).unwrap(),
            now,
            &mut OsEntropy,
        )
        .unwrap();
    crate::friend_test_support::admit_request(
        &owner,
        &device,
        &requested.request,
        &carol.operations,
        now + 1,
    )
    .unwrap();
    owner.rebuild_account_view(account).unwrap();
    owner
        .friend_authoring()
        .accept(
            device.as_ref(),
            owner_authority,
            owner_card.card(),
            carol.id,
            requested.request_id,
            now + 2,
            &mut OsEntropy,
        )
        .unwrap();
    owner.rebuild_account_view(account).unwrap();
    assert!(
        owner
            .current_checkpoint(account)
            .unwrap()
            .snapshot
            .id_body
            .contacts
            .as_slice()
            .iter()
            .any(|contact| contact.peer_account == carol.id
                && contact.state == hub_core::wire::ContactState::ACCEPTED)
    );

    // The sibling is already running when the restore starts, as it is for a person who
    // restores onto a new device while the old one is online.
    owner
        .mailbox_resources
        .close_from(owner_node.endpoint().id());
    owner_node.shutdown().await;
    owner
        .unlock_app_password(VaultPassword::new(ACCOUNT_PASSWORD), now)
        .await
        .unwrap();
    let mut owner_runtime =
        crate::AccountNetworkRuntime::start(Arc::clone(&owner), EndpointMode::LocalOnly)
            .await
            .unwrap();

    let restore_dir = tempfile::tempdir().unwrap();
    let restored = Arc::new(HubApp::open(Some(restore_dir.path())).unwrap());
    service.configure(&restored);
    let staged = restored
        .import_account_platform_user(&words, None)
        .await
        .unwrap()
        .pending()
        .unwrap()
        .clone();
    let runtime =
        crate::AccountRestoreRuntime::start(Arc::clone(&restored), EndpointMode::LocalOnly)
            .await
            .unwrap();
    restored.start_account_restore_empty();
    tokio::time::timeout(Duration::from_secs(120), async {
        while restored.store().local_identity().unwrap().is_none() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("the mailbox history authorizes the restored device");
    assert_eq!(
        restored
            .store()
            .local_identity()
            .unwrap()
            .unwrap()
            .account_id(),
        staged.account_id
    );
    let handoff = runtime.shutdown_into_local_handoff().await.unwrap();
    restored
        .consume_account_restore_local_handoff(handoff)
        .unwrap();

    let mut restored_runtime =
        crate::AccountNetworkRuntime::start(Arc::clone(&restored), EndpointMode::LocalOnly)
            .await
            .unwrap();
    tokio::time::timeout(Duration::from_secs(120), async {
        let mut tick = 0;
        loop {
            // The host answers a new sibling route's `NetworkRoutes` invalidation with a
            // reconcile; drive the same one here.
            if tick % 10 == 0 {
                let _ = restored_runtime.reconcile_routes().await;
                let _ = owner_runtime.reconcile_routes().await;
            }
            tick += 1;
            let view = restored.current_checkpoint(account).unwrap();
            let has_friend = view
                .snapshot
                .id_body
                .contacts
                .as_slice()
                .iter()
                .any(|contact| {
                    contact.peer_account == carol.id
                        && contact.state == hub_core::wire::ContactState::ACCEPTED
                });
            let has_space = view
                .snapshot
                .id_body
                .space_directory
                .as_slice()
                .iter()
                .any(|entry| entry.room_id == space);
            if has_friend && has_space {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("the restored device did not take its sibling's friend and Space");
    restored_runtime.shutdown().await.unwrap();
    owner_runtime.shutdown().await.unwrap();
    service.shutdown().await;
}

/// #179 "Start empty": the person enters at once with empty local data while the old device's
/// state is out of reach (its mailbox down). When it comes back, the restore finishes in the
/// background. The backup the old device sealed is found, waits for the person's yes and then
/// installs; until then nothing of it shows, and the search never holds the person.
#[cfg(windows)]
#[tokio::test]
async fn start_empty_enters_at_once_and_the_old_devices_data_waits_for_a_yes() {
    use hub_net::EndpointMode;
    use std::sync::Arc;
    use tokio::time::{Duration, timeout};
    let mut mailbox = crate::service_test_support::CurrentService::new(None).await;
    timeout(Duration::from_secs(240), async {
        let fixture = joined_friend_restore_fixture_with(Some(&mut mailbox), true).await;
        fixture.restored.start_account_restore_empty();
        let handoff = fixture.runtime.shutdown_into_local_handoff().await.unwrap();
        let activated = fixture
            .restored
            .consume_account_restore_local_handoff(handoff)
            .unwrap();
        let account = activated.identity.account_id();
        // In, as the same account, with nothing of the old device's yet.
        assert!(
            fixture
                .restored
                .current_checkpoint(account)
                .unwrap()
                .snapshot
                .id_body
                .profile
                .is_none()
        );
        fixture
            .restored
            .offer_retrieved_backup_for_restore(fixture.owner_backup.as_ref().unwrap())
            .unwrap();
        let network = crate::AccountNetworkRuntime::start(
            Arc::clone(&fixture.restored),
            EndpointMode::LocalOnly,
        )
        .await
        .unwrap();

        // The old device's data source comes back online.
        mailbox.lookup(network.endpoint());
        mailbox.resume().await;
        timeout(Duration::from_secs(120), async {
            loop {
                let status = fixture.restored.account_restore_status().unwrap().unwrap();
                if status.phase == AccountRestorePhase::Ready {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .expect("the restore finishes in the background");
        let profile = || {
            let view = fixture.restored.current_checkpoint(account).unwrap();
            view.snapshot.id_body.profile
        };
        let password = VaultPassword::new("joined-local-handoff");
        let root = fixture
            .restored
            .unlock_local_root_with_password(password, hub_core::time::unix_now_ms_saturating())
            .await
            .unwrap();
        timeout(Duration::from_secs(30), async {
            loop {
                match fixture.restored.restore_backup_search_status() {
                    Some(crate::RestoreBackupSearchStatus::ConfirmInstall {
                        review_token: Some(token),
                        ..
                    }) => {
                        assert!(profile().is_none(), "nothing of it shows before the yes");
                        match fixture
                            .restored
                            .install_reviewed_restore_backup(&root, token)
                        {
                            Ok(installed) => break assert!(installed),
                            // The mailbox that just came back can still change what the person
                            // reviewed: the app then shows the review again.
                            Err(crate::AccountBackupImportError::Changed) => {
                                fixture.restored.retry_restore_backup_search();
                            }
                            Err(error) => panic!("the reviewed copy did not install: {error:?}"),
                        }
                    }
                    Some(crate::RestoreBackupSearchStatus::Searching { foreground, .. }) => {
                        assert!(
                            !foreground,
                            "start empty: the search never holds the person"
                        );
                    }
                    Some(crate::RestoreBackupSearchStatus::Installed { .. }) => {
                        panic!("a copy found after start empty installed without the person")
                    }
                    _ => {}
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the old device's backup waits for the person and installs on their yes");
        root.lock();
        assert_eq!(
            profile().unwrap().display_name.as_str(),
            "Restored from backup"
        );
        assert!(!crate::account_restore::backup_search::chose_fresh_start(
            &fixture.restored
        ));
        network.shutdown().await.unwrap();
        fixture.holder_router.shutdown().await.unwrap();
        fixture.holder_node.shutdown().await;
        mailbox.shutdown().await;
    })
    .await
    .expect("start empty must enter at once and offer the old device's data later");
}

/// The restore service owns its credentials for its whole run. An early backup install (or a
/// skipped or declined search) closes the App-held copy before Ready; the service still retries
/// the mailbox, so the status must keep saying so.
#[cfg(windows)]
#[tokio::test]
async fn a_live_restore_service_keeps_reporting_retrying_after_the_app_closes_its_credentials() {
    use hub_net::EndpointMode;
    use std::sync::Arc;
    use tokio::time::{Duration, timeout};
    timeout(Duration::from_secs(180), async {
        let fixture = joined_friend_restore_fixture().await;
        let handoff = fixture.runtime.shutdown_into_local_handoff().await.unwrap();
        fixture
            .restored
            .consume_account_restore_local_handoff(handoff)
            .unwrap();
        let network = crate::AccountNetworkRuntime::start(
            Arc::clone(&fixture.restored),
            EndpointMode::LocalOnly,
        )
        .await
        .unwrap();
        let pending = fixture
            .restored
            .store()
            .pending_restore_material()
            .unwrap()
            .unwrap();
        assert!(
            fixture
                .restored
                .account_restore
                .credentials(pending.nonce())
                .is_some()
        );
        fixture.restored.account_restore.clear_credentials();
        assert!(
            fixture
                .restored
                .account_restore
                .credentials(pending.nonce())
                .is_none()
        );
        let status = fixture.restored.account_restore_status().unwrap().unwrap();
        assert!(
            status.retrying,
            "the live service keeps retrying: {status:?}"
        );
        assert_ne!(status.phase, AccountRestorePhase::Ready);
        network.shutdown().await.unwrap();
        fixture.holder_router.shutdown().await.unwrap();
        fixture.holder_node.shutdown().await;
    })
    .await
    .unwrap();
}

#[cfg(windows)]
#[tokio::test]
async fn normal_restore_service_lock_cancels_and_shutdown_joins_without_ready() {
    use hub_net::EndpointMode;
    use std::sync::Arc;
    use tokio::time::{Duration, timeout};
    timeout(Duration::from_secs(180), async {
        let fixture = joined_friend_restore_fixture().await;
        let handoff = fixture.runtime.shutdown_into_local_handoff().await.unwrap();
        fixture
            .restored
            .consume_account_restore_local_handoff(handoff)
            .unwrap();
        let network = crate::AccountNetworkRuntime::start(
            Arc::clone(&fixture.restored),
            EndpointMode::LocalOnly,
        )
        .await
        .unwrap();
        assert!(
            fixture
                .restored
                .account_restore_status()
                .unwrap()
                .unwrap()
                .retrying
        );
        fixture.restored.lock_pending_account_restore();
        assert!(
            !fixture
                .restored
                .account_restore_status()
                .unwrap()
                .unwrap()
                .retrying
        );
        timeout(Duration::from_secs(30), network.shutdown())
            .await
            .unwrap()
            .unwrap();
        let status = fixture.restored.account_restore_status().unwrap().unwrap();
        assert_ne!(status.phase, AccountRestorePhase::Ready);
        assert!(!status.retrying);
        assert!(
            fixture
                .restored
                .store()
                .pending_restore_material()
                .unwrap()
                .is_some()
        );
        fixture.holder_router.shutdown().await.unwrap();
        fixture.holder_node.shutdown().await;
    })
    .await
    .expect("lock must invalidate and join the actual service exchange without false Ready");
}

#[tokio::test]
async fn abandoned_restore_returns_to_no_account_and_admits_other_words() {
    let directory = tempfile::tempdir().unwrap();
    let app = HubApp::open(Some(directory.path())).unwrap();
    let password = VaultPassword::new("abandoned restore");
    app.import_account(WORDS, InitialVaultProtector::Password(&password))
        .unwrap();
    app.unlock_app_password(password, 1).await.unwrap();
    let anchor = directory.path().join("restore-backup-anchor.bin");
    std::fs::write(&anchor, b"damaged anchor").unwrap();
    app.abandon_account_restore().await.unwrap();
    assert!(
        !anchor.exists(),
        "a damaged floor must not block different words"
    );
    assert!(
        std::fs::read_dir(directory.path())
            .unwrap()
            .flatten()
            .any(|entry| {
                std::fs::read(entry.path().join("restore-backup-anchor.bin"))
                    .is_ok_and(|bytes| bytes == b"damaged anchor")
            }),
        "the damaged bytes must survive abandonment"
    );
    assert!(app.account_restore_status().unwrap().is_none());
    assert!(app.store().pending_restore_material().unwrap().is_none());
    assert!(app.store().local_identity().unwrap().is_none());
    assert!(
        app.abandon_account_restore().await.is_err(),
        "nothing is left to abandon"
    );
    let mut entropy = hub_crypto::OsEntropy;
    let other = AccountMnemonic::generate(&mut entropy).unwrap();
    let words = other.expose_words();
    let password = VaultPassword::new("other words");
    let outcome = app
        .import_account(words.as_str(), InitialVaultProtector::Password(&password))
        .unwrap();
    let AccountRestoreOutcome::Pending(status) = outcome else {
        panic!("other words stage their own restore");
    };
    assert_eq!(
        status.account_id,
        other.derive_root_signing_key().unwrap().account_id()
    );
    drop(app);
    let reopened = HubApp::open(Some(directory.path())).unwrap();
    assert_eq!(
        reopened
            .account_restore_status()
            .unwrap()
            .map(|status| status.account_id),
        Some(status.account_id)
    );
}

#[cfg(windows)]
#[tokio::test]
async fn app_password_reseal_is_refused_while_an_installed_restore_is_incomplete() {
    use tokio::time::{Duration, timeout};
    timeout(Duration::from_secs(180), async {
        let fixture = joined_friend_restore_fixture().await;
        let identity = fixture.restored.store().local_identity().unwrap().unwrap();
        let key =
            hub_store::VaultKey::new(identity.account_id(), hub_crypto::VaultRecordKind::Device);
        let sealed = || {
            fixture
                .restored
                .store()
                .vault()
                .load(key)
                .unwrap()
                .record()
                .encode()
                .unwrap()
        };
        let before = sealed();
        assert!(matches!(
            fixture
                .restored
                .set_app_password(None, VaultPassword::new("set while restoring"), 1)
                .await,
            Err(crate::AppPasswordError::RestorePending)
        ));
        assert!(matches!(
            fixture
                .restored
                .remove_app_password(VaultPassword::new("set while restoring"), 1)
                .await,
            Err(crate::AppPasswordError::RestorePending)
        ));
        assert_eq!(
            sealed(),
            before,
            "the device vault keeps the journal's sealing"
        );
        assert!(
            fixture.restored.abandon_account_restore().await.is_err(),
            "an installed restore cannot be abandoned"
        );
        assert!(
            fixture
                .restored
                .store()
                .pending_restore_material()
                .unwrap()
                .is_some()
        );
        fixture.runtime.shutdown().await.unwrap();
        fixture.holder_router.shutdown().await.unwrap();
        fixture.holder_node.shutdown().await;
    })
    .await
    .expect("an installed incomplete restore must refuse re-seals");
}

#[cfg(windows)]
mod mailbox_availability;

/// #179: "Start empty" never installs, signs or publishes without a verified history. With no
/// mailbox and no friend answering, the restore keeps waiting: no identity, no governance
/// frontier, no manifest, no backup search. Starting over forgets the choice.
#[tokio::test]
async fn start_empty_without_any_history_installs_and_publishes_nothing() {
    use std::sync::Arc;
    use tokio::time::{Duration, timeout};
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(HubApp::open(Some(directory.path())).unwrap());
    let password = VaultPassword::new("start empty without history");
    let AccountRestoreOutcome::Pending(status) = app
        .import_account(WORDS, InitialVaultProtector::Password(&password))
        .unwrap()
    else {
        panic!("a words restore without history is pending");
    };
    app.start_account_restore_empty();
    assert!(app.account_restore_start_empty_requested());
    let runtime = crate::AccountRestoreRuntime::start_with_password(
        Arc::clone(&app),
        hub_net::EndpointMode::LocalOnly,
        password,
        hub_core::time::unix_now_ms_saturating(),
    )
    .await
    .unwrap();
    let mut progress = runtime.subscribe();
    timeout(Duration::from_secs(90), async {
        while progress.borrow().phase != AccountRestorePhase::Incomplete {
            progress.changed().await.unwrap();
        }
    })
    .await
    .expect("the first attempt without any source ends incomplete");
    let current = runtime.status();
    assert_eq!(current.phase, AccountRestorePhase::Incomplete);
    assert!(current.retrying, "it keeps waiting for a source");
    assert!(app.store().local_identity().unwrap().is_none());
    assert!(
        app.store()
            .governance()
            .frontier(status.account_id)
            .unwrap()
            .is_empty(),
        "nothing is signed on an unknown frontier"
    );
    assert!(
        app.current_manifest_authority(status.account_id).is_err(),
        "no manifest exists to publish"
    );
    assert_eq!(app.restore_backup_search_status(), None);
    runtime.shutdown().await.unwrap();
    app.abandon_account_restore().await.unwrap();
    assert!(!app.account_restore_start_empty_requested());
}
