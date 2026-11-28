use super::*;

#[cfg(windows)]
#[tokio::test]
async fn mailbox_light_runtime_stores_an_incoming_dm_and_updates_the_badge() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use hub_net::EndpointMode;

    use crate::account_host::AccountHost;
    use crate::light_runtime::{InactiveRuntime, InactiveRuntimeError, LightNoticeSink};

    const ACCOUNT_A: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    const ACCOUNT_B: &str =
        "legal winner thank year wave sausage worth useful legal winner thank yellow";

    struct Sink {
        host: Arc<AccountHost>,
        hidden: AtomicBool,
        notices: Mutex<Vec<(String, String)>>,
        notices_changed: tokio::sync::Notify,
        activity: Mutex<Vec<u32>>,
    }

    impl LightNoticeSink for Sink {
        fn title(&self, slot: &crate::account_slots::SlotId) -> String {
            self.host.light_notice_target(slot).0
        }

        fn content_hidden(&self) -> bool {
            self.hidden.load(Ordering::Acquire)
        }

        fn show(&self, title: &str, body: &str) {
            self.notices
                .lock()
                .unwrap()
                .push((title.to_owned(), body.to_owned()));
            self.notices_changed.notify_waiters();
        }

        fn activity(&self, slot: &crate::account_slots::SlotId, count: u32) {
            self.activity.lock().unwrap().push(count);
            self.host.mark_light_activity(slot, count).unwrap();
        }
    }

    let mailbox = super::mailbox_test_support::Mailbox::new().await;
    let directory_a = tempfile::tempdir().unwrap();
    let directory_b = tempfile::tempdir().unwrap();
    let state_a = Arc::new(
        DesktopState::open_runtime_with_options(
            Some(directory_a.path()),
            false,
            EndpointMode::LocalOnly,
            Default::default(),
        )
        .await
        .unwrap(),
    );
    let state_b = Arc::new(
        DesktopState::open_runtime_with_options(
            Some(directory_b.path()),
            false,
            EndpointMode::LocalOnly,
            Default::default(),
        )
        .await
        .unwrap(),
    );
    mailbox.configure(&state_a).await;
    mailbox.configure(&state_b).await;
    state_a
        .create_seeded_account_fixture(ACCOUNT_A.to_owned())
        .await
        .unwrap();
    state_b
        .create_seeded_account_fixture(ACCOUNT_B.to_owned())
        .await
        .unwrap();
    let account_a_id = super::encode_id(
        state_a
            .app
            .store()
            .local_identity()
            .unwrap()
            .unwrap()
            .account_id()
            .as_bytes(),
    );
    let account_b_id = super::encode_id(
        state_b
            .app
            .store()
            .local_identity()
            .unwrap()
            .unwrap()
            .account_id()
            .as_bytes(),
    );

    tokio::time::timeout(std::time::Duration::from_secs(90), async {
        state_a.start_network().await.unwrap();
        state_b.start_network().await.unwrap();
        mailbox.wait_published(&state_a).await;
        mailbox.wait_published(&state_b).await;
        for state in [&state_a, &state_b] {
            tokio::time::timeout(std::time::Duration::from_secs(30), async {
                loop {
                    let settings =
                        serde_json::to_value(state.mailbox_settings().await.unwrap()).unwrap();
                    if settings["status"] == "configured" {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                }
            })
            .await
            .expect("mailbox setup must be configured before the light runtime starts");
        }
        let published_b = tokio::time::timeout(std::time::Duration::from_secs(30), async {
            loop {
                match state_b.prepare_friend_invite().await {
                    Ok(published) => break published,
                    Err(DesktopStateError::FriendInvitePreparation) => {
                        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    }
                    Err(error) => panic!("initial friend invite failed: {error:?}"),
                }
            }
        })
        .await
        .expect("the friend invite must publish");
        let AccountSnapshot::Ready(published_b) = published_b.account else {
            panic!("account B should be ready");
        };
        let requested = state_a
            .request_friend(published_b.friend_invite.unwrap(), "Account A".to_owned())
            .await
            .unwrap();
        let pending = super::mailbox_test_support::wait_pending_request(&state_b).await;
        assert_eq!(pending, requested.request_id);
        state_b.accept_contact(pending).await.unwrap();
        super::mailbox_test_support::wait_accepted(&state_a).await;

        // Leave only the account's store behind: the full runtime of B stops and drops, so the
        // light runtime can open the same directory as the inactive account would.
        let _ = state_b.shutdown_network().await;
        drop(state_b);

        let root = tempfile::tempdir().unwrap();
        let host = Arc::new(AccountHost::open(root.path(), 0));
        let slot = host
            .entries()
            .and_then(|entries| crate::account_slots::SlotId::parse(&entries[0].slot).ok())
            .unwrap();
        host.record_for_test(&slot, Some(&account_b_id), None, None);
        let sink = Arc::new(Sink {
            host: Arc::clone(&host),
            hidden: AtomicBool::new(false),
            notices: Mutex::new(Vec::new()),
            notices_changed: tokio::sync::Notify::new(),
            activity: Mutex::new(Vec::new()),
        });
        let light = tokio::time::timeout(std::time::Duration::from_secs(30), async {
            loop {
                match InactiveRuntime::start_with_sink(
                    slot.clone(),
                    directory_b.path(),
                    None,
                    Some(EndpointMode::LocalOnly),
                    hub_core::time::unix_now_ms_saturating(),
                    sink.clone(),
                    None,
                )
                .await
                {
                    Ok(light) => break light,
                    Err(InactiveRuntimeError::Start(error))
                        if error.contains("already owned by another process") =>
                    {
                        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                    }
                    Err(error) => {
                        panic!("the light runtime starts once account B's store is free: {error:?}")
                    }
                }
            }
        })
        .await
        .expect("the full runtime releases account B's store");

        let packet = state_a
            .send_packet(
                account_b_id.clone(),
                hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned(),
                hub_core::direct_message::DirectMessage::encode_text(
                    "hello light runtime",
                    None,
                    hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
                )
                .unwrap(),
            )
            .await
            .unwrap();
        assert!(matches!(
            packet.delivery_path,
            FriendDeliveryPathSnapshot::Deferred
                | FriendDeliveryPathSnapshot::MailboxSubmitted
                | FriendDeliveryPathSnapshot::DirectDelivered
                | FriendDeliveryPathSnapshot::DirectOnly
        ));
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            loop {
                let _ = light.poll_now().await;
                let page = light
                    .state()
                    .conversation_page(account_a_id.clone(), None)
                    .await
                    .unwrap();
                if !serde_json::to_value(page).unwrap()["messages"]
                    .as_array()
                    .unwrap()
                    .is_empty()
                {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            }
        })
        .await
        .expect("the light runtime's store receives the submitted DM");

        let page = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            light.state().conversation_page(account_a_id.clone(), None),
        )
        .await
        .expect("the light store reads")
        .unwrap();
        let page = serde_json::to_value(page).unwrap();
        assert_eq!(page["messages"].as_array().unwrap().len(), 1);
        assert_eq!(page["messages"][0]["text"], "hello light runtime");
        assert_eq!(page["messages"][0]["direction"], "incoming");
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            loop {
                let changed = sink.notices_changed.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();
                if !sink.notices.lock().unwrap().is_empty() {
                    break;
                }
                changed.await;
            }
        })
        .await
        .expect("the light watcher raises the notice");
        assert_eq!(
            host.entry_for_test(&slot).unwrap().unread_count,
            1,
            "the host badge gains the incoming DM"
        );
        {
            let notices = sink.notices.lock().unwrap();
            assert_eq!(notices.len(), 1);
            assert_eq!(notices[0].1, "hello light runtime");
        }

        // App lock: the same watcher path keeps the label and drops the body. A second DM
        // delivered after the lock is what proves the watcher reads the hidden state.
        sink.hidden.store(true, Ordering::Release);
        assert!(sink.content_hidden());
        let packet = state_a
            .send_packet(
                account_b_id.clone(),
                hub_core::direct_message::DIRECT_MESSAGE_CONTENT_TYPE.to_owned(),
                hub_core::direct_message::DirectMessage::encode_text(
                    "hidden body",
                    None,
                    hub_crypto::new_delivery_id_salt(&mut hub_crypto::OsEntropy).unwrap(),
                )
                .unwrap(),
            )
            .await
            .unwrap();
        assert!(matches!(
            packet.delivery_path,
            FriendDeliveryPathSnapshot::Deferred
                | FriendDeliveryPathSnapshot::MailboxSubmitted
                | FriendDeliveryPathSnapshot::DirectDelivered
                | FriendDeliveryPathSnapshot::DirectOnly
        ));
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            loop {
                let _ = light.poll_now().await;
                if sink.notices.lock().unwrap().len() >= 2 {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            }
        })
        .await
        .expect("the locked watcher raises the second notice");
        {
            let notices = sink.notices.lock().unwrap();
            assert_eq!(notices.len(), 2);
            assert_eq!(
                notices[1].1, "",
                "a locked light notice carries no message body"
            );
        }
        assert_eq!(
            host.entry_for_test(&slot).unwrap().unread_count,
            2,
            "the locked notice still counts the unread DM"
        );

        light.stop().await;

        // Opening the slot as the full runtime hands over with one stored copy: the mailbox
        // acknowledgement settled it before the light runtime stopped.
        let state_b = DesktopState::open_runtime_with_options(
            Some(directory_b.path()),
            false,
            EndpointMode::LocalOnly,
            Default::default(),
        )
        .await
        .unwrap();
        let page = state_b
            .conversation_page(account_a_id.clone(), None)
            .await
            .unwrap();
        let page = serde_json::to_value(page).unwrap();
        assert_eq!(
            page["messages"].as_array().unwrap().len(),
            2,
            "both the unlocked-arrival DM and the locked-arrival DM survive the handover"
        );
        let _ = state_a.shutdown_network().await;
        let _ = state_b.shutdown_network().await;
    })
    .await
    .expect("the light runtime fixture finishes");
    mailbox.shutdown().await;
}

#[cfg(windows)]
#[tokio::test]
async fn light_runtime_cost_stays_flat_for_one_and_five_accounts() {
    use std::sync::Arc;

    use hub_net::EndpointMode;

    use crate::light_runtime::{InactiveRuntime, LightNoticeSink};

    struct NoopSink;
    impl LightNoticeSink for NoopSink {
        fn title(&self, _slot: &crate::account_slots::SlotId) -> String {
            "Yappers".to_owned()
        }
        fn content_hidden(&self) -> bool {
            true
        }
        fn show(&self, _title: &str, _body: &str) {}
        fn activity(&self, _slot: &crate::account_slots::SlotId, _count: u32) {}
    }

    /// The process's working set and thread count, from the OS's own process object. A test may
    /// not add new native imports for a measurement.
    fn measure() -> (f64, u32) {
        let script = format!(
            "$p = Get-Process -Id {}; Write-Output \"$($p.WorkingSet64) $($p.Threads.Count)\"",
            std::process::id()
        );
        let Ok(output) = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", &script])
            .output()
        else {
            return (0.0, 0);
        };
        let text = String::from_utf8_lossy(&output.stdout);
        let mut parts = text.split_whitespace();
        let rss = parts
            .next()
            .and_then(|value| value.parse::<f64>().ok())
            .map_or(0.0, |bytes| bytes / (1024.0 * 1024.0));
        let threads = parts
            .next()
            .and_then(|value| value.parse().ok())
            .unwrap_or(0);
        (rss, threads)
    }

    let directories = (0..5)
        .map(|_| tempfile::tempdir().unwrap())
        .collect::<Vec<_>>();
    for directory in &directories {
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        drop(state);
    }

    let (baseline_rss, baseline_threads) = measure();
    let slot = crate::account_slots::SlotId::parse("0001020304050607").unwrap();
    let one = InactiveRuntime::start_with_sink(
        slot.clone(),
        directories[0].path(),
        None,
        Some(EndpointMode::LocalOnly),
        hub_core::time::unix_now_ms_saturating(),
        Arc::new(NoopSink),
        None,
    )
    .await
    .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let (one_rss, one_threads) = measure();
    assert!(
        one_rss > 0.0 && one_threads > 0,
        "the process measurement must work, got {one_rss} MiB/{one_threads} threads"
    );
    assert_eq!(one.task_count(), 2, "one watcher pair per light runtime");
    one.stop().await;

    let mut five = Vec::new();
    for (index, directory) in directories.iter().enumerate() {
        five.push(
            InactiveRuntime::start_with_sink(
                crate::account_slots::SlotId::parse(&format!("{index:016x}")).unwrap(),
                directory.path(),
                None,
                Some(EndpointMode::LocalOnly),
                hub_core::time::unix_now_ms_saturating(),
                Arc::new(NoopSink),
                None,
            )
            .await
            .unwrap(),
        );
    }
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let (five_rss, five_threads) = measure();
    let tasks: usize = five.iter().map(InactiveRuntime::task_count).sum();
    assert_eq!(tasks, 10, "the host tasks stay two per light runtime");
    assert!(
        five_rss > 0.0 && five_threads > 0,
        "the process measurement must work, got {five_rss} MiB/{five_threads} threads"
    );
    // Four more light runtimes share the process: a bounded number of endpoint threads and
    // memory, not a per-account polling thread or a full second runtime. The measurement is
    // process-wide and other tests run in parallel, so the bound leaves noise headroom while
    // still failing on a runaway per-account cost.
    assert!(
        five_threads <= one_threads.saturating_add(128),
        "four more light runtimes added {} threads ({one_threads} -> {five_threads})",
        five_threads.saturating_sub(one_threads)
    );
    assert!(
        five_rss <= one_rss + 512.0,
        "four more light runtimes added {:.1} MiB ({one_rss:.1} -> {five_rss:.1})",
        five_rss - one_rss
    );
    println!(
        "light runtime cost: baseline {baseline_rss:.1} MiB/{baseline_threads} threads; \
         one {one_rss:.1} MiB/{one_threads} threads; five {five_rss:.1} MiB/{five_threads} threads; \
         host tasks 2 and 10"
    );
    for light in five {
        light.stop().await;
    }
}

/// Multi-account Seeder: a seeder opens its slot serving-only on the shared pool, and once it
/// stopped, the slot's store and blob store open in full (no lock left behind).
#[cfg(windows)]
#[tokio::test]
async fn a_seeder_serves_only_and_its_slot_opens_in_full_after_its_stop() {
    use std::sync::Arc;

    use hub_net::EndpointMode;

    use crate::light_runtime::{InactiveRuntime, LightNoticeSink, SeederStart};

    struct NoopSink;
    impl LightNoticeSink for NoopSink {
        fn title(&self, _slot: &crate::account_slots::SlotId) -> String {
            "Yappers".to_owned()
        }
        fn content_hidden(&self) -> bool {
            true
        }
        fn show(&self, _title: &str, _body: &str) {}
        fn activity(&self, _slot: &crate::account_slots::SlotId, _count: u32) {}
    }

    let directory = tempfile::tempdir().unwrap();
    let state = DesktopState::open(Some(directory.path())).unwrap();
    state.create_account().await.unwrap();
    drop(state);

    let (_signals, receiver) =
        tokio::sync::watch::channel(hub_app::ContentResourceSignals::unknown());
    let seeder = InactiveRuntime::start_with_sink(
        crate::account_slots::SlotId::parse("0001020304050607").unwrap(),
        directory.path(),
        None,
        Some(EndpointMode::LocalOnly),
        hub_core::time::unix_now_ms_saturating(),
        Arc::new(NoopSink),
        Some(SeederStart {
            budget: Arc::new(hub_app::SeederBudget::new(receiver.clone())),
            signals: receiver,
        }),
    )
    .await
    .expect("the seeder starts");
    assert!(seeder.seeds());
    assert_eq!(
        seeder.task_count(),
        3,
        "a seeder also keeps its mirror consent current"
    );
    assert!(seeder.state().app().serving_only());
    let app = Arc::downgrade(seeder.state().app());
    // Let its sessions, mirror and content tasks run on the pool before the stop.
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    seeder.stop().await;
    assert_eq!(
        app.strong_count(),
        0,
        "the stop returns only once nothing holds the slot's app and store"
    );

    let state = DesktopState::open(Some(directory.path())).expect("the slot opens in full");
    state
        .initialize_content_storage()
        .await
        .expect("the blob store is free again");
    assert!(!state.app().serving_only());
}

/// Real-network rank 41: a stopped seeder gives back every thread it started. Each blob store
/// runs its own runtime (iroh-blobs builds one per store, a worker per CPU), which went only
/// once its GC loop let go of the store; a parked GC kept every stopped store's runtime alive.
///
/// The measurement runs alone in a process of its own
/// ([`stopped_seeders_measured_alone`]): the tests running beside it in this process open
/// blob stores of their own, whose runtime threads it would count.
#[cfg(windows)]
#[test]
fn stopped_seeders_give_back_their_blob_store_threads() {
    const ALONE: &str = "state::light_tests::stopped_seeders_measured_alone";
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            ALONE,
            "--ignored",
            "--test-threads",
            "1",
            "--nocapture",
        ])
        .output()
        .expect("run the measurement in its own process");
    let stdout = String::from_utf8_lossy(&output.stdout);
    println!("{stdout}");
    assert!(
        output.status.success(),
        "the measurement failed:
{stdout}
{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        stdout.contains("test result: ok. 1 passed"),
        "the measurement did not run:
{stdout}"
    );
}

/// The threads of this process's blob-store runtimes, by the name iroh-blobs gives them
/// (`iroh-blob-store-N`), from a Toolhelp snapshot and each thread's description.
#[cfg(windows)]
fn blob_store_threads() -> u32 {
    use windows::Win32::Foundation::{CloseHandle, HLOCAL, LocalFree};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows::Win32::System::Threading::{
        GetThreadDescription, OpenThread, THREAD_QUERY_LIMITED_INFORMATION,
    };

    let process = std::process::id();
    let mut count = 0;
    // SAFETY: the snapshot and every thread handle are closed below; the entry is sized as
    // Toolhelp requires, and each description is freed with LocalFree as documented.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0).expect("a thread snapshot");
        let mut entry = THREADENTRY32 {
            dwSize: u32::try_from(std::mem::size_of::<THREADENTRY32>()).unwrap(),
            ..Default::default()
        };
        let mut more = Thread32First(snapshot, &raw mut entry).is_ok();
        while more {
            if entry.th32OwnerProcessID == process
                && let Ok(thread) =
                    OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, entry.th32ThreadID)
            {
                if let Ok(description) = GetThreadDescription(thread) {
                    if description
                        .to_string()
                        .is_ok_and(|name| name.starts_with("iroh-blob-store-"))
                    {
                        count += 1;
                    }
                    let _ = LocalFree(Some(HLOCAL(description.0.cast())));
                }
                let _ = CloseHandle(thread);
            }
            more = Thread32Next(snapshot, &raw mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    count
}

/// [`stopped_seeders_give_back_their_blob_store_threads`]'s measurement, run alone in its
/// own process.
#[cfg(windows)]
#[tokio::test]
#[ignore = "run alone, in its own process, by stopped_seeders_give_back_their_blob_store_threads"]
async fn stopped_seeders_measured_alone() {
    use std::sync::Arc;

    use hub_net::EndpointMode;

    use crate::light_runtime::{InactiveRuntime, LightNoticeSink, SeederStart};

    struct NoopSink;
    impl LightNoticeSink for NoopSink {
        fn title(&self, _slot: &crate::account_slots::SlotId) -> String {
            "Yappers".to_owned()
        }
        fn content_hidden(&self) -> bool {
            true
        }
        fn show(&self, _title: &str, _body: &str) {}
        fn activity(&self, _slot: &crate::account_slots::SlotId, _count: u32) {}
    }

    let directories = (0..5)
        .map(|_| tempfile::tempdir().unwrap())
        .collect::<Vec<_>>();
    for directory in &directories {
        let state = DesktopState::open(Some(directory.path())).unwrap();
        state.create_account().await.unwrap();
        drop(state);
    }
    let (_signals, receiver) =
        tokio::sync::watch::channel(hub_app::ContentResourceSignals::unknown());
    let budget = Arc::new(hub_app::SeederBudget::new(receiver.clone()));
    let start = |index: usize| {
        InactiveRuntime::start_with_sink(
            crate::account_slots::SlotId::parse(&format!("{index:016x}")).unwrap(),
            directories[index].path(),
            None,
            Some(EndpointMode::LocalOnly),
            hub_core::time::unix_now_ms_saturating(),
            Arc::new(NoopSink),
            Some(SeederStart {
                budget: Arc::clone(&budget),
                signals: receiver.clone(),
            }),
        )
    };
    // The first seeder also starts what every later one shares (the seeder pool, the app
    // runtime): measure from after its stop.
    start(0).await.unwrap().stop().await;
    let settle = || tokio::time::sleep(std::time::Duration::from_secs(2));
    settle().await;
    let baseline = blob_store_threads();
    let mut running = Vec::new();
    for index in 1..5 {
        running.push(start(index).await.unwrap());
    }
    settle().await;
    let seeding = blob_store_threads();
    assert!(
        seeding > baseline,
        "the measurement must see the seeders' store threads"
    );
    // Real-network rank 41: each store's runtime runs a small fixed worker count, not one per
    // CPU, so four more seeders cost four small runtimes.
    let per_store = u32::try_from(hub_net::blobs::BLOB_STORE_RUNTIME_WORKERS).unwrap();
    assert!(
        seeding <= baseline + 4 * per_store,
        "four seeders started {} store threads ({baseline} -> {seeding}), at most {per_store} each",
        seeding - baseline
    );
    for seeder in running {
        seeder.stop().await;
    }
    settle().await;
    let stopped = blob_store_threads();
    println!("seeder threads: baseline {baseline}, four seeding {seeding}, stopped {stopped}");
    // Real-network rank 41: a stopped store's runtime used to be dropped on one of its own
    // workers, which it could not join, so each stopped seeder kept one store thread. Now
    // every store thread ends with its store.
    assert_eq!(
        stopped,
        baseline,
        "four stopped seeders kept {} store threads ({baseline} -> {stopped})",
        stopped.saturating_sub(baseline)
    );
}
