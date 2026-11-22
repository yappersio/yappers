//! Optional fields survive CB streams; critical start/page semantics remain Unknown.

use super::*;

#[test]
fn future_optional_fields_remain_byte_exact_in_start_and_staged_page() {
    let mut page = fixtures::page(0, true).decode().unwrap();
    page.ext.unknown.push(2, vec![7, 8, 9]);
    let page = GovernancePageBytes::from_value(&page).unwrap();
    let summary = governance_summary([&page]).unwrap();
    let mut recovery = fixtures::recovery(summary);
    recovery.ext.unknown.push(2, vec![3, 4, 5]);
    let mut stream = Vec::new();
    write_recovery_stream(&recovery, [&page], &mut stream).unwrap();
    let mut staged = Vec::new();
    let read = read_recovery_stream(&mut stream.as_slice(), |bytes| {
        staged.push(bytes.as_bytes().to_vec());
        Ok::<_, Infallible>(())
    })
    .unwrap();
    assert_eq!(staged, [page.as_bytes()]);
    assert_eq!(
        encode_canonical_body(&read).unwrap(),
        encode_canonical_body(&recovery).unwrap()
    );
    let mut authority = fixtures::authority(summary);
    authority.ext.unknown.push(2, vec![11, 12]);
    stream.clear();
    write_authority_stream(&authority, [&page], &mut stream).unwrap();
    let read = read_authority_stream(&mut stream.as_slice(), ignore).unwrap();
    assert_eq!(
        encode_canonical_body(&read).unwrap(),
        encode_canonical_body(&authority).unwrap()
    );
}

#[test]
fn critical_start_is_retained_by_cb_but_never_returned_as_usable_stream_metadata() {
    let mut recovery = fixtures::recovery(empty());
    recovery.ext.unknown.push(3, vec![9]);
    let raw = encode_canonical_body(&recovery).unwrap();
    let child =
        CanonicalBytes::<RecoveryStart, { crate::mailbox::records::RECOVERY_START_BYTES }>::from_bytes_preserving_unknown(raw.clone())
            .unwrap();
    let mut stream = Vec::new();
    write_canonical_child(&mut stream, &child).unwrap();
    let retained = read_canonical_child::<
        RecoveryStart,
        { crate::mailbox::records::RECOVERY_START_BYTES },
    >(&mut stream.as_slice())
    .unwrap();
    assert_eq!(retained.as_bytes(), raw);
    assert!(matches!(
        read_recovery_stream(&mut stream.as_slice(), ignore),
        Err(RecordStreamError::Framing(RecordFramingError::Canonical(
            CanonicalWireError::Unknown(_)
        )))
    ));
    let mut authority = fixtures::authority(empty());
    authority.ext.unknown.push(3, vec![9]);
    let child = CanonicalBytes::<AccountAuthorityStart, 328162>::from_bytes_preserving_unknown(
        encode_canonical_body(&authority).unwrap(),
    )
    .unwrap();
    stream.clear();
    write_canonical_child(&mut stream, &child).unwrap();
    assert!(matches!(
        read_authority_stream(&mut stream.as_slice(), ignore),
        Err(RecordStreamError::Framing(RecordFramingError::Canonical(
            CanonicalWireError::Unknown(_)
        )))
    ));
}

#[test]
fn critical_page_is_not_staged_and_its_exact_cb_bytes_remain_retainable() {
    let mut page = fixtures::page(0, true).decode().unwrap();
    page.ext.unknown.push(3, vec![5, 6]);
    let child =
        GovernancePageBytes::from_bytes_preserving_unknown(encode_canonical_body(&page).unwrap())
            .unwrap();
    let mut encoded = Vec::new();
    write_canonical_child(&mut encoded, &child).unwrap();
    let summary = GovernanceSummary {
        pages: 1,
        bytes: u32::try_from(encoded.len()).unwrap(),
        digest: *blake3::hash(&encoded).as_bytes(),
    };
    let stream = recovery_bytes(summary, &[child]);
    let mut staged = false;
    assert!(matches!(
        read_recovery_stream(&mut stream.as_slice(), |_| {
            staged = true;
            Ok::<_, Infallible>(())
        }),
        Err(RecordStreamError::Framing(RecordFramingError::Canonical(
            CanonicalWireError::Unknown(_)
        )))
    ));
    assert!(!staged);
}
