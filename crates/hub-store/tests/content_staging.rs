use std::io::Read;

use hub_store::ContentSourceFile;
#[cfg(windows)]
use hub_store::ContentStagingError;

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
