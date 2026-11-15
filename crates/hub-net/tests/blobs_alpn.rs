//! Attachments and content ride iroh-blobs' pre-1.0 ALPN (NM-13): a bump
//! that changes it ships both ALPNs for one generation, and this pin makes the
//! change visible.

#[test]
fn third_party_blob_alpn_is_pinned() {
    assert_eq!(iroh_blobs::ALPN, b"/iroh-bytes/4");
}
