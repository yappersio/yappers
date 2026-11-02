//! Fixed Python-oracle signatures for typed issuance; test inputs contain no real secrets.
#![allow(clippy::unwrap_used)]

use hub_core::wire::Ed25519Signature;

pub(super) fn check(
    name: &str,
    seed: &[u8; 32],
    context: &[&[u8]],
    unsigned: &[u8],
    signature: Ed25519Signature,
) {
    let hex = data_encoding::HEXLOWER;
    let input = include_str!("../../vectors/typed_signature_inputs.tsv")
        .lines()
        .find(|line| line.split('\t').next() == Some(name))
        .unwrap();
    assert_eq!(input.split('\t').nth(1), Some(hex.encode(seed).as_str()));
    let row = include_str!("typed_signature_goldens.tsv")
        .lines()
        .find(|line| line.split('\t').next() == Some(name))
        .unwrap();
    let mut fields = row.split('\t');
    assert_eq!(fields.next(), Some(name));
    assert_eq!(
        fields.next(),
        Some(hex.encode(blake3::hash(unsigned).as_bytes()).as_str())
    );
    let mut transcript_fields = context.to_vec();
    transcript_fields.push(unsigned);
    let preimage = super::tx(&format!("hub.mailbox.{name}.v1"), &transcript_fields).unwrap();
    assert_eq!(fields.next(), Some(hex.encode(&preimage).as_str()));
    assert_eq!(
        fields.next(),
        Some(hex.encode(signature.as_bytes()).as_str())
    );
    assert!(fields.next().is_none());
}
