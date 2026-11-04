//! Whole-Inner entropy prevents nonce reuse when authority or ignorable metadata changes.

#![allow(clippy::unwrap_used)]

use hub_core::bounded::BoundedBytes;
use hub_core::codec::CanonicalBytes;
use hub_core::codec::encode_canonical_body;
use hub_core::mailbox::copy::CopyHeader;
use hub_core::mailbox::copy::Inner;
use hub_core::mailbox::ids::CopyId;
use hub_core::mailbox::ids::GrantId;
use zeroize::Zeroizing;

use super::*;

#[test]
fn changed_authority_or_inner_extension_never_reuses_hpke_encapsulation() {
    let (root, device, pending, activation) = super::verification_tests::fixture();
    let artifact = b"same immutable artifact";
    let original =
        super::verification_tests::evidence(&root, &device, &pending, Some(&activation), artifact);
    let mut active = pending;
    active.pending = false;
    let active = root.sign_mailbox_device_certificate(active).unwrap();
    let refreshed = super::verification_tests::evidence(&root, &device, &active, None, artifact);
    let mut inner = Inner {
        kind: hub_core::mailbox::copy::InnerKind::PACKET,
        not_after: 9000,
        authority: Some(CanonicalBytes::from_value(&original).unwrap()),
        artifact: BoundedBytes::new(artifact.to_vec()).unwrap(),
        ext: Default::default(),
    };
    let first = encode_canonical_body(&inner).unwrap();
    inner.authority = Some(CanonicalBytes::from_value(&refreshed).unwrap());
    let changed_authority = encode_canonical_body(&inner).unwrap();
    inner.authority = Some(CanonicalBytes::from_value(&original).unwrap());
    inner.ext = postcard::from_bytes(&[3, 2, 1, 9]).unwrap();
    let changed_extension = encode_canonical_body(&inner).unwrap();
    let header = encode_canonical_body(&CopyHeader {
        copy_id: CopyId::from_bytes([1; 32]),
        grant_id: GrantId::from_bytes([2; 16]),
        epoch: 300,
        not_after: 9000,
        wake: hub_core::mailbox::copy::Wake::NONE,
        size_class: hub_core::mailbox::copy::SizeClass::KIB_16,
        ext: Default::default(),
    })
    .unwrap();
    let store = super::request_seal_tests::store();
    let key = MailboxRecipientKey::from_ikm(Zeroizing::new([8; 32]));
    let sealed = seal_outer(key.public_key(), store, &header, &first, &[4; 32]).unwrap();
    let entropy = retry_entropy(&[4; 32], store, &header, blake3::hash(&first).as_bytes()).unwrap();
    for changed in [changed_authority, changed_extension] {
        let changed_entropy =
            retry_entropy(&[4; 32], store, &header, blake3::hash(&changed).as_bytes()).unwrap();
        assert_ne!(*entropy, *changed_entropy);
        let changed_seal =
            seal_outer(key.public_key(), store, &header, &changed, &[4; 32]).unwrap();
        assert_ne!(sealed.enc, changed_seal.enc);
        assert_eq!(
            open_outer(&key, store, &header, &changed_seal)
                .unwrap()
                .exact_bytes(),
            changed
        );
    }
}

#[test]
fn signed_request_plaintext_changes_also_change_retry_entropy() {
    let (mut request, bootstrap, _) = super::request_seal_tests::fixture(300);
    let store = super::request_seal_tests::store();
    let header =
        encode_canonical_body(&request_header(&bootstrap, store, &request).unwrap()).unwrap();
    let first = encode_canonical_body(&request).unwrap();
    request.ext.unknown = postcard::from_bytes::<hub_core::codec::OpaqueExtensions>(&[3, 2, 1, 9])
        .unwrap()
        .unknown;
    request.signature = MailboxSigningKey::from_seed(Zeroizing::new([7; 32]))
        .sign_persistent(
            PersistentDomain::Request,
            &[request.sender.as_bytes()],
            &request.unsigned_bytes().unwrap(),
        )
        .unwrap();
    let changed = encode_canonical_body(&request).unwrap();
    let first_entropy =
        super::request_seal::request_entropy(&[0x66; 32], store, &header, &first).unwrap();
    let changed_entropy =
        super::request_seal::request_entropy(&[0x66; 32], store, &header, &changed).unwrap();
    assert_ne!(*first_entropy, *changed_entropy);
    let first = seal_request(&bootstrap, store, &header, &first, &[0x66; 32]).unwrap();
    let changed = seal_request(&bootstrap, store, &header, &changed, &[0x66; 32]).unwrap();
    assert_ne!(first.enc, changed.enc);
}

#[test]
fn authenticated_outer_deadline_mismatch_is_rejected_before_receive() {
    let (root, device, certificate, activation) = super::verification_tests::fixture();
    let evidence = super::verification_tests::evidence(
        &root,
        &device,
        &certificate,
        Some(&activation),
        b"opaque",
    );
    let inner = Inner {
        kind: hub_core::mailbox::copy::InnerKind::PACKET,
        not_after: 9000,
        authority: Some(CanonicalBytes::from_value(&evidence).unwrap()),
        artifact: BoundedBytes::new(b"opaque".to_vec()).unwrap(),
        ext: Default::default(),
    };
    // Replace only the one-byte open kind in a house-canonical envelope;
    // direct Postcard serialization would bypass the house extension framing.
    let mut exact = encode_canonical_body(&inner).unwrap();
    *exact.first_mut().unwrap() = 99;
    hub_core::mailbox::inspect::inspect_inner(&exact).unwrap();
    let mut header = CopyHeader {
        copy_id: CopyId::from_bytes([1; 32]),
        grant_id: GrantId::from_bytes([2; 16]),
        epoch: 300,
        not_after: 9001,
        wake: hub_core::mailbox::copy::Wake::NONE,
        size_class: hub_core::mailbox::copy::SizeClass::KIB_16,
        ext: Default::default(),
    };
    let store = super::request_seal_tests::store();
    let key = MailboxRecipientKey::from_ikm([8; 32].into());
    let sealed = raw_outer(&key, store, &header, &exact);
    assert!(matches!(
        open_outer(
            &key,
            store,
            &encode_canonical_body(&header).unwrap(),
            &sealed
        ),
        Err(CryptoError::InvalidProtocolBody)
    ));
    header.not_after = 9000;
    let sealed = raw_outer(&key, store, &header, &exact);
    let opened = open_outer(
        &key,
        store,
        &encode_canonical_body(&header).unwrap(),
        &sealed,
    )
    .unwrap();
    assert!(opened.is_unknown_kind());
    assert_eq!(opened.not_after(), header.not_after);
    assert_eq!(opened.exact_bytes(), exact);
    let wrong = MailboxRecipientKey::from_ikm([9; 32].into());
    assert!(matches!(
        open_outer(
            &wrong,
            store,
            &encode_canonical_body(&header).unwrap(),
            &sealed
        ),
        Err(CryptoError::MailboxOpenFailed)
    ));
}

fn raw_outer(
    key: &MailboxRecipientKey,
    store: hub_core::mailbox::ids::StoreId,
    header: &CopyHeader,
    inner: &[u8],
) -> SealedOuter {
    let bytes = encode_canonical_body(header).unwrap();
    let mut plaintext = u32::try_from(inner.len()).unwrap().to_be_bytes().to_vec();
    plaintext.extend_from_slice(inner);
    plaintext.resize(
        hub_core::mailbox::copy::ciphertext_size(header.size_class).unwrap() - 16,
        0,
    );
    let aad = tx("hub.mailbox.outer.v1", &[store.as_bytes(), &bytes]).unwrap();
    let mut entropy = super::seal::RetryEntropy::new([0x77; 32].into());
    let (enc, ciphertext) = super::hpke::seal(
        key.public_key(),
        b"hub.mailbox.outer.v1",
        aad,
        &plaintext,
        &mut entropy,
    )
    .unwrap();
    SealedOuter { enc, ciphertext }
}

#[test]
fn mailbox_seal_failure_uses_its_own_error_variant() {
    let mut entropy = super::seal::RetryEntropy::new([0x77; 32].into());
    assert!(matches!(
        super::hpke::seal(
            hub_core::wire::X25519PublicKey::from_bytes([0; 32]),
            b"test",
            vec![],
            b"test",
            &mut entropy,
        ),
        Err(CryptoError::MailboxSealFailed)
    ));
}
