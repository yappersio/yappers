use std::io::{Cursor, Write};

use hub_crypto::{
    EntropyError, EntropySource, VerifiedContent, decrypt_content_container_to_staging,
    encrypt_content_container,
};
use hub_store::{ContentStagingError, ContentStagingFile, ContentStagingToken};

const PLAINTEXT: &[u8] = b"staged verified content";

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
