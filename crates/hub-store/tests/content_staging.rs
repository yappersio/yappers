use std::{
    io::{Cursor, Read, Write},
    sync::atomic::AtomicBool,
};

use hub_crypto::{
    EntropyError, EntropySource, VerifiedContent, decrypt_content_container_to_staging,
    encrypt_content_container,
};
use hub_store::{ContentSourceFile, ContentStagingError, ContentStagingFile, ContentStagingToken};

const PLAINTEXT: &[u8] = b"staged verified content";

#[test]
fn content_source_reads_exact_regular_file() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("source.bin");
    std::fs::write(&path, PLAINTEXT).unwrap();

    let mut source = ContentSourceFile::open(&path).unwrap();
    assert_eq!(source.byte_len(), PLAINTEXT.len() as u64);
    let mut actual = Vec::new();
    source.reader().read_to_end(&mut actual).unwrap();
    assert_eq!(actual, PLAINTEXT);
}

#[test]
fn content_source_rejects_directory_without_leaking_path() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("private-source-directory");
    std::fs::create_dir(&path).unwrap();

    let error = match ContentSourceFile::open(&path) {
        Ok(_) => panic!("directory must not open as content source"),
        Err(error) => error,
    };
    let rendered = format!("{error} {error:?}");
    assert!(!rendered.contains("private-source-directory"));
    assert!(!rendered.contains(&temp.path().display().to_string()));
}

#[cfg(unix)]
#[test]
fn content_source_rejects_symlink() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let target = temp.path().join("target.bin");
    let link = temp.path().join("source-link.bin");
    std::fs::write(&target, PLAINTEXT).unwrap();
    symlink(&target, &link).unwrap();

    assert!(ContentSourceFile::open(&link).is_err());
}

#[cfg(windows)]
#[test]
fn content_source_rejects_reparse_point() {
    use std::os::windows::fs::symlink_file;

    let temp = tempfile::tempdir().unwrap();
    let target = temp.path().join("target.bin");
    let link = temp.path().join("source-link.bin");
    std::fs::write(&target, PLAINTEXT).unwrap();
    if symlink_file(&target, &link).is_err() {
        return;
    }

    assert!(matches!(
        ContentSourceFile::open(&link),
        Err(ContentStagingError::NotRegularFile)
    ));
}

#[test]
fn staging_resumes_exact_length_and_publishes_without_overwrite() {
    let temp = tempfile::tempdir().unwrap();
    let verified = verified_for(PLAINTEXT, 1);
    let content_id = verified.content_id();
    let token = ContentStagingToken::from_bytes([2; 16]);
    let mut staging = ContentStagingFile::create(temp.path(), content_id, token).unwrap();
    staging.writer().write_all(PLAINTEXT).unwrap();
    drop(staging);

    assert!(matches!(
        ContentStagingFile::resume(temp.path(), content_id, token, 1),
        Err(ContentStagingError::LengthMismatch { .. })
    ));
    let staging =
        ContentStagingFile::resume(temp.path(), content_id, token, PLAINTEXT.len() as u64).unwrap();
    let destination = temp.path().join("content.bin");
    let published = staging.publish(&destination, &verified).unwrap();
    drop(published);
    assert_eq!(std::fs::read(&destination).unwrap(), PLAINTEXT);

    let other_token = ContentStagingToken::from_bytes([3; 16]);
    let mut other = ContentStagingFile::create(temp.path(), content_id, other_token).unwrap();
    other.writer().write_all(PLAINTEXT).unwrap();
    let error = match other.publish(&destination, &verified) {
        Ok(_) => panic!("existing destination must not be replaced"),
        Err(error) => error,
    };
    assert!(matches!(error, ContentStagingError::Io { .. }));
    let rendered = format!("{error} {error:?}");
    assert!(!rendered.contains("content.bin"));
    assert!(!rendered.contains(".hub-stage-"));
    assert!(!rendered.contains(&temp.path().display().to_string()));
    assert!(!rendered.contains("03030303030303030303030303030303"));
    assert_eq!(std::fs::read(destination).unwrap(), PLAINTEXT);
    ContentStagingFile::discard_token(temp.path(), other_token).unwrap();
    ContentStagingFile::discard_token(temp.path(), other_token).unwrap();
}

#[cfg(windows)]
#[test]
fn staging_resume_rejects_reparse_points() {
    use std::os::windows::fs::symlink_file;

    let temp = tempfile::tempdir().unwrap();
    let verified = verified_for(PLAINTEXT, 6);
    let token = ContentStagingToken::from_bytes([7; 16]);
    let staging = ContentStagingFile::create(temp.path(), verified.content_id(), token).unwrap();
    drop(staging);
    let stage_path = temp
        .path()
        .join(format!(".hub-stage-{}.part", "07".repeat(16)));
    std::fs::remove_file(&stage_path).unwrap();
    let target = temp.path().join("target.bin");
    std::fs::write(&target, PLAINTEXT).unwrap();
    if symlink_file(&target, &stage_path).is_err() {
        return;
    }

    assert!(matches!(
        ContentStagingFile::resume(
            temp.path(),
            verified.content_id(),
            token,
            PLAINTEXT.len() as u64,
        ),
        Err(ContentStagingError::NotRegularFile)
    ));
}

#[test]
fn staging_rejects_wrong_hash_and_different_parent() {
    let temp = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let verified = verified_for(PLAINTEXT, 4);
    let content_id = verified.content_id();
    let token = ContentStagingToken::from_bytes([5; 16]);
    let mut staging = ContentStagingFile::create(temp.path(), content_id, token).unwrap();
    staging.writer().write_all(PLAINTEXT).unwrap();
    let other_content = verified_for(PLAINTEXT, 9);
    assert!(matches!(
        staging.publish(&temp.path().join("bad.bin"), &other_content),
        Err(ContentStagingError::VerificationMismatch)
    ));

    let staging =
        ContentStagingFile::resume(temp.path(), content_id, token, PLAINTEXT.len() as u64).unwrap();
    let wrong_plaintext = vec![b'x'; PLAINTEXT.len()];
    let wrong_hash = verified_for(&wrong_plaintext, 4);
    assert_eq!(wrong_hash.content_id(), content_id);
    assert!(matches!(
        staging.publish(&temp.path().join("bad.bin"), &wrong_hash),
        Err(ContentStagingError::HashMismatch)
    ));

    let staging =
        ContentStagingFile::resume(temp.path(), content_id, token, PLAINTEXT.len() as u64).unwrap();
    assert!(matches!(
        staging.publish(&other.path().join("bad.bin"), &verified),
        Err(ContentStagingError::DifferentVolumeOrParent)
    ));
    ContentStagingFile::resume(temp.path(), content_id, token, PLAINTEXT.len() as u64)
        .unwrap()
        .discard()
        .unwrap();
}

#[test]
fn cancelled_publication_leaves_destination_hidden() {
    let temp = tempfile::tempdir().unwrap();
    let verified = verified_for(PLAINTEXT, 10);
    let token = ContentStagingToken::from_bytes([11; 16]);
    let mut staging =
        ContentStagingFile::create(temp.path(), verified.content_id(), token).unwrap();
    staging.writer().write_all(PLAINTEXT).unwrap();
    let destination = temp.path().join("cancelled.bin");
    let cancelled = AtomicBool::new(true);

    let error = match staging.publish_cancellable(&destination, &verified, &cancelled) {
        Ok(_) => panic!("cancelled staging must not publish"),
        Err(error) => error,
    };

    assert!(matches!(error, ContentStagingError::Cancelled));
    assert!(!destination.exists());
    ContentStagingFile::discard_token(temp.path(), token).unwrap();
}

#[test]
fn cancelled_export_verification_returns_hidden_stage_cleanup_owner() {
    let temp = tempfile::tempdir().unwrap();
    let verified = verified_for(PLAINTEXT, 12);
    let token = ContentStagingToken::from_bytes([12; 16]);
    let mut staging =
        ContentStagingFile::create(temp.path(), verified.content_id(), token).unwrap();
    staging.writer().write_all(PLAINTEXT).unwrap();
    let destination = temp.path().join("cancelled-export.bin");
    let cancelled = AtomicBool::new(true);

    let failure = match staging.verify_export_cancellable(&destination, &verified, &cancelled) {
        Ok(_) => panic!("cancelled export verification must fail"),
        Err(failure) => failure,
    };
    let (error, cleanup) = failure.into_parts();
    assert!(matches!(error, ContentStagingError::Cancelled));
    cleanup.retry().expect("hidden stage cleanup must succeed");
    assert!(!destination.exists());
    assert!(
        ContentStagingFile::resume(
            temp.path(),
            verified.content_id(),
            token,
            PLAINTEXT.len() as u64,
        )
        .is_err()
    );
}

#[test]
fn no_clobber_failure_returns_hidden_stage_cleanup_without_touching_destination() {
    let temp = tempfile::tempdir().unwrap();
    let verified = verified_for(PLAINTEXT, 13);
    let token = ContentStagingToken::from_bytes([13; 16]);
    let mut staging =
        ContentStagingFile::create(temp.path(), verified.content_id(), token).unwrap();
    staging.writer().write_all(PLAINTEXT).unwrap();
    let destination = temp.path().join("existing.bin");
    std::fs::write(&destination, b"preserve me").unwrap();
    let verified_staging = staging
        .verify_export_cancellable(&destination, &verified, &AtomicBool::new(false))
        .expect("verification may target an existing no-clobber destination");

    let failure = match verified_staging.publish_export() {
        Ok(_) => panic!("no-clobber publication must fail"),
        Err(failure) => failure,
    };
    let (_, cleanup) = failure.into_parts();
    cleanup.retry().expect("hidden stage cleanup must succeed");
    assert_eq!(std::fs::read(&destination).unwrap(), b"preserve me");
    assert!(
        ContentStagingFile::resume(
            temp.path(),
            verified.content_id(),
            token,
            PLAINTEXT.len() as u64,
        )
        .is_err()
    );
}

struct RepeatedEntropy(u8);

impl EntropySource for RepeatedEntropy {
    fn fill(&mut self, destination: &mut [u8]) -> Result<(), EntropyError> {
        destination.fill(self.0);
        Ok(())
    }
}

fn verified_for(plaintext: &[u8], entropy: u8) -> VerifiedContent {
    let mut ciphertext = Cursor::new(Vec::new());
    let encrypted = encrypt_content_container(
        &mut Cursor::new(plaintext),
        plaintext.len() as u64,
        &mut ciphertext,
        &mut RepeatedEntropy(entropy),
    )
    .unwrap();
    decrypt_content_container_to_staging(
        &mut Cursor::new(ciphertext.into_inner()),
        &mut Vec::new(),
        encrypted.content_key(),
    )
    .unwrap()
}
