//! Real-file locking, headroom, restoration and deterministic I/O failure vectors.
#![allow(clippy::unwrap_used)]

use super::*;
use crate::capacity::BackendEvent;
use std::sync::atomic::{AtomicU64, Ordering};

#[test]
fn exclusive_open_preserves_existing_bytes_and_releases_on_drop() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("database");
    std::fs::write(&path, b"existing").unwrap();
    let (backend, _) = FileBackend::open(&path, None, true).unwrap();
    assert_eq!(backend.len().unwrap(), 8);
    let mut bytes = [0; 8];
    backend.read(0, &mut bytes).unwrap();
    assert_eq!(&bytes, b"existing");
    assert_eq!(
        FileBackend::open(&path, None, true).err().unwrap().kind(),
        io::ErrorKind::WouldBlock
    );
    drop(backend);
    let (reopened, _) = FileBackend::open(&path, None, true).unwrap();
    assert_eq!(reopened.len().unwrap(), 8);
}

#[test]
fn missing_probe_refuses_protected_writes_but_allows_reads_and_inbox_growth() {
    let directory = tempfile::tempdir().unwrap();
    let (backend, state) =
        FileBackend::open(&directory.path().join("database"), None, true).unwrap();
    backend.write(0, b"ordinary").unwrap();
    {
        let _protected = state.protect(8 * 1024 * 1024 * 1024);
        assert_eq!(
            backend.write(0, b"retained").unwrap_err().kind(),
            io::ErrorKind::StorageFull
        );
        let mut existing = [0; 8];
        backend.read(0, &mut existing).unwrap();
        assert_eq!(&existing, b"ordinary");
        assert_eq!(
            backend.set_len(9).unwrap_err().kind(),
            io::ErrorKind::StorageFull
        );
        assert_eq!(
            backend.write(8, b"x").unwrap_err().kind(),
            io::ErrorKind::StorageFull
        );
        backend.write(u64::MAX, &[]).unwrap();
        assert_eq!(backend.len().unwrap(), 8);
    }
    backend.write(8, b"x").unwrap();
    assert_eq!(backend.len().unwrap(), 9);
}

#[test]
fn growth_requires_delta_plus_reserve_and_nested_guards_restore_policy() {
    let directory = tempfile::tempdir().unwrap();
    let available = Arc::new(AtomicU64::new(105));
    let sampled = Arc::clone(&available);
    let probe: CapacityProbe = Arc::new(move |_| Ok(sampled.load(Ordering::SeqCst)));
    let (backend, state) =
        FileBackend::open(&directory.path().join("database"), Some(probe), true).unwrap();
    let outer = state.protect(100);
    backend.set_len(5).unwrap();
    assert_eq!(
        backend.set_len(11).unwrap_err().kind(),
        io::ErrorKind::StorageFull
    );
    {
        let _nested = state.protect(200);
        assert_eq!(
            backend.set_len(6).unwrap_err().kind(),
            io::ErrorKind::StorageFull
        );
    }
    backend.set_len(6).unwrap();
    available.store(100, Ordering::SeqCst);
    assert_eq!(
        backend.write(6, b"more").unwrap_err().kind(),
        io::ErrorKind::StorageFull
    );
    drop(outer);
    backend.write(6, b"more").unwrap();
    assert_eq!(backend.len().unwrap(), 10);
}

#[test]
fn injected_write_resize_and_sync_failures_cross_real_file_boundaries() {
    let directory = tempfile::tempdir().unwrap();
    let (backend, state) =
        FileBackend::open(&directory.path().join("database"), None, true).unwrap();
    backend.write(0, b"persisted").unwrap();
    backend.sync_data().unwrap();
    for boundary in [
        BackendEvent::BeforeWrite,
        BackendEvent::BeforeResize,
        BackendEvent::BeforeSync,
        BackendEvent::AfterSync,
    ] {
        state
            .set_fault_hook(Some(Arc::new(move |event| {
                if event == boundary {
                    Err(io::Error::other("injected storage failure"))
                } else {
                    Ok(())
                }
            })))
            .unwrap();
        let result = match boundary {
            BackendEvent::BeforeWrite => backend.write(0, b"changed"),
            BackendEvent::BeforeResize => backend.set_len(12),
            BackendEvent::BeforeSync | BackendEvent::AfterSync => backend.sync_data(),
        };
        assert!(result.is_err());
        state.set_fault_hook(None).unwrap();
    }
    assert_eq!(backend.len().unwrap(), 9);
    let mut bytes = [0; 9];
    backend.read(0, &mut bytes).unwrap();
    assert_eq!(&bytes, b"persisted");
}

#[test]
fn preallocated_logical_eof_cannot_bypass_fresh_physical_headroom_probe() {
    let directory = tempfile::tempdir().unwrap();
    let available = Arc::new(AtomicU64::new(50));
    let sampled = Arc::clone(&available);
    let probe: CapacityProbe = Arc::new(move |_| Ok(sampled.load(Ordering::SeqCst)));
    let (backend, state) =
        FileBackend::open(&directory.path().join("database"), Some(probe), true).unwrap();
    backend.set_len(4096).unwrap();
    let _protected = state.protect(100);
    assert_eq!(
        backend.write(0, b"data").unwrap_err().kind(),
        io::ErrorKind::StorageFull
    );
    assert_eq!(backend.len().unwrap(), 4096);
    available.store(104, Ordering::SeqCst);
    backend.write(0, b"data").unwrap();
    available.store(100, Ordering::SeqCst);
    assert_eq!(
        backend.write(4, b"more").unwrap_err().kind(),
        io::ErrorKind::StorageFull
    );
    let mut bytes = [0; 4];
    backend.read(0, &mut bytes).unwrap();
    assert_eq!(&bytes, b"data");
}

#[test]
fn concurrent_positional_reads_and_writes_do_not_share_a_seek_cursor() {
    let directory = tempfile::tempdir().unwrap();
    let (backend, _) = FileBackend::open(&directory.path().join("positional"), None, true).unwrap();
    let backend = Arc::new(backend);
    backend.set_len(8 * 4096).unwrap();
    std::thread::scope(|scope| {
        for region in 0_u8..8 {
            let backend = Arc::clone(&backend);
            scope.spawn(move || {
                let bytes = [region; 4096];
                let offset = u64::from(region) * 4096;
                for _ in 0..32 {
                    backend.write(offset, &bytes).unwrap();
                    let mut output = [0; 4096];
                    backend.read(offset, &mut output).unwrap();
                    assert_eq!(output, bytes);
                }
            });
        }
    });
    backend.sync_data().unwrap();
    assert_eq!(
        backend.read(8 * 4096, &mut [0]).unwrap_err().kind(),
        io::ErrorKind::UnexpectedEof
    );
    backend.read(u64::MAX, &mut []).unwrap();
}
