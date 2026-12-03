//! Count, boundary, pagination and EOF violations never return a completed start.

use super::*;

#[test]
fn declared_count_bytes_and_digest_must_match_exactly() {
    let page = fixtures::page(0, true);
    let original = governance_summary([&page]).unwrap();
    for fault in 0..4 {
        let mut claimed = original;
        match fault {
            0 => claimed.pages += 1,
            1 => claimed.bytes += 1,
            2 => claimed.bytes -= 1,
            _ => claimed.digest[0] ^= 1,
        }
        let bytes = recovery_bytes(claimed, std::slice::from_ref(&page));
        assert!(read_recovery_stream(&mut bytes.as_slice(), ignore).is_err());
        let mut output = Vec::new();
        assert!(write_recovery_stream(&fixtures::recovery(claimed), [&page], &mut output).is_err());
    }
    assert!(
        read_recovery_stream(&mut recovery_bytes(empty(), &[page]).as_slice(), ignore).is_err()
    );
}

#[test]
fn page_indices_and_last_flags_are_bound_to_the_declared_count() {
    let valid = [fixtures::page(0, false), fixtures::page(1, true)];
    let summary = governance_summary(&valid).unwrap();
    for pages in [
        vec![fixtures::page(1, false), fixtures::page(2, true)],
        vec![fixtures::page(0, true), fixtures::page(1, true)],
        vec![fixtures::page(0, false), fixtures::page(1, false)],
        vec![fixtures::page(0, false)],
    ] {
        assert!(governance_summary(&pages).is_err());
        assert!(
            read_recovery_stream(&mut recovery_bytes(summary, &pages).as_slice(), ignore).is_err()
        );
    }
}

#[test]
fn one_trailing_byte_and_every_truncated_cut_are_refused() {
    let pages = [fixtures::page(0, true)];
    let summary = governance_summary(&pages).unwrap();
    let bytes = recovery_bytes(summary, &pages);
    for cut in 0..bytes.len() {
        assert!(
            read_recovery_stream(&mut &bytes[..cut], ignore).is_err(),
            "cut {cut}"
        );
    }
    let mut trailing = bytes;
    trailing.push(0);
    assert!(matches!(
        read_recovery_stream(&mut trailing.as_slice(), ignore),
        Err(RecordStreamError::Framing(RecordFramingError::Trailing))
    ));
    let mut authority = Vec::new();
    write_authority_stream(&fixtures::authority(empty()), [], &mut authority).unwrap();
    authority.push(0);
    assert!(matches!(
        read_authority_stream(&mut authority.as_slice(), ignore),
        Err(RecordStreamError::Framing(RecordFramingError::Trailing))
    ));
}

#[test]
fn nonminimal_start_prefix_and_one_byte_over_stream_byte_ceiling_are_refused() {
    let mut bytes = recovery_bytes(empty(), &[]);
    let terminal = bytes.iter().position(|byte| byte & 0x80 == 0).unwrap();
    bytes[terminal] |= 0x80;
    bytes.insert(terminal + 1, 0);
    assert!(matches!(
        read_recovery_stream(&mut bytes.as_slice(), ignore),
        Err(RecordStreamError::Framing(RecordFramingError::Child(
            crate::codec::CanonicalChildIoError::Canonical(CanonicalWireError::NonCanonical)
        )))
    ));
    let exact = GovernanceSummary {
        pages: 1,
        bytes: crate::mailbox::record_stream::MAX_GOVERNANCE_BYTES
            .try_into()
            .unwrap(),
        digest: [0; 32],
    };
    assert!(exact.validate().is_ok());
    let over = GovernanceSummary {
        bytes: exact.bytes + 1,
        ..exact
    };
    assert!(matches!(over.validate(), Err(RecordFramingError::Bounds)));
    assert!(matches!(
        write_recovery_stream(&fixtures::recovery(over), [], &mut Vec::new()),
        Err(RecordFramingError::Bounds)
    ));
    assert!(matches!(
        write_authority_stream(&fixtures::authority(over), [], &mut Vec::new()),
        Err(RecordFramingError::Bounds)
    ));
    assert!(matches!(
        GovernanceSummary {
            pages: u32::MAX,
            ..exact
        }
        .validate(),
        Err(RecordFramingError::Bounds)
    ));
}

#[test]
fn staged_pages_remain_provisional_until_commitment_and_eof_succeed() {
    let pages = [fixtures::page(0, true)];
    let mut summary = governance_summary(&pages).unwrap();
    summary.digest[0] ^= 1;
    let bytes = recovery_bytes(summary, &pages);
    let mut staged = 0;
    assert!(matches!(
        read_recovery_stream(&mut bytes.as_slice(), |_| {
            staged += 1;
            Ok::<_, Infallible>(())
        }),
        Err(RecordStreamError::Framing(RecordFramingError::Commitment))
    ));
    assert_eq!(staged, 1);
    let bytes = recovery_bytes(governance_summary(&pages).unwrap(), &pages);
    assert!(matches!(
        read_recovery_stream(&mut bytes.as_slice(), |_| Err(std::io::Error::other(
            "test staging refusal"
        ))),
        Err(RecordStreamError::Stage(_))
    ));
}
