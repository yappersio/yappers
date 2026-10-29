//! Fixed chunking caps each sealing input and detects any second-pass plaintext change.
#![allow(clippy::unwrap_used)]
use super::*;
fn stream(writer: &mut dyn Write, value: u8) -> Result<usize, RecordFramingError> {
    for _ in 0..1024 {
        writer.write_all(&[value; 1024])?;
    }
    writer.write_all(&[value; 3])?;
    Ok(1024 * 1024 + 3)
}
#[test]
fn stream_hash_and_chunk_bounds_are_checked_without_whole_plaintext_buffering() {
    let measured = measure(2 * 1024 * 1024, |writer| stream(writer, 7)).unwrap();
    let mut largest = 0;
    let mut calls = 0;
    let pages = seal(
        &measured,
        262000 - 40,
        2 * 1024 * 1024,
        |_, chunk| {
            largest = largest.max(chunk.len());
            calls += 1;
            Ok(chunk.to_vec())
        },
        |writer| stream(writer, 7),
    )
    .unwrap();
    assert_eq!(largest, 262000 - 40);
    assert_eq!(calls, 5);
    assert_eq!(pages.iter().map(Vec::len).sum::<usize>(), measured.bytes);
    assert!(matches!(
        seal(
            &measured,
            262000 - 40,
            2 * 1024 * 1024,
            |_, chunk| Ok(chunk.to_vec()),
            |writer| stream(writer, 8)
        ),
        Err(AuthorityError::Binding)
    ));
    assert!(measure(1024, |writer| stream(writer, 7)).is_err());
}
