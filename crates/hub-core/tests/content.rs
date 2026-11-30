use hub_core::{
    content::{
        CONTENT_AEAD_TAG_BYTES, CONTENT_CHUNK_PLAINTEXT_BYTES, CONTENT_CONTAINER_HEADER_BYTES,
        CONTENT_CONTAINER_PREFIX_BYTES, CONTENT_MANIFEST_NONCE_COUNTER, CONTENT_MAX_CHUNKS,
        CONTENT_MAX_PLAINTEXT_BYTES, ContentContainerHeader, ContentFormatError, ContentManifest,
        content_chunk_count,
    },
    ids::ContentId,
};

#[test]
fn header_manifest_and_offsets_are_exact() {
    let header = ContentContainerHeader::new(
        ContentId::from_bytes([0x11; 32]),
        [0x22; 16],
        u64::from(CONTENT_CHUNK_PLAINTEXT_BYTES) + 1,
    )
    .unwrap();
    let encoded = header.encode();
    assert_eq!(encoded.len(), CONTENT_CONTAINER_HEADER_BYTES);
    assert_eq!(&encoded[..16], b"HUBFILE\0\x01\0\x01\0T\0\0\0");
    assert_eq!(&encoded[16..48], &[0x11; 32]);
    assert_eq!(&encoded[48..64], &[0x22; 16]);
    assert_eq!(&encoded[64..68], &[0, 0, 0x10, 0]);
    assert_eq!(&encoded[68..76], &[1, 0, 0x10, 0, 0, 0, 0, 0]);
    assert_eq!(&encoded[76..84], &[2, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(ContentContainerHeader::decode(&encoded).unwrap(), header);

    assert_eq!(header.chunk_plaintext_len(0).unwrap(), 1_048_576);
    assert_eq!(header.chunk_plaintext_len(1).unwrap(), 1);
    assert_eq!(
        header.chunk_record_offset(0).unwrap(),
        CONTENT_CONTAINER_PREFIX_BYTES as u64
    );
    assert_eq!(
        header.chunk_record_offset(1).unwrap(),
        CONTENT_CONTAINER_PREFIX_BYTES as u64
            + u64::from(CONTENT_CHUNK_PLAINTEXT_BYTES)
            + CONTENT_AEAD_TAG_BYTES as u64
    );
    assert_eq!(header.ciphertext_bytes().unwrap(), 1_048_797);

    assert_eq!(&header.chunk_nonce(0).unwrap()[..16], &[0x22; 16]);
    assert_eq!(&header.chunk_nonce(0).unwrap()[16..], &[0; 8]);
    assert_eq!(
        &header.manifest_nonce()[16..],
        &CONTENT_MANIFEST_NONCE_COUNTER.to_be_bytes()
    );

    let manifest = ContentManifest::for_header(header, [0x33; 32]);
    let manifest_bytes = manifest.encode();
    assert_eq!(ContentManifest::decode(&manifest_bytes).unwrap(), manifest);
    manifest.validate_for(header).unwrap();
}

#[test]
fn empty_and_maximum_sizes_are_bounded() {
    let empty = ContentContainerHeader::new(ContentId::from_bytes([0; 32]), [0; 16], 0).unwrap();
    assert_eq!(empty.chunk_count, 0);
    assert_eq!(
        empty.ciphertext_bytes().unwrap(),
        CONTENT_CONTAINER_PREFIX_BYTES as u64
    );
    assert!(matches!(
        empty.chunk_nonce(0),
        Err(ContentFormatError::ChunkIndexOutOfRange)
    ));

    assert_eq!(
        content_chunk_count(CONTENT_MAX_PLAINTEXT_BYTES).unwrap(),
        CONTENT_MAX_CHUNKS
    );
    // About 4 TiB (439a49559): the bound a file may reach, below the six-byte varint.
    assert_eq!(CONTENT_MAX_CHUNKS, (1 << 22) - 64);
    assert!(matches!(
        content_chunk_count(CONTENT_MAX_PLAINTEXT_BYTES + 1),
        Err(ContentFormatError::PlaintextTooLarge)
    ));
}

#[test]
fn malformed_headers_and_manifest_mismatch_fail_closed() {
    let header = ContentContainerHeader::new(ContentId::from_bytes([1; 32]), [2; 16], 1).unwrap();

    let mut invalid = header.encode();
    invalid[0] ^= 1;
    assert!(matches!(
        ContentContainerHeader::decode(&invalid),
        Err(ContentFormatError::InvalidMagic)
    ));

    let mut invalid = header.encode();
    invalid[76] = 2;
    assert!(matches!(
        ContentContainerHeader::decode(&invalid),
        Err(ContentFormatError::ChunkCountMismatch)
    ));

    let other = ContentContainerHeader::new(ContentId::from_bytes([3; 32]), [2; 16], 1).unwrap();
    assert!(matches!(
        ContentManifest::for_header(header, [4; 32]).validate_for(other),
        Err(ContentFormatError::ManifestMismatch)
    ));
}

#[test]
fn content_aad_domains_and_header_digest_are_separated() {
    let header = ContentContainerHeader::new(ContentId::from_bytes([5; 32]), [6; 16], 2).unwrap();
    let manifest_aad = header.manifest_aad().unwrap();
    let chunk_aad = header.chunk_aad(0).unwrap();
    assert_ne!(manifest_aad, chunk_aad);
    assert_ne!(header.digest(), [0; 32]);

    let mut other_bytes = header.encode();
    other_bytes[68] ^= 1;
    let other = ContentContainerHeader::decode(&other_bytes).unwrap();
    assert_ne!(header.digest(), other.digest());
}
