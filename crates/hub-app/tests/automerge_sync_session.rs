use automerge::{
    AutoCommit, ROOT, ScalarValue,
    sync::{Message, MessageVersion, State, SyncDoc},
    transaction::Transactable,
};
use hub_app::{
    HubApp,
    sync::{
        AccountDocumentDescriptor, AuthorizedDocumentSyncOffer, DocumentActor,
        DocumentCatchUpError, DocumentError, DocumentLimits, DocumentRegistry,
        DocumentSyncSessionError,
    },
};
use hub_core::{
    bounded::{BoundedBytes, BoundedVec},
    codec::encode_canonical_body,
    device_sync::{AutomergeMessageBytes, SyncBudget},
    device_sync::{AutomergeSyncMessage, SyncOpen},
    document::SyncDocumentDescriptor,
    domain::{
        AccountOperationBody, AccountOperationPayload, ContactRequested, OperationCausalParents,
    },
    governance::{
        DocumentIdBody, GovernanceRefs, OperationIdBody, ScopeIdBody, SignedOp, SignedOpUnsigned,
        derive_operation_id, derive_scope_id,
    },
    ids::{AccountId, FriendRequestId, IrohEndpointId, MailboxInboxId, ManifestId, OperationId},
    wire::{
        AccountOperationKind, DeviceOperationKind, DocumentKind, Ed25519Signature, WireVersion,
    },
};
use hub_crypto::{AccountMnemonic, DeviceKeyBundle, EntropyError, EntropySource};
use hub_store::PeerSyncKey;
use hub_viewbase::{
    DomainOperationRejectionReason, ExternalContactEvidenceCatalog, validate_complete_governance,
};

const MNEMONIC: &str =
    "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

/// Diagnostic only: on an access violation, illegal instruction, heap
/// corruption or stack overflow, print the faulting address, its offset in
/// this executable and a symbolized backtrace of the faulting thread to
/// stderr, so a crash says where it happened.
#[cfg(all(windows, feature = "scale-lab"))]
mod crash_trace {
    use std::ffi::c_void;

    #[repr(C)]
    struct ExceptionRecord {
        code: u32,
        flags: u32,
        record: *mut ExceptionRecord,
        address: *mut c_void,
        parameters: u32,
        information: [usize; 15],
    }

    #[repr(C)]
    struct ExceptionPointers {
        record: *mut ExceptionRecord,
        context: *mut c_void,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AddVectoredExceptionHandler(
            first: u32,
            handler: unsafe extern "system" fn(*mut ExceptionPointers) -> i32,
        ) -> *mut c_void;
        fn GetModuleHandleW(name: *const u16) -> *mut c_void;
        fn GetCurrentThreadId() -> u32;
    }

    unsafe extern "system" fn handler(pointers: *mut ExceptionPointers) -> i32 {
        let record = unsafe { &*(*pointers).record };
        if matches!(
            record.code,
            0xC000_0005 | 0xC000_001D | 0xC000_0374 | 0xC000_00FD
        ) {
            let base = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
            let address = record.address as usize;
            eprintln!(
                "R03_CRASH_TRACE code={:#x} address={address:#x} exe_offset={:#x} thread={} \
                 access={:?}",
                record.code,
                address.wrapping_sub(base),
                unsafe { GetCurrentThreadId() },
                &record.information[..record.parameters.min(15) as usize],
            );
            eprintln!("{}", std::backtrace::Backtrace::force_capture());
        }
        0
    }

    pub fn install() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| unsafe {
            AddVectoredExceptionHandler(1, handler);
        });
    }
}

/// The final measurement gate runs this single matrix. Empty Automerge
/// changes are genuine legal changes, not invented signed operations: every
/// row reports both cardinalities and the actual uncompressed byte size.
#[cfg(feature = "scale-lab")]
#[test]
fn r03_valid_history_noop_and_small_delta_measurement_matrix() {
    use automerge::{ActorId, transaction::CommitOptions};
    use std::{collections::BTreeMap, fmt::Write as _, sync::Arc, time::Instant};
    #[cfg(windows)]
    crash_trace::install();
    fn crash_marker(message: &str) {
        use std::io::Write as _;
        // Direct stderr bypasses libtest's captured output, which dies with an AV.
        let mut stderr = std::io::stderr().lock();
        writeln!(stderr, "R03_CRASH_DIAGNOSTIC {message}").unwrap();
        stderr.flush().unwrap();
    }
    let crash_evidence = std::env::var_os("IROH_R03_CRASH_EVIDENCE_DIR")
        .map(std::path::PathBuf::from)
        .map(|directory| {
            let directory = directory.join(format!("matrix-{}", std::process::id()));
            std::fs::create_dir_all(&directory).unwrap();
            crash_marker(&format!("evidence={}", directory.display()));
            directory
        });
    let mut report = String::from(
        "# R03 document-session history matrix\n\nThese are real authenticated document-session operations. Transport/audio/CPU-lane measurements are a separate attached scenario; wall time here is not CPU time.\n\n|changes|signed operations|bytes|siblings|cache|case|wall us|load-decodes|candidate-decodes|payload copies|serialized bytes|full saves|actual decoded changes|actual decoded operations|full fallback|\n|---:|---:|---:|---:|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|\n",
    );
    // Persisted bytes of the same delta, by (siblings, cached), at every history size.
    let mut delta_serialized = BTreeMap::<(usize, bool), u64>::new();
    for changes in [1_000usize, 10_000, 100_000] {
        for siblings in [1usize, 4] {
            for cached in [false, true] {
                let cell = format!("changes={changes} siblings={siblings} cached={cached}");
                crash_marker(&format!("{cell} phase=begin"));
                let root = AccountMnemonic::import(MNEMONIC)
                    .unwrap()
                    .derive_root_signing_key()
                    .unwrap();
                let account = root.account_id();
                let devices = (1..=siblings + 1)
                    .map(|seed| Arc::new(device(seed as u8)))
                    .collect::<Vec<_>>();
                let mut governance = Vec::new();
                let mut heads = Vec::new();
                for (index, device) in devices.iter().enumerate() {
                    let authorization = root
                        .authorize_device(
                            device,
                            r03_measurement_endpoint(11 + index as u8),
                            MailboxInboxId::from_bytes([9; 32]),
                            GovernanceRefs::new(heads).unwrap(),
                            index as u64,
                        )
                        .unwrap();
                    heads = vec![authorization.unsigned.governance_op_id];
                    governance.push(authorization);
                }
                let manifest_id = validate_complete_governance(account, &governance)
                    .unwrap()
                    .reduction()
                    .manifest
                    .clone()
                    .unwrap()
                    .manifest_id;
                let descriptor = account_core_descriptor(account);
                let directories = (0..=siblings)
                    .map(|_| tempfile::tempdir().unwrap())
                    .collect::<Vec<_>>();
                let apps = directories
                    .iter()
                    .map(|dir| Arc::new(HubApp::open(Some(dir.path())).unwrap()))
                    .collect::<Vec<_>>();
                for app in &apps {
                    let mut frontier = Vec::new();
                    for operation in &governance {
                        frontier = app
                            .store()
                            .governance()
                            .append(operation, &frontier)
                            .unwrap();
                    }
                    app.rebuild_account(
                        account,
                        std::slice::from_ref(&descriptor.body),
                        &ExternalContactEvidenceCatalog::empty(),
                    )
                    .unwrap();
                    app.set_document_schema_cache_measurement_mode(cached);
                }
                let signed = r03_signed_history_operation(&devices[0], &descriptor, manifest_id);
                devices[0].prove_locally_authored(&signed).unwrap();
                let mut raw = AutoCommit::new();
                raw.set_actor(ActorId::from(vec![1]));
                raw.put(
                    ROOT,
                    operation_key(signed.unsigned.operation_id),
                    ScalarValue::Bytes(encode_canonical_body(&signed).unwrap()),
                )
                .unwrap();
                raw.commit();
                for _ in 1..changes {
                    raw.empty_change(CommitOptions::default());
                }
                let bytes = raw.save_nocompress();
                if let Some(directory) = &crash_evidence {
                    std::fs::write(
                        directory.join(format!("{changes}-{siblings}-{cached}-initial.automerge")),
                        &bytes,
                    )
                    .unwrap();
                }
                crash_marker(&format!(
                    "{cell} phase=initial-cold-extract bytes={}",
                    bytes.len()
                ));
                assert!(
                    bytes.len() <= 16 * 1024 * 1024,
                    "actual lawful history must fit existing byte cap"
                );
                let (extracted, heads) = hub_app::sync::SignedOpDocument::extract_saved(
                    descriptor.clone(),
                    &bytes,
                    DocumentLimits::production(),
                )
                .unwrap();
                assert_eq!(extracted.change_count, changes);
                assert_eq!(extracted.operations.len(), 1);
                assert!(extracted.rejected.is_empty());
                let stored =
                    hub_store::DocumentDescriptor::new(account, descriptor.body.clone()).unwrap();
                for app in &apps {
                    app.store()
                        .documents()
                        .compare_and_replace(&stored, None, &heads, &bytes)
                        .unwrap();
                }
                crash_marker(&format!("{cell} phase=warm-exchange"));
                let host = &apps[0];
                let mut settled = Vec::new();
                for index in 1..=siblings {
                    let mut local = r03_open_measurement_session(
                        &apps[0],
                        &devices[0],
                        &devices[index],
                        11 + index as u8,
                        &descriptor,
                        manifest_id,
                    );
                    let mut remote = r03_open_measurement_session(
                        &apps[index],
                        &devices[index],
                        &devices[0],
                        11,
                        &descriptor,
                        manifest_id,
                    );
                    exchange_until_idle(&mut local, &mut remote);
                    settled.push(local);
                }
                let noop_before = host.document_schema_cache_work();
                let elapsed = std::thread::scope(|scope| {
                    let workers = settled
                        .iter_mut()
                        .map(|local| {
                            scope.spawn(move || {
                                let start = Instant::now();
                                for _ in 0..8 {
                                    assert!(local.next_message().unwrap().is_none());
                                }
                                start.elapsed().as_micros()
                            })
                        })
                        .collect::<Vec<_>>();
                    workers
                        .into_iter()
                        .map(|worker| worker.join().unwrap())
                        .max()
                        .unwrap()
                });
                let noop_after = host.document_schema_cache_work();
                assert_eq!(
                    noop_after.candidate_decoded_operations
                        - noop_before.candidate_decoded_operations,
                    0
                );
                drop(settled);
                let before = host.document_schema_cache_work();
                writeln!(
                    report,
                    "|{changes}|1|{}|{siblings}|{cached}|settled-noop|{elapsed}|{}|{}|{}|{}|{}|{}|{}|{}|",
                    bytes.len(),
                    noop_after.load_decoded_changes - noop_before.load_decoded_changes,
                    noop_after.successful_candidate_decoded_changes
                        - noop_before.successful_candidate_decoded_changes,
                    noop_after.copied_document_bytes - noop_before.copied_document_bytes,
                    noop_after.successful_candidate_serialized_bytes
                        - noop_before.successful_candidate_serialized_bytes,
                    noop_after.successful_candidate_full_saves
                        - noop_before.successful_candidate_full_saves,
                    noop_after.candidate_decoded_changes - noop_before.candidate_decoded_changes,
                    noop_after.candidate_decoded_operations - noop_before.candidate_decoded_operations,
                    noop_after.candidate_full_fallbacks - noop_before.candidate_full_fallbacks
                )
                .unwrap();
                for index in 1..=siblings {
                    let operation =
                        r03_signed_history_operation(&devices[index], &descriptor, manifest_id);
                    let mut delta = raw.fork();
                    delta
                        .put(
                            ROOT,
                            operation_key(operation.unsigned.operation_id),
                            ScalarValue::Bytes(encode_canonical_body(&operation).unwrap()),
                        )
                        .unwrap();
                    delta.commit();
                    let bytes = delta.save_nocompress();
                    if let Some(directory) = &crash_evidence {
                        std::fs::write(
                            directory.join(format!(
                                "{changes}-{siblings}-{cached}-delta-{index}.automerge"
                            )),
                            &bytes,
                        )
                        .unwrap();
                    }
                    crash_marker(&format!(
                        "{cell} phase=delta-persist worker={index} bytes={}",
                        bytes.len()
                    ));
                    let mut heads = delta
                        .get_heads()
                        .into_iter()
                        .map(|head| head.0)
                        .collect::<Vec<_>>();
                    heads.sort();
                    let previous = apps[index]
                        .store()
                        .documents()
                        .get(account, descriptor.document_id)
                        .unwrap()
                        .unwrap();
                    apps[index]
                        .store()
                        .documents()
                        .compare_and_replace(&stored, Some(previous.revision), &heads, &bytes)
                        .unwrap();
                }
                let started = Instant::now();
                std::thread::scope(|scope| {
                    let workers = (1..=siblings)
                        .map(|index| {
                            let descriptor = &descriptor;
                            let devices = &devices;
                            let apps = &apps;
                            scope.spawn(move || {
                                crash_marker(&format!(
                                    "changes={changes} siblings={siblings} cached={cached} worker={index} phase=delta-exchange-begin"
                                ));
                                let mut local = r03_open_measurement_session(
                                    &apps[0],
                                    &devices[0],
                                    &devices[index],
                                    11 + index as u8,
                                    descriptor,
                                    manifest_id,
                                );
                                let mut remote = r03_open_measurement_session(
                                    &apps[index],
                                    &devices[index],
                                    &devices[0],
                                    11,
                                    descriptor,
                                    manifest_id,
                                );
                                exchange_until_idle(&mut local, &mut remote);
                                crash_marker(&format!(
                                    "changes={changes} siblings={siblings} cached={cached} worker={index} phase=delta-exchange-end"
                                ));
                            })
                        })
                        .collect::<Vec<_>>();
                    for worker in workers {
                        worker.join().unwrap();
                    }
                });
                let after = host.document_schema_cache_work();
                let result = host
                    .store()
                    .documents()
                    .get(account, descriptor.document_id)
                    .unwrap()
                    .unwrap();
                crash_marker(&format!(
                    "{cell} phase=result-cold-extract bytes={}",
                    result.bytes.len()
                ));
                let (result, _) = hub_app::sync::SignedOpDocument::extract_saved(
                    descriptor.clone(),
                    &result.bytes,
                    DocumentLimits::production(),
                )
                .unwrap();
                assert_eq!(result.operations.len(), siblings + 1);
                assert_eq!(result.change_count, changes + siblings);
                // This independent full extraction is outside the measured counters.
                // Document/peer CAS retries can redo bounded deltas, never whole history.
                let delta_changes =
                    after.candidate_decoded_changes - before.candidate_decoded_changes;
                let delta_operations =
                    after.candidate_decoded_operations - before.candidate_decoded_operations;
                assert!(
                    delta_changes <= (siblings * 32) as u64,
                    "actual delta visits grew with history"
                );
                assert!(
                    delta_operations <= (siblings * 32) as u64,
                    "actual operation decodes grew with history"
                );
                assert_eq!(
                    after.candidate_full_fallbacks - before.candidate_full_fallbacks,
                    0
                );
                // Persistence appends each delta to the stored payload: no
                // whole-history save, and the same bytes at every history size.
                let serialized = after.successful_candidate_serialized_bytes
                    - before.successful_candidate_serialized_bytes;
                let full_saves =
                    after.successful_candidate_full_saves - before.successful_candidate_full_saves;
                assert_eq!(full_saves, 0, "a small delta re-encoded the whole history");
                assert!(
                    serialized > 0 && serialized <= (siblings * 2_048) as u64,
                    "persisted delta bytes grew with history"
                );
                assert_eq!(
                    *delta_serialized
                        .entry((siblings, cached))
                        .or_insert(serialized),
                    serialized,
                    "persisted delta bytes depend on history size"
                );
                // A warm cache applies deltas in place: no cold history load.
                if cached {
                    assert_eq!(after.full_loads - before.full_loads, 0);
                    assert_eq!(after.load_decoded_changes - before.load_decoded_changes, 0);
                }
                // Cold reloads remain reported for cached=false; cached=true still
                // makes no flat total-CPU claim (causal clocks, store copies).
                writeln!(
                    report,
                    "|{changes}|{}|{}|{siblings}|{cached}|one-delta-per-sibling|{}|{}|{}|{}|{}|{}|{}|{}|{}|",
                    siblings + 1,
                    bytes.len(),
                    started.elapsed().as_micros(),
                    after.load_decoded_changes - before.load_decoded_changes,
                    after.successful_candidate_decoded_changes
                        - before.successful_candidate_decoded_changes,
                    after.copied_document_bytes - before.copied_document_bytes,
                    serialized,
                    full_saves,
                    delta_changes,
                    delta_operations,
                    after.candidate_full_fallbacks - before.candidate_full_fallbacks
                )
                .unwrap();
                crash_marker(&format!("{cell} phase=end"));
            }
        }
    }
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    let destination = target.join("scale-lab/r03-document-history.md");
    std::fs::create_dir_all(destination.parent().unwrap()).unwrap();
    std::fs::write(&destination, &report).unwrap();
    println!("{report}\nActual report: {}", destination.display());
}

#[cfg(feature = "scale-lab")]
async fn r03_exchange_on_cpu(
    left: &mut hub_app::sync::DocumentSyncSession<'_>,
    right: &mut hub_app::sync::DocumentSyncSession<'_>,
) {
    for _ in 0..16 {
        let a = left.next_message_on_cpu().await.unwrap();
        if let Some(message) = a.as_ref() {
            right.receive_message_on_cpu(message.clone()).await.unwrap();
        }
        let b = right.next_message_on_cpu().await.unwrap();
        if let Some(message) = b.as_ref() {
            left.receive_message_on_cpu(message.clone()).await.unwrap();
        }
        if a.is_none() && b.is_none() {
            return;
        }
    }
    panic!("worker-backed account sync did not converge");
}

#[cfg(feature = "scale-lab")]
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn r03_actual_account_worker_wall_and_scheduler_measurement_audio_unmeasured() {
    use automerge::{ActorId, transaction::CommitOptions};
    use std::{fmt::Write as _, sync::Arc, time::Instant};
    let mut report = String::from(
        "# Actual account CPU worker wall metrics\n\nAudio p95/p99: UNMEASURED. Scheduler-heartbeat lateness is a separate runtime metric, not an audio fixture. Worker wall time is not CPU time. Histories remain lawful empty changes plus actual signed operations; received deltas apply in place and append to the stored payload, while cold loads and Automerge sync bookkeeping remain history-dependent.\n\n|changes|siblings|peak host jobs|samples|queue p95 us|queue p99 us|job p95 us|job p99 us|scheduler p95 us|scheduler p99 us|\n|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|\n",
    );
    for changes in [1_000usize, 10_000, 100_000] {
        for siblings in [1usize, 4] {
            let root = AccountMnemonic::import(MNEMONIC)
                .unwrap()
                .derive_root_signing_key()
                .unwrap();
            let account = root.account_id();
            let devices: Vec<_> = (1..=siblings + 1)
                .map(|n| Arc::new(device(n as u8)))
                .collect();
            let mut governance = Vec::new();
            let mut frontier = Vec::new();
            for (index, device) in devices.iter().enumerate() {
                let authorization = root
                    .authorize_device(
                        device,
                        r03_measurement_endpoint(11 + index as u8),
                        MailboxInboxId::from_bytes([9; 32]),
                        GovernanceRefs::new(frontier).unwrap(),
                        index as u64,
                    )
                    .unwrap();
                frontier = vec![authorization.unsigned.governance_op_id];
                governance.push(authorization);
            }
            let manifest = validate_complete_governance(account, &governance)
                .unwrap()
                .reduction()
                .manifest
                .as_ref()
                .unwrap()
                .manifest_id;
            let descriptor = account_core_descriptor(account);
            let dirs: Vec<_> = (0..=siblings)
                .map(|_| tempfile::tempdir().unwrap())
                .collect();
            let apps: Vec<_> = dirs
                .iter()
                .map(|dir| Arc::new(HubApp::open(Some(dir.path())).unwrap()))
                .collect();
            for app in &apps {
                let mut heads = Vec::new();
                for operation in &governance {
                    heads = app.store().governance().append(operation, &heads).unwrap();
                }
                app.rebuild_account(
                    account,
                    std::slice::from_ref(&descriptor.body),
                    &ExternalContactEvidenceCatalog::empty(),
                )
                .unwrap();
            }
            let signed = r03_signed_history_operation(&devices[0], &descriptor, manifest);
            devices[0].prove_locally_authored(&signed).unwrap();
            let mut raw = AutoCommit::new();
            raw.set_actor(ActorId::from(vec![1]));
            raw.put(
                ROOT,
                operation_key(signed.unsigned.operation_id),
                ScalarValue::Bytes(encode_canonical_body(&signed).unwrap()),
            )
            .unwrap();
            raw.commit();
            for _ in 1..changes {
                raw.empty_change(CommitOptions::default());
            }
            let bytes = raw.save_nocompress();
            assert!(bytes.len() <= 16 * 1024 * 1024);
            let (oracle, heads) = hub_app::sync::SignedOpDocument::extract_saved(
                descriptor.clone(),
                &bytes,
                DocumentLimits::production(),
            )
            .unwrap();
            assert_eq!(oracle.change_count, changes);
            let stored =
                hub_store::DocumentDescriptor::new(account, descriptor.body.clone()).unwrap();
            for app in &apps {
                app.store()
                    .documents()
                    .compare_and_replace(&stored, None, &heads, &bytes)
                    .unwrap();
            }
            // Setup is deliberately outside the heartbeat/worker measurement interval.
            let mut pairs = Vec::new();
            for index in 1..=siblings {
                let left = r03_open_measurement_session(
                    &apps[0],
                    &devices[0],
                    &devices[index],
                    11 + index as u8,
                    &descriptor,
                    manifest,
                );
                let right = r03_open_measurement_session(
                    &apps[index],
                    &devices[index],
                    &devices[0],
                    11,
                    &descriptor,
                    manifest,
                );
                pairs.push((left, right));
            }
            // Material one-operation delta on each actual signed sibling. Updating
            // remote snapshots after setup also exercises worker-side cold loading.
            for index in 1..=siblings {
                let operation =
                    r03_signed_history_operation(&devices[index], &descriptor, manifest);
                let mut delta = raw.fork();
                delta
                    .put(
                        ROOT,
                        operation_key(operation.unsigned.operation_id),
                        ScalarValue::Bytes(encode_canonical_body(&operation).unwrap()),
                    )
                    .unwrap();
                delta.commit();
                let data = delta.save_nocompress();
                let mut heads: Vec<_> = delta.get_heads().into_iter().map(|head| head.0).collect();
                heads.sort();
                let previous = apps[index]
                    .store()
                    .documents()
                    .get(account, descriptor.document_id)
                    .unwrap()
                    .unwrap();
                apps[index]
                    .store()
                    .documents()
                    .compare_and_replace(&stored, Some(previous.revision), &heads, &data)
                    .unwrap();
            }
            let stop = tokio_util::sync::CancellationToken::new();
            let stopped = stop.clone();
            let heartbeat = tokio::spawn(async move {
                let mut samples = Vec::new();
                let mut ticker = tokio::time::interval(std::time::Duration::from_millis(2));
                ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    tokio::select! {
                        _ = stopped.cancelled() => return samples,
                        scheduled = ticker.tick() => {
                            if samples.len() == 1_024 { samples.remove(0); }
                            samples.push(tokio::time::Instant::now().saturating_duration_since(scheduled).as_micros() as u64);
                        }
                    }
                }
            });
            let started = Instant::now();
            if siblings == 1 {
                let (left, right) = &mut pairs[0];
                r03_exchange_on_cpu(left, right).await;
            } else {
                let [a, b, c, d] = pairs.as_mut_slice() else {
                    unreachable!()
                };
                tokio::join!(
                    r03_exchange_on_cpu(&mut a.0, &mut a.1),
                    r03_exchange_on_cpu(&mut b.0, &mut b.1),
                    r03_exchange_on_cpu(&mut c.0, &mut c.1),
                    r03_exchange_on_cpu(&mut d.0, &mut d.1)
                );
            }
            let elapsed = started.elapsed();
            stop.cancel();
            let mut pulse = heartbeat.await.unwrap();
            pulse.sort_unstable();
            let at = |n| {
                if pulse.is_empty() {
                    0
                } else {
                    pulse[((pulse.len() - 1) * n) / 100]
                }
            };
            let work = apps[0].document_cpu_lane_work();
            assert!(work.peak_running <= 2);
            assert!(work.queue_samples > 0);
            let snapshot = apps[0]
                .store()
                .documents()
                .get(account, descriptor.document_id)
                .unwrap()
                .unwrap();
            let (cold, _) = hub_app::sync::SignedOpDocument::extract_saved(
                descriptor.clone(),
                &snapshot.bytes,
                DocumentLimits::production(),
            )
            .unwrap();
            assert_eq!(cold.change_count, changes + siblings);
            assert_eq!(cold.operations.len(), siblings + 1);
            assert!(
                oracle
                    .operations
                    .iter()
                    .all(|op| cold.operations.contains(op))
            );
            writeln!(
                report,
                "|{changes}|{siblings}|{}|{}|{}|{}|{}|{}|{}|{}|",
                work.peak_running,
                work.queue_samples,
                work.queue_p95_us,
                work.queue_p99_us,
                work.run_p95_us,
                work.run_p99_us,
                at(95),
                at(99)
            )
            .unwrap();
            writeln!(
                report,
                "\nCase wall: {} us; scheduler samples: {}.\n",
                elapsed.as_micros(),
                pulse.len()
            )
            .unwrap();
        }
    }
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"));
    let path = target.join("scale-lab/r03-account-worker-wall.md");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, &report).unwrap();
    println!("{report}\nActual worker report: {}", path.display());
}

#[cfg(feature = "scale-lab")]
fn r03_open_measurement_session<'a>(
    app: &'a HubApp,
    local: &DeviceKeyBundle,
    peer: &DeviceKeyBundle,
    peer_endpoint: u8,
    descriptor: &AccountDocumentDescriptor,
    manifest: ManifestId,
) -> hub_app::sync::DocumentSyncSession<'a> {
    let context = app
        .authorize_sync_peer(
            descriptor.account_id,
            peer.device_id(),
            peer.generation(),
            r03_measurement_endpoint(peer_endpoint),
        )
        .unwrap();
    app.open_document_sync_session(
        context,
        &sync_open(descriptor, manifest, peer.device_id(), peer.generation()),
        descriptor.clone(),
        actor(local),
        DocumentLimits::production(),
        SyncBudget::profile_maximum(),
    )
    .unwrap()
}

#[cfg(feature = "scale-lab")]
fn r03_measurement_endpoint(marker: u8) -> IrohEndpointId {
    IrohEndpointId::from_bytes(
        *iroh::SecretKey::from_bytes(&[marker; 32])
            .public()
            .as_bytes(),
    )
}

#[cfg(feature = "scale-lab")]
fn r03_signed_history_operation(
    device: &DeviceKeyBundle,
    descriptor: &AccountDocumentDescriptor,
    manifest: ManifestId,
) -> SignedOp {
    let mut body = signed_operation(device, descriptor, manifest)
        .unsigned
        .id_body;
    body.payload = BoundedBytes::new(
        encode_canonical_body(&AccountOperationPayload {
            version: WireVersion::new(),
            operation_kind: AccountOperationKind::CONTACT_REQUESTED,
            causal_parents: OperationCausalParents::new(Vec::new()).unwrap(),
            operation_body: AccountOperationBody::new(
                encode_canonical_body(&ContactRequested {
                    version: WireVersion::new(),
                    request_id: FriendRequestId::from_bytes([45; 16]),
                    peer_account: AccountId::from_bytes([44; 32]),
                    ext: Default::default(),
                })
                .unwrap(),
            )
            .unwrap(),
        })
        .unwrap(),
    )
    .unwrap();
    device
        .sign_operation(SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id: derive_operation_id(&body).unwrap(),
            id_body: body,
        })
        .unwrap()
}

struct Fixture {
    app_a: HubApp,
    app_b: HubApp,
    device_a: DeviceKeyBundle,
    device_b: DeviceKeyBundle,
    descriptor: AccountDocumentDescriptor,
    manifest_id: ManifestId,
}

fn fixture(path_a: &std::path::Path, path_b: &std::path::Path) -> Fixture {
    let root = AccountMnemonic::import(MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let account_id = root.account_id();
    let device_a = device(1);
    let device_b = device(2);
    let mailbox = MailboxInboxId::from_bytes([9; 32]);
    let authorize_a = root
        .authorize_device(
            &device_a,
            stable_endpoint(account_id, &device_a, 11),
            mailbox,
            GovernanceRefs::new(Vec::new()).unwrap(),
            0,
        )
        .unwrap();
    let authorize_b = root
        .authorize_device(
            &device_b,
            stable_endpoint(account_id, &device_b, 12),
            mailbox,
            GovernanceRefs::new(vec![authorize_a.unsigned.governance_op_id]).unwrap(),
            1,
        )
        .unwrap();
    let governance = vec![authorize_a.clone(), authorize_b.clone()];
    let manifest_id = validate_complete_governance(account_id, &governance)
        .unwrap()
        .reduction()
        .manifest
        .clone()
        .unwrap()
        .manifest_id;
    let descriptor = account_core_descriptor(account_id);
    let app_a = HubApp::open(Some(path_a)).unwrap();
    let app_b = HubApp::open(Some(path_b)).unwrap();
    for app in [&app_a, &app_b] {
        let first = app.store().governance().append(&authorize_a, &[]).unwrap();
        app.store()
            .governance()
            .append(&authorize_b, &first)
            .unwrap();
        app.rebuild_account(
            account_id,
            std::slice::from_ref(&descriptor.body),
            &ExternalContactEvidenceCatalog::empty(),
        )
        .unwrap();
        app.rebuild_account_view(account_id).unwrap();
    }
    Fixture {
        app_a,
        app_b,
        device_a,
        device_b,
        descriptor,
        manifest_id,
    }
}

#[test]
fn automerge_unsigned_op_has_no_effect() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let fixture = fixture(dir_a.path(), dir_b.path());
    let operation = signed_operation(&fixture.device_b, &fixture.descriptor, fixture.manifest_id);
    let local = fixture.device_b.prove_locally_authored(&operation).unwrap();
    fixture
        .app_b
        .local_documents()
        .publish(
            &local,
            None,
            fixture.descriptor.clone(),
            actor(&fixture.device_b),
            DocumentLimits::production(),
        )
        .unwrap();

    let mut session_a = open_session_a(&fixture, SyncBudget::profile_maximum());
    let mut session_b = open_session_b(&fixture, SyncBudget::profile_maximum());
    for _ in 0..16 {
        let b_to_a = session_b.next_message().unwrap();
        if let Some(message) = &b_to_a {
            session_a.receive_message(message).unwrap();
        }
        let a_to_b = session_a.next_message().unwrap();
        if let Some(message) = &a_to_b {
            session_b.receive_message(message).unwrap();
        }
        if b_to_a.is_none() && a_to_b.is_none() {
            break;
        }
    }
    assert!(session_a.next_message().unwrap().is_none());
    assert!(session_b.next_message().unwrap().is_none());
    drop(session_a);
    drop(session_b);

    let mut persisted = DocumentRegistry::new(fixture.app_a.store())
        .load_or_create(
            fixture.descriptor.clone(),
            actor(&fixture.device_a),
            DocumentLimits::production(),
        )
        .unwrap();
    assert_eq!(
        persisted.document_mut().extract().unwrap().operations,
        vec![operation.clone()]
    );
    drop(persisted);
    let trusted_before = fixture
        .app_a
        .rebuild_account(
            fixture.descriptor.account_id,
            std::slice::from_ref(&fixture.descriptor.body),
            &ExternalContactEvidenceCatalog::empty(),
        )
        .unwrap();

    let mut invalid_variant = operation;
    invalid_variant.device_signature = Ed25519Signature::from_bytes([77; 64]);
    let unauthorized_device = device(3);
    let unauthorized_operation = signed_operation(
        &unauthorized_device,
        &fixture.descriptor,
        fixture.manifest_id,
    );
    let mut b_document = DocumentRegistry::new(fixture.app_b.store())
        .load_or_create(
            fixture.descriptor.clone(),
            actor(&fixture.device_b),
            DocumentLimits::production(),
        )
        .unwrap();
    b_document.document_mut().append(&invalid_variant).unwrap();
    b_document
        .document_mut()
        .append(&unauthorized_operation)
        .unwrap();
    fixture
        .app_b
        .local_documents()
        .persist_candidate(&mut b_document)
        .unwrap();
    drop(b_document);
    let mut variant_session_a = open_session_a(&fixture, SyncBudget::profile_maximum());
    let mut variant_session_b = open_session_b(&fixture, SyncBudget::profile_maximum());
    for _ in 0..16 {
        let b_to_a = variant_session_b.next_message().unwrap();
        if let Some(message) = &b_to_a {
            variant_session_a.receive_message(message).unwrap();
        }
        let a_to_b = variant_session_a.next_message().unwrap();
        if let Some(message) = &a_to_b {
            variant_session_b.receive_message(message).unwrap();
        }
        if b_to_a.is_none() && a_to_b.is_none() {
            break;
        }
    }
    drop(variant_session_a);
    drop(variant_session_b);
    let mut replicated_variants = DocumentRegistry::new(fixture.app_a.store())
        .load_or_create(
            fixture.descriptor.clone(),
            actor(&fixture.device_a),
            DocumentLimits::production(),
        )
        .unwrap();
    assert_eq!(
        replicated_variants
            .document_mut()
            .extract()
            .unwrap()
            .operations
            .len(),
        3
    );
    drop(replicated_variants);
    let trusted_after = fixture
        .app_a
        .rebuild_account(
            fixture.descriptor.account_id,
            std::slice::from_ref(&fixture.descriptor.body),
            &ExternalContactEvidenceCatalog::empty(),
        )
        .unwrap();
    assert_eq!(
        trusted_after.account.snapshot(),
        trusted_before.account.snapshot()
    );
    let source_b = trusted_after
        .sources
        .iter()
        .find(|source| source.device_id() == fixture.device_b.device_id())
        .unwrap();
    assert_eq!(source_b.accepted().len(), 1);
    assert_eq!(
        source_b.accepted()[0].operation().unsigned.operation_id,
        invalid_variant.unsigned.operation_id
    );
    let peer_key = PeerSyncKey::new(
        fixture.descriptor.account_id,
        fixture.descriptor.document_id,
        fixture.device_b.device_id(),
        fixture.device_b.generation(),
    )
    .unwrap();
    assert!(
        fixture
            .app_a
            .store()
            .documents()
            .peer_sync_state(peer_key)
            .unwrap()
            .is_some()
    );

    let account_id = fixture.descriptor.account_id;
    let descriptor = fixture.descriptor.clone();
    let manifest_id = fixture.manifest_id;
    let device_a_id = fixture.device_a.device_id();
    let device_a_generation = fixture.device_a.generation();
    let device_b_id = fixture.device_b.device_id();
    let device_b_generation = fixture.device_b.generation();
    drop(fixture);

    let reopened_a = HubApp::open(Some(dir_a.path())).unwrap();
    let reopened_b = HubApp::open(Some(dir_b.path())).unwrap();
    for app in [&reopened_a, &reopened_b] {
        app.rebuild_account(
            account_id,
            std::slice::from_ref(&descriptor.body),
            &ExternalContactEvidenceCatalog::empty(),
        )
        .unwrap();
    }
    let context_a = reopened_a
        .authorize_sync_peer(
            account_id,
            device_b_id,
            device_b_generation,
            IrohEndpointId::from_bytes([12; 32]),
        )
        .unwrap();
    let context_b = reopened_b
        .authorize_sync_peer(
            account_id,
            device_a_id,
            device_a_generation,
            IrohEndpointId::from_bytes([11; 32]),
        )
        .unwrap();
    let mut resumed_a = reopened_a
        .open_document_sync_session(
            context_a,
            &sync_open(&descriptor, manifest_id, device_b_id, device_b_generation),
            descriptor.clone(),
            DocumentActor::new(device_a_id, device_a_generation).unwrap(),
            DocumentLimits::production(),
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    let mut resumed_b = reopened_b
        .open_document_sync_session(
            context_b,
            &sync_open(&descriptor, manifest_id, device_a_id, device_a_generation),
            descriptor.clone(),
            DocumentActor::new(device_b_id, device_b_generation).unwrap(),
            DocumentLimits::production(),
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    for _ in 0..8 {
        let b_to_a = resumed_b.next_message().unwrap();
        if let Some(message) = &b_to_a {
            resumed_a.receive_message(message).unwrap();
        }
        let a_to_b = resumed_a.next_message().unwrap();
        if let Some(message) = &a_to_b {
            resumed_b.receive_message(message).unwrap();
        }
        if b_to_a.is_none() && a_to_b.is_none() {
            break;
        }
    }
    drop(resumed_a);
    drop(resumed_b);
    let mut reloaded = DocumentRegistry::new(reopened_a.store())
        .load_or_create(
            descriptor.clone(),
            DocumentActor::new(device_a_id, device_a_generation).unwrap(),
            DocumentLimits::production(),
        )
        .unwrap();
    assert_eq!(
        reloaded.document_mut().extract().unwrap().operations.len(),
        3
    );
    drop(reloaded);
    let trusted_restarted = reopened_a
        .rebuild_account(
            descriptor.account_id,
            std::slice::from_ref(&descriptor.body),
            &ExternalContactEvidenceCatalog::empty(),
        )
        .unwrap();
    assert_eq!(
        trusted_restarted.account.snapshot(),
        trusted_before.account.snapshot()
    );
}

#[test]
fn automerge_sync_limits_history_growth() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let fixture = fixture(dir_a.path(), dir_b.path());
    let limits = DocumentLimits::bounded(16 * 1024 * 1024, 3, 32, 16 * 1024 * 1024, 32).unwrap();
    let mut previous = None;
    for source_seq in 1..=2 {
        let operation = opaque_operation(
            &fixture.device_b,
            &fixture.descriptor,
            fixture.manifest_id,
            source_seq,
            previous,
        );
        previous = Some(operation.unsigned.operation_id);
        append_remote_history(&fixture, &operation);
        sync_history_with_limits(&fixture, limits).unwrap();
    }

    let Fixture {
        app_a,
        app_b,
        device_a,
        device_b,
        descriptor,
        manifest_id,
    } = fixture;
    drop(app_a);
    drop(app_b);
    let fixture = Fixture {
        app_a: HubApp::open(Some(dir_a.path())).unwrap(),
        app_b: HubApp::open(Some(dir_b.path())).unwrap(),
        device_a,
        device_b,
        descriptor,
        manifest_id,
    };
    for app in [&fixture.app_a, &fixture.app_b] {
        app.rebuild_account(
            fixture.descriptor.account_id,
            std::slice::from_ref(&fixture.descriptor.body),
            &ExternalContactEvidenceCatalog::empty(),
        )
        .unwrap();
    }

    let third = opaque_operation(
        &fixture.device_b,
        &fixture.descriptor,
        fixture.manifest_id,
        3,
        previous,
    );
    previous = Some(third.unsigned.operation_id);
    append_remote_history(&fixture, &third);
    sync_history_with_limits(&fixture, limits).unwrap();
    let baseline = fixture
        .app_a
        .store()
        .documents()
        .get(
            fixture.descriptor.account_id,
            fixture.descriptor.document_id,
        )
        .unwrap()
        .unwrap();

    let fourth = opaque_operation(
        &fixture.device_b,
        &fixture.descriptor,
        fixture.manifest_id,
        4,
        previous,
    );
    append_remote_history(&fixture, &fourth);
    for _ in 0..2 {
        let error = sync_history_with_limits(&fixture, limits).unwrap_err();
        assert!(matches!(
            *error,
            DocumentSyncSessionError::Document(DocumentError::ChangesLimit {
                actual: 4,
                limit: 3
            })
        ));
        let after = fixture
            .app_a
            .store()
            .documents()
            .get(
                fixture.descriptor.account_id,
                fixture.descriptor.document_id,
            )
            .unwrap()
            .unwrap();
        assert_eq!(after.descriptor, baseline.descriptor);
        assert_eq!(after.heads, baseline.heads);
        assert_eq!(after.bytes, baseline.bytes);
        let mut persisted = DocumentRegistry::new(fixture.app_a.store())
            .load_or_create(fixture.descriptor.clone(), actor(&fixture.device_a), limits)
            .unwrap();
        assert_eq!(persisted.document_mut().metrics().change_count, 3);
    }
}

#[test]
fn note_partition_evidence_and_retired_activity_rebuild_one_cross_document_source_chain() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let fixture = fixture(dir_a.path(), dir_b.path());
    let note = AccountDocumentDescriptor::note(fixture.descriptor.account_id, 7, 1).unwrap();
    let activity =
        AccountDocumentDescriptor::activity(fixture.descriptor.account_id, 2026, 7).unwrap();
    let note_operation = opaque_operation(&fixture.device_b, &note, fixture.manifest_id, 1, None);
    let note_outcome = fixture
        .app_b
        .local_documents()
        .publish(
            &fixture
                .device_b
                .prove_locally_authored(&note_operation)
                .unwrap(),
            None,
            note.clone(),
            actor(&fixture.device_b),
            DocumentLimits::production(),
        )
        .unwrap();
    let activity_operation = retired_activity_operation(
        &fixture.device_b,
        &activity,
        fixture.manifest_id,
        2,
        note_operation.unsigned.operation_id,
    );
    fixture
        .app_b
        .local_documents()
        .publish(
            &fixture
                .device_b
                .prove_locally_authored(&activity_operation)
                .unwrap(),
            Some(note_outcome.source_head),
            activity.clone(),
            actor(&fixture.device_b),
            DocumentLimits::production(),
        )
        .unwrap();

    exchange_document(&fixture, &activity);
    exchange_document(&fixture, &note);
    for (descriptor, expected) in [
        (&note, note_operation.unsigned.operation_id),
        (&activity, activity_operation.unsigned.operation_id),
    ] {
        let mut persisted = DocumentRegistry::new(fixture.app_a.store())
            .load_or_create(
                descriptor.clone(),
                actor(&fixture.device_a),
                DocumentLimits::production(),
            )
            .unwrap();
        assert_eq!(
            persisted.document_mut().extract().unwrap().operations[0]
                .unsigned
                .operation_id,
            expected
        );
    }

    let rebuilt = fixture
        .app_a
        .rebuild_account(
            fixture.descriptor.account_id,
            &[
                fixture.descriptor.body.clone(),
                note.body.clone(),
                activity.body.clone(),
            ],
            &ExternalContactEvidenceCatalog::empty(),
        )
        .unwrap();
    let source_b = rebuilt
        .sources
        .iter()
        .find(|source| source.device_id() == fixture.device_b.device_id())
        .unwrap();
    // The retired activity operation still links the chain, and folds into nothing.
    assert_eq!(source_b.accepted().len(), 2);
    assert!(rebuilt.account.snapshot().id_body.profile.is_none());
    for operation_id in [
        note_operation.unsigned.operation_id,
        activity_operation.unsigned.operation_id,
    ] {
        assert!(rebuilt.account.domain().rejected.iter().any(|rejected| {
            rejected.operation_id == operation_id
                && rejected.reason == DomainOperationRejectionReason::InvalidPayload
        }));
    }
}

#[test]
fn catch_up_plan_uses_real_heads_and_bounds_peer_offers() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let fixture = fixture(dir_a.path(), dir_b.path());
    let operation = signed_operation(&fixture.device_b, &fixture.descriptor, fixture.manifest_id);
    fixture
        .app_b
        .local_documents()
        .publish(
            &fixture.device_b.prove_locally_authored(&operation).unwrap(),
            None,
            fixture.descriptor.clone(),
            actor(&fixture.device_b),
            DocumentLimits::production(),
        )
        .unwrap();
    let remote_open = fixture
        .app_b
        .build_document_sync_open(
            &fixture.descriptor,
            &fixture.device_b,
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    assert!(!remote_open.advertised_heads.is_empty());
    let offer = AuthorizedDocumentSyncOffer::new(
        fixture
            .app_a
            .authorize_sync_peer(
                fixture.descriptor.account_id,
                fixture.device_b.device_id(),
                fixture.device_b.generation(),
                IrohEndpointId::from_bytes([12; 32]),
            )
            .unwrap(),
        remote_open.clone(),
    );
    let plan = fixture
        .app_a
        .plan_document_catch_up(
            &fixture.descriptor,
            vec![offer],
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    assert!(plan.local_heads().is_empty());
    assert_eq!(plan.targets().len(), 1);
    assert_eq!(
        plan.targets()[0].authenticated_endpoint_id(),
        IrohEndpointId::from_bytes([12; 32])
    );

    let duplicate = (0..2)
        .map(|_| {
            AuthorizedDocumentSyncOffer::new(
                fixture
                    .app_a
                    .authorize_sync_peer(
                        fixture.descriptor.account_id,
                        fixture.device_b.device_id(),
                        fixture.device_b.generation(),
                        IrohEndpointId::from_bytes([12; 32]),
                    )
                    .unwrap(),
                remote_open.clone(),
            )
        })
        .collect();
    assert!(matches!(
        fixture.app_a.plan_document_catch_up(
            &fixture.descriptor,
            duplicate,
            SyncBudget::profile_maximum()
        ),
        Err(DocumentCatchUpError::DuplicatePeerOffer {
            device_id,
            device_generation: 1
        }) if device_id == fixture.device_b.device_id()
    ));

    let too_many = (0..=hub_core::limits::ACTIVE_DEVICES)
        .map(|_| {
            AuthorizedDocumentSyncOffer::new(
                fixture
                    .app_a
                    .authorize_sync_peer(
                        fixture.descriptor.account_id,
                        fixture.device_b.device_id(),
                        fixture.device_b.generation(),
                        IrohEndpointId::from_bytes([12; 32]),
                    )
                    .unwrap(),
                remote_open.clone(),
            )
        })
        .collect();
    assert!(matches!(
        fixture.app_a.plan_document_catch_up(
            &fixture.descriptor,
            too_many,
            SyncBudget::profile_maximum()
        ),
        Err(DocumentCatchUpError::OfferLimit { actual, limit })
            if actual == hub_core::limits::ACTIVE_DEVICES + 1
                && limit == hub_core::limits::ACTIVE_DEVICES
    ));

    let mut session_a = open_session_a(&fixture, SyncBudget::profile_maximum());
    let mut session_b = open_session_b(&fixture, SyncBudget::profile_maximum());
    exchange_until_idle(&mut session_a, &mut session_b);
    drop(session_a);
    drop(session_b);
    let equal_offer = AuthorizedDocumentSyncOffer::new(
        fixture
            .app_a
            .authorize_sync_peer(
                fixture.descriptor.account_id,
                fixture.device_b.device_id(),
                fixture.device_b.generation(),
                IrohEndpointId::from_bytes([12; 32]),
            )
            .unwrap(),
        fixture
            .app_b
            .build_document_sync_open(
                &fixture.descriptor,
                &fixture.device_b,
                SyncBudget::profile_maximum(),
            )
            .unwrap(),
    );
    let equal = fixture
        .app_a
        .plan_document_catch_up(
            &fixture.descriptor,
            vec![equal_offer],
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    assert!(!equal.local_heads().is_empty());
    assert!(equal.targets().is_empty());
}

#[test]
fn causal_overwrite_sync_rolls_back_document_and_peer_state() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let fixture = fixture(dir_a.path(), dir_b.path());
    let operation = signed_operation(&fixture.device_b, &fixture.descriptor, fixture.manifest_id);
    let mut remote = AutoCommit::new();
    let key = operation_key(operation.unsigned.operation_id);
    let bytes = encode_canonical_body(&operation).unwrap();
    let mut overwrite = operation.clone();
    overwrite.device_signature = Ed25519Signature::from_bytes([99; 64]);
    let overwrite_bytes = encode_canonical_body(&overwrite).unwrap();
    remote
        .put(ROOT, key.as_str(), ScalarValue::Bytes(bytes.clone()))
        .unwrap();
    remote.commit();
    let mut remote_state = State::new();
    let initial = remote
        .sync()
        .generate_sync_message(&mut remote_state)
        .unwrap()
        .encode();
    let initial = AutomergeSyncMessage {
        version: WireVersion::new(),
        message: AutomergeMessageBytes::new(initial).unwrap(),
    };
    let mut session = open_session_a(&fixture, SyncBudget::profile_maximum());
    session.receive_message(&initial).unwrap();
    let response = session.next_message().unwrap().unwrap();
    remote
        .sync()
        .receive_sync_message(
            &mut remote_state,
            automerge::sync::Message::decode(response.message.as_slice()).unwrap(),
        )
        .unwrap();
    remote_state.their_capabilities = Some(vec![automerge::sync::Capability::MessageV1]);
    let hostile = remote
        .sync()
        .generate_sync_message(&mut remote_state)
        .unwrap()
        .encode();
    let hostile = AutomergeSyncMessage {
        version: WireVersion::new(),
        message: AutomergeMessageBytes::new(hostile).unwrap(),
    };
    session.receive_message(&hostile).unwrap();
    let response = session.next_message().unwrap().unwrap();
    remote
        .sync()
        .receive_sync_message(
            &mut remote_state,
            automerge::sync::Message::decode(response.message.as_slice()).unwrap(),
        )
        .unwrap();
    remote_state.their_capabilities = Some(vec![automerge::sync::Capability::MessageV1]);
    remote
        .put(ROOT, key.as_str(), ScalarValue::Bytes(overwrite_bytes))
        .unwrap();
    remote.commit();
    let overwrite = remote
        .sync()
        .generate_sync_message(&mut remote_state)
        .unwrap()
        .encode();
    let overwrite = AutomergeSyncMessage {
        version: WireVersion::new(),
        message: AutomergeMessageBytes::new(overwrite).unwrap(),
    };
    let peer_key = PeerSyncKey::new(
        fixture.descriptor.account_id,
        fixture.descriptor.document_id,
        fixture.device_b.device_id(),
        fixture.device_b.generation(),
    )
    .unwrap();
    let baseline_document = fixture
        .app_a
        .store()
        .documents()
        .get(
            fixture.descriptor.account_id,
            fixture.descriptor.document_id,
        )
        .unwrap();
    let baseline_state = fixture
        .app_a
        .store()
        .documents()
        .peer_sync_state(peer_key)
        .unwrap();
    let before_rejection = session.progress();
    let result = session.receive_message(&overwrite);
    assert!(
        matches!(result, Err(DocumentSyncSessionError::Document(_))),
        "unexpected result: {result:?}"
    );
    let after_rejection = session.progress();
    assert!(after_rejection.transferred_bytes > before_rejection.transferred_bytes);
    assert!(after_rejection.processed_changes > before_rejection.processed_changes);
    assert!(matches!(
        session.receive_message(&overwrite),
        Err(DocumentSyncSessionError::Document(_))
    ));
    assert!(session.progress().transferred_bytes > after_rejection.transferred_bytes);
    assert_eq!(
        fixture
            .app_a
            .store()
            .documents()
            .get(
                fixture.descriptor.account_id,
                fixture.descriptor.document_id
            )
            .unwrap(),
        baseline_document
    );
    assert_eq!(
        fixture
            .app_a
            .store()
            .documents()
            .peer_sync_state(peer_key)
            .unwrap(),
        baseline_state
    );
}

#[test]
fn message_and_duration_budgets_fail_without_durable_state() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let fixture = fixture(dir_a.path(), dir_b.path());
    let mut remote = AutoCommit::new();
    remote.put(ROOT, "untrusted", vec![1_u8; 64]).unwrap();
    let encoded = remote
        .sync()
        .generate_sync_message(&mut State::new())
        .unwrap()
        .encode();
    let incoming = AutomergeSyncMessage {
        version: WireVersion::new(),
        message: AutomergeMessageBytes::new(encoded).unwrap(),
    };
    let mut tiny_message = SyncBudget::profile_maximum();
    tiny_message.max_message_bytes = 1;
    let mut outbound_limited = open_session_a(&fixture, tiny_message);
    assert!(matches!(
        outbound_limited.next_message(),
        Err(DocumentSyncSessionError::MessageBytesExceeded)
    ));
    assert!(matches!(
        outbound_limited.next_message(),
        Err(DocumentSyncSessionError::SessionTerminated)
    ));
    drop(outbound_limited);
    let mut session = open_session_a(&fixture, tiny_message);
    assert!(matches!(
        session.receive_message(&incoming),
        Err(DocumentSyncSessionError::MessageBytesExceeded)
    ));
    assert!(matches!(
        session.receive_message(&incoming),
        Err(DocumentSyncSessionError::SessionTerminated)
    ));
    assert!(
        fixture
            .app_a
            .store()
            .documents()
            .get(
                fixture.descriptor.account_id,
                fixture.descriptor.document_id
            )
            .unwrap()
            .is_none()
    );
    drop(session);

    let mut exact_session_bytes = SyncBudget::profile_maximum();
    exact_session_bytes.max_session_bytes = incoming.message.as_slice().len() as u64;
    let mut byte_limited = open_session_a(&fixture, exact_session_bytes);
    byte_limited.receive_message(&incoming).unwrap();
    assert!(matches!(
        byte_limited.receive_message(&incoming),
        Err(DocumentSyncSessionError::SessionBytesExceeded)
    ));
    drop(byte_limited);

    let mut tiny_duration = SyncBudget::profile_maximum();
    tiny_duration.max_session_duration_ms = 1;
    let mut expired = open_session_a(&fixture, tiny_duration);
    std::thread::sleep(std::time::Duration::from_millis(5));
    assert!(matches!(
        expired.next_message(),
        Err(DocumentSyncSessionError::SessionExpired)
    ));
}

#[test]
fn rejected_change_consumes_change_budget() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let fixture = fixture(dir_a.path(), dir_b.path());
    let mut remote = AutoCommit::new();
    remote.put(ROOT, "untrusted", "value").unwrap();
    let mut remote_state = State::new();
    let initial = remote
        .sync()
        .generate_sync_message(&mut remote_state)
        .unwrap()
        .encode();
    let initial = AutomergeSyncMessage {
        version: WireVersion::new(),
        message: AutomergeMessageBytes::new(initial).unwrap(),
    };
    let mut budget = SyncBudget::profile_maximum();
    budget.max_session_changes = 1;
    let mut session = open_session_a(&fixture, budget);
    session.receive_message(&initial).unwrap();
    let response = session.next_message().unwrap().unwrap();
    remote
        .sync()
        .receive_sync_message(
            &mut remote_state,
            automerge::sync::Message::decode(response.message.as_slice()).unwrap(),
        )
        .unwrap();
    remote_state.their_capabilities = Some(vec![automerge::sync::Capability::MessageV1]);
    let rejected = remote
        .sync()
        .generate_sync_message(&mut remote_state)
        .unwrap()
        .encode();
    let rejected = AutomergeSyncMessage {
        version: WireVersion::new(),
        message: AutomergeMessageBytes::new(rejected).unwrap(),
    };
    assert!(matches!(
        session.receive_message(&rejected),
        Err(DocumentSyncSessionError::Document(_))
    ));
    assert_eq!(session.progress().processed_changes, 1);
    assert_eq!(session.progress().schema_rejected_messages, 1);
    assert!(matches!(
        session.receive_message(&rejected),
        Err(DocumentSyncSessionError::SessionChangesExceeded)
    ));
    assert!(matches!(
        session.receive_message(&rejected),
        Err(DocumentSyncSessionError::SessionTerminated)
    ));
}

#[cfg(feature = "scale-lab")]
#[test]
fn r03_warmed_schema_cache_never_reauthorizes_a_revoked_sync_peer() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let fixture = fixture(dir_a.path(), dir_b.path());
    let original = opaque_operation(
        &fixture.device_a,
        &fixture.descriptor,
        fixture.manifest_id,
        1,
        None,
    );
    let local = fixture.device_a.prove_locally_authored(&original).unwrap();
    fixture
        .app_a
        .local_documents()
        .publish(
            &local,
            None,
            fixture.descriptor.clone(),
            actor(&fixture.device_a),
            DocumentLimits::production(),
        )
        .unwrap();
    let mut a = open_session_a(&fixture, SyncBudget::profile_maximum());
    let mut b = open_session_b(&fixture, SyncBudget::profile_maximum());
    exchange_until_idle(&mut a, &mut b);
    let checkpoint = fixture
        .app_a
        .store()
        .documents()
        .get(
            fixture.descriptor.account_id,
            fixture.descriptor.document_id,
        )
        .unwrap()
        .unwrap();
    let before = fixture.app_a.document_schema_cache_work();
    assert!(a.next_message().unwrap().is_none());
    let warm = fixture.app_a.document_schema_cache_work();
    assert!(warm.hits > before.hits);
    let mut remote = AutoCommit::load(&checkpoint.bytes).unwrap();
    remote.set_actor(automerge::ActorId::from(vec![222]));
    let signed = opaque_operation(
        &fixture.device_b,
        &fixture.descriptor,
        fixture.manifest_id,
        1,
        None,
    );
    remote
        .put(
            ROOT,
            operation_key(signed.unsigned.operation_id),
            ScalarValue::Bytes(encode_canonical_body(&signed).unwrap()),
        )
        .unwrap();
    remote.commit();
    let change = remote.get_last_local_change().unwrap();
    let incoming = raw_sync_message(&mut remote, vec![change.raw_bytes().to_vec()]);
    let root = AccountMnemonic::import(MNEMONIC)
        .unwrap()
        .derive_root_signing_key()
        .unwrap();
    let frontier = fixture
        .app_a
        .store()
        .governance()
        .frontier(fixture.descriptor.account_id)
        .unwrap();
    let revoked = root
        .revoke_device(
            fixture.device_b.device_id(),
            fixture.device_b.generation(),
            0,
            None,
            GovernanceRefs::new(frontier.clone()).unwrap(),
            2,
        )
        .unwrap();
    fixture
        .app_a
        .store()
        .governance()
        .append(&revoked, &frontier)
        .unwrap();
    fixture
        .app_a
        .rebuild_account(
            fixture.descriptor.account_id,
            std::slice::from_ref(&fixture.descriptor.body),
            &ExternalContactEvidenceCatalog::empty(),
        )
        .unwrap();
    let work_before_rejection = fixture.app_a.document_schema_cache_work();
    assert!(matches!(
        a.receive_message(&incoming),
        Err(DocumentSyncSessionError::Authority(_))
    ));
    let work_after_rejection = fixture.app_a.document_schema_cache_work();
    assert_eq!(
        work_after_rejection.candidate_decoded_operations,
        work_before_rejection.candidate_decoded_operations
    );
    assert_eq!(
        fixture
            .app_a
            .store()
            .documents()
            .get(
                fixture.descriptor.account_id,
                fixture.descriptor.document_id
            )
            .unwrap()
            .unwrap(),
        checkpoint
    );
}

#[test]
fn concurrent_same_peer_session_rejects_stale_peer_revision() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let fixture = fixture(dir_a.path(), dir_b.path());
    let mut first = open_session_a(&fixture, SyncBudget::profile_maximum());
    let mut stale = open_session_a(&fixture, SyncBudget::profile_maximum());
    let mut remote = AutoCommit::new();
    let initial = remote
        .sync()
        .generate_sync_message(&mut State::new())
        .unwrap()
        .encode();
    let incoming = AutomergeSyncMessage {
        version: WireVersion::new(),
        message: AutomergeMessageBytes::new(initial).unwrap(),
    };
    first.receive_message(&incoming).unwrap();
    assert!(matches!(
        stale.receive_message(&incoming),
        Err(DocumentSyncSessionError::PeerStateChanged {
            expected: None,
            actual: Some(1)
        })
    ));
}

#[test]
fn out_of_order_sync_change_persists_orphan_across_restart() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let fixture = fixture(dir_a.path(), dir_b.path());
    let mut remote = AutoCommit::new();
    let empty = raw_sync_message(&mut remote, Vec::new());
    let mut session = open_session_a(&fixture, SyncBudget::profile_maximum());
    let created = session.receive_message(&empty).unwrap();
    let checkpoint = fixture
        .app_a
        .store()
        .documents()
        .get(
            fixture.descriptor.account_id,
            fixture.descriptor.document_id,
        )
        .unwrap()
        .unwrap();
    let handshake = session.receive_message(&empty).unwrap();
    assert_eq!(handshake.applied_changes, 0);
    assert_eq!(handshake.document_revision, created.document_revision);
    assert_eq!(
        fixture
            .app_a
            .store()
            .documents()
            .get(
                fixture.descriptor.account_id,
                fixture.descriptor.document_id,
            )
            .unwrap()
            .unwrap(),
        checkpoint
    );

    let ancestor = opaque_operation(
        &fixture.device_b,
        &fixture.descriptor,
        fixture.manifest_id,
        1,
        None,
    );
    remote
        .put(
            ROOT,
            operation_key(ancestor.unsigned.operation_id),
            ScalarValue::Bytes(encode_canonical_body(&ancestor).unwrap()),
        )
        .unwrap();
    remote.commit();
    let ancestor_change = remote.get_last_local_change().unwrap().clone();
    let descendant = opaque_operation(
        &fixture.device_b,
        &fixture.descriptor,
        fixture.manifest_id,
        2,
        Some(ancestor.unsigned.operation_id),
    );
    remote
        .put(
            ROOT,
            operation_key(descendant.unsigned.operation_id),
            ScalarValue::Bytes(encode_canonical_body(&descendant).unwrap()),
        )
        .unwrap();
    remote.commit();
    let descendant_change = remote.get_last_local_change().unwrap().clone();
    let orphan = raw_sync_message(&mut remote, vec![descendant_change.raw_bytes().to_vec()]);
    let ancestor = raw_sync_message(&mut remote, vec![ancestor_change.raw_bytes().to_vec()]);
    let remote_heads = remote.get_heads();

    let queued = session.receive_message(&orphan).unwrap();
    assert_eq!(queued.applied_changes, 0);
    assert!(queued.document_revision > checkpoint.revision);
    drop(session);

    let Fixture {
        app_a,
        app_b,
        device_a,
        device_b,
        descriptor,
        manifest_id,
    } = fixture;
    drop(app_a);
    drop(app_b);
    let reopened = HubApp::open(Some(dir_a.path())).unwrap();
    reopened
        .rebuild_account(
            descriptor.account_id,
            std::slice::from_ref(&descriptor.body),
            &ExternalContactEvidenceCatalog::empty(),
        )
        .unwrap();
    let context = reopened
        .authorize_sync_peer(
            descriptor.account_id,
            device_b.device_id(),
            device_b.generation(),
            IrohEndpointId::from_bytes([12; 32]),
        )
        .unwrap();
    let mut resumed = reopened
        .open_document_sync_session(
            context,
            &sync_open(
                &descriptor,
                manifest_id,
                device_b.device_id(),
                device_b.generation(),
            ),
            descriptor.clone(),
            actor(&device_a),
            DocumentLimits::production(),
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    assert!(resumed.receive_message(&ancestor).unwrap().applied_changes > 0);
    drop(resumed);

    let mut persisted = DocumentRegistry::new(reopened.store())
        .load_or_create(descriptor, actor(&device_a), DocumentLimits::production())
        .unwrap();
    assert_eq!(
        persisted.document_mut().extract().unwrap().operations.len(),
        2
    );
    assert_eq!(persisted.document_mut().heads(), remote_heads);
}

fn exchange_until_idle(
    left: &mut hub_app::sync::DocumentSyncSession<'_>,
    right: &mut hub_app::sync::DocumentSyncSession<'_>,
) {
    for _ in 0..16 {
        let right_to_left = right.next_message().unwrap();
        if let Some(message) = &right_to_left {
            left.receive_message(message).unwrap();
        }
        let left_to_right = left.next_message().unwrap();
        if let Some(message) = &left_to_right {
            right.receive_message(message).unwrap();
        }
        if right_to_left.is_none() && left_to_right.is_none() {
            assert!(left.next_message().unwrap().is_none());
            assert!(right.next_message().unwrap().is_none());
            return;
        }
    }
    panic!("document sync did not converge within the bounded test loop");
}

fn raw_sync_message(document: &mut AutoCommit, changes: Vec<Vec<u8>>) -> AutomergeSyncMessage {
    let message = Message {
        heads: document.get_heads(),
        need: Vec::new(),
        have: Vec::new(),
        changes: changes.into(),
        flags: None,
        version: MessageVersion::V1,
    };
    AutomergeSyncMessage {
        version: WireVersion::new(),
        message: AutomergeMessageBytes::new(message.encode()).unwrap(),
    }
}

fn exchange_document(fixture: &Fixture, descriptor: &AccountDocumentDescriptor) {
    let context_a = fixture
        .app_a
        .authorize_sync_peer(
            descriptor.account_id,
            fixture.device_b.device_id(),
            fixture.device_b.generation(),
            IrohEndpointId::from_bytes([12; 32]),
        )
        .unwrap();
    let open_b = fixture
        .app_b
        .build_document_sync_open(descriptor, &fixture.device_b, SyncBudget::profile_maximum())
        .unwrap();
    let context_b = fixture
        .app_b
        .authorize_sync_peer(
            descriptor.account_id,
            fixture.device_a.device_id(),
            fixture.device_a.generation(),
            IrohEndpointId::from_bytes([11; 32]),
        )
        .unwrap();
    let open_a = fixture
        .app_a
        .build_document_sync_open(descriptor, &fixture.device_a, SyncBudget::profile_maximum())
        .unwrap();
    let mut session_a = fixture
        .app_a
        .open_document_sync_session(
            context_a,
            &open_b,
            descriptor.clone(),
            actor(&fixture.device_a),
            DocumentLimits::production(),
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    let mut session_b = fixture
        .app_b
        .open_document_sync_session(
            context_b,
            &open_a,
            descriptor.clone(),
            actor(&fixture.device_b),
            DocumentLimits::production(),
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    exchange_until_idle(&mut session_a, &mut session_b);
}

fn append_remote_history(fixture: &Fixture, operation: &SignedOp) {
    let mut persisted = DocumentRegistry::new(fixture.app_b.store())
        .load_or_create(
            fixture.descriptor.clone(),
            actor(&fixture.device_b),
            DocumentLimits::production(),
        )
        .unwrap();
    persisted.document_mut().append(operation).unwrap();
    fixture
        .app_b
        .local_documents()
        .persist_candidate(&mut persisted)
        .unwrap();
}

fn sync_history_with_limits(
    fixture: &Fixture,
    limits: DocumentLimits,
) -> Result<(), Box<DocumentSyncSessionError>> {
    let context_a = fixture
        .app_a
        .authorize_sync_peer(
            fixture.descriptor.account_id,
            fixture.device_b.device_id(),
            fixture.device_b.generation(),
            IrohEndpointId::from_bytes([12; 32]),
        )
        .unwrap();
    let context_b = fixture
        .app_b
        .authorize_sync_peer(
            fixture.descriptor.account_id,
            fixture.device_a.device_id(),
            fixture.device_a.generation(),
            IrohEndpointId::from_bytes([11; 32]),
        )
        .unwrap();
    let open_a = fixture
        .app_a
        .build_document_sync_open(
            &fixture.descriptor,
            &fixture.device_a,
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    let open_b = fixture
        .app_b
        .build_document_sync_open(
            &fixture.descriptor,
            &fixture.device_b,
            SyncBudget::profile_maximum(),
        )
        .unwrap();
    let mut session_a = fixture.app_a.open_document_sync_session(
        context_a,
        &open_b,
        fixture.descriptor.clone(),
        actor(&fixture.device_a),
        limits,
        SyncBudget::profile_maximum(),
    )?;
    let mut session_b = fixture.app_b.open_document_sync_session(
        context_b,
        &open_a,
        fixture.descriptor.clone(),
        actor(&fixture.device_b),
        DocumentLimits::production(),
        SyncBudget::profile_maximum(),
    )?;
    for _ in 0..16 {
        let b_to_a = session_b.next_message()?;
        if let Some(message) = &b_to_a {
            session_a.receive_message(message)?;
        }
        let a_to_b = session_a.next_message()?;
        if let Some(message) = &a_to_b {
            session_b.receive_message(message)?;
        }
        if b_to_a.is_none() && a_to_b.is_none() {
            return Ok(());
        }
    }
    panic!("history sync did not converge within bounded rounds");
}

fn open_session_a(fixture: &Fixture, budget: SyncBudget) -> hub_app::sync::DocumentSyncSession<'_> {
    let context = fixture
        .app_a
        .authorize_sync_peer(
            fixture.descriptor.account_id,
            fixture.device_b.device_id(),
            fixture.device_b.generation(),
            IrohEndpointId::from_bytes([12; 32]),
        )
        .unwrap();
    fixture
        .app_a
        .open_document_sync_session(
            context,
            &sync_open(
                &fixture.descriptor,
                fixture.manifest_id,
                fixture.device_b.device_id(),
                fixture.device_b.generation(),
            ),
            fixture.descriptor.clone(),
            actor(&fixture.device_a),
            DocumentLimits::production(),
            budget,
        )
        .unwrap()
}

fn open_session_b(fixture: &Fixture, budget: SyncBudget) -> hub_app::sync::DocumentSyncSession<'_> {
    let context = fixture
        .app_b
        .authorize_sync_peer(
            fixture.descriptor.account_id,
            fixture.device_a.device_id(),
            fixture.device_a.generation(),
            IrohEndpointId::from_bytes([11; 32]),
        )
        .unwrap();
    fixture
        .app_b
        .open_document_sync_session(
            context,
            &sync_open(
                &fixture.descriptor,
                fixture.manifest_id,
                fixture.device_a.device_id(),
                fixture.device_a.generation(),
            ),
            fixture.descriptor.clone(),
            actor(&fixture.device_b),
            DocumentLimits::production(),
            budget,
        )
        .unwrap()
}

fn sync_open(
    descriptor: &AccountDocumentDescriptor,
    manifest_id: ManifestId,
    device_id: hub_core::ids::DeviceId,
    device_generation: u32,
) -> SyncOpen {
    SyncOpen {
        version: WireVersion::new(),
        account_id: descriptor.account_id,
        document_id: descriptor.document_id,
        document: SyncDocumentDescriptor::account(descriptor.body.clone()),
        manifest_id,
        device_id,
        device_generation,
        advertised_heads: BoundedVec::new(Vec::new()).unwrap(),
        budget: SyncBudget::profile_maximum(),
    }
}

fn signed_operation(
    device: &DeviceKeyBundle,
    descriptor: &AccountDocumentDescriptor,
    manifest_id: ManifestId,
) -> SignedOp {
    let id_body = OperationIdBody {
        version: WireVersion::new(),
        account_id: descriptor.account_id,
        scope_id: descriptor.body.scope_id,
        document_id: descriptor.document_id,
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: manifest_id,
        source_seq: 1,
        previous_operation_id: None,
        created_at_ms: 1,
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: BoundedBytes::new(vec![1]).unwrap(),
    };
    device
        .sign_operation(SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id: derive_operation_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap()
}

fn opaque_operation(
    device: &DeviceKeyBundle,
    descriptor: &AccountDocumentDescriptor,
    manifest_id: ManifestId,
    source_seq: u64,
    previous_operation_id: Option<OperationId>,
) -> SignedOp {
    let id_body = OperationIdBody {
        version: WireVersion::new(),
        account_id: descriptor.account_id,
        scope_id: descriptor.body.scope_id,
        document_id: descriptor.document_id,
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: manifest_id,
        source_seq,
        previous_operation_id,
        created_at_ms: source_seq,
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: BoundedBytes::new(vec![1]).unwrap(),
    };
    device
        .sign_operation(SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id: derive_operation_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap()
}

fn retired_activity_operation(
    device: &DeviceKeyBundle,
    descriptor: &AccountDocumentDescriptor,
    manifest_id: ManifestId,
    source_seq: u64,
    previous_operation_id: OperationId,
) -> SignedOp {
    let body = ContactRequested {
        version: WireVersion::new(),
        request_id: FriendRequestId::from_bytes([45; 16]),
        peer_account: AccountId::from_bytes([44; 32]),
        ext: Default::default(),
    };
    let mut payload = encode_canonical_body(&AccountOperationPayload {
        version: WireVersion::new(),
        operation_kind: AccountOperationKind::CONTACT_REQUESTED,
        causal_parents: OperationCausalParents::new(Vec::new()).unwrap(),
        operation_body: AccountOperationBody::new(encode_canonical_body(&body).unwrap()).unwrap(),
    })
    .unwrap();
    // Kind 10, the retired signed packet activity.
    payload[1] = 10;
    let id_body = OperationIdBody {
        version: WireVersion::new(),
        account_id: descriptor.account_id,
        scope_id: descriptor.body.scope_id,
        document_id: descriptor.document_id,
        author_device_id: device.device_id(),
        author_device_generation: device.generation(),
        author_manifest_id: manifest_id,
        source_seq,
        previous_operation_id: Some(previous_operation_id),
        created_at_ms: 1_782_864_000_000 + source_seq,
        carrier_kind: DeviceOperationKind::DOMAIN_OPERATION,
        schema_version: 1,
        payload: BoundedBytes::new(payload).unwrap(),
    };
    device
        .sign_operation(SignedOpUnsigned {
            version: WireVersion::new(),
            operation_id: derive_operation_id(&id_body).unwrap(),
            id_body,
        })
        .unwrap()
}

fn operation_key(operation_id: OperationId) -> String {
    let mut key = String::from("v1/op/");
    for byte in operation_id.as_bytes() {
        use std::fmt::Write as _;
        write!(&mut key, "{byte:02x}").unwrap();
    }
    key
}

fn account_core_descriptor(account_id: AccountId) -> AccountDocumentDescriptor {
    AccountDocumentDescriptor::new(
        account_id,
        DocumentIdBody {
            version: WireVersion::new(),
            scope_id: derive_scope_id(&ScopeIdBody::account(account_id)).unwrap(),
            document_kind: DocumentKind::ACCOUNT_CORE,
            partition: 0,
            generation: 1,
        },
    )
    .unwrap()
}

fn actor(device: &DeviceKeyBundle) -> DocumentActor {
    DocumentActor::new(device.device_id(), device.generation()).unwrap()
}

fn stable_endpoint(
    _account_id: AccountId,
    _device: &DeviceKeyBundle,
    endpoint_byte: u8,
) -> IrohEndpointId {
    IrohEndpointId::from_bytes([endpoint_byte; 32])
}

fn device(seed: u8) -> DeviceKeyBundle {
    DeviceKeyBundle::generate(
        1,
        &mut ScriptEntropy {
            values: [[seed; 32], [seed + 50; 32], [seed + 100; 32]],
            index: 0,
        },
    )
    .unwrap()
}

struct ScriptEntropy {
    values: [[u8; 32]; 3],
    index: usize,
}

impl EntropySource for ScriptEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.copy_from_slice(&self.values[self.index]);
        self.index += 1;
        Ok(())
    }
}
