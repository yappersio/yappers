//! Parent-owned crash worker; never participates in ordinary test discovery.

#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use crate::{
    capacity::BackendEvent,
    group::{MutationRequest, tests::put},
    test_hooks::{CommitHook, CommitPoint},
    test_support::Fixture,
};
use hub_core::{
    bounded::BoundedVec,
    codec::{CanonicalBytes, encode_canonical_body},
    mailbox_next::{copy::SizeClass, ops::FrameKind, requests::ControlMutation},
    wire::Ed25519Signature,
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

fn park(path: &Path) -> std::io::Result<()> {
    std::fs::write(path.join("ready"), b"ready")?;
    loop {
        std::thread::park();
    }
}

fn commit_hook(root: PathBuf, point: CommitPoint) -> CommitHook {
    Arc::new(move |found| if found == point { park(&root) } else { Ok(()) })
}

fn sync_hook(root: PathBuf, point: BackendEvent) -> crate::capacity::FaultHook {
    let first = AtomicBool::new(true);
    Arc::new(move |found| {
        if found == point && first.swap(false, Ordering::SeqCst) {
            park(&root)
        } else {
            Ok(())
        }
    })
}

#[test]
#[ignore = "spawned and terminated only by the parent crash test"]
fn run() {
    let root = PathBuf::from(std::env::var_os("MAILBOX_CRASH_ROOT").unwrap());
    let case = std::env::var("MAILBOX_CRASH_CASE").unwrap();
    let mut fixture = Fixture::in_directory(tempfile::tempdir_in(&root).unwrap(), 2);
    std::fs::write(
        root.join("image-path"),
        fixture.dir.path().to_string_lossy().as_bytes(),
    )
    .unwrap();
    if case.starts_with("floor") {
        change_roster(&mut fixture, &root, &case);
        return;
    }
    let request = put(&fixture, 71, SizeClass::KIB_1);
    if let MutationRequest::Put(body) = &request.request {
        std::fs::write(root.join("copy"), body.copy.as_bytes()).unwrap();
    }
    match case.as_str() {
        "before" => {
            fixture.store.test_hook = Some(commit_hook(root.clone(), CommitPoint::BeforeMessage))
        }
        "after" => {
            fixture.store.test_hook = Some(commit_hook(root.clone(), CommitPoint::AfterMessage))
        }
        "sync-before" => fixture
            .store
            .message_disk
            .set_fault_hook(Some(sync_hook(root.clone(), BackendEvent::BeforeSync)))
            .unwrap(),
        "sync-after" => fixture
            .store
            .message_disk
            .set_fault_hook(Some(sync_hook(root.clone(), BackendEvent::AfterSync)))
            .unwrap(),
        _ => {}
    }
    let results = fixture
        .store
        .commit_group(fixture.clock, &[request])
        .unwrap()
        .into_outcome();
    assert!(results.iter().all(crate::Result::is_ok));
    std::fs::write(root.join("response"), b"committed").unwrap();
    match case.as_str() {
        "compact-before" => {
            fixture.store.test_hook = Some(commit_hook(root.clone(), CommitPoint::BeforeCompaction))
        }
        "compact-after" => {
            fixture.store.test_hook = Some(commit_hook(root.clone(), CommitPoint::AfterCompaction))
        }
        "compact-sync" => fixture
            .store
            .message_disk
            .set_fault_hook(Some(sync_hook(root.clone(), BackendEvent::BeforeSync)))
            .unwrap(),
        _ => {
            park(&root).unwrap();
            return;
        }
    }
    fixture.store.compact_stopped(root.join("backup")).unwrap();
    panic!("compaction synchronization point was not reached");
}

fn change_roster(fixture: &mut Fixture, root: &Path, case: &str) {
    let mut roster = fixture.roster.clone();
    roster.revision = 2;
    roster.slots = BoundedVec::new(
        roster
            .slots
            .into_inner()
            .into_iter()
            .filter(|slot| slot.decode().unwrap().slot == fixture.slots[0])
            .collect(),
    )
    .unwrap();
    roster = fixture
        .recovery
        .recovery_signing()
        .sign_root_slot_roster(fixture.service.public_key(), roster)
        .unwrap();
    std::fs::write(root.join("roster"), encode_canonical_body(&roster).unwrap()).unwrap();
    let context = fixture.context(0, 8);
    let mut request = ControlMutation {
        roster: CanonicalBytes::from_value(&roster).unwrap(),
        actor_slot: fixture.slots[0],
        activation: None,
        signature: Ed25519Signature::from_bytes([0; 64]),
        ext: Default::default(),
    };
    request.signature = fixture.slot_keys[0]
        .sign_command(
            &context.exporter,
            &context.request_id,
            FrameKind::SLOT_SET.code(),
            &request.unsigned_bytes().unwrap(),
        )
        .unwrap();
    match case {
        "floor-before" => {
            fixture.store.test_hook =
                Some(commit_hook(root.to_path_buf(), CommitPoint::BeforeLedger))
        }
        "floor-sync-before" => fixture
            .store
            .ledger_disk
            .set_fault_hook(Some(sync_hook(
                root.to_path_buf(),
                BackendEvent::BeforeSync,
            )))
            .unwrap(),
        "floor-sync-after" => fixture
            .store
            .ledger_disk
            .set_fault_hook(Some(sync_hook(root.to_path_buf(), BackendEvent::AfterSync)))
            .unwrap(),
        _ => {
            fixture.store.test_hook =
                Some(commit_hook(root.to_path_buf(), CommitPoint::AfterLedger))
        }
    }
    fixture
        .store
        .slot_set(&context, &request, fixture.clock)
        .unwrap()
        .into_outcome();
    panic!("ledger synchronization point was not reached");
}
