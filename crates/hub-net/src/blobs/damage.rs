//! D4: opening the content store's databases without trusting the files.
//!
//! A database file a crash, a full disk or a bad sector damaged must fail the open as
//! [`BlobStoreError::DamagedStore`], so the desktop moves the store aside instead of failing
//! (or hanging) on every start. Every open runs on the blocking pool under
//! [`STORE_OPEN_DEADLINE`]; a panic in redb, a deadline that passes and a redb error that names
//! damage all count as damage. Anything else -- a file another program holds, a denied
//! permission, a journal version this build does not read -- stays an ordinary error: its data
//! is good.

use std::{path::PathBuf, time::Duration};

use super::BlobStoreError;

/// How long one database open may take before the file counts as damaged. The content store's
/// databases hold metadata only (the blob bytes live in their own files), so even a repair after
/// a crash ends well within it.
const STORE_OPEN_DEADLINE: Duration = Duration::from_secs(60);

/// The error a blocking open returns: redb's typed errors, boxed.
pub(super) type OpenError = Box<dyn std::error::Error + Send + Sync>;

/// Runs `open` on the blocking pool under [`STORE_OPEN_DEADLINE`]. A panic, the deadline and a
/// damage-class redb error become [`BlobStoreError::DamagedStore`] naming `file`; any other error
/// becomes [`BlobStoreError::Upstream`] for `operation`. An open that outlives its deadline keeps
/// running on its thread until redb returns.
pub(super) async fn open_bounded<T: Send + 'static>(
    file: &'static str,
    operation: &'static str,
    open: impl FnOnce() -> Result<T, OpenError> + Send + 'static,
) -> Result<T, BlobStoreError> {
    let opened = within_deadline(tokio::task::spawn_blocking(move || {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(open))
    }))
    .await;
    match opened {
        None => Err(damaged(file, "the open did not finish before its deadline")),
        Some(Err(join)) => Err(BlobStoreError::upstream(operation, join)),
        Some(Ok(Err(_panic))) => Err(damaged(file, "the open panicked")),
        Some(Ok(Ok(Err(error)))) if is_damage(error.as_ref()) => Err(damaged(file, error)),
        Some(Ok(Ok(Err(error)))) => Err(BlobStoreError::upstream(operation, error)),
        Some(Ok(Ok(Ok(value)))) => Ok(value),
    }
}

/// `work`'s output, or `None` once [`STORE_OPEN_DEADLINE`] of wall-clock time passed first. The
/// deadline is kept by a plain thread rather than Tokio's timer: under a paused test clock Tokio
/// advances its time while it waits on the blocking pool, which would end every open at once.
/// The thread ends as soon as `work` does.
pub(super) async fn within_deadline<F: std::future::Future>(work: F) -> Option<F::Output> {
    let (expired, expiry) = tokio::sync::oneshot::channel::<()>();
    let (done, finished) = std::sync::mpsc::channel::<()>();
    let watch = std::thread::Builder::new()
        .name("content-store-open-deadline".to_owned())
        .spawn(move || {
            if finished.recv_timeout(STORE_OPEN_DEADLINE)
                == Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            {
                let _ = expired.send(());
            }
        });
    if watch.is_err() {
        // Without a thread to keep the deadline, the open still runs: unbounded beats failed.
        return Some(work.await);
    }
    tokio::pin!(work);
    let output = tokio::select! {
        biased;
        output = &mut work => Some(output),
        Ok(()) = expiry => None,
    };
    drop(done);
    output
}

/// Opens Iroh Blobs' own database at `path` once with redb, repairing it after a crash as Iroh
/// Blobs would, before Iroh Blobs opens it: Iroh Blobs' store actor dies on a damaged file
/// without its load ever returning (HUNT-sync-1). A missing file is Iroh Blobs' to create.
pub(super) async fn preflight_blob_database(
    path: PathBuf,
    key: hub_crypto::DataAtRestKey,
) -> Result<(), BlobStoreError> {
    open_bounded("blobs.db", "check the blob database", move || {
        if !path.exists() {
            return Ok(());
        }
        drop(super::open_encrypted_database(
            &path, &key, "blobs.db", None,
        )?);
        Ok(())
    })
    .await
}

fn damaged(file: &'static str, detail: impl std::fmt::Display) -> BlobStoreError {
    BlobStoreError::DamagedStore {
        file,
        detail: detail.to_string(),
    }
}

/// Whether `error`, one of redb's typed errors or an I/O error, says the file is damaged.
fn is_damage(error: &(dyn std::error::Error + 'static)) -> bool {
    if let Some(error) = error.downcast_ref::<redb::DatabaseError>() {
        return match error {
            redb::DatabaseError::RepairAborted | redb::DatabaseError::UpgradeRequired(_) => true,
            redb::DatabaseError::Storage(storage) => is_storage_damage(storage),
            _ => false,
        };
    }
    if let Some(error) = error.downcast_ref::<redb::TransactionError>() {
        return matches!(error, redb::TransactionError::Storage(storage) if is_storage_damage(storage));
    }
    if let Some(error) = error.downcast_ref::<redb::TableError>() {
        return match error {
            redb::TableError::Storage(storage) => is_storage_damage(storage),
            redb::TableError::TableTypeMismatch { .. }
            | redb::TableError::TableIsMultimap(_)
            | redb::TableError::TableIsNotMultimap(_) => true,
            _ => false,
        };
    }
    if let Some(error) = error.downcast_ref::<redb::CommitError>() {
        return matches!(error, redb::CommitError::Storage(storage) if is_storage_damage(storage));
    }
    if let Some(error) = error.downcast_ref::<redb::StorageError>() {
        return is_storage_damage(error);
    }
    error
        .downcast_ref::<std::io::Error>()
        .is_some_and(is_io_damage)
}

fn is_storage_damage(error: &redb::StorageError) -> bool {
    match error {
        redb::StorageError::Corrupted(_) => true,
        redb::StorageError::Io(error) => is_io_damage(error),
        _ => false,
    }
}

/// A short read or bytes that do not decode: the file, not the disk or a lock.
fn is_io_damage(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::InvalidData
    )
}
