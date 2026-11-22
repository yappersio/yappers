//! Independent CB/page digest vectors and complete start/page stream checks.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use super::*;
use crate::codec::{CanonicalWireError, encode_canonical_body};
use std::convert::Infallible;
mod failures;
mod fixtures;
mod forward;
mod limits;

fn ignore(_: &GovernancePageBytes) -> Result<(), Infallible> {
    Ok(())
}
fn empty() -> GovernanceSummary {
    governance_summary(std::iter::empty()).unwrap()
}

#[test]
fn zero_and_one_page_governance_match_independent_hex_and_digest_vectors() {
    assert_eq!(empty().pages, 0);
    assert_eq!(empty().bytes, 0);
    assert_eq!(
        data_encoding::HEXLOWER.encode(&empty().digest),
        "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
    );
    let page = fixtures::page(0, true);
    let summary = governance_summary([&page]).unwrap();
    let mut bytes = Vec::new();
    write_canonical_child(&mut bytes, &page).unwrap();
    assert_eq!(data_encoding::HEXLOWER.encode(&bytes), "03000001");
    assert_eq!(summary.pages, 1);
    assert_eq!(summary.bytes, 4);
    assert_eq!(
        data_encoding::HEXLOWER.encode(&summary.digest),
        "f2d13004ef12bcd3be81e125536dfdfc68a11e21c68783dc9cde67b575884d2c"
    );
}

#[test]
fn recovery_and_authority_streams_are_exact_house_cb_concatenations() {
    for pages in [vec![], vec![fixtures::page(0, true)]] {
        let summary = governance_summary(&pages).unwrap();
        let recovery = fixtures::recovery(summary);
        let authority = fixtures::authority(summary);
        let mut recovered_bytes = Vec::new();
        let total = write_recovery_stream(&recovery, &pages, &mut recovered_bytes).unwrap();
        assert_eq!(total, recovered_bytes.len());
        let mut expected = postcard::to_allocvec(
            &CanonicalBytes::<RecoveryStart, { crate::mailbox::records::RECOVERY_START_BYTES }>::from_value(&recovery).unwrap(),
        )
        .unwrap();
        for page in &pages {
            expected.extend(postcard::to_allocvec(page).unwrap());
        }
        assert_eq!(recovered_bytes, expected);
        let mut staged = Vec::new();
        let decoded = read_recovery_stream(&mut recovered_bytes.as_slice(), |page| {
            staged.push(page.as_bytes().to_vec());
            Ok::<_, Infallible>(())
        })
        .unwrap();
        assert_eq!(
            encode_canonical_body(&decoded).unwrap(),
            encode_canonical_body(&recovery).unwrap()
        );
        assert_eq!(staged.len(), pages.len());
        let mut authority_bytes = Vec::new();
        assert_eq!(
            write_authority_stream(&authority, &pages, &mut authority_bytes).unwrap(),
            authority_bytes.len()
        );
        let decoded = read_authority_stream(&mut authority_bytes.as_slice(), ignore).unwrap();
        assert_eq!(
            encode_canonical_body(&decoded).unwrap(),
            encode_canonical_body(&authority).unwrap()
        );
    }
}

fn recovery_bytes(summary: GovernanceSummary, pages: &[GovernancePageBytes]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let start = CanonicalBytes::<RecoveryStart, { crate::mailbox::records::RECOVERY_START_BYTES }>::from_value(&fixtures::recovery(summary))
        .unwrap();
    write_canonical_child(&mut bytes, &start).unwrap();
    for page in pages {
        write_canonical_child(&mut bytes, page).unwrap();
    }
    bytes
}
