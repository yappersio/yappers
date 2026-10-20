//! Scale-lab measurements of real authenticated document sessions (history
//! matrices, account-worker wall time), written under `target/scale-lab`.
//! Release-mode runs with the `scale-lab` feature; not part of the protocol suite.
use super::*;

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
                    app.rebuild_account(account, std::slice::from_ref(&descriptor.body))
                        .unwrap();
                    app.set_document_schema_cache_measurement_mode(cached);
                }
                let signed = r03_signed_history_operation(&devices[0], &descriptor, manifest_id);
                hub_crypto::verify_device_operation(devices[0].signing_key().public_key(), &signed)
                    .unwrap();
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
    left: &mut hub_app::sync::DocumentSyncSession,
    right: &mut hub_app::sync::DocumentSyncSession,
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
                app.rebuild_account(account, std::slice::from_ref(&descriptor.body))
                    .unwrap();
            }
            let signed = r03_signed_history_operation(&devices[0], &descriptor, manifest);
            hub_crypto::verify_device_operation(devices[0].signing_key().public_key(), &signed)
                .unwrap();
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
) -> hub_app::sync::DocumentSyncSession {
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
        encode_canonical_body(&hub_core::domain::AccountOperationPayload {
            ext: Default::default(),
            version: WireVersion::new(),
            operation_kind: hub_core::wire::AccountOperationKind::SPACE_DIRECTORY_LEFT,
            causal_parents: hub_core::domain::OperationCausalParents::new(Vec::new()).unwrap(),
            operation_body: hub_core::domain::AccountOperationBody::new(
                encode_canonical_body(&hub_core::domain::SpaceDirectoryLeft {
                    version: WireVersion::new(),
                    room_id: hub_core::ids::RoomId::from_bytes([44; 32]),
                    membership_operation_id: hub_core::ids::RoomOperationId::from_bytes([45; 32]),
                    reason: hub_core::wire::SpaceDirectoryLeftReason::LEFT,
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
