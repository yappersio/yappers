use hub_core::{
    channel_object_grant::ChannelObjectKeyGrant,
    codec::{decode_canonical_body, encode_canonical_body},
    domains::{SignatureDomain, signature_preimage},
    wire::Ed25519PublicKey,
};
use hub_crypto::verify_channel_object_key_grant_signature;

fn vector(name: &str) -> Vec<u8> {
    let hex = include_str!("../../../testdata/wire-v1/channel-object-grant-signature-vectors.txt")
        .lines()
        .find_map(|line| {
            line.strip_prefix(name)
                .and_then(|rest| rest.strip_prefix('='))
        })
        .unwrap();
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn detached_grant_signature_matches_independent_openssl_vector() {
    let grant: ChannelObjectKeyGrant = decode_canonical_body(&vector("signed")).unwrap();
    let public_key = Ed25519PublicKey::from_bytes(vector("public_key").try_into().unwrap());
    assert_eq!(
        signature_preimage(
            SignatureDomain::ChannelObjectKeyGrant,
            &encode_canonical_body(&grant.unsigned).unwrap()
        )
        .unwrap(),
        vector("preimage")
    );
    verify_channel_object_key_grant_signature(public_key, &grant).unwrap();
    let mut changed = grant;
    changed.unsigned.aad.grant_sequence += 1;
    assert!(verify_channel_object_key_grant_signature(public_key, &changed).is_err());
}
