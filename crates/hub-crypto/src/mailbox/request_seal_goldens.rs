//! Fixed RFC 9180 goldens independently recomputed by vectors/request_seal_oracle.py.

#![allow(clippy::unwrap_used)]

use data_encoding::HEXLOWER;
use hub_core::{
    bounded::BoundedBytes,
    codec::encode_canonical_body,
    mailbox::{
        copy::{CopyHeader, Inner},
        ids::{CopyId, GrantId},
    },
};
use zeroize::Zeroizing;

use super::*;

#[test]
fn request_entropy_encapsulation_and_ciphertext_match_independent_oracle() {
    let (request, bootstrap, _) = super::request_seal_tests::fixture(300);
    let store = super::request_seal_tests::store();
    let exact = encode_canonical_body(&request).unwrap();
    assert_eq!(exact.len(), 1191);
    assert_eq!(
        blake3::hash(&exact).to_hex().as_str(),
        "b776bded6bbad4a32c6d57a4c159c94344b72eccf4ef90353d05976ccc8bd0ab"
    );
    let header =
        encode_canonical_body(&request_header(&bootstrap, store, &request).unwrap()).unwrap();
    assert_eq!(
        HEXLOWER.encode(&header),
        concat!(
            "cfc6e35e54f75e6b3dfa025ef44b332544ccf339fddc2426fcb35a4a8b2de97b",
            "021f800dfcf36fb5c8f9ef8d4f82657aac02a8b787290101"
        )
    );
    let entropy =
        super::request_seal::request_entropy(&[0x66; 32], store, &header, &exact).unwrap();
    assert_eq!(
        HEXLOWER.encode(entropy.as_ref()),
        "298602b9a08c2f4d114dd35f8894ac400a8ec797dfac2ab716ce03de47907031"
    );
    let copy = seal_request(&bootstrap, store, &header, &exact, &[0x66; 32]).unwrap();
    assert_eq!(
        HEXLOWER.encode(&copy.enc),
        "1824125ae5f117f2df7de218f34e8090f3a58ec8652ca272ebbcc97495986f64"
    );
    assert_eq!(
        blake3::hash(copy.ciphertext.as_slice()).to_hex().as_str(),
        "8d051ca84fe47f262e911b9fe0bbf8cd05d80e607adfb4ebdd0c036d0e751a1b"
    );
}

#[test]
fn outer_whole_inner_entropy_encapsulation_and_ciphertext_match_oracle() {
    let store = super::request_seal_tests::store();
    let header = encode_canonical_body(&CopyHeader {
        copy_id: CopyId::from_bytes([1; 32]),
        grant_id: GrantId::from_bytes([2; 16]),
        epoch: 300,
        not_after: 9000,
        wake: hub_core::mailbox::copy::Wake::NONE,
        size_class: hub_core::mailbox::copy::SizeClass::KIB_1,
        ext: Default::default(),
    })
    .unwrap();
    let inner = encode_canonical_body(&Inner {
        kind: hub_core::mailbox::copy::InnerKind::TICKET_EXCHANGE,
        not_after: 9000,
        authority: None,
        artifact: BoundedBytes::new(vec![7; 24]).unwrap(),
        ext: Default::default(),
    })
    .unwrap();
    let hash = blake3::hash(&inner);
    assert_eq!(
        hash.to_hex().as_str(),
        "b48c925b3493677864e1504e38391c6f07b55aefc77b8dee0bd6155f7fc24fdc"
    );
    let entropy = retry_entropy(&[4; 32], store, &header, hash.as_bytes()).unwrap();
    assert_eq!(
        HEXLOWER.encode(entropy.as_ref()),
        "ebc878ed515da6891f0c8bb92946b47ca7c50a79d048db67a65e2887b6239dc0"
    );
    let key = MailboxRecipientKey::from_ikm(Zeroizing::new([8; 32]));
    let sealed = seal_outer(key.public_key(), store, &header, &inner, &[4; 32]).unwrap();
    assert_eq!(
        HEXLOWER.encode(&sealed.enc),
        "52de2ec1e94f1b92afff23aa676321ad1d3c72c14783fc7d3fab4ab1957f0814"
    );
    assert_eq!(
        blake3::hash(&sealed.ciphertext).to_hex().as_str(),
        "b89ba76e8cd0f0c795bbf2c0fccbe5b0455bfdfd5aba206fda4a8a19a00eceb7"
    );
}
